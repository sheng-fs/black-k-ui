# 技术架构

BLACK//K UI 是一个单进程的 Rust 桌面环境：自行接管 DRM/KMS 与 evdev 输入，内置一个 Wayland 合成器用于承载 X11 应用，界面由 egui 构建，可由**自研 CPU 软件光栅化器**或 **EGL/GLES3 GPU 渲染器**绘制后写入显卡帧缓冲。服务以 root 运行作为登录管理器（greeter），通过 PAM 验证任意系统账号后，再以该账号身份启动终端、应用与文件打开器。

## 1. 总览

```
systemd ── blackk-ui (单进程)
             │
             ├─ 主线程            egui 布局 / HUD 状态机 / 软件光栅化 / KMS 提交
             ├─ evdev 线程(每设备) /dev/input/event* → InputEvent
             ├─ Wayland 线程      wayland-server + Xwayland + openbox + xcompmgr
             ├─ 终端读取线程      PTY master → vte Parser → Screen
             ├─ telemetry / netmon / location / threats 采集线程
             ├─ wifi             按需 spawn 的 nmcli 扫描/连接线程
             ├─ audio / power    音量（wpctl/pactl/amixer，去抖控制线程）与电池/背光轮询
             ├─ notify-dbus      org.freedesktop.Notifications 服务线程
             ├─ app-icons        后台 PNG/SVG 图标解码线程
             └─ 音效播放线程      按需 spawn 播放器进程
```

主线程不阻塞在任何 I/O 上：所有采集与合成都通过 channel / `Arc<Mutex<_>>` 与主线程交换数据。

## 2. 启动流程（`src/main.rs`）

1. 解析参数：`--card`（默认 `/dev/dri/card0`）、`--vt`（默认 `/dev/tty1`）、`--no-vt`、`--seconds`、`--renderer auto|gpu|software`、`--gpu-probe`、`--screenshot`、`--record`、`--no-login`。
2. `VtGuard` 将 VT 切到 `KD_GRAPHICS`，屏蔽内核文本控制台。
3. `Logind::connect()` 通过 D-Bus 打开本地会话并 `TakeDevice`，拿到带权限的 DRM fd；随后监听 `PauseDevice` / `ResumeDevice`，VT 切换时无需 `CAP_SYS_ADMIN`。
4. `KmsDisplay` 选择 connector/mode，创建 dumb buffer 与 framebuffer，`set_crtc` 上屏。
5. 创建 `egui::Context`，加载系统 CJK 字体（Droid / Noto CJK / 文泉驿之一），构造 `Hud`。
6. 进入帧循环，直到收到 `SIGINT` / `SIGTERM` / `SIGHUP` 或 `--seconds` 到期。

## 3. 渲染管线

- **显示后端**（`src/services/display/legacy.rs`）：纯 DRM dumb buffer，无 GBM/EGL/GPU。
  `present_argb()` 把一帧 ARGB 写入 dumb buffer 的 mmap 区域；由于目标格式是 XRGB8888 小端，可用一次 `u32` 掩码拷贝完成转换（`pixel & 0x00ff_ffff`），避免逐通道 swizzle。
- **软件渲染器**（`src/ui/render/software.rs`）：
  - 接收 egui 的 `ClippedPrimitive`（三角形 + 纹理）；
  - 维护纹理图集，处理 `TexturesDelta`（字体图集、图标、壁纸）；
  - 逐三角形做扫描线光栅化、裁剪、alpha 混合，输出 `Vec<u32>`。
- **egui**：只作为布局与绘制指令层使用，不绑定 GL 后端。所有面板、文字、图表、光标都由 `Hud` 用 `Painter` 发出。
- **GPU 渲染器**（`src/ui/render/gpu.rs` + `src/services/gl.rs`）：
  - 通过 `dlopen` 解析 `libEGL` / `libGLESv2` / `libgbm`，构建时不需要任何图形开发包；
  - `GlContext` 用 GBM 设备创建 EGL 显示与 GLES3 上下文（无窗口 surfaceless，必要时回退 1×1 pbuffer）；
  - 把 egui 的 `ClippedPrimitive` 上传为 VBO/IBO，`#version 300 es` 着色器采样 egui 纹理，`ONE, ONE_MINUS_SRC_ALPHA` 混合，逐图元 `glScissor` 裁剪；
  - 渲染到离屏 FBO 后 `glReadPixels` 回读成与软件渲染器一致的 `0xAARRGGBB` 帧，因此 KMS 上屏、截图、录制对两个后端完全一致；
  - `--renderer auto` 在 GL 驱动是 CPU 回退（llvmpipe / softpipe / swrast）或初始化失败时自动使用软件光栅化；`--renderer gpu` 可强制 GPU；`--gpu-probe` 打印驱动信息。
- **窗口合成效果**：窗口外框使用 egui 圆角矩形与三层半透明偏移阴影；新窗口带 0.9→1.0 缩放 + 下滑的开启动画；内容纹理在下载入时对底角应用 alpha 圆角遮罩（`mask_bottom_corners`），从而在圆角外露出桌面；`window_effects` 设置可关闭全部效果。
- **抓屏与录制**（`src/services/capture/`）：
  - 截图：`save_png` 直接用 `png` 编码当前帧；`PrintScreen` 保存到 `~/Pictures/blackk-ui-<时间>.png`，`Shift+PrintScreen` 进入交互选区（`RegionSelect`），松开后由 `save_png_region` 裁剪保存；保存后文件 chown 给当前登录用户；`--screenshot` 可在指定延迟后保存并退出；
  - 录制：`Recorder` 启动 `ffmpeg -f rawvideo -pix_fmt bgra ... libx264`，通过有界 `sync_channel(2)` 把帧送给写线程，按 `fps` 节流，ffmpeg 落后时丢帧；`Super+R` 切换录制到 `~/Videos/blackk-ui-<时间>.mp4`，顶栏显示闪烁 REC 徽标。
- **字体**：egui 内置字体 + 运行时追加的系统 CJK 字体，保证中文标签可用。
- **位图光标**（`src/app/cursor.rs` + `assets/cursors/`）：旧的程序化光标（箭头、手型、移动、缩放、文本等 7 种）经 SoftwareRenderer 在黑白双背景上渲染并用 alpha matte 还原透明通道，生成 2 种配色（outline / solid）× 7 种 × 8 帧的 PNG 精灵表；运行时 `CursorAtlas` 解码为纹理，按当前强调色着色并循环播放呼吸光晕/脉冲/闪烁帧，`cursor_animation=false` 时固定第一帧。程序化绘制代码仅保留在 `#[cfg(test)]` 的 `dump_cursor_sheets` 生成器里。
- **登录与会话切换**（`src/services/auth.rs`）：
  - root 服务启动必出登录界面（`--no-login` 可调试跳过）；`LockScreen` 提供可编辑用户名 + 密码，`Tab` 切换字段、`Enter` 提交，点击字段聚焦；
  - 通过 PAM（`login` / `su` 服务）在后台线程认证，支持 root 与普通用户；
  - 登录成功后 `switch_session` 记录账号并把 `(uid, gid, 附加组)` 存入 `child_identity`：`spawn_program` 通过 `pre_exec` 执行 `setgroups/setgid/setuid`，终端通过 `su -l` 启动 shell，文件打开器复用同一路径；HUD 进程保持 root 以便随时再次切换用户；
  - `apply_session_user` 更新 `HOME/USER/LOGNAME/SHELL` 环境变量并重新加载该用户的设置、壁纸、文件列表、应用列表、应用栏与终端。

## 4. 主循环与帧率

```rust
let output = ctx.run_ui(raw_input, |ui| hud.draw(ui, time, w, h));
renderer.update_textures(&output.textures_delta);
let primitives = ctx.tessellate(output.shapes, 1.0);
renderer.paint(&mut primitives, bg);
let frame = renderer.pixels();       // GPU 后端在这里 glReadPixels
recorder.push(frame);                // 可选录制
disp.present_argb(frame);
```

- 帧间隔由 `Hud::frame_budget()` 决定：
  - **忙碌**（菜单/设置/托盘/拖动/有按键按下/存在应用窗口）→ `fps_cap`（30/45/60/120/144/240）；
  - **空闲**（纯桌面）→ `idle_fps`（15/20/30）。
- 提交失败（例如 VT 被切走导致 fd 被回收）时进入暂停状态，等待 logind 的 `ResumeDevice` 后重新 `set_crtc`。
- 输入通过 `egui::RawInput { screen_rect, time, .. }` 注入，指针位置与按键状态由 HUD 自己维护。
- **界面缩放**：布局统一使用逻辑点（logical points），`pixels_per_point` 由设置决定（自动 = `min(w/1280, h/800)`，可手动 100%–200%）。egui 输出的图元仍是逻辑坐标，软件渲染器在 `paint()` 中按 `pixels_per_point` 缩放顶点与裁剪矩形后再光栅化，因此高分屏上字体与面板一起变大而不会模糊。

## 5. HUD 与交互状态机（`src/app/mod.rs`）

`Hud` 持有全部界面状态：设置、开始菜单、右键菜单、设置面板、托盘、WiFi 面板、通知中心、任务管理器、电源菜单、威胁地图、窗口状态、命中矩形、拖动状态、按键集合、图像纹理等。

### 绘制顺序（自底向上）

1. 壁纸（压暗）与 HUD 面板（系统/文件/内存/应用栏/终端/地球/CPU/任务/网络/键盘）
2. 顶栏 `BLACK//K`
3. 应用窗口：绘制在 `window_work_area`（扣除顶栏与已启用状态栏）内，仅显示当前工作区窗口，拖动时绘制吸附预览
4. 状态栏（四边，可多条；含工作区指示与真实音量/电池图标）
5. 面板边框 / 开机动画
6. 开始菜单（含 `>` 命令行）、右键菜单、设置
7. 托盘弹窗（音量/亮度滑块/电源/运行应用）、WiFi 面板、通知中心、日历弹窗、电源菜单
8. 任务管理器（全屏遮罩 + 居中面板）
9. 威胁地图
10. Alt+Tab 切换器、区域截图遮罩、音量/亮度 OSD、通知浮窗、夜间暖色滤镜
11. 软件光标

窗口层位于面板之上、状态栏之下；最大化/吸附使用的工作区矩形会扣除顶栏和状态栏，因此 HUD 框架始终可见。

### 命中顺序（`handle_hud_click`）

锁屏 → 任务管理器（模态）→ 威胁地图 → 电源菜单 → 设置 → WiFi 面板 → 通知中心 → 右键菜单 → 开始菜单 → 托盘弹窗 → 各状态栏按钮（网络/铃铛/托盘应用/托盘/电源/开始/设置/锁/固定应用/任务/显示桌面）→ 应用窗口 → CPU 面板 → 地球面板 → 虚拟键盘 → 最小化条 → 应用栏/文件区。

### 浮层细节

- **语言**：`src/app/i18n.rs` 在启动时按 `LC_ALL` → `LC_MESSAGES` → `LANGUAGE` → `LANG` 解析 locale，服务环境为空时回退读取 `/etc/default/locale`、`/etc/locale.conf`；`zh*` 使用中文，其余使用英文。所有可见文案通过 `tr("中文","English")` / `pick(中文串, English 串)` 取词，持久化值（如 `绿色`、`标准`）保持原 token，仅显示层翻译。
- **任务管理器**：点击 `CPU // LOAD` 优先 `spawn` 系统自带的任务管理器（`xfce4-taskmanager` → `gnome-system-monitor` → `plasma-systemmonitor` → `ksysguard` → `lxtask`，统一设置 `DISPLAY=:0`、`GDK_BACKEND=x11`），窗口由 Wayland/X11 桥接正常承载；仅当全部候选都不存在时才打开内置的全屏面板（按 CPU 排序、选中后 `kill -9`，模态并吞掉点击/滚轮）。
- **WiFi 面板**：锚定状态栏网络图标，`Wifi` 服务用 `nmcli -t -f IN-USE,SSID,SIGNAL,SECURITY device wifi list --rescan yes` 扫描（解析 `\:` 转义），连接使用 `nmcli device wifi connect <ssid> password <pass>`；打开时每 12 秒自动刷新，结果通过 `notify()` 写入通知中心。
- **通知中心**：`Vec<Notification>` 环形保留 40 条，倒序分页绘制；未读数由 `notif_unread` 计数，铃铛右上角黄点提示，打开即清零。
- **系统托盘图标**：状态栏按 `window_apps` 映射，取最近 4 个有图标的应用窗口，点击恢复/聚焦，位置在锁按钮左侧。

### 窗口模型

- `WinState` 记录每个 Wayland/X11 窗口的 HUD 矩形、最大化、最小化、还原尺寸、所属工作区 `workspace` 与开启动画进度；
- **工作区**：4 个虚拟桌面，`active_workspace` 持久化到设置；状态栏工作区按钮与 `Super+1..4` 切换，`Super+Shift+1..4` 移动焦点窗口；切换时重新计算 Wayland 焦点并重设布局；
- **Alt+Tab 切换器**：按最近聚焦顺序（`recent_windows`）列出所有窗口，显示应用图标、名称与工作区标签；松开 Alt / Enter 确认，Esc 取消；
- **吸附**：拖动靠近屏幕边缘时依据 `snap_zone` 显示半屏/四分之一屏预览，松手调用 `apply_snap` 写入矩形或最大化；`Super+方向键` 复用相同逻辑；双击标题栏调用 `toggle_maximize`；
- **窗口工作区**：`window_work_area` 根据顶栏和状态栏边缘计算可用矩形，避免最大化窗口遮挡 HUD 框架；
- 同屏存在大窗口（≥400×300）时，小于 200×100 的顶层窗口被视为辅助窗口（AT-SPI、隐藏 scratch 窗口）忽略，避免其被放大铺满屏幕；
- `WinMemory` 把窗口几何与最大化状态写入设置，重启后恢复；
- 边缘命中带 12px，拖动时若该方向已铺满则先收缩到 68%/72%；
- 窗口内容按 **保持宽高比** 绘制在窗口矩形内，客户端缓冲区来自 Wayland 合成器。

### X11 尺寸同步

X11 应用（Firefox 等）通过 `xdotool` 同步几何：

- 新窗口首帧、拖动结束、最大化/还原后 → `windowsize <id> <w> <h>`；
- 拖动过程中每约 120ms 同步一次，页面实时回流；
- 必须显式传入窗口 ID：`xdotool getactivewindow windowsize W H` 会把宽度误当窗口 ID，属于静默失败（历史 bug）。
- openbox 配置里禁用了自动最大化（`<maximized>no</maximized>`），否则最大化窗口会拒绝 `ConfigureWindow`。

## 6. Wayland / X11 桥接（`src/services/wayland/mod.rs`）

- 独立线程运行 `wayland-server`，注册协议：`wl_compositor`、`wl_shm`、`wl_seat`、`xdg_shell`、`xwayland_shell_v1` 等。
- 启动 `Xwayland`（`DISPLAY=:0`，`WAYLAND_DISPLAY=wayland-1`），并拉起 `openbox`（窗口管理器）与 `xcompmgr`（合成器）；openbox 配置在 `/tmp` 生成，关闭装饰与自动最大化。
- HUD 通过 `window_infos()` 获取窗口列表（id/标题/尺寸），`copy_pixels(id)` 取出客户端像素用于绘制；helper surface（openbox/xcompmgr 的 1×1 窗口）会被过滤掉。
- `submit(WlInput)` 向合成器投递焦点、按键、指针、滚轮事件；`close_window(id)` 请求关闭。
- 窗口与应用的对应关系：启动应用时记录 `pending_app`，新窗口出现后写入 `window_apps`，任务栏与托盘据此显示正确图标与名称（X11 窗口标题统一为 `x11-window`，不能作为判据）。
- `set_layout()` 把 HUD 计算的窗口布局交给合成器；布局中带有 `pixel_ratio`（即界面缩放），合成器在把指针位置映射到窗口局部坐标时乘以该比例，保证非 100% 缩放下应用内的点击位置仍然准确。X11 侧仍以 `xdotool` 为准。

## 7. 输入（`src/services/input/mod.rs`）

- 直接读取 `/dev/input/event*`（未使用 libinput）：
  - 键盘设备 → `Key{code,pressed}` + 翻译后的 `Bytes`（终端输入）；
  - 修饰键（Shift/Ctrl/Alt）变化 → `Modifiers{shift,ctrl,alt}`，HUD 用于 `Alt+Tab`、`Alt+F2`、`Shift+PrintScreen` 并向 Wayland 客户端发布 modifier mask；
  - 指针设备 → `PointerAbs` / `Wheel`；VMMouse 会把滚轮拆到同名非主 event 节点，代码按“仅滚轮节点”处理；
  - `Button` 事件用于 HUD 点击；
  - `SwitchVt` 用于捕捉 VT 切换键。
- HUD 消费事件：锁屏时只接受密码；开始菜单打开时把按键转为过滤查询；否则转发给聚焦窗口或终端。
- 虚拟键盘点击不产生 evdev 事件，而是直接调用键码注入路径，并把键码写入 `key_flash`（0.3s 渐隐），与物理按键共用高亮渲染。

## 8. 终端（`src/modules/terminal/`）

- `portable-pty` 打开 PTY，启动 `$SHELL`，设置 `TERM=xterm-256color`、`COLORTERM=truecolor`，工作目录为 `$HOME`。
- 读取线程把 PTY 输出送入 `vte::Parser`，由自研 `Screen` 维护：
  - 字符网格、SGR 颜色/加粗/反显/下划线；
  - 光标移动、保存/恢复、显示/隐藏；
  - 主/备用屏幕（vim、htop）、滚动历史、制表位、REP；
  - DSR / DA 查询回写（fastfetch、htop 等依赖）；
- 每次绘制根据面板像素尺寸计算 `cols×rows`，必要时 `TIOCSWINSZ` 并重排历史；
- 滚轮在终端区域内滚动 `view_offset`，光标在真实终端时滚轮转发为 X11 滚轮（聚焦窗口）。

## 9. 服务层

| 模块 | 职责 |
| --- | --- |
| `telemetry` | `sysinfo` 采集 CPU、内存、负载、运行时长、进程列表（`MetricsSnapshot` 由 `Arc` 共享） |
| `netmon` | `/proc/net/dev` 计算收发速率；`/proc/net/tcp{,6}` 枚举 ESTABLISHED 对端，结合地理库生成连接点；`getifaddrs` 提供默认网卡与 IPv4 |
| `audio` | `wpctl` / `pactl` / `amixer` 查询与设置音量/静音；命令以登录用户身份在 `/run/user/<uid>` 执行；单去抖工作线程避免拖滑块时进程风暴 |
| `power` | sysfs 读取电池容量/状态/功耗估算与 AC 在线状态，读写 `/sys/class/backlight/*/brightness` |
| `notify` | 会话总线上的 `org.freedesktop.Notifications`（zbus），把 `Notify` 事件经 channel 投递给 HUD；会话总线由 `ensure_session_bus` 用自定义配置创建，socket 允许不同 UID 连接 |
| `location` | `BLACKK_LAT/LON` 环境变量 → `ip-api.com:80` HTTP 查询 → 系统时区估算；每 300 秒刷新，后台线程 |
| `threats` | 每 20 秒 `curl` Radware 公开接口并浅解析 JSON；失败超过 150 秒则切回本地模拟攻击流（城市对 + 攻击类型 + LCG 随机） |
| `sound` | 启动时合成 `tick/click/toggle` 三个 44.1kHz 16-bit WAV 到 `~/.cache/blackk-ui/sfx`；按 `pw-play → paplay → aplay → ffplay → mpv → play` 探测播放器，35ms 节流 |
| `settings` | `key=value` 文本配置的读写与合法性校验，提供 `bar_edges()`、`pinned_names()`、`frame_budget()` 等 |
| `wifi` | 后台线程执行 `nmcli` 扫描/连接/断开，`Arc<Mutex<WifiState>>` 回传网络列表、连接中 SSID 与结果消息 |
| `apps` | 扫描 `.desktop`（按文件/浏览器/终端等角色去重）、解析图标主题并缓存、启动应用、必要时拉起 session bus |
| `auth` | 运行时 `dlopen` 加载 `libpam`，在独立线程验证锁屏密码 |

## 10. 地球与威胁地图

### 地球仪（`src/modules/globe/`）

- 正交投影 + 地轴倾角（`TILT = 0.408 rad`），随时间绕极轴旋转；
- 经纬网、大陆轮廓、卫星轨道、连接流星（slerp 抬高形成弧线）；
- 背面线段以低透明度绘制，形成体积感。

### 大陆数据（`land.rs`）

- 由 Natural Earth **50m land** GeoJSON 离线生成；
- Douglas–Peucker 简化（容差 0.15°）+ 保留面积 > 0.003°² 的岛屿；
- 结果：575 条闭合海岸线环、约 8158 个顶点，作为 `pub const LAND: &[&[(f32, f32)]]` 编译进二进制；
- 平面地图绘制时按经度跳变（>180°）拆分绘制，避免跨 180° 经线的假线。

### 威胁地图（`src/modules/threatmap/`）

- **Robinson 投影**：5° 纬度系数的 X/Y 表插值，得到"两侧圆弧、南北极压平"的标准世界地图轮廓；
- 地图板由轮廓多边形填充 + 绿色描边；15° 经纬网按投影采样；底部标注经度；
- 攻击流星：屏幕空间二次贝塞尔曲线，头部 + 渐隐拖尾 + 到达冲击环；
- 右侧栏显示最近攻击（来源 → 目标、类型、龄期）、累计计数、数据源列表与 `LIVE/SIMULATED` 模式；
- 浮层打开时会屏蔽下层的点击与滚轮，`Esc` / 右上 ✕ 关闭。

## 11. 设置与持久化

- 路径：`~/.config/blackk-ui/settings.conf`，每次修改立即落盘；
- 保存的键：`fps_cap`、`idle_fps`、`bars`、`pinned`、`dock`、`cursor_scale`、`cursor_style`、`lock_on_start`、`window`、`window_maximized`、`accent`、`wallpaper`、`keyboard`、`key_effect`、`sound`、`ui_scale`；
- 主题通过 `static THEME: ThemeHandle`（`UnsafeCell<Theme>` + `Deref`）全局可读，强调色由设置热切换。

## 12. 构建与打包

- 依赖：`egui`（布局+绘制）、`drm`（KMS ioctl）、`wayland-server` / `wayland-protocols`（合成器）、`portable-pty` + `vte`（终端）、`sysinfo`（指标）、`zbus`（logind）、`png`（图标/壁纸解码）、`signal-hook`。
- 服务单元 `packaging/blackk-ui.service`：
  - `User=kali`，补充组 `video input tty`；
  - `PAMName=login` 让进程拥有真实 logind 会话，从而 `TakeControl` 并接收设备暂停/恢复事件；
  - `TTYPath=/dev/tty1`、`Restart=always`。

## 13. 性能与已知限制

- **软件渲染**：没有 GPU 加速，帧率与分辨率强相关；通过动态帧率、壁纸降采样、不透明图元快速路径、纹理增量上传、XRGB 掩码拷贝控制 CPU 占用。
- **单显示器 / 单 card**：仅驱动一个 DRM connector。
- **X11 依赖外部工具**：窗口移动/缩放依赖 `xdotool`；图形应用依赖 Xwayland + openbox + xcompmgr。
- **威胁源**：公开接口不稳定或无网络时展示模拟数据，UI 中会明确标注。
- **音效**：无音频设备时静默，不影响其他功能。
- **WiFi**：依赖 NetworkManager/`nmcli` 与可用的无线设备；没有硬件时面板显示 `未发现无线网络`，不影响其他功能。
- **系统托盘**：没有实现 XEmbed/StatusNotifier 协议，托盘区图标来自正在运行的 HUD 应用窗口映射，而不是第三方 `*.desktop` 常驻程序的托盘图标。
- **锁屏**：依赖 PAM 配置与当前用户密码；`libpam` 缺失时无法解锁验证。

# 使用说明

本文覆盖 BLACK//K UI 的日常操作：面板、鼠标、快捷键、状态栏、设置、威胁地图与配置文件。

界面语言跟随系统 locale：`LC_ALL` / `LC_MESSAGES` / `LANGUAGE` / `LANG`（服务环境为空时读取 `/etc/default/locale`、`/etc/locale.conf`）。以 `zh` 开头显示中文，其余显示英文。

## 1. 启动与退出

作为服务运行（推荐）：

```bash
sudo systemctl start blackk-ui     # 启动
sudo systemctl stop blackk-ui      # 停止，回到普通 TTY
journalctl -u blackk-ui -f         # 查看日志
```

### 推荐：先把脚本和安装包下载到本地，再在纯文本终端部署

1. 在可以访问 GitHub 的环境（图形桌面终端或浏览器）里，把安装脚本和同版本安装包一起下载到主目录，或从 Release 页面 Assets 用浏览器下载到 `~/` / `~/Downloads`：

```bash
wget -qO ~/blackk-ui-install.sh https://github.com/sheng-fs/black-k-ui/releases/download/v0.5.1/blackk-ui-install.sh
wget -qO ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz https://github.com/sheng-fs/black-k-ui/releases/download/v0.5.1/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz
```

2. 按 `Ctrl+Alt+F2` 切到纯文本终端，用本机账号登录。
3. 在文本终端解压并部署：

```bash
tar -xzf ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz -C ~
sudo sh ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu/install.sh
```

安装包已在本地，这一步不需要在文本终端里访问 GitHub。也可以直接执行脚本，它会自动在脚本所在目录、`~/`、`~/Downloads` 和当前目录中查找 `blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz` 并跳过下载：

```bash
sudo bash ~/blackk-ui-install.sh
```

> **注意**：不要在图形桌面（XFCE 等）的终端里直接运行安装脚本。安装过程会停止 LightDM/GDM/SDDM 并关闭当前图形会话，脚本会被中断，重启后可能没有登录界面。脚本检测到图形环境或伪终端也会拒绝执行；如确需在当前环境测试，可设置 `BLACKK_ALLOW_NON_TTY=1`。

`install.sh` 会安装缺失依赖、停止并禁用 LightDM/GDM/SDDM、启用 `blackk-ui.service`；安装脚本只在本地找不到安装包时才会联网下载。完成后重启：

```bash
sudo reboot
```

### 备选：在纯文本终端直接在线安装

如果文本终端本身可以正常访问 GitHub：

```bash
wget -qO ~/blackk-ui.tar.gz https://github.com/sheng-fs/black-k-ui/releases/download/v0.5.1/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz \
  && tar xzf ~/blackk-ui.tar.gz -C ~ \
  && sudo ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu/install.sh \
  && rm -rf ~/blackk-ui.tar.gz ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu
```

此方式同样需要在纯文本终端执行。

也可以直接在线执行脚本（内容与 Release 中的 `blackk-ui-install.sh` 相同）：

```bash
wget -qO- https://raw.githubusercontent.com/sheng-fs/black-k-ui/main/packaging/install-online.sh | sudo bash
```

`install.sh` 默认会一次性完成全部步骤：检测并用 apt/dnf/pacman 自动安装缺失依赖（Xwayland、openbox、xcompmgr、xdotool、xvfb、xclip、ffmpeg、NetworkManager、PipeWire、CJK 字体、curl、libpam 等）、停止并禁用原有 lightdm/gdm/sddm 并移除 `display-manager.service`、设置 `graphical.target` 为默认启动目标、安装并启用 `blackk-ui.service`，重启后直接从引导进入 BLACK//K 用户登录界面。`--replace-dm` / `--install-deps` 仍可显式传入（现已默认开启），用 `--keep-dm` / `--skip-deps` 可关闭对应步骤；`--card` 省略时自动选择 `/sys/class/drm` 中有连接显示器的 `/dev/dri/cardN`（双显卡笔记本很有用）。

### 一键退回安装前的系统状态

卸载服务与二进制、恢复被替换的原显示管理器和默认启动目标，并重启：

```bash
sudo /usr/local/bin/blackk-ui-uninstall && sudo reboot
```

卸载会保留 `~/.config/blackk-ui` 里的个人设置；需要彻底清理时再执行 `rm -rf ~/.config/blackk-ui`。若脚本不在 PATH 中，可在解压目录执行 `sudo ./uninstall.sh`。

部署前可先体检（不改动系统）：

```bash
sudo ./packaging/install.sh --check
```

手动运行（需本地空闲 VT）：

```bash
sudo ./target/release/blackk-ui --vt /dev/tty1
```

- `--seconds 10` 可让程序运行 10 秒后自动退出，适合冒烟测试。
- `--mode 1920x1080` 可指定显示模式（需连接器支持该分辨率；默认取连接器首选模式，如虚拟机默认为 1280×800）。
- 切换到其他 VT（如 `Ctrl+Alt+F2`）时，桌面会自动暂停 DRM 输出并释放设备；切回 `tty1` 后恢复，窗口与终端内容会保留。

## 2. 屏幕布局

| 区域 | 内容 |
| --- | --- |
| 顶部 | `BLACK//K` 顶栏：会话、主机、TTY、网络速率、FPS、时钟 |
| 左栏 | 系统信息、文件、内存/SWAP、应用栏（Dock） |
| 中间 | 终端（真实 shell） |
| 右侧 | 地球仪、CPU、任务、网络 |
| 底部 | 输入键盘坞 + 状态栏 |
| 浮层 | 启动动画、开始菜单、右键菜单、设置、托盘弹窗、WiFi 面板、通知中心、任务管理器、电源菜单、威胁地图、锁屏 |

## 3. 鼠标操作

- **应用栏（Dock）**：左下 `APPS // DOCK` 默认只放浏览器、回收站和主目录三个快捷方式。
  - 点击图标启动应用 / 打开回收站或主目录；
  - 按住图标拖动可在栏内重新排序；
  - 把状态栏上的应用图标（固定应用或任务按钮）或开始菜单（`Super`）里的应用拖进应用栏即可添加；
  - 把应用图标拖出应用栏后松手即可移除（回收站和主目录始终保留）。
  - 图标超过一屏时，鼠标停在应用栏上滚动滚轮翻页。
- **启动应用**：点击左下应用栏中的图标，或按 `Super` 打开开始菜单搜索。
- **文件**：点击 `FILES` 面板中的文件夹/文件图标，用系统默认程序打开。
- **窗口**：
  - 拖动标题栏移动窗口；拖到屏幕左/右边缘吸附半屏、左上/右上角吸附四分之一屏、顶部最大化，拖动时会显示目标区域预览；
  - 双击标题栏最大化 / 还原；
  - 拖动上下左右边缘缩放（光标会变成对应方向箭头），拖动四角可等比缩放；
  - 右上角三个按钮依次为最小化、最大化/还原、关闭；
  - 最小化后，可点状态栏的任务按钮或托盘里的运行应用恢复。
- **虚拟桌面**：底部/顶部状态栏中的 `1 2 3 4` 小方块为工作区切换，点击或按 `Super+1..4` 切换；`Super+Shift+1..4` 把当前窗口移到对应工作区；新启动的应用会出现在当前工作区，当前工作区会持久化保存。
- **窗口切换器**：按住 `Alt` 再按 `Tab` 打开窗口切换器，重复 `Tab`（`Shift+Tab` 反向）循环，松开 `Alt` 或按 `Enter` 确认，`Esc` 取消；点击列表项也可直接切换。
- **状态栏**：
  - 左侧开始按钮、显示桌面、工作区 1–4；接着是固定应用图标、任务按钮（只显示应用自己的图标，不显示文字，最小化的显示为暗色）；
  - 右侧最右为电源按钮，其左是时钟（点击弹出日历），再往左依次为网络、电池/音量（点开系统托盘）、通知铃铛、齿轮（设置），以及第三方托盘图标（铃铛左侧）；
  - 运行中的应用会以小图标出现在系统托盘区，点击即可恢复并聚焦（窗口在其它工作区时会自动切过去）。
- **剪贴板与文本选择**：内置终端内鼠标左键拖动选择文本，选中区域高亮；`Ctrl+Shift+C` 复制到 X11 剪贴板，`Ctrl+Shift+V` 从剪贴板粘贴（依赖 `xclip` 或 `xsel`，可在终端与其他 X11 应用之间互通）；`Shift+PrintScreen` 进入截图选区。
- **键盘与指针**：完整支持 CapsLock/Ctrl/Shift/Alt；USB/蓝牙键盘和鼠标支持热插拔，无需重启桌面；触控板支持单指移动光标、双指上下滚动和轻点单击（物理左右键仍可用）；指针速度（0.5×–2.0×）、触控板滚动开关、自然滚动与轻点点击可在 设置 → 输入 中调整；键盘布局为 US（美式）。
- **终端类应用**：`Terminal=true` 的命令行工具（Kali 工具基本都是）不会另开终端窗口，而是在中间这个内置 shell 里运行：点击后会先发一次 `Ctrl-C` 中断当前命令，再执行该工具（例如 `amass -h`）；键盘输入直接进入这个终端。
  - 设置 → 会话 → **终端应用** 切到“外部”，就会用系统里的 `qterminal`（或 `xfce4-terminal` / `konsole` / `xterm` / `gnome-terminal`）另开窗口运行同一条命令；
  - 设置 → 会话 → **终端背景** 可选 默认 / 纯黑 / 磨砂 / 壁纸：磨砂和壁纸会把桌面壁纸垫在终端下面再压暗，纯黑是纯黑底，设置即时生效并写入 `settings.conf`；
  - 设置 → 会话 → **壁纸透明度**（5%–100%，每次 ±5%）：控制终端下方壁纸的可见程度，100% 即原图直出、越低越暗，只对 磨砂 / 壁纸 生效，也可以用 `blackk-ui --set terminal_alpha=70` 设置。
- **应用搜索**：单独按一下并松开 `Super`（Win 键）打开开始菜单，顶部的输入框可输入关键字过滤应用，`↑` / `↓` 选择，`Enter` 启动选中项，`Esc` 关闭。
  - 输入 `>` 前缀（或按 `Alt+F2`）进入命令模式：列表顶部出现 `RUN // <命令>` 行，回车后以当前登录用户在工作区执行命令，并写入一条通知。
  - 左侧分类不是写死的：它读取系统自己的菜单定义（Kali 的 `/etc/xdg/menus/applications-merged/kali-applications.menu`，即 `01 - 侦察` … `17 - 服务和其他工具` 那套分组），Kali 菜单没覆盖的应用再按 XDG 标准分类（网络 / 图形 / 影音 / 办公 / 实用工具 / 设置 / 系统）归类；
  - 分类名称取 `*.directory` 文件里的本地化名称；分类较多时鼠标悬停在左栏滚动滚轮翻页。
- **地球仪**：点击地球面板任意位置 → 打开全球威胁地图。
- **CPU 面板**：点击右侧 `CPU // LOAD` 面板 → 打开系统自带任务管理器（优先 `xfce4-taskmanager`，其次 `gnome-system-monitor`、`plasma-systemmonitor`、`ksysguard`、`lxtask`）；系统未安装任何任务管理器时回退到内置全屏任务管理器。
- **WiFi**：点击状态栏网络图标 → 打开 WiFi 列表，选择网络并输入密码连接。
- **通知**：点击铃铛 → 打开消息中心；有未读消息时铃铛右上角显示黄点。应用可以通过标准 D-Bus 通知接口（`notify-send`、Firefox、聊天软件等）发消息，新消息会在右上角弹出浮窗，鼠标点击浮窗可关闭。消息中心底部可切换 **免打扰**（开启后不再弹浮窗/计数，铃铛带斜杠，顶栏显示 `DND`）。
- **日历**：点击状态栏时钟弹出月历，`<` / `>` 切换月份，`Esc` 关闭。
- **截图**：`PrintScreen` 保存整屏到 `~/Pictures/blackk-ui-<时间>.png`；`Shift+PrintScreen` 变暗屏幕并进入选区模式，按住左键拖动选择区域，松开即保存该区域，`Esc` 取消。
- **虚拟键盘**：点击琴键即可输入字符；按键会按所选动效高亮。
- **终端**：鼠标滚轮上下翻阅历史输出（光标在终端区域内时滚轮转发给终端）。

## 4. 快捷键

| 快捷键 | 功能 |
| --- | --- |
| 单独按下并松开 `Super` | 打开/关闭开始菜单 |
| `Alt + F2` | 命令运行框（开始菜单 `>` 模式） |
| `Alt + Tab` / `Shift + Alt + Tab` | 窗口切换器循环 / 反向循环，松开 `Alt` 确认 |
| `Super + 1..4` | 切换到工作区 1–4 |
| `Super + Shift + 1..4` | 把当前窗口移到工作区 1–4 |
| `Super + ← / →` | 窗口吸附左 / 右半屏 |
| `Super + ↑` | 最大化窗口 |
| `Super + ↓` | 还原最大化，否则最小化窗口 |
| `Super + M` / `Super + Q` | 最小化 / 关闭当前窗口 |
| `Super + D` | 显示桌面（最小化当前工作区窗口，再按恢复） |
| `Super + E` | 打开文件管理器 |
| `Super + L` / `Super + A` | 立即锁屏 |
| `Super + K` | 打开/关闭设置面板 |
| `Super + R` | 开始 / 停止 ffmpeg 录屏（保存到 `~/Videos/blackk-ui-<时间>.mp4`） |
| `PrintScreen` | 保存全屏截图到 `~/Pictures/blackk-ui-<时间>.png` |
| `Shift + PrintScreen` | 拖动选区截取区域并保存为 PNG |
| 音量 / 亮度多媒体键 | 调节音量（静音、±5%）或背光亮度（±5%），显示 OSD |
| `Esc` | 关闭当前浮层（开始菜单 / 托盘 / WiFi / 通知 / 日历 / 切换器 / 任务管理器 / 电源菜单 / 威胁地图） |

开始菜单中可直接打字过滤应用，`↑` / `↓` 选择、`Enter` 启动选中项；滚轮滚动列表，点击应用直接启动。

## 5. 状态栏

状态栏支持 **上 / 下 / 左 / 右** 四条边，可同时显示多条（设置 → 界面）。

- **固定应用**：设置 → 界面 → “固定应用”三列网格中勾选（最多 8 个，空则自动取前三个）。状态栏图标来自同一配置。
- **工作区指示**：显示桌面按钮右侧的 `1 2 3 4` 小方块，当前工作区高亮，点击即可切换。
- **任务按钮**：仅显示正在运行的应用图标（来自应用自身 PNG/SVG 图标，不显示文字）；最小化时变暗，点击恢复并聚焦；与固定应用重复的窗口不会重复出现按钮。
- **显示桌面**：一键最小化当前工作区的应用窗口，再点一次恢复。
- **托盘弹窗**（点音量 / 电池图标）：
  - `NETWORK`：默认路由网卡、本机 IP 与实时收发速率；状态栏网络图标按默认路由网卡类型显示有线（RJ45）或 Wi-Fi 图标，无连接时显示带斜杠图标；
  - 音量区：点左侧喇叭切换静音，拖动滑块（或滚轮）调节音量；右上角显示当前后端与输出设备（如 `PIPEWIRE ⇄ 模拟立体声`），检测到多个输出设备时点击即可循环切换默认输出；底部小字显示检测到的后端（PipeWire / PulseAudio / ALSA）；
  - 亮度区：拖动滑块调节背光亮度；没有硬件背光时（如虚拟机）自动改用软件调光（覆盖层变暗），并标注软件调光；
  - `POWER`：电池名称、百分比、充/放电状态、剩余时间估计；无电池时显示 `AC POWER`；
  - `托盘图标 // N`：第三方 StatusNotifierItem / AppIndicator 托盘程序（例如 PortalAutoLogin），点击图标或行即可打开它的 DBusMenu 菜单；
  - 运行中 // N：正在运行的应用列表（图标 + 名称，最小化的标 `MIN`，位于其它工作区的标 `WS2` 等），点击某一行会自动切到对应工作区、取消最小化并聚焦该窗口。
  - 再次点击托盘、点击别处或按 `Esc` 关闭。
- **第三方托盘图标**：登录时会在私有会话总线上注册 `org.kde.StatusNotifierWatcher`，支持 GTK3 + AppIndicator 托盘程序。有菜单的程序左键点击弹出菜单，没有菜单的程序左键触发 `Activate`、右键触发 `ContextMenu`；图标显示在状态栏右侧（铃铛左边），并同步列在托盘弹窗中。
- **登录自启动**：切换用户/登录后会按 freedesktop 规范读取 `$XDG_CONFIG_HOME/autostart`（默认 `~/.config/autostart`）和 `$XDG_CONFIG_DIRS/autostart`（默认 `/etc/xdg/autostart`），跳过 `Hidden=true`、`X-GNOME-Autostart-enabled=false`、`OnlyShowIn`/`NotShowIn` 不匹配以及 `TryExec` 缺失的项目；`Terminal=true` 的条目会在终端中打开。
- **状态栏图标**：网络图标随默认路由网卡显示有线或 Wi-Fi；音量图标随实际音量/静音状态变化（无音频后端显示斜杠）；电池图标按电量填充，低电量变黄/红，充电时显示闪电。
- **日历弹窗**（点时钟）：显示当前月份、周一开头的日历网格与今天高亮，`<` / `>` 翻月。
- **WiFi 面板**（点网络图标）：
  - 列出附近网络，显示 SSID、信号强度与加密方式，已连接的网络以绿点标记；
  - 点击加密网络 → 输入密码后按 `Enter` 或点“连接”；开放网络直接连接；
  - 提供“刷新 / 断开 / 关闭”，面板打开时每 12 秒自动扫描一次；
  - 底层使用 NetworkManager（`nmcli`）；无无线设备时显示 `未发现无线网络`。
- **通知中心**（点铃铛）：按时间倒序列出最近 40 条消息（应用启动、WiFi 连接结果、进程结束、锁屏等），支持滚轮滚动、`清空` 与“关闭”；未读消息在铃铛上显示黄点。
- **系统托盘**：状态栏右侧的小图标区显示正在运行且能匹配到应用的窗口，点击即恢复/聚焦（含自动切换工作区）。
- **通知中心底部**：`清空` 清空消息，`免打扰` 切换免打扰，`关闭` 收起面板。
- **顶部栏**：会话用户首字母、主机、DRM/KMS、TTY、当前工作区 `WS n/4`，以及 `DND` 状态标记。
- **电源菜单**（点最右侧电源图标）：
  - 挂起 → 先锁定会话再执行 `systemctl suspend`，唤醒后需要输入密码解锁
  - 重启 → `systemctl reboot`（需要再点一次“确认”）
  - 关机 → `systemctl poweroff`（需要再点一次“确认”）
  - 注销 → `loginctl terminate-user <用户>`，停止该用户进程与用户级服务，清空窗口/终端/文件/壁纸/通知并使用户管理器停止 linger，然后回到干净的系统登录界面（再次登录会重新加载设置、终端并执行自启动）
  - 取消 → 关闭菜单

  关机 / 重启会先弹出 `电源 // 确认` 二次确认，避免误触直接断电。锁屏界面切换到其他用户时会先终止上一个用户在本机运行的进程，避免多个会话互相抢占资源。

## 6. 任务管理器

点击右侧 `CPU // LOAD` 面板会启动**系统自带的任务管理器**，窗口像普通 X11 应用一样出现在桌面与任务栏中。

- 优先查找 `xfce4-taskmanager`，其次 `gnome-system-monitor`、`plasma-systemmonitor`、`ksysguard`、`lxtask`；都没有（或启动即崩溃）时使用下面的内置面板。
- 启动系统任务管理器时会使用 `/tmp/blackk-gtk` 下的最小 GTK 配置（Adwaita 图标/主题）并清除继承的能力位，避免部分发行版的 SVG 图标加载器与 bubblewrap 冲突。
- 内置回退面板（`任务 // 系统任务管理器`）：
  - 进程按 CPU 占用从高到低排序，列出 `PID`、`NAME`、`CPU%`、`MEM`；
  - 顶部显示进程总数、平均 CPU、内存占用与时间；
  - 滚轮滚动列表，点击某一行选中（左侧绿条 + 高亮），再点一次取消；
  - 选中后点右下“END PROCESS”会对该 PID 执行 `kill -9`，并写入一条通知；
  - 右上角 `X` 或 `Esc` 关闭；打开期间为模态，点击面板外不会关闭。
  - 数据来自遥测采样（约 1 秒刷新一次）。

## 7. 设置面板

`Super + K` 或齿轮按钮打开，采用桌面设置应用布局：左侧带图标的分类栏（性能 / 界面 / 会话 / 输入 / 外观 / 图标），右侧为带标题说明、圆角卡片、开关和分段按钮的内容区；面板底部显示配置文件路径、分辨率版本与快捷键提示，左下角 **恢复默认设置** 需连续点击两次确认，重置全部偏好并立即生效。

### 性能
- **帧率上限**：30 / 45 / 60 / 120 / 144 / 240 FPS，交互（打字、拖动、应用窗口刷新）时生效。
- **空闲帧率**：桌面静止时不再持续满速重绘：停止输入 1.2 秒内保持交互帧率，随后降到 ≤4 FPS，静止 8 秒后降到 1 FPS（仅维持时钟/遥测等低频更新）；任意鼠标、键盘、终端输出或应用新帧都会立即恢复到交互帧率，显著降低软件渲染时的 CPU 占用。
- **多核渲染**：软件渲染会把屏幕切成水平条带并分摊到所有可用 CPU 核心并行光栅化，活动时各核心均衡分担，不再把单个核心占满；渲染结果与单线程逐像素一致。
- **窗口特效**：开关圆角、投影与窗口开启动画。
- **光标动态**：开 / 关，控制位图光标的呼吸光晕、缩放/方向脉冲与文本光标闪烁动画（关闭后固定显示第一帧）。

### 界面
- **状态栏**：选择显示在 上 / 下 / 左 / 右（可多选，至少保留一条）。
- **光标大小**：小 / 中 / 大。
- **地球仪位置**：显示 / 隐藏。隐藏后地球仪上不再绘制本机位置标记、从本机发出的连线与流星，底部坐标/城市标签也会替换为“位置已隐藏”；对端节点标记仍保留。对应设置项 `globe_location=true|false`，也可用 `blackk-ui --set globe_location=false` 修改。
- **固定应用**：三列可滚动网格，点击应用即可固定到状态栏；右上角显示滚动页码。

### 会话
- **启动时锁定桌面**：开机自动进入登录界面。
- **终端应用**：内置 / 外部终端切换。
- **终端背景 / 壁纸透明度 / 音效风格**：与终端、声音相关的选项。
- **自动锁屏**：关 / 1m / 5m / 10m / 15m / 30m，无任何键盘、鼠标操作达到设定时间后自动锁定会话。
- **立即锁定**：直接回到登录界面。
- 底部显示 OBS 屏幕采集镜像的 X Server 号（`/tmp/blackk-mirror-display`，通常为 `:1`）。

### 输入
- **指针速度**：0.5× / 0.75× / 1.0× / 1.25× / 1.5× / 2.0×，同时作用于鼠标与触控板移动。
- **触控板滚动**：开 / 关，控制双指上下滚动。
- **自然滚动**：开 / 关，反转触控板滚动方向（内容跟随手指）。
- **轻点点击**：开 / 关，控制轻点触控板是否触发单击。
- 下方提示触控板、终端选区和输入法环境变量的配置方式。

### 外观
- **强调色**：绿色 / 青色 / 蓝色 / 琥珀 / 品红（整机面板、光标、图表同步变化）。
- **壁纸**：自动列出 `~/Pictures`、`~/Downloads`、`~/Desktop`（含中文目录名）中最多 6 张图片，可选“无”；每张壁纸显示为裁切后的缩略图卡片，当前壁纸带高亮描边；点“＋ 添加壁纸”会打开内置图片浏览器（同样带缩略图），可以逐级浏览整个文件系统，支持 PNG / JPG / JPEG / WEBP / BMP / GIF，点击图片立即应用并写入配置。壁纸会被压暗以保持 HUD 可读性。
- **虚拟键盘**：开 / 关。
- **光标样式**：默认（空心箭头）/ 白色 / 实心。
- **按键动效**（键帽为近黑底 + 高亮绿描边 + 明亮绿字，按下时整键变绿）：
  - `标准`：按下立即填充，松开后淡出；
  - `脉冲`：按住时呼吸发光并有扩散描边；
  - `流光`：一波高亮在键盘上扫过，叠加按键高亮；
  - `关闭`：不做动画。
- **音效**：开 / 关（点击、按键、开关的短音效，按系统语言无关的合成音）。
- **界面缩放**：`自动` / `100%` / `125%` / `150%` / `200%`。自动模式以 1280×800 为设计画布按 `min(宽/1280, 高/800)` 等比缩放（1280×800 为 100%，1920×1080 约 135%，3840×2160 约 270%），外框与内部字体、卡片同步放大；切换后立即生效。
- **运行时跟随 VNC 窗口尺寸**：在 QEMU/virtio-gpu 虚拟机中拖动或最大化 VNC 客户端窗口时，服务端会转发 `SetDesktopSize` 请求（TigerVNC 日志里的 `SetDesktopSize failed: 4` 是 QEMU 的 “Request forwarded”，并非失败），HUD 每 400 ms 探测连接器并自动切换到新的首选分辨率，外框与内容随窗口同步放大；`--mode WxH` 可固定分辨率并关闭自动跟随。

### 图标
- 以两列网格列出所有可自定义的组件图标（启动徽标、顶栏标识、显示桌面、网络、音量/静音、电池/充电、通知/免打扰、设置、电源、回收站、主目录、窗口最小化/最大化/关闭、通用窗口），已覆盖的图标会高亮显示文件名和 **清除** 按钮。
- 点击任意组件打开内置图片选择器（默认从 `~/.config/blackk-ui/icons/` 开始，若目录不存在则从主目录开始），支持 PNG / SVG / JPG / JPEG / WEBP / BMP / GIF，点击图片立即应用并写入 `settings.conf`；点 **清除** 恢复系统绘制的默认图标。
- 图标按原始宽高比缩放居中，保留图片自身颜色；因此可以用任意彩色或单色 SVG/PNG 替换。
- 也可以不打开设置面板，直接编辑配置或用命令修改（见下方“自定义组件图标”），桌面会在约 1 秒内自动重载图标并弹出提示。

## 8. 地球仪与威胁地图

- 本机大致位置按以下顺序确定（后台线程每 300 秒刷新一次，不涉及 GPS/Wi-Fi 定位）：
  1. 环境变量 `BLACKK_LAT` / `BLACKK_LON` 优先；
  2. 否则通过公网 IP 请求明文 HTTP 的 `ip-api.com`（`fields=status,lat,lon,city,country`，连接超时 2 秒、读取超时 3 秒），返回城市/国家级别的大致坐标；
  3. 上述都失败时按系统时区 UTC 偏移估算经度（`经度 = 偏移小时 × 15°`）、纬度固定为 0，标签取 `/etc/timezone` 或 `TZ`。
  也可以用环境变量强制指定：
  ```bash
  BLACKK_LAT=39.9 BLACKK_LON=116.4 blackk-ui ...
  ```
- 地球上会绘制本机位置标记与到连接对端的流星连线；不希望显示时可在 `设置 → 界面 → 地球仪位置` 选择 **隐藏**（`globe_location=false`），此时只保留对端节点标记，不显示本机位置、连线与坐标/城市标签。
- **点击地球**打开威胁地图：Robinson 投影（圆弧外轮廓、南北极压平）世界地图，包含：
  - 15° 经纬网、Natural Earth 50m 海岸线；
  - DDoS 攻击流星（拖尾 + 目标冲击环）、`YOU` 标记；
  - 右侧实时攻击列表（来源 → 目标、类型、时间）；
  - 数据源署名：Radware、NETSCOUT、SOCRadar、Digital Attack Map、Cloudflare Radar、Flowtriq。
- **数据模式**：程序每 20 秒尝试通过 `curl` 拉取 Radware 公开接口；成功时标记 `LIVE`，否则使用本地模拟攻击流并标记 `SIMULATED · OFFLINE`（模拟数据仅用于视觉演示）。
- `Esc` 或右上角 `✕` 关闭。

## 9. 登录界面

- 以 root 运行服务时，开机进入系统登录界面（display-manager 风格）；`Super + A` / `Super + L`、状态栏锁按钮或设置“立即锁定”也会回到登录界面；设置里的自动锁屏也会在空闲超时后回到这里。
- 支持任意本地账号：`Tab` / 点击切换“用户名 / 密码”，`Esc` 清空当前字段，`Enter` 登录；用户名默认填入 `BLACKK_DEFAULT_USER`（或第一个普通用户），也可以改成 `root` 或其他普通用户。卡片中的 `USERS` 快捷标签列出本机普通用户，点击即可填入用户名。
- 密码由 PAM（`login` / `su`）验证，失败会提示“密码错误”并累计次数；会话期间输入会被捕获，不会传给底层应用。
- 登录成功后，HUD 重新加载该用户的设置、壁纸、文件与应用列表；之后启动的终端（`su -l`）、图形应用与文件打开器都以该用户身份运行。切换到 root 时直接以 root 身份运行。`--no-login` 可在调试时跳过登录界面。

## 10. 配置文件

路径：`~/.config/blackk-ui/settings.conf`，格式为 `key=value`，保存设置时自动写入。

| 键 | 说明 | 示例 / 可选值 |
| --- | --- | --- |
| `fps_cap` | 交互帧率上限 | `60` |
| `idle_fps` | 空闲帧率 | `20` |
| `bars` | 状态栏所在边，逗号分隔 | `bottom` / `top,bottom,left,right` |
| `pinned` | 固定应用名称，逗号分隔（最多 8） | `Firefox,Thunar` |
| `cursor_scale` | 光标缩放 | `1.0` / `1.25` / `1.5` |
| `cursor_style` | 光标样式 | `默认` / `白色` / `实心` |
| `lock_on_start` | 启动即锁屏 | `true` / `false` |
| `window` | 上次窗口几何 `x,y,w,h` | `0,0,1000,800` |
| `window_maximized` | 上次是否最大化 | `true` / `false` |
| `accent` | 强调色 | `绿色` / `青色` / `蓝色` / `琥珀` / `品红` |
| `wallpaper` | 壁纸图片路径（PNG / JPG / JPEG / WEBP / BMP / GIF） | `/home/kali/Pictures/a.jpg` |
| `keyboard` | 虚拟键盘 | `true` / `false` |
| `key_effect` | 按键动效 | `标准` / `脉冲` / `流光` / `关闭` |
| `sound` | 音效 | `true` / `false` |
| `sound_pack` | 音效风格 | `合成` / `复古` / `柔和` / `自定义` |
| `terminal_external` | 终端类应用改用外部终端 | `true` / `false` |
| `terminal_bg` | 内置终端背景 | `默认` / `纯黑` / `磨砂` / `壁纸` |
| `terminal_alpha` | 内置终端壁纸透明度（5–100，%） | `40` |
| `cursor_animation` | 位图光标动态（光晕/脉冲/闪烁） | `true` / `false` |
| `window_effects` | 窗口圆角、投影与开启动画 | `true` / `false` |
| `dnd` | 免打扰模式（不弹出通知浮窗、不计数） | `true` / `false` |
| `auto_lock` | 空闲自动锁屏时间（分钟，0 关闭） | `0` / `1` / `5` / `10` / `15` / `30` |
| `workspace` | 上次使用的工作区（0–3） | `0` |
| `ui_scale` | 界面缩放 | `自动` / `100%` / `125%` / `150%` / `200%` |
| `pointer_speed` | 指针速度倍率（0.4–2.5） | `1.0` / `1.5` |
| `touchpad_scroll` | 触控板双指滚动 | `true` / `false` |
| `touchpad_natural` | 触控板自然滚动（反向） | `true` / `false` |
| `touchpad_tap` | 触控板轻点点击 | `true` / `false` |
| `icon.<组件>` | 自定义组件图标图片路径（空值表示使用默认图标） | `icon.wifi=icons/wifi.svg` |

### 自定义组件图标

组件图标通过 `icon.<槽位>=<路径>` 配置，路径支持绝对路径、`~/...`、`$HOME/...`，相对路径相对于配置目录 `~/.config/blackk-ui/`。推荐把图标放在 `~/.config/blackk-ui/icons/` 下。

可用的槽位（`blackk-ui --icons` 可随时列出当前值）：

| 槽位 | 组件 |
| --- | --- |
| `logo` | 状态栏左上角启动徽标（默认 Kali 图标） |
| `brand` | 顶栏 `BLACK//K` 标识 |
| `show_desktop` | 显示桌面按钮 |
| `wifi` | 状态栏网络图标（有线/Wi-Fi 共用） |
| `volume` / `volume_muted` | 音量 / 静音图标 |
| `battery` / `battery_charging` | 电池 / 充电电池图标 |
| `bell` / `bell_dnd` | 通知 / 免打扰图标 |
| `gear` | 设置齿轮 |
| `power` | 电源按钮（状态栏与电源菜单共用入口图标） |
| `trash` / `home` | 应用栏回收站 / 主目录快捷方式 |
| `win_min` / `win_max` / `win_close` | 应用窗口右上角最小化 / 最大化 / 关闭按钮 |
| `window` | 未匹配到应用图标时的通用窗口图标 |

```bash
# 查看所有槽位与当前覆盖
blackk-ui --icons

# 命令行设置（可一次设置多个；运行中的桌面会自动重载）
blackk-ui --set icon.wifi=icons/wifi.svg icon.gear=/home/me/pics/gear.png

# 清除某个覆盖，恢复默认图标
blackk-ui --set icon.gear=

# 也可以直接写配置文件
echo 'icon.brand=icons/brand.svg' >> ~/.config/blackk-ui/settings.conf
```

- 图片格式：PNG / SVG / JPG / JPEG / WEBP / BMP / GIF；SVG 会栅格化到 64px，位图超过 256px 会自动缩小。
- 覆盖 `volume_muted` / `battery_charging` / `bell_dnd` 时可单独替换对应状态，未设置时回退到该组件的普通图标（如 `volume`、`battery`、`bell`）。
- 加载失败会在 `journalctl -u blackk-ui` 中输出 `[icons] cannot load icon.<槽位>`，桌面继续显示默认图标；在设置 → 图标 里会保留原值，可点 **清除** 或 `--set icon.<槽位>=` 重置。
- `设置 → 图标` 页面与 `恢复默认` 都会更新同一份配置；外部修改文件后桌面约 1 秒内生效，无需重启服务。

其他目录：

- 生成的音效缓存：`~/.cache/blackk-ui/sfx/{tick,click,toggle}.wav`
- 壁纸自动列表目录：`~/Pictures`、`~/Downloads`、`~/Desktop`（含 `图片`、`下载`、`桌面`）下的 PNG / JPG / JPEG / WEBP / BMP / GIF
- 壁纸解码失败会弹出通知，并在下次启动时重试

## 11. 常见问题

**黑屏 / 无法启动**
- 需要 `video`、`input` 组权限或 root；服务单元里已声明 `SupplementaryGroups=video input tty`。
- 确认 `logind` 正常运行，且没有其他程序占用目标 VT / DRM master。
- 查看 `journalctl -u blackk-ui -n 100` 的输出。

**中文显示为方块**
- 系统需安装任意一种 CJK 字体：`DroidSansFallbackFull.ttf`、`NotoSansCJK-Regular.ttc`、`wqy-microhei.ttc`。

**图形应用（Firefox 等）打不开**
- 需要安装 `Xwayland`、`openbox`、`xcompmgr`。

**OBS 录屏黑屏 / 找不到可采集的屏幕**
- HUD 会额外启动一个 Xvfb 镜像显示（默认 `:1`，实际值见 `/tmp/blackk-mirror-display`，需要安装 `xvfb`），把合成后的完整桌面逐帧写入该 X 显示。
- OBS 中依次添加 **屏幕采集 (XSHM)** → 打开 **高级设置** → **X Server** 填 `/tmp/blackk-mirror-display` 里的值（通常为 `:1`），**Display** 选 `0` 即可看到完整 HUD 桌面。
- 声音在 OBS 中添加 **音频输出采集 (PulseAudio)** 即可（HUD 启动的 OBS 已指向登录用户的 `/run/user/<uid>`，通过 PipeWire-Pulse / PulseAudio 采集）。
- OBS 的 Wayland / PipeWire 屏幕采集（xdg-desktop-portal ScreenCast）仍不可用；请使用上面的 XSHM 屏幕采集。

**拖动窗口边缘后内容不缩放**
- 依赖 `xdotool`；确认 `xdotool windowsize <id> <w> <h>` 可正常执行。

**威胁地图一直是 SIMULATED**
- 当前网络无法访问 Radware 接口，或系统缺少 `curl`；这是预期的离线回退。

**WiFi 列表为空 / 无法连接**
- 需要安装 NetworkManager 并提供 `nmcli`；确认 `nmcli device` 中有 `wifi` 类型设备。
- 无线网卡被 `rfkill` 关闭时先执行 `sudo rfkill unblock wifi`，再点面板中的“刷新”。

**没有音效**
- 先确认设置 → 外观 → 音效为“开”。
- 音效由程序合成到 `~/.cache/blackk-ui/sfx`，再通过 `pw-play` / `paplay` / `aplay` 等播放；缺少播放器或没有声卡时静默。
- 虚拟机已在 `run-vm.sh` 中配置 Intel HDA 声卡并桥接到宿主机 PipeWire（`-audiodev pa`）；若无声音，检查宿主机音量、`wpctl status` 中的 Sink，以及虚拟机内 `wpctl status` 是否检测到“内置音频”。

**自定义图标没生效 / 仍是默认图标**
- 运行 `blackk-ui --icons` 检查槽位名和路径是否正确；相对路径相对于 `~/.config/blackk-ui/`（例如 `icons/wifi.svg`）。
- 确认图片是 PNG / SVG / JPG / JPEG / WEBP / BMP / GIF 之一，并能正常打开；查看 `journalctl -u blackk-ui | grep icons` 是否有加载错误。
- 用 `blackk-ui --set icon.<槽位>=<路径>` 修改后等待约 1 秒，桌面会自动重载并弹出“已应用外部图标配置”提示。

**鼠标不动 / 光标卡住**
- 确认输入设备在 `/dev/input/event*` 且属于 `input` 组；VNC 环境下需要 VMMouse 绝对坐标支持。
- 热插拔设备会在约 1.5 秒内自动发现；如果新接的键盘/鼠标仍无效，查看日志 `journalctl -u blackk-ui | grep input`。

**登录后所有图形应用都打不开**
- 查看日志和通知中心中的“依赖缺失”提示，或执行 `./packaging/install.sh --check`；常见原因是缺 `Xwayland`、`openbox`、`xcompmgr`、`xdotool`。
- 若系统原本运行 Xorg/lightdm，安装器默认会自动停止并禁用原显示管理器、移除 `display-manager.service` 并设置 `graphical.target` 为默认目标；重新安装或执行 `sudo /usr/local/bin/blackk-ui-uninstall` 可恢复原有显示管理器。

## 12. 已知限制

- 仅支持单个 DRM 显示器/连接器与单一 X11（Xwayland）显示；暂无多显示器布局、分辨率/旋转图形设置界面（可用 `--mode WxH` 启动，或 `--set ui_scale=...` 调 UI 缩放）。
- 未实现 xdg-desktop-portal ScreenCast/ScreenShare；Firefox 等浏览器共享屏幕不可用，但 OBS 可使用上面的 Xvfb 镜像 + XSHM 屏幕采集。
- 第三方应用仅支持 X11（通过 Xwayland），原生 Wayland 客户端与 Flatpak portal 集成不可用。
- 自定义图标针对 HUD 自身的 18 个组件槽位（见 设置 → 图标 / `icon.<槽位>`）；应用图标仍来自 `.desktop` 与系统图标主题。
- 没实现 libinput 手势（三指/四指手势、触控板加速度曲线）；触控板提供基础移动、双指滚动、自然滚动、轻点点击，指针速度与触控板开关可在 设置 → 输入 中调整。
- 键盘布局固定为 US，未实现多布局切换与 XKB 键位；输入法取决于 `/etc/environment` 中的 `GTK_IM_MODULE`/`QT_IM_MODULE` 变量及自启动的 fcitx/ibus。
- 没有图形化的麦克风切换、蓝牙/打印机设置界面；多输出设备可在状态栏托盘弹窗点击输出设备名循环切换（PipeWire/PulseAudio），蓝牙/打印机可通过已支持的第三方托盘程序（如 `nm-applet`、`blueman-applet`）或系统命令行工具管理。

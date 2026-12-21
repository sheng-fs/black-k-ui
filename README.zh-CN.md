<div align="center">

# BLACK//K UI · 布莱克/客

**面向 Linux 的全屏科幻 HUD 桌面 —— Rust + egui，CPU 软件光栅化后直接输出到 DRM/KMS。**

[English](README.md) · **简体中文** · [日本語](README.ja.md) · [한국어](README.ko.md) · [Español](README.es.md)

[![Rust](https://img.shields.io/badge/Rust-1.85%2B-dea584?logo=rust\&logoColor=white)](https://www.rust-lang.org/)
[![egui](https://img.shields.io/badge/UI-egui-2f8f5b)](https://github.com/emilk/egui)
[![Renderer](https://img.shields.io/badge/Renderer-CPU%20software-6e6e6e)](#技术栈)
[![DRM/KMS](https://img.shields.io/badge/Display-DRM%2FKMS-blue)](#技术栈)
[![Wayland](https://img.shields.io/badge/Compositor-Wayland-orange)](https://wayland.freedesktop.org/)
[![Xwayland](https://img.shields.io/badge/X11-Xwayland-yellow)](#技术栈)
[![systemd](https://img.shields.io/badge/Service-systemd-111111?logo=systemd\&logoColor=white)](#技术栈)
[![Platform](https://img.shields.io/badge/Platform-Linux-informational?logo=linux\&logoColor=white)](#)
[![License](https://img.shields.io/badge/License-GPL--3.0-blue)](LICENSE)
[![Version](https://img.shields.io/badge/version-0.5.1-blue)](#)
[![Status](https://img.shields.io/badge/Status-active-success)](#)

</div>

***

## 运行状态

<div align="center">

![BLACK//K UI 运行中](preview-running.png)

*实际运行画面：左侧系统 / 文件 / 内存 / 启动器，中间真实 shell，右侧地球仪 + CPU + 进程 + 流量，底部虚拟键盘与状态栏。*

</div>

***

<a id="技术栈"></a>

## 技术栈

| 层次     | 技术                                                                                                                  |
| :----- | :------------------------------------------------------------------------------------------------------------------ |
| 语言     | **Rust**（edition 2024）                                                                                              |
| UI 与布局 | **egui** —— 只作为绘制/布局层，不启用 OpenGL 后端                                                                                 |
| 渲染     | **自研 CPU 光栅化器**（`src/ui/render/software.rs`），或 **EGL/GLES3 GPU 渲染器**（`src/ui/render/gpu.rs`，运行时 `dlopen`，自动选择并支持回退） |
| 显示     | **DRM/KMS dumb buffer**（XRGB8888）；GPU 后端先渲染到 FBO，再经同一输出上屏                                                           |
| 会话与设备  | **systemd-logind** D-Bus（`TakeDevice`，VT 切换时暂停/恢复）                                                                  |
| 合成器    | 进程内置 **Wayland server + Xwayland + openbox + xcompmgr**；应用窗口带圆角、投影与开启动画                                             |
| 终端     | **portable-pty + vte**，自研屏幕缓冲区                                                                                      |
| 指标采集   | **sysinfo** + `/proc`（CPU、内存、负载、进程、套接字）                                                                             |
| 音效     | 程序化生成 **WAV** + `pw-play` / `paplay` / `aplay` / `ffplay` / `mpv`                                                   |
| 服务     | **systemd** 单元，占用 `tty1`，PAM 会话                                                                                     |

***

## 功能特性

| 模块      | 能力                                                                                                                          |
| :------ | :-------------------------------------------------------------------------------------------------------------------------- |
| HUD 桌面  | 系统信息、文件、内存、启动器、终端、地球仪、CPU / 进程 / 流量面板、虚拟键盘                                                                                  |
| 应用栏     | 左下快捷方式栏：默认浏览器 / 回收站 / 主目录；拖动图标排序，把开始菜单或状态栏里的应用图标拖进来即可添加                                                                     |
| 状态栏     | 上 / 下 / 左 / 右任选并可多条；工作区切换、固定应用、纯图标任务按钮、真实音量/电量图标、通知铃铛、时钟（点击弹日历）、电源                                                          |
| 应用搜索与运行 | 单独按 `Win`（`Super`）打开开始菜单，输入即过滤，`↑`/`↓` 选择，`Enter` 启动；`Alt+F2` 或在查询框输入 `>` 直接运行命令；左侧分类跟随系统菜单（Kali 01–17 分组，其余按 XDG 分类）       |
| 工作区与窗口  | 4 个虚拟桌面（`Super+1..4` 切换，`Super+Shift+1..4` 移动窗口）、`Alt+Tab` 窗口切换器、拖到边缘吸附并实时预览、`Super+方向键` 吸附/最大化/还原、双击标题栏最大化、`Super+D/M/Q/E` |
| 托盘与 OSD | 网卡/IP 与速率、真实音量与静音（PipeWire / PulseAudio / ALSA，多输出设备可点击设备名循环切换）、亮度滑块（无背光时软件调光）、电池/电源状态、运行应用列表；状态栏网络图标区分有线/Wi-Fi；滑块可拖动或滚轮调节，媒体键显示 OSD |
| 第三方托盘与自启动 | 实现 `org.kde.StatusNotifierWatcher` 与 DBusMenu；PortalAutoLogin、nm-applet、blueman-applet 等 AppIndicator 托盘图标显示在状态栏铃铛左侧并可点击菜单；登录后按 XDG 规范执行 `~/.config/autostart` 与 `/etc/xdg/autostart` |
| 输入 | evdev 键盘/鼠标/触控板；热插拔自动发现新 USB/蓝牙键鼠；CapsLock/Ctrl/Shift/Alt；触控板单指移动、双指滚动、轻点点击，可在设置中调指针速度、自然滚动与开关；终端支持鼠标选区、`Ctrl+Shift+C/V` 与 X11 剪贴板互通 |
| 通知      | 支持 D-Bus `org.freedesktop.Notifications`（`notify-send` 与各类应用）、右上角浮窗、消息中心与免打扰；时钟点击弹出月历                                       |
| 任务管理器   | 点 `CPU // LOAD` 启动系统自带任务管理器（`xfce4-taskmanager`、`gnome-system-monitor` 等），缺失时回退内置面板                                         |
| WiFi    | 点网络图标：扫描、选择 SSID、输入密码连接（`nmcli`），结果写入通知中心                                                                                   |
| 电源菜单    | 挂起（先锁屏，唤醒需密码）/ 重启 / 关机 / 注销 / 取消，重启与关机带二次确认；电源按钮固定最右侧                                                                                 |
| 威胁地图    | 点地球仪打开 Robinson 投影世界地图，流星式 DDoS 攻击；离线自动降级为模拟数据                                                                              |
| 终端      | 真实 PTY + `vte`，兼容 `fastfetch`、`htop` 等 ANSI 程序；菜单里的命令行应用（`Terminal=true`）直接在这个终端里运行                                         |
| X11 应用  | 内置合成器 + Xwayland + openbox；拖动、边缘缩放、最小化 / 最大化 / 关闭；圆角、投影与开启动画                                                                |
| 抓屏与录制   | `PrintScreen` 全屏截图、`Shift+PrintScreen` 拖动选区截图、`Super+R` 调 ffmpeg 录屏（顶栏 REC 指示），也支持命令行 `--screenshot` / `--record`；额外启动 Xvfb 镜像屏供 OBS「屏幕采集 (XSHM)」录制完整桌面与 PulseAudio 声音 |
| 登录与会话 | PAM 登录/解锁/切换用户；`Super+L` 锁屏；注销会终止该用户全部进程、清理窗口/终端/壁纸并回到干净登录界面；登录时启用 systemd 用户管理器与 linger、继承 locale/`/etc/environment`、运行 `xdg-user-dirs-update` 与自启动 |
| 设置      | 类桌面设置应用界面：侧栏图标分类（性能 / 界面 / 会话 / 输入 / 外观 / 图标）、圆角卡片与说明、开关/分段控件、大号清晰字体（修复字体采样模糊）；最高 240 FPS、窗口特效、光标动态、状态栏布局、地球仪位置显示/隐藏、锁屏、自动锁屏、终端背景与外部终端、指针速度、触控板滚动/自然滚动/轻点、强调色、壁纸（可添加，支持 PNG/JPG/WEBP/BMP/GIF）、位图光标（三种配色/尺寸）、按键动效、音效、界面缩放；**组件图标自定义**（18 个槽位，支持 PNG/SVG/JPG/WEBP/BMP/GIF，设置面板选图或 `blackk-ui --set icon.<槽位>=<路径>`，外部修改自动重载）；底部显示分辨率/版本与一键恢复默认（二次确认）    |
| 登录界面    | PAM 认证任意系统账号（root 或普通用户），可编辑用户名与密码并提供用户快捷切换，`Super+L` / `Super+A` 锁定；登录后终端、应用与文件浏览器都以该用户身份运行                                |
| 国际化     | 界面跟随系统 locale（`zh*` → 中文，其余英文）                                                                                              |

***

## 界面预览

|            桌面总览            |              威胁地图              |
| :------------------------: | :----------------------------: |
| ![桌面](preview-desktop.png) | ![威胁地图](preview-threatmap.png) |

|             设置面板            |           电源菜单           |
| :-------------------------: | :----------------------: |
| ![设置](preview-settings.png) | ![电源](preview-power.png) |

|           开机动画          |          125% 缩放          |
| :---------------------: | :-----------------------: |
| ![开机](preview-boot.png) | ![缩放](preview-ui-125.png) |

***

## 快速开始

### 构建

```bash
cargo build --release
```

需要 Rust 1.85+（edition 2024）。

### 推荐：先把脚本和安装包下载到本地，再在纯文本终端部署

在可以访问 GitHub 的环境（图形桌面终端或浏览器）里，把安装脚本和同版本安装包一起下载到主目录：

```bash
wget -qO ~/blackk-ui-install.sh https://github.com/sheng-fs/black-k-ui/releases/download/v0.5.1/blackk-ui-install.sh
wget -qO ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz https://github.com/sheng-fs/black-k-ui/releases/download/v0.5.1/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz
```

也可以从 Release 页面 Assets 用浏览器把这两个文件下载到 `~/` 或 `~/Downloads`。

然后按 `Ctrl+Alt+F2` 切换到纯文本终端，用你的账号登录，解压并部署：

```bash
tar -xzf ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz -C ~
sudo sh ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu/install.sh
```

安装包已经在本地，这一步不需要在文本终端里访问 GitHub。也可以直接运行脚本，它会自动查找 `~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz`（以及脚本所在目录、`~/Downloads`、当前目录）并跳过下载：

```bash
sudo bash ~/blackk-ui-install.sh
```

`install.sh` 会安装缺失依赖、停止并禁用 LightDM/GDM/SDDM、启用 `blackk-ui.service`；若本地找不到安装包，脚本才会联网下载。完成后重启：

```bash
sudo reboot
```

> **重要**：不要在 XFCE 等图形桌面的终端里直接运行安装脚本。安装过程会停止 LightDM/GDM/SDDM 并关闭当前图形会话，导致安装被中途终止、重启后没有登录界面。脚本检测到图形环境变量或伪终端也会拒绝执行；请按提示切到纯文本终端（tty2 等）再运行。

### 备选：在纯文本终端直接在线安装（wget + tar + 自动安装依赖）

如果文本终端本身可以正常访问 GitHub，也可以一条命令完成下载、解压和安装：

```bash
wget -qO ~/blackk-ui.tar.gz https://github.com/sheng-fs/black-k-ui/releases/download/v0.5.1/blackk-ui-0.5.1-x86_64-unknown-linux-gnu.tar.gz \
  && tar xzf ~/blackk-ui.tar.gz -C ~ \
  && sudo ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu/install.sh \
  && rm -rf ~/blackk-ui.tar.gz ~/blackk-ui-0.5.1-x86_64-unknown-linux-gnu
```

此方式同样必须在纯文本终端执行。也可以直接通过 raw GitHub 在线执行（内容与 Release 中的 `blackk-ui-install.sh` 相同）：

```bash
wget -qO- https://raw.githubusercontent.com/sheng-fs/black-k-ui/main/packaging/install-online.sh | sudo bash
```

### 一键退回安装前的系统

卸载 BLACK//K、恢复被替换的原显示管理器和默认启动目标，并重启：

```bash
sudo /usr/local/bin/blackk-ui-uninstall && sudo reboot
```

个人设置保存在 `~/.config/blackk-ui` 不会被删除；如需连同设置一起清理，可在卸载后执行 `rm -rf ~/.config/blackk-ui`。若卸载脚本不在 PATH 中，可在解压目录执行 `sudo ./uninstall.sh`。

`install.sh` 默认即为完整一键部署：自动通过 apt/dnf/pacman 安装缺失依赖（Xwayland、openbox、xcompmgr、xdotool、Xvfb、xclip、ffmpeg、NetworkManager、PipeWire、CJK 字体、curl、libpam、EGL/GLES 等）；停止并禁用原有的 lightdm/gdm/sddm、移除 `display-manager.service`；将 `graphical.target` 设为默认启动目标，把 BLACK//K 设为默认桌面环境并启用 `blackk-ui.service`，重启后直接从引导进入 BLACK//K 用户登录界面。`--install-deps` / `--replace-dm` 仍可显式传入（现已默认开启），需要保留原显示管理器或跳过依赖时使用 `--keep-dm` / `--skip-deps`。其他选项：`--prefix DIR`、`--user NAME`、`--vt /dev/ttyN`、`--card /dev/dri/cardN`、`--mode WxH`、`--check`、`--no-service`。`sudo /usr/local/bin/blackk-ui-uninstall`（或包内 `sudo ./uninstall.sh`）会移除服务与二进制、恢复被替换的显示管理器和原启动目标，并保留 `~/.config/blackk-ui` 里的个人设置。

### 命令行设置

```bash
blackk-ui --version
blackk-ui --print-settings
blackk-ui --set fps_cap=120 terminal_bg=壁纸 sound_pack=复古
blackk-ui --set pointer_speed=1.5 touchpad_natural=true
blackk-ui --icons
blackk-ui --set icon.wifi=icons/wifi.svg icon.gear=/path/gear.png
blackk-ui --set icon.gear=
```

### 安装为桌面服务

```bash
sudo install -m755 target/release/blackk-ui /usr/local/bin/blackk-ui
sudo install -m644 packaging/blackk-ui.service /etc/systemd/system/blackk-ui.service
sudo systemctl daemon-reload
sudo systemctl enable --now blackk-ui
```

服务单元以 `root` 运行在 `tty1`：登录界面通过 PAM 验证任意系统账号，并以
登录用户的身份启动终端、应用和文件打开器。`Environment=BLACKK_DEFAULT_USER`
决定登录界面预填的账号；其他发行版可调整 `ExecStart` / `TTYPath`。

### 手动运行

```bash
sudo ./target/release/blackk-ui --vt /dev/tty1 --card /dev/dri/card0
```

| 参数                                    | 说明                                         |
| :------------------------------------ | :----------------------------------------- |
| `--card <path>`                       | DRM 设备，默认 `/dev/dri/card0`                 |
| `--vt <path>`                         | 接管的虚拟终端，默认 `/dev/tty1`                     |
| `--no-vt`                             | 不切换 `KD_GRAPHICS`（调试用）                     |
| `--seconds <n>`                       | 运行 n 秒后自动退出（冒烟测试）                          |
| `--renderer auto\|gpu\|software`      | 选择渲染后端（`auto` 优先 GPU，失败回退软件）               |
| `--gpu-probe`                         | 探测 DRM 节点上的 EGL/GBM，打印驱动信息后退出              |
| `--no-login`                          | 以 root 启动时跳过登录界面（调试用）                      |
| `--screenshot <png>`                  | 保存一帧合成画面后退出（`--screenshot-delay <s>`，默认 5） |
| `--record <mp4>` / `--record-fps <n>` | 运行期间用 ffmpeg 录制桌面                          |

运行依赖（`./install.sh --check` 可一键检查，`./install.sh` 默认会自动安装）：

- `Xwayland`、`openbox`、`xcompmgr` —— 运行图形应用（必需）
- `xdotool` —— X11 窗口移动 / 缩放（必需）
- `dbus-daemon` —— 桌面会话总线、通知与第三方托盘（必需）
- `libpam.so.0`、systemd-logind —— 登录验证、DRM 授权、VT 切换、会话暂停/恢复（必需）
- `xclip` —— 内置终端与 X11 应用之间的剪贴板复制/粘贴
- `Xvfb` —— OBS Studio 的 X11 镜像显示（`/tmp/blackk-mirror-display`）
- `ffmpeg` —— 内置录屏（`Super+R` / `--record`）
- `nmcli`（NetworkManager）—— WiFi 扫描与连接；可配合自启动的 `nm-applet`
- `wpctl` / `pactl` / `amixer` 之一 + PipeWire/PulseAudio —— 音量控制与 OBS 音频采集
- `pw-play` / `paplay` / `aplay` / `ffplay` / `mpv` / `play` —— UI 音效
- `xfce4-taskmanager` / `gnome-system-monitor` —— 系统任务管理器（缺失时用内置面板）
- `curl` —— 在线威胁源；`fonts-noto-cjk` 等 CJK 字体 —— 中文显示

***

## 构建检查

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo build --release
```

> 当前代码树三条命令全部通过，零告警。

***

<a id="problems_and_diagnostics"></a>

## 问题与诊断（Problems and Diagnostics）

| 现象               | 排查                                | 处理                                                          |
| :--------------- | :-------------------------------- | :---------------------------------------------------------- |
| 黑屏 / 无法启动        | `journalctl -u blackk-ui -n 100`  | 确认 `video` / `input` 组权限；没有其他程序占用 VT / DRM                  |
| 中文显示为方块          | `fc-list :lang=zh`                | 安装 `NotoSansCJK`、`DroidSansFallback` 或 `wqy-microhei`       |
| 黑屏 / 无法接管显示 | `./packaging/install.sh --check` | 确认存在已连接的 `/dev/dri/cardN`；安装器默认会替换 lightdm/gdm/sddm 并设置 `graphical.target`；不要用 `--keep-dm` 与 Xorg 同时抢占 DRM |
| 图形应用打不开          | `echo $DISPLAY`                   | 安装 `Xwayland`、`openbox`、`xcompmgr`；查看 `/tmp/blackk-app.log` 与登录后的“依赖缺失”通知 |
| OBS 录屏黑屏 / 找不到屏幕 | `cat /tmp/blackk-mirror-display` | 安装 `xvfb`；OBS 添加「屏幕采集 (XSHM)」→ 高级设置 → X Server 填该文件内容（通常 `:1`）；声音用 PulseAudio 输出采集 |
| 任务管理器打不开         | `pgrep -af taskmanager`           | 安装系统任务管理器；查看 `/tmp/blackk-app.log`；内置面板会兜底                  |
| WiFi 列表为空        | `nmcli device`                    | 确认存在 `wifi` 设备；`sudo rfkill unblock wifi` 后点“刷新”            |
| 威胁地图一直 SIMULATED | `curl -I https://radware.com`     | 无外网或缺少 `curl`，属预期离线回退                                       |
| 没有音效             | `wpctl status`、`pw-play 采样.wav`   | 设置 → 外观 → 音效；虚拟机需要声卡（`run-vm.sh` 已配置 Intel HDA）             |
| 拖动窗口内容不缩放        | `xdotool windowsize <id> <w> <h>` | 安装 `xdotool`；X11 应用依赖它同步尺寸                                  |
| 鼠标不动 / 光标卡住      | `ls /dev/input/event*`            | 设备需在 `input` 组；VNC 需 VMMouse 绝对坐标                           |
| UI 语言不对          | `locale`                          | 界面跟随系统 locale（`zh*` 中文，其余英文）                                |

更多细节见 [使用说明 · 常见问题](docs/USAGE.md#11-常见问题)。

***

## 文档

| 文档                           | 内容                                    |
| :--------------------------- | :------------------------------------ |
| [使用说明](docs/USAGE.md)        | 面板、鼠标与快捷键、状态栏、设置、任务管理器、WiFi、威胁地图、配置文件 |
| [技术架构](docs/ARCHITECTURE.md) | 渲染管线、线程模型、Wayland/X11 桥接、终端、数据采集、i18n |
| [贡献指南](CONTRIBUTING.md)      | 开发环境、代码规范、提交信息、翻译流程、PR 流程             |
| [行为准则](CODE_OF_CONDUCT.md)   | 社区行为规范与处理方式                           |
| [安全策略](SECURITY.md)          | 支持版本与漏洞私密上报                           |
| [更新日志](CHANGELOG.md)         | 版本历史（当前 **v0.5.1**）                   |

***

## 目录结构

```text
src/
├── main.rs              # 入口：KMS + logind + 主循环
├── app/                 # HUD 外壳、主题、i18n、启动动画
├── modules/             # 终端 / 地球 / 威胁地图 / 键盘 / 系统 / 网络 / 文件
├── services/            # display / input / wayland / session / vt / location /
│                        # netmon / telemetry / threats / sound / settings /
│                        # apps / auth / wifi
└── ui/                  # 软件渲染器与面板、图表组件
packaging/               # systemd 服务单元
tools/wlprobe/           # Wayland 协议调试工具
docs/                    # USAGE.md / ARCHITECTURE.md
```

***

## 许可

本项目基于 [GNU General Public License v3.0](LICENSE) 开源。

本项目为独立实现，与 eDEX-UI 项目及其作者无隶属关系，仅作界面风格参考。

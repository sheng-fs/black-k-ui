<div align="center">

# BLACK//K UI · 布莱克客

**面向 Linux 的全屏科幻 HUD 桌面 —— Rust + egui，CPU 软件光栅化后直接输出到 DRM/KMS。**

[English](README.md) · **简体中文** · [日本語](README.ja.md) · [한국어](README.ko.md) · [Español](README.es.md)

[![Rust](https://img.shields.io/badge/Rust-1.85%2B-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![egui](https://img.shields.io/badge/UI-egui-2f8f5b)](https://github.com/emilk/egui)
[![Renderer](https://img.shields.io/badge/Renderer-CPU%20software-6e6e6e)](#技术栈)
[![DRM/KMS](https://img.shields.io/badge/Display-DRM%2FKMS-blue)](#技术栈)
[![Wayland](https://img.shields.io/badge/Compositor-Wayland-orange)](https://wayland.freedesktop.org/)
[![Xwayland](https://img.shields.io/badge/X11-Xwayland-yellow)](#技术栈)
[![systemd](https://img.shields.io/badge/Service-systemd-111111?logo=systemd&logoColor=white)](#技术栈)
[![Platform](https://img.shields.io/badge/Platform-Linux-informational?logo=linux&logoColor=white)](#)
[![License](https://img.shields.io/badge/License-GPL--3.0-blue)](LICENSE)
[![Version](https://img.shields.io/badge/version-0.4.0-blue)](#)
[![Status](https://img.shields.io/badge/Status-active-success)](#)

</div>

---

## 运行状态

<div align="center">

![BLACK//K UI 运行中](preview-running.png)

*实际运行画面：左侧系统 / 文件 / 内存 / 启动器，中间真实 shell，右侧地球仪 + CPU + 进程 + 流量，底部虚拟键盘与状态栏。*

</div>

---

<a id="技术栈"></a>

## 技术栈

| 层次 | 技术 |
| :--- | :--- |
| 语言 | **Rust**（edition 2024） |
| UI 与布局 | **egui** —— 只作为绘制/布局层，不启用 OpenGL 后端 |
| 渲染 | **自研 CPU 光栅化器**（`src/ui/render/software.rs`），或 **EGL/GLES3 GPU 渲染器**（`src/ui/render/gpu.rs`，运行时 `dlopen`，自动选择并支持回退） |
| 显示 | **DRM/KMS dumb buffer**（XRGB8888）；GPU 后端先渲染到 FBO，再经同一输出上屏 |
| 会话与设备 | **systemd-logind** D-Bus（`TakeDevice`，VT 切换时暂停/恢复） |
| 合成器 | 进程内置 **Wayland server + Xwayland + openbox + xcompmgr**；应用窗口带圆角、投影与开启动画 |
| 终端 | **portable-pty + vte**，自研屏幕缓冲区 |
| 指标采集 | **sysinfo** + `/proc`（CPU、内存、负载、进程、套接字） |
| 音效 | 程序化生成 **WAV** + `pw-play` / `paplay` / `aplay` / `ffplay` / `mpv` |
| 服务 | **systemd** 单元，占用 `tty1`，PAM 会话 |

---

## 功能特性

| 模块 | 能力 |
| :--- | :--- |
| HUD 桌面 | 系统信息、文件、内存、启动器、终端、地球仪、CPU / 进程 / 流量面板、虚拟键盘 |
| 应用栏 | 左下快捷方式栏：默认浏览器 / 回收站 / 主目录；拖动图标排序，把开始菜单或状态栏里的应用图标拖进来即可添加 |
| 状态栏 | 上 / 下 / 左 / 右任选并可多条；工作区切换、固定应用、纯图标任务按钮、真实音量/电量图标、通知铃铛、时钟（点击弹日历）、电源 |
| 应用搜索与运行 | 单独按 `Win`（`Super`）打开开始菜单，输入即过滤，`↑`/`↓` 选择，`Enter` 启动；`Alt+F2` 或在查询框输入 `>` 直接运行命令；左侧分类跟随系统菜单（Kali 01–17 分组，其余按 XDG 分类） |
| 工作区与窗口 | 4 个虚拟桌面（`Super+1..4` 切换，`Super+Shift+1..4` 移动窗口）、`Alt+Tab` 窗口切换器、拖到边缘吸附并实时预览、`Super+方向键` 吸附/最大化/还原、双击标题栏最大化、`Super+D/M/Q/E` |
| 托盘与 OSD | 网卡/IP 与速率、真实音量与静音（PipeWire / PulseAudio / ALSA）、亮度滑块（无背光时软件调光）、电池/电源状态、运行应用列表；状态栏网络图标区分有线/Wi-Fi；滑块可拖动或滚轮调节，媒体键显示 OSD |
| 通知 | 支持 D-Bus `org.freedesktop.Notifications`（`notify-send` 与各类应用）、右上角浮窗、消息中心与免打扰；时钟点击弹出月历 |
| 任务管理器 | 点 `CPU // LOAD` 启动系统自带任务管理器（`xfce4-taskmanager`、`gnome-system-monitor` 等），缺失时回退内置面板 |
| WiFi | 点网络图标：扫描、选择 SSID、输入密码连接（`nmcli`），结果写入通知中心 |
| 电源菜单 | 挂起 / 重启 / 关机 / 注销 / 取消，重启与关机带二次确认；电源按钮固定最右侧 |
| 威胁地图 | 点地球仪打开 Robinson 投影世界地图，流星式 DDoS 攻击；离线自动降级为模拟数据 |
| 终端 | 真实 PTY + `vte`，兼容 `fastfetch`、`htop` 等 ANSI 程序；菜单里的命令行应用（`Terminal=true`）直接在这个终端里运行 |
| X11 应用 | 内置合成器 + Xwayland + openbox；拖动、边缘缩放、最小化 / 最大化 / 关闭；圆角、投影与开启动画 |
| 抓屏与录制 | `PrintScreen` 全屏截图、`Shift+PrintScreen` 拖动选区截图、`Super+R` 调 ffmpeg 录屏（顶栏 REC 指示），也支持命令行 `--screenshot` / `--record` |
| 设置 | 最高 240 FPS、窗口特效开关、夜间模式、光标动态开关、状态栏布局、锁屏、自动锁屏时间、终端背景与外部终端开关、强调色、壁纸（可添加，支持 PNG/JPG/WEBP/BMP/GIF）、位图光标（三种配色/尺寸）、按键动效、音效、界面缩放 |
| 登录界面 | PAM 认证任意系统账号（root 或普通用户），可编辑用户名与密码并提供用户快捷切换，`Super+L` / `Super+A` 锁定；登录后终端、应用与文件浏览器都以该用户身份运行 |
| 国际化 | 界面跟随系统 locale（`zh*` → 中文，其余英文） |

---

## 界面预览

| 桌面总览 | 威胁地图 |
| :---: | :---: |
| ![桌面](preview-desktop.png) | ![威胁地图](preview-threatmap.png) |

| 设置面板 | 电源菜单 |
| :---: | :---: |
| ![设置](preview-settings.png) | ![电源](preview-power.png) |

| 开机动画 | 125% 缩放 |
| :---: | :---: |
| ![开机](preview-boot.png) | ![缩放](preview-ui-125.png) |

---

## 快速开始

### 构建

```bash
cargo build --release
```

需要 Rust 1.85+（edition 2024）。

### 从发布包安装

```bash
tar xzf blackk-ui-0.4.0-x86_64-unknown-linux-gnu.tar.gz
cd blackk-ui-0.4.0-x86_64-unknown-linux-gnu
sudo ./install.sh --user "$USER"
```

`install.sh` 支持 `--prefix DIR`、`--user NAME`、`--vt /dev/ttyN`、`--card /dev/dri/cardN` 和 `--no-service`；`./uninstall.sh` 会移除服务与二进制，但保留 `~/.config/blackk-ui` 里的个人设置。任何使用 systemd 的发行版都可以这样装。

### 命令行设置

```bash
blackk-ui --version
blackk-ui --print-settings
blackk-ui --set fps_cap=120 terminal_bg=壁纸 sound_pack=复古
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

| 参数 | 说明 |
| :--- | :--- |
| `--card <path>` | DRM 设备，默认 `/dev/dri/card0` |
| `--vt <path>` | 接管的虚拟终端，默认 `/dev/tty1` |
| `--no-vt` | 不切换 `KD_GRAPHICS`（调试用） |
| `--seconds <n>` | 运行 n 秒后自动退出（冒烟测试） |
| `--renderer auto\|gpu\|software` | 选择渲染后端（`auto` 优先 GPU，失败回退软件） |
| `--gpu-probe` | 探测 DRM 节点上的 EGL/GBM，打印驱动信息后退出 |
| `--no-login` | 以 root 启动时跳过登录界面（调试用） |
| `--screenshot <png>` | 保存一帧合成画面后退出（`--screenshot-delay <s>`，默认 5） |
| `--record <mp4>` / `--record-fps <n>` | 运行期间用 ffmpeg 录制桌面 |

可选运行依赖（缺失时对应功能降级，不影响桌面启动）：

- `xdotool` —— X11 窗口移动 / 缩放
- `Xwayland`、`openbox`、`xcompmgr` —— 运行图形应用
- `nmcli`（NetworkManager）—— WiFi 扫描与连接
- `xfce4-taskmanager` / `gnome-system-monitor` —— 系统任务管理器
- `curl` —— 在线威胁源
- `pw-play` / `paplay` / `aplay` / `ffplay` / `mpv` / `play` —— UI 音效
- `ffmpeg` —— 录屏（`Super+R` / `--record`）
- `libpam.so.0` —— 登录界面密码验证
- systemd-logind —— DRM 授权、VT 切换、会话暂停/恢复

---

## 构建检查

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo build --release
```

> 当前代码树三条命令全部通过，零告警。

---

<a id="problems_and_diagnostics"></a>

## 问题与诊断（Problems and Diagnostics）

| 现象 | 排查 | 处理 |
| :--- | :--- | :--- |
| 黑屏 / 无法启动 | `journalctl -u blackk-ui -n 100` | 确认 `video` / `input` 组权限；没有其他程序占用 VT / DRM |
| 中文显示为方块 | `fc-list :lang=zh` | 安装 `NotoSansCJK`、`DroidSansFallback` 或 `wqy-microhei` |
| 图形应用打不开 | `echo $DISPLAY` | 安装 `Xwayland`、`openbox`、`xcompmgr`；查看 `/tmp/blackk-app.log` |
| 任务管理器打不开 | `pgrep -af taskmanager` | 安装系统任务管理器；查看 `/tmp/blackk-app.log`；内置面板会兜底 |
| WiFi 列表为空 | `nmcli device` | 确认存在 `wifi` 设备；`sudo rfkill unblock wifi` 后点“刷新” |
| 威胁地图一直 SIMULATED | `curl -I https://radware.com` | 无外网或缺少 `curl`，属预期离线回退 |
| 没有音效 | `wpctl status`、`pw-play 采样.wav` | 设置 → 外观 → 音效；虚拟机需要声卡（`run-vm.sh` 已配置 Intel HDA） |
| 拖动窗口内容不缩放 | `xdotool windowsize <id> <w> <h>` | 安装 `xdotool`；X11 应用依赖它同步尺寸 |
| 鼠标不动 / 光标卡住 | `ls /dev/input/event*` | 设备需在 `input` 组；VNC 需 VMMouse 绝对坐标 |
| UI 语言不对 | `locale` | 界面跟随系统 locale（`zh*` 中文，其余英文） |

更多细节见 [使用说明 · 常见问题](docs/USAGE.md#11-常见问题)。

---

## 文档

| 文档 | 内容 |
| :--- | :--- |
| [使用说明](docs/USAGE.md) | 面板、鼠标与快捷键、状态栏、设置、任务管理器、WiFi、威胁地图、配置文件 |
| [技术架构](docs/ARCHITECTURE.md) | 渲染管线、线程模型、Wayland/X11 桥接、终端、数据采集、i18n |
| [贡献指南](CONTRIBUTING.md) | 开发环境、代码规范、提交信息、翻译流程、PR 流程 |
| [行为准则](CODE_OF_CONDUCT.md) | 社区行为规范与处理方式 |
| [安全策略](SECURITY.md) | 支持版本与漏洞私密上报 |
| [更新日志](CHANGELOG.md) | 版本历史（当前 **v0.4.0**） |

---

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

---

## 许可

本项目基于 [GNU General Public License v3.0](LICENSE) 开源。

本项目为独立实现，与 eDEX-UI 项目及其作者无隶属关系，仅作界面风格参考。

<div align="center">

# BLACK//K UI

**Linux용 풀스크린 SF HUD 데스크톱 — Rust + egui, CPU 소프트웨어 래스터라이저로 DRM/KMS에 직접 출력.**

[English](README.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · **한국어** · [Español](README.es.md)

[![Version](https://img.shields.io/badge/version-0.5.0-blue)](#)
[![Rust](https://img.shields.io/badge/Rust-1.85%2B-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![egui](https://img.shields.io/badge/UI-egui-2f8f5b)](https://github.com/emilk/egui)
[![Renderer](https://img.shields.io/badge/Renderer-CPU%20software-6e6e6e)](#기술-스택)
[![DRM/KMS](https://img.shields.io/badge/Display-DRM%2FKMS-blue)](#기술-스택)
[![Wayland](https://img.shields.io/badge/Compositor-Wayland-orange)](https://wayland.freedesktop.org/)
[![Xwayland](https://img.shields.io/badge/X11-Xwayland-yellow)](#기술-스택)
[![systemd](https://img.shields.io/badge/Service-systemd-111111?logo=systemd&logoColor=white)](#기술-스택)
[![License](https://img.shields.io/badge/License-GPL--3.0-blue)](LICENSE)

</div>

---

## 실행 화면

<div align="center">

![BLACK//K UI 실행 중](preview-running.png)

*왼쪽: 시스템 / 파일 / 메모리 / 런처 · 가운데: 실제 셸 · 오른쪽: 지구본 + CPU + 프로세스 + 트래픽 · 하단: 온스크린 키보드와 상태 표시줄.*

</div>

---

<a id="기술-스택"></a>

## 기술 스택

| 계층 | 기술 |
| :--- | :--- |
| 언어 | **Rust** (edition 2024) |
| UI / 레이아웃 | **egui** — 페인터/레이아웃 계층으로만 사용, OpenGL 백엔드 없음 |
| 렌더링 | **자체 CPU 래스터라이저** (`src/ui/render/software.rs`) |
| 디스플레이 | **DRM/KMS dumb buffer** (XRGB8888), GBM/EGL 미사용 |
| 세션 / 장치 | **systemd-logind** D-Bus (`TakeDevice`, VT 전환 시 일시정지/재개) |
| 컴포지터 | 내장 **Wayland server + Xwayland + openbox + xcompmgr** |
| 터미널 | **portable-pty + vte** |
| 메트릭 | **sysinfo** + `/proc` |
| 사운드 | 생성된 **WAV** + `pw-play` / `paplay` / `aplay` / `ffplay` / `mpv` |
| 서비스 | **systemd** 유닛, `tty1`, PAM 세션 |

---

## 기능

| 영역 | 내용 |
| :--- | :--- |
| HUD 데스크톱 | 시스템 정보, 파일, 메모리, 런처, 터미널, 지구본, CPU / 프로세스 / 트래픽, 온스크린 키보드 |
| 독 | 왼쪽 아래 바로가기 모음: 기본값은 브라우저 / 휴지통 / 홈. 드래그로 순서 변경, 시작 메뉴나 상태 표시줄 아이콘을 끌어 추가 |
| 상태 표시줄 | 상 / 하 / 좌 / 우 임의 조합, 고정 앱, 작업 버튼, 트레이, 알림 벨, 시계, 전원 |
| 앱 검색 | `Win`(`Super`)만 눌러 시작 메뉴를 열고 입력으로 필터링, `Enter`로 첫 항목 실행. 분류는 시스템 메뉴(Kali 01–17 그룹 → XDG 분류)를 따름 |
| 작업 관리자 | `CPU // LOAD` 클릭 → 시스템 작업 관리자(`xfce4-taskmanager` 등) 실행, 없으면 내장 패널 |
| Wi-Fi | 네트워크 아이콘 클릭 → 스캔, SSID 선택, 비밀번호 입력(`nmcli`), 결과는 알림 센터로 |
| 전원 메뉴 | 일시정지 / 재부팅 / 종료 / 로그아웃 / 취소, 재부팅·종료는 확인 절차 |
| 위협 지도 | 지구본 클릭 → Robinson 투영 세계 지도, 유성 형태의 DDoS 공격, 오프라인 시 시뮬레이션 |
| 터미널 | 실제 PTY + `vte`, `fastfetch` / `htop` 등 ANSI 프로그램 지원. 메뉴의 콘솔 앱(`Terminal=true`)은 이 셸에서 실행 |
| X11 앱 | 내장 컴포지터 + Xwayland + openbox, 드래그·리사이즈·최소화·최대화·닫기 |
| 설정 | 최대 240 FPS, 상태 표시줄, 잠금 화면, 터미널 배경과 외부 터미널 전환, 강조색, 배경(추가 버튼, PNG/JPG/WEBP/BMP/GIF), 커서, 키 효과, 사운드, UI 배율 |
| 잠금 화면 | PAM 기반 시스템 비밀번호 인증, 시작 시 자동 잠금 지원 |
| i18n | 시스템 locale 따름 (`zh*` → 중국어, 그 외 영어) |

---

## 스크린샷

| 데스크톱 | 위협 지도 |
| :---: | :---: |
| ![데스크톱](preview-desktop.png) | ![위협 지도](preview-threatmap.png) |

| 설정 | 전원 메뉴 |
| :---: | :---: |
| ![설정](preview-settings.png) | ![전원](preview-power.png) |

| 부팅 애니메이션 | 125% 배율 |
| :---: | :---: |
| ![부팅](preview-boot.png) | ![배율](preview-ui-125.png) |

---

## 빠른 시작

```bash
cargo build --release   # Rust 1.85+ (edition 2024)
```

```bash
sudo install -m755 target/release/blackk-ui /usr/local/bin/blackk-ui
sudo install -m644 packaging/blackk-ui.service /etc/systemd/system/blackk-ui.service
sudo systemctl daemon-reload
sudo systemctl enable --now blackk-ui
```

수동 실행:

```bash
sudo ./target/release/blackk-ui --vt /dev/tty1 --card /dev/dri/card0
```

선택 의존성: `xdotool`, `Xwayland`/`openbox`/`xcompmgr`, `nmcli`, `xfce4-taskmanager`, `curl`, `pw-play` 등, `libpam.so.0`, systemd-logind.

---

## 빌드 검사

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo build --release
```

> 현재 트리는 세 명령 모두 경고 없이 통과합니다.

---

<a id="problems_and_diagnostics"></a>

## 문제와 진단 (Problems and Diagnostics)

| 증상 | 확인 | 해결 |
| :--- | :--- | :--- |
| 검은 화면 / 시작 실패 | `journalctl -u blackk-ui -n 100` | `video`/`input` 그룹 권한, VT/DRM 충돌 확인 |
| 한자가 네모로 표시 | `fc-list :lang=zh` | `NotoSansCJK`, `DroidSansFallback`, `wqy-microhei` 설치 |
| GUI 앱 실행 실패 | `echo $DISPLAY` | `Xwayland`, `openbox`, `xcompmgr` 설치, `/tmp/blackk-app.log` 확인 |
| 작업 관리자 미실행 | `pgrep -af taskmanager` | 시스템 모니터 설치, 내장 패널이 대체 |
| Wi-Fi 목록 없음 | `nmcli device` | `wifi` 장치 확인, `sudo rfkill unblock wifi` 후 새로고침 |
| 위협 지도 SIMULATED | `curl -I https://radware.com` | 네트워크/`curl` 없음 — 정상 폴백 |
| 소리 없음 | `wpctl status` / `pw-play file.wav` | 설정 → 외관 → 사운드, VM은 사운드 장치 필요 |
| 크기 조절 시 내용 미반영 | `xdotool windowsize <id> <w> <h>` | `xdotool` 설치 |
| 마우스 멈춤 | `ls /dev/input/event*` | `input` 그룹, VNC는 VMMouse 필요 |
| UI 언어가 다름 | `locale` | 시스템 locale 따름 (`zh*` → 중국어) |

---

## 문서

| 문서 | 내용 |
| :--- | :--- |
| [사용 설명](docs/USAGE.md) | 패널, 마우스/단축키, 상태 표시줄, 설정, 작업 관리자, Wi-Fi, 위협 지도, 설정 파일 |
| [기술 아키텍처](docs/ARCHITECTURE.md) | 렌더링 파이프라인, 스레드 모델, Wayland/X11 브리지, 터미널, 데이터 수집, i18n |

> 상세 문서는 현재 중국어로 작성되어 있습니다.
> 기여 안내: [CONTRIBUTING.md](CONTRIBUTING.md) · [행동 강령](CODE_OF_CONDUCT.md) · [보안 정책](SECURITY.md) · [변경 기록](CHANGELOG.md)

---

## 라이선스

[GNU General Public License v3.0](LICENSE)으로 배포됩니다.

본 프로젝트는 독립 구현이며 eDEX-UI 프로젝트와 무관합니다.

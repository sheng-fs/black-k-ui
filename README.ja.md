<div align="center">

# BLACK//K UI

**Linux 向けのフルスクリーン SF HUD デスクトップ — Rust + egui、CPU ソフトウェアラスタライズで DRM/KMS に直接出力。**

[English](README.md) · [简体中文](README.zh-CN.md) · **日本語** · [한국어](README.ko.md) · [Español](README.es.md)

[![Rust](https://img.shields.io/badge/Rust-1.85%2B-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![egui](https://img.shields.io/badge/UI-egui-2f8f5b)](https://github.com/emilk/egui)
[![Renderer](https://img.shields.io/badge/Renderer-CPU%20software-6e6e6e)](#技術スタック)
[![DRM/KMS](https://img.shields.io/badge/Display-DRM%2FKMS-blue)](#技術スタック)
[![Wayland](https://img.shields.io/badge/Compositor-Wayland-orange)](https://wayland.freedesktop.org/)
[![Xwayland](https://img.shields.io/badge/X11-Xwayland-yellow)](#技術スタック)
[![systemd](https://img.shields.io/badge/Service-systemd-111111?logo=systemd&logoColor=white)](#技術スタック)
[![Platform](https://img.shields.io/badge/Platform-Linux-informational?logo=linux&logoColor=white)](#)
[![License](https://img.shields.io/badge/License-GPL--3.0-blue)](LICENSE)
[![Version](https://img.shields.io/badge/version-0.5.1-blue)](#)
[![Status](https://img.shields.io/badge/Status-active-success)](#)

</div>

---

## 実行中の画面

<div align="center">

![BLACK//K UI 実行中](preview-running.png)

*左にシステム / ファイル / メモリ / ランチャー、中央に実際のシェル、
右に地球儀 + CPU + プロセス + 通信量、下部にオンスクリーンキーボードとステータスバー。*

</div>

---

<a id="技術スタック"></a>

## 技術スタック

| レイヤー | 技術 |
| :--- | :--- |
| 言語 | **Rust**（edition 2024） |
| UI / レイアウト | **egui**（描画・レイアウト層のみ、OpenGL バックエンドなし） |
| レンダリング | **独自 CPU ラスタライザ**（`src/ui/render/software.rs`） |
| 表示 | **DRM/KMS dumb buffer**（XRGB8888）、GBM/EGL 不使用 |
| セッション / デバイス | **systemd-logind** D-Bus（`TakeDevice`、VT 切替で一時停止/再開） |
| コンポジタ | プロセス内蔵の **Wayland server + Xwayland + openbox + xcompmgr** |
| ターミナル | **portable-pty + vte** |
| メトリクス | **sysinfo** + `/proc`（CPU、メモリ、負荷、プロセス、ソケット） |
| サウンド | 生成した **WAV** + `pw-play` / `paplay` / `aplay` / `ffplay` / `mpv` |
| サービス | **systemd** ユニット、`tty1`、PAM セッション |

---

## 機能

| 領域 | 内容 |
| :--- | :--- |
| HUD デスクトップ | システム情報、ファイル、メモリ、ランチャー、ターミナル、地球儀、CPU / プロセス / 通信パネル、キーボード |
| ドック | 左下のショートカットバー：既定はブラウザ / ゴミ箱 / ホーム。ドラッグで並べ替え、スタートメニューやステータスバーのアイコンをドラッグして追加 |
| ステータスバー | 上 / 下 / 左 / 右を任意に併用；固定アプリ、タスク、トレイ、通知ベル、時計、電源 |
| アプリ検索 | `Win`（`Super`）単独押しでスタートメニュー、入力で絞り込み、`Enter` で起動。分類はシステムのメニュー（Kali 01–17 グループ→XDG 分類）に従う |
| タスクマネージャ | `CPU // LOAD` をクリックしてシステムのタスクマネージャを起動（無い場合は内蔵パネル） |
| Wi-Fi | ネットワークアイコンからスキャン・SSID 選択・パスワード入力（`nmcli`） |
| 電源メニュー | サスペンド / 再起動 / シャットダウン / ログアウト / キャンセル（再起動・終了は確認付き） |
| 脅威マップ | 地球儀クリックで Robinson 投影の世界地図、DDoS を流星で表示。オフライン時はシミュレーション |
| ターミナル | 実 PTY + `vte`、`fastfetch` / `htop` など ANSI アプリに対応。メニューのコンソールアプリ（`Terminal=true`）はこのシェルで実行 |
| X11 アプリ | Wayland コンポジタ + Xwayland + openbox、ドラッグ・リサイズ・最小化・最大化・閉じる |
| 設定 | 最大 240 FPS、ステータスバー、ロック画面、ターミナル背景と外部ターミナル切替、アクセント色、壁紙（追加ボタン、PNG/JPG/WEBP/BMP/GIF）、カーソル、キー効果、サウンド、UI スケール |
| ロック画面 | PAM によるシステムパスワード認証、起動時ロック対応 |
| i18n | システム locale に追従（`zh*` → 中国語、それ以外は英語） |

---

## スクリーンショット

| デスクトップ | 脅威マップ |
| :---: | :---: |
| ![デスクトップ](preview-desktop.png) | ![脅威マップ](preview-threatmap.png) |

| 設定 | 電源メニュー |
| :---: | :---: |
| ![設定](preview-settings.png) | ![電源](preview-power.png) |

| 起動アニメーション | 125% スケール |
| :---: | :---: |
| ![起動](preview-boot.png) | ![スケール](preview-ui-125.png) |

---

## クイックスタート

### ビルド

```bash
cargo build --release
```

Rust 1.85+（edition 2024）が必要です。

### デスクトップサービスとしてインストール

```bash
sudo install -m755 target/release/blackk-ui /usr/local/bin/blackk-ui
sudo install -m644 packaging/blackk-ui.service /etc/systemd/system/blackk-ui.service
sudo systemctl daemon-reload
sudo systemctl enable --now blackk-ui
```

ユニットは既定で `kali` ユーザー・`tty1` を使用します。環境に合わせて
`packaging/blackk-ui.service` の `User` / `Group` / `ExecStart` を変更してください。

### 手動起動

```bash
sudo ./target/release/blackk-ui --vt /dev/tty1 --card /dev/dri/card0
```

| オプション | 説明 |
| :--- | :--- |
| `--card <path>` | DRM デバイス（既定 `/dev/dri/card0`） |
| `--vt <path>` | 使用する仮想端末（既定 `/dev/tty1`） |
| `--no-vt` | `KD_GRAPHICS` に切り替えない（デバッグ用） |
| `--seconds <n>` | n 秒後に終了（スモークテスト） |

任意のランタイム依存（無い場合は該当機能のみ低下）：

- `xdotool` — X11 ウィンドウの移動 / リサイズ
- `Xwayland`、`openbox`、`xcompmgr` — グラフィカルアプリ
- `nmcli`（NetworkManager）— Wi-Fi スキャン / 接続
- `xfce4-taskmanager` / `gnome-system-monitor` — システムタスクマネージャ
- `curl` — オンライン脅威フィード
- `pw-play` / `paplay` / `aplay` / `ffplay` / `mpv` / `play` — UI サウンド
- `libpam.so.0` — ロック画面認証
- systemd-logind — DRM 認可、VT 切替、セッション一時停止/再開

---

## ビルドチェック

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo build --release
```

> 現在のツリーでは 3 コマンドすべて警告ゼロで成功します。

---

<a id="problems_and_diagnostics"></a>

## 問題と診断（Problems and Diagnostics）

| 症状 | 確認 | 対処 |
| :--- | :--- | :--- |
| 真っ黒 / 起動しない | `journalctl -u blackk-ui -n 100` | `video` / `input` グループ権限、VT / DRM の競合を確認 |
| 中国語が豆腐になる | `fc-list :lang=zh` | `NotoSansCJK`、`DroidSansFallback`、`wqy-microhei` を導入 |
| GUI アプリが開かない | `echo $DISPLAY` | `Xwayland`、`openbox`、`xcompmgr` を導入、`/tmp/blackk-app.log` を確認 |
| タスクマネージャが開かない | `pgrep -af taskmanager` | システムのタスクマネージャを導入。内蔵パネルがフォールバック |
| Wi-Fi 一覧が空 | `nmcli device` | `wifi` デバイスを確認、`sudo rfkill unblock wifi` 後に再スキャン |
| 脅威マップが SIMULATED のまま | `curl -I https://radware.com` | ネットワーク無し / `curl` 無しの正常なフォールバック |
| 音が出ない | `wpctl status` / `pw-play file.wav` | 設定 → 外観 → サウンドを有効化。VM はサウンドデバイスが必要 |
| リサイズ時に中身が追従しない | `xdotool windowsize <id> <w> <h>` | `xdotool` を導入 |
| マウスが動かない | `ls /dev/input/event*` | `input` グループ、VNC は VMMouse が必要 |
| UI 言語が違う | `locale` | システム locale に追従（`zh*` → 中国語、他は英語） |

---

## ドキュメント

| ドキュメント | 内容 |
| :--- | :--- |
| [使用説明](docs/USAGE.md) | パネル、マウスとショートカット、ステータスバー、設定、タスクマネージャ、Wi-Fi、脅威マップ、設定ファイル |
| [技術アーキテクチャ](docs/ARCHITECTURE.md) | レンダリング、スレッドモデル、Wayland/X11 ブリッジ、ターミナル、データ収集、i18n |

> 詳細ドキュメントは現在中国語で記載されています。
> コントリビューション: [CONTRIBUTING.md](CONTRIBUTING.md) · [行動規範](CODE_OF_CONDUCT.md) · [セキュリティ](SECURITY.md) · [変更履歴](CHANGELOG.md)

---

## ディレクトリ構成

```text
src/
├── main.rs              # エントリ: KMS + logind + メインループ
├── app/                 # HUD シェル、テーマ、i18n、起動アニメーション
├── modules/             # terminal / globe / threatmap / keyboard / system / network / files
├── services/            # display / input / wayland / session / vt / location /
│                        # netmon / telemetry / threats / sound / settings /
│                        # apps / auth / wifi
└── ui/                  # ソフトウェアレンダラ、パネル、グラフ
packaging/               # systemd ユニット
tools/wlprobe/           # Wayland プロトコル調査ツール
docs/                    # USAGE.md / ARCHITECTURE.md
```

---

## ライセンス

[GNU General Public License v3.0](LICENSE) の下で公開されています。

本プロジェクトは独立実装であり、eDEX-UI プロジェクトおよびその作者とは無関係です。

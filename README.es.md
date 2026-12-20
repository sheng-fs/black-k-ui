<div align="center">

# BLACK//K UI

**Un escritorio HUD de ciencia ficción a pantalla completa para Linux — Rust + egui, rasterizado por CPU directamente a DRM/KMS.**

[English](README.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · **Español**

[![Version](https://img.shields.io/badge/version-0.5.1-blue)](#)
[![Rust](https://img.shields.io/badge/Rust-1.85%2B-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![egui](https://img.shields.io/badge/UI-egui-2f8f5b)](https://github.com/emilk/egui)
[![Renderer](https://img.shields.io/badge/Renderer-CPU%20software-6e6e6e)](#stack-técnico)
[![DRM/KMS](https://img.shields.io/badge/Display-DRM%2FKMS-blue)](#stack-técnico)
[![Wayland](https://img.shields.io/badge/Compositor-Wayland-orange)](https://wayland.freedesktop.org/)
[![Xwayland](https://img.shields.io/badge/X11-Xwayland-yellow)](#stack-técnico)
[![systemd](https://img.shields.io/badge/Service-systemd-111111?logo=systemd&logoColor=white)](#stack-técnico)
[![License](https://img.shields.io/badge/License-GPL--3.0-blue)](LICENSE)

</div>

---

## En ejecución

<div align="center">

![BLACK//K UI en ejecución](preview-running.png)

*Izquierda: sistema / archivos / memoria / lanzador · Centro: shell real · Derecha: globo + CPU + procesos + tráfico · Abajo: teclado en pantalla y barra de estado.*

</div>

---

<a id="stack-técnico"></a>

## Stack técnico

| Capa | Tecnología |
| :--- | :--- |
| Lenguaje | **Rust** (edition 2024) |
| UI / layout | **egui** — solo como capa de pintura/layout, sin backend OpenGL |
| Render | **Rasterizador propio en CPU** (`src/ui/render/software.rs`) |
| Pantalla | **DRM/KMS dumb buffers** (XRGB8888), sin GBM/EGL |
| Sesión / dispositivos | **systemd-logind** por D-Bus (`TakeDevice`, pausa/reanudación al cambiar de VT) |
| Compositor | **Wayland server + Xwayland + openbox + xcompmgr** integrados |
| Terminal | **portable-pty + vte** |
| Métricas | **sysinfo** + `/proc` |
| Sonido | **WAV** generado + `pw-play` / `paplay` / `aplay` / `ffplay` / `mpv` |
| Servicio | Unidad **systemd** en `tty1`, sesión PAM |

---

## Funciones

| Área | Capacidad |
| :--- | :--- |
| Escritorio HUD | Información del sistema, archivos, memoria, lanzador, terminal, globo, paneles CPU / procesos / tráfico, teclado en pantalla |
| Dock | Barra de accesos directos abajo a la izquierda: navegador, papelera y carpeta personal por defecto; arrastra iconos para reordenar y suéltalos desde el menú de inicio o la barra de estado para añadirlos |
| Barras de estado | Arriba / abajo / izquierda / derecha, combinables; apps fijadas, tareas, bandeja, campana, reloj, energía |
| Búsqueda de apps | Pulsa `Win` (`Super`) para abrir el menú, escribe para filtrar, `Enter` inicia el primero. Las categorías siguen el menú del sistema (grupos 01–17 de Kali y luego XDG) |
| Gestor de tareas | Clic en `CPU // LOAD` → gestor del sistema (`xfce4-taskmanager`, etc.), con panel integrado de reserva |
| Wi-Fi | Clic en el icono de red: escanear, elegir SSID, introducir contraseña (`nmcli`), resultado en notificaciones |
| Menú de energía | Suspender / reiniciar / apagar / cerrar sesión / cancelar, con confirmación |
| Mapa de amenazas | Clic en el globo → mapa Robinson con ataques DDoS tipo meteoro; modo simulado sin red |
| Terminal | PTY real + `vte`, compatible con `fastfetch`, `htop` y programas ANSI. Las apps de consola (`Terminal=true`) se ejecutan en este shell |
| Apps X11 | Compositor integrado + Xwayland + openbox; arrastrar, redimensionar, minimizar / maximizar / cerrar |
| Ajustes | Hasta 240 FPS, barras, bloqueo, fondo de terminal y terminal externa, color de acento, fondo (botón añadir; PNG/JPG/WEBP/BMP/GIF), cursor, efectos de teclas, sonido, escala de UI |
| Bloqueo | Contraseña del sistema vía PAM, bloqueo automático al inicio opcional |
| i18n | La UI sigue el locale del sistema (`zh*` → chino, resto inglés) |

---

## Capturas

| Escritorio | Mapa de amenazas |
| :---: | :---: |
| ![Escritorio](preview-desktop.png) | ![Amenazas](preview-threatmap.png) |

| Ajustes | Menú de energía |
| :---: | :---: |
| ![Ajustes](preview-settings.png) | ![Energía](preview-power.png) |

| Animación de arranque | Escala 125% |
| :---: | :---: |
| ![Arranque](preview-boot.png) | ![Escala](preview-ui-125.png) |

---

## Inicio rápido

```bash
cargo build --release   # Rust 1.85+ (edition 2024)
```

```bash
sudo install -m755 target/release/blackk-ui /usr/local/bin/blackk-ui
sudo install -m644 packaging/blackk-ui.service /etc/systemd/system/blackk-ui.service
sudo systemctl daemon-reload
sudo systemctl enable --now blackk-ui
```

Ejecución manual:

```bash
sudo ./target/release/blackk-ui --vt /dev/tty1 --card /dev/dri/card0
```

Dependencias opcionales: `xdotool`, `Xwayland`/`openbox`/`xcompmgr`, `nmcli`, `xfce4-taskmanager`, `curl`, `pw-play`, `libpam.so.0`, systemd-logind.

---

## Comprobaciones de compilación

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo build --release
```

> Las tres pasan sin advertencias en el árbol actual.

---

<a id="problems_and_diagnostics"></a>

## Problemas y diagnóstico (Problems and Diagnostics)

| Síntoma | Comprobación | Solución |
| :--- | :--- | :--- |
| Pantalla negra / no arranca | `journalctl -u blackk-ui -n 100` | Permisos de `video`/`input`, sin conflicto de VT/DRM |
| Texto CJK como cuadros | `fc-list :lang=zh` | Instalar `NotoSansCJK`, `DroidSansFallback` o `wqy-microhei` |
| Apps gráficas no abren | `echo $DISPLAY` | Instalar `Xwayland`, `openbox`, `xcompmgr`; revisar `/tmp/blackk-app.log` |
| Gestor de tareas no abre | `pgrep -af taskmanager` | Instalar un monitor del sistema; el panel integrado es el respaldo |
| Lista Wi-Fi vacía | `nmcli device` | Verificar dispositivo `wifi`; `sudo rfkill unblock wifi` y refrescar |
| Mapa siempre SIMULATED | `curl -I https://radware.com` | Sin red o sin `curl` — respaldo esperado |
| Sin sonido | `wpctl status` / `pw-play file.wav` | Ajustes → Apariencia → Sonido; la VM necesita tarjeta de sonido |
| El contenido no sigue al redimensionar | `xdotool windowsize <id> <w> <h>` | Instalar `xdotool` |
| Ratón bloqueado | `ls /dev/input/event*` | Grupo `input`; VNC requiere VMMouse |
| Idioma de UI incorrecto | `locale` | Sigue el locale del sistema (`zh*` → chino) |

---

## Documentación

| Documento | Contenido |
| :--- | :--- |
| [Guía de uso](docs/USAGE.md) | Paneles, ratón y atajos, barra de estado, ajustes, gestor de tareas, Wi-Fi, mapa, configuración |
| [Arquitectura](docs/ARCHITECTURE.md) | Pipeline de render, hilos, puente Wayland/X11, terminal, datos, i18n |

> La documentación detallada está actualmente en chino.
> Contribución: [CONTRIBUTING.md](CONTRIBUTING.md) · [Código de conducta](CODE_OF_CONDUCT.md) · [Seguridad](SECURITY.md) · [Registro de cambios](CHANGELOG.md)

---

## Licencia

Distribuido bajo [GNU General Public License v3.0](LICENSE).

Implementación independiente, sin afiliación con el proyecto eDEX-UI.

# Security Policy

## Supported versions

| Version | Supported |
| :--- | :--- |
| 0.1.x | ✅ |

## Reporting a vulnerability

**Please do not open a public issue for security problems.**

Report vulnerabilities privately through one of these channels:

1. GitHub → **Security** → **Report a vulnerability** (private advisory), or
2. Contact the maintainer [@sheng-fs](https://github.com/sheng-fs) directly.

Please include:

- affected version / commit,
- distribution, kernel and GPU,
- steps to reproduce,
- impact assessment (what an attacker could do),
- any suggested fix or mitigation.

You can expect an acknowledgement within a few days. We will coordinate a fix
and a disclosure timeline with you.

## Scope

BLACK//K UI runs with access to DRM/KMS, input devices and PAM. High-value
areas include:

- privilege handling around `systemd-logind` / `TakeDevice`,
- the PAM lock-screen verification path,
- the Wayland/X11 compositor and its input routing,
- launching external applications (environment, capability dropping),
- network helpers (`nmcli`, threat-feed fetching) and their command arguments.

## Safe defaults

- External applications are spawned with capabilities dropped where required.
- Shell commands are executed with explicit argument lists, not interpolated
  strings, except for documented fixed command lines.
- No telemetry or analytics are collected by the project itself.

## Out of scope

- Vulnerabilities in third-party applications launched by the desktop.
- Vulnerabilities in NetworkManager, PAM, Xwayland, openbox or the kernel.
- Physical access attacks.

Thank you for helping keep BLACK//K UI and its users safe.

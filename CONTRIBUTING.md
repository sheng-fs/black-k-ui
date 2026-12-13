# Contributing to BLACK//K UI

Thanks for your interest in improving BLACK//K UI! This document explains how to
set up a development environment, the coding standards we follow, and how to get
your changes merged.

By participating you agree to our [Code of Conduct](CODE_OF_CONDUCT.md).

---

## Ways to contribute

- 🐛 **Bug reports** — open an issue using the bug report template.
- ✨ **Feature requests** — open an issue using the feature request template.
- 🧩 **Code** — fix bugs, implement features, improve performance.
- 📝 **Documentation** — usage guide, architecture notes, typo fixes.
- 🌍 **Translations** — add a new `README.<lang>.md` and link it from every
  existing README (see [Translations](#translations)).
- 🎨 **Themes / wallpapers** — share screenshots and palette ideas.

---

## Development setup

### Requirements

- Linux (DRM/KMS + systemd-logind)
- Rust **1.85+** (edition 2024)
- For running the desktop: `tty1` access, `video` / `input` groups

### Build and check

```bash
cargo build --release
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

All three commands must pass **with zero warnings** before a pull request is
reviewed. CI and reviewers run the same commands.

### Run locally

The desktop needs a free VT and DRM device:

```bash
sudo ./target/release/blackk-ui --vt /dev/tty1 --card /dev/dri/card0
```

For a quick smoke test that exits automatically:

```bash
sudo ./target/release/blackk-ui --vt /dev/tty1 --card /dev/dri/card0 --seconds 10
```

If you cannot take over a VT, you can still develop UI logic and run
`cargo clippy` / unit tests.

---

## Coding guidelines

- **Formatting** — always run `cargo fmt`; do not hand-format.
- **Lints** — `cargo clippy --all-targets -- -D warnings` must be clean.
- **Style** — prefer small, focused functions; keep comments for non-obvious
  logic only; avoid new dependencies unless clearly justified.
- **UI text** — every user-visible string must be localized with
  `tr("中文", "English")` / `pick(中文, English)` from `src/app/i18n.rs`.
  Never hard-code a single-language label.
- **Persistence** — keep existing config tokens stable
  (`~/.config/blackk-ui/settings.conf`); only translate the display layer.
- **Performance** — this is a CPU rasterizer; avoid per-frame allocations in
  hot paths and keep the render loop free of blocking I/O.

---

## Commit messages

We follow [Conventional Commits](https://www.conventionalcommits.org/):

```text
feat: add Wi-Fi password prompt
fix: keep power button on the far right
docs: translate README to Korean
refactor: split status bar layout helpers
```

Types: `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`,
`ci`, `chore`.

Keep the subject under ~72 characters and describe *why* in the body when the
change is non-trivial.

---

## Pull requests

1. Fork the repository and create a topic branch:
   `feat/short-description` or `fix/short-description`.
2. Make your change and add/update documentation if behaviour changes.
3. Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
   `cargo build --release`.
4. Fill in the pull request template, including:
   - what changed and why,
   - how it was tested (screenshots welcome for UI changes),
   - any known limitations.
5. Keep PRs focused. Large refactors should be discussed in an issue first.

---

## Translations

The UI itself follows the system locale, but the README is translated per file.

To add a language:

1. Copy `README.md` to `README.<lang>.md` (e.g. `README.de.md`).
2. Translate the prose, keep badges, anchors and image paths unchanged.
3. Add the language to the switcher line at the top of **every** README:

   ```markdown
   [English](README.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md)
   · [한국어](README.ko.md) · [Español](README.es.md) · [Deutsch](README.de.md)
   ```

4. Keep the `#problems_and_diagnostics` anchor intact.

---

## Reporting security issues

Please **do not** open a public issue for security problems. See
[SECURITY.md](SECURITY.md).

---

## Questions

Open a discussion or an issue with the `question` label. Be kind and include
enough context (distribution, kernel, GPU, logs) for others to reproduce.

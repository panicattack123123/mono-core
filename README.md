# mono-core

Shared Rust library for the **mono** minimalist Windows 11 utility suite (`v0.2.0`).

[![Platform](https://img.shields.io/badge/Platform-Windows_11-18181B?style=flat-square&labelColor=09090B)](https://panicattack123123.github.io/mono/)
[![Rust](https://img.shields.io/badge/Rust-egui_%2F_Win32-18181B?style=flat-square&labelColor=09090B)](Cargo.toml)
[![License](https://img.shields.io/badge/License-MIT-18181B?style=flat-square&labelColor=09090B)](LICENSE)

### What's inside
- **`theme`** — Monochrome Glass palette (`#09090B` / `#111114` / `#FAFAFA`), `Inter` + `JetBrains Mono` typography setup, `eframe::App::clear_color`, and frameless window edge/corner resizing.
- **`win`** — Windows 11 DWM rounded dark chrome, cursor-monitor positioning, zero-black-screen `--minimized` offscreen parking & reveal helpers, `HKCU\...\Run` autostart, `should_hide_child_tray()` mutex check, and `SingleInstanceGuard` (with `--restarting` handoff wait).
- **`updater`** — Unified 1-click in-app auto-updater over HTTPS (`WinINet`): GitHub Releases API & custom JSON manifest support, SemVer + `[mandatory]`, background streaming download with progress/speed/cancel, disk-space & PE `MZ` + **SHA-256** verification, atomic in-place `.exe` self-replacement with UAC fallback & rollback, startup `.old` cleanup, 24h snooze, file logging, and Dev Mode (`MONO_UPDATER_DISABLE`, `MONO_UPDATER_MOCK_JSON`).
- **`widgets`** — Reusable Monochrome Glass cards, tags, toast overlay, interactive top-bar update pill (`update_badge_interactive`), settings check row (`update_settings_row`), and full in-app update modal (`update_modal_overlay`).

### Used by
- **[monohub](https://github.com/panicattack123123/monohub)** — Unified launcher, updater & tray consolidator
- **[monobar](https://github.com/panicattack123123/monobar)** — Clipboard manager, notes, calculator & timers
- **[monomix](https://github.com/panicattack123123/monomix)** — Per-app WASAPI audio mixer & auto-ducking
- **[monotrack](https://github.com/panicattack123123/monotrack)** — Minimalist PC screen-time tracker
- **[monoled](https://github.com/panicattack123123/monoled)** — Bluetooth LE LED strip controller with Ambilight & WASAPI Music Sync
- **[monovpn](https://github.com/panicattack123123/monovpn)** — Minimalist `sing-box` VPN client (VLESS/Reality, TUN & System Proxy)
- **[monocap](https://github.com/panicattack123123/monocap)** — Zero-SSD-wear RAM instant replay buffer & annotated screenshots
- **[monopress](https://github.com/panicattack123123/monopress)** — Native GPU/CPU video compressor for Discord & Telegram limits

<sub>Made with love & Antigravity.</sub>

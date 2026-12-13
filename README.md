# mono-core

Shared Rust library for the **mono** minimalist Windows utility suite.

### What's inside
- **`theme`** — Monochrome Glass palette (`#09090B` / `#111114` / `#FAFAFA`), `Inter` + `JetBrains Mono` typography setup, `eframe::App::clear_color`, and frameless window edge/corner resizing.
- **`win`** — Windows 11 DWM rounded dark chrome, cursor-monitor positioning, zero-black-screen `--minimized` offscreen parking & reveal helpers, `HKCU\...\Run` autostart, and `SingleInstanceGuard`.
- **`updater`** — Zero-dependency Win32 `WinINet` silent GitHub Releases checker (no popups, background check + manual trigger).
- **`widgets`** — Reusable monochrome cards, tags, bottom-right anchored toast, and top-bar `↑ vX.Y.Z` update pill.

### Used by
- **[monobar](https://github.com/panicattack123123/monobar)** — Clipboard manager, notes, calculator, timers
- **[monomix](https://github.com/panicattack123123/monomix)** — Per-app WASAPI audio mixer & auto-ducking
- **[monotrack](https://github.com/panicattack123123/monotrack)** — Minimalist PC screen-time tracker
- **[monoled](https://github.com/panicattack123123/monoled)** — Bluetooth LE LED strip controller with Ambilight & WASAPI Music Sync
- **[monovpn](https://github.com/panicattack123123/monovpn)** — Minimalist sing-box VPN client (VLESS/Reality, TUN & System Proxy)

<sub>Made with love & Antigravity.</sub>

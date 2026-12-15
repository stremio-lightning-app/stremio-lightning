# Native per-OS media session backends

## Context

Stremio Lightning needs OS media session integration on Linux (MPRIS), Windows (SMTC), and macOS (Now Playing) so hardware media keys, desktop shells, and lock-screen overlays can control playback, scrub the timeline, display title and artwork, and navigate between Episodes. The crate already depends on `windows 0.62`, `objc2 0.6`, and pure-Rust D-Bus (`ksni` for the system tray), and embeds libmpv directly.

## Decision

Implement a single Slint-free `plumbing::media_controls` service backed by thin native per-OS adapters:

1. **Linux**: MPRIS over pure-Rust D-Bus (`mpris-server` / `zbus`) exposing `org.mpris.MediaPlayer2.io.github.stremio_lightning_app.stremio-lightning` (matching the Flatpak app ID), `DesktopEntry`, `Raise`, `Quit`, and bidirectional `Volume`.
2. **Windows**: WinRT `SystemMediaTransportControls` using the existing `windows 0.62` dependency, attached to the main `HWND`, with async in-memory artwork loading.
3. **macOS**: `MPNowPlayingInfoCenter` and `MPRemoteCommandCenter` via `objc2-media-player` on the existing `objc2 0.6` dependency, with async in-memory artwork loading.

Keep libmpv's `media-controls=no` default so mpv never registers a competing OS session.

## Considered Options

- **`souvlaki` crate**: Reduces initial boilerplate, but pulls duplicate older `windows` and `objc` crate versions alongside the workspace's existing `windows 0.62` / `objc2 0.6` dependencies and does not expose full MPRIS capabilities (`Raise`, `Quit`, `DesktopEntry`, `Volume` sync, or fine-grained `CanGoNext`/`CanGoPrevious` control). Rejected.
- **libmpv built-in `media-controls=yes`**: Used by official `stremio-shell-ng` on Windows for background Play/Pause and title display, but has no Linux MPRIS support, no poster artwork, and disables Next/Previous because mpv plays a single stream rather than a playlist. Rejected.

## Consequences

- Avoids duplicate WinRT/ObjC crates and C `libdbus` dependencies, keeping Flatpak packaging pure-Rust with `--own-name=org.mpris.MediaPlayer2.io.github.stremio_lightning_app.stremio-lightning`.
- Gives consistent support across all three desktop OSes for Play/Pause, absolute and relative Seek, Stop, series-aware Next/Previous, and spoiler-safe artwork.
- Requires maintaining three small platform adapter files under `plumbing::media_controls`, isolated behind one platform-independent state and command contract.

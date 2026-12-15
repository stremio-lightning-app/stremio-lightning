# Native casting protocol in `plumbing/casting/`

Stremio Lightning implements Cast Device discovery (mDNS for Chromecast, SSDP for DLNA) and remote playback control directly in `plumbing/casting/`, using `stream-server` only to serve media over the LAN and transcode or proxy subtitles when needed.

## Considered Options

- **Delegate to `stream-server`'s `/casting` HTTP API**: Official Stremio Web talks HTTP to `server.js`'s `/casting` endpoints, and `stremio-lightning-app/stream-server` has placeholder `/casting` routes (`routes/casting.rs`). Rejected because `stream-server`'s `/casting/{devID}/player` is currently unimplemented, delegating there would couple client UX to cross-repo server releases and HTTP polling, and native control in `plumbing/casting/` lets direct HTTP streams cast even when the local `stream-server` is offline or remote.

## Consequences

- `stremio-lightning` owns Cast v2 and DLNA/UPnP protocol state, push events, error handling, and on-demand discovery directly in Rust.
- `stream-server` remains responsible only for LAN media serving (`0.0.0.0:11470`), `/hlsv2` transcoding, `/casting/transcode`, `/subtitles.vtt`, and `/network-info`.
- Users pointing Settings > Streaming at an external official `server.js` still cast through `stremio-lightning`'s native discovery and control layer rather than `server.js`'s `/casting` API.

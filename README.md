# argus

GUI hub for a fleet of Twitch bots: phonema, kairos, visema, melos, logos, lexis.

## Features

- Per-bot status: running / stopped / missing, with PID.
- Start and stop buttons (bots are spawned detached with `setsid`, they survive argus restarts).
- Per-bot config editor: reads and writes each bot's native config file in its XDG location.
- Log viewer: captured stdout logs, or the bot's native log file when configured.
- Install / update / uninstall bots from GitHub releases.
- Twitch auth panel: device-flow login for broadcaster and bot accounts, tokens shared through the `twitch-auth` store.

## Layout

- `src/` frontend: plain HTML/CSS/JS, embedded into the binary at compile time.
- `src-tauri/` Rust backend (Tauri 2).

## Requirements

- Rust stable.
- Linux build deps: `libwebkit2gtk-4.1-dev`, `libssl-dev`, `pkg-config`.
- The `twitch-auth` crate is fetched from GitHub and pinned in `Cargo.lock`.
- `TWITCH_CLIENT_ID` in the process environment or in `~/.local/state/argus/.env`.

## Build and run

```sh
cd src-tauri
cargo run --features custom-protocol
```

The `custom-protocol` feature embeds the frontend. Without it the app expects a dev server and shows "connection refused".

## CI

`.github/workflows/ci.yml`: fmt, clippy (`-D warnings`), tests, debug build on Ubuntu.
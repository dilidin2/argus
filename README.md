# argus

GUI hub for a fleet of Twitch bots on your machine: status, start/stop,
per-bot config, logs, install/update from GitHub releases, and Twitch
login. The bots it manages:

| Bot | What it does | Overlay | Config |
|-----|--------------|---------|--------|
| keryx | Twitch alerts (follows, subs, raids, cheers, bans, predictions) for OBS | `http://localhost:3210/overlay` | `~/.config/keryx/config.yaml` |
| visema | chat reactions overlay | `http://localhost:9876/overlay` | `~/.config/visema/config.yaml` |
| logos | chat bot with overlay | `http://localhost:8765/` | `~/.config/logos/logos_config.yaml` |
| phonema | speaks redemptions through a virtual audio sink (no overlay) | none | `~/.config/phonema/config.toml` |
| kairos | chat command bot (no overlay) | none | `~/.config/kairos/bot_config.json` |
| melos | chat jukebox, `!sr <name or URL>` (needs yt-dlp, no overlay) | none | `~/.config/melos/config.json` |
| lexis | chat LLM bot, runs as the bot account (no overlay) | none | `~/.config/lexis/config.json` |

## Features

- Per-bot status: running / stopped / missing, with PID.
- Start and stop buttons (bots are spawned detached with `setsid`, they
  survive argus restarts).
- Per-bot config editor: reads and writes each bot's native config file in
  its XDG location.
- Log viewer: captured stdout logs, or the bot's native log file when
  configured.
- Install / update / uninstall bots from GitHub releases (sha256 verified).
- Twitch auth panel: device-flow login for broadcaster and bot accounts,
  tokens shared through the `twitch-auth` store.
- Per-bot "how to use" steps in the UI, from the `help` field in fleet.json.

## Install and run argus

Requirements:

- Rust stable.
- Linux build deps: `libwebkit2gtk-4.1-dev`, `libssl-dev`, `pkg-config`.
- The `twitch-auth` crate is fetched from GitHub and pinned in `Cargo.lock`.
- `TWITCH_CLIENT_ID` in the process environment or in
  `~/.local/state/argus/.env`.

Build and run:

```sh
cd src-tauri
cargo run --features custom-protocol
```

The `custom-protocol` feature embeds the frontend. Without it the app
expects a dev server and shows "connection refused".

## Adding a bot to the fleet

The fleet lives in `~/.config/argus/fleet.json`:

```json
{
  "bots": [
    {
      "name": "keryx",
      "binary": "/home/you/.local/bin/keryx",
      "channel": "yourchannel",
      "log_path": null,
      "args": [],
      "use_bot_account": false,
      "help": [
        "Install/update, then start.",
        "In OBS add a Browser Source with URL http://localhost:3210/overlay."
      ]
    }
  ]
}
```

Fields:

| Field | Meaning |
|-------|---------|
| `name` | display name, also the captured log file name |
| `binary` | path to the bot executable (absolute, or resolved via PATH) |
| `channel` | Twitch channel the bot serves (display only, optional) |
| `log_path` | optional native log file; the log viewer reads it instead of the captured stdout. Supports the literal token `{date}` (YYYY-MM-DD) |
| `args` | extra CLI args passed on start (optional) |
| `use_bot_account` | launch with `--bot` when the fleet store holds a bot token (optional, default false) |
| `help` | optional array of short steps, rendered in the UI as the per-bot "how to use" panel |

Unknown fields are rejected: keep the JSON to the keys above.

## Where things live

| Path | Contents |
|------|----------|
| `~/.config/argus/fleet.json` | fleet definition |
| `~/.local/share/argus/bins/<bot>/<version>/<bin>` | managed binaries from GitHub releases; `~/.local/bin/<bot>` is a symlink to the active version |
| `~/.local/state/argus/logs/<bot>.log` | captured stdout logs |
| `~/.local/state/argus/tokens/` | shared Twitch tokens (`twitch-auth` store) |
| `~/.config/<bot>/` | each bot's own config file |

## Troubleshooting

- **"Text file busy" on update**: the bot is running and its binary file is
  being overwritten in place. Stop the bot first (Stop button), then update.
- **GitHub rate limit (60 calls/hour unauthenticated)**: set `GH_TOKEN` or
  `GITHUB_TOKEN` in the environment, or run `gh auth login`; argus falls back
  to `gh auth token`.
- **Bot shows as missing**: the `binary` path in fleet.json is wrong or the
  file is not executable.
- **Overlay port already in use**: the port belongs to the bot's own config,
  not to argus; change it there and reload the OBS source.

## Repository layout

- `src/` frontend: plain HTML/CSS/JS, embedded into the binary at compile
  time.
- `src-tauri/` Rust backend (Tauri 2).
- `.github/workflows/ci.yml`: fmt, clippy (`-D warnings`), tests, debug build.
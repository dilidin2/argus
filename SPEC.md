# Argus

Central hub (Rust + Tauri) that manages the Twitch bot fleet: one login,
per-bot status, per-bot and merged log view, install/uninstall from GitHub
Releases.

Name: Argus (Argos Panoptes, the hundred-eyed watcher). Greek theme like the
bots (phonema, kairos, visema, melos, logos, lexis). The hub watches them all.

## Goals

- One authentication flow for the whole fleet, no per-bot device flows.
- One certified way to read/refresh/store Twitch tokens (shared crate).
- GUI: bot cards (start/stop/status), per-bot config, per-bot logs, merged
  log timeline, install/update/uninstall bots from GitHub Releases.
- Hub observes processes. It does NOT supervise them (no systemd takeover).

## Non-goals (MVP)

- Per-bot config form editors (configs are small, XDG-standard, edited by hand
  for now). Revisit later.
- Auto-migration of old token files. Matteo moves them by hand.
- Process supervision / autostart management.

---

## Verified fleet inventory (read from source 2026-12, HEAD commits below)

### phonema (TTS on channel point redemptions)

- Language: Rust. Repo: `git@github.com:dilidin2/phonema.git` (HEAD f0f1af4, 2026-12-05).
- Client ID: `0dy5ss974g4hsuygfbvju265xrhb87` (`~/.config/phonema/config.toml:10`).
- Scopes: `channel:read:redemptions` (`src/twitch.rs:31`). Single account (broadcaster).
- Token: `~/.local/state/phonema/token.json`, format `{access_token, refresh_token, expires_at}`
  with expires_at in Unix **seconds** (`src/twitch.rs:37-39,104`). Refresh 5 min before expiry.
- EventSub: `channel.channel_points_custom_reward_redemption.add` (`src/twitch.rs:32`).
  Helix GET `/channel_points/custom_rewards` (`src/twitch.rs:220`).
- Device Flow auto-starts on run and opens the system browser (`src/main.rs:140`).
- HTTP control API on port 8000 (`config.example.toml:6`): `/health`, `/tts/speak`,
  `/tts/status`, `/twitch/connect|disconnect|reconnect|status`, `/twitch/auth/start|status`
  (`src/api.rs:30-38`). Only bot with a control API.
- Logs: tracing to stdout (`src/main.rs:27`). No log file.
- Extra runtime: zonos3-server child process, bootstrap under `~/.local/share/phonema/zonos3/`.

### kairos (economy, games, quests, stocks bot)

- Language: **Nim**. Repo: `git@github.com:dilidin2/kairos.git` (HEAD 24ab376, 2026-12-05).
- Client ID: `tjnzi3fcugetb3ma04raaqqwu2st8o` (`src/kairosbot/config/config.nim:5`).
- Scopes (`src/kairos.nim:33,36`):
  - BroadcasterScopes: `user:read:chat user:write:chat`
  - BotScopes: `user:read:chat user:write:chat moderator:manage:chat_messages`
- Tokens: `~/.local/share/kairos/broadcaster_token.json` and `bot_token.json`
  (`src/kairosbot/twitch/auth.nim:39,48-49`), fields `access_token, refresh_token, scope, expires`
  (`auth.nim:55-73`).
- Config: `~/.config/kairos/bot_config.json`. Plugin files: `~/.config/kairos/plugins/`.
- Logs: FILES, daily rotation, `~/.local/state/kairos/kairos-YYYY-MM-DD.log` (verified on disk).
- Binary: `~/.local/bin/kairos` is a symlink to the source build `~/kairos/src/kairos`.
  Build requires Nim toolchain and `nimble build` codegen step (`generated/plugins_agg.nim`).

### visema (GIF/sound overlays on channel points)

- Language: Rust. **No git repo** (`~/visema` has no `.git`).
- Client ID: `fdf2c1k8jj7j6nfctiyo2ijavckiv5` (`crates/visema-core/src/config.rs:17`).
- Scopes (`crates/visema-core/src/auth.rs:24-36`):
  - BROADCASTER: `channel:read:redemptions channel:manage:redemptions user:read:chat user:write:chat`
  - BOT: `user:bot user:read:chat user:write:chat`
- Tokens: the shared `twitch-auth` store, `~/.local/state/argus/tokens/*.json`,
  format `{"token": ..., "refresh": ...}` (`auth.rs:49-50`, `paths.rs:62-68`).
- EventSub: `channel.channel_points_custom_reward_redemption.add` + `channel.chat.message`
  (`eventsub.rs:57,70`). Reward registry: `~/.config/visema/rewards.json`.
- Overlay HTTP server on port 9876 (`config.rs:120`), OBS Browser Source `http://localhost:9876/overlay`.
- Sounds: `~/.local/share/visema/sounds/`.
- Logs: tracing to stdout (`crates/visema/src/main.rs:50`). No log file.

### melos (music requests bot)

- Language: Rust. **No git repo**.
- Client ID: `7uyqomgf325fb3j3bztn9o1p51m85t` (`crates/melos-core/src/twitch_handler.rs`).
- Scopes: `user:read:chat user:write:chat` (`twitch_handler.rs:47`). Single account.
- Token: `~/.config/melos/tokens.json`, `{access_token, refresh_token}` (`twitch_handler.rs:63-68`).
- **Twitch rotates the refresh token on every refresh** (`twitch_handler.rs:128` comment,
  rotation handled at `:152-156`). Needs one live confirmation test (see Open items).
- State: `~/.config/melos/data/` (queue.json, analytics, playlists). Downloads:
  `~/.local/share/melos/downloads/`. External dep: `yt-dlp` on PATH.
- Logs: tracing to stdout (`crates/melos/src/main.rs:39`). No log file.

### logos (speech-to-text overlay + OBS dispatcher)

- Language: Rust. **No git repo**.
- **No Twitch integration at all** (verified: zero twitch references in `app/src`).
- Config: `~/.config/logos/logos_config.yaml`. ASR model:
  `~/.local/share/logos/models/nemotron-3.5-asr-streaming-0.6b.q8_0.gguf`.
- Logs: FILES, rolling 5 x 50 MB, `~/.local/state/logos/logos.log` + `nemo-speech.log`
  (verified on disk).
- Fits the hub as: process status + logs only. No auth, no config-from-hub beyond the yaml.

### lexis (LLM chat bot)

- Language: Rust. **No git repo**.
- Client ID: `2ywxbkhvxpz1b917h7b0siinuz11ii` (`crates/lexis-core/src/config.rs`).
- Scopes (`crates/lexis-core/src/auth.rs:21-22`):
  - Broadcaster: `user:read:chat user:write:chat`
  - Bot: `user:read:chat user:write:chat user:bot`
- Tokens: `~/.config/lexis/broadcaster_tokens.json` / `bot_tokens.json`,
  format `{access_token, refresh_token, user_id, user_login, expires_at}` with
  expires_at in epoch **milliseconds** (`auth.rs:31-32`, `paths.rs:36`).
- EventSub: `channel.chat.message` (`eventsub.rs:356`).
- Base dir overridable via `$LEXIS_HOME` (`paths.rs:18-25`). Other state: `config.json`,
  `facts.json`, `MEMORY.md`, `short_term_memory.json`, `prompts/`.
- Logs: stdout/stderr (`crates/lexis-core/src/logger.rs:9-10`). No log file.

### Fleet-level facts

- 5 different Twitch client IDs today (one per Twitch bot). Tokens are bound to
  client_id, so consolidation to ONE Twitch app (one client ID) is a hard
  prerequisite for single-login.
- 5 different token file formats/paths (seconds vs milliseconds expiry,
  different key names, config dir vs state dir).
- 4 of 6 bots log only to stdout (phonema, visema, melos, lexis). Only kairos
  and logos write log files. The hub must capture stdout to files, or the bots
  must gain file logging.
- GitHub: `dilidin2/phonema` and `dilidin2/kairos` have remotes. `visema`,
  `melos`, `logos`, `lexis` have NO git repo locally. `api.github.com` returns
  404 for releases/latest on all six names unauthenticated: repos are private
  or releases do not exist. CI + Releases needed for all six; repos needed for four.
- Installed binaries: `~/.local/bin/{phonema,lexis,logos,melos,visema}` are ELF
  copies; `~/.local/bin/kairos` is a symlink into the source tree.

---

## Architecture (agreed with Matteo 2026-12)

### twitch-auth (Rust crate + CLI)

One certified implementation of: Device Code Flow, token refresh, validation,
atomic token store. Used by:

- the 5 Rust bots (as a library dependency),
- kairos (Nim, shells out to the CLI; kairos keeps NO device flow of its own),
- the Argus GUI (as a library dependency).

Token store: ONE store per account, not per bot. Reason: Twitch rotates the
refresh token (melos evidence above). N bots each holding a copy of the same
refresh token will break each other after the first refresh. Therefore the
normalized location is per ACCOUNT, shared by all bots:

    ~/.local/state/argus/tokens/broadcaster.json
    ~/.local/state/argus/tokens/bot.json

Format: superset covering every current field
`{access_token, refresh_token, user_id, user_login, expires_at, scopes}`.
Refresh takes a file lock, re-reads the latest token, refreshes, writes atomically.
This makes concurrent refresh by any process safe regardless of rotation.

NOTE: this replaces the earlier idea of `~/.local/state/<bot>/token.json`
per bot. Per-bot files cannot work with rotating refresh tokens.

### Accounts and login flow (GUI)

1. First run: Device Code Flow with the BROADCASTER account. Username is read
   from Helix `/users` after auth, never asked.
2. Optional: second Device Code Flow for the BOT account ("want a bot account?").
3. The activation page is shown inside a Tauri webview WINDOW (a second webview
   navigating to `https://www.twitch.tv/activate`), not an iframe: Twitch pages
   will block framing. The webview-window approach must be verified during build.
4. Scopes requested: union of everything the fleet needs, per account:
   - broadcaster: `channel:read:redemptions channel:manage:redemptions user:read:chat user:write:chat`
   - bot: `user:bot user:read:chat user:write:chat moderator:manage:chat_messages`
5. App access token (client credentials) if needed for EventSub: stored in the
   shared env file below.

### Shared env / secrets

`~/.local/state/argus/.env` holds the single Twitch client ID and client secret.
All bots and the hub read it. (Decision 2026-12: one shared env file.)

### Hub features

- Bot cards: name, installed version, running/stopped, start/stop (spawn child
  process; no supervision loop, no systemd takeover).
- Logs: per-bot tail; merged timeline view. Bots without file logging get their
  stdout/stderr captured by the hub into `~/.local/state/argus/logs/<bot>.log`.
- Auth panel: login/logout, token status per account, scope list.
- Install/uninstall/update: download release assets from GitHub, verify
  checksum, install to `~/.local/bin`. Never compile on the target machine.
- logos: status + logs only (no Twitch side).

### Distribution

- Every repo needs CI that builds and publishes a GitHub Release with a
  checksummed binary asset. kairos needs a Nim release workflow (nimble build
  + codegen). Four repos (visema, melos, logos, lexis) must be created first.
- The hub itself ships as a Tauri bundle (or plain binary) with its own release.

---

## Open items to verify in the build session (NOT assumptions)

1. Refresh rotation live test: refresh a token twice, confirm the second
   refresh_token differs from the first. If Twitch does NOT rotate, the design
   still works (lock + atomic write remain), only the urgency drops.
2. Scope coverage: confirm bot-account + app-token covers phonema/visema
   channel-points flows, or that broadcaster login (step 1 of the flow) is
   required for them (current code says broadcaster scopes are needed for
   `channel:manage:redemptions`).
3. Tauri webview window to twitch.tv/activate: confirm it loads and the
   device code entry works inside the app.
4. Whether to keep per-bots client IDs configurable at all after consolidation
   (recommendation: remove the constants, read from the shared env only).

## Work phases

0. Live-verify open items 1-3 with throwaway scripts.
1. `twitch-auth` crate + CLI (device flow, refresh, lock, atomic store, validate).
2. Migrate the 5 Rust bots to the crate; strip their local auth; read tokens
   from the shared store; kairos calls the CLI.
3. Manual token move on Matteo's machine (no auto-migration code).
4. GitHub repos for visema/melos/logos/lexis + CI release workflows for all six.
5. Argus Tauri app: status/logs MVP, then auth panel, then install/update.
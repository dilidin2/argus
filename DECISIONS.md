# ADRs

## ADR-001: Argus supervises the fleet
Status: accepted (2026-12-23)

Context: the fleet shares one Twitch identity: one `TWITCH_CLIENT_ID` and one
bot account (`spellacervi`) for every bot that reads chat. Twitch allows 3
subscriptions with the same type and conditions
(dev.twitch.tv/docs/eventsub/manage-subscriptions), so four chat consumers
cannot all hold `channel.chat.message` at once. The fourth gets HTTP 429
"maximum subscriptions with type and condition exceeded" forever. Worse, each
bot "reaped" subscriptions that looked abandoned, which deleted the live feed
of healthy peers: kairos deleted melos's subscription on 2026-12-22 at
22:00:42.

The fix needs one owner of the chat subscription (ADR-002). An owner is only
safe if its lifetime is predictable: a gateway that outlives the bots, or one
that dies while they run, both recreate the failure.

Decision: Argus owns the bot lifecycle. `SPEC.md` says the hub "observes
processes" and lists process supervision as a non-goal; **this ADR supersedes
that line**. Concretely:

- every bot is forked by a dedicated thread that lives as long as Argus;
- each bot calls `setsid()` at fork, so its pid is its process group id and
  `kill(-pgid)` reaches the services it spawns (nemo-speech, zonos3-server);
- each bot sets `PR_SET_PDEATHSIG` to SIGINT, so the kernel signals it when
  Argus dies, crash or `SIGKILL` included;
- closing the window stops the fleet explicitly: SIGINT to every group, one
  bounded wait for the whole fleet, then SIGKILL;
- `PDEATHSIG` follows the *thread* that forked, which is why the fork happens
  on a dedicated thread and not on the Tauri command thread: a pooled thread
  exits as soon as the command returns and would signal the bot instantly.

Consequences:

- closing Argus closes the bots. Running a bot without Argus means running it
  from a terminal, where it owns its own subscription;
- a bot that ignores SIGINT is force-killed after the grace period, so a hung
  bot cannot block the shutdown;
- if Argus is killed while a bot is mid-shutdown, the bot's grandchildren can
  survive: `PDEATHSIG` signals the bot only, not its group. The explicit path
  covers normal closes, a crash cannot;
- `SPEC.md` still describes the old contract. Read this ADR first.

## ADR-002: one chat gateway, direct EventSub as the fallback
Status: accepted, implementation pending (2026-12-23)

Context: same as ADR-001. Four consumers, three slots.

Decision: exactly one process holds the `channel.chat.message` subscription and
fans the messages out to the others. The gateway lives inside Argus: it is the
component that is alive whenever the fleet is (ADR-001), and it needs no new
artifact, no new port to open by hand and no new release to maintain.

Every bot keeps its direct EventSub path and uses the gateway only when it is
reachable. That is what makes a bot runnable standalone: no Argus, no peers,
one subscription, no coordination.

Consequences:

- the fan-out is a pull with a cursor (`GET /v1/chat?cursor=N`), not a push:
  stateless, restart-safe, and trivial in both Nim and Rust;
- a bot switches source only after repeated agreement (3 consecutive probes to
  adopt, 6 to abandon), so a gateway restart does not flap the fleet;
- when the gateway is absent and four bots run, the cap still binds: three get
  a slot, one backs off. ADR-001 removes the fight, not the arithmetic;
- no bot ever deletes a subscription it did not create.
# Stateful Agents and Channel Adapters

[Roadmap](../roadmap.md) · [Core](../../crates/core/README.md) · [Tokio](../../crates/tokio/README.md) · [Example sources](../../examples/webchat/) · [Run the example](#a2)

A stateful agent keeps its identity across events. The [room example](domains.md) counts visits and tracks a pending name confirmation. Its WebSocket adapter can replace a connection while the actor keeps both values. The [cluster track](cluster.md) exercises owner changes in a separate simulation.

<a id="a1"></a>

## A1. Typed events and one state owner

**Implemented locally.** [The program](../../crates/core/src/bot.rs) chooses the event type `M`. One `Actor<S, M>` processes one turn at a time. The [counter test](../../crates/core/tests/agents.rs) drives an actor directly without Tokio. A route borrows text from one event and checks permission before changing the counter. A separate plugin handles expiration.

A [Tokio registry](../../crates/tokio/src/registry.rs) adds a bounded FIFO queue per active key and a global limit on unfinished work. The [stream test](../../crates/tokio/tests/events.rs) uses a numbered stream as its key and appends values in arrival order, with no chat model involved.

| Choice | Telegram | Web chat |
| --- | --- | --- |
| Event | Generated `Update` | Application event carrying incoming text |
| Key | `by_chat_and_sender` by default, configurable via `session_key` | Conversation ID selected by `Registry::keyed` |
| Decision | [Shared registration rules](../../examples/shared/profile.rs) | The same `impl_scene!` rules |
| Reply | `SendMessage` addressed from the incoming message | Text frame for the requesting connection |

Applications using `relega` keep their imports and Telegram defaults. To build without Telegram, depend directly on `relega-core` and, for queued execution, `relega-tokio` with `default-features = false` on both. Specify the event type in public program and plugin signatures. Cargo can unify features when another dependency enables Telegram, and an explicit `M` keeps those signatures stable.

**Regression checks**

1. Run `cargo relega graph` and `cargo relega test agents`. Inspect normal and build dependencies for each consumer independently. The portable core builds without Tokio. The neutral runtime and web example build without the Telegram types or client.
2. Run `cargo relega test runtime` and `cargo test --locked -p relega --test scenes --test dsl`. Existing Telegram plugins, routing, polling and actor calls must still work with their original signatures.
3. Exercise [R1](runtime.md#r1) with a custom event. A rejected event remains available to its caller. For accepted turns, preserve per-key ordering, isolation and the previous session on failure.

<a id="a2"></a>

## A2. A browser agent on the same DSL

**Implemented as a local example · requires [A1](#a1).** Follow the [WebSocket walkthrough](../../examples/webchat/README.md) to start the server and exercise the browser controls without a Telegram token.

| Check | Expected outcome |
| --- | --- |
| Send `/visit` twice, reconnect, then send it again | The [room counter](domains.md#dm2) advances from 2 to 3. **New chat** starts a separate counter at zero until its first visit |
| Use two distinct session IDs and start registration with `/name` | Both enter the name step independently |
| Enter `Anya` in the first conversation, wait for the prompt, click **Reconnect**, and send `yes` | The bot replies `Done`. Sending `/name` shows `Your name is Anya` |
| Enter a different name in the second conversation | Its confirmation prompt contains only the second name |
| Decline with `no`, try again, then send `/cancel` | The second conversation leaves the form. The first retains its saved name |

The [portable room library](../../examples/room/src/lib.rs) supplies both the shared scene and the visitor counter. The [device example](../../examples/room/examples/device.rs) and WebSocket host run the same `RoomBot` plugin by implementing `TextFrame`. The Telegram plugin reuses just the registration scene. The counter records `/visit` commands per conversation. It does not track distinct people, browser tabs or connected sockets. The web server runs locally without the replica simulator.

The [loopback tests](../../examples/webchat/src/tests.rs) check two sessions, visit counts, reconnect, cancellation and reset over real WebSockets. Two sockets sharing a session get replies on the requesting socket. Binary and oversized messages never reach the actor. Invalid session IDs and requests with a foreign browser origin fail before upgrade. Keep the example on loopback. It trusts caller-supplied IDs, so anyone who knows an ID can access that conversation.

The plugin queues its reply before committing the new state. The connection writes the frame after the turn completes. The actor can therefore advance while the caller misses the reply. The client reconnects without automatically resending the last message. Idle eviction or process exit discards the in-memory state.

<a id="a3"></a>

## A3. Authenticated rooms and bot participants

**Implemented · requires [A2](#a2) and [R3](runtime.md#r3).** [Portable room state](../../examples/room/src/group.rs) and the [authenticated WebSocket host](../../examples/webrooms/README.md) extend the [addressed room](domains.md#dm1) to multiple authenticated humans and a bot participant. Each room owns key `Address(1, room_id)` for membership, visits, and shared timeline ordering; each participant's private bot dialog owns key `Address(2, (room_id, user_id))`.

Verified over real loopback HTTP and WebSockets in [`examples/webrooms/src/tests.rs`](../../examples/webrooms/src/tests.rs) and [`examples/room/tests/group.rs`](../../examples/room/tests/group.rs):

1. Every connection authenticates (`HttpOnly` cookie or `Bearer`) and authorizes room membership before upgrade (`401`/`404`/`403`) and atomically on subscribe inside the room actor. Revoking membership while two tabs are open terminates both immediately (`Close 4003`), blocks the private dialog, and rejects reconnects (`403`).
2. Concurrent messages from two members commit in one shared contiguous `seq` order observed identically by all subscribers. Bot replies appear once without self-triggering loops (`Author::Bot` ignored structurally plus `DuplicateBotReply` guard), while private registration forms stay strictly isolated.
3. Bounded per-connection outgoing queues and write timeouts evict slow readers (`Close 4008`) without stalling healthy readers, clean up subscriptions, support reconnect snapshot/gap resync, and shut down cleanly (`Close 1001`, `/healthz` transitioning to `503`).

<a id="a4"></a>

## A4. Recovery beyond a live connection

**Implemented · requires [A2](#a2), [S2](storage.md#s2), [S7](storage.md#s7), [MSG2](messaging.md#msg2), [MSG3](messaging.md#msg3), [R5](cluster.md#owners), and [R6](cluster.md#handoff).** Implemented in [`examples/webrooms`](../../examples/webrooms/README.md) (`protocol.rs` v2, [`persistence.rs`](../../examples/webrooms/src/persistence.rs), [`hub.rs`](../../examples/webrooms/src/hub.rs), [`ws.rs`](../../examples/webrooms/src/ws.rs), [`main.rs`](../../examples/webrooms/src/main.rs)) and verified by distinct tests in [`examples/webrooms/src/tests.rs`](../../examples/webrooms/src/tests.rs):

1. **Process restart (`ac_a4_1_real_os_process_restart_restores_pending_name_without_persisting_sockets`):** A real OS child process starts registration, exits, and a fresh process reopens the same SQLite database (`RELEGA_WEBROOMS_DB`) to resume the pending name confirmation using the stable key and versioned (`schema_version = 1`) domain snapshot. Socket handles are never persisted.
2. **Retries after durable admission and commit (`ac_a4_2_retries_after_durable_admission_and_after_commit_conflict_and_isolated_scopes`):** Powered by [S7](storage.md#s7) and [MSG2](messaging.md#msg2) (`SqliteDurableHost`), dropping the socket after durable admission and retrying the original `command_id` (including large `>2^53` integer strings) and payload joins the pending turn (`Accepted`), while retrying after commit returns the saved receipt (`Committed`) without executing a second turn. Mutating the payload under the same ID yields `Conflict`. Another conversation has its own isolated ID scope.
3. **Authorized cursor replay, dedup, gap, and revocation (`ac_a4_3_cursor_replay_before_live_dropped_ack_dedup_compaction_gap_and_revocation`):** Powered by [MSG3](messaging.md#msg3), reconnecting with an authorized subscription and `last_cursor` replays missed events before joining live fan-out. Dropping a cursor acknowledgment suppresses client duplicates. A cursor older than compacted retention returns an explicit `gap` frame and resynchronizes. Revoking membership blocks both replay and live delivery.
4. **Live `R5`/`R6` handoff and authorized seq fetch (`ac_a4_4_browser_registration_survives_live_r5_r6_handoff_and_authorized_seq_fetch`):** Repeats browser registration across two gateways and three live TCP+mTLS voters (`ClusterNode`) in the [entity receipt scope](domains.md#dm3) across an owner handoff, preserving queued events and pending effects. A disconnected browser fetches committed replies via `GET /rooms/{room_id}/events?from_seq=N&scope=...` subject to current membership authorization.

<a id="a5"></a>

## A5. Discord adapter

**Partial (offline fixtures, key isolation, Gateway reconnect, durable outbox, and zero-Telegram build verified; pending opt-in live token smoke run) · requires [A1](#a1) and the [A2](#a2) registration scenario.** Implemented in [`examples/discord`](../../examples/discord/README.md) (`relega-discord`), reusing the exact [`examples/shared/profile.rs`](../../examples/shared/profile.rs) (`Profile::step`) scene as Telegram and WebSocket while keeping Gateway, interactions, credentials, and REST delivery outside `relega-core` and `relega-tokio`. Tracked independently of the [Telega parity matrix](parity.md).

1. **Event mapping & reply context (`ac_a5_1_maps_message_and_interaction_fixtures_preserving_reply_target`):** Maps `twilight_model` `MESSAGE_CREATE` and `INTERACTION_CREATE` (slash `/name`, `/cancel`, and `Yes`/`No` confirmation buttons) into `DiscordEvent`, passing only pure scene text into `Profile::step` while preserving `ReplyTarget` (`ChannelMessage`, `InteractionCallback`, `ComponentUpdate`) inside the adapter and ignoring bot-authored messages.
2. **Session keys (`ac_a5_2_session_key_isolation_guild_dm_and_shared_channel`):** `Registry::keyed` uses `(guild, channel, user)` in guilds (`SessionKeyMode::PerMember`), a distinct `(channel, user)` namespace for DMs, and an explicit opt-in `(guild, channel)` key (`SessionKeyMode::SharedChannel`). Verified two users in one channel, one user across two channels, and guild vs DM separation.
3. **Local fixture scenario & Gateway reconnect (`ac_a5_3_registration_scenario_matches_telegram_and_webchat_across_gateway_reconnect`):** Verified start, blank input, name entry, decline, correction, confirmation, and `/cancel` against `twilight_model` JSON fixtures, matching [Telegram](../../tests/scenes.rs) and [WebSocket](../../examples/webchat/src/tests.rs) decisions step-for-step, asserting the originating `ReplyTarget` at every turn and surviving a Gateway reconnect while the actor remains alive.
4. **Durable adapter (`ac_a5_4_durable_replay_and_lost_remote_send_unknown_visibility`):** Backed by `SqliteDurableHost` (`S7`/`MSG2`), replaying a source event ID after reconnect/restart returns the recorded command outcome without running a second turn (and detects payload conflicts); losing an HTTP response after remote delivery leaves `EffectStatus::Unknown` visible separately from the committed command receipt and blocks automatic duplicate sends (`BlockedByUnknown`) until explicit authorized reconciliation.
5. **Build isolation & live smoke (`cargo relega graph`, `ac_a5_5_live_discord_smoke`):** `cargo relega graph` (`Build::Discord`) verifies `relega-discord` compiles with zero Telegram dependencies. The opt-in live smoke test (`#[ignore]` gated on `DISCORD_BOT_TOKEN` + `DISCORD_TEST_CHANNEL_ID`) is implemented and ready to run before advertising supported live Discord entry points.

# Relega roadmap

[Milestones](#milestones) · [Development order](#priorities) · [Telegram releases](#telegram) · [Decisions](#decisions) · [All tracks](#tracks) · [Runnable checks](#b0) · [Project README](../README.md)

**Goal.** Run the same typed application decisions in a local actor, on a small device or behind a replicated inbox. An application owns its state, events and keys. A host owns ordering and recovery. Each channel maps inputs to those keys and routes replies to the right recipient.

**End-to-end proof (verified across `MSG1`–`MSG3`/`MSG5`, `S1`–`S8`, `R1`–`R6`, `DM1`–`DM4`, `A1`–`A5`, `C1`–`C7`, `P1`–`P7`, `D1`–`D5`, `E1`–`E5`, `T1`–`T4`, `M0`–`M5`).** Two producers in one room independently submit ID 1 (`MSG1`), losing a reply across process restart recovers the saved receipt without a second turn (`S7`/`MSG2`/`A4`/`A5`/`R4`), scheduled workflows and `/remind` jobs race firing against cancellation and survive real OS restarts and live `R6` handoffs (`S4`/`MSG5`/`M3`), an ambiguous external send stays visible as `Unknown` independently of the committed receipt (`DM4`/`A5`/`E2`), the full restaurant dialog (`M4`) recovers mid-subdialog and mid-confirmation across real OS child-process crashes (`D2`–`D5`/`E3`/`T3`), persistent `Flow` (`D2`) recovers across PostgreSQL 17, Redis 7.4, and Valkey 8 (`S5.3` in CI), and all 11 Telega parity examples plus 5 standalone external consumer builds pass offline (`M0`–`M5`, `T4`). The only remaining targets require external secrets or physical hardware: running the opt-in live Discord smoke test (`A5.5`) and physical ESP32 board power-loss runs (`H1`–`H5`).

<a id="milestones"></a>

## Framework milestones

| Capability | Evidence now | What remains to prove |
| --- | --- | --- |
| [Agents and channels](roadmap/agents.md) | **Implemented (`A1–A4`); `A5` partial.** Typed events, per-key queues, Telegram registration, WebSocket demo ([A2](roadmap/agents.md#a2)), authenticated rooms ([A3](roadmap/agents.md#a3)), SQLite + live cluster recovery ([A4](roadmap/agents.md#a4)), and standalone Discord adapter ([A5](roadmap/agents.md#a5)) verified offline without Telegram | Run the opt-in live Discord token smoke check (`ac_a5_5_live_discord_smoke`) before advertising live Discord entry points |
| [Addressed domains](roadmap/domains.md) | **Implemented (`DM1–DM2`, `DM4`; `DM3` simulated with `S8.5` compaction & `Command::PruneReceipts`).** Pure visitor aggregate, entity receipt scopes, explicit replica log compaction + receipt pruning, and live multi-gateway external delivery with `Unknown` reconciliation | Tune automatic retention/budget policies before deploying a voter on a resource-constrained host |
| [Messaging](roadmap/messaging.md) | **Implemented (`MSG1–MSG3`, `MSG5`); `MSG4` partial.** Multi-producer `MessageHost`, durable SQLite/PostgreSQL intake/outbox + polling/webhook ([R4](roadmap/runtime.md#r4))/browser ([A4](roadmap/agents.md#a4)) recovery, resumable fact streams with gap resync, durable schedules & workflows (`MSG5`), and certified HTTP/WS, Bounded CBOR (`RLCB`), Peer TCP+mTLS, and host-certified MQTT 5 QoS 1 profiles | Certify the MQTT 5 QoS 1 wire profile on a physical ESP32 board ([H5](roadmap/esp32.md#h5)) |
| [Persistence](roadmap/storage.md) | **Implemented (`S1–S8`).** Versioned snapshots with epoch fencing, two-transaction SQLite WAL (`synchronous=FULL`) intake/completion with child-process crash tests, scheduled jobs (`S4`, [`examples/group`](../examples/group/README.md)), PostgreSQL 17 (KV + `PostgresDurableHost` `S7`/`S8.3` child-process crash suite + `D2` Flow recovery) + Redis 7.4 + Valkey 8 (`S5`, wired into CI `backends` job), optional event sourcing & safe two-phase compaction (`S8`), and real-disk replicated partition logs with compaction (`S6`/`S8.5`) | Physical ESP32 flash power-cut runs (`H4`–`H5`) |
| [ESP32](roadmap/esp32.md) | **Cross-builds (`H0`); `H4`–`H5` partial on host (`relega-device`); `H1`–`H3` planned.** Portable room, CBOR (`relega-core`), `#![no_std]` `FlashStore` + MQTT 5 QoS 1 (`relega-device`), cluster core, and Telegram example cross-build for ESP32-C3, ESP32-C6, and Classic ESP32 (Xtensa) in CI | Run on physical boards (`H1`–`H5`), measure binary/stack/heap on hardware, and power-cut a pending command before claiming on-board flash recovery |
| [Distribution](roadmap/cluster.md) | **Implemented & Formally Verified (`S6`, `R5`, `R6`, `DM4`, `S8.5`, `Reconfigure`, Telegram ingress, auto-migration, TLA+/DST/Linearizability).** Live TCP+mTLS voters and non-voting workers on real `fsync` disks (`relega-cluster-net`), SWIM/HRW placement, Joint Consensus `Reconfigure` (`3->3`/`3->5`/`5->3`), consensus-log compaction with authenticated chunked `InstallSnapshot`, cluster Telegram webhook/polling (`relega-cluster-telegram`), opt-in `AutoMigrationController`, `cargo relega bench`, TLC (>105M states), 64-seed DST, BFS model checker, and Jepsen Wing–Gong linearizability | Keep `AutoMigrationController` disabled by default until thresholds are tuned for a specific production workload |
| [Workflows and dialogs](roadmap/dialogs.md) | **Implemented (`D1`–`D5`, `E3`, `T3`, `M4`, `S5.3`).** Short `wait` matchers/miss policy (`D1`), persistent `Flow` + `DurableFlowDriver` + `MSG5` races + PostgreSQL/Redis/Valkey `S5.3` recovery (`D2`), multi-flow registry/composition/subflows/fork-join (`D3`), live-message `Dialog` engine with mandatory `@<rev>` stale guards (`D4`), 9 widget kinds + 2-level nested subdialogs (`D5`), `dialog!` macro DSL & `BotCommands` derive, standalone `relega-i18n` (`E3`), `DialogDriver`/DOT+Mermaid graphs/56 `insta` core snapshots (`T3`), and full M4 restaurant acceptance suite ([`examples/restaurant`](../examples/restaurant/README.md)) with real OS child-process crashes in Step 4 and Steps 6–7 plus full `booking_dialog_graph` | None on host/cluster |
| [Plugins and Telegram ecosystem](roadmap/plugins.md) | **Implemented (`C1`–`C7`, `P1`–`P7`, `E1`–`E5`, `T1`–`T4`, `M0`–`M5`).** Bot API 10.5 client + transports + queue/broadcast, all 29 update kinds, static router & `impl_scene!` DSL, middleware/roles/rate-limiting, command sync + static `allowed_updates` on Polling and Webhook (`R4`), `RichText`/streaming + `AC-P5.5` logged effects, keyboards/callbacks/`click("label")`, albums & `ChatActionGuard`, group bot 08 ([`examples/group`](../examples/group/README.md)), webhook 09 ([`examples/webhook`](../examples/webhook/README.md)), restaurant 06 ([`examples/restaurant`](../examples/restaurant/README.md)), deep links & inline (`E1`), Stars/payments/paid media in [`examples/store`](../examples/store/README.md) (`E2`), Mini Apps [`relega-webapp`](../crates/webapp/README.md) (`E4`), reactions + Bot API 10.4 suite (`E5`), 5 standalone external consumer builds, and [operations guide](operations.md) (`T4`) | Optional live Telegram API smoke checks remain separate from the reproducible offline suite |

See [what an acknowledgment proves](messaging.md#acknowledgments) before relying on any milestone. A successful cross-build says nothing about power-loss behavior. A simulated crash exercises the protocol and leaves filesystem and transport behavior untested.

<a id="priorities"></a>

## Development order

This is the framework development sequence and its current verification status. Keep [no-Telegram builds](roadmap/agents.md#a1), [ESP32 cross-compilation](roadmap/esp32.md#h0) and the existing Telegram entry points working throughout. Stages 1–4 and 6–7 plus all Telegram release milestones (`M0`–`M5`) are implemented and verified on host/cluster; the remaining hardware/live targets are Stage 5 on physical ESP32 boards (`H1`–`H5`) and the opt-in live Discord smoke check (`A5.5`).

| Order | Status | Work and dependencies | Evidence to advance |
| --- | --- | --- | --- |
| 1. Messaging | **Implemented** | [MSG1](roadmap/messaging.md#msg1) on [DM1–DM2](roadmap/domains.md#dm1) and [A1](roadmap/agents.md#a1) | Distinguish `Tell`, `Ask`, `Query` and `Signal`. Two authenticated producers reuse the same numeric ID safely. A timeout does not cancel an admitted command |
| 2. Persistence | **Implemented** | [S1](roadmap/storage.md#s1) and [S2](roadmap/storage.md#s2) for versioned snapshots, [S3](roadmap/storage.md#s3) for reservations, [S7](roadmap/storage.md#s7) for atomic intake and completion | Resume [registration](roadmap/releases.md#registration) in a new process. Kill it again after admission and recover the queued confirmation. Reject stale writers |
| 3. Reliable delivery | **Implemented** | [MSG2](roadmap/messaging.md#msg2), [T2](roadmap/testing.md#t2) and the SQLite outbox | Recover the same reply or refusal. Deduplicate a retried effect at a capable receiver. Preserve `Unknown` after an ambiguous non-idempotent send |
| 4. Events | **Implemented** | [MSG3](roadmap/messaging.md#msg3) for publication and subscription, optional [S8](roadmap/storage.md#s8) for event sourcing | Independent readers recover by cursor. A lagging reader detects a gap. Replaying a checkpoint and its tail produces the original state without sending effects |
| 5. Embedded operation | **Partial on host** (hardware open) | [H1–H5](roadmap/esp32.md#h1) and selected [MSG4](roadmap/messaging.md#msg4) profiles | Run offline, bound flash writes, interrupt power and reconnect over WebSocket or MQTT. Verify broker and application acknowledgments separately |
| 6. Distribution | **Implemented** | [S6](roadmap/cluster.md#disk), [R5](roadmap/cluster.md#owners), [R6](roadmap/cluster.md#handoff), [DM4](roadmap/domains.md#dm4) and [MSG4](roadmap/messaging.md#msg4) | A minority cannot admit work. A new owner resumes the same sequence and effects. The previous epoch cannot commit or discard an intent |
| 7. Workflows | **Implemented** | [S4](roadmap/storage.md#s4), [MSG5](roadmap/messaging.md#msg5) and [D2](roadmap/dialogs.md#d2) | Race firing against cancellation. Resume a [booking](roadmap/parity.md#restaurant) at the right step, including an explicit compensation when a later service fails |

### Channel and platform checks

- **WebSocket.** Keep [A2](roadmap/agents.md#a2) runnable without accounts. Authenticated multi-user rooms ([A3](roadmap/agents.md#a3)) and full SQLite + live cluster recovery ([A4](roadmap/agents.md#a4)) are implemented in [`examples/webrooms`](../examples/webrooms/README.md).
- **Telegram.** All milestones [M0](#b0)–[M5](roadmap/releases.md#m5) are implemented and verified offline on Bot API 10.5 (`11/11` parity examples: `00`–`10`, `5/5` standalone external consumer builds on pinned Rust and MSRV `1.100.0`, `S5.3` PostgreSQL 17 / Redis 7.4 / Valkey 8 `D2` Flow recovery in CI, and [operations guide](operations.md)).
- **Discord.** [A5](roadmap/agents.md#a5) is implemented in [`examples/discord`](../examples/discord/README.md) with zero Telegram dependencies (`cargo relega graph`), reusing `Profile::step`, key isolation, Gateway reconnect, and durable SQLite `Unknown` effect tracking; the opt-in live token smoke test (`ac_a5_5_live_discord_smoke`) remains gated on `DISCORD_BOT_TOKEN` + `DISCORD_TEST_CHANNEL_ID`.
- **ESP32.** [Standalone, Edge and Remote](roadmap/esp32.md#roles) describe who owns each decision. Keep a server-owned desired configuration separate from device-owned observations. Running a voter on the board is unnecessary. `relega-device` (`FlashStore` + MQTT 5 QoS 1) and `relega-core` CBOR (`RLCB`) pass host tests and cross-compile for C3/C6/Xtensa; physical board runs (`H1`–`H5`) remain open.

<a id="telegram"></a>

## Telegram releases

The [release scenarios](roadmap/releases.md) measure the Telegram adapter against the [parity matrix](roadmap/parity.md). Framework work can advance independently. A completed client feature contributes to a release even when the end-to-end example remains open. Version numbers and dates are unassigned.

| Milestone | Scope | Exit check |
| --- | --- | --- |
| [M0 · Prototype](#b0) · done | Local routing, scenes and admin flow | Two independent users, access denial and unchanged state on rejection |
| [M1a · Generated API](roadmap/client.md#c4) · implemented | [C1](roadmap/client.md#c1), [C4](roadmap/client.md#c4) | Reproduce Bot API 10.5, 194 methods, 997 parameter occurrences and all 29 update kinds |
| [M1b · Echo](roadmap/releases.md#m1b) · implemented | [C2](roadmap/client.md#c2), [C7](roadmap/client.md#c7), [P1](roadmap/plugins.md#p1), [R1–R2](roadmap/runtime.md#r1), [T1](roadmap/testing.md#t1), early C5 and T2 checks | One `app(api)` runs offline and in a standalone process in CI on Bot API 10.5, catching wrong recipients, indeterminate sends, queue overload, and shutdown hangs |
| [M2 · Admin](roadmap/releases.md#m2) · implemented | [C3](roadmap/client.md#c3), [C5](roadmap/client.md#c5), [P2–P7](roadmap/plugins.md#p2), [D1](roadmap/dialogs.md#d1), [T1.8](roadmap/testing.md#click) | Send an album, revoke a grant, sync localized menus + static `allowed_updates`, and reject stale or repeated purges |
| [M3 · Operations](roadmap/releases.md#m3) · implemented | [C6](roadmap/client.md#c6), [R3](roadmap/runtime.md#r3), [R4](roadmap/runtime.md#r4), [S1–S4](roadmap/storage.md#s1), [S7](roadmap/storage.md#s7), [MSG2](roadmap/messaging.md#msg2), [T2](roadmap/testing.md#t2), examples 08 & 09 | Polling `[41, 43, 44]` gap recovery, `S7` crash matrix, webhook 09 (`examples/webhook`), group bot 08 (`examples/group`: `2`/`5`/`9` counters, `/remind` real OS restart, two-worker CAS), multi-member & `by_chat` registration SQLite restarts (`sqlite_kv.rs`), bot-level `C6`+`T2` Burst vs Smooth broadcast + lazy cancel/report-drop (`queue_broadcast.rs`), and 100k-key actor scale (`post_r6_bench.rs`) verified |
| [M4 · Booking](roadmap/releases.md#m4) · implemented | [D2–D5](roadmap/dialogs.md#d2), [E3](roadmap/ecosystem.md#e3), [T3](roadmap/testing.md#t3) (done) | Resumes restaurant 06 after real OS child-process crashes (Step 4 mid-child address subdialog and Steps 6–7 `S3`/`S7`/`MSG5` crash matrix); repeated confirmation creates one booking; 56 core + 8 restaurant `insta` snapshots (including full `booking_dialog_graph`) verified |
| [M5 · Telega parity](roadmap/releases.md#m5) · implemented | [E1–E2](roadmap/ecosystem.md#e1), [E4–E5](roadmap/ecosystem.md#e4), [S5](roadmap/storage.md#s5), [T3](roadmap/testing.md#t3), [T4](roadmap/testing.md#t4) | Store 10 (`examples/store`), `relega-webapp`, typed reactions, all 29 events, Bot API 10.4/10.5 suites, `S5.3` `D2` Flow recovery across PostgreSQL 17/Redis 7.4/Valkey 8 in CI, all 11/11 parity examples, 5 standalone external consumers (`echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer`), crate README/license checks, and [operations guide](operations.md) verified |

The [Rust library comparison](rust-telegram-bots.md#core) informs exact request assertions, controlled time, typed command arguments and the distinction between write conflicts and backend failures. Test redelivery on registration before introducing nested booking windows.

## Dependencies between framework and adapter milestones

Arrows show selected prerequisites. The [track pages](#tracks) define the full checks. Each [wire profile](roadmap/messaging.md#profiles) is certified with its adapter after the shared formats are specified. Local storage and the replica driver can progress independently. Sharing the session codec matters at handoff. Optional replay does not block the first persisted form.

```mermaid
flowchart TD
    Local["A1, R1, DM1–2 · local agents"] --> MSG1["MSG1 · identity"]
    Local --> S2["S1–2 · state and schema"]
    S2 --> S7["S7 · durable turns"]
    Intake["R2, S3 · intake and reservations"] --> S7
    MSG1 --> MSG2["MSG2 · reliable delivery"]
    S7 --> MSG2
    MSG2 --> MSG3["MSG3 · subscriptions"]
    S7 --> S8["S8 · optional replay"]
    S2 --> Jobs["S4 · scheduled jobs"]
    Jobs --> MSG5["MSG5 · durable workflows"]
    MSG2 --> MSG5
    MSG1 --> MSG4["MSG4 · formats and fixtures"]
    Local --> H1["H0–1 · offline device"]
    H1 --> Device["H4–5 · reconnect and flash"]
    MSG4 --> Device
    S6["S6 · replicated log"] --> R5["R5 · peer network"]
    R5 --> R6["R6 · handoff"]
    S2 --> R6
    R5 --> DM4["DM4 · external delivery"]
    Local --> A2["A2 · browser demo"]
    A2 --> A5["A5 · Discord"]
    A2 --> A4["A4 · web recovery"]
    S7 --> A4
    R6 --> A4
```

<a id="decisions"></a>

## Architectural commitments

| Scope | Accepted and implemented | Open extension or operational gate |
| --- | --- | --- |
| Program | [Static plugins and scenes](decisions/accepted/architecture/static-bot.md), [domain decisions](decisions/accepted/architecture/domain.md), [portable core](decisions/accepted/architecture/esp32.md), and [multi-producer operations (`MSG1`)](roadmap/messaging.md#msg1) | On-board ESP32 hardware runs (`H1`–`H5`) |
| Local host | [One owner per active key](decisions/accepted/architecture/session-actors.md), [polling](decisions/accepted/architecture/polling.md), and [durable admission/completion (`S7`/`MSG2`/`MSG3`/`MSG5`/`S8`)](decisions/proposed/architecture/durable-turns.md) on SQLite and PostgreSQL (plus `S5.3` `D2` Flow recovery in CI and Example 08) | None on host |
| Replication | [Sans-I/O protocol and simulator](decisions/accepted/architecture/cluster-core.md), [Joint Consensus reconfiguration & compaction](decisions/accepted/architecture/cluster-reconfig-compaction.md), and [live TCP+mTLS cluster (`S6`/`R5`/`R6`/`DM4`)](decisions/proposed/architecture/distributed-chats.md) | Workload calibration before enabling `AutoMigrationController` by default |
| Telegram | [Generated model](decisions/accepted/architecture/bot-api.md), [standalone client](decisions/accepted/architecture/client.md), [HTTP adapters](decisions/accepted/architecture/http-transports.md), [scenario DSL](decisions/accepted/testing/conversation.md), `M0`–`M5`, `E1`–`E5`, `T1`–`T4`, and [operations guide](operations.md) | Optional live Discord smoke (`A5.5`) and hardware ESP32 runs (`H1`–`H5`) |

The [decision index](decisions/README.md) records alternatives and trade-offs. [Messaging and recovery](messaging.md) defines the proposed terms and maps them to today's actual APIs.

<a id="tracks"></a>

## All tracks and acceptance criteria

**Implemented** means the stated scope has code and tests. **Simulated** means the protocol ran under controlled virtual I/O. **Partial** identifies the missing check. **Planned** describes a target. API sketches can change.

| Track | Questions it answers |
| --- | --- |
| [Agents and adapters · A1–A5](roadmap/agents.md) | What is shared across Telegram, WebSocket, device input and a future Discord adapter? |
| [Domains · DM1–DM4](roadmap/domains.md) | Who owns a room, validates a command and records its fact? |
| [Messaging · MSG1–MSG5](roadmap/messaging.md) | How do calls, events, delivery policies, cursors and schedules behave? |
| [Runtime · R1–R6](roadmap/runtime.md) | When is work accepted, who can process it and how does intake stop? |
| [Storage · S1–S8](roadmap/storage.md) | What must survive a crash, and when can receipts or history be pruned? |
| [Cluster · S6, R5, R6](roadmap/cluster.md) | How do we test the same protocol on three independent processes? |
| [ESP32 · H0–H5](roadmap/esp32.md) | What runs on a board, how much memory does it need and who owns offline changes? |
| [Dialogs · D1–D5](roadmap/dialogs.md) | How do scenes, persistent flows, windows and navigation compose? |
| [Plugins · P1–P7](roadmap/plugins.md) | How do routing, grants, commands and reply rendering work? |
| [Bot API · C1–C7](roadmap/client.md) | How do we generate requests, handle files, classify failures and rate-limit sends? |
| [Telegram features · E1–E5](roadmap/ecosystem.md) | How do payments, localization, Mini Apps and specialized events integrate? |
| [Testing and release · T1–T4](roadmap/testing.md) | Which assertions, fault tests and independent consumer builds qualify each claim? |
| [Telegram releases · M1b–M5](roadmap/releases.md) | Which end-to-end bot example closes each milestone? |
| [Telega parity](roadmap/parity.md) | Which source behaviors, examples and companion packages are still missing? |

The Telegram baseline is [Telega in Gleam, revision `f29d114`](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/), package version 4.0.1. That revision already includes changes from [Unreleased](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/CHANGELOG.md). We compare bot behavior, client, operations, testing tools, and add-on packages. For Erlang-specific designs, we verify equivalent behavior in Rust. Items from old Telega roadmaps without a working implementation do not count as porting debt.

For the protocol, we check sets of methods, fields, result types, and update variants. For the Telegram adapter, we separately reproduce [11 bots](roadmap/parity.md#examples) and audit [add-on packages](roadmap/parity.md). When updating the contract, we preserve the original comparison baseline.

<a id="b0"></a>

## B0. What Can Be Verified Today

Run the [development checks](dx.md#behavior) from the repository root. The following tests need no bot token.

| Command | What it exercises | Boundary |
| --- | --- | --- |
| `cargo relega test agents` | [Application events](../crates/core/tests/agents.rs), [CBOR wire](../crates/core/tests/cbor_wire.rs), [device MQTT5/FlashStore](../crates/device/tests/mqtt5_and_cross_version.rs), [queues](../crates/tokio/tests/events.rs), [room](../examples/room/), [browser](../examples/webchat/), [webrooms (`A3`/`A4`)](../examples/webrooms/), [Discord (`A5`)](../examples/discord/), simulator and [Telegram scene](../tests/scenes.rs) | Loopback/SQLite/fixture suites need no live Telegram or Discord token; device tests run on host |
| `cargo relega test cluster` | [Network faults](../crates/cluster/tests/network.rs), [64-seed DST + BFS model checker](../crates/cluster/tests/dst_chaos.rs), [live TCP+mTLS `relega-cluster-net` tests, Reconfigure/Compaction & Jepsen linearizability](../crates/cluster-net/tests/distributed_verification.rs), [cluster Telegram ingress](../crates/cluster-telegram/tests/cluster_telegram.rs), and [chat handoff](../tests/distributed_chats/main.rs) | Loopback multi-process voters on local disk; formal TLC specs run via `cargo relega tla` |
| `cargo relega test runtime` | [Polling and local HTTP](../crates/tokio/tests/poll_http.rs), [keys](../crates/tokio/tests/session_keys.rs), [supervision](../crates/tokio/tests/supervision.rs), [`D1` waits](../crates/tokio/tests/d1_waits.rs), [`P3`/`P4`/`P7` runtime](../crates/tokio/tests/p3_p4_p7_runtime.rs), and [`C6` queue/broadcast](../crates/tokio/tests/queue_broadcast.rs) | Process-local `relega-tokio` suite; durable SQLite/Axum/Flow suites run under `cargo relega check` |
| `cargo relega test client` and `cargo relega test http` | [Typed requests](../crates/client/README.md), [reqwest](../crates/reqwest/README.md) and [ureq](../crates/ureq/README.md) with multipart, downloads and error handling | Mock and loopback endpoints. [Retry and broadcast](../crates/client/README.md#outbound) state is local |
| `cargo relega test testing` | [Admin](../examples/admin_feature/admin.rs), registration, [P1 updates](../tests/p1_updates.rs), [P2/P3 routing & middleware](../tests/p2_p3_routing_middleware.rs), [P5/P6 replies & keyboards](../tests/p5_p6_replies_and_keyboards.rs), [E5 reactions & 10.4](../tests/e5_reactions_and_104.rs), [compile-fail diagnostics](../tests/compile_fail.rs), [conversation assertions](../crates/testing/README.md), [concurrent key-owner rig](../crates/testing/tests/rig.rs), and [T3 56-snapshot dialog suite](../crates/testing/tests/t3_snapshots.rs) | State and outgoing requests in one process |
| `cargo relega test consumer` | [5 standalone external consumers](../tests/standalone/) (`echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer`) built outside the workspace on Bot API 10.5 with dependency-isolation checks | Loopback Bot API servers, no real token |
| `cargo relega test backends` | [S5 PostgreSQL 17](../crates/postgres/tests/postgres_s5.rs) (`KV` + `PostgresDurableHost` `S7`/`S8.3` crashes + `D2` Flow recovery), [Redis 7.4, and separate Valkey 8](../crates/redis/tests/redis_s5.rs) (`KV` + `D2` Flow recovery) suites | Runs in CI `backends` job or locally via Docker / `RELEGA_*_URL`; zero silent skips |
| `cargo relega tla` and `cargo relega bench` | [TLC formal specs](../specs/tla/README.md) (>105M states across consensus, ownership, and Joint Consensus reconfig/compaction) and release-mode post-`R6` load/auto-migration + 100k-key `T2` scale benchmarks | Local JVM/TLC and loopback multi-process release benchmark |
| `cargo room-c3` and `cargo room-c6` | [Device adapter](../examples/room/examples/device.rs) and portable room (plus `relega-core` CBOR, `relega-device`, and `relega-cluster` in CI) | Requires the target toolchains. See [H0](roadmap/esp32.md#h0) for Xtensa and the Telegram builds |
| `cargo relega check` | [Graph](../xtask/src/graph.rs), generated files, lint (including crate manifest/README/license checks), feature-isolation checks, workspace tests (including SQLite `S1`–`S4`/`S7`–`S8`/`R4`/`P5`/`P7`, `relega-axum`, `relega-flow`, `relega-i18n`, `relega-webapp`, `examples/group`, `examples/restaurant`, `examples/store`, `examples/webhook`, `m2_examples_acceptance`) and strict Rustdoc | Separate commands cover ESP32 cross-builds, external backends, TLC, and standalone consumers |

For an interactive check, run `cargo run --locked -p relega-webchat` and follow the [reconnect scenario](roadmap/agents.md#a2).

In the [admin panel test](../tests/dsl/conversation.rs), two users interact with the same bot. Denying the second user does not reset the first user's upload.

```rust
conversation()
    .as_user(1)
    .send("/media Summer")
    .expect_state(|s| matches!(s, Media::Upload { album, .. } if album == "Summer"))
    .as_user(2)
    .send("/media")
    .expect_reply("No media permissions")
    .as_user(1)
    .send_photo()
    .expect_reply("Photo saved")
    .run(admin_bot, Media::default);
```

## Open questions and verification gates

| When | What to Verify | Signal to Revisit the Design |
| --- | --- | --- |
| Before adding a channel | Run [A1 and A2](roadmap/agents.md) with an application-defined event and an independent dependency graph | A scene needs a fabricated Telegram update, a socket in its state, or an HTTP adapter to compile |
| On every contract update | Required parameters, mutually exclusive addresses, result unions, and file sources | A valid callback-only request cannot be constructed, or an invalid response is treated as success. Pause template expansion and add a representative test |
| Before publishing the DSL | Type inference across module boundaries, route ordering, lifetimes of `Res`, `State`, and `Grant` | Two plugins require `dyn`, spelling out the entire chain type, or only fail to compile at `run`. Check groups and short signatures first. Measure static dispatch cost via [T1 benchmarks](roadmap/testing.md#t1) |
| Before durable intake | Crash on both sides of [admission](decisions/proposed/architecture/durable-turns.md#admission) and completion | An acknowledged input disappears, a changed payload wins a duplicate race or a stale owner commits |
| Before reliable external effects | Lose the receiver response and interrupt the local acknowledgment | A non-idempotent send silently repeats or a new owner loses the unresolved record |
| Before compacting history | Exercise a slow subscriber, an offline producer and a damaged checkpoint | A retry mutates state again inside the promised window, or a gap passes unnoticed |
| Before shipping on a board | Interrupt power during each flash write and exhaust the pending queue | The counter regresses, an ID is reused or the device acknowledges a lost request |
| Before the first persisted dialog | Stable keys, schema versions, expiration, protection against stale actions | An app upgrade resets a form, or an old button mutates a new booking. Block release until a migration test passes |
| Before [networked launch](roadmap/runtime.md#r5) | Key and protocol versions, verifying a worker outside the replica trio, refusal on quorum loss | During a partition, two nodes make decisions for the same agent, or losing the first node halts the whole network |
| After [manual handoff](roadmap/cluster.md#load) | When to move a busy actor, how to compact the log, and how to change replica membership | Frequent ping-pong handoffs, a lost ticket, or two owners for one session |
| Before claiming parity | Divergences from Telega, MSRV, crate compatibility, example matrix | Any unexplained gap sends the corresponding task back to active work |

**How to close a task.** For each criterion, link to code and a test, including an error path. Move the settled contract into crate documentation and replace sketches with runnable examples. Run the applicable [T4](roadmap/testing.md#t4) checks. For Telegram changes, update the [parity matrix](roadmap/parity.md). A milestone closes on its end-to-end test.

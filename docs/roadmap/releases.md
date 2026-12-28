# Telegram Releases and Agent Compatibility

[Roadmap](../roadmap.md) · [M1b. Echo](#m1b) · [M2. Admin](#m2) · [M3. Recovery](#m3) · [M4. Restaurant](#m4) · [M5. Store & release](#m5)

M1b through M5 track the [11 Telegram examples](parity.md#examples). [Web chat](agents.md), [distributed chats](cluster.md), and [ESP32](esp32.md) have separate acceptance criteria. A change to shared code must also pass the following checks.

| Shared behavior | Telegram consumer | Independent consumer |
| --- | --- | --- |
| [A1 · Typed events](agents.md#a1) | Compile the existing `Bot<S, E, D>`, `Plugin`, and `ChatActor<S>` examples with their original signatures | Build the core and registry separately with default features disabled |
| [A2 · Dialog transitions](agents.md#a2) | Run [registration](../../tests/scenes.rs) through the Telegram adapter | Run the same scene through two WebSocket conversations, reconnect one before confirming, and verify isolation |
| [DM1–DM3 · Command receipts](domains.md) | Retain bot-wide update IDs, including retries to the same chat and conflicts across chats | Use the same command ID independently in two rooms. A replay in one room must preserve its count |
| [R1 · Queue ownership](runtime.md#r1) | Re-run the group admission test with per-member and shared keys | Use an application event and a bounded mailbox. A full queue returns the rejected event and leaves other keys responsive |

<a id="m1b"></a>

## M1b. One echo in tests and a standalone app

**Implemented on Bot API 10.5.** Verified across the [standalone Echo 00 project](../../tests/standalone/echo/) (`cargo relega test consumer` in [CI](../../.github/workflows/ci.yml) on pinned Rust and MSRV `1.100.0`), [P1 update normalization](../../tests/p1_updates.rs), [compile-fail diagnostics](../../tests/compile_fail.rs), [concurrent key-owner rig](../../crates/testing/tests/rig.rs), and [loopback polling](../../crates/tokio/tests/poll_http.rs), preserving all original consumer signatures.

| Order | What to do | How to catch a regression |
| --- | --- | --- |
| 1. Lock in the baseline [T1](testing.md#t1) | In a standalone Cargo project, depend on the facade with `tokio` and keep `relega-testing` in dev-dependencies. Put a passthrough plugin before echo. Run `/start`, `/help`, and two texts through a single `app(api)` | Swap recipient or method while keeping the text identical. Request type and field assertions pinpoint the failing turn. For type mismatches, missing services, and missing grants, verify compiler diagnostics on the registration line |
| 2. Verify the schema upgrade [C7](client.md#c7) | Diff the two snapshots and verify [C1](client.md#c1) and [C4](client.md#c4) changes. Check the migration of `getMe` from `User` to `BotFullInfo` across the client, mocks, polling startup, and `on_start`. Update the [porting notes](../../crates/client/PORTING.md) | Change one field's type without changing the method count; the check must name the modified field. Re-run step 1 on the new schema and verify old data either decodes or produces a clear error |
| 3. Separate key and reply target [P1](plugins.md#p1) | For every update variant, verify initiator, session key, and allowed replies. Cover commands, forum topics, business connections, and chatless callbacks separately | With only `inline_message_id`, answering the callback and editing the inline message succeed; trying to send a private-chat text to the author stops before HTTP |
| 4. Classify request outcomes [C2](client.md#c2) and [part of C5](client.md#c5) | Compare [async reqwest](../../crates/reqwest/tests/http.rs) and [blocking ureq](../../crates/ureq/tests/http.rs) against local servers. For a custom transport, repeat the [Tokio-free check](../../crates/client/tests/independent.rs) | Server receives the body and drops the response. `sendMessage` shows one attempt and `Outcome::Unknown`. [Polling](../../crates/tokio/tests/resilience.rs) retries a transient read with the previous offset. Invalid input is permanent |
| 5. Verify session owners [R1](runtime.md#r1), [R2](runtime.md#r2), and [part of T2](testing.md#t2) | Port the [group admission test](../../crates/tokio/tests/admission.rs) into the bot-author testing API. Pause one turn on a barrier. Repeat with a different key selector. Delay the old owner's exit until after its successor starts | With separate keys the second member replies immediately; with a shared key it waits its turn. The old task cannot delete its successor. After eviction, zero slots or tasks remain for that key |
| 6. Repeat the external run [00](parity.md#examples) | On MSRV and the pinned Rust version, run the test and a standalone process against a local Bot API. Wait for the reply, check the next offset, and interrupt a long poll via SIGINT | Extra sends, shutdown hangs, dependence on a sibling checkout, or having to spell chain types block release. Record dependency count, time to first reply, and [dispatch benchmarks](testing.md#t1) |

Run steps 3–5 on the pinned schema. CI only needs a local server. [Running real polling](../../crates/tokio/README.md) modifies the bot's webhook settings.

<a id="registration"></a>

### First persistence check after R1

**Implemented.** Verified across real OS child-process SQLite restarts for single-user fencing, two-member group isolation (`by_chat_and_sender`), and shared `by_chat` confirmation in [`sqlite_kv.rs`](../../crates/sqlite/tests/sqlite_kv.rs) (`ac_s2_sqlite_registration_survives_restart_and_fences_stale_owner`, `ac_m3_registration_two_member_group_isolation_by_chat_restart_and_error_taxonomy`), schema version/migration/conflict separation (`RevisionConflict`, `StaleOwnerEpoch`, `Storage`) in [`storage.rs`](../../crates/storage/tests/storage.rs) and [`sqlite_kv.rs`](../../crates/sqlite/tests/sqlite_kv.rs), and `A4` real OS process web restart in [`examples/webrooms/src/tests.rs`](../../examples/webrooms/src/tests.rs). Uses read and compare-and-set from [S1](storage.md#s1) and key, versioning, and codec from [S2](storage.md#s2). One SQLite file and two sequential process runs are enough.

1. In one group, two members start [registration](../../tests/scenes.rs). The first enters "Anya"; the second is still choosing a name. Wait for both sessions to persist and the prompt "Save name Anya?" to appear.
2. Stop the process, reopen the same file, and reply "yes" as the first member. Verify "Done", the saved name, and the second member's unchanged step.
3. In a separate run, select `by_chat`. The first member enters a name; after restart, the second confirms it. Both read the same saved result.
4. Repeat reads with an older version and an unknown version. A failed migration leaves the original record intact. Under concurrent writes, distinguish stale version, lost ownership, and disk failure.
5. For [A4](agents.md#a4), repeat the restart against a web conversation with a fresh socket. Verify recovery from the stored step even if the browser has no local transcript.

This proves recovery **between turns**. [Chat migration to another machine](cluster.md#handoff) requires the same session format. Durability of an accepted but unprocessed reply is verified separately in [M3](#m3).

<a id="m2"></a>

## M2. Admin feature as a pluggable module

**Implemented (`P2`–`P7`, `D1`, `C3`, `C5`, `T1.8`).** Verified in [`examples/admin_feature/admin.rs`](../../examples/admin_feature/admin.rs), [`tests/dsl/`](../../tests/dsl/main.rs), [`tests/p2_p3_routing_middleware.rs`](../../tests/p2_p3_routing_middleware.rs), [`crates/tokio/tests/p3_p4_p7_runtime.rs`](../../crates/tokio/tests/p3_p4_p7_runtime.rs), [`crates/sqlite/tests/p7_logged_albums.rs`](../../crates/sqlite/tests/p7_logged_albums.rs), and [`tests/m2_examples_acceptance.rs`](../../tests/m2_examples_acceptance.rs). Confirmation uses typed inline buttons and `CallbackCodec`, counting clear operations separately from user replies.

| Step | What to combine | Exit criterion |
| --- | --- | --- |
| Commands and permissions | [P2](plugins.md#p2), [P3](plugins.md#p3), [P4](plugins.md#p4). Plug the module into a bot with its own services and fallback handler. Derive menu and subscription from command metadata | `/limit 5` passes the number; invalid input sends usage guidance. Foreign commands pass through. Rejection ends the turn. The permission service runs only for matching branches |
| Confirmation | [D1](dialogs.md#d1), [P6](plugins.md#p6), and [label-based clicks](testing.md#click). Show the clear prompt and capture the button. In separate runs, switch user, revoke permission, or open a new request | Clicks from another session, after permission revocation, or on a stale button cause zero clears. Two clicks on a valid button cause one. An old button never closes a newer confirmation. `/cancel` remains available after permission revocation |
| Files and time | [C3](client.md#c3), [P7](plugins.md#p7), controlled clock [T2](testing.md#t2). Mix an uploaded photo, file, and URL; interleave two albums. Abort a download | Each album goes to its own owner. An old timer does not flush a new album. No partial file or lingering typing indicator remains |
| Replies and retries | [P5](plugins.md#p5), [C5](client.md#c5) integration with the [retry tests](../../crates/client/tests/middleware_retry.rs). Split formatted text with emoji, edit a draft, and finish a stream | The final message has accurate entity spans and no trailing cursor. Cancellation aborts retry backoff. A one-shot stream is never read twice |

**M2 acceptance.** [Examples 01–03](parity.md#examples), keyboards and rate limiting from 04, album 05, and streaming 07 all work. Search and Stars from 04 remain in [M5](#m5). Carry the permission-revocation check forward to manual replay testing in the next milestone.

<a id="m3"></a>

## M3. Mid-turn crashes and load handling

**Implemented (`C6`, `R3`, `R4`, `S1`–`S4`, `S7`, `MSG2`, `T2`, Example 08, and Example 09).** Verified across polling gap `[41, 43, 44]` and `S7` crash matrix in [`durable_s7_msg2_msg3.rs`](../../crates/sqlite/tests/durable_s7_msg2_msg3.rs), Example 09 webhook in [`examples/webhook`](../../examples/webhook/README.md), [`r4_webhook.rs`](../../crates/axum/tests/r4_webhook.rs), and [`r4_webhook_durable.rs`](../../crates/sqlite/tests/r4_webhook_durable.rs), Example 08 group bot (`2`/`5`/`9` counters, `/remind` real OS child-process restart, two-worker CAS exclusivity, scoped menus, v0 migration) in [`examples/group`](../../examples/group/README.md) (`group_bot_m3_acceptance.rs`), multi-member/`by_chat` registration SQLite restarts in [`sqlite_kv.rs`](../../crates/sqlite/tests/sqlite_kv.rs), bot-level `C6`+`T2` virtual-clock Burst vs Smooth broadcast + lazy cancellation/report-drop in [`queue_broadcast.rs`](../../crates/tokio/tests/queue_broadcast.rs), and the 100k-key actor scale benchmark in [`post_r6_bench.rs`](../../crates/cluster-net/tests/post_r6_bench.rs).

**Kill the process while handling the "yes" reply.** Building on the [between-turns check](#registration), wire in [S3](storage.md#s3) tickets and the [S7](storage.md#s7) log. Using the [T2 harness](testing.md#t2), terminate the process at each point in the [crash matrix](storage.md#s7). After each restart, compare form state, profile row count, queue state, send intents, and requests the server actually received.

| Next | Load or failure check |
| --- | --- |
| [R2](runtime.md#r2) and [S7](storage.md#s7) | On batch `[41, 43, 44]`, kill the process after handling 44 while 43 is still waiting for capacity. Replaying 44 finds its ticket even past the normal retention window. The cursor advances only after 43 is admitted |
| [R3](runtime.md#r3) and [R4](runtime.md#r4) · example 09 | Mount the webhook alongside another route. Stall disk writes, then drop the HTTP response. Verify 503 when intake cannot be confirmed and 200 for an already-accepted duplicate. Shut down with an in-flight request and inspect state after restart |
| [S1](storage.md#s1), [S2](storage.md#s2), and [S4](storage.md#s4) · example 08 | Verify [personal, group, and global counters](storage.md), save a reminder, and restart. Two workers never claim the same job simultaneously |
| [C6](client.md#c6), [R3](runtime.md#r3), and [T2](testing.md#t2) | Repeat the [virtual-clock comparison](../../crates/tokio/tests/queue_broadcast.rs) through the bot. Compare interactive latency at baseline, burst and smooth pacing. Stop the broadcast and verify that the lazy source stops, waiters finish and dropping the report releases recipient data |

**M3 acceptance.** Every accepted event maps to an outcome or a clear reason why it is still pending. Under [MSG2](messaging.md#msg2), simulate a lost send response after a domain commit. Verify the operation by its key after restart. Its receipt remains `Committed` and the [outbox effect](../decisions/proposed/architecture/durable-turns.md#effects) remains `Unknown` until reconciled. A duplicate command creates neither a second profile nor another send intent. Mode guarantees are documented in the [acknowledgment boundary](runtime.md#ack).

<a id="m4"></a>

## M4. Booking survives restart

**Implemented (`D2`–`D5`, `E3`, `T3`, `P5`–`P6`, and all 8 steps + 8 UI/graph snapshots of Restaurant 06 verified in [`examples/restaurant/tests/restaurant_m4_acceptance.rs`](../../examples/restaurant/tests/restaurant_m4_acceptance.rs) plus 56 core snapshots in [`t3_snapshots.rs`](../../crates/testing/tests/t3_snapshots.rs)).**

1. **Data first.** On [D2](dialogs.md#d2) and [D3](dialogs.md#d3), complete registration, pick a date, go back, and change the answer. After recovery, the user keeps the same flow instance and history. Another group member sees their own form.
2. **Then one window.** With the first [D4](dialogs.md#d4) screen, build the [T3 driver](testing.md#t3). Run the same path through the driver and through a real `Program`. Compare state, message IDs, and outbound calls. After replacing a message, old buttons do nothing.
3. **Nested form.** Add [D5](dialogs.md#d5) and [E3](ecosystem.md#e3). Switch language, choose a time on page two, and kill the process inside the address form. After restart, return to the parent window and confirm the booking twice.

**M4 acceptance.** In [restaurant 06](parity.md#restaurant), delivering confirmation twice creates one booking. Snapshots and graphs show back-navigation, stale actions, and continuation after restart.

<a id="m5"></a>

## M5. Store, companion crates, and release

**Implemented (`E1`–`E2` / Store 10, `E4`–`E5`, `S5`, `T3`, `T4`, and all `11/11` Telega parity examples verified offline).** Covers Store 10 (`examples/store`), `relega-webapp`, typed reactions & all 29 Bot API 10.4/10.5 events (`tests/e5_reactions_and_104.rs`), `T3` 56+8 snapshots, `S5.1`–`S5.3` PostgreSQL 17 / Redis 7.4 / Valkey 8 suites including `D2` (`relega-flow`) recovery wired into [CI `backends`](../../.github/workflows/ci.yml), all 5 standalone external consumer builds (`echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer`) in `cargo relega test consumer`, crate README/license enforcement (`cargo relega style`), reconciled divergences in [`parity.md`](parity.md), and the [operations guide](../operations.md).

| What to finish | Proof of readiness |
| --- | --- |
| [E1](ecosystem.md#e1) and [E2](ecosystem.md#e2) · examples 04 and 10 | Walk a deep-link search to the last page, complete a Stars donation, and make a purchase. Pre-checkout rejection delivers no item; a duplicate receipt delivers no second copy. Verify refunds separately |
| [E4](ecosystem.md#e4) and [E5](ecosystem.md#e5) | Validate Mini App entry before exposing trusted data. For reactions, special events, and HTML widgets, verify subscriptions, reply targets, and unknown-variant handling |
| [S5](storage.md#s5) | Run the S5 storage and scheduler suite against PostgreSQL and Redis. Report tested versions and capabilities. Require the separate S7 crash suite for any durable turn claim. An unreachable server leaves the check open |
| [T3](testing.md#t3), [T4](testing.md#t4), and [porting matrix](parity.md) | Reconcile modules, nine companion packages, snapshots, and all 11 examples against the baseline revision. Document a reason and test for every divergence. From a clean project, build the client, minimal bot, and bot with adapters |

**Release criteria.** Attach verification results, supported versions, and upgrade and recovery guides. Keep parity checks against source Telega separate from checks against the release's target Bot API contract. State cluster and board readiness strictly from their own test suites.

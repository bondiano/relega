# Testing DSL and Release Criteria

[Roadmap](../roadmap.md) · [Parity with Telega](parity.md)

[Current API](../../crates/testing/README.md) · [Telega suite](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/docs/testing.md) · [CI](../../.github/workflows/ci.yml)

Run `cargo relega test agents` for the [portable core and WebSocket example](agents.md), including the [room and its replica simulation](domains.md#dm3). Keep `cargo relega test testing` for the Telegram conversation DSL. Verify every capability at the cheapest tier that can catch its failure. Step selection only needs a pure transition. Reply targeting needs outbound JSON. Restart guarantees need a second process opening the same persistent store.

<a id="t1"></a>

## T1. Conversation, isolated handler, and type inference

**Implemented · M1b · requires [B0](../roadmap.md#b0); [R2](runtime.md#r2) for network checks.** [`relega-testing`](../../crates/testing/README.md) provides `conversation()` with exact typed [`expect_request`](../../crates/testing/src/check.rs), isolated [`run_plugin` / `call_plugin`](../../crates/testing/src/lib.rs), deterministic [`Factory`](../../crates/testing/src/factory.rs) helpers (including Bot API 10.5 `BotFullInfo`), and [`mock::stub()`](../../crates/testing/src/mock.rs) with method+body matching, `Gate`-delayed responses, and dropped connections. Verified by [conversation tests](../../crates/testing/tests/conversation.rs), [compile-fail span/hint checks](../../tests/compile_fail.rs), [routed dispatch benchmarks](../../tests/dispatch_cost.rs), and the [standalone Echo 00 consumer](../../tests/standalone/echo/) (`cargo relega test consumer` in [CI](../../.github/workflows/ci.yml)).

| Tier | Example | What it must catch |
| --- | --- | --- |
| [Local entity](domains.md#dm2) | Drive the [room](../../examples/room/tests/portable.rs) with typed commands | Wrong address, double count, overwritten pending fact, or state mutation after rejection |
| [Replicated entity](domains.md#dm3) | [Replicate visits](../../examples/room/tests/replication.rs), switch owners and [check receipt scope and intent order](../../crates/cluster/tests/network.rs) | Accidental bot-wide deduplication, stale acknowledgment, or a skipped intent |
| Pure scene | [`Profile::step`](../../examples/shared/profile.rs) | Wrong state after cancel and unexpected transition |
| Keyed application event | [Append to two streams](../../crates/tokio/tests/events.rs) | Lost order, dropped rejected event, or one mailbox blocking another |
| Single Telegram plugin | `handle(Context { session, deps, update })` mocking one `Execute<R>` | Missing permission, session mutation after transport failure |
| Full program | [Admin feature](../../tests/dsl/conversation.rs) with real `Client<Mock>` | Reply sent to wrong target, broken middleware order, foreign event closing the scene |
| WebSocket | [Browser bot](../../examples/webchat/src/tests.rs) over loopback with distinct keys and two sockets sharing one key | Reconnect resets the live actor, replies leak across sockets, or invalid frames reach the actor |
| Telegram ingress and egress | Same echo through a local HTTP server | Wrong path, encoding, offset, or extra request after shutdown |
| External consumer | Small project with two plugins and a shared error | Hidden workspace dependency, forced `dyn`, poor diagnostics, or lost type inference |

**AC**

1. Test `Change` and handler calls in isolation; construct contexts with and without dependencies. Factories for user, bot, chat, command, media, callback, inline, and raw updates allow overriding any field with predictable IDs and timestamps. Pin contracts as new [P1](plugins.md#p1) kinds land.
2. Preserve [existing assertions](../../crates/testing/tests/conversation.rs) on order, exact recipient, text, keyboard, no-reply, and session state. Add response stubbing by method **and body**, delayed responses, and dropped connections. Request logs remain reusable. Never match a button via substring in `callback_data` or match a reply from an earlier step. Failures show file, line, expectation, and actual calls.
3. For real async flows, `try_run_with(...).await` awaits completion. The sync helper directs callers to the async form upon hitting `Pending`. Isolated handlers do not require an actor registry. For full bots, test timeouts are a safety net; synchronization waits on explicit completion.
4. An external project compiles `Bot::new(deps).plugin((registration(), help))` without spelling chain types. Add compile-fail cases for missing service, `Grant` without `.authorize`, photo instead of text, unknown stage, wrong variant data, and mismatched error type. Assert span location and key compiler hint rather than pinning exact rustc output. Apply the same rule to new extractors.
5. Extend the [dispatch microbenchmark](../../tests/dispatch_cost.rs) with realistic routes, extractors, and middleware. On one profile, compare 8 and 32 handlers individually and in groups across first, last, and missed routes. Record `Future` size, clean and incremental build time, and binary size. Any type-erasure decision requires a reproducible justification and an isolated boundary.
6. Assert outbound calls by type and fields, as in [Paperplane](https://docs.rs/crate/paperplane-test/1.1.0/source/src/dialog.rs). Sketch: `expect_request(SendMessage::new(12, "Yes"))`. For JSON, exact `Request::METHOD` plus comparing the serialized body as an object suffices. Must fail on `sendMessageDraft`, `chat_id = 123`, matching `"Yes"` only inside `callback_data`, or a call from an earlier step. Keep loose `expect_api_call` for diagnostics.
7. Pin [echo 00](parity.md#examples) in CI as a clean Cargo project outside the workspace. One `app(api)` passes `conversation()` and polling with shutdown against a local HTTP server without a Telegram token. Document the bounds on the generic builder function, including `Send` for the client and its error. Record direct dependencies, startup boilerplate size, and clean-build-to-first-reply time on a specified machine. Repeat on MSRV. The full crate matrix remains in [T4](#t4).

<a id="click"></a>

### Label-based clicks for admin · M2 · Implemented

Implemented in [`crates/testing/src/conversation.rs`](../../crates/testing/src/conversation.rs) and verified in [`crates/testing/tests/conversation.rs`](../../crates/testing/tests/conversation.rs) and [`tests/dsl/conversation.rs`](../../tests/dsl/conversation.rs): `click("Yes")`, `click_nth`, `capture_button` / `capture_button_nth`, `click_captured` (fresh `query_id` after edit), `as_user`, 0/>=2 diagnostics listing available labels, and `send_callback` for forged payloads. The [window driver](#t3) builds on the same mechanism.

<a id="t2"></a>

## T2. Runtime and adapter harness

**Implemented on host/cluster · M3 · starts alongside [R1](runtime.md#r1) and [S1](storage.md#s1).** [`relega-testing`](../../crates/testing/src/rig.rs) (behind the optional `tokio` feature) exposes [`rig`](../../crates/testing/src/rig.rs), [`Gate`](../../crates/testing/src/gate.rs), and scripted [`PollHarness`](../../crates/testing/src/rig.rs) next to `conversation()`, verified in [rig tests](../../crates/testing/tests/rig.rs) (barriers, shared vs per-member key selectors, delayed old-owner teardown, and zero-task idle eviction). Across the workspace, `verify_kv_backend` covers Memory/SQLite/PostgreSQL 17/Redis 7.4/Valkey 8 (including CI `backends` job), real OS child-process crash matrices verify `S7`/`R4`/`S4`/`MSG5`/`S8`/`A4`/`M3`/`M4`, Example 08 group bot runs in [`examples/group`](../../examples/group/README.md), real HTTP streaming/races run in [`r4_webhook.rs`](../../crates/axum/tests/r4_webhook.rs), virtual-clock timer and bot-level `C6` Burst vs Smooth broadcast + lazy-cancel/report-drop tests run in [`queue_broadcast.rs`](../../crates/tokio/tests/queue_broadcast.rs), and both the 20,000-key baseline and dedicated 100,000-key actor scale run live in `cargo relega bench` ([`post_r6_bench.rs`](../../crates/cluster-net/tests/post_r6_bench.rs)). Physical ESP32 board measurements remain tracked under [`H1`/`H4`/`H5`](esp32.md#h1). `Message.date` timestamps and timer clocks stay controllable independently.

| When the harness is needed | First required check |
| --- | --- |
| [MSG1](messaging.md#msg1) · operations | Time out an ask while its command is running. Observe its eventual result by ID. Verify a query leaves state unchanged and a dropped signal creates no durable work |
| [MSG2](messaging.md#msg2) · receipt | Crash after admission and after commit. Replay the same command, then change its payload. Count decisions, committed changes and outgoing records independently |
| [MSG3](messaging.md#msg3) · [A4](agents.md#a4) | Drop a cursor acknowledgment, reconnect during a live publish, then force a retention gap. Verify ordering, duplicate suppression and renewed authorization |
| [MSG4](messaging.md#msg4) · [H5](esp32.md#h5) | Stop after broker acknowledgment, restart the device and recover a pending command. Drop the application receipt and count changes at the receiver |
| [MSG5](messaging.md#msg5) · [D2](dialogs.md#d2) | Deliver an expired wait's timer twice after a new wait starts. Verify that only the current attempt can complete the form |
| [DM4](domains.md#dm4) · delivery | Stop a worker after a receiver accepts an operation but before the log records its acknowledgment. Inspect both the receiver and the recovered outbox |
| [H1](esp32.md#h1) and [H4](esp32.md#h4) · board | Record real boot, reconnect, and power-cut observations separately from host unit tests and cross-compilation |
| [A3](agents.md#a3) · room fan-out | Pause one socket reader while another client keeps sending. Assert queue bounds, disconnect cleanup, and continued delivery to healthy readers |
| M1b · [R1](runtime.md#r1) and [R2](runtime.md#r2) | Pause one turn and await another. Repeat with the same key selector in tests and polling. Sequential `conversation()` cannot verify concurrency |
| M2 · [D1](dialogs.md#d1) and [P7](plugins.md#p7) | Add timer control modeled on [TestBot::advance](https://docs.rs/crate/paperplane-test/1.1.0/source/src/test_bot.rs). `at` changes only event dates. Advance the clock past an old wait or album deadline; new waits and refreshed albums remain open until their own deadlines |
| Early M3 · [S7](storage.md#s7) | On the same registration flow, separately verify session state, DB row count, HTTP request count, and the bot's known send outcome. Kill the process at a given boundary and resume from the same file |

For each [recovery test](../messaging.md#recovery), capture the durable record before restart, the result observed by the caller and the count at the receiver. A single observed request cannot prove a single committed change. Keep corrupt records, stale owner epochs and lost responses as separate fault cases.

**Key-owner test sketch**

```rust
let a1 = rig.submit(user_a.text(1, "/slow"))?;
gate.wait_until_entered().await;
let b1 = rig.submit(user_b.text(2, "/help"))?;
b1.await?.expect_reply("Commands");
gate.release();
a1.await?.expect_outcome(Outcome::Handled);
```

**AC**

1. Exercise every row of the [acknowledgment boundary](runtime.md#ack). After shutdown, no unexplained hang or leaked permit remains. Barriers must prove the target handler actually started. A run with an intentionally shared queue must catch blocking of the second chat.
2. Run the single [S1](storage.md#s1) suite across every supported backend. For restart tests, close the first process and reopen the same file or test DB. Cover concurrent writes, migration errors, job recovery, log failures, and replay after dropped responses. Use local servers and explicit dependency profiles for network tests.
3. For webhooks, separately test real body streaming, size limits, and response races. For polling, test shutdown mid-batch. Stub external services with slow calls, timeouts, and 429s. Never use fixed sleeps as proof that an effect did not happen.
4. Reproduce the [Gleam load profile](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/test/load_test.gleam) with 1,000 keys at 200 ms, then 20,000 idle keys; scale to 100,000 on a dedicated rig. Record environment limits, p50/p95/p99 latency, peak queue depth, active tasks, and memory before and after eviction. After draining the registry, zero live owners remain for test keys. Do not blindly copy BEAM timing thresholds onto Rust CI.

<a id="t3"></a>

## T3. Dialog driver, snapshots, and graphs

**Implemented ([`crates/testing/src/dialog_driver.rs`](../../crates/testing/src/dialog_driver.rs), [`render.rs`](../../crates/testing/src/render.rs), [`graph.rs`](../../crates/testing/src/graph.rs), [`crates/testing/tests/t3_snapshots.rs`](../../crates/testing/tests/t3_snapshots.rs), [`examples/restaurant/tests/restaurant_m4_acceptance.rs`](../../examples/restaurant/tests/restaurant_m4_acceptance.rs), and [56-snapshot parity map](t3-snapshot-parity.md)) · M4 · requires [D2](dialogs.md#d2) and [D4](dialogs.md#d4).** In [Telega](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/testing/dialog.gleam), the dialog test driver tracks the active instance and source message. Extends [M2 label clicks](#click) with window, revision, and instance metadata while keeping transitions executed by the real program (`insta` snapshots verified across all 56 core snapshots + 8 restaurant example snapshots, including full `booking_dialog_graph` probing and Step 4 real OS child-process restart recovery).

**Simplified stale-button sketch**

```rust
let mut ui = DialogDriver::new(booking, services).as_user(7).in_chat(20);
ui.start().await?;
ui.send_text("2030-10-12").await?;
let old = ui.message_id();
ui.press("18:30").await?;
ui.press("2 guests").await?;
ui.press("Done").await?;
ui.press("Hall photo").await?;
ui.press_on_message(old, "18:30").await?;
ui.expect_stale();
```

**AC**

1. Support start, reading state and instance ID, switching chat and sender, sending text and photos, pressing by action ID, and sending events from an older message. The driver keeps the original callback payload alongside its ID. Duplicate visible labels require explicit selection. Test clients support creating, editing, replacing, and deleting text and media messages.
2. Compare driver results against feeding the same updates through a full `Program`: final data, history, and outbound call sequence match. Restarting midway through a child form preserves the stack. The driver never bypasses permission or revision checks for test convenience.
3. Support canonical JSON, token-free method logs, button grids with payloads, all formatting modes, UTF-16 entity spans, and window frames. Map all [56 core snapshots](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/test/birdie_snapshots) as "ported / equivalent test / intentional difference". Format changes show meaningful diffs. Changing a callback payload or recipient must break the snapshot.
4. The [Flow graph](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/testing/graph.gleam) is built from declarations without executing effects. Dialog graphs are built by probing inputs against fixed state and isolated services; mark unreached branches and traversal limits. A snapshot does not prove full state-space coverage. Cover cycles, back-navigation, child windows, widgets, and deterministic node ordering in DOT and Mermaid.

<a id="t4"></a>

## T4. Release criteria and ongoing maintenance

**Implemented · M5 · enforced continuously across every milestone.** Local commands live in [DX](../dx.md); required checks (including `lint`, `verify`, `msrv`, `esp32`, and `backends`) live in [CI](../../.github/workflows/ci.yml); standalone external consumer builds (`echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer`) run via `cargo relega test consumer`; crate manifest/README/license checks run in `cargo relega style`; reconciled divergences and supported versions live in [`parity.md`](parity.md); and operational deployment/recovery procedures live in [`docs/operations.md`](../operations.md).

**Release AC**

- **Behavior.** Each example or test passes on the current implementation. Every risk of data loss, access violation, or wrong target has a counterexample that fails when the corresponding check is removed. All scenarios from the [bot table](parity.md#examples) up to the current milestone run without a live token.
- **Contract.** Changes to the spec, public types, callback format, session key, or schema include tests for old and new shapes, migration notes, and backward-compatibility boundaries. When an old format is dropped, document how to safely drain in-flight dialogs before upgrading.
- **Feature isolation.** Resolve the no-default-feature core, room library, runtime and web application separately. The room must compile for both [RISC-V board targets](esp32.md#h0) without Telegram, a web stack or Tokio. Inspect normal and build edges with `cargo tree`. Also compile a mixed-feature consumer so Telegram defaults cannot change the event type of a web program.
- **Build.** From a clean project, build the standalone client, a minimal-feature bot, and a bot with selected adapters. Verify MSRV and the pinned Rust version, Cargo crates with READMEs and licenses, and zero dependence on a sibling Telega checkout. Audit normal, dev, build, and renamed dependencies. Test mocks never ship in normal builds.
- **Operations.** Provide concise polling and webhook guides from env vars to first event, TLS and readiness probes, shutdown, upgrades, DB recovery, and manual replay. For containers and systemd services, show running on the app's own host. Include external supervision examples and document multi-process limits.

Technical exit criterion for M5: `cargo relega check`, selected external-adapter suites, consumer tests, and [matrix](parity.md) scenarios all pass. Ship each release with a list of supported versions and known divergences from the pinned Telega revision. Live Telegram requests, when needed to verify platform limits, run separately from the reproducible offline suite.

# Relega Parity with Telega (Gleam)

[Roadmap](../roadmap.md) · [Example porting order](releases.md)

[Source revision](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/) · [Modules](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega) · [Tests](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/test) · [Examples](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples) · [Relega spec](../../codegen/api.json)

**Baseline revision** — `f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7`. It contains 71 Gleam modules under `src`, nine companion packages, 11 examples, and a standalone codegen project. The [archived Bot API 10.4 schema](../../codegen/snapshots/10.4.json) matches that revision with SHA-256 `d0d0c10ee0f1b3f4e6262a678f381106637a61c0b77525ffb27f16a675bf324a`.

Task links show **where a capability is verified**. Status and AC live in the task itself. A mapping reflects source-level correspondence; it does not certify that a Rust test passes. When a guide and implementation disagree, verify against a reproducible scenario. Check request and response shapes against the schema.

Relega now targets [Bot API 10.5](../../codegen/api.json) (pinned in [`codegen/source.json`](../../codegen/source.json) at `PaulSonOfLars/telegram-bot-api-spec` commit `dec1bc21faace4d2b34469f0a1d72fe730c8bb8a`), while Telega's pinned baseline remains on Bot API 10.4. Run `cargo relega api-diff` for the exact structural delta. Every intentional divergence from the Telega `f29d114` baseline has an explicit rationale and test:

| Divergence | Rationale | Verification test |
| --- | --- | --- |
| **Bot API 10.5 (`C7`)** | `getMe` returns `BotFullInfo` instead of `User` (including `Polling::on_start(&BotFullInfo)`); 10 bot-only fields moved off `User`; idempotent `setMySettings` added (194 methods / 997 parameter occurrences / 426 types); `WriteAccessAllowed.inviter` added; `RichBlockExpandableBlockQuotation` and `InputRichBlockExpandableBlockQuotation` replace `text` with `blocks` (legacy 10.4 payloads emit a clear migration error) | [`crates/types/tests/`](../../crates/types/), [`crates/client/tests/telega_api.rs`](../../crates/client/tests/telega_api.rs), [`tests/standalone/client/`](../../tests/standalone/client/tests/client.rs) |
| **Spec-faithful dual returns (`C4`)** | All 7 `Message \| Boolean` edit/score methods decode both variants via `MessageOrBoolean` rather than assuming `Message` only | [`crates/client/tests/client.rs`](../../crates/client/tests/client.rs) |
| **Declaration-order routing (`P2.1`)** | Routes, mounted groups, and plugins evaluate top-to-bottom (first match wins) rather than Telega's prepended reverse order, eliminating accidental shadowing surprises; documented in [Migrating from Telega](../migration-from-telega.md) | [`tests/p2_p3_routing_middleware.rs`](../../tests/p2_p3_routing_middleware.rs) |
| **Rust client & queue extensions (`C3`, `C5`, `C6`)** | Runtime-agnostic `ByteStream` uploads and bounded downloads (`DownloadBody`/`FileDownload`), `Outcome::{Transient, Permanent, Unknown}` classification, independent `RetryOn` for 5xx vs transport drops, `Pacing::{Burst, Smooth}`, FIFO fairness among same-priority waiters, and pre-serialization numeric `Request::target_chat_id()` including multipart | [`crates/client/tests/middleware_retry.rs`](../../crates/client/tests/middleware_retry.rs), [`crates/tokio/tests/queue_broadcast.rs`](../../crates/tokio/tests/queue_broadcast.rs) |
| **In-place dialog revision guard (`D4`, `T3`)** | Dialog callback payloads embed a mandatory base36 render revision (`dlg:<dialog>:<window>@<rev>:<action>[:<arg>]`, reserving 4 bytes `@zzz` at build time) so stale clicks are rejected even after in-place `editMessageText` updates on the same `message_id` | [`crates/flow/tests/d4_dialog.rs`](../../crates/flow/tests/d4_dialog.rs), [56-snapshot parity map](t3-snapshot-parity.md) |
| **Raw-payload preservation on decode error (`S2`, `D2`)** | Rather than silently treating corrupt or future-version session JSON as a missing record, Relega returns `SessionError::Codec` / `FlowCodecError` and leaves the raw stored bytes intact until an explicit migration or reset policy runs | [`crates/sqlite/tests/sqlite_kv.rs`](../../crates/sqlite/tests/sqlite_kv.rs), [`crates/flow/tests/d2_flow.rs`](../../crates/flow/tests/d2_flow.rs) |
| **BEAM / Erlang FFI equivalents (`R1`, `R3`, `S1`)** | `telega_ets_ffi.erl` and `telega_process_ffi.erl` map to typed per-key Tokio actor tasks, `OwnerEpoch` fencing, and explicit `KeyValueStore` adapters with zero `unsafe` code (`unsafe_code = "forbid"`) | [`crates/testing/tests/rig.rs`](../../crates/testing/tests/rig.rs), [`crates/tokio/tests/supervision.rs`](../../crates/tokio/tests/supervision.rs) |

### Supported versions and release matrix (`M5` / `T4`)

| Surface | Verified version / target | Evidence |
| --- | --- | --- |
| Rust toolchain | MSRV `1.100.0`, pinned `1.100.1` (Edition 2024) | [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) (`msrv`, `verify`, `lint`) |
| Telegram Bot API | `10.5` (`194` methods, `29` update variants; `10.4` archived baseline) | `cargo relega api-check`, `cargo relega codegen --check`, `cargo relega api-diff` |
| SQLite | Bundled SQLite (`rusqlite 0.37`), WAL + verified `PRAGMA synchronous=FULL` | `cargo relega check` (`relega-sqlite`, `examples/group`, `examples/restaurant`, `examples/store`) |
| PostgreSQL / Redis / Valkey | PostgreSQL `17`, Redis `7.4`, Valkey `8` (separate runs, zero skips) | `cargo relega test backends` (CI `backends` job) |
| HTTP & Webhooks | `reqwest 0.13`, `ureq 3.6`, `axum 0.8` | `cargo relega test http`, `relega-axum`, [`examples/webhook`](../../examples/webhook/README.md) |
| Standalone external consumers | `echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer` | `cargo relega test consumer` (pinned Rust + MSRV `1.100.0`) |
| Operations & recovery | Polling, webhooks, TLS/readiness, shutdown, dialog drain, DB recovery, replay | [Operations guide](../operations.md) |

The [actor core and WebSocket bot](agents.md), [delivery contracts](messaging.md) and [SQLite recovery](storage.md#s7) have their own acceptance checks. The Telegram matrix still counts 11 upstream examples.

<a id="modules"></a>

## Coverage of source modules and tests

The middle column gives paths relative to `src/telega/` without `.gleam`, except for the `src/telega.gleam` facade. The right column gives paths relative to `test/` without `_test.gleam`. This covers 66 top-level package files, including entry points. For dedicated adapter and example checks, see the tables below.

| Relega contract | Telega modules | Comparison suites |
| --- | --- | --- |
| [B0](../roadmap.md#b0) [C1](client.md#c1) [C4](client.md#c4) | `api`, `model/types`, `model/decoder`, `model/encoder`, `internal/method_info` | `api_contract`, `decoder`, `method_info`, `bot_api_104` |
| [C2](client.md#c2) [C5](client.md#c5) | `client`, `error`, `internal/config`, `internal/utils` | `client`, `error`, `token_parsing`, `utils` |
| [C3](client.md#c3) [P7](plugins.md#p7) | `file`, `internal/multipart`, `media_group` | `multipart_upload`, `media_group`, `media_group_incoming` |
| [C6](client.md#c6) | `internal/request_queue`, `broadcast` | `request_queue`, `broadcast` |
| [P1](plugins.md#p1) | `update`, `internal/update_info` | `update_decoding`, `update_info`, `update_target` |
| [P2](plugins.md#p2) [P4](plugins.md#p4) | `router`, `internal/routing` | `router`, `router_v3`, `filters`, `command_sync` |
| [P3](plugins.md#p3) [T1](testing.md#t1) | `context`, `roles`, `scope`, `internal/scope`, `internal/coerce`, `internal/rate_limiter` | `dependencies`, `roles`, `scope`, `pre_router`, `rate_limit`, `handler_timeout` |
| [P5](plugins.md#p5) [P6](plugins.md#p6) [P7](plugins.md#p7) | `reply`, `format`, `keyboard`, `chat_action` | `reply`, `reply_shortcuts`, `format`, `keyboard`, `ephemeral`, `chat_action` |
| [R1](runtime.md#r1) [R2](runtime.md#r2) [R3](runtime.md#r3) | `telega`, `bot`, `internal/registry`, `internal/ets_table` | `telega`, `builder_v3`, `bot`, `registry`, `chat_lifecycle`, `supervised`, `load` |
| [R2](runtime.md#r2) | `polling` | `polling`, `polling_concurrency`, `polling_resilience` |
| [R3](runtime.md#r3) [T2](testing.md#t2) | `telemetry`, `internal/log`, `internal/signal` | `telemetry`, `observability`, `lifecycle`, `signal` |
| [R4](runtime.md#r4) | `webhook`, `webhook_reply` | `webhook`, `webhook_reply` |
| [S1](storage.md#s1) [S2](storage.md#s2) [S5](storage.md#s5) | `storage`, `storage/ets`, `store`, `testing/storage` | `storage`, `store`, `session_scope` |
| [S3](storage.md#s3) | `dead_letter`, `idempotency` | `reliability`, `idempotency` |
| [S4](storage.md#s4) | `jobs` | `jobs` |
| [D1](dialogs.md#d1) [T1](testing.md#t1) | `testing/context`, `testing/conversation`, `testing/factory`, `testing/handler`, `testing/mock` | `conversation` |
| [D2](dialogs.md#d2) [D3](dialogs.md#d3) | `flow/action`, `flow/builder`, `flow/compose`, `flow/engine`, `flow/handler`, `flow/instance`, `flow/registry`, `flow/storage`, `flow/types` | `flow` |
| [D4](dialogs.md#d4) [D5](dialogs.md#d5) | `dialog`, `dialog/engine`, `dialog/render`, `dialog/types`, `dialog/widget` | `telega/dialog`, `telega/dialog_sub`, `telega/dialog_widget` |
| [T3](testing.md#t3) | `testing/dialog`, `testing/graph`, `testing/render` | `telega/graph`, `telega/render` |
| [E1](ecosystem.md#e1) | `deep_link`, `inline_mode` | `deep_link`, `inline_mode` |
| [E2](ecosystem.md#e2) | `payments` | `payments`, `paid_media` |
| [E5](ecosystem.md#e5) | `reactions` | `reactions` |

Track separately the [code generator](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/codegen), the [window test helper](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/test/telega/dialog_driver.gleam), [56 core snapshots](t3-snapshot-parity.md), and [8 example snapshots](../../examples/restaurant/tests/restaurant_m4_acceptance.rs). `telega_ets_ffi.erl` and `telega_process_ffi.erl` map to [R1](runtime.md#r1), [R3](runtime.md#r3), and [S1](storage.md#s1). In Rust, verify owner lifetime, cleanup, and isolation. Forced type casts, PIDs, and BEAM garbage collection do not port directly.

<a id="packages"></a>

## Nine companion packages

Each package has its own `test/` directory. Before closing a task, confirm substantive tests exist—some HTTP adapters in the source only have entry points.

| Gleam package | Rust target | Parity condition |
| --- | --- | --- |
| [`telega_httpc`](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/telega_httpc) | [C2](client.md#c2) [C3](client.md#c3) [C6](client.md#c6) | Timeout settings, JSON, binary requests, and queue integration |
| [`telega_hackney`](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/telega_hackney) | [C2](client.md#c2) [C3](client.md#c3) | Compare [async reqwest](../../crates/reqwest/tests/http.rs) and [blocking ureq](../../crates/ureq/tests/http.rs) for connection and request deadlines, error envelopes and lost responses |
| [`telega_mist`](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/telega_mist) | [R4](runtime.md#r4) | Request handler, body size limit, health probe, Telegram response via HTTP |
| [`telega_wisp`](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/telega_wisp) | [R4](runtime.md#r4) | Embedding in an existing router while passing unmatched paths through |
| [`telega_storage_sqlite`](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/telega_storage_sqlite) | [S1](storage.md#s1) | File backing, migration, table selection, TTL, atomicity, restart |
| [`telega_storage_postgres`](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/telega_storage_postgres) | [S5](storage.md#s5) | Two concurrent connections and idempotent re-migration |
| [`telega_storage_redis`](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/telega_storage_redis) | [S5](storage.md#s5) | Native TTL, atomic writes, and paginated scans with timeout |
| [`telega_i18n`](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/telega_i18n) | [E3](ecosystem.md#e3) | Catalogs, plural forms, locale resolution, commands, and system buttons |
| [`telega_webapp`](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/telega_webapp) | [E4](ecosystem.md#e4) | Data parsing, verification, expiration, and Mini App query response |

<a id="updates"></a>

## All 29 Update variants

`update_id` identifies the delivery. The table lists the remaining schema fields. Each row's variants are verified individually. Dedicated helpers may land after [baseline decoding](plugins.md#p1).

| Bot API fields | Specific verification |
| --- | --- |
| `message`, `edited_message`, `channel_post`, `edited_channel_post` | Distinguish author and chat, text, command, caption, photo, video, audio, voice, WebApp, and plain message. Editing does not re-trigger the send command |
| `business_connection`, `business_message`, `edited_business_message`, `deleted_business_messages`, `guest_message` | Distinct reply targets, business connection, and batch deletion by IDs |
| `message_reaction`, `message_reaction_count` | Per-user or per-chat reaction change separate from aggregate counts |
| `inline_query`, `chosen_inline_result`, `callback_query` | Chatless events, accessible and inaccessible messages, click author |
| `widget_query`, `shared_widget_query` | Separate routes, payload type, and shared widget identifier |
| `shipping_query`, `pre_checkout_query`, `purchased_paid_media` | Servicing while waiting. Successful payment arrives inside `message` |
| `poll`, `poll_answer` | Anonymous poll object and vote from a specific user or chat |
| `my_chat_member`, `chat_member`, `chat_join_request` | Bot's own status, member status, and separate join request |
| `chat_boost`, `removed_chat_boost` | Distinguish boost addition and removal |
| `managed_bot`, `subscription`, `stopped_message_generation` | Raw object available to handlers and included in subscription |

<a id="examples"></a>

## 11 bots for end-to-end acceptance

Numbers preserve the link to the Gleam directory. Left — source example; right — observable outcome in Rust. The listed milestone marks completion of the full scenario; parts may ship earlier.

| Example | Milestone | What to reproduce |
| --- | --- | --- |
| [00 Echo](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/00-echo-bot) | M1b | `/start`, `/help`, and two distinct texts handled by one program instance. In a [standalone app](testing.md#t1), verify recipient, order, and text via mock and polling |
| [01 Commands](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/01-commands-bot) | M2 | `/dice` calls `sendDice` once. Commands appear in the menu and are not duplicated by the catch-all text handler |
| [02 Session](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/02-session-bot) | M2 | Before `/set_name`, arbitrary text does not change the name. After input, `/get_name` returns the name for that user only |
| [03 Conversation](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/03-conversation-bot) | M2 | The same name-collection flow verified as an isolated handler, command chain, and full bot. Help and cancel work mid-flow |
| [04 Keyboard](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/04-keyboard-bot) | M2 → M5 | At M2: reply and inline keyboards, formatting, and a 5-events-per-3s rate limit. At M5: add phrase search and Stars donations |
| [05 Media Group](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/05-media-group-bot) | M2 | One URL sends a photo; multiple URLs send an album. Missing URL, failed download, and one unreadable file each verify a distinct outcome |
| [06 Restaurant](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/06-restaurant-booking) | M4 | Verify the [full scenario below](#restaurant) and UI snapshots |
| [07 Streaming](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/07-streaming-bot) | M2 | Reproducible chunk stream, intermediate text, edits, overflow, and final reply without a trailing cursor |
| [08 Group](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/08-group-bot) | M3 · verified | Personal (`2`), group (`5`), and global (`9`) counters match the [breakdown](storage.md); `/remind` survives real OS restart and two workers never claim the same job simultaneously ([`examples/group`](../../examples/group/README.md)) |
| [09 Webhook](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/09-webhook-wisp) | M3 | Route mounted alongside other HTTP endpoints, secret check, health probe, backpressure rejection, duplicate delivery, and graceful shutdown |
| [10 Store](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/10-inline-and-payments) | M5 | Paginated search through the final page, invoice, pre-checkout reject and accept, duplicate receipt, single fulfillment, and refund |

<a id="restaurant"></a>

## Restaurant acceptance after restart

Verify [registration, menu, booking, and localization](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/06-restaurant-booking/test) against a temporary SQLite database with a controlled clock and offline client. Relega's hardened checks each have a distinct expected effect in the domain DB.

1. A new user opens the bookings list before registering. Check the prompt. Enter an invalid name, phone, and email, then correct them. Exactly one profile is registered. A second user in the same chat cannot see their data.
2. Switch language and open the menu. Navigate from a category to a dish, delete the dish in the test DB, and refresh the screen. An explanation is shown in the selected language. Returning to the category works.
3. Start `/book`, correct the date, pick a time on the second page, guest count, zone, and several preferences. Navigate to the photo and back. Record the old message ID and button payload.
4. On confirmation, open the address sub-form, enter a city, and terminate the process before entering the street. Reopen the same file in a new process. The next input completes the child form. Verify city, street, chosen slot, guests, preferences, and language on the parent screen.
5. Press a button on the old message, then send it from another user. Zero bookings in both cases. Verify the current window stays accessible to its owner. Deliver a valid confirmation twice. The DB has exactly one booking; the client receives one successful confirmation under normal delivery.
6. In a separate run, stop the process **before committing the booking**. After restart: zero bookings, confirmation is still available, no success message was sent. Retry confirmation and get one booking.
7. Interrupt one run after committing the booking but before deleting the form. Interrupt a second run after deleting the form but before sending the notification. Open the list and retry the request. In both cases there is one booking and its status is visible by operation key. Verify domain operation protection [S3](storage.md#s3) and repeat [lost response after send](storage.md#s7) for the booking notification. The booking stays committed while the notification outcome remains `Unknown`.
8. Repeat the path with `/cancel` instead of confirming. No new booking is created, and buttons on the closed form have no effect.

## How to update parity

Pin the new revision first, then compare `codegen/api.json` and the file list. Check new methods and fields, then modules, tests, examples, and snapshots. Assign a task and verifiable outcome for every new item. If behavior changed, name the affected guarantee, update the migration example, and only then advance the baseline revision.

```sh
git -C ../telega-gleam rev-parse HEAD
git -C ../telega-gleam ls-files 'src/*.gleam' 'telega_*/src/*.gleam'
git -C ../telega-gleam ls-files 'test/*_test.gleam' 'examples/*/README.md' '*.accepted'
cmp codegen/snapshots/10.4.json ../telega-gleam/codegen/api.json
cargo relega api-diff
cargo relega codegen --check
```

The sibling checkout is only needed when diffing against Gleam. Relega's build and regular tests are self-contained.

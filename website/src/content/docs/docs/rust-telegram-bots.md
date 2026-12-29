---
title: "Rust Telegram Bot Libraries and Where Relega Fits"
description: "Snapshot as of December 24, 2026, UTC · Project root · What works today · Comparison · API updates · Other libraries · Methodology"
sidebar:
  label: "Rust Telegram Bot Libraries"
---

Snapshot as of December 24, 2026, UTC · [Project root](/relega/) · [What works today](#today) · [Comparison](#core) · [API updates](#api-updates) · [Other libraries](#catalog) · [Methodology](#method)

The comparison, upgrade experiment, and design analysis below reflect the December 24 snapshot, taken before `relega-tokio` landed. The [Relega status section](#today) follows the repository. See the [architecture](/relega/docs/architecture/), [delivery and recovery guide](/relega/docs/messaging/), [storage guide](/relega/docs/storage/), and [cluster guide](/relega/docs/cluster/) for current design and implementation boundaries.

**Start with bots where a wrong confirmation is expensive.** In a booking bot, one button tap can create two bookings; in an admin bot, a stale confirmation can delete data. Developers need to reproduce those cases in tests before shipping.

At the time of the survey, Relega could run a dialog without contacting Telegram, assert session state directly on Rust struct fields, and inspect the requests attempted at each step. The open question was how far those same handlers and assertions could carry over to polling, restarts and migration between nodes.

**For 18 of 38 crates, all releases over the past year fell into a single month.** Only six published updates in at least six distinct months—telers, Carapax, tgbot, Frankenstein, botapi, and ferobot. Download leader teloxide still accepts commits in Git, but had no new releases of its main crate in 2026. The closest younger peers to Relega in scope are Paperplane for dialogs and Telorite for failure handling.

<a id="today"></a>

## What Relega can demonstrate today

The [Telegram test runner](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) and [actor queues](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) share a session key selector. Applications can also use [the core without Telegram](https://github.com/bondiano/relega/blob/main/crates/core/README.md#application-events) by disabling default features and choosing their own event type.

| Scenario | What the code proves | Where the guarantee stops |
| --- | --- | --- |
| Two users start an upload | The [admin scenario](https://github.com/bondiano/relega/blob/main/tests/dsl/conversation.rs) switches senders: the second is denied, while the first continues their album. The test asserts both replies and `Media::Upload` with the album title | The `(chat, sender)` pair is selected by the [test runner](https://github.com/bondiano/relega/blob/main/crates/testing/src/conversation.rs), which feeds events sequentially |
| Expired delete command and duplicate confirmation | The [same test](https://github.com/bondiano/relega/blob/main/tests/dsl/conversation.rs) sets later message dates, verifies the stale confirmation is rejected, checks that cleanup runs once, and confirms no calls happen on replay | Protection is implemented by the [specific scene](https://github.com/bondiano/relega/blob/main/examples/admin_feature/admin.rs). This check covers a single process without network redelivery or a database transaction |
| Error or cancellation during send | [`ChatActor::receive`](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs) replaces the session only on `Ok(Change::Set)`. [Registration tests](https://github.com/bondiano/relega/blob/main/tests/scenes.rs) cover send errors and cancellation of a stalled send | The external side effect may already have occurred; an already sent message or completed payment still stands |
| Bot resumes a dialog from "Save name Anna?" | The [registration test](https://github.com/bondiano/relega/blob/main/tests/scenes.rs) extracts the session via `into_session()` and hands it to a new actor running another copy of the program; a second user stays on their own step | Both actors run in the same process; there is no network transfer, disk persistence, or automatic owner selection |
| A plugin requires a service; the test stubs a single method | [Compile-fail tests](https://github.com/bondiano/relega/blob/main/crates/core/src/bot.rs) reject mounting a plugin without its required service. For the [client](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/lib.rs), implementing `Execute<SendMessage>` is enough. In-memory scenarios do not require `Clone` or `Serialize` on the session | This checks type compatibility only; it does not prove transition correctness, role completeness, or storage-schema readiness |
| The same echo bot runs in tests and [polling](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md#running) | The [HTTP tests](https://github.com/bondiano/relega/blob/main/crates/tokio/tests/poll_http.rs) reuse the [echo program](https://github.com/bondiano/relega/blob/main/crates/tokio/examples/echo/app.rs) with a mock and a local HTTP server | The polling offset tracks admission to memory. A crash can lose admitted turns |
| A browser reconnects during registration | The [WebSocket demo](https://github.com/bondiano/relega/blob/main/examples/webchat/README.md) and [device example](https://github.com/bondiano/relega/blob/main/examples/room/examples/device.rs) use a shared plugin. The Telegram tests reuse its [registration scene](https://github.com/bondiano/relega/blob/main/examples/shared/profile.rs) | Reconnect works while the actor is alive. Repeating `/visit` counts another visit. Eviction or restart discards the session |
| An owner changes after a visit | The [room simulation](https://github.com/bondiano/relega/blob/main/examples/room/tests/replication.rs) transfers ownership, rejects a stale acknowledgment and restarts a replica | [The simulator](https://github.com/bondiano/relega/blob/main/crates/cluster/README.md) uses virtual disks and peers in one process. It cannot restore a live Telegram or WebSocket session |

A booking test should check the stored booking, the command receipt and the notification separately. A successful turn alone cannot prove the notification arrived. The [delivery policy reference](/relega/docs/messaging/#delivery) and [Testing Guide](/relega/docs/testing/) describe how to handle and test a lost response after a send.

**At the time of this comparison, the main gap was running a live bot.** The [reqwest HTTP adapter](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/src/lib.rs), a [send example](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/examples/send_message.rs), and [local HTTP server tests](https://github.com/bondiano/relega/blob/main/crates/telegram-reqwest/tests/http.rs) (including multipart and dropped connections) were already in place, while the application drove its own `GetUpdates` polling loop. [`Router`](https://github.com/bondiano/relega/blob/main/crates/core/src/router.rs) dispatched routes for `Update.message`; other events were accessible through a custom `Plugin`. Decoding all 29 update kinds and providing built-in routing for all 29 are separate capabilities.

<a id="core"></a>

## Primary comparison set

"Releases / months" shows the number of non-yanked versions published in 2026 and the number of distinct months they appeared in. Downloads are rounded over the [last 90 days](https://github.com/rust-lang/crates.io/blob/main/crates/crates_io_api_types/src/lib.rs); a single project or CI server can download a crate many times. FSM stands for finite-state machine tracking the current dialog step.

| Crate | Latest release | Releases / months | Downloads | Reference strengths | Limitation for bot authors |
| --- | --- | ---: | ---: | --- | --- |
| [teloxide](https://docs.rs/crate/teloxide/0.17.0) | 0.17.0 · 2025-07-11 | 0 / 0 | 602k | Most downloads in the sample. `dptree` handler trees, commands, dialogues, request adaptors, polling, and webhooks | Release targets [Bot API 9.1](https://docs.rs/teloxide/0.17.0/teloxide/); [dev branch as of Dec 8](https://github.com/teloxide/teloxide/blob/85a3a62bcd5c893d20ded768f6a0e0205e16f6d9/README.md) declares 9.2. Dialogue storage is keyed by chat |
| [telers](https://docs.rs/crate/telers/1.0.0-beta.13) | 1.0.0-beta.13 · 2026-12-21 | 13 / 9 | 2.7k | aiogram model, Axum-style handler extractors, typed commands and callbacks, FSM, in-memory and Redis storage, multi-bot, `feed_update` | Beta branch. Event isolation must be opted into separately. Redis lock TTL is fixed |
| [paperplane-tg](https://docs.rs/crate/paperplane-tg/1.1.0) | 1.1.0 · 2026-12-12 | 2 / 2 | 53 | Closest peer on scenes and testing. Wizards, keyed execution, Redis, Postgres, SQLite, and a mock Telegram | First released Nov 24. Storage and queue group events differently by default; keys must be aligned manually |
| [Telorite](https://docs.rs/crate/telorite/0.21.0) | 0.21.0 · 2026-12-21 | 1 / 1 | 78 | Independent teloxide fork. Record versioning, conditional updates, key leases, outbound queue, and outbox log | Guarantees depend on the storage backend. Re-executing an external action after a crash is still possible. Single release under this name |
| [Carapax](https://docs.rs/crate/carapax/0.41.0) | 0.41.0 · 2026-12-01 | 9 / 9 | 836 | Layered over tgbot. Handler chains, access control, rate limits, sessions, explicit `Next` and `Exit` dialog results | [`DialogueState`](https://docs.rs/crate/carapax/0.41.0/source/src/dialogue/state.rs) immediately requires `Default + Serialize + DeserializeOwned`. Session manager is looked up in context at runtime |
| [tgbot](https://docs.rs/crate/tgbot/0.49.0) | 0.49.0 · 2026-12-01 | 10 / 9 | 3.2k | Streaming file I/O, polling with concurrency limits, Axum webhook, `retry_after` handling | Dialogs are added by Carapax or the application. Upgrades require tracking [model and method breaking changes](https://docs.rs/crate/tgbot/0.49.0/source/CHANGELOG.md) |
| [Frankenstein](https://docs.rs/crate/frankenstein/0.54.0) | 0.54.0 · 2026-11-28 | 12 / 10 | 58.8k | Benchmark for standalone clients. Take types alone, sync via ureq, async via reqwest, or plug in a custom transport | Routing and dialogs are up to the application. The reqwest client on WASM does not support file uploads |
| [botapi](https://docs.rs/crate/botapi/0.0.89) | 0.0.89 · 2026-11-28 | 20 / 9 | 121 | Spec-driven codegen, request builders, polling, webhooks, uploads, optional Rhai scripting | Built-in webhook server needs an external TLS proxy. Generated models expose `BoxWrapper` and `Unbox` boilerplate |

### Behavior under load and failure

**One busy chat.** In teloxide, the [queue key](https://docs.rs/teloxide/0.17.0/teloxide/dispatching/struct.DispatcherBuilder.html) is configurable, while [`Storage`](https://docs.rs/teloxide/0.17.0/teloxide/dispatching/dialogue/trait.Storage.html) takes `ChatId`. Keying only the queue by `(chat, user)` does not isolate two users' dialogue states. When a queue is full, the [dispatcher awaits `send().await`](https://docs.rs/crate/teloxide/0.17.0/source/src/dispatching/dispatcher.rs#524) inside the shared loop, which can stall updates for the next chat (inferred from code, not benchmarked). `dptree` dependency compatibility is checked at startup inside `DispatcherBuilder::build()`.

**Slow handler.** telers provides [session keys](https://docs.rs/crate/telers/1.0.0-beta.13/source/src/fsm.rs) by chat, user, topic, and business connection. [`RedisEventIsolation`](https://docs.rs/crate/telers/1.0.0-beta.13/source/src/fsm/storage/redis/isolation.rs) locks a key for up to 60 seconds even if the handler is still running. In [polling](https://docs.rs/crate/telers/1.0.0-beta.13/source/src/dispatcher.rs), a separate task is spawned for every event pulled from a bounded channel, so channel capacity alone does not cap the number of active handlers.

**Two users in one group.** In Paperplane, the [FSM](https://docs.rs/crate/paperplane-fsm/1.1.0/source/src/key.rs) isolates users within a chat by default, whereas the [dispatcher](https://docs.rs/crate/paperplane-dispatch/1.1.0/source/src/execution.rs) schedules events per chat by default. State stays separate, but one member's slow turn can delay another; `Concurrency::keyed` offers an alternative ordering. The [test `Dialog`](https://docs.rs/crate/paperplane-test/1.1.0/source/src/dialog.rs) can switch users, click buttons by label, and assert typed outbound requests; [`TestBot`](https://docs.rs/crate/paperplane-test/1.1.0/source/src/test_bot.rs) can advance time.

**Crash after send.** Telorite's [Storage V2](https://docs.rs/crate/telorite-storage/0.1.0/source/src/v2.rs) separates version conflicts from storage errors, and its [Outbox](https://docs.rs/crate/telorite-core/0.17.0/source/src/outbound/outbox.rs) explicitly allows redelivery if a crash happens after the external API accepts the request and before the outcome is saved. The application defines both the operation payload and its executor. Relega needs an explicit policy for unknown send outcomes.

**Failure between reply and step transition.** [Carapax](https://docs.rs/crate/carapax/0.41.0/source/src/dialogue/decorator.rs) likewise commits the new state only after a successful handler. In Relega tests, results can be asserted directly on the Rust session type. Paperplane's [storage](https://docs.rs/crate/paperplane-fsm/1.1.0/source/src/storage.rs) splits a string step ID from JSON data internally, though users interact with a typed API. Comparisons should weigh how much code it takes to test concrete states, failures, and recovery.

<a id="api-updates"></a>

## How quickly libraries catch up to Bot API releases

[Bot API 10.5 shipped on November 22](https://core.telegram.org/bots/api-changelog#november-22-2026). To compare update speed, two additions were checked in published crate sources: the new `setMySettings` method and extended bot info returned by `getMe`. This is a spot check of API coverage, not end-to-end verification against Telegram.

| When both changes were present | Verified in |
| --- | --- |
| Nov 22 (release day) | [botapi 0.0.88](https://docs.rs/crate/botapi/0.0.88/source/src/gen_methods.rs) |
| Nov 25 (3 days later) | [telers-methods 10.5.0](https://docs.rs/crate/telers-methods/10.5.0/source/src/methods/) |
| Nov 28 (6 days later) | [Frankenstein 0.54.0](https://docs.rs/crate/frankenstein/0.54.0/source/src/trait_async.rs) |
| Dec 1 | [tgbot 0.49.0](https://docs.rs/crate/tgbot/0.49.0/source/src/types/bot.rs) names the method and result `GetBot → Bot`. Also [teloxide-fork-core 0.16.0](https://docs.rs/crate/teloxide-fork-core/0.16.0/source/src/payloads/) |
| Later in December | [Jingzhe](https://docs.rs/crate/jingzhe/0.2.0/source/src/requests/bot.rs), [Paperplane](https://docs.rs/crate/paperplane-client/1.1.0/source/src/generated/methods.rs), [AunuTG](https://docs.rs/crate/aunutg/0.2.0/source/src/methods.rs), [tg-bot](https://docs.rs/crate/tg-bot/0.1.0/source/spec/api.json), and [Telorite](https://docs.rs/crate/telorite-core/0.17.0/source/src/payloads/). Paperplane's standard `get_me()` still returns `User`; the full response is `get_me_full()` |

**Relega experiment.** In a scratch copy, I swapped the 10.4 schema for [10.5 from the same upstream](https://github.com/PaulSonOfLars/telegram-bot-api-spec/blob/dec1bc21faace4d2b34469f0a1d72fe730c8bb8a/api.json) and ran `cargo relega codegen`. With the same generator, the counts rose from 425 to 426 types, from 193 to 194 methods and from 982 to 997 parameters. Both snapshots had 29 update kinds.

On the first check, [contract tests](https://github.com/bondiano/relega/blob/main/crates/telegram-client/src/contract.rs) stopped at `194 != 193`, and the [`getMe` test](https://github.com/bondiano/relega/blob/main/crates/telegram-client/tests/client.rs) failed to compile due to the explicit `User` type. In that scratch copy, updating the expected counts, version, response type, and `getMe` fixtures across the client and HTTP crates made **all 83 tests across the targeted crates pass** (`relega-telegram-types`, `relega-telegram-client`, `relega-telegram-reqwest`, `xtask`). The upgrade experiment left the working tree on 10.4.

**Current repository.** The [vendored schema](https://github.com/bondiano/relega/blob/main/codegen/telegram/api.json) has since moved to Bot API 10.5. The [generator guide](https://github.com/bondiano/relega/blob/main/codegen/README.md) lists the current counts and upgrade checks.

Real releases also need a compatibility check for existing data. 10.5 added new required fields on the full response, added `WriteAccessAllowed.inviter`, and changed expandable quote representation (`text → blocks`). A reasonable target for Relega is shipping a verified update with a migration example within one week of a Telegram release.

## Where to invest

These were the original survey recommendations from December 24; current implementations live across the [Telegram Guide](/relega/docs/telegram-guide/), [Storage Guide](/relega/docs/storage/), [Cluster Guide](/relega/docs/cluster/), and [Examples](https://github.com/bondiano/relega/blob/main/examples/README.md).

1. **First, the path from test to running bot.** Demonstrate with two small examples: an echo bot with a token and graceful shutdown, and the admin bot reusing the exact same assembly function in tests and in polling. A full admin bot will need callback-button routes. Track time-to-first-reply from a clean project, mandatory dependency count, and boilerplate volume. Relega currently pins [MSRV 1.100](https://github.com/bondiano/relega/blob/main/Cargo.toml) versus [telers's 1.88](https://docs.rs/crate/telers/1.0.0-beta.13/source/Cargo.toml); check whether that gap is justified.
2. **One key function for queues, state, and tests.** Group members need independent forms, while shared tasks need a single queue. [Keyed actor queues](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) enforce this isolation: pause A1, fill the queue with A2, reject A3 back to the caller, and verify B1 finishes before A1 unblocks as long as global capacity allows. Test event ordering and the polling acknowledgement boundary together—and reproduce this benchmark on teloxide and Paperplane.
3. **Make faults part of scenario tests.** Let tests abort a storage write, drop the transport after the server accepts a request, restart the bot against the same storage, and replay an event—asserting scene state, domain DB effects, and user-visible replies separately. Add typed request assertions by type and fields: [`expect_api_call`](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) currently matches substrings, whereas Paperplane already offers `expect::<M>()`.
4. **Next, demonstrate live handoff of a single session.** In the [booking example](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md), node A asks a question, ownership moves, node B processes the reply, and a stale write from A is rejected. Replaying the confirmation produces a single booking keyed by business operation ID. Telegram responses with an unknown outcome need an explicit policy, and [cross-process cluster migration](/relega/docs/cluster/) covers live handoff between nodes.

**Selection criterion.** For notifications, Frankenstein or tgbot is already enough. For a command bot backed by Redis, compare telers and teloxide based on the Bot API version you need. Relega makes a compelling case once a developer can reproduce a critical failure in a long-running dialog in a single local test run and verify who resumed work, what was persisted, and what the user saw.

<a id="catalog"></a>

## Other libraries

"Mo." is the number of distinct months in 2026 with non-yanked releases. For smaller projects this is a rough signal of release cadence, not a code-quality rating.

### Frameworks, forks, and runtimes

| Crate | Version · date | Mo. | Highlights | Caveats |
| --- | --- | ---: | --- | --- |
| [teloxide-fork](https://docs.rs/crate/teloxide-fork/0.20.0) | 0.20.0 · 2026-12-01 | 2 | Own core, macros, and dptree; Bot API 10.5; familiar `teloxide` imports | Separate dependency line. Check changed signatures when porting, e.g. `send_message(text).chat_id(id)` |
| [ronami](https://docs.rs/crate/ronami/1.5.0) | 1.5.0 · 2026-11-06 | 2 | teloxide variant with rich messages, communities, and ephemeral replies | Declares [API 10.3](https://github.com/ZethRise/Ronami). Core 1.5.0 lacks `setMySettings` |
| [teloxide-ng](https://docs.rs/crate/teloxide-ng/0.17.1) | 0.17.1 · 2026-02-10 | 1 | Close to upstream API; release claims API 9.3 | Single release; repository link points upstream, leaving future update cadence unclear |
| [rust-tg-bot](https://docs.rs/crate/rust-tg-bot/1.0.1) | 1.0.1 · 2026-11-20 | 3 | `python-telegram-bot` model, typed `ConversationHandler`, background jobs, persistent storage | API 10.4. Dialogs with in-flight handlers must account for [`WAITING` mode](https://docs.rs/crate/rust-tg-bot-ext/1.0.1/source/src/handlers/conversation.rs), which can drop events |
| [ferobot](https://docs.rs/crate/ferobot/0.2.4) | 0.2.4 · 2026-11-21 | 6 | Generated client, Dispatcher, middleware, Redis dialogs, swappable HTTP client | [Dialog steps](https://docs.rs/crate/ferobot/0.2.4/source/src/framework/handlers/conversation.rs) are string-keyed; Rust will not catch typos |
| [tgbotrs](https://docs.rs/crate/tgbotrs/0.2.1) | 0.2.1 · 2026-05-01 | 4 | Dispatcher, Poller, webhook server, and custom `BotClient` for tests | README lists API 9.4. Same author as the similar ferobot; risky to treat them as independent ecosystems |
| [tg-bot](https://docs.rs/crate/tg-bot/0.1.0) | 0.1.0 · 2026-12-21 | 1 | Sessions, menus, wizards, SQLite, awaiting the next message inside an async function | On shutdown, [active waits](https://docs.rs/crate/tg-bot/0.1.0/source/src/conversation.rs) exit with `Stopped`; resuming across restarts requires persisting the step |
| [surfgram](https://docs.rs/crate/surfgram/0.1.36) | 0.1.36 · 2026-12-15 | 1 | Attribute macros on functions, data-carrying enum FSM, plugins, [`MockBot`](https://docs.rs/crate/surfgram-testing/0.1.36) | All 12 facade releases shipped over two days. This version's [codegen schema](https://docs.rs/crate/surfgram-codegen/0.1.36/source/api.json) targets API 10.4 |
| [nyagram](https://docs.rs/crate/nyagram/0.1.0) | 0.1.0 · 2026-12-01 | 1 | Command attributes, permissions and access levels, FSM, session and polling-offset storage in SQLite, Redis, MariaDB | Single release. Schema 10.4; `get_me` returns `User` |
| [jingzhe](https://docs.rs/crate/jingzhe/0.2.0) | 0.2.0 · 2026-12-02 | 1 | Commands, shared state, callbacks, polling, and Axum. Hand-written 10.5 models | Both releases shipped on the same day. Author warns of breaking changes before 1.0 |
| [rustigram](https://docs.rs/crate/rustigram/0.12.0) | 0.12.0 · 2026-08-16 | 5 | Modular crates, filters, macros, Mini Apps, Axum + TypeScript bridge | Claims API 10.2. Built-in [`DialogueStorage`](https://docs.rs/crate/rustigram/0.12.0/source/README.md) stores types via `Any` in memory |
| [rustgram-api](https://docs.rs/crate/rustgram-api/0.1.0) | 0.1.0 · 2026-11-11 | 1 | Nested routers, middleware, FSM, HTML widget validation, webhooks | Single release on API 10.4. In-memory default storage; durable backends plug in via `StateStorage` |
| [telegram-rs-2](https://docs.rs/crate/telegram-rs-2/0.1.3) | 0.1.3 · 2026-11-15 | 3 | Commands, keyboards, Actix webhook, Mini Apps, and TON Connect | Narrow focus. No built-in wrapper found in release sources for newer methods like `setMySettings` |
| [aiogram](https://docs.rs/crate/aiogram/0.1.0) | 0.1.0 · 2026-08-01 | 1 | Rust port with routers, scenes, history, and Redis/MongoDB storage options | Single release targeting API 10.2. Parity with the Python library of the same name is an explicit goal |
| [telexide-fork](https://docs.rs/crate/telexide-fork/0.2.6) | 0.2.6 · 2026-12-11 | 1 | Telexide fork with configurable HTTP, command macros, polling, and webhooks | Updated after a hiatus. [Endpoint list](https://docs.rs/crate/telexide-fork/0.2.6/source/src/api/endpoints.rs) lacks `sendWidget` and `setMySettings` |
| [xgram](https://docs.rs/crate/xgram/0.3.0) | 0.3.0 · 2026-09-19 | 2 | Direct command handler binding, `command_handler` macro, Tokio | Author specifies Rust nightly to build |
| [maestro-tgbot](https://docs.rs/crate/maestro-tgbot/0.0.2) | 0.0.2 · 2026-04-19 | 1 | `bot!` macro and direct calls by method name | [API](https://docs.rs/crate/maestro-tgbot/0.0.2/source/src/bot.rs) takes string parameters and returns strings. Global `OnceLock` instance is awkward for isolated tests |
| [ll-rust](https://docs.rs/crate/ll-rust/0.1.0) | 0.1.0 · 2026-11-27 | 1 | Disk-backed queue, retry on startup, dead-letter failure log, shutdown hooks | Skeleton only. Webhook ingestion and polling loop are left to the app; the HTTP helper shells out to `curl` |

### Standalone clients

| Crate | Version · date | Mo. | Highlights | Caveats |
| --- | --- | ---: | --- | --- |
| [aunutg](https://docs.rs/crate/aunutg/0.2.0) | 0.2.0 · 2026-12-19 | 1 | Typed builders, polling, HTTP 429 handling, 10.5 methods | Routing and FSM are up to the app. README still lists album uploads as planned, though the [method already exists](https://docs.rs/crate/aunutg/0.2.0/source/src/methods.rs) |
| [telegram-guru](https://docs.rs/crate/telegram-guru/0.1.2) | 0.1.2 · 2026-11-30 | 1 | Generated from the same spec as Relega; sync and async | Despite claiming daily updates in README, the release still ships schema 10.4 |
| [telegram-api-client](https://docs.rs/crate/telegram-api-client/0.1.8) | 0.1.8 · 2026-10-28 | 1 | Swappable transport and mocks. [Distinguishes](https://docs.rs/crate/telegram-api-client/0.1.8/source/README.md) transient failures, uncertain outcomes, and terminal errors | Update models target 10.3 with a limited method set. Handling uncertain outcomes is left to the app |
| [shilling](https://docs.rs/crate/shilling/0.2.3) | 0.2.3 · 2026-12-20 | 4 | Typed IDs, long polling, bounded timeouts, and delayed retries | Covers a subset of methods; even command parsing is left to the application |
| [conogram](https://docs.rs/crate/conogram/0.2.31) | 0.2.31 · 2026-11-09 | 2 | Callback data and chat member caches, shared request defaults | No typed `sendWidget` or `setMySettings` found in the [crate](https://docs.rs/crate/conogram/0.2.31/source/src/methods/) |
| [tele](https://docs.rs/crate/tele/0.1.25) | 0.1.25 · 2026-09-22 | 5 | `reqx`-based client, async and blocking calls, separate extended-method set | Pins 185 methods from API 10.3 |
| [laser_tele](https://docs.rs/crate/laser_tele/2.1.0) | 2.1.0 · 2026-10-05 | 1 | Identical operations in Tokio and blocking modes, generic `call` escape hatch | Typed parsing covers 27 update kinds from API 10.3 |
| [frakti](https://docs.rs/crate/frakti/0.51.0) | 0.51.0 · 2026-07-19 | 4 | Frankenstein fork for single-threaded environments without `Send + Sync` bounds | Drops the sync client; not designed for a multithreaded executor |
| [telegram-api-rs](https://docs.rs/crate/telegram-api-rs/0.1.5) | 0.1.5 · 2026-10-15 | 2 | API follows Telegram's docs; includes blocking mode | Author notes it is incomplete; verify needed methods before adopting |
| [nago-telegram](https://docs.rs/crate/nago-telegram/0.1.0) | 0.1.0 · 2026-09-24 | 1 | `nago-http` stack without Tokio, long polling, keyboards, webhooks | Core operations are typed; everything else goes through `Bot::call` |
| [turingram](https://docs.rs/crate/turingram/0.1.0) | 0.1.0 · 2026-04-14 | 1 | Swappable executor, Cloudflare Workers target, unknown events preserved as JSON | Small method subset covering messages and callbacks |
| [tgrs](https://docs.rs/crate/tgrs/0.1.0) | 0.1.0 · 2026-08-14 | 1 | Compact async client with request builders | Single release, narrow method coverage; application routing and state must be added separately |

### Four more projects on GitHub

Dates refer to the inspected commit. The two `tgbot-rs` repositories are by different authors.

| Project | Date | Notable features | Limitation |
| --- | --- | --- | --- |
| [maksimEgo/tgbot-rs](https://github.com/maksimEgo/tgbot-rs/tree/283f06b86d32eab7f2754ab6cf570aff557dbf18) | 2026-12-22 | API 10.5, multi-bot, shared pool, advances polling offset along the contiguous succeeded prefix of a batch | Redelivery is possible between side effect and offset save. Unknown variants require pulling raw JSON separately |
| [cloudapp3/tgbot-rs](https://github.com/cloudapp3/tgbot-rs/tree/27bd71447ecb48fefca8a7ecb0bc2438ea0307a3) | 2026-12-09 | Swappable transport, streaming file uploads, concurrency cap, portless mocks | API 10.3. `AckAfterEnqueue` acknowledges queue insertion; handler success must be tracked separately |
| [Telora](https://github.com/hamidrezakp/telora/tree/16d5108880055fb98df29a8e51932125e5aae582) | 2026-10-24 | Argument extraction, explicit replies, keyed concurrency limit, configurable webhook ack point, Cloudflare Workers | Early preview on schema 10.3. Crash-safe inbound queue persistence is still planned |
| [rattle-telegram](https://github.com/Venius24/rattle-telegram/tree/b0869c6eeae1e95a239e402ef8e24eae3a8dcfed) | 2026-12-21 | Edge case: authored in Rattle, also builds with Cargo. Small zero-dependency dispatcher | Sequential long polling only; no async, webhooks, or built-in FSM |

### Ecosystem add-ons

- **Testing teloxide.** [teloxide_tests 0.4.0](https://docs.rs/teloxide_tests/0.4.0/teloxide_tests/mock_bot/struct.MockBot.html) exposes dialogue state, requests, and files, but restricts concurrent `MockBot` construction and mutates environment variables. [teremock 0.5.7](https://docs.rs/crate/teremock/0.5.7) spins up a separate server per test, supports message chains and button clicks, and focuses on visible replies. Test isolation alone is a weak reason to switch frameworks.
- **teloxide extensions.** [tg-raw](https://github.com/websanya/tg-raw/tree/34f5cc8e90dd7d50b41173e5c6383d500bb9eaec) adds newer buttons and unknown-payload parsing. [teloxide-router](https://docs.rs/crate/teloxide-router/0.1.0-alpha.1) simplifies handler registration via attributes. [telegram-botkit](https://github.com/yoozzeek/telegram-botkit) offers declarative screens. For a single pain point, one extension may be enough.
- **Application layers.** [telegram-laravel](https://docs.rs/crate/telegram-laravel/0.5.0) adds menus, dialogs, and test doubles on top of Frankenstein. [laravel-telegraph](https://docs.rs/crate/laravel-telegraph/1.2.0) builds on `teloxide-core`. [laravel-telegram](https://docs.rs/crate/laravel-telegram/0.2.4) combines an SDK with notifications. Multi-platform projects can look at [botkit-telegram](https://docs.rs/crate/botkit-telegram/0.2.0), [FoukoApi](https://docs.rs/crate/foukoapi/0.1.2-alpha.2), and the [Oxidebot adapter](https://docs.rs/crate/telegram_bot_oxidebot/0.1.4).
- **Narrow utilities.** [gramic](https://docs.rs/crate/gramic/0.1.0) manages webhooks, [telegateway](https://docs.rs/crate/telegateway/0.3.0) rate-limits inbound traffic per chat, and [kcode-tg-kennedy-bot](https://docs.rs/crate/kcode-tg-kennedy-bot/0.5.9) pairs a custom environment with persisted transport state. [Lazygram](https://docs.rs/crate/lazygram-core/0.1.1) executes a dedicated scripting language.
- **Alternative Telegram protocols.** [grammers-client](https://docs.rs/crate/grammers-client/0.12.0), [Ferogram](https://docs.rs/crate/ferogram/0.6.9), [Vaegram](https://docs.rs/crate/vaegram/0.4.0), and [Blazegram](https://docs.rs/crate/blazegram/0.4.2) speak MTProto; [tdlib-rs](https://docs.rs/crate/tdlib-rs/1.4.0) wraps TDLib. These are a distinct path for userbots and custom clients; Blazegram's declarative screens and diff-based message updates are worth noting.

<a id="method"></a>

## Methodology and scope limits

I checked [Telegram's sample list](https://core.telegram.org/bots/samples#rust), [crates.io search](https://crates.io/api/v1/crates?q=telegram&per_page=100&sort=recent-updates), and [GitHub](https://github.com/search?q=%22telegram+bot%22+language%3ARust+framework&type=repositories). On crates.io, I walked all 18 pages of `telegram` results sorted by recent updates (1,747 unique names), plus additional queries for `telegram bot`, `tg-bot`, `tgbot`, `botapi`, `teloxide`, and known families and forks, filtering manually for general-purpose libraries. Metadata search can still miss unpublished projects or crates with unusual descriptions.

The main tables cover **38 crates** with either a 2026 release or main-branch activity during 2026. Facades and their internal crates are grouped together. Standalone client tgbot and the Carapax layer are counted separately, as are forks published under distinct names. Four more projects were inspected via GitHub. This reflects the choices facing a developer, not the number of independent teams or production-ready ecosystems.

Versions and dates come from the [Cargo index](https://index.crates.io/te/le/telers) (`pubtime` and `yanked`); downloads come from the [crates.io API](https://crates.io/api/v1/crates/teloxide). Whenever a README, search cache, and source tree disagreed, the published release's source code took precedence. Evaluation was based on source code, documentation, and examples; third-party bots were not executed, and no comparative performance or fault-tolerance benchmarks were run.

**Unmaintained and borderline.** [telegram-bot](https://docs.rs/crate/telegram-bot/0.8.0) and [tbot](https://docs.rs/crate/tbot/0.6.7) last published in 2020; [telebot](https://docs.rs/crate/telebot/0.3.1) in 2019. [MOBOT](https://github.com/0xfe/mobot/commit/cd826c540c3ff848a06b94f06b7155f587a7f638)'s last found main-branch commit is from 2024; [Ferrisgram](https://github.com/ferrisgram/ferrisgram/commit/d0c6ff7be9a7f0b0ea0faf0fb9de574c38b5b1e2) and [Syfaro/tgbotapi-rs](https://github.com/Syfaro/tgbotapi-rs/commit/bd553c1da140fdd5ae270d9b34c80c85cf21bae3) are from 2025. Appearing on Telegram's list or having ongoing downloads does not by itself indicate active maintenance.

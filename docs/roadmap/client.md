# Client & Bot API Coverage

[Roadmap](../roadmap.md) · [Telega Parity](parity.md)

[Current Client](../../crates/client/README.md) · [Model Generator](../../codegen/README.md) · [Telega Client](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/client.gleam) · [Gleam Wrappers](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/api.gleam)

The Telegram client stands on its own. A plugin can depend on one typed request, as in the example below. [Web chat](agents.md#a2) handles the same scene’s reply through a socket. Its dependency tree must stay free of the client, Telegram models and Bot API transports.

```rust
async fn greet<A: Execute<SendMessage>>(api: &A, chat: i64) -> Result<Message, A::Error> {
    api.execute(SendMessage::new(chat, "Hello")).await
}
```

<a id="c1"></a>

## C1. Full API Codegen from Contract

**Implemented · M1a · prereq [B0](../roadmap.md#b0).** The [generator](../../xtask/src/codegen/requests.rs) reads `fields` and `returns` for all methods. [Builders](../../xtask/src/codegen/builders.rs) are shared between request types and nested input structs. The standalone [client](../../crates/client/src/lib.rs) executes a single `Request` via `Transport`, `LocalTransport`, or `SyncTransport`. Adding a new method over known types leaves client code unchanged.

**AC**

1. `GetMe` infers `BotFullInfo`, `GetUpdates` infers `Vec<Update>`, and `CopyMessage` infers `MessageId`. Mocking a single `Execute<SendMessage>` does not require implementing other methods. [Execution examples](../../crates/client/tests/client.rs).
2. Required arguments are passed at construction. Unset fields are omitted from JSON; explicit `false`, `0`, and empty lists are preserved. For nested fields, `InlineKeyboardButton::new("Yes").callback_data("yes")` and `InputMediaPhoto::new("cached").caption("Summer")` work.
3. Regular messages take a numeric ID or `@channel` in `new`. 14 methods provide `for_callback` without `chat_id` or `receiver_user_id`. A missing recipient or mixing incompatible edit targets rejects the request before the transport. Prototype consumers have a [porting guide](../../crates/client/PORTING.md).
4. [`Update::event()`](../../crates/types/src/generated/update_info.rs) distinguishes `{"update_id":1}` from `{"update_id":1,"future_event":{"x":7}}`. The first yields `UpdateEventError::Empty`. The second yields `UpdateEvent::Unknown` with data from `Update.extra`. An ambiguous event returns an error naming the fields. Verified [on the model](../../crates/types/tests/update_event.rs) and via `GetUpdates`. Target normalization belongs to [P1](plugins.md#p1).
5. `cargo relega codegen --check` catches drift against the contract. An unknown type, duplicate parameter, or mismatched method name aborts generation with the error location. Changing optionality changes the field type.
6. [Runtime-independence tests](../../crates/client/tests/independent.rs) use `Rc` and a sync transport without an executor. They verify JSON, multipart, Telegram errors, pre-transport input validation, and rejecting unsupported uploads. [Comparison with Frankenstein](../architecture.md#how-much-the-client-depends-on-a-runtime).

<a id="c2"></a>

## C2. HTTP Adapters: reqwest and ureq

**Implemented · M1b · prereq [C4](#c4).** [`relega-reqwest`](../../crates/reqwest/README.md) is wired into the facade under the default `reqwest` feature. A ready-to-use client is created via `relega::telegram(token)?`. TLS settings, proxy, base URL, and timeouts are configured in the [adapter](../../crates/reqwest/src/builder.rs). [Rationale for Tokio and replacement boundaries](../architecture.md#http-and-runtime).

[`relega-ureq`](../../crates/ureq/README.md) adds `relega::telegram_sync(token)?`. Two separate pools run on top of [shared HTTP rules](../../crates/http/README.md). [HTTP transports ADR](../decisions/accepted/architecture/http-transports.md).

`cargo relega test http` covers [async](../../crates/reqwest/tests/http.rs) and [blocking](../../crates/ureq/tests/http.rs) loopback servers and [configuration tests](../../crates/reqwest/src/builder.rs). Both disconnect tests distinguish a lost `sendMessage` response (`Outcome::Unknown`), a failed poll (`Transient`) and invalid input (`Permanent`). See [C5](#c5) for any subsequent attempt. The [standalone example without bot core](../../crates/reqwest/examples/send_message.rs) compiles on its own. No real token is needed for tests. Receiving updates in a loop and bot shutdown belong to [R2](runtime.md#r2).

**AC**

1. The local server accepts JSON POST and parameterless requests, and returns 200, 400 with a Telegram envelope, 429 with `retry_after`, 502 with HTML, malformed JSON, and connection drops. Tests distinguish transport, encoding, decoding, contradictory envelope, and Telegram errors. On a non-success status, a valid Telegram error body reaches the client. A gateway response without that envelope produces a transport status error.
2. A base URL with a path prefix works with and without a trailing slash. Empty and clearly invalid tokens are rejected before startup. Check Relega diagnostics for token leaks, including on connection failure. Keep [third-party wire tracing](../../crates/ureq/README.md#configuration-and-limits) disabled.
3. Long-polling `getUpdates` fits within the configured response timeout with headroom. Cancellation aborts the wait and releases resources. A configuration with a known-too-short timeout produces a clear diagnostic. The local server and mock transport return the same result type.
4. `cargo tree` for the client without an adapter contains no core, HTTP stack, storage crates, or mandatory runtime. The repo includes a standalone send example without `Bot`.
5. Building with only the `ureq` feature does not pull in Tokio, Hyper, or reqwest. [Sync tests](../../crates/ureq/tests/http.rs) cover error envelopes, JSON and multipart, size limits, no redirect following, and no retries after a drop. Future cancellation in item 3 applies to the async client.

<a id="c3"></a>

## C3. Files, Uploads, and Downloads

**Implemented · M2 · prereq [C1](#c1), [C2](#c2).** [`files.rs`](../../crates/client/src/files.rs), [`album.rs`](../../crates/client/src/album.rs), and [`download.rs`](../../crates/client/src/download.rs) provide explicit `InputFile::{id, url, bytes, path, reader, stream}`, validated `Album` construction directly into `SendMediaGroup::new(target, album)`, RFC 9110 MIME/header validation, non-replayable stream protection, and streaming downloads to memory, disk (with RAII temp-file cleanup), or bounded-chunk streams across both [`relega-reqwest`](../../crates/reqwest/src/lib.rs) and [`relega-ureq`](../../crates/ureq/src/lib.rs). Verified by [client file tests](../../crates/client/tests/files.rs), [reqwest HTTP tests](../../crates/reqwest/tests/files_http.rs), and [ureq HTTP tests](../../crates/ureq/tests/files_http.rs).

The allocator-only build supports IDs, URLs and bytes. Paths, readers, streaming sources and download helpers require `std`. [Async and blocking download APIs](../../crates/client/README.md#files-albums-and-downloads) share limits.

```rust
let album = Album::new()
    .photo(InputFile::id("cached-photo"))
    .video(InputFile::path("video.mp4"))
    .photo(InputFile::bytes("cover.jpg", cover))
    .build()?;
let sent = api.execute(SendMediaGroup::new(target, album)).await?;
```

**AC**

1. IDs and URLs remain JSON strings. At least one file from disk or memory switches the request to multipart. Every `attach://` reference maps to exactly one part; identical filenames do not collide. Nested covers, thumbnails, stickers, and mixed albums are verified by parsing the real HTTP body.
2. Raw bytes are preserved. Each request gets a fresh boundary. Filenames, MIME types, and field names containing invalid characters cannot inject extra headers. A missing file is diagnosed before sending. Cancellation closes the source.
3. `getFile` → path → download to memory, file, or stream. Tests cover missing paths, empty files, size limits, mid-stream errors, cleanup of incomplete temp files, and omitting the token from diagnostics. For large files, an upper bound on buffer memory is asserted independently of file size.
4. Callback photos and topic albums preserve all valid addressing fields from [P1](plugins.md#p1). Verify `ClientError::NonReplayable` when a retry would consume a one-shot body twice. A replayable body still follows the method policy in [C5](#c5).

<a id="c4"></a>

## C4. Completeness Across All 194 Methods

**Implemented at contract level · M1a · prereq [C1](#c1).** Full method coverage is verified before network integration. [Structural checks](../../crates/client/src/contract.rs) read the pinned 10.5 schema independently of the generator. The [port of 13 Telega tests](../../crates/client/tests/telega_api.rs) additionally checks hand-written requests and responses. HTTP and upload readiness are verified separately in [C2](#c2) and [C3](#c3).

| What to Compare | AC |
| --- | --- |
| Signatures | Exact set equality for all 194 method names and 997 field occurrences. Types, optionality, arrays, and allowed alternatives match for each. Nine parameterless methods require no dummy arguments |
| Payloads | Every method has a minimal-request and success-response check. Maximal requests are built across compatible field groups. All 13 methods with direct `InputFile` parameters and nested files are checked separately |
| Addressing | For the 14 methods with `ephemeral_message_parameters`, both full and callback-only modes are tested. Optional `chat_id` on `sendGift` exists for a different reason and is excluded from these 14 |
| Response variants | Both `Message / Boolean` shapes are verified for `editMessageText`, `editMessageCaption`, `editMessageMedia`, `editMessageLiveLocation`, `editMessageReplyMarkup`, `stopMessageLiveLocation`, and `setGameScore`. Both branches are accessible through a typed result |
| 4.0.1 regressions | `copyMessages` and `forwardMessages` return an ID array; `getCustomEmojiStickers` and `getGameHighScores` return object arrays; `sendMessageDraft` returns a boolean. Success must not turn into a resend due to a wrong decoder |
| Version bumps | Mutating a single type, optionality flag, method, tag, or event kind in a test copy of the spec fails the check. Output reports the diff and fix location. Tables, docs, and the [P1](plugins.md#p1) and [E5](ecosystem.md#e5) suites are updated |

The check compares the **actually serialized request** against an independently parsed method description. Two files emitted by the same generator can be consistently wrong together. Hand-written fixtures for complex results are kept separate. In particular, some [Gleam wrappers](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/api.gleam#L875-L985) decode only `Message` for dual-return methods; the spec takes precedence here.

<a id="c5"></a>

## C5. Transforms, Errors, and Retries

**Implemented · M2 · prereq [C1](#c1), [C2](#c2).** Single-shot `Client<T>` stays the default. [`error.rs`](../../crates/client/src/error.rs) classifies `ApiErrorKind`, `Outcome::{Transient, Permanent, Unknown}`, `retry_after`, `migrate_to_chat_id`, and error predicates that check both the code and the description. [`middleware.rs`](../../crates/client/src/middleware.rs) adds composable `Transformer` pipelines (`DefaultParseMode`, per-bot `GetMeCache`), and [`retry.rs`](../../crates/client/src/retry.rs) provides opt-in `RetryPolicy::telega()` configured directly on `Client<T>` with shared async/sync attempt calculation. Verified by [middleware/retry tests](../../crates/client/tests/middleware_retry.rs) and the [C2 disconnect tests](#c2). [Client outcomes](../../crates/client/README.md#retry) classify a failed API call. Persisting a command receipt and reconciling its external effects belong to [MSG2](messaging.md#msg2).

**AC**

1. Two transforms run in `A → B → transport → B → A` order. An interceptor can mutate the body, return a cached response, cancel, or pass through a request. A default parse mode does not overwrite an explicit one and is not added when `entities` is set. The `getMe` cache is isolated per bot, explicitly invalidatable, and does not cache errors.
2. Errors expose `retry_after`, `migrate_to_chat_id`, and classifications for blocked user, deactivated account, missing chat, kicked bot, uneditable message, unmodified message, and message too long. Matching substrings with an unrelated status code stay generic errors. The original description remains accessible to callers.
3. The [Telega compatibility profile](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/client.gleam#L89-L99) allows up to four total attempts including the first, 1 s initial delay, 30 s cap, and jitter in the upper half of the interval. Policies for 5xx and transport drops are independently selectable among `Never / OnlyIdempotent / Always`. `OnlyIdempotent` excludes unknown methods. `Always` can repeat an unclassified or non-idempotent method. The 429 branch has its own delay and budget checks.
4. With `RetryPolicy::telega()` enabled, a drop after `sendMessage` yields one attempt and `Outcome::Unknown`. `getMe` across consecutive 5xx responses makes four attempts. Plain `Client<T>` sends either method once. A 429 with `retry_after = 60` allows a retry. A delay of 61 seconds returns the error immediately. A single-attempt budget, cancellation during backoff, and a non-replayable body suppress retries. All checks use controlled time.
5. The [idempotency table](../../crates/types/src/generated/method_info.rs) is audited by method name on each version bump. Dedicated tests pin `sendChatAction`, `answerGuestQuery`, and `answerWebAppQuery`. Queued and direct calls use the same attempt calculation.

<a id="c6"></a>

## C6. Request Queue and Broadcasting

**Implemented · M3 · prereq [C5](#c5).** [`relega_tokio::queue`](../../crates/tokio/src/queue.rs) implements Tokio-native outbound rate limiting (`RequestQueue`, `QueueConfig::telegram()`, `Pacing::{Burst, Smooth}`, interactive priority reserve, pre-serialization `Request::target_chat_id()`, `Request::with_rule`, `getUpdates` bypass, panic-safe permits, and shutdown) and attaches to `Client<T>` as a [`Transformer`](../../crates/client/src/middleware.rs). [`relega_tokio::broadcast`](../../crates/tokio/src/broadcast.rs) implements list and lazy-source broadcasting (`Broadcast`, `broadcast_text`, `progress / cancel / wait`, bounded single 429 retry), with `TokioSleeper` in [`relega-tokio`](../../crates/tokio/src/lib.rs). Verified by [client target tests](../../crates/client/tests/client.rs) and [virtual-clock Tokio tests](../../crates/tokio/tests/queue_broadcast.rs). The [queue example](../../crates/client/README.md#outbound) sets a finite waiting limit and adds a lower-priority rule. The default has one tier and no waiting limit. Queue and broadcast state are process-local. [R1](runtime.md#r1) governs inbound load and [MSG3](messaging.md#msg3) covers the proposed subscriber cursor.

**AC**

1. With the queue enabled, fake-clock tests verify 30 admissions/sec globally, up to 100 in-flight, 1/sec for a private chat, and 20/min for a group. Idle limiters are evicted after one minute. The numeric target is extracted before serialization, including for multipart requests. `@username` targets without an ID explicitly fall under the global limit.
2. `getUpdates` bypasses the send queue. A slow request occupies a permit while other slots remain available. Client retries stay inside the same permit. Two priority tiers reserve capacity for interactive replies during a broadcast. Users choose queue policies on typed requests without hand-crafted JSON. Tests cover queue capacity, rejection when full, slot release on panic, and waking waiters on shutdown.
3. [Broadcast](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/broadcast.gleam) accepts a list or lazy source and runs either to completion or via `progress()`, `cancel()` and `wait().await`. Under the 25 recipients/sec profile, tests cover unknown totals, monotonic progress, and `done = sent + blocked + failed`. Cancellation stops pulling remaining recipients.
4. On a final Telegram 429, the broadcast runner retries the recipient once after one broadcast window. The [controlled-clock test](../../crates/tokio/tests/queue_broadcast.rs) uses `retry_after = 120` s, above the client profile ceiling. Verify two calls for a repeated 429 and one increment to `retried_429` for that recipient. This separate wait can be shorter than the server hint. Compare interactive latency without a broadcast, with burst pacing and with smooth pacing.

<a id="c7"></a>

## C7. Keeping Up with Telegram

**Implemented · M1b · prereq [C4](#c4), [C2](#c2).** [`codegen/source.json`](../../codegen/source.json) pins upstream `PaulSonOfLars/telegram-bot-api-spec` Bot API 10.5 with SHA-256 verification in [`api-check`](../../xtask/src/api_check.rs). `cargo relega api-diff` ([`api_diff.rs`](../../xtask/src/api_diff.rs)) compares the [10.4 baseline](../../codegen/snapshots/10.4.json) with [10.5](../../codegen/api.json). [Model migration tests](../../crates/types/tests/model_serde.rs), [client tests](../../crates/client/tests/client.rs), [polling](../../crates/tokio/src/polling.rs) (`on_start(&BotFullInfo)`), the [porting guide](../../crates/client/PORTING.md), and the [Telega baseline delta](parity.md) cover the migration. [M1b](releases.md#m1b) separately tracks running a standalone consumer in CI.

**AC**

1. Diff the [Telegram changelog](https://core.telegram.org/bots/api-changelog) against two local schema snapshots. Report added, removed, and changed methods, return types, fields, optionality, and event variants. On a test copy, detect a type change without a change in method count. Each version carries its own expected counts for [C4](#c4).
2. First upgrade: [10.4 → 10.5](https://core.telegram.org/bots/api-changelog#november-22-2026). Before publishing the [polling](runtime.md#r2) interface, verify the `getMe` return change from `User` to `BotFullInfo` across the client, startup setup, and `on_start`. Add examples for `setMySettings`, `WriteAccessAllowed.inviter`, and replacing `text` with `blocks` on both expandable quote types. For legacy data, verify deserialization or a clear error with migration guidance. Callback-without-message mode is verified in [P1](plugins.md#p1).
3. Pin the schema source and revision, then re-run [C1](#c1), [C4](#c4), and [C2](#c2) HTTP tests on the new schema. Verify retry policies for new methods and compile a consumer example before and after migration. Update the [porting guide](../../crates/client/PORTING.md) and list differences from the [Telega baseline](parity.md).

A separate [scheduled check](../../.github/workflows/api-watch.yml) runs `cargo relega api-watch`. Keep provider lag distinct from download failures. Regular builds stay offline. Per the [API update cadence comparison](../rust-telegram-bots.md#api-updates), the target for subsequent versions is a verified client with a migration example within one week of Telegram's announcement—or a named blocker.

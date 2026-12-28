# Porting Bot API from Telega

[Migration Guide](../../docs/migration-from-telega.md) · [`relega-telegram-client`](README.md)

Based on [Telega in Gleam, revision f29d114](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/) (Bot API 10.4, archived in [`codegen/telegram/snapshots/10.4.json`](../../codegen/telegram/snapshots/10.4.json)). Relega targets [Bot API 10.5](../../codegen/telegram/api.json) (pinned in [`codegen/telegram/source.json`](../../codegen/telegram/source.json)).

| Telega (10.4 baseline) | Relega (Bot API 10.5) |
| --- | --- |
| `api.<method>(client:, parameters:)` and `*Parameters` | `api.execute(Method::new(...))` with inferred `Request::Output`. All 194 wire names live in [`Request::METHOD`](src/generated.rs) |
| `new_*_parameters`, `default_*`, field updates | `new` takes required parameters; optional parameters have identically named builder methods across all 194 requests and 169 input structs |
| `IntOrString`, `FileOrString`, `File` | `ChatId`, `FileSource`, and explicit `InputFile::{id, url, bytes, path, reader, stream}` with MIME validation |
| `media_group` builder | `Album::new().photo(...).video(...).build()?` passed directly into `SendMediaGroup::new(target, album)` |
| `file.download_*` | `Client::{download_bytes, download_to_file, download_stream}` (and `*_sync` on `SyncFileDownload`) with bounded chunks and RAII temp-file cleanup |
| `model/encoder`, `model/decoder` | Generated `serde` implementations and [client response decoding](src/lib.rs) |
| `update.raw_to_update` | `Update::event()` borrows content from the model; `Unknown` preserves future fields; empty and ambiguous updates return distinct errors |
| `fetch_client`, `fetch_bits_client` | `Transport`, `SyncTransport`, or `LocalTransport`. Individual methods can be mocked via `Execute<R>` |
| `client` interceptors, `error` predicates, retry config | `Client` middleware (`middleware::{Transformer, DefaultParseMode, GetMeCache}`), `ApiErrorKind`, `Outcome`, and `retry::RetryPolicy::telega()` |
| `internal/request_queue`, `broadcast` | `relega_tokio::queue::RequestQueue` (`QueueConfig::telegram()`, `Pacing::{Burst, Smooth}`, `Request::with_rule`) and `relega_tokio::broadcast::{Broadcast, broadcast_text}` |

## Bot API 10.4 to 10.5 migration

Run `cargo relega api-diff` to inspect the full structural diff between `codegen/telegram/snapshots/10.4.json` and `codegen/telegram/api.json`:

1. **`getMe` returns `BotFullInfo` instead of `User`.**
   - Code expecting `let me: User = api.execute(GetMe::new()).await?;` or `Polling::new(api, actors).on_start(|me: &User| ...)` must switch the type annotation to `BotFullInfo`.
   - The 10 bot-only capability flags (`can_join_groups`, `can_read_all_group_messages`, `supports_guest_queries`, `supports_inline_queries`, `can_connect_to_business`, `has_main_web_app`, `has_topics_enabled`, `allows_users_to_create_topics`, `can_manage_bots`, `supports_join_request_queries`) moved from `User` to `BotFullInfo`, alongside new fields such as `has_topic_sidebar`, `active_usernames`, `inline_query_placeholder`, and `needs_inline_query_location`.
   - Deserializing a legacy 10.4 minimal `User` JSON fixture into `BotFullInfo` fails with an explicit Bot API 10.5 migration message. Legacy 10.4 `User` payloads with extra bot fields remain readable as `User`.
2. **New `setMySettings` method.**
   - Use `SetMySettings::new().has_topic_sidebar(true).callback_query_mode("auto")` (classified as idempotent in `method_info`).
3. **`WriteAccessAllowed.inviter`.**
   - `WriteAccessAllowed` gained an optional `inviter: Option<User>` field.
4. **Expandable block quotations use `blocks` instead of `text`.**
   - Both `RichBlockExpandableBlockQuotation` and `InputRichBlockExpandableBlockQuotation` replace `text` with `blocks: Vec<RichBlock>` / `Vec<InputRichBlock>`.
   - Legacy 10.4 JSON containing `"text"` instead of `"blocks"` produces a deserialization error explaining the Bot API 10.5 `text` → `blocks` rename.

## What changed relative to Telega

In [Gleam](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/codegen/README.md), the generator checks hand-written wrappers against the contract. In Rust, both parameters and output types are generated from it. Seven methods with two possible output shapes use `MessageOrBoolean`. Replying to a callback supports `for_callback` without a dummy chat ID. In `sendMediaGroup`, `Album` and `AlbumItem` restrict items to compatible media types and assign unique `attach://` part names even when filenames match.

When porting a retry loop, choose one owner for the attempt budget. `Client<T>` sends once. With `std`, configure the [retry policy](README.md#retry) explicitly and check whether your old broadcast loop also retried 429s. The [queue and broadcast example](README.md#outbound) shows how to share one limiter and configure a lower-priority rule. A dropped `sendMessage` response can yield `Outcome::Unknown`. Preserve the operation key in your application and reconcile before resending. A local duplicate check cannot establish what Telegram received.

To ease migration from the initial Relega prototype, `SendMessage::new`, `in_context`, `keyboard`, and `CopyMessage::new` are preserved. When reading fields directly, account for `Option<ChatId>` and `Option<ReplyMarkup>`. Constructing `Update` via a struct literal requires `extra: Default::default()`. JSON deserialization populates this field automatically.

## Verification

Across the [13 Gleam tests](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/test/api_contract_test.gleam) and [their port](tests/telega_api.rs), names match after stripping the `_test` suffix, except `every_spec_method_reachable_test`. The original single-call check is named `set_chat_member_tag_is_reachable`, while full contract coverage is verified by `every_request_matches_the_wire_contract`. `getGameHighScores` is addressed via an inline message ID.

The [structural test](src/contract.rs) reads `codegen/telegram/api.json` directly, independent of `xtask`. Dedicated test suites cover [files and downloads](tests/files.rs), [transformers, errors, and retries](tests/middleware_retry.rs), [Bot API 10.5 models and legacy payload errors](../telegram-types/tests/model_serde.rs), [async](../telegram-reqwest/tests/files_http.rs) and [sync](../telegram-ureq/tests/files_http.rs) HTTP uploads/downloads, and [virtual-clock Tokio queue & broadcast scheduling](../tokio/tests/queue_broadcast.rs). All suites run offline with no token.

```sh
cargo relega api-diff
cargo relega codegen --check
cargo relega test client
cargo relega test http
cargo relega test runtime
cargo relega check
```

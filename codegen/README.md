# codegen

Vendored machine-readable Telegram Bot API specification ([PaulSonOfLars/telegram-bot-api-spec](https://github.com/PaulSonOfLars/telegram-bot-api-spec)) and code-generation rules for the Rust model and client. A single command regenerates both.

| Artifact | Purpose |
| --- | --- |
| [`codegen/telegram/api.json`](api.json) | Vendored Telegram Bot API 10.5 spec (426 types, 194 methods, 997 method fields) |
| [`codegen/telegram/source.json`](source.json) | Pinned upstream repository, commit SHA, release date, and SHA-256 digest of `api.json` |
| [`codegen/telegram/snapshots/10.4.json`](snapshots/10.4.json) | Archived Bot API 10.4 baseline snapshot for local `api-diff` and Telega parity checks |
| [`crates/telegram-types/src/generated/types.rs`](../crates/telegram-types/src/generated/types.rs) | Structs and enums with `serde`, docs, `TaggedVariant`, and constructors for 169 input structs |
| [`crates/telegram-types/src/generated/method_info.rs`](../crates/telegram-types/src/generated/method_info.rs) | Sorted method list and fail-closed idempotency table |
| [`crates/telegram-types/src/generated/update_info.rs`](../crates/telegram-types/src/generated/update_info.rs) | `UpdateKind`, `allowed_updates` table, `UpdateEvent`, and `Update::event()` |
| [`crates/telegram-client/src/generated.rs`](../crates/telegram-client/src/generated.rs) | 194 `Request` implementations, 997 parameters, constructors, builder methods, `target_chat_id`, parse-mode metadata, return types, and file extraction |

## Commands

```sh
cargo relega codegen          # regenerate and format all files
cargo relega codegen --check  # verify in CI that generated code matches api.json without drift
cargo relega api-check        # verify Bot API version and SHA-256 across spec, source.json, tables, and README.md
cargo relega api-diff         # semantic diff between codegen/telegram/snapshots/10.4.json and codegen/telegram/api.json
cargo relega api-watch        # check upstream Bot API changelog and spec provider for newer releases
```

## Generator boundary

The [request generator](../xtask/src/codegen/requests.rs) uses exact `name`, `fields`, `required`, `types`, and `returns` entries. An unknown type or union combination aborts generation with the method and parameter name. [Constructors](../xtask/src/codegen/builders.rs) are generated for requests and for input structs reachable from parameters through arrays and union variants. [Incoming event parsing](../xtask/src/codegen/updates.rs) derives variants from `Update` fields.

[Addressing rules](../crates/telegram-client/src/validate.rs), [binary parts](../crates/telegram-client/src/files.rs), and [request execution](../crates/telegram-client/src/lib.rs) are hand-maintained, as they go beyond the structural method description. The [client contract test](../crates/telegram-client/src/contract.rs) parses the JSON independently of `xtask` and checks every generated method against the wire contract. Model decoding has [separate fixtures](../crates/telegram-types/tests/model_serde.rs).

The [method classifier](../xtask/src/codegen.rs) combines prefix rules and exceptions. Review new names even when generation succeeds. For example, `answerCallbackQuery` and `answerWebAppQuery` share a prefix but have different retry classifications. Pin exceptions in the generator tests and check the [client policy tests](../crates/telegram-client/tests/middleware_retry.rs). Generated metadata describes Telegram methods only. Application command IDs and receipts stay outside the schema.

## Upgrading the Bot API version

1. Archive the previous `codegen/telegram/api.json` under `codegen/telegram/snapshots/`, update `codegen/telegram/api.json` from the pinned upstream `telegram-bot-api-spec` commit, and record its revision and SHA-256 in `codegen/telegram/source.json`.
2. Run `cargo relega api-diff <old> codegen/telegram/api.json` to inspect added, removed, and changed methods, fields, return types, and update variants.
3. Run `cargo relega codegen`. If new methods have an unknown prefix or introduce a non-standard union, generation fails loudly—update the [model rules](../xtask/src/codegen.rs) and [parameter/response rules](../xtask/src/codegen/requests.rs).
4. Review method, parameter, idempotency, and requiredness changes. Add expected counts in the [contract tests](../crates/telegram-client/src/contract.rs) and [generator tests](../xtask/src/codegen/requests.rs), update migration notes in [`PORTING.md`](../crates/telegram-client/PORTING.md) and [`migration-from-telega.md`](../docs/migration-from-telega.md), and update the `**Bot API version:**` line in [`README.md`](../README.md).
5. Run `cargo relega check`.

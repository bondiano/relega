# Models and Requests from a Single Bot API Contract

**Status — accepted and implemented.** [All decisions](../../README.md) · [Code generator](../../../../codegen/README.md)

## Problem

When Telegram updates the Bot API, structs, nested types, method parameters, and possible results change. With manual maintenance it is easy to add a model and forget a method, or start decoding an incoming event that cannot be subscribed to. Users need a compile-time error whenever a parameter or result type changes.

## Decision

The source of truth is the [versioned contract](../../../../codegen/telegram/api.json) in the repository. `cargo relega codegen` generates the model, method and update tables in `relega-telegram-types`, and the [request types](../../../../crates/telegram-client/src/generated.rs) in `relega-telegram-client`. Generated Rust code is checked in alongside the contract. Downstream builds do not fetch the schema or run the generator. The [10.4 baseline](../../../../codegen/telegram/snapshots/10.4.json) covered 193 methods and 29 update kinds. [Bot API 10.5](../../../../crates/telegram-client/PORTING.md) adds `setMySettings` for a total of 194 methods and changes the `getMe` result to `BotFullInfo`.

- Every request defines `Request::METHOD` and `Request::Output`. Required fields go into `new`. Optional fields are set by name. An omitted value is distinct from explicit `false`, `0`, or an empty list. Nested input structs follow the same rules.
- Constant tags are encoded via `TaggedVariant`. Overlapping response shapes use [explicit decoding rules](../../../architecture.md#bot-api-model-without-invalid-states). The generator breaks recursive type cycles with `Box` and re-validates the type graph.
- `Update::event()` borrows its payload. An unknown update kind preserves the raw fields in `extra`. An empty update yields `UpdateEventError::Empty`. Two known events produce an ambiguity error. Adding a method requires reviewing its [retry classification](../../../../codegen/README.md#generator-boundary).
- Constraints stated only in the API prose are validated [before sending](../../../../crates/telegram-client/src/validate.rs). Transport code does not list methods or result types.

`cargo relega codegen --check` verifies that the generated output matches the files on disk. The [contract test](../../../../crates/telegram-client/src/contract.rs) reads the schema independently and checks request shapes. [Incoming event checks](../../../../crates/telegram-types/tests/update_event.rs) also cover malformed payloads.

## Alternatives considered

**Hand-written wrappers verified against the schema, as in Telega.** [Schema verification](../../../../crates/telegram-client/PORTING.md) catches drift, but adding a field remains manual work. Generating the request types themselves removes the second copy of their shape.

**Method name and arbitrary JSON.** Convenient for probing an unknown method, but the link between a request and its response type is lost at the call site. For extensions, applications can still implement `Request` directly.

**Fetching the specification at build time.** Gives a fresher schema at the cost of network access and a mutable external source. A pinned version lets public type changes be reviewed explicitly.

## Consequences

The client, tests, and both HTTP adapters operate on the same types. The trade-off is generated code volume and an explicit review of ambiguous types on version bumps. Method coverage applies to the pinned contract; it does not imply that every Telegram constraint is expressible in Rust or that the router already accepts every event kind.

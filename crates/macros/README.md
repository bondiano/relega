# relega-macros

The [`relega`](../../README.md) facade re-exports `#[derive(Scene)]`. For an enum `Media`, the macro generates a `MediaStage` enum with the same variant names and visibility. The `stage()` method identifies the current step by reference, keeping data inside the session.

```rust
use relega::Scene;

#[derive(Scene)]
enum Media {
    Idle,
    Upload { album: String },
    Confirm(i64),
}

let session = Media::Upload { album: "Summer".into() };
assert_eq!(session.stage(), MediaStage::Upload);
```

If the `relega` dependency is renamed to `bot` in Cargo, add `#[scene(crate = bot)]` after `#[derive(Scene)]`. Enums without type parameters or explicit discriminants are supported. Variant fields can hold arbitrary types, including types without `Clone` or `Debug`.

For a direct dependency on [`relega-core`](../core/README.md#application-events), import `relega_macros::Scene` and set `#[scene(crate = relega_core)]` on the enum. The derive runs on the build host and generates a routing key. Persist the full form with explicit versioned step names if it must survive a restart. The generated stage omits the variant payload. See [persistent flows](../../docs/roadmap/dialogs.md#d2).

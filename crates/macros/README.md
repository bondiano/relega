# relega-macros

Procedural macros for Relega (`proc_macro` only, zero external dependencies):

- **`#[derive(Scene)]`** (re-exported by `relega` and `relega-core`): for an enum `Media`, generates a compact `MediaStage` enum with the same variant names and visibility, implements `Scene::stage(&self)` without cloning variant payloads, and sets `Scene::NAME` from `#[scene(name = "...")]` (defaulting to the enum name) for `impl_scene!` `RouteMatch` diagnostics.
- **`#[derive(FlowStep)]`** (re-exported by [`relega-flow`](../flow/README.md)): derives refactor-safe, stable on-disk step keys with mandatory `#[step("wire_name")]` attributes on every variant for persistent `Flow` (`D2`–`D5`) storage.

```rust
use relega::Scene;

#[derive(Scene)]
#[scene(name = "admin_media")]
enum Media {
    Idle,
    Upload { album: String },
    Confirm(i64),
}

let session = Media::Upload { album: "Summer".into() };
assert_eq!(session.stage(), MediaStage::Upload);
```

If the `relega` dependency is renamed to `bot` in Cargo, add `#[scene(crate = bot)]` after `#[derive(Scene)]`. Enums without type parameters or explicit discriminants are supported. Variant fields can hold arbitrary types, including types without `Clone` or `Debug`.

For a direct dependency on [`relega-core`](../core/README.md#application-events), import `relega_macros::Scene` and set `#[scene(crate = relega_core)]` on the enum. For persistent multi-step workflows that must survive restarts across code refactors, derive `FlowStep` and use [`relega-flow`](../flow/README.md).

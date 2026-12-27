//! Compile-time-verified dialog DSLs (`#[derive(DialogForm)]`, `#[derive(RadioChoice)]`,
//! and the typed [`dialog!`] macro).
//!
//! # Compile-time safety guarantees
//!
//! Every guarantee below is verified by `compile_fail` doctests:
//!
//! ## `#[derive(DialogForm)]`
//!
//! 1. Forms with zero `#[step(...)]` fields fail to compile:
//! ```compile_fail
//! use relega_flow::DialogForm;
//! use serde::{Deserialize, Serialize};
//! #[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
//! #[form(id = "empty")]
//! struct EmptyForm {
//!     #[form(default)]
//!     meta: String,
//! }
//! ```
//!
//! 2. Duplicate step wire names fail to compile:
//! ```compile_fail
//! use relega_flow::DialogForm;
//! use relega_flow::dialog::NonEmptyText;
//! use serde::{Deserialize, Serialize};
//! #[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
//! #[form(id = "dup")]
//! struct DupForm {
//!     #[step("same", ask = "a", err = "e")]
//!     a: NonEmptyText,
//!     #[step("same", ask = "b", err = "e")]
//!     b: NonEmptyText,
//! }
//! ```
//!
//! 3. Reserved characters (`:`, `.`, `@`) in form or step IDs fail to compile:
//! ```compile_fail
//! use relega_flow::DialogForm;
//! use relega_flow::dialog::NonEmptyText;
//! use serde::{Deserialize, Serialize};
//! #[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
//! #[form(id = "bad:id")]
//! struct BadIdForm {
//!     #[step("a", ask = "a", err = "e")]
//!     a: NonEmptyText,
//! }
//! ```
//!
//! 4. Exceeding Telegram's 64-byte `callback_data` budget fails to compile:
//! ```compile_fail
//! use relega_flow::DialogForm;
//! use relega_flow::dialog::NonEmptyText;
//! use serde::{Deserialize, Serialize};
//! #[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
//! #[form(id = "very_long_dialog_identifier_exceeding_budget")]
//! struct TooLongForm {
//!     #[step("and_a_very_long_window_step_name", ask = "a", err = "e")]
//!     a: NonEmptyText,
//! }
//! ```
//!
//! 5. Forward references in `args(...)` fail to compile:
//! ```compile_fail
//! use relega_flow::DialogForm;
//! use relega_flow::dialog::NonEmptyText;
//! use serde::{Deserialize, Serialize};
//! #[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
//! #[form(id = "fwd")]
//! struct ForwardArgForm {
//!     #[step("city", ask = "ask_city", args(street), err = "e")]
//!     city: NonEmptyText,
//!     #[step("street", ask = "ask_street", err = "e")]
//!     street: NonEmptyText,
//! }
//! ```
//!
//! 6. Typestate blocks `.finish()` when `confirm(...)` is declared without `.summary(...)` / `.on_confirm(...)`:
//! ```compile_fail
//! use relega_flow::DialogForm;
//! use relega_flow::dialog::{DynClient, FormDialogOf, NonEmptyText};
//! use serde::{Deserialize, Serialize};
//! #[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
//! #[form(id = "need_confirm", confirm(step = "confirm", btn = "ok"))]
//! struct NeedConfirm {
//!     #[step("name", ask = "a", err = "e")]
//!     name: NonEmptyText,
//! }
//! fn build() -> FormDialogOf<NeedConfirm, DynClient, (), String> {
//!     NeedConfirm::dialog().finish()
//! }
//! ```
//!
//! 7. Forms without `confirm(...)` do not expose `.on_confirm(...)`:
//! ```compile_fail
//! use relega_flow::DialogForm;
//! use relega_flow::dialog::{DynClient, FormDialogOf, NonEmptyText};
//! use serde::{Deserialize, Serialize};
//! #[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
//! #[form(id = "no_confirm")]
//! struct NoConfirm {
//!     #[step("name", ask = "a", err = "e")]
//!     name: NonEmptyText,
//! }
//! fn build() -> FormDialogOf<NoConfirm, DynClient, (), String> {
//!     NoConfirm::dialog().on_confirm(|_, _| async { Ok(()) }).finish()
//! }
//! ```
//!
//! ## `#[derive(RadioChoice)]`
//!
//! 8. Duplicate wire IDs fail to compile:
//! ```compile_fail
//! use relega_flow::RadioChoice;
//! #[derive(RadioChoice, Clone, Copy, PartialEq, Eq)]
//! enum BadChoice {
//!     #[choice("dup")]
//!     A,
//!     #[choice("dup")]
//!     B,
//! }
//! ```
//!
//! ## Typed `dialog!` v2 (all 5 pillars)
//!
//! 9. Scoped `Nav`: jumping to a foreign `FlowStep` enum fails to compile:
//! ```compile_fail,E0308
//! use relega_flow::{FlowStep, dialog};
//! use relega_flow::dialog::{DynClient, Nav};
//! use serde::{Deserialize, Serialize};
//! #[derive(FlowStep, Clone, Copy, Debug, PartialEq, Eq, Hash)]
//! enum OtherStep {
//!     #[step("other")]
//!     Other,
//! }
//! #[derive(Clone, Default, Serialize, Deserialize)]
//! struct St;
//! dialog! {
//!     fn bad_nav(api: DynClient, err: String) -> St (
//!         id = "bad_nav",
//!         step = enum MyStep,
//!         initial = A,
//!     ) {
//!         window A("a") {
//!             view: |_, ui| { ui.btn_action("Go", bad_nav::AAct::Go); };
//!             on sync go => |_| Nav::goto(OtherStep::Other);
//!         }
//!     }
//! }
//! # fn main() {}
//! ```
//!
//! 10. Scoped `Sub`: referencing an unattached subdialog in `on_sub` fails to compile:
//! ```compile_fail
//! use relega_flow::dialog;
//! use relega_flow::dialog::DynClient;
//! use serde::{Deserialize, Serialize};
//! #[derive(Clone, Default, Serialize, Deserialize)]
//! struct St;
//! dialog! {
//!     fn bad_sub(api: DynClient, err: String) -> St (
//!         id = "bad_sub",
//!         step = enum MyStep,
//!         initial = A,
//!     ) {
//!         window A("a") {
//!             text: "hi";
//!             on_sub sync MissingSub => |_, _| relega_flow::dialog::Nav::stay();
//!         }
//!     }
//! }
//! # fn main() {}
//! ```
//!
//! 11. Typed `Act = Infallible`: calling `ui.btn_action(...)` on a window with no `on` handlers fails:
//! ```compile_fail,E0308
//! use relega_flow::dialog;
//! use relega_flow::dialog::DynClient;
//! use serde::{Deserialize, Serialize};
//! #[derive(Clone, Default, Serialize, Deserialize)]
//! struct St;
//! dialog! {
//!     fn no_act(api: DynClient, err: String) -> St (
//!         id = "no_act",
//!         step = enum MyStep,
//!         initial = A,
//!     ) {
//!         window A("a") {
//!             view: |_, ui| {
//!                 ui.btn_action("Nope", "nope");
//!             };
//!         }
//!     }
//! }
//! # fn main() {}
//! ```
//!
//! 12. `dead_code` catches an `on <action>` handler whose button is never rendered:
//! ```compile_fail
//! #![deny(dead_code)]
//! use relega_flow::dialog;
//! use relega_flow::dialog::{DynClient, Nav};
//! use serde::{Deserialize, Serialize};
//! #[derive(Clone, Default, Serialize, Deserialize)]
//! struct St;
//! dialog! {
//!     fn orphan_act(api: DynClient, err: String) -> St (
//!         id = "orphan_act",
//!         step = enum MyStep,
//!         initial = A,
//!     ) {
//!         window A("a") {
//!             text: "hi";
//!             on sync orphan => |_| Nav::stay();
//!         }
//!     }
//! }
//! fn main() { let _ = orphan_act(); }
//! ```
//!
//! 13. Exhaustiveness: omitting a variant of an existing `FlowStep` enum fails (`E0004`):
//! ```compile_fail,E0004
//! use relega_flow::{FlowStep, dialog};
//! use relega_flow::dialog::DynClient;
//! use serde::{Deserialize, Serialize};
//! #[derive(FlowStep, Clone, Copy, Debug, PartialEq, Eq, Hash)]
//! enum Two {
//!     #[step("a")]
//!     A,
//!     #[step("b")]
//!     B,
//! }
//! #[derive(Clone, Default, Serialize, Deserialize)]
//! struct St;
//! dialog! {
//!     fn missing_step(api: DynClient, err: String) -> St (
//!         id = "missing",
//!         step = Two,
//!         initial = A,
//!     ) {
//!         window A {
//!             text: "only a";
//!         }
//!     }
//! }
//! # fn main() {}
//! ```
//!
//! 14. Compile-time `const` 64-byte nested subdialog budget check (`assert_sub_fits`):
//! ```compile_fail,E0080
//! use relega_flow::{DialogForm, dialog};
//! use relega_flow::dialog::{DynClient, FormDialogOf, NonEmptyText};
//! use serde::{Deserialize, Serialize};
//! #[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
//! #[form(id = "sub_with_a_very_long_id_name")]
//! struct LongSub {
//!     #[step("long_sub_window_step", ask = "a", err = "e")]
//!     field: NonEmptyText,
//! }
//! fn long_sub() -> FormDialogOf<LongSub, DynClient, (), String> {
//!     LongSub::dialog().finish()
//! }
//! #[derive(Clone, Default, Serialize, Deserialize)]
//! struct ParentSt;
//! dialog! {
//!     fn long_parent(api: DynClient, err: String) -> ParentSt (
//!         id = "parent_with_long_id",
//!         step = enum PStep,
//!         initial = Home,
//!         subs = {
//!             LongSub => long_sub(),
//!         },
//!     ) {
//!         window Home("home") {
//!             text: "hi";
//!         }
//!     }
//! }
//! # fn main() {}
//! ```
//!
//! 15. Duplicate widget ID on the same window fails at compile time:
//! ```compile_fail
//! use relega_flow::dialog;
//! use relega_flow::dialog::DynClient;
//! use serde::{Deserialize, Serialize};
//! #[derive(Clone, Default, Serialize, Deserialize)]
//! struct St { a: u8, b: u8 }
//! dialog! {
//!     fn dup_widget(api: DynClient, err: String) -> St (
//!         id = "dup_w",
//!         step = enum WStep,
//!         initial = Home,
//!     ) {
//!         window Home("home") {
//!             text: "hi";
//!             widget counter("same", 1..=5, step = 1, bind = state.a);
//!             widget counter("same", 1..=5, step = 1, bind = state.b);
//!         }
//!     }
//! }
//! # fn main() {}
//! ```
//!
//! 16. `bind = state.<field>` enforces field trait bounds (cannot bind `counter` to `String`):
//! ```compile_fail,E0277
//! use relega_flow::dialog;
//! use relega_flow::dialog::DynClient;
//! use serde::{Deserialize, Serialize};
//! #[derive(Clone, Default, Serialize, Deserialize)]
//! struct St { not_a_number: String }
//! dialog! {
//!     fn bad_bind(api: DynClient, err: String) -> St (
//!         id = "bad_bind",
//!         step = enum BStep,
//!         initial = Home,
//!     ) {
//!         window Home("home") {
//!             text: "hi";
//!             widget counter("n", 1..=5, step = 1, bind = state.not_a_number);
//!         }
//!     }
//! }
//! # fn main() {}
//! ```

pub use relega_macros::{DialogForm, RadioChoice, dialog};

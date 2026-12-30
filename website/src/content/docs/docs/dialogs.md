---
title: "Live-Message Dialogs"
description: "Dialogs are declarative, single-message Telegram UIs compiled directly onto relega-flow (enable relega feature dialog, or relega-flow feature dialog). A dialog keeps one live…"
---

Dialogs are declarative, single-message Telegram UIs compiled directly onto [`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) (enable `relega` feature `dialog`, or `relega-flow` feature `dialog`). A dialog keeps **one live Telegram message** and edits it in place across screens, generates and const-checks every button's 64-byte `callback_data`, fences stale clicks with base36 `@<rev>` tokens, manages 9 reusable keyboard widgets, and persists state + navigation history across restarts.

![Live-message Dialog render loop, @rev callback fencing, and pure view pipeline](/relega/diagrams/d2/11-multistep-dialogs.svg)

Tracing one button tap through the graph: `FlowRegistryPlugin` loads the persisted state and `@rev`, `DialogEngine` rejects stale clicks with a toast before mutating anything, runs the typed action or widget binding to obtain `Nav<Step, Sub>`, executes the optional async `load:` hook, renders a pure `RenderedWindow` (`view:`), edits or swaps the live message via `ShowMode`, and saves `@rev + 1`.

```text
┌────────────────────────────────────┐
│ Table Booking — Preferences        │   One Telegram message, edited
│                                    │   in place on every click or
├────────────────────────────────────┤   text input. Stale buttons
│ [ ● Terrace ] [ ○ Main Hall ]      │   carrying an older @<rev>
│ [ ✓ Birthday cake ] [   Flowers ]  │   are fenced automatically.
│ [ Continue ] [ Back ]              │
└────────────────────────────────────┘
```

## Two declarative ways to build a Dialog

1. **`#[derive(DialogForm)]`** — for linear, multi-step input forms (name → phone → email → confirm) that produce a complete, non-`Option` Rust struct.
2. **`dialog!`** — for branching multi-window UIs with dynamic loaders, managed widgets, media transitions, custom actions, and nested subdialogs.

Both are compiled by zero-dependency macros in [`relega-macros`](https://github.com/bondiano/relega/blob/main/crates/macros/README.md) and verified with `const` assertions at `cargo build` time.

## Linear forms with `#[derive(DialogForm)]`

```rust
use relega_flow::DialogForm;
use serde::{Deserialize, Serialize};

#[derive(DialogForm, Clone, Debug, Serialize, Deserialize)]
#[form(
    id = "register",
    env = RestaurantDeps,
    confirm(step = "confirm", btn = "reg.confirm_btn")
)]
pub struct Registration {
    #[form(init = |ctx| format!("{}:{}", ctx.bot_key, ctx.session_key))]
    pub reg_id: String,
    #[step("name", ask = "reg.ask_name", err = "reg.invalid_name", parse = parse_guest_name)]
    pub name: String,
    #[step("phone", ask = "reg.ask_phone", err = "reg.invalid_phone", parse = parse_phone)]
    pub phone: String,
    #[step("email", ask = "reg.ask_email", err = "reg.invalid_email", parse = parse_email)]
    pub email: String,
}

let dialog = Registration::dialog()
    .summary(|r, t| format!("{}\n{} | {} | {}", t.t("reg.confirm_title"), r.name, r.phone, r.email))
    .on_confirm(commit_registration)
    .on_done(|r, ctx| async move {
        ctx.send_text(ctx.t_args("reg.complete", &[("name", &r.name)])).await?;
        Ok(())
    })
    .finish();
```

- When `confirm(...)` is declared, the generated typestate builder **requires** `.summary(...)` and `.on_confirm(...)` before `.finish()` compiles.
- `args(earlier_field)` interpolates earlier fields into later prompt translations and rejects forward references at compile time.
- `.finish()` is infallible because wire IDs and 64-byte callback headroom (including `@zzz` revision suffixes) are checked in `const` items.

## Interactive screens with `dialog!`

```rust
use relega_flow::dialog;
use relega_flow::dialog::types::{DialogMedia, ShowMode};
use relega_flow::dialog::Nav;

dialog! {
    pub fn booking_dialog(env: RestaurantDeps, api: DynClient, err: RestaurantError) -> BookingState (
        id = "booking",
        spec = Booking,
        step = pub enum BookStep,
        initial = Date,
        ttl = 600s,
        show_mode = ShowMode::EditLive,
        subs = {
            Address => address_subdialog(),
        },
        on_done = notify_booking_confirmed,
    ) {
        prompt Date("date") {
            ask: "booking.ask_date",
            err: "booking.invalid_date",
            parse: |raw| CalendarDate::parse_iso(raw.trim()).map(CalendarDate::to_iso),
            bind: state.date,
            next: Time,
        }

        window Time("time") {
            back;
            text: "booking.ask_time", args(date);
            widget paged_select("slot", page = 6, cols = 2) {
                items: |_| TIME_SLOTS.iter().map(|&s| SelectItem::new(s, s)).collect(),
                bind: state.time_slot,
                next: Guests,
            };
        }

        window Guests("guests") {
            text: "booking.ask_guests";
            buttons: [goto("booking.guests_continue" as "next" => Prefs), back];
            widget counter("n", 1..=12, step = 1, bind = state.guests);
        }

        window Prefs("prefs") {
            back;
            text: "booking.ask_prefs";
            widget radio("zone", bind = state.zone);
            widget multiselect("extras", 0..=3, items = extra_select_items, bind = state.extras, next = Confirm);
        }

        window Photo("photo") {
            back;
            text: "booking.photo_caption";
            media: DialogMedia::photo("bella_vista_hall_photo");
        }

        window Confirm("confirm") {
            view: render_booking_confirm_ui;
            on book => confirm_booking;
            on_sub sync Address => |st, addr| {
                st.delivery_address = Some(format!("{}, {}", addr.city, addr.street));
                Nav::stay()
            };
        }
    }
}
```

### Anatomy of a `dialog!` window

- **`load:` (optional async data loader):** queries external services or databases before rendering; keeps `view:` / `text_fn:` 100% pure.
- **`text:` / `text_fn:` / `view:` (pure renderer):** renders text (`StyledText` or plain string) and typed buttons (`TypedButton`) with zero I/O, making frames directly snapshot-testable.
- **`media:`:** renders photo/media windows; the engine automatically handles **text ↔ media transitions** (re-sending and cleaning up when Telegram cannot edit a text message into a photo in place).
- **`on` handlers:** generate a per-window `<Win>Act` enum (with typed `ActionArg` decoding such as `on sync cat(id: CategoryId)`). Any `on` handler whose action is never rendered triggers Rust's `dead_code` lint.
- **Scoped `Nav<Step, Sub>`:** handlers return `Nav::stay()`, `Nav::goto(Step::...)`, `Nav::back()`, `Nav::start_sub(Sub::...)`, or `Nav::done()`. Transitioning to an undeclared step or unattached subdialog fails to compile.

## Managed keyboard widgets

Dialogs ship 9 widget kinds with isolated persisted `WidgetStore` state:

| Widget | Purpose |
| --- | --- |
| `counter` | Bounded `− / value / +` numeric stepper (`bind = state.guests`) |
| `radio` | Single-choice toggle bound to a `#[derive(RadioChoice)]` enum (`bind = state.zone`) |
| `multiselect` | Multi-choice checkboxes with min/max count (`bind = state.extras`) |
| `select` | Direct single-click item grid |
| `paged_select` | Paginated item grid with automatic `Prev / Page / Next` controls |
| `pager` | Standalone pagination bar for custom views |
| `list_group` | Repeating per-item action rows |
| `calendar` | Interactive month/day date picker (`CalendarDate`) |
| Custom `KeyboardWidget` | Trait for domain-specific reusable widgets |

## `ShowMode`, `@<rev>` fencing, and nested subdialogs

- **`ShowMode`:**
  - `ShowMode::EditLive` — edit the single live message in place on every transition.
  - `ShowMode::ResendOnUserMessage` — delete/clean up and re-send at the bottom of the chat after the user sends a text message so the active screen never scrolls out of sight.
  - `ShowMode::AlwaysResend` — send a fresh message on every step.
- **Mandatory `@<rev>` callback fencing:** every rendered button carries a monotonic base36 revision suffix (`dlg:...@<rev>`). Tapping an old button on an outdated copy of the message returns a localized stale-click toast instead of mutating the current screen.
- **Nested subdialogs:** attach any `Dialog` (including a reusable `#[derive(DialogForm)]` like `Address`) in `subs = { ... }`. The subdialog shares the parent's single live message, inherits `assert_sub_fits::<Sub>(ID)` 64-byte compile-time budget verification, and returns its typed output directly to `on_sub`.
- **In-place locale refresh:** call `relega_flow::dialog::refresh_all(&registry, &ctx)` after `/lang` to re-translate active screens, validation banners, and widget labels without losing user selections.

## Background live updates (`BgManager`)

External events (payment webhooks, background jobs, scheduled timers, or operator actions) often need to refresh or close a user's active live dialog message. Calling HTTP APIs or mutating storage out of band would race with user button taps and break `@<rev>` monotonicity.

[`BgManager`](https://github.com/bondiano/relega/blob/main/crates/flow/src/bg.rs) solves this by routing every proactive dialog operation (`BgDialogCommand`) strictly through the target actor's FIFO mailbox (`BgMailboxTarget`):

- **`BgDialogOp::Refresh`:** re-run the active window's `load:` and renderer and update the live message.
- **`BgDialogOp::PatchState { patch }`:** merge an RFC 7396 JSON patch into the active dialog state and re-render.
- **`BgDialogOp::SwitchWindow { window_wire, patch }`:** jump directly to another declared window and render it.
- **`BgDialogOp::Close { final_text }`:** close the active dialog cleanly with an optional final notification.
- **`BgUpdateMode::EditInPlace` vs `BgUpdateMode::Resend`:** choose whether background updates edit the tracked message silently in place or post a fresh message at the bottom of the chat and clean up the old one—always advancing `@<rev>` atomically.

## Graph export and offline snapshot testing

Every dialog exposes declarative metadata exportable to Graphviz DOT (`to_dot`) and Mermaid (`to_mermaid`), and can be driven offline with [`DialogDriver`](/relega/docs/testing/#3-dialog-testing-and-snapshot-verification) + `insta` snapshots. See [`examples/restaurant`](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md) for a full bilingual booking & menu bot with frame snapshots, Mermaid graph snapshots, and OS crash recovery.

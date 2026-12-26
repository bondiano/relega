# Scenes, Persistent Flows, and Dialogs

[Roadmap](../roadmap.md) · [Telega Parity](parity.md)

[Relega Scenes](../../crates/core/src/scene.rs) · [Conversation](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/docs/conversation.md) · [Flow](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/docs/conversation-flows.md) · [Dialog](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/docs/dialogs.md)

## Sharing a scene between channels

In [registration](../../tests/scenes.rs), `Profile::step` takes text and returns a `Transition`. The Telegram plugin extracts message text and executes `SendMessage`. The [WebSocket example](agents.md#a2) feeds the same rules from a browser and emits a reply on the current connection. Keep sockets, clients and wire formats out of persisted scene data.

The [room library](../../examples/shared/profile.rs) also runs on the [device adapter](../../examples/room/examples/device.rs). At the confirmation prompt send `/visit`, then `yes`. The [domain command](domains.md#dm2) increments the room counter and leaves the pending name intact.

A reconnect can resume the step while its actor is alive. [D2](#d2) adds recovery after that state leaves memory. To check the distinction, submit a name, disconnect before confirming, and repeat once with an intervening process restart.

## Choosing a Mechanism

| Bot Author's Need | Abstraction | After Process Shutdown |
| --- | --- | --- |
| Collect a name, photo, or single answer to a prompt | Typed scene state and short wait [D1](#d1) | In-memory wait is lost. Explicitly persisted session fields restore per [S2](storage.md#s2) |
| Return a day later, edit an earlier answer, resume from another device | `Flow` with history, data, wait kind, and version [D2](#d2) | Step restores from storage. Restarting the app does not replay past effects |
| Edit a single live menu, show a calendar, open an address form | `Dialog` on top of a persistent flow [D4](#d4) | Window, live message ID, child stack, and widget selections are restored |

All three share one principle: processing a single update ends with a decision for the next state, and the actor releases the queue. Disk persistence writes only data and stable identifiers; closures and suspended `Future`s stay outside the storage format.

<a id="d1"></a>

## D1. Scenes and Waiting for the Next Event

**Implemented (`AC-D1.1`–`AC-D1.5` verified in [`crates/core/src/wait.rs`](../../crates/core/src/wait.rs), [`src/wait_choice.rs`](../../src/wait_choice.rs), [`crates/tokio/src/registry.rs`](../../crates/tokio/src/registry.rs), and [`crates/tokio/tests/d1_waits.rs`](../../crates/tokio/tests/d1_waits.rs)) · M2 · prereq [A1](agents.md#a1) and [R1](runtime.md#r1), plus [P1](plugins.md#p1) and [P2](plugins.md#p2) for Telegram routing.** Preserve both ways of using `impl_scene!`: pure `step` for transition rules, and a stage router for async effects and shared middleware. Current syntax is exercised in [registration](../../tests/scenes.rs). Covers `--no-default-features` builds, `map_error` wait-chain preservation, bypassed-command timeout/panic/cancel safety, `edited_message` exclusion, command pass-through past `wait_message()`, and non-blocking `cancel_wait`.

```rust
#[derive(Scene, Default)]
enum Form {
    #[default]
    Idle,
    Name,
    Confirm { name: String },
}

impl_scene! {
    Form on &str => String {
        Idle => { "/start" => Go(Form::Name, "What is your name?".into()) },
        Name => {
            "/cancel" => Go(Form::Idle, "Canceled".into()),
            "" => Stay("Enter a name".into()),
            s if !s.starts_with('/') => Go(
                Form::Confirm { name: s.into() }, format!("Save {s}?")
            ),
        },
        Confirm { name } => {
            "yes" => Go(Form::Idle, format!("Done, {name}")),
        },
    }
}
```

**AC**

1. `derive` creates a compact step key without cloning data; no `Clone` bound on the full session. `Stay` keeps the step, `Go` commits after a successful effect, `Pass` delegates the event onward. Failed or canceled effects do not commit the next step. Commands from other branches stay reachable.
2. Add reusable waits for any event, a single command or command list, text and pattern, message, callback, photo, audio, video, voice, number, email, choice, and custom predicate. Numeric bounds are inclusive on both ends. Choice returns a domain value. Invalid index, wrong kind, or failed filter keeps waiting.
3. Give short `wait` a dedicated miss policy. An optional handler returns a hint; without one, unexpected regular input stays unhandled. Commands, shipping queries, and pre-checkout queries pass through to the router without dropping the wait unless consumed by the wait itself. Preserve the distinction from a normal `Pass` in an open scene.
4. A reply already queued right behind the command is accepted without loss. Concurrent timeout, in-handler cancellation, external cancellation by key, and a reply are resolved by a single owner. A late timer from a previous attempt does not cancel a new one. Once displaced, a short wait does not resurrect.
5. Any future `wait_text().await` form that blocks the same actor from admitting the next event is rejected. Proof: a test with no success-wait timer that sends two messages back-to-back and observes two completed turns.

<a id="d2"></a>

## D2. Persistent Flow

**Implemented (`relega-flow` [`crates/flow`](../../crates/flow/README.md), `#[derive(FlowStep)]` in [`crates/macros/src/lib.rs`](../../crates/macros/src/lib.rs), [`crates/flow/tests/d2_flow.rs`](../../crates/flow/tests/d2_flow.rs), and [`examples/restaurant`](../../examples/restaurant/README.md) SQLite OS child-process crash matrix across Step 4 and Steps 6–7) · M4 · prereq [S1](storage.md#s1), [S2](storage.md#s2), [P1](plugins.md#p1); [S3](storage.md#s3) for verifying booking writes.** First example: restaurant registration and booking confirmation. Move step behavior into typed data. Keep an explicit codec for arbitrary state compatibility. In-memory and non-persistent stores remain useful for short flows and tests. Enforces strict `>` dual deadlines (`ttl_ms` + `wait_timeout_at_ms`), `relega.flow.install.v1` inbox recovery, `KeepWaiting` wait-kind preservation, version-fenced terminal deletes with guaranteed `on_exit` teardown, and `AC-D2.7` stale-timer-vs-newer-wait fencing.

**Sketch.** On-disk step names must be chosen independently of Rust enum variant names.

```rust
let registration = Flow::new("register", Registration::Name)
    .step(RegistrationStage::Name, ask_name)
    .step(RegistrationStage::Phone, ask_phone)
    .step(RegistrationStage::Confirm, confirm)
    .on_complete(notify_guest)
    .on_timeout(expired)
    .build()?;
```

**AC**

1. An instance stores flow name, bot and session key, schema version, step, form data, step-local scratch data, history, call stack, wait kind, attempt token, created/updated timestamps, and expiration. Round-tripping preserves both completed fields and in-progress input. A newer incompatible version is never partially read.
2. Verify initial data, re-waiting on a step, transitioning with data, text prompts, and auto-continuing messages. Re-waiting clears the prior answer. Text does not resume a callback wait, and duplicate deliveries of one reply do not trigger two transitions. Filter, validation, attempt counter, and hint are available.
3. Verify `next`, transition recording history, `reset_to`, `back`, completion with a result, cancel, and exit. History skips conditional branches. Reset clears history, call stack, and step scratch data. Going back on empty history yields a documented result with no index error.
4. With two deadlines as in [Gleam](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/flow/instance.gleam#L379-L390), expiration occurs when `now - created_at > ttl` **or** `now > wait_timeout_at`. Test both deadline orderings, exact equality, +1 ms, and unbounded settings. Activity updates do not extend total TTL. Retain the record past logical expiration so the timeout handler can run.
5. Verify step error handling, cancellation with a user message, and fallback to the global error handler when no local one is set. Completion, cancellation, exit, and expiration delete the active instance before running the terminal hook. Hook failures surface and do not re-activate the form.
6. In the `confirm` step, **before** returning the completion decision, persist the profile, booking, or durable intent under a unique key from [S3](storage.md#s3). `on_complete` may send a notification; single-booking guarantees must not depend on that hook. Test crashes before commit, after commit, after deleting the form, and before sending the reply in the [restaurant scenario](parity.md#restaurant).
7. With [scheduled commands](messaging.md#msg5), race a confirmation against its timeout and restart between the winning commit and the losing delivery. Match the flow instance and wait attempt before acting. A delayed timeout cannot cancel a newer wait. Retrying the winning confirmation with its original command ID returns the recorded outcome without booking twice.

<a id="d3"></a>

## D3. Multiple Flows, Composition, and Navigation

**Implemented ([`crates/flow/src/registry.rs`](../../crates/flow/src/registry.rs), [`compose.rs`](../../crates/flow/src/compose.rs), [`engine.rs`](../../crates/flow/src/engine.rs), and [`crates/flow/tests/d3_multiflow.rs`](../../crates/flow/tests/d3_multiflow.rs)) · M4 · prereq [D2](#d2), [P2](plugins.md#p2), [P6](plugins.md#p6).**

**AC**

1. A flow starts via command, matcher, or explicitly from another handler. Starting an unknown flow name returns an error. Support canceling a specific instance, all instances for a user, and updating an active flow from a background task. Starting with initial data and re-entry have an explicit replacement policy.
2. Two matching waits for the same user resolve in favor of the most recently updated one; ties break deterministically by name. An expired candidate is cleaned up and yields to the next. Separately verify a callback with a configured prefix, a foreign callback, and a button from a finished flow. One update is consumed by at most one flow.
3. Compare both attachment orders for a photo handler and an auto-continue rule. An inactive flow does not intercept photos. When two active rules match, [P2](plugins.md#p2) ordering applies. Attaching a sibling flow does not alter another flow's filter.
4. Binary and multi-way branches, sequential and conditional composition, global and per-step middleware, and flow/step enter and exit hooks produce the expected trace. Waiting does not fire the step-exit hook. Starting a short `wait` inside a persistent step is diagnosed.
5. Verify invoking a subflow with a return value, embedding steps under their own namespace, and mapping parent data. Stop the process on a child step; after recovery, the stack returns the result to the waiting parent exactly once.
6. For fork/join with result collection, match [Telega behavior](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/flow/engine.gleam#L507-L560): branches execute in declared order and the join step continues once all finish. True concurrency would require a separate decision on effect ordering and cancellation. Transition declarations for the [T3](testing.md#t3) graph are validated for target existence and do not alter execution.

<a id="d4"></a>

## D4. Windows and a Single Live Message

**Implemented ([`crates/flow/src/dialog/`](../../crates/flow/src/dialog/mod.rs) behind `feature = "dialog"`, [`crates/flow/tests/d4_dialog.rs`](../../crates/flow/tests/d4_dialog.rs), and [`examples/restaurant`](../../examples/restaurant/README.md)) · M4 · prereq [D2](#d2), [D3](#d3), [P5](plugins.md#p5), [P6](plugins.md#p6).** Separate external data loading (`Window::with_data`), strictly pure `render(&State, &Data, &RenderCtx)`, and Bot API execution (`render_window`) so screens can be snapshot-tested without Telegram. Embeds mandatory base36 `@<rev>` in `dlg:` callbacks for in-place stale protection.

| Event | Action | Message & State AC |
| --- | --- | --- |
| Start or re-render | `start / refresh / restart` | Start persists the real message ID. Refresh reloads external data without resetting the form. Restart resets it explicitly |
| In-place update | `Stay` | Selection and validation error are visible; history does not grow |
| Navigate and return | `Goto / Back` | Opens the target step with values preserved. Back on the first window does not corrupt state |
| Confirm | `Done` | Completion runs once, buttons are removed, and the instance stops accepting input |
| One-off display mode | `Shown` | Action override beats window setting, which beats dialog setting |

**Additional AC**

1. A window accepts text, photo, another message, or location. Buttons support action, argument, URL, WebApp, and inert labels. Parsed arguments reach the handler. Database changes between two renders appear in the second frame. A loader failure does not wipe entered fields.
2. Test `EditLive`, `ResendOnUserMessage`, and `AlwaysResend`. Text → text edits in place. Photo, video, animation, and document support URL and file ID. Media → media edits where Telegram allows. Text ↔ media sends a new message under the Telega profile. Failing to delete the old message does not leave it able to mutate state.
3. "Message is not modified" counts as a successful re-render. "Not found" and "can't be edited" trigger a single replacement send. Other errors preserve the wait without looping sends. `webhook reply` is bypassed for operations requiring a message ID. On replacement failure, record which message remains active.
4. Test wrong user, stale window, stale message, stale revision, and already-closed instance. A stale button belonging to this dialog gets one localized answer without mutation; a foreign prefix passes through. A user toast or alert suppresses the automatic duplicate answer.
5. Two independent dialogs can own distinct messages. Invoking a linked dialog remembers the caller, and returning refreshes it. Closing the second dialog leaves the first message usable. Nested subdialogs follow [D5](#d5).

<a id="d5"></a>

## D5. Widgets and Nested Dialogs

**Implemented ([`crates/flow/src/dialog/widget.rs`](../../crates/flow/src/dialog/widget.rs), [`engine.rs`](../../crates/flow/src/dialog/engine.rs), [`crates/flow/tests/d5_widgets_and_subdialogs.rs`](../../crates/flow/tests/d5_widgets_and_subdialogs.rs), and [`examples/restaurant/tests/restaurant_m4_acceptance.rs`](../../examples/restaurant/tests/restaurant_m4_acceptance.rs)) · M4 · prereq [D4](#d4).** Verified against the [booking flow](parity.md#restaurant): the time screen displays 12 slots in pages of six, preferences use radio and multiselect, the reusable address form runs as an embedded subdialog (including real OS child-process crash recovery in Step 4), and `booking_dialog_graph` probes the full dialog state graph.

**AC**

1. Support pager, select, radio, multiselect (with min, max, and confirm), paged select, group list, counter, and calendar. Test empty lists, partial final pages, removed items, repeated selection, counter out-of-bounds, leap-year dates, and forged day payloads. Impossible actions do not mutate data.
2. Initial values, reads, resets, and restoring selections are scoped by widget key within the window namespace. Two instances with identical names do not share state. Re-entering a child form does not revive a leftover selection.
3. Build-time validation rejects duplicates, unknown initial windows, unreachable targets, `:` in IDs, and `.` in window or dialog names. Static button prefixes are checked with the full nesting path. Dynamic arguments are checked at render time; exceeding 64 bytes returns an error naming the window and button.
4. Two nesting levels share the parent's single live message, storage, and expiration. `Done` delivers a typed result to the matching `(window, child dialog)` handler. `Back` on the first page cancels only the top level without invoking the result handler. Direct jumps into another window namespace are forbidden.
5. Recovery at the second nesting level, chaining another form from a result handler, switching language, and returning without a registered handler are verified through [T3](testing.md#t3). Returning from a child form with a user toast suppresses the duplicate answer in [P6](plugins.md#p6). System labels, stale-button replies, and selection confirmations are localized too.

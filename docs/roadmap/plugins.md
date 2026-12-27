# Plugins, Events, and Replies

[Roadmap](../roadmap.md) · [Parity with Telega](parity.md)

[Working admin feature](../../examples/admin_feature/admin.rs) · [Migrating from Telega](../migration-from-telega.md) · [Static composition model](../decisions/accepted/architecture/static-bot.md) · [Telega router](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/router.gleam)

The [agent core](agents.md#a1) takes an application event `M` as the last type parameter of `Bot`, `Program`, `Plugin`, and `Context`. The plugin receives a borrowed event in `ctx.update`. Keep the three-parameter Telegram API and its `Update` default. A [web plugin](agents.md#a2) can convert its event to a scene input and perform the resulting effect without a generated message.

For Telegram, `Router::new()` and `impl_scene! { Form { ... } }` infer `Update`. For an application event use `Router::for_event()` or `impl_scene! { Form on Input { ... } }`. `#[derive(Scene)]` populates `Scene::NAME` from `#[scene(name = "...")]` (defaulting to the enum name); `impl_scene!` applies that group name automatically, adds each stage segment to `RouteMatch` (for example `admin_media/ConfirmClear`), accepts an inline override via `impl_scene! { Form as "custom" { ... } }`, supports stage-independent `_ => { ... }` rules sharing the group's `Grant`, and supports fallible `on_result` arms via `matcher => ok_fn else err_handler` or `matcher => { Ok => ok_handler, Err => err_handler }`. To use the router, implement [`Routable`](../../crates/core/src/router.rs) to select the data that matchers inspect. Returning `None` skips this router and passes the event to the next plugin, as the [counter expiration test](../../crates/core/tests/agents.rs) demonstrates. A plugin that handles the event directly can omit this trait. Telegram-specific extractors such as `photo` remain in the Telegram build.

A plugin can call a service immediately. If a later call fails, keeping the previous actor state cannot undo the first call. For a retryable business operation, route a stable command to the [domain owner](domains.md#dm1) and keep live handles such as reply queues out of its data. The proposed [durable turn](../decisions/proposed/architecture/durable-turns.md#commit) records the decision and outgoing work together. Existing handlers keep their current execution order.

The Telegram track is validated on one extensible [`admin_feature`](../../examples/admin_feature/admin.rs) (`M2`, verified in [`tests/dsl/conversation.rs`](../../tests/dsl/conversation.rs)). Deletion confirmation uses typed inline buttons via `CallbackCodec`, `/cancel` stays reachable after media permissions are revoked, and middleware runs across the whole protected group.

**Implemented M2 structure** (representative shape of [`examples/admin_feature/admin.rs`](../../examples/admin_feature/admin.rs)):

```rust
fn admin_feature() -> impl Plugin<Media, Failure, Services> {
    impl_scene! {
        Media {
            Idle => {
                command("media") => start_upload,
                exact("Remove all") => ask_clear,
            },
            Upload => { album => save_album, photo => save_photo },
            ConfirmClear => { callback(ConfirmClear::decode) => confirm_clear },
        }
    }
    .layer(typing)
    .authorize(media_access, no_rights)
    .on(command("cancel"), cancel)
    .layer(audit)
    .run_if(is_admin)
    .run_if(private)
    .on(callback_prefix("clear:"), stale_clear)
}
```

The final branch matches only its own prefix when a click reaches it. It sits outside the protected group, can only dismiss the loading indicator with a neutral notification, and receives no `Grant`. This handles clicks after the scene has returned to `Idle`, a new upload has started, or the user's role has changed. For an active confirmation, owner, message ID, expiration, and revision are checked first, followed by collection permissions.

| Input | What the user sees | What must remain true |
| --- | --- | --- |
| Text in a group or from a non-admin | Next plugin may reply | No access check, no group audit, no typing indicator |
| Admin missing the required permission | Single denial | No handler call, no typing indicator, next plugin not called |
| `/media Summer` and photos | Prompt, then confirmation | Album belongs to its author. Permissions and collection ID are re-checked before write |
| `/cancel` after media permission is revoked | "Cancelled" | Admin guard still applies. Collection edit permission is not required |
| Click on a stale button | Short notification | Zero clears. The newer request stays active |
| Permission service failure | Error handler receives `Failure` | Access denied, error audited, state unchanged |

<a id="p1"></a>

## P1. All update kinds and reply target

**Implemented · M1b · requires [C4](client.md#c4).** [`UpdateKind` and `Update::event()`](../../crates/types/src/generated/update_info.rs), [session key selection](../../crates/core/src/session.rs), [normalized targets](../../crates/types/src/target.rs) (`ChatTarget`, `MessageBinding`, `EditTarget`, `CallbackTarget`, `ReplyTarget`), and the Telegram-only [`UpdateView`](../../crates/core/src/update.rs) (separating `Initiator`, `SessionKey`, and `ReplyTarget`, with UTF-16 `parse_command` and separate `caption` matching) are wired into [`relega-client`](../../crates/client/src/lib.rs) and the facade. Verified across all 29 update variants in [P1 integration tests](../../tests/p1_updates.rs), [session key tests](../../crates/tokio/tests/session_keys.rs), [local HTTP polling](../../crates/tokio/tests/poll_http.rs), and [R4 webhooks](../../crates/axum/tests/r4_webhook.rs).

**AC**

1. Each of the 29 fields in the [matrix](parity.md#updates) has a JSON fixture, recognized variant, extracted payload check, and valid reply target check. A synthetic 30th field forces explicit handling on regeneration. Unknown kinds from the wire go to `Unknown` carrying the raw object. For the [C1](client.md#c1) cases, an empty event errors out while an unknown event preserves `future_event.x = 7`. Two known event fields produce an ambiguity error. An extra field inside a known event object does not break decoding. Verified on both polling (`R2`) and webhook ingress (`R4`).
2. For messages, author precedence is `sender_chat → from → chat`. For callbacks, the author is the user who clicked. Both accessible and inaccessible messages yield a chat. A chatless event may have a user key, but that key does not become permission to send a message to a private chat. An anonymous poll has no shared synthetic user across bots.
3. A regular reply thread in a group does not set `message_thread_id`. Forum topics, direct-messages topics, and business connections propagate whenever the method accepts the corresponding parameter. Verify sending from a message, a callback, and a background job. When a target is required and unknown, zero network calls are made.
4. Commands are recognized via `bot_command` at offset 0, even after another entity. Cover case sensitivity, `@other_bot`, tabs, newlines, arguments with emoji, and invalid UTF-16 boundaries. Captions and their entities are preserved separately from text. Raw `Update` remains accessible to low-level plugins.
5. For a single bot button, reproduce both [Telegram 10.5 modes](https://core.telegram.org/bots/api-changelog#november-22-2026). When only `inline_message_id` is present, editing and callback answering are available; a `sendMessage` chat is not inferred from the author's ID. If confirmation is bound to a specific chat and message, missing that binding rejects the action. Verified with permissions and real buttons in [P6](#p6).

<a id="p2"></a>

## P2. Router as a regular plugin

**Implemented ([`crates/core/src/router.rs`](../../crates/core/src/router.rs), [`crates/core/src/router/message.rs`](../../crates/core/src/router/message.rs), [`src/command_args.rs`](../../src/command_args.rs), [`docs/migration-from-telega.md`](../migration-from-telega.md), [`tests/p2_p3_routing_middleware.rs`](../../tests/p2_p3_routing_middleware.rs), and [`tests/compile_fail.rs`](../../tests/compile_fail.rs)) · M2 · requires [P1](#p1).** Keeps `.plugin`, tuples, `.mount`, `.on`, `.on_named`, `.on_result`, `.scope`, `.named`, and `.run_if`. Verifies the porting of `compose / merge / append / branch / scope` by combined outcome and execution order, declaration-order semantics, combinators, typed `FromStr` command arguments, and named-group `RouteMatch` diagnostics surfacing the selected leaf and handler name.

**AC**

1. In Relega, rules run **in declaration order** and the first matching rule wins. In [Telega's implementation](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/router.gleam#L2047-L2065), some routes run in reverse order and text/callback routes carry special precedence. Port the "broad text before exact match" conflict in both orders. In the migration guide, show moving broad rules into an explicit fallback.
2. When a group guard passes and no route matches, the next group receives the original session. `Pass`, `Handled`, `Set`, and `Err` are each tested across two nested groups. A rejection that sends a reply is terminal. Jumping to a named branch from Telega's design is expressed by calling a typed rejection handler directly.
3. Support command aliases, exact match, prefix, suffix, substring, regex, and custom matchers. Combine conditions with short-circuiting AND, OR, and NOT. Individually test chat and user allowlists, chat type, topic, reply, forward and auto-forward, spoiler, `via_bot`, media, text and caption entities, and callback prefix.
4. Handlers receive only the parameters they declare in their signature. Adding a service to another module does not alter handler code. Wrong event, session, or error types fail to compile at registration. Two differently typed handlers compose without `Box<dyn Plugin>` and without manually spelling chain types. See [T1](testing.md#t1). Also compile an application event and Telegram event in one dependency graph. Accidentally registering a plugin for the wrong event type must fail.
5. Adopt typed command arguments from [telers](https://docs.rs/crate/telers/1.0.0-beta.13/source/src/command.rs). For the first example, a single `FromStr` argument extractor suffices. `/limit 5` passes the number to the handler; `/limit`, `/limit abc`, and an extra argument reply with usage guidance without mutating the session. `/limit@other_bot 5` passes through. The extractor uses entity parsing from [P1](#p1).

<a id="p3"></a>

## P3. Shared middleware, per-update data, and permissions

**Implemented ([`crates/core/src/middleware.rs`](../../crates/core/src/middleware.rs), [`crates/core/src/roles.rs`](../../crates/core/src/roles.rs), [`crates/core/src/rate_limit.rs`](../../crates/core/src/rate_limit.rs), [`crates/tokio/src/registry.rs`](../../crates/tokio/src/registry.rs), [`crates/tokio/src/roles.rs`](../../crates/tokio/src/roles.rs), [`crates/tokio/src/timeout.rs`](../../crates/tokio/src/timeout.rs), [`tests/p2_p3_routing_middleware.rs`](../../tests/p2_p3_routing_middleware.rs), [`crates/tokio/tests/p3_p4_p7_runtime.rs`](../../crates/tokio/tests/p3_p4_p7_runtime.rs), and [`tests/compile_fail.rs`](../../tests/compile_fail.rs)) · M2 · requires [P2](#p2); [R1](runtime.md#r1) for early rejection.** Separates services (`Provides<T>`), sessions (`State<S>`), and per-update facts (`TurnScope` / `!Sync` `Grant<T>`), with pre-actor `Registry::early_filter`, panic recovery (`catch_panic`), timeouts, rate limiting, and cached/fresh `getChatMember` role checks.

**AC**

1. Before spawning an actor or loading a session, early filters receive the update and dependencies. `Stop` prevents all subsequent calls. Two writes to the same typed key keep the last one. After completion, cancellation, or error, neither the next update nor a sibling task sees previous values.
2. Verify execution order: `audit.enter → permissions → typing.start → handler → typing.stop → audit.leave`. If no route matches, the layer does not run. On error, panic, or deadline, the indicator and slot are released. `Next` is called at most once. Support logging, filtering, error handling, per-sender rate limiting, and timeouts.
3. Missing `Provides<T>` or omitting `.authorize` before a handler requiring `Grant<T>` produces a local compile error. `Grant` cannot be stored in the session. After switching collections, checking an old grant refuses the action.
4. Roles from `getChatMember` support checks and group guards. Owner implies admin; the reverse is false. Cache is keyed by bot, chat, and user. TTL 0 disables caching. Telegram errors are never cached as roles and never grant access. Irreversible actions can request a fresh check.

<a id="p4"></a>

## P4. Command metadata and update subscription

**Implemented ([`crates/core/src/metadata.rs`](../../crates/core/src/metadata.rs), [`crates/tokio/src/commands.rs`](../../crates/tokio/src/commands.rs), [`crates/tokio/src/polling.rs`](../../crates/tokio/src/polling.rs), [`crates/tokio/src/webhook.rs`](../../crates/tokio/src/webhook.rs), [`crates/i18n/tests/e3_i18n.rs`](../../crates/i18n/tests/e3_i18n.rs), and [`crates/tokio/tests/p3_p4_p7_runtime.rs`](../../crates/tokio/tests/p3_p4_p7_runtime.rs)) · M2 · requires [P2](#p2), [R2](runtime.md#r2).** Metadata is collected at plugin-assembly time with zero per-message registry traversal; supports opt-in startup `setMyCommands` (2 locales × 2 scopes with `relega-i18n`, surfacing errors before `on_start`) and static `allowed_updates` narrowing, override, and opaque restart reset on both Polling and `R4` Webhooks.

**AC**

1. Auto-publishing is opt-in. Described commands from nested modules are normalized, sorted, and deduplicated with first-description precedence. Missing commands are not fabricated by translation. An empty menu does not delete an existing one without an explicit request.
2. An example with two locales and two command scopes tests all pairs, exclusions, and fallback translations. `setMyCommands` failure surfaces at startup before `on_start`. Localization via [E3](ecosystem.md#e3) plugs into the same interface.
3. When the set is statically known, `allowed_updates` unions child requirements, `callback_query`, and extra kinds. Empty branches have no effect. An opaque custom matcher, fallback, filtered, or unknown matcher in any branch disables automatic narrowing; extra fields do not re-enable it. At M2, verify the computed set, actual polling JSON, explicit override list, and re-running after a previously narrow subscription. Repeat via [R4](runtime.md#r4) at M3.

<a id="p5"></a>

## P5. Replies, formatting, and streaming text

**Implemented ([`crates/core/src/format.rs`](../../crates/core/src/format.rs), [`crates/client/src/reply.rs`](../../crates/client/src/reply.rs), [`crates/client/src/stream.rs`](../../crates/client/src/stream.rs), [`tests/p5_p6_replies_and_keyboards.rs`](../../tests/p5_p6_replies_and_keyboards.rs), and [`crates/sqlite/tests/p5_logged_effects.rs`](../../crates/sqlite/tests/p5_logged_effects.rs) for `AC-P5.5`) · M2 · requires [C1](client.md#c1), [P1](#p1).** Low-level `Execute<R>` returns the Telegram response. Regular handlers need concise replies with automatic targeting. Sketch of building a message without manual offsets:

```rust
let body = RichText::new()
    .bold("Done")
    .text(" 🌊 ")
    .link("Open", url);
chat.reply(body).await?;
```

**AC**

1. Provide distinct operations for reply, quote, forward, and editing text or markup. Quoting without a source message degrades to a regular send when the target is known. Calling without `.await` does not send a draft. Cover text, keyboards, dice, polls, stickers, photos, raw bytes, file URLs, and albums. At M5, apply the same checks to invoices and paid media in [E2](ecosystem.md#e2).
2. For one document, snapshot HTML, Markdown, MarkdownV2, and plain text with `MessageEntity`. Cover bold, italic, underline, strike, spoiler, code, pre with language, link, mention, custom emoji, line breaks, quotes, and untrusted user input. Code and URL escaping differ. `🌊` has UTF-16 length 2. Empty spans emit no entity. `parse_mode` and `entities` are never sent together.
3. Long text splits at the last newline, then whitespace, then a valid boundary. Tests at 4095, 4096, and 4097 UTF-16 code units and an emoji at the split boundary reconstruct the original text losslessly. For formatted chunks, entity ranges are recalculated or a clear error is returned before sending.
4. Streaming creates a message or edits a given one, throttles edit rate, and rolls over to a new message on overflow. No leftover cursor and no empty trailing chunk. An empty stream sends zero requests. Transient failures allow continuation; initial and final failures surface to the caller. Cancellation stops the timer.
5. For [logged effects](../decisions/proposed/architecture/durable-turns.md#effects), simulate a successful send followed by a lost response. Preserve the committed transition and surface `Unknown` when the send cannot safely be retried. Recovering a snapshot must never replay a live plugin to reconstruct its reply.

<a id="p6"></a>

## P6. Keyboards and typed callbacks

**Implemented ([`crates/core/src/keyboard.rs`](../../crates/core/src/keyboard.rs), [`crates/core/src/scope.rs`](../../crates/core/src/scope.rs), [`crates/testing/src/conversation.rs`](../../crates/testing/src/conversation.rs), [`tests/p5_p6_replies_and_keyboards.rs`](../../tests/p5_p6_replies_and_keyboards.rs), and [`tests/dsl/conversation.rs`](../../tests/dsl/conversation.rs) for `AC-P6.5` button confirmation) · M2 · requires [P1](#p1), [P3](#p3), [C1](client.md#c1).** Passing prebuilt inline markup and DSL assertions already exist. Adds row/grid builders, validated 64-byte button payload codecs, single per-update callback answer suppression, ephemeral replies, and `click("label")` disambiguation.

**AC**

1. Reply keyboards support single buttons, rows, grids, hiding, one-time and persistent display, resize, selective display, placeholder, force reply, and answer matching. Button kinds cover contact, location, poll, users, chat, and WebApp. Inline keyboards cover callback, URL, WebApp, switch inline query in current or other chat, copy text, and disabled actions. Grid width 0 returns an error.
2. The codec supports namespaces, separators, `String / int / bool`, and custom types. Verify unambiguous round trips and 0, 1, 64, and 65 **bytes** after encoding with Cyrillic characters. Buttons with foreign prefixes pass through. Invalid payloads under the handler's own prefix do not trigger the action. Special characters cannot alter filter semantics.
3. `toast`, `alert`, silent answer, and auto-answer share a single per-update flag. A manual answer suppresses the automatic one. Stale message ID, owner, revision, or expiration produces one answer and zero mutations. Repeat a click after a successful clear in `Idle` and again during a new `Upload`: verify exactly one clear across all three attempts, one notification per stale click, and the new upload untouched. At M4, verify return from a [sub-dialog](dialogs.md#d5). Editing buttons does not require resending text.
4. Verify ephemeral replies for explicit recipients and callbacks, including photos. Permissions are checked server-side on every confirmation. A decoded button payload alone grants no authority.
5. Run the confirmation from the [admin test](../../tests/dsl/conversation.rs) using label-based clicks from [T1](testing.md#click). In separate runs, switch user, revoke permission after showing the button, and replay an old click after starting a new upload. Verify both sessions' state, clear count, and exact `answerCallbackQuery` for each click.

<a id="p7"></a>

## P7. Albums and chat actions

**Implemented ([`crates/core/src/album.rs`](../../crates/core/src/album.rs), [`crates/client/src/chat_action.rs`](../../crates/client/src/chat_action.rs), [`crates/tokio/src/chat_action.rs`](../../crates/tokio/src/chat_action.rs), [`crates/tokio/src/registry.rs`](../../crates/tokio/src/registry.rs), [`crates/tokio/tests/p3_p4_p7_runtime.rs`](../../crates/tokio/tests/p3_p4_p7_runtime.rs), and [`crates/sqlite/tests/p7_logged_albums.rs`](../../crates/sqlite/tests/p7_logged_albums.rs)) · M2 · requires [C3](client.md#c3), [P1](#p1), [R1](runtime.md#r1).** Outbound albums validate bounds and composition before reading files; opt-in inbound album assembly runs inside per-key actors (with cross-chat/sender isolation, sliding windows, `D1` wait bypass, shutdown policies, and `S7` SQLite restart recovery); `ChatActionGuard` / `typing_layer` fires immediately, repeats every 4 s, stops on every exit path, and preserves forum topic and business targeting.

**AC**

1. Outbound albums accept 2–10 items. Photos and videos may mix; documents and audio form homogeneous groups. Remaining combinations follow the pinned `sendMediaGroup` schema. Invalid composition, 1 item, or 11 items are rejected before reading files. Order and captions are preserved.
2. Inbound album assembly is opt-in. Parts sharing a `media_group_id` across different chats never mix. A new part extends the window; an expired timer does not flush a refreshed album. Late fragments, group switches, buffer limits, and shutdown are tested. During single-item wait [D1](dialogs.md#d1), photos arrive individually.
3. Define the part-acknowledgment point and annotation provenance. An in-memory buffer may be lost on crash. Supporting albums in [logged mode](storage.md#s7) requires separately verifying group recovery before completing incoming events. Permissions for the assembled action are re-checked. The first sender's data never carries over to another sender's fragments.
4. `typing` or upload actions fire immediately and repeat at a configurable interval (4 s in the Telega profile). The timer stops on success, error, cancellation, timeout, and owner exit. Topic targeting is preserved.

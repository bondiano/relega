# Telegram Features & Add-on Crates

[Roadmap](../roadmap.md) · [Telega Parity](parity.md)

[Telega User Examples](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples) · [New Types & Methods in 10.4](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/docs/bot-api-10.4.md)

All methods are available independently of high-level helpers via [C4](client.md#c4). A separate module is justified when it eliminates boilerplate or prevents a specific bug. Localization, Mini App verification, and transport attach independently of one another. The [standalone web chat](agents.md#a2) uses a browser and WebSocket directly. The Mini App checks in [E4](#e4) apply only to Telegram launch data.

The standalone [Discord adapter](agents.md#a5) has a separate acceptance scenario (verified offline; pending opt-in live token smoke check). It shares the registration scene and actor registry. Its own adapter selects guild, channel, and user keys and handles replies to messages and interactions. Discord support is independent of Telegram parity.

<a id="e1"></a>

## E1. Deep Links and Inline Mode

**Implemented ([`crates/core/src/deep_link.rs`](../../crates/core/src/deep_link.rs), [`crates/client/src/inline.rs`](../../crates/client/src/inline.rs), [`src/deep_link_api.rs`](../../src/deep_link_api.rs), and [`examples/store/tests/store_e1_e2.rs`](../../examples/store/tests/store_e1_e2.rs)) · M5 · prereq [P1](plugins.md#p1), [P4](plugins.md#p4), [C1](client.md#c1).** Supports `start`/`startgroup`/`startapp` deep links (explicit username and `getMe`/`GetMeCache`), base64url payloads, ordered `InlineResults` builders, `InlinePage` pagination, and `chosen_inline_result`.

```rust
let link = DeepLink::start(bot_name, ProductId(42).encode()?)?;
let page = InlinePage::from_offset(items, &query.offset, 10)?;
api.execute(page.answer(query.id).personal(true)).await?;
```

**AC**

1. Support `start`, `startgroup`, and `startapp`, with an explicit bot username or one fetched from `getMe`. For the [Telega profile](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/src/telega/deep_link.gleam), test the allowed alphabet and lengths 0, 1, 64, and 65. For encoded payloads, test 48 and 49 raw bytes, Unicode, corrupted input, and extraction from a bot-addressed command. A valid ID from a deep link grants no permissions by itself.
2. Support ordered builders for article with description, photo with caption, video, document, map location, and arbitrary typed results. Separately verify personal responses, cache time, button, and `chosen_inline_result`. No fabricated `chat_id` appears in the request.
3. For 21 results with page size 10, pages return 10, 10, and 1, with no next offset on the final page. For exactly 20 items, no extra fetch occurs. Handle empty string, garbage, negative values, out-of-bounds offsets, and invalid page sizes. A single response never exceeds the [inline result limit](https://core.telegram.org/bots/api#answerinlinequery).

<a id="e2"></a>

## E2. Payments, Stars, and Paid Media

**Implemented ([`crates/client/src/payments.rs`](../../crates/client/src/payments.rs), [`examples/store`](../../examples/store/README.md), and [`examples/store/tests/store_e1_e2.rs`](../../examples/store/tests/store_e1_e2.rs)) · M5 · prereq [P1](plugins.md#p1), [P3](plugins.md#p3), [D1](dialogs.md#d1), [S3](storage.md#s3).** Ports [shop 10](https://github.com/bondiano/telega-gleam/tree/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/examples/10-inline-and-payments) with XTR/fiat invoices, pre-send shipping/pre-checkout validation, `C6`-prioritized 10-second `pre_checkout_query` routing during active `wait_successful_payment` waits, `S7` SQLite durable idempotent fulfillment + `EffectStatus::Unknown` outbox isolation across restarts, Stars balance/history/idempotent refunds/subscriptions, and paid media. Per the [Telegram Stars contract](https://core.telegram.org/bots/payments-stars), approving pre-checkout does not yet authorize fulfilling the item.

| Stage | AC |
| --- | --- |
| Invoice | XTR takes a single price with no provider token. Standard invoices support a list of prices in minor units, photo, tips, contact fields, provider data, shipping, start parameter, and keyboard. Sending an invoice and creating an invoice link return distinct types |
| Shipping | Queries receive priced options or a rejection with a reason. Invalid combinations of ok and error reason are rejected before sending |
| `pre_checkout_query` | Verify order, buyer, amount, currency, and availability. Positive and negative responses are mutually exclusive. Under a fake clock, the query routes to the right handler during a payment wait and finishes within the [10-second window](https://core.telegram.org/bots/api#answerprecheckoutquery). Run with the [C6](client.md#c6) interactive and bulk rules, then saturate the bulk tier and check the same deadline |
| `successful_payment` | A foreign order, mismatched payload, or wrong amount does not close the wait. Two deliveries of the same charge ID trigger one domain fulfillment. Test restart after recording the receipt and before sending the notification |
| Post-payment | Verify balance, history, Stars refund, and subscription operations. On a repeated refund request, the app sees the current operation status. Separately verify `sendPaidMedia` and the `purchased_paid_media` event, including payload binding |

Keep the API log and test database for success, rejection, duplicate delivery, expiration and restart. Deliver the same charge under two update IDs. The order must show one fulfillment. In the [durable turn proposal](../decisions/proposed/architecture/durable-turns.md#commit), commit the fulfillment and notification intent together. Drop the notification response and verify that only the [effect](../decisions/proposed/architecture/durable-turns.md#effects) becomes `Unknown`. Replaying the charge must leave the order paid.

<a id="e3"></a>

## E3. Localization

**Implemented ([`crates/i18n`](../../crates/i18n/README.md), [`crates/i18n/tests/e3_i18n.rs`](../../crates/i18n/tests/e3_i18n.rs), and [`examples/restaurant/locales/`](../../examples/restaurant/locales/en.toml)) · M4 · prereq [P3](plugins.md#p3); [P4](plugins.md#p4) for menus.** The counterpart to [`telega_i18n`](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/telega_i18n/src/telega_i18n.gleam) has zero Telegram dependencies by default (optional `feature = "telegram"` adds `user_language_code`, `resolve_telegram_locale`, and ISO 639-1-filtered `build_set_my_commands`), loading catalogs atomically from memory, JSON, TOML, or directories (with symlink containment checks) and resolving BCP-47 locales, East Slavic/English plurals, and `TurnScope` identically across Telegram and web channels.

**AC**

1. Load the same dictionary from memory, JSON, TOML, and a directory of files. Test nested keys, interpolation, empty translations, corrupted files, and name collisions. Load errors report the file path and key.
2. Explicit user selection overrides `language_code` and the default locale. Lookup walks exact locale, base language, configured fallbacks, default locale, and finally the key itself. Tests cover `en-US → en`, missing keys, fallback cycles, and zero leakage between two updates.
3. For `ru`, `uk`, and `be`, test 1, 2, 5, 11, 21, 22, and 25. For other languages, verify the baseline English rule and the `other` fallback form. Full CLDR plural rules are outside this parity scope.
4. Switch language on an open restaurant screen. Command description, copy, errors, buttons, widget labels, and stale-button replies all update. Stable action IDs remain unchanged in the DB. The current selection and entered date are preserved.
5. Feed the same language choice to a Telegram plugin and a web plugin. Render the same prompt from the shared catalog, then change the locale in one session and verify the other remains unchanged. Keep Telegram formatting and browser escaping in their respective adapters.

<a id="e4"></a>

## E4. Mini Apps and Trusted Data

**Implemented ([`crates/webapp`](../../crates/webapp/README.md), [`crates/webapp/tests/e4_webapp.rs`](../../crates/webapp/tests/e4_webapp.rs), and [`tests/compile_fail.rs`](../../tests/compile_fail.rs)) · M5 · prereq [C1](client.md#c1), [P1](plugins.md#p1).** Enforces a compile-time `InitData` vs `VerifiedInitData` trust boundary with `BotSecretVerifier` (HMAC-SHA256) and `ThirdPartyVerifier` (Ed25519 production/test keys), frozen-clock freshness checks, secret/raw-payload redaction in errors and traces, `answer_web_app_query`, and `web_app_data` matching. Reference package: [`telega_webapp`](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/telega_webapp/src/telega_webapp.gleam).

**Trust boundary sketch**

```rust
let input = InitData::parse(raw)?;
let verified = verifier.verify(input, clock.now(), max_age)?;
open_account(verified.user()?).await?;
```

**AC**

1. User, chat, auth date, query ID, and optional fields decode into typed structs. Plain parsing does not yield a verified type; passing unverified input to a protected handler fails a compile-fail test.
2. Verify both official bot-secret mode and third-party verification for a given bot ID and environment. Include positive vectors and negative cases for wrong secret, tampered field, missing signature, wrong bot, and mixing test vs. production environments.
3. Under a frozen clock, test the exact age boundary, expired payloads, and unacceptably future timestamps. Secrets and raw `initData` never appear in errors or traces. `answerWebAppQuery` returns `SentWebAppMessage`. Separately parse the `web_app_data` event on regular messages.

<a id="e5"></a>

## E5. Reactions, Specialized Events, and Bot API 10.4

**Implemented ([`crates/core/src/reactions.rs`](../../crates/core/src/reactions.rs), [`crates/client/src/reactions.rs`](../../crates/client/src/reactions.rs), [`crates/core/src/router/message.rs`](../../crates/core/src/router/message.rs), [`tests/e5_reactions_and_104.rs`](../../tests/e5_reactions_and_104.rs), [`crates/types/README.md`](../../crates/types/README.md), and [`crates/client/README.md`](../../crates/client/README.md)) · M5 · prereq [P1](plugins.md#p1), [P4](plugins.md#p4), methods from [C4](client.md#c4).** Telegram HTML widgets travel over the wire protocol; dialog window widgets in [D5](dialogs.md#d5) have a separate lifecycle and test suite.

**AC**

1. Emoji, custom emoji, and paid reactions are distinct types. Support setting supported reactions, multiple values, big animation, and clearing. Verify added and removed sets, count deltas, totals, popular-reaction sorting, acting on behalf of a chat, and filters for specific emoji. Do not send an unsupported reaction type just because it is valid on input.
2. Provide typed handling paths for polls, chat membership, join requests, boosts, business events, guest messages, managed bots, subscriptions, and generation stop events. Verify handler selection and target methods where applicable. Empty events never masquerade as text.
3. Port the [10.4 test suite](https://github.com/bondiano/telega-gleam/blob/f29d114c5b920cd7b3ed7956d08f490f8b7fb3b7/test/bot_api_104_test.gleam) for `sendWidget`, `sendSharedWidget`, `answerWidgetQuery`, `editMessageWidgetData`, `editSharedWidgetData`, `getChatShareThemeBackdrops`, `getUniqueGift`, and `deleteBusinessAccountGift`. For both query types, verify present and absent chats, auto-subscription, and parsing data, sign-data, and sent-transaction variants. Unknown tags return a diagnosable error.
4. Preserve untagged inline variants, rich quotes, TON addresses, new wallet and chat-theme fields, and verification description markup. Long string-encoded amounts and NFT indices keep exact precision. Having a type in the pinned schema does not imply a given bot has access to that feature; docs separate offline shape checks from real delivery checks.

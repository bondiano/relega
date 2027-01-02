# Omni-Channel Relega Example (`relega-omnichannel-example`)

Demonstrates writing **one** bilingual (RU/EN) `SupportDesk` bot with `#[derive(OmniCommands)]`, `#[derive(OmniForm)]`, `omni_dialog!`, `OmniBot`, and `relega-i18n`, then running it simultaneously on:

- **Web** (embedded single-page chat UI + live WebSocket + HTTP JSON over Axum — runs immediately with zero tokens)
- **Telegram** (Long Polling, localized `setMyCommands`, edit-in-place inline keyboards, automatic 3-step `CreateTicketForm` with inline priority buttons, Skip, Cancel, and silent notification overrides)
- **Discord** (Gateway with zero privileged intents by default, localized `sync_commands`, Components V2 containers with priority accent colors, Modals V2 `TextInput` + `StringSelect`, `UPDATE_MESSAGE` edit-in-place, and ephemeral replies)

All three channels share a single SQLite database (`relega-sqlite`), per-key turn serialization, atomic `/link <code>` cross-channel handoff, `/lang [en|ru]` switching, and real-time WebSocket screen sync whenever Telegram, Discord, or another browser tab updates the same linked account.

## Run locally

Web UI works immediately without external tokens:

```bash
cargo run --locked -p relega-omnichannel-example
# Open http://127.0.0.1:8088/
```

To enable live Telegram and/or Discord alongside the Web UI on the same SQLite store:

```bash
TELEGRAM_BOT_TOKEN=... \
DISCORD_BOT_TOKEN=... \
DISCORD_GUILD_ID=... \
cargo run --locked -p relega-omnichannel-example
```

Optional environment variables:
- `OMNI_DB_PATH` — SQLite path (default: `omnichannel.db`)
- `OMNI_BIND_ADDR` — Web bind address (default: `127.0.0.1:8088`)
- `DISCORD_GUILD_ID` — Guild ID for instant slash-command registration (otherwise synced globally)
- `DISCORD_MESSAGE_CONTENT=1` — Opt in to Discord's privileged `MESSAGE_CONTENT` intent for plain-text ticket comments in public guild channels (DMs and Modals V2 work without it)

## Verify offline

```bash
cargo test --locked -p relega-omnichannel-example
```

---

## Production Support Dialog Reference (`M01`)

This synthetic specification defines the canonical multi-channel support conversation used as the acceptance baseline for stages M02–M19. All identifiers, organizations, users, and payloads below are strictly fictional — zero production data.

### Organizations, Integrations, Accounts, and Bindings

- **Organization:** `org:acme` (strictly isolated from any sibling tenant such as `org:beta`).
- **Integrations:**
  - `int:tg-acme` (`telegram`, customer support bot)
  - `int:web-acme` (`web`, embedded support widget + operator desk)
  - `int:slack-acme` (`slack`, single workspace `T-ACME` hosting **two distinct channels/threads**)
  - `int:dc-acme` (`discord`, engineering escalation server `G-ACME`)
- **Accounts & Roles (Case `case-101` — *"Invoice export stalled"*):**
  - **Client:** `acct:nora` (`ParticipantRole::Client`, `Active`) — bound to external channels `bind:tg-nora` (`int:tg-acme`, chat `9001`) and `bind:web-nora` (`int:web-acme`, room `case-101`).
  - **Operator:** `acct:ivan` (`ParticipantRole::Operator`, `Active`) — bound to `bind:slack-triage` (`int:slack-acme`, `#support-triage`, thread `ts-1001`, `InternalStaff`) and operator Web desk `bind:web-ops`.
  - **Engineer:** `acct:sara` (`ParticipantRole::Engineer`, `Active` initially, revoked at Step 8) — bound to `bind:slack-esc` (`int:slack-acme`, `#escalations`, thread `ts-2002`, `InternalStaff`) and `bind:dc-esc` (`int:dc-acme`, thread `dc-th-77`, `InternalStaff`).
- **Second Case for the same client (`case-102` — *"API key rotation"*):**
  - Owned by the exact same client account `acct:nora` in `org:acme`, bound to `bind:slack-triage-2` (`int:slack-acme`, `#support-triage`, thread `ts-3003`). Case `case-101` and `case-102` never share history, versions, or remote message bindings.

### Canonical Event Sequence & Expected Visibility

| Step | Event / Action | Visibility | Expected Target Bindings & Delivery Rules |
| ---: | :--- | :--- | :--- |
| 1 | `msg-1` (`v1`): Client `acct:nora` opens `case-101` via Telegram (`tg-upd-5001`): *"Monthly CSV export stopped at 40%."* | `Public` (Client, Operator, Engineer) | Fanned out to `bind:web-nora`, `bind:slack-triage` (`ts-1001`), `bind:slack-esc` (`ts-2002`), `bind:dc-esc` (`dc-th-77`). Origin binding `bind:tg-nora` records original remote ID without echoing back. |
| 2 | Duplicate webhook delivery of `tg-upd-5001` arrives after retry. | No new message | Deduplicated by `(org, integration, remote_event_id)`: **0** new history entries, **0** new fan-out jobs. |
| 3 | Operator `acct:ivan` claims/assigns `case-101` (concurrent claim by `acct:olga` rejected) and posts `msg-2` (`v1`, **Internal Note**): *"Internal: check worker shard 3 queue before replying."* | `InternalStaff` (Operator, Engineer ONLY) | Fanned out ONLY to `bind:slack-triage`, `bind:slack-esc`, `bind:dc-esc`, `bind:web-ops`. **Zero** delivery jobs created for `bind:tg-nora` or `bind:web-nora`. |
| 4 | Engineer `acct:sara` replies in Slack `#escalations` thread `ts-2002` -> `msg-3` (`v1`, **Internal Note**): *"Shard 3 compacted; export job resumed."* | `InternalStaff` (Operator, Engineer ONLY) | Linked to `msg-2` via `(integration, remote_message_id)` without creating a public copy. External client bindings receive nothing. |
| 5 | Operator `acct:ivan` posts `msg-4` (`v1`, **Public Reply**) replying to `msg-1`: *"Your CSV export has resumed and will finish in 2 minutes."* | `Public` (Client, Operator, Engineer) | Fanned out to `bind:tg-nora` (replying to `msg-1`'s Telegram `message_id`), `bind:web-nora`, `bind:slack-triage`, `bind:slack-esc`, `bind:dc-esc`. |
| 6 | **Unavailable channel fault:** `bind:dc-esc` returns HTTP `429`, `bind:web-nora` is temporarily disconnected (`503`), and an unconfigured channel has `NoSender`. | Per-binding isolated | `bind:tg-nora` and both Slack threads STILL deliver `msg-4` independently. `bind:dc-esc` enters retryable backoff; `bind:web-nora` catches up from client cursor on reconnect; `NoSender` is NEVER reported as `Delivered`. |
| 7 | Client `acct:nora` opens `case-102` (`msg-101`) in Telegram -> routed to `#support-triage` thread `ts-3003` (same Slack workspace `T-ACME`). | `Public` (scoped to `case-102`) | Strictly isolated from `case-101` (`ts-1001` & `ts-2002`). |
| 8 | Admin revokes `acct:sara` from `case-101`; Operator posts `msg-5` (**Internal Note**): *"Post-mortem credit approved."* | `InternalStaff` (active staff ONLY) | Access is re-checked before dispatch/retry: `acct:sara`'s bindings (`bind:slack-esc` / `bind:dc-esc`) receive **0** copies of `msg-5` and any still-queued internal notes for revoked members are suppressed. |
| 9 | **Ambiguous send outcome:** TCP drops after writing `msg-6` to Telegram before response JSON arrives. | `Unknown` copy status | Recorded as `PushDeliveryStatus::Unknown` / `CopySyncStatus::Unknown` with no fake remote ID; requires reconciliation or explicit operator decision rather than blind resend. |

### Final Visible History Matrix (`case-101`)

| Participant | Role | Visible Messages in `case-101` | Must NEVER See |
| :--- | :--- | :--- | :--- |
| `acct:nora` | `Client` | `msg-1`, `msg-4`, `msg-6` (once confirmed) | `msg-2`, `msg-3`, `msg-5` (all internal notes) |
| `acct:ivan` | `Operator` | `msg-1`, `msg-2`, `msg-3`, `msg-4`, `msg-5`, `msg-6` | Any message from `org:beta` or leaked into `case-102` |
| `acct:sara` | `Engineer` *(revoked at Step 8)* | `msg-1`, `msg-2`, `msg-3`, `msg-4` *(prior to revocation)* | `msg-5` and any post-revocation queued deliveries |

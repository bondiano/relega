---
title: "Omni-Channel Shared Actors (Telegram + Discord + Slack + Web + Custom)"
description: "Write one stateful actor, one command enum (#[derive(OmniCommands)]), and one interactive screen/dialog (OmniScreen, OmniForm, omni_dialog!), then run it across Telegram, Discord, Slack, Web, and custom external channel crates."
sidebar:
  label: "Omni-Channel (Telegram, Discord, Slack & Web)"
---

Relega lets you write **one stateful actor**, **one command enum (`#[derive(OmniCommands)]`)**, and **one interactive screen/dialog (`OmniScreen`, `OmniForm`, `omni_dialog!`)**, then run it simultaneously across **Telegram**, **Discord**, **Slack**, **Web**, and any custom external adapter — sharing live persisted state through cross-channel `/link <code>` account linking while keeping typed per-channel overrides (`ChannelOptions` + `ChannelOptionExt`) and graceful capability degradation (`ChannelCapabilities`).

## Feature Flags & Zero-Leakage Isolation

`relega-omni` (re-exported under `relega::omni`) keeps every channel strictly optional:

- `relega` with `features = ["omni"]` — channel-neutral core (`OmniActor`, `OmniRuntime`, `ChannelId`, `ChannelUserId`, `OmniChannelAdapter`, `ChannelCapabilities`, `IdentityLinker`, `OmniScreen`, `OmniForm`, `OmniRichText`, Web JSON adapter).
- `features = ["omni-telegram"]` — adds Telegram `Update` adapter, `BotCommand` specs, and HTML + `InlineKeyboardMarkup` rendering (zero Discord/Slack crates).
- `features = ["omni-discord"]` — adds Discord `InteractionEnvelope` adapter, `SlashCommandSpec`, Components V2 `Container`, and Modals V2 rendering (zero Telegram/Slack crates).
- `features = ["omni-slack"]` (or `features = ["slack"]`) — adds native [`relega-slack`](https://github.com/bondiano/relega/blob/main/crates/slack/README.md) (`SlackChannelAdapter`, Block Kit, Modals `views.open`, Events API HMAC-SHA256 `slack_webhook_router`, Socket Mode `run_socket_mode`, coalesced `chat.update` streaming, and optional `assistant.threads.setStatus`).
- `features = ["omni-all"]` — hosts Telegram, Discord, and Web simultaneously on one runtime; add `"omni-slack"` for Slack too.

## Open Channel Model (`ChannelId`, `ChannelCapabilities` & External Adapters)

Since v0.3.0, channel identity is an open `ChannelId(Cow<'static, str>)` (`pub type OmniChannel = ChannelId;`) with built-in constants `TELEGRAM`, `DISCORD`, `WEB`, `SLACK`, `WHATSAPP`, and `MATRIX`, plus `ChannelId::from_static` / `ChannelId::try_new` for third-party crates.

- **Unified identities:** `ChannelUserId { channel, id }` with helpers `telegram(i64)`, `discord(u64)`, `slack(&str)`, `web(&str)`, `whatsapp(&str)`, `matrix(&str)`, and `custom(channel, id)`.
- **Extensible per-channel options:** `ChannelOptions` combines built-in Telegram/Discord/Web slots with a typed extension map (`BTreeMap<ChannelId, Value>`) accessed via `ChannelOptionExt` (`with_ext` / `ext::<SlackOptions>()`).
- **Capability-driven graceful degradation:** every adapter implements `OmniChannelAdapter` declaring `ChannelCapabilities` (streaming mode `NativeDraft | EditInPlace | None`, message length cap, button/row ceilings, callback byte cap, edit/ephemeral/thread/reaction/attachment support, and `FormCapability`). `adapt_screen_to_capabilities` automatically degrades rich screens and HITL cards for constrained targets such as `WhatsApp` (3-button cap) or Matrix (text fallback).

## Writing One Shared Actor

```rust
use std::future::{Future, ready};
use relega::omni::prelude::*;
use relega::slack::SlackOptions;
use serde::{Deserialize, Serialize};

#[derive(Debug, OmniCommands)]
enum DeskCommand {
    /// Open a new support ticket shared across Telegram, Discord, Slack, and Web
    Open {
        /// Short subject line
        subject: String,
    },
    /// Show active ticket status
    Status,
}

omni_dialog! {
    TicketWizard {
        id: "tkt",
        step Open {
            title: "Active Ticket",
            action Escalate("esc", "Escalate P1"),
            action Close("cls", "Resolve"),
        },
        step Resolved {
            title: "Resolved",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct TicketState {
    subject: Option<String>,
    priority: String,
    rev: u64,
}

struct SupportDesk;

impl OmniActor for SupportDesk {
    type State = TicketState;

    fn handle(
        &self,
        state: &mut Self::State,
        ctx: &OmniCtx,
        event: OmniEvent,
    ) -> impl Future<Output = ()> + Send {
        if let Some(Ok(DeskCommand::Open { subject })) = event.parse_command::<DeskCommand>() {
            state.subject = Some(subject.clone());
            state.priority = String::from("normal");
            state.rev += 1;
            let screen = TicketWizard::render_screen(
                TicketWizardStep::Open,
                &format!("Subject: {subject}"),
                state.rev,
            )
            // Per-channel extra settings without branching business logic:
            .with_options(
                ChannelOptions::new()
                    .with_telegram(|t| t.disable_notification = true)
                    .with_discord(|d| {
                        d.ephemeral = true;
                        d.accent_color = Some(0x58_65F2);
                    })
                    .with_ext(SlackOptions {
                        ephemeral: true,
                        assistant_status: Some(String::from("Working on your ticket...")),
                        ..SlackOptions::default()
                    })
                    .with_web(|w| w.event_tag = Some(String::from("ticket.opened"))),
            );
            ctx.screen(screen);
        }
        ready(())
    }
}
```

## Native Slack Adapter (`relega-slack`)

Register `SlackChannelAdapter` on `OmniRuntime::register_adapter` to project `OmniScreen`, `OmniForm`, HITL approval cards, and agent streams directly onto Slack:

- **Events API & Interactions (`events`):** Axum router (`slack_webhook_router`) with constant-time HMAC-SHA256 `X-Slack-Signature` + 5-minute replay-window checks, automatic `url_verification` challenge replies, and form-urlencoded slash command / block action / modal submission decoding.
- **Socket Mode (`socket-mode`):** outbound WebSocket runner (`run_socket_mode`) over `apps.connections.open` with immediate envelope acknowledgments and reconnect backoff (no public HTTPS ingress needed).
- **Block Kit & streaming (`block_kit`, `omni`):** maps `OmniScreen` into Slack `header` / `section` (`mrkdwn`) / `actions` blocks, `OmniForm` into `views.open` modals, and live AI agent streams into `chat.postMessage` + coalesced `chat.update` (plus optional `assistant.threads.setStatus`).

## Cross-Channel `/link <code>` Account Linking

`OmniRuntime` embeds `IdentityLinker<S>` over any `relega-storage::KeyValueStore` (`MemoryStore`, `SqliteStore`, `PostgresStore`, `RedisStore`):

1. A user runs `/link` on Telegram (or Discord/Slack/Web). `OmniRuntime` migrates their existing per-channel state onto a unified `OmniKey::LinkedAccount(account_id)` and replies with a single-use code (`RLG-XXXX-XXXX`, configurable TTL).
2. The user sends `/link RLG-XXXX-XXXX` on another platform. `IdentityLinker::complete_link` consumes the token atomically via `KeyValueStore::get_versioned` + `compare_and_delete` (stopping replay races) and binds both identities to the same `LinkedAccount`.
3. From that moment on, every turn across Telegram, Discord, Slack, and Web loads and updates the **exact same persisted actor state**.

## Portable Rendering & Native Escape Hatches

| Primitive | Telegram | Discord | Slack | Web |
| --- | --- | --- | --- | --- |
| `OmniRichText` | Escaped `ParseMode::Html` | Escaped Markdown | Escaped `mrkdwn` | HTML + plain text |
| `OmniScreen` | HTML + `InlineKeyboardMarkup` | Components V2 `Container` + `ActionRow`s | Block Kit `header` / `section` / `actions` | Structured screen JSON |
| `OmniForm` | Sequential text step prompts | Modals V2 (`Label` + `TextInput`) | Native Modal (`views.open`) | JSON form schema |
| Live Streaming | `sendMessageDraft` (`NativeDraft`) | Coalesced edit (`EditInPlace`) | `chat.postMessage` + coalesced `chat.update` (`EditInPlace`) | WebSocket frames (`NativeDraft`) |
| `#[derive(OmniCommands)]` | `BotCommand` (`setMyCommands`) | `SlashCommandSpec` (`sync_commands`) | Slash commands (`SlackSlashCommand`) | `/cmd` text parser |
| Escape hatch | `ctx.as_telegram()` | `ctx.as_discord()` | `SlackOptions` / `raw_payload` | `ctx.as_web()` |

## Offline Multi-Channel Testing (`omni_conversation()`)

`relega-testing` (`features = ["omni"]`) lets one test script switch channels mid-conversation:

```rust
use relega_testing::omni_conversation;

let mut conv = omni_conversation(runtime);
conv.as_telegram(10, 100).send("/open vpn-down").await.expect_screen_renders_all_channels();
conv.send("/link").await;
let code = conv.extract_link_code();

conv.as_discord(Some(5), 6, 200)
    .send(format!("/link {code}"))
    .await
    .expect_linked();
conv.as_web("desk", "alex").send("/status").await;
```

See the complete runnable SQLite + Telegram + Discord + Axum Web example in [`examples/omnichannel`](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md) and Slack end-to-end tests in [`crates/slack/tests/slack_e2e.rs`](https://github.com/bondiano/relega/blob/main/crates/slack/tests/slack_e2e.rs).

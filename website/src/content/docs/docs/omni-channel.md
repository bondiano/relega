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
- `features = ["omni-slack"]` — adds native [`relega-slack`](https://github.com/bondiano/relega/blob/main/crates/slack/README.md) (`SlackChannelAdapter`, Block Kit, Modals `views.open`, Events API HMAC-SHA256 `slack_webhook_router`, Socket Mode `run_socket_mode`, coalesced `chat.update` streaming, and optional `assistant.threads.setStatus`).
- `features = ["omni-all"]` — enables the Telegram, Discord and Web adapters. Use `omni-runners` for the built-in runners and add `omni-slack` for Slack.

## Open Channel Model (`ChannelId`, `ChannelCapabilities` & External Adapters)

Since v0.3.0, channel identity is an open `ChannelId(Cow<'static, str>)` (`pub type OmniChannel = ChannelId;`) with built-in constants `TELEGRAM`, `DISCORD`, `WEB`, `SLACK`, `WHATSAPP`, and `MATRIX`, plus `ChannelId::from_static` / `ChannelId::try_new` for third-party crates.

- **Unified identities:** `ChannelUserId { channel, id }` with helpers `telegram(i64)`, `discord(u64)`, `slack(&str)`, `web(&str)`, `whatsapp(&str)`, `matrix(&str)`, and `custom(channel, id)`.
- **Extensible per-channel options:** `ChannelOptions` combines built-in Telegram/Discord/Web slots with a typed extension map (`BTreeMap<ChannelId, Value>`) accessed via `ChannelOptionExt` (`with_ext` / `ext::<SlackOptions>()`).
- **Capability-driven graceful degradation:** every adapter implements `OmniChannelAdapter` declaring `ChannelCapabilities` (streaming mode `NativeDraft | EditInPlace | None`, message length cap, button/row ceilings, callback byte cap, edit/ephemeral/thread/reaction/attachment support, and `FormCapability`). `adapt_screen_to_capabilities` automatically degrades rich screens and HITL cards for constrained targets such as `WhatsApp` (3-button cap) or Matrix (text fallback).

## Writing One Shared Actor

Use `default-features = false` on `relega` to exclude Telegram when targeting another platform. The following example uses `OmniBot` to register the dialog, handle both commands and bind Slack options. Add `relega-omni` directly because the macros reference that crate. Put both Rust blocks in `src/lib.rs` and run `cargo test`.

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", default-features = false, features = ["omni-slack"] }
relega-omni = { git = "https://github.com/bondiano/relega.git" }
serde = { version = "1", features = ["derive"] }

[dev-dependencies]
relega-storage = { git = "https://github.com/bondiano/relega.git" }
relega-testing = { git = "https://github.com/bondiano/relega.git", features = ["omni"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use relega::omni::prelude::*;
use relega::slack::SlackOptions;
use serde::{Deserialize, Serialize};

#[derive(Debug, OmniCommands)]
enum DeskCommand {
    /// Open a shared support ticket
    Open {
        /// Short subject line
        subject: String,
    },
    /// Show the current ticket
    Status,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct TicketState {
    subject: String,
    urgent: bool,
}

omni_dialog! {
    TicketWizard for TicketState {
        id: "tkt",
        initial: Open,
        window Open("open") {
            view: |state, _ctx, ui| {
                ui.title("Active Ticket")
                    .text(format!("{} {}", state.subject, if state.urgent { "P1" } else { "" }))
                    .buttons(|row| {
                        row.primary(TicketWizardAction::OpenEscalate, "P1")
                            .primary(TicketWizardAction::OpenClose, "Resolve");
                    })
                    .options(
                        ChannelOptions::new()
                            .with_telegram(|t| t.disable_notification = true)
                            .with_discord(|d| d.ephemeral = true)
                            .with_ext::<SlackOptions>(|s| s.ephemeral = true)
                            .with_web(|w| w.event_tag = Some("ticket.opened".into())),
                    );
            };
            on action Escalate("esc") => |state, _ctx| {
                state.urgent = true;
                OmniNav::stay()
            };
            on action Close("cls") => |state, _ctx| {
                state.subject.clear();
                OmniNav::goto(TicketWizardStep::Resolved)
            };
        }
        window Resolved("done") {
            view: |_state, _ctx, ui| {
                ui.title("Resolved");
            };
        }
    }
}

fn support_bot() -> OmniBot<TicketState, DeskCommand> {
    OmniBot::new()
        .dialog(TicketWizard)
        .on_command_sync(|state, ctx, cmd| match cmd {
            DeskCommand::Open { subject } => {
                state.subject = subject;
                state.urgent = false;
                ctx.open_dialog::<TicketWizard>();
            }
            DeskCommand::Status => ctx.reply(state.subject.clone()),
        })
}
```

## Native Slack Adapter (`relega-slack`)

Register `SlackChannelAdapter` on `OmniRuntime::register_adapter` to project `OmniScreen`, `OmniForm`, HITL approval cards, and agent streams directly onto Slack:

- **Events API & Interactions (`events`):** Axum router (`slack_webhook_router`) with constant-time HMAC-SHA256 `X-Slack-Signature` + 5-minute replay-window checks, automatic `url_verification` challenge replies, and form-urlencoded slash command / block action / modal submission decoding.
- **Socket Mode (`socket-mode`):** outbound WebSocket runner (`run_socket_mode`) over `apps.connections.open` with immediate envelope acknowledgments and reconnect backoff (no public HTTPS ingress needed).
- **Block Kit & streaming (`block_kit` module, `omni` feature):** maps `OmniScreen` into Slack `header` / `section` (`mrkdwn`) / `actions` blocks, `OmniForm` into `views.open` modals, and live AI agent streams into `chat.postMessage` + coalesced `chat.update` (plus optional `assistant.threads.setStatus`).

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
#[tokio::test]
async fn ticket_follows_linked_accounts() {
    use relega_storage::MemoryStore;
    use relega_testing::omni_conversation;

    let runtime = OmniRuntime::new(support_bot(), MemoryStore::default());
    let mut conv = omni_conversation(runtime);
    conv.as_telegram(10, 100)
        .send("/open vpn-down").await
        .expect_screen_renders_all_channels();

    conv.send("/link").await;
    let code = conv.extract_link_code();
    conv.as_discord(Some(5), 6, 200)
        .send(format!("/link {code}")).await
        .expect_linked();

    conv.send("/link").await;
    let web_code = conv.extract_link_code();
    conv.as_web("desk", "alex")
        .send(format!("/link {web_code}")).await
        .expect_linked();
    conv.send("/status").await.expect_reply_contains("vpn-down");
}
```

See the complete runnable SQLite + Telegram + Discord + Axum Web example in [`examples/omnichannel`](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md) and Slack end-to-end tests in [`crates/slack/tests/slack_e2e.rs`](https://github.com/bondiano/relega/blob/main/crates/slack/tests/slack_e2e.rs).

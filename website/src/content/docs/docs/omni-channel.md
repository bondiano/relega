---
title: "Omni-Channel Shared Actors (Telegram + Discord + Web)"
description: "Relega lets you write one stateful actor, one command enum (#[derive(OmniCommands)]), and one interactive screen/dialog (OmniScreen, OmniForm, omnidialog!), then run it…"
sidebar:
  label: "Omni-Channel (Telegram + Discord + Web)"
---

Relega lets you write **one stateful actor**, **one command enum (`#[derive(OmniCommands)]`)**, and **one interactive screen/dialog (`OmniScreen`, `OmniForm`, `omni_dialog!`)**, then run it simultaneously across **Telegram**, **Discord**, and **Web** — sharing live persisted state through cross-channel `/link <code>` account linking while keeping per-channel overrides (`ChannelOptions`) and native escape hatches (`as_telegram()`, `as_discord()`, `as_web()`).

## Feature Flags & Zero-Leakage Isolation

`relega-omni` (re-exported under `relega::omni`) keeps every channel strictly optional:

- `relega` with `features = ["omni"]` — channel-neutral core (`OmniActor`, `OmniRuntime`, `IdentityLinker`, `OmniScreen`, `OmniForm`, `OmniRichText`, Web JSON adapter).
- `features = ["omni-telegram"]` — adds Telegram `Update` adapter, `BotCommand` specs, and HTML + `InlineKeyboardMarkup` rendering (zero Discord crates).
- `features = ["omni-discord"]` — adds Discord `InteractionEnvelope` adapter, `SlashCommandSpec`, Components V2 `Container`, and Modals V2 rendering (zero Telegram crates).
- `features = ["omni-all"]` — hosts Telegram, Discord, and Web simultaneously on one runtime.

## Writing One Shared Actor

```rust
use std::future::{Future, ready};
use relega::omni::prelude::*;
use relega_storage::MemoryStore;
use serde::{Deserialize, Serialize};

#[derive(Debug, OmniCommands)]
enum DeskCommand {
    /// Open a new support ticket shared across Telegram, Discord, and Web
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
                    .with_web(|w| w.event_tag = Some(String::from("ticket.opened"))),
            );
            ctx.screen(screen);
        }
        ready(())
    }
}
```

## Cross-Channel `/link <code>` Account Linking

`OmniRuntime` embeds `IdentityLinker<S>` over any `relega-storage::KeyValueStore` (`MemoryStore`, `SqliteStore`, `PostgresStore`, `RedisStore`):

1. A user runs `/link` on Telegram (or Discord/Web). `OmniRuntime` migrates their existing per-channel state onto a unified `OmniKey::LinkedAccount(account_id)` and replies with a single-use code (`RLG-XXXX-XXXX`, configurable TTL).
2. The user sends `/link RLG-XXXX-XXXX` on Discord or Web. `IdentityLinker::complete_link` consumes the token atomically via `KeyValueStore::get_versioned` + `compare_and_delete` (stopping replay races) and binds both identities to the same `LinkedAccount`.
3. From that moment on, every turn from Telegram, Discord, or Web loads and updates the **exact same persisted actor state**.

## Portable Rendering & Native Escape Hatches

| Primitive | Telegram | Discord | Web |
| --- | --- | --- | --- |
| `OmniRichText` | Escaped `ParseMode::Html` | Escaped Markdown | HTML + plain text |
| `OmniScreen` | HTML + `InlineKeyboardMarkup` | Components V2 `Container` + `ActionRow`s | Structured screen JSON |
| `OmniForm` | Sequential text step prompts | Modals V2 (`Label` + `TextInput`) | JSON form schema |
| `#[derive(OmniCommands)]` | `BotCommand` (`setMyCommands`) | `SlashCommandSpec` (`sync_commands`) | `/cmd` text parser |
| Escape hatch | `ctx.as_telegram()` | `ctx.as_discord()` | `ctx.as_web()` |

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

See the complete runnable SQLite + Telegram + Discord + Axum Web example in [`examples/omnichannel`](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md).

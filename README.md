<p align="center">
  <img src="docs/logo.png" alt="Relega — three paper planes taking off from an electrical relay" width="180" />
</p>

<h1 align="center">Relega</h1>

<p align="center">
  <strong>Stateful bots &amp; multi-channel agents in Rust.</strong><br />
  Telegram Bot API 10.5 · Native Discord API v10 · Shared Omni-Channel actors (Telegram + Discord + Web).
</p>

<p align="center">
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/MSRV-1.94-blue" alt="MSRV 1.94" /></a>
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue" alt="License MIT OR Apache-2.0" /></a>
  <a href="codegen/telegram/api.json"><img src="https://img.shields.io/badge/Telegram%20Bot%20API-10.5-26A5E4" alt="Telegram Bot API 10.5" /></a>
  <a href="codegen/discord/openapi.json"><img src="https://img.shields.io/badge/Discord%20API-v10%20OpenAPI%203.1-5865F2" alt="Discord API v10" /></a>
  <a href="https://bondiano.github.io/relega/"><img src="https://img.shields.io/badge/docs-EN%20%7C%20RU-0f766e" alt="Docs EN | RU" /></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/unsafe-forbidden-brightgreen" alt="unsafe forbidden" /></a>
</p>

<p align="center">
  <a href="#telegram">Telegram</a> ·
  <a href="#native-discord-v10">Discord</a> ·
  <a href="#omni-channel">Omni-Channel</a> ·
  <a href="#live-uis">Live UIs</a> ·
  <a href="#offline-testing">Testing</a> ·
  <a href="docs/README.md">Docs</a> ·
  <a href="examples/README.md">Examples</a>
</p>

![Relega relay switching signal lines into per-key actor queues and outgoing messages](docs/assets/hero-book.jpg)

## Why Relega?

- **One actor per user** — isolated FIFO mailboxes prevent double-click races, state corruption, and slow-chat stalls.
- **Bugs fail at `cargo build`** — missing dependencies, missing permissions, oversized callbacks, broken dialog jumps, and missing i18n keys never reach production.
- **Telegram, native Discord, or both at once** — Bot API 10.5, 100% native Discord v10 (zero `twilight`), or one shared actor across Telegram, Discord & Web. Compile only the channels you enable.
- **One `#![no_std]` core, any scale** — run the same handlers in RAM, on SQLite / PostgreSQL / Redis, on ESP32, or on a replicated TCP+mTLS cluster.

## Telegram

```rust
use relega::prelude::*;

#[derive(BotCommands, Debug)]
enum Cmd {
    /// Start the bot
    Start,
}

async fn start(_: Cmd, ctx: Ctx) -> BotResult {
    ctx.answer(text!["Welcome! Send any text and I'll ", bold("echo"), " it back."]).await?;
    Ok(Change::Handled)
}

async fn echo(Text(body): Text, ctx: Ctx) -> BotResult {
    ctx.answer(body).await?;
    Ok(Change::Handled)
}

#[tokio::main]
async fn main() -> Result<(), BotError> {
    let router = Router::new()
        .on(bot_commands::<Cmd>(), start)
        .on(text, echo);

    polling_from_env(router)?.sync_commands().run().await
}
```

```sh
BOT_TOKEN="123456:your-token" cargo run
```

Derives `allowed_updates`, publishes `/commands`, isolates per-user actors, and drains on `Ctrl+C`. Webhooks, Stars payments, Mini Apps, and LLM draft streaming → [Starter template](templates/bot/README.md) · [Telegram Docs](docs/README.md#getting-started--telegram-bots)

## Native Discord v10

Zero Telegram crates, zero `twilight` (`default-features = false, features = ["discord-gateway", "discord-reqwest"]`):

```rust
use std::time::Duration;
use relega::discord::{DiscordRouter, SlashCommands, ui};
use relega::discord::types::Permissions;

#[derive(SlashCommands)]
enum OpsCmd {
    #[command(description = "Deploy a release", permissions = Permissions::MANAGE_GUILD)]
    Deploy {
        #[arg(description = "Release tag", autocomplete)]
        tag: String,
    },
}

let router = DiscordRouter::new()
    .auto_defer(Some(Duration::from_millis(2_200)), true)
    .slash::<OpsCmd, _, _>(|ctx, OpsCmd::Deploy { tag }| async move {
        let _grant = ctx.require_perm(Permissions::MANAGE_GUILD)?;
        let panel = ui! {
            container(accent = 0x58_65F2) {
                text(format!("### Deploy `{tag}`?")),
                row {
                    button(primary, "ops:ship", "Ship"),
                    button(danger, "ops:cancel", "Cancel"),
                }
            }
        };
        ctx.reply_v2(panel, true).await
    });
```

Components V2, Modals V2, Gateway v10 sharding, Voice DAVE E2EE + pure-Rust Lavalink v4, and Activities → [Discord Guide](docs/discord-guide.md) · [Discord DSLs](docs/discord-dsl.md)

## Omni-Channel

Write **one actor** for Telegram, Discord & Web (`features = ["omni-all"]`) — users link accounts once with `/link <code>` to share the exact same live session across platforms:

```rust
#[derive(OmniCommands)]
enum DeskCmd {
    /// Open a ticket shared across Telegram, Discord & Web
    Open { subject: String },
}

// Inside `impl OmniActor for SupportDesk`:
if let Some(Ok(DeskCmd::Open { subject })) = ev.parse_command::<DeskCmd>() {
    state.subject = Some(subject.clone());
    ctx.screen(
        OmniScreen::new("Support Ticket", OmniRichText::plain(subject))
            .row(vec![OmniButton::primary("esc", "Escalate P1")])
            .with_options(
                ChannelOptions::new()
                    .with_telegram(|t| t.disable_notification = true)
                    .with_discord(|d| d.ephemeral = true)
                    .with_web(|w| w.event_tag = Some("ticket.opened".into())),
            ),
    );
}
```

→ [Omni-Channel Guide](docs/omni-channel.md) · [`examples/omnichannel`](examples/omnichannel/README.md)

## Live UIs

![Interactive live-message dialogs and state graph routing](docs/assets/section-dialogs.jpg)

Declare a Rust struct — compile it into a persisted, single-message wizard with Back navigation, stale-click `@rev` fencing, and const-checked 64-byte callbacks:

```rust
#[derive(DialogForm, Clone, Serialize, Deserialize)]
#[form(id = "register", env = AppDeps, confirm(step = "confirm", btn = "reg.ok"))]
pub struct Registration {
    #[step("name",  ask = "reg.ask_name",  err = "reg.bad_name",  parse = parse_name)]
    pub name: String,
    #[step("email", ask = "reg.ask_email", err = "reg.bad_email", parse = parse_email)]
    pub email: String,
}
```

Plus `dialog!` (9 managed widgets + nested subdialogs), `Scene`, `CallbackData`, `DiscordModal`, `text![]`, and compile-time `t!` i18n → [Dialogs](docs/dialogs.md) · [All DSLs](docs/dsl.md)

## Offline testing

Drive your real `Bot` and `Router` offline in milliseconds — no tokens, no HTTP, no Tokio:

```rust
use relega_testing::conversation;

#[test]
fn counter_flow() {
    conversation()
        .as_user(1)
        .send("/start")
        .click("+1")
        .expect_reply_containing("Clicks: 1")
        .expect_state(|s| s.clicks == 1)
        .run(counter_bot, Session::default);
}
```

Also includes `discord_conversation()`, cross-channel `omni_conversation()`, and `insta` dialog snapshots → [Testing Guide](docs/testing.md)

## Scale anywhere

![Scaling one core from ESP32 devices to replicated clusters and databases](docs/assets/section-distributed.jpg)

| Stage | What you add | Guide |
| --- | --- | --- |
| **Prototype** | In-memory per-key actors, zero external services | [Architecture](docs/architecture.md) |
| **Production** | SQLite WAL, PostgreSQL 17, or Redis/Valkey + durable turns | [Storage](docs/storage.md) · [Operations](docs/operations.md) |
| **Edge & Web** | Axum WebSockets or `#![no_std]` ESP32 (`FlashStore` + MQTT 5) | [Portable Agents](docs/portable-agents.md) · [ESP32](docs/esp32.md) |
| **Multi-node** | Live TCP+mTLS Paxos cluster with automatic actor handoff | [Clusters](docs/cluster.md) |

## Examples

Every example runs locally with zero external tokens or databases ([all 13 examples →](examples/README.md)):

| Example | Highlights |
| --- | --- |
| [`templates/bot`](templates/bot/README.md) | Minimal stateful Telegram starter with `BotCommands` & `CallbackData` |
| [`examples/restaurant`](examples/restaurant/README.md) | Live-message `dialog!` booking bot, widgets, RU/EN i18n & SQLite recovery |
| [`examples/store`](examples/store/README.md) | Telegram Stars & fiat payments, inline catalog & paid media |
| [`examples/discord`](examples/discord/README.md) | Standalone native Discord v10 bot (zero Telegram, zero `twilight`) |
| [`examples/omnichannel`](examples/omnichannel/README.md) | One actor on Telegram, Discord & Web over SQLite with `/link <code>` |
| [`examples/webrooms`](examples/webrooms/README.md) | Realtime WebSocket rooms with SQLite WAL & 3-voter cluster handoff |

## Documentation

- **Book:** [English](https://bondiano.github.io/relega/) · [Русский](https://bondiano.github.io/relega/ru/) · [Docs Hub](docs/README.md) · [Interactive Atlas](docs/atlas/index.html)
- **Migrate from:** [teloxide](docs/migration-from-teloxide.md) · [aiogram v3](docs/migration-from-aiogram.md) · [Telega](docs/migration-from-telega.md)
- **Reference:** [Architecture](docs/architecture.md) · [Messaging & Recovery](docs/messaging.md) · [Development](docs/dx.md) · [LLM Guide](docs/llm-guide.md) ([`llms.txt`](llms.txt))

---

**Bot API version:** Bot API 10.5 · **Discord API:** v10 (OpenAPI 3.1.0) · Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).

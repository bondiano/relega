<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/logo.png" alt="Relega — three paper planes taking off from an electrical relay" width="180" />
</p>

<h1 align="center">Relega</h1>

<p align="center">
  <strong>Stateful actors, bots &amp; durable AI agents in Rust.</strong><br />
  Telegram Bot API 10.5 · Native Discord API v10 · Native Slack · Omni-Channel (Open `ChannelId`) · Durable AI Agents, Multi-Agent Graphs, Sandboxes, MCP &amp; OpenTelemetry.
</p>

<p align="center">
  <a href="https://github.com/bondiano/relega/blob/main/Cargo.toml"><img src="https://img.shields.io/badge/MSRV-1.94-blue" alt="MSRV 1.94" /></a>
  <a href="https://github.com/bondiano/relega/blob/main/LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue" alt="License MIT OR Apache-2.0" /></a>
  <a href="https://github.com/bondiano/relega/blob/main/codegen/telegram/api.json"><img src="https://img.shields.io/badge/Telegram%20Bot%20API-10.5-26A5E4" alt="Telegram Bot API 10.5" /></a>
  <a href="https://github.com/bondiano/relega/blob/main/codegen/discord/openapi.json"><img src="https://img.shields.io/badge/Discord%20API-v10%20OpenAPI%203.1-5865F2" alt="Discord API v10" /></a>
  <a href="https://bondiano.github.io/relega/"><img src="https://img.shields.io/badge/docs-EN%20%7C%20RU-0f766e" alt="Docs EN | RU" /></a>
  <a href="https://github.com/bondiano/relega/blob/main/Cargo.toml"><img src="https://img.shields.io/badge/unsafe-forbidden-brightgreen" alt="unsafe forbidden" /></a>
</p>

<p align="center">
  <a href="#telegram">Telegram</a> ·
  <a href="#native-discord-v10">Discord</a> ·
  <a href="#omni-channel">Omni-Channel</a> ·
  <a href="#durable-ai-agents-mcp--otel">AI Agents &amp; MCP</a> ·
  <a href="#live-uis">Live UIs</a> ·
  <a href="#offline-testing">Testing</a> ·
  <a href="https://bondiano.github.io/relega/docs/">Docs</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/examples/README.md">Examples</a>
</p>

![Relega relay switching signal lines into per-key actor queues and outgoing messages](https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/hero-book.jpg)

## Why Relega?

- **One actor per user** — isolated FIFO mailboxes prevent double-click races, state corruption, and slow-chat stalls.
- **Bugs fail at `cargo build`** — missing dependencies, missing permissions, oversized callbacks, broken dialog jumps, and missing i18n keys never reach production.
- **Telegram, native Discord, native Slack, or all at once** — Bot API 10.5 (with `PollingAckMode` pipelining), 100% native Discord v10 (zero `twilight`), native Slack (`relega-slack`), or one shared actor across Telegram, Discord, Slack, Web &amp; custom external channels. Compile only the channels you enable.
- **One `#![no_std]` core, any scale** — run the same handlers in RAM, on SQLite / PostgreSQL / Redis, on ESP32, or on a replicated TCP+mTLS cluster.

## Telegram

```rust
use relega::telegram::prelude::*;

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

Derives `allowed_updates`, publishes `/commands`, isolates per-user actors, and drains on `Ctrl+C`. Webhooks, Stars payments, Mini Apps, and LLM draft streaming → [Starter template](https://github.com/bondiano/relega/blob/main/templates/bot/README.md) · [Telegram Docs](https://bondiano.github.io/relega/docs/#getting-started--telegram-bots)

## Native Discord v10

Zero Telegram crates, zero `twilight` (`default-features = false, features = ["discord-gateway", "discord-reqwest"]`):

```rust
use std::time::Duration;
use relega::discord::prelude::*;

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

Components V2, Modals V2, Gateway v10 sharding, Voice DAVE E2EE + pure-Rust Lavalink v4, and Activities → [Discord Guide](https://bondiano.github.io/relega/docs/discord-guide/) · [Discord DSLs](https://bondiano.github.io/relega/docs/discord-dsl/)

## Omni-Channel

Write **one actor** for Telegram, Discord, Slack, Web &amp; custom adapters (`features = ["omni-all", "omni-slack"]`) — open `ChannelId` + `ChannelCapabilities` graceful degradation + `/link <code>` account linking share the exact same live session across platforms:

```rust
use relega::omni::prelude::*;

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

→ [Omni-Channel Guide](https://bondiano.github.io/relega/docs/omni-channel/) · [`examples/omnichannel`](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md)

## Durable AI Agents, MCP & OTel

Run crash-safe AI agents across Telegram, Discord, Slack &amp; Web (`features = ["agent-providers", "sandbox", "mcp-client", "mcp-server", "otel"]`) backed by `StepJournal`, resilient `FallbackProvider` + `ModelRouter`, reference-first multimodal `ChatMessage` + reasoning signatures, zero-dep `#[relega_tool]` typed parallel read-only tools, isolated `relega-sandbox` (Container + WASI), 2-phase `SKILL.md`, `MemoryProvenance`, declarative `relega_agent::graph` multi-agent DAGs, `!Sync Grant<ToolApproved>`, Rasa CALM, bidirectional `rmcp`, and `gen_ai.*` OpenTelemetry spans:

```rust
use relega::agent::{
    ApprovalTarget, ToolApprovalPolicy, ToolOutput, ToolRegistry, ToolSchema,
};
use relega::mcp::{McpClientPool, McpClientServerConfig};

let mcp = McpClientPool::new();
mcp.connect(McpClientServerConfig::streamable_http("ops", "https://mcp.internal/mcp")).await?;

// Non-readOnly MCP tools automatically require HITL approval (fail-closed):
let tools = mcp.register_into(ToolRegistry::new()).register_hitl(
    ToolSchema::read_only("refund_order", "Issue customer refund", refund_schema),
    ToolApprovalPolicy::RequireApproval {
        target: ApprovalTarget::SelfUser,
        timeout_ms: 300_000,
        allow_edit_args: true,
    },
    |_ctx, args, _grant| async move { Ok(ToolOutput::json(args)) },
);
```

→ [Durable AI Agents](https://bondiano.github.io/relega/docs/agents/) · [Bidirectional MCP](https://bondiano.github.io/relega/docs/mcp/) · [OpenTelemetry](https://bondiano.github.io/relega/docs/otel/) · [`examples/agent`](https://github.com/bondiano/relega/blob/main/examples/agent/README.md)

## Live UIs

![Interactive live-message dialogs and state graph routing](https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/section-dialogs.jpg)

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

Plus `dialog!` (9 managed widgets + nested subdialogs + `BgManager` FIFO background updates), imperative `durable_flow!` / `#[durable_dialog]`, `FileIdCache`, `Scene`, `CallbackData`, `DiscordModal`, `text![]`, and compile-time `t!` i18n → [Dialogs](https://bondiano.github.io/relega/docs/dialogs/) · [Persistent Flows](https://bondiano.github.io/relega/docs/flows/) · [All DSLs](https://bondiano.github.io/relega/docs/dsl/)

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

Also includes `discord_conversation()`, cross-channel `omni_conversation()`, and `insta` dialog snapshots → [Testing Guide](https://bondiano.github.io/relega/docs/testing/)

## Scale anywhere

![Scaling one core from ESP32 devices to replicated clusters and databases](https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/section-distributed.jpg)

| Stage | What you add | Guide |
| --- | --- | --- |
| **Prototype** | In-memory per-key actors, zero external services | [Architecture](https://bondiano.github.io/relega/docs/architecture/) |
| **Production** | SQLite WAL, PostgreSQL 17, or Redis/Valkey + durable turns | [Storage](https://bondiano.github.io/relega/docs/storage/) · [Operations](https://bondiano.github.io/relega/docs/operations/) |
| **Edge & Web** | Axum WebSockets or `#![no_std]` ESP32 (`FlashStore` + MQTT 5) | [Portable Agents](https://bondiano.github.io/relega/docs/portable-agents/) · [ESP32](https://bondiano.github.io/relega/docs/esp32/) |
| **Multi-node** | Bifrost `ClusterDurableHost` (`redb` + pipelined Multi-Paxos + `ReadIndex`), binary Wire v3 + mTLS 1.3 hot rotation, online shard split/merge, Durable Sagas &amp; Kubernetes Helm StatefulSet | [Clusters](https://bondiano.github.io/relega/docs/cluster/) · [`relega-cluster-store`](https://github.com/bondiano/relega/blob/main/crates/cluster-store/README.md) · [`deploy/`](https://github.com/bondiano/relega/tree/main/deploy) |

## Examples

Every example runs locally with zero external tokens or databases ([all 13 examples →](https://github.com/bondiano/relega/blob/main/examples/README.md)):

| Example | Highlights |
| --- | --- |
| [`templates/bot`](https://github.com/bondiano/relega/blob/main/templates/bot/README.md) | Minimal stateful Telegram starter with `BotCommands` & `CallbackData` |
| [`examples/restaurant`](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md) | Live-message `dialog!` booking bot, widgets, RU/EN i18n & SQLite recovery |
| [`examples/store`](https://github.com/bondiano/relega/blob/main/examples/store/README.md) | Telegram Stars & fiat payments, inline catalog & paid media |
| [`examples/discord`](https://github.com/bondiano/relega/blob/main/examples/discord/README.md) | Standalone native Discord v10 bot (zero Telegram, zero `twilight`) |
| [`examples/omnichannel`](https://github.com/bondiano/relega/blob/main/examples/omnichannel/README.md) | One actor on Telegram, Discord & Web over SQLite with `/link <code>` |
| [`examples/agent`](https://github.com/bondiano/relega/blob/main/examples/agent/README.md) | Durable ReAct + HITL approval, CALM, bidirectional MCP, OTel & `relega-observer` `7:Agents` |
| [`examples/webrooms`](https://github.com/bondiano/relega/blob/main/examples/webrooms/README.md) | Realtime WebSocket rooms with SQLite WAL & 3-voter cluster handoff |

## Documentation

- **Book:** [English](https://bondiano.github.io/relega/) · [Русский](https://bondiano.github.io/relega/ru/) · [Docs Hub](https://bondiano.github.io/relega/docs/) · [Interactive Atlas](https://bondiano.github.io/relega/atlas/)
- **CLI Scaffolding &amp; Deploy Kits:** `cargo install relega-cli && relega new my-bot --template telegram|discord|omni|agent --deploy docker|compose|k8s|all` ([`crates/cli`](https://github.com/bondiano/relega/blob/main/crates/cli/README.md) · [`deploy/`](https://github.com/bondiano/relega/tree/main/deploy))
- **Benchmarks:** [6-Framework Comparison & S1–S6 Scenarios](https://bondiano.github.io/relega/docs/benchmarks/) (`relega-bench` vs teloxide, telers, paperplane-tg, grammY, aiogram)
- **Migrate from:** [teloxide](https://bondiano.github.io/relega/docs/migration-from-teloxide/) · [aiogram v3](https://bondiano.github.io/relega/docs/migration-from-aiogram/) · [grammY](https://bondiano.github.io/relega/docs/migration-from-grammy/) · [Telega](https://bondiano.github.io/relega/docs/migration-from-telega/) · [serenity / poise](https://bondiano.github.io/relega/docs/migration-from-serenity/) · [discord.js](https://bondiano.github.io/relega/docs/migration-from-discordjs/)
- **AI & Observability:** [Durable AI Agents](https://bondiano.github.io/relega/docs/agents/) · [Bidirectional MCP](https://bondiano.github.io/relega/docs/mcp/) · [AG-UI & A2A](https://bondiano.github.io/relega/docs/protocols/) · [Voice AI](https://bondiano.github.io/relega/docs/voice/) · [OpenTelemetry (`gen_ai.*`)](https://bondiano.github.io/relega/docs/otel/)
- **Reference:** [Architecture](https://bondiano.github.io/relega/docs/architecture/) · [Messaging & Recovery](https://bondiano.github.io/relega/docs/messaging/) · [Development](https://bondiano.github.io/relega/docs/dx/) · [LLM Guide](https://bondiano.github.io/relega/docs/llm-guide/) ([`llms.txt`](https://github.com/bondiano/relega/blob/main/llms.txt))

---

**Bot API version:** Bot API 10.5 · **Discord API:** v10 (OpenAPI 3.1.0) · Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE).

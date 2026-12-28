# Relega Bot Starter Template

Minimal starting point for a Telegram bot using Relega:

- `#[derive(BotCommands)]` for typed slash commands, `.on(bot_commands::<Cmd>(), ...)` + `default_command_usage_layer()`, and automatic `setMyCommands` sync
- `#[derive(CallbackData)]` and `InlineKeyboard::builder().adjust([2]).build()?` for 64-byte validated inline callback payloads
- `Ctx` lazy `IntoFuture` reply/edit helpers with `text![]` (`StyledText`) and `BotResult`
- `PollingApp::auto_answer_callbacks()` for automatic spinner clearing without manual tracker wiring
- `ClientDefaults` for default `ParseMode::Html`
- Bounded per-chat/sender actors on Tokio with graceful Ctrl+C / SIGTERM shutdown

## Run locally

```sh
cp .env.example .env
BOT_TOKEN="123456:YOUR_TOKEN" RUST_LOG=info cargo run
```

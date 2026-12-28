# `relega-discord`

Ergonomic, 100% native Discord API v10 bot facade for Relega (zero `twilight`, zero Telegram
dependencies). Provides compile-time DSLs (`SlashCommands`, `SlashChoice`, `ContextCommands`,
`CustomId`, `DiscordModal`, `ui!`, `embed!`, `md!`, `discord_dialog!`), automatic 3-second
interaction defer watchdog, static `GatewayIntents` inference with privileged-intent guard,
`Grant` (`!Sync`) permission tokens, and Gateway / HTTP Interactions runners.

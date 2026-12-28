# `relega-discord-client`

Transport-independent `#![no_std]` + `alloc` Discord REST API v10 client generated from `codegen/discord/openapi.json` (all **250 typed operations** and **552 schemas**).

## Features

- **Three execution modes without feature flags:** async `Send` (`Execute<R>`), local `!Send` (`execute_local`), and blocking synchronous (`execute_sync`).
- **Complete REST v10 surface:** JSON, `application/x-www-form-urlencoded`, and `multipart/form-data` (`payload_json` + `files[0..N]`), `X-Audit-Log-Reason`, `Bot` / `Bearer` / unauthenticated webhook-token routing, and route-level `MajorParam` metadata for `relega-discord-ratelimit`.
- **CDN URL builder:** typed asset URLs (`cdn.discordapp.com`) for user avatars, guild icons/banners, emojis, stickers, role icons, and soundboard sounds.
- **Independent wire contract test:** verifies all 250 operations against `codegen/discord/openapi.json` independently of `xtask`.

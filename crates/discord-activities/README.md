# relega-discord-activities

Support crate for **Discord Activities (Embedded Apps)**:

- **OAuth2 + PKCE (`S256`)** (`oauth`): authorization URL builder, RFC 7636 `S256` code challenge helper (pure Rust, zero extra deps), and typed `authorization_code` / `refresh_token` exchange requests (`application/x-www-form-urlencoded`) + `OAuth2TokenResponse`.
- **`PRIMARY_ENTRY_POINT` & `LAUNCH_ACTIVITY`** (`entry_point`): typed registration builder for Discord's `type: 4` Activity entry-point command (`APP_HANDLER` or `DISCORD_LAUNCH_ACTIVITY`) and `{"type": 12}` `LAUNCH_ACTIVITY` interaction callback payload.
- **Embedded App Frame Context** (`context`): `EmbeddedAppContext` parsed from the Embedded App SDK iframe launch parameters plus `https://<application_id>.discordsays.com` origin verification.

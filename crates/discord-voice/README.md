# relega-discord-voice

Pure-Rust, zero-FFI Discord Voice v8 & audio client for Relega:

- **Voice Gateway v8 Sans-I/O FSM** (`VoiceGatewayFsm`): `Identify` (`max_dave_protocol_version: 1`), `Hello` heartbeat/ACK watchdog, `Ready`, `SelectProtocol`, `SessionDescription`, `Speaking`, `Resume`/`Resumed`, and full Discord **DAVE E2EE** MLS opcodes `21..=31` + close code `4017`.
- **UDP IP Discovery & AEAD RTP Transport** (`udp`): 74-byte Discord IP discovery codec, `aead_xchacha20_poly1305_rtpsize` and `aead_aes256_gcm_rtpsize` RTP packet encryption/decryption (rejecting legacy `xsalsa20_*`), and Opus 20ms frame + silence packetizer.
- **DAVE E2EE Media Frame Codec & `DaveSession` Trait** (`dave`): binary Voice Gateway v8 frame framing, `0xFAFA` DAVE supplemental-data footer with ULEB128 encoding and 8-byte truncated AES-128-GCM tag, plus pluggable MLS session trait.
- **Pure-Rust Lavalink v4 Client** (`lavalink`, default feature): typed REST (`/v4/loadtracks`, `/v4/sessions/{id}/players/{guild_id}`, `/v4/info`) + WebSocket event stream (`ready`, `playerUpdate`, `stats`, `event`).

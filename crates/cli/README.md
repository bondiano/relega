# `relega-cli` (`relega`)

Standalone project generator and diagnostics CLI for Relega:

```bash
# Scaffold a Telegram, Discord, Omni-Channel, or Durable AI Agent project
relega new my-bot --template telegram --storage sqlite --otel
relega new my-discord --template discord --storage redis
relega new my-omni --template omni --storage postgres
relega new my-agent --template agent --storage sqlite --mcp --voice

# Check Rust MSRV, local databases/Docker, and project feature configuration
relega doctor
```

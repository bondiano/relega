# `relega-cli` (`relega`)

Standalone project generator and diagnostics CLI for Relega:

```bash
# Scaffold a Telegram, Discord, Omni-Channel, or Durable AI Agent project
relega new my-bot --template telegram --storage sqlite --otel --deploy docker
relega new my-discord --template discord --storage redis --deploy compose
relega new my-omni --template omni --storage postgres --slack --deploy k8s
relega new my-agent --template agent --storage sqlite --mcp --voice --sandbox --deploy all

# Check Rust MSRV, local databases/Docker, and project feature configuration
relega doctor
```

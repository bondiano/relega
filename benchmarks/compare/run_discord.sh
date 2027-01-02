#!/usr/bin/env bash
set -euo pipefail

# D05 reproducible synthetic Discord Gateway (App vs Transport) & Ed25519 HTTP Interactions
# comparative benchmark harness (B01 compliant, >= 5 repeats).

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/benchmarks/compare/results}"
WARMUP="${WARMUP:-40}"
COUNT="${COUNT:-200}"
REPEATS="${REPEATS:-5}"

mkdir -p "$OUT_DIR"

echo "==> Building relega-bench (release)"
cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml" -p relega-bench

echo "==> Running D05 Discord synthetic Gateway (App vs Transport) & HTTP Interactions benchmarks"
"$ROOT_DIR/target/release/relega-bench" discord-bench \
  --warmup "$WARMUP" \
  --count "$COUNT" \
  --repeats "$REPEATS" \
  --json "$OUT_DIR/discord_summary.json"

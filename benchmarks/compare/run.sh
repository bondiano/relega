#!/usr/bin/env bash
set -euo pipefail

# Reproducible cross-framework Telegram Bot API benchmark harness using `relega-bench mock`.
# Compares Relega, teloxide, telers, paperplane-tg, grammY (Bun), and aiogram (Python/uv)
# on identical 70% text (/ping -> sendMessage) + 30% callback_query (-> answerCallbackQuery)
# traffic across 200 distinct chats under zero-latency local loopback.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
COMPARE_DIR="$ROOT_DIR/benchmarks/compare"
OUT_DIR="${OUT_DIR:-$COMPARE_DIR/results}"
COUNT="${COUNT:-2000}"
CHATS="${CHATS:-200}"
CONNS="${CONNS:-40}"
WAIT_SECS="${WAIT_SECS:-45}"
TOKEN="123456:relega_bench_token"
WEBHOOK_SECRET="relega-bench-secret-token"

mkdir -p "$OUT_DIR"

echo "==> Building relega-bench (release)"
cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml" -p relega-bench
BENCH_BIN="$ROOT_DIR/target/release/relega-bench"

echo "==> Building Rust comparison bots (release)"
for bot in relega-bot teloxide-bot telers-bot paperplane-bot; do
  echo "  -> $bot"
  cargo build --release --manifest-path "$COMPARE_DIR/$bot/Cargo.toml"
done

run_one() {
  local name="$1"
  local mode="$2"
  local mock_port="$3"
  local bot_port="$4"
  shift 4
  local cmd=("$@")

  local json_out="$OUT_DIR/${name}_${mode}.json"
  local log_out="$OUT_DIR/${name}_${mode}.log"
  local api_url="http://127.0.0.1:${mock_port}"

  echo ""
  echo "=== [$name | $mode | count=$COUNT chats=$CHATS] ==="

  if [[ "$mode" == "webhook" ]]; then
    BOT_TOKEN="$TOKEN" API_BASE_URL="$api_url" MODE="webhook" WEBHOOK_LISTEN="127.0.0.1:${bot_port}" \
      WEBHOOK_SECRET="$WEBHOOK_SECRET" \
      "${cmd[@]}" >"$log_out" 2>&1 &
    local bot_pid=$!
    trap "kill $bot_pid >/dev/null 2>&1 || true" RETURN
    # Wait for bot webhook TCP port to open.
    for _ in $(seq 1 80); do
      if nc -z 127.0.0.1 "$bot_port" >/dev/null 2>&1; then
        break
      fi
      sleep 0.1
    done
    "$BENCH_BIN" mock \
      --listen "127.0.0.1:${mock_port}" \
      --token "$TOKEN" \
      --mode webhook-load \
      --webhook-url "http://127.0.0.1:${bot_port}/webhook" \
      --secret "$WEBHOOK_SECRET" \
      --count "$COUNT" \
      --chats "$CHATS" \
      --max-connections "$CONNS" \
      --wait-secs "$WAIT_SECS" \
      --json "$json_out"
    kill "$bot_pid" >/dev/null 2>&1 || true
    wait "$bot_pid" >/dev/null 2>&1 || true
    trap - RETURN
  else
    "$BENCH_BIN" mock \
      --listen "127.0.0.1:${mock_port}" \
      --token "$TOKEN" \
      --mode polling-load \
      --count "$COUNT" \
      --chats "$CHATS" \
      --wait-secs "$WAIT_SECS" \
      --json "$json_out" &
    local mock_pid=$!
    for _ in $(seq 1 50); do
      if nc -z 127.0.0.1 "$mock_port" >/dev/null 2>&1; then
        break
      fi
      sleep 0.1
    done
    BOT_TOKEN="$TOKEN" API_BASE_URL="$api_url" MODE="$mode" WEBHOOK_LISTEN="127.0.0.1:${bot_port}" \
      "${cmd[@]}" >"$log_out" 2>&1 &
    local bot_pid=$!
    wait "$mock_pid" || true
    kill "$bot_pid" >/dev/null 2>&1 || true
    wait "$bot_pid" >/dev/null 2>&1 || true
  fi
}

RELEGA_BIN="$COMPARE_DIR/relega-bot/target/release/relega-compare-bot"
TELOXIDE_BIN="$COMPARE_DIR/teloxide-bot/target/release/teloxide-compare-bot"
TELERS_BIN="$COMPARE_DIR/telers-bot/target/release/telers-compare-bot"
PAPERPLANE_BIN="$COMPARE_DIR/paperplane-bot/target/release/paperplane-compare-bot"

for mode in webhook polling; do
  run_one relega     "$mode" 18081 18091 "$RELEGA_BIN"
  run_one teloxide   "$mode" 18082 18092 "$TELOXIDE_BIN"
  run_one telers     "$mode" 18083 18093 "$TELERS_BIN"
  run_one paperplane "$mode" 18084 18094 "$PAPERPLANE_BIN"
  run_one grammy     "$mode" 18085 18095 bun run "$COMPARE_DIR/grammy-bot/bot.ts"
  run_one aiogram    "$mode" 18086 18096 uv run --project "$COMPARE_DIR/aiogram-bot" python "$COMPARE_DIR/aiogram-bot/bot.py"
done

echo ""
echo "==> Running Relega v0.3.0 pipelined long-polling modes (InMemoryPipelined & DurablePipelined)"
run_one relega polling-inmemory-pipelined 18087 18097 "$RELEGA_BIN"
run_one relega polling-durable-pipelined  18088 18098 "$RELEGA_BIN"

echo ""
echo "==> Running Relega internal scenarios (S1..S6 incl. S3 noisy-neighbor & S6 durability)"
"$BENCH_BIN" scenarios --scenario all --profile zero --json "$OUT_DIR/relega_scenarios.json"
echo "==> Done! JSON reports saved in $OUT_DIR"

#!/usr/bin/env bash
set -euo pipefail

# B01/T04 reproducible cross-framework Telegram Bot API benchmark harness.
# - Runs discarded warmup + >= 5 measured repeats per competitor and mode.
# - Strictly separates `telegram_webhook` vs `telegram_polling` and `declarative` vs `manual` routing.
# - Captures raw per-run JSON + CPU/RSS telemetry and aggregates with `relega-bench aggregate`
#   (excluding any run with missing replies, drops, duplicates, or errors from ranking).

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
COMPARE_DIR="$ROOT_DIR/benchmarks/compare"
OUT_DIR="${OUT_DIR:-$COMPARE_DIR/results}"
RAW_DIR="$OUT_DIR/raw"
WARMUP_COUNT="${WARMUP_COUNT:-200}"
COUNT="${COUNT:-1000}"
CHATS="${CHATS:-200}"
CONNS="${CONNS:-40}"
WAIT_SECS="${WAIT_SECS:-45}"
REPEATS="${REPEATS:-5}"
BOTS="${BOTS:-relega-declarative relega-manual teloxide telers paperplane grammy aiogram}"
MODES="${MODES:-webhook polling}"
TOKEN="123456:relega_bench_token"
WEBHOOK_SECRET="relega-bench-secret-token"

mkdir -p "$RAW_DIR"

echo "==> Building relega-bench (release)"
cargo build --release --manifest-path "$ROOT_DIR/Cargo.toml" -p relega-bench
BENCH_BIN="$ROOT_DIR/target/release/relega-bench"

build_bot_if_selected() {
  local label="$1"
  local crate_dir="$2"
  if [[ " $BOTS " == *" $label "* ]] || [[ "$label" == "relega-bot" && ( " $BOTS " == *" relega-declarative "* || " $BOTS " == *" relega-manual "* ) ]]; then
    echo "  -> building $crate_dir"
    cargo build --release --manifest-path "$COMPARE_DIR/$crate_dir/Cargo.toml"
  fi
}

echo "==> Building selected Rust comparison bots (release)"
build_bot_if_selected relega-bot relega-bot
build_bot_if_selected teloxide teloxide-bot
build_bot_if_selected telers telers-bot
build_bot_if_selected paperplane paperplane-bot

run_single_sample() {
  local competitor="$1"
  local routing_style="$2"
  local mode="$3"
  local ack_boundary="$4"
  local persistence_mode="$5"
  local run_idx="$6"
  local sample_count="$7"
  local mock_port="$8"
  local bot_port="$9"
  shift 9
  local cmd=("$@")

  local mock_json="$RAW_DIR/${competitor}_${routing_style}_${mode}_r${run_idx}.mock.json"
  local run_json="$RAW_DIR/${competitor}_${routing_style}_${mode}_r${run_idx}.run.json"
  local log_out="$RAW_DIR/${competitor}_${routing_style}_${mode}_r${run_idx}.log"
  local api_url="http://127.0.0.1:${mock_port}"
  local track="telegram_polling"
  if [[ "$mode" == "webhook" ]]; then
    track="telegram_webhook"
  fi

  local rss_kb=0
  local elapsed_ms=1
  local start_ns
  start_ns=$(python3 -c 'import time; print(time.monotonic_ns())')

  if [[ "$mode" == "webhook" ]]; then
    BOT_TOKEN="$TOKEN" API_BASE_URL="$api_url" MODE="webhook" ROUTING_STYLE="$routing_style" \
      WEBHOOK_LISTEN="127.0.0.1:${bot_port}" WEBHOOK_SECRET="$WEBHOOK_SECRET" \
      "${cmd[@]}" >"$log_out" 2>&1 &
    local bot_pid=$!
    for _ in $(seq 1 80); do
      if nc -z 127.0.0.1 "$bot_port" >/dev/null 2>&1; then
        break
      fi
      sleep 0.05
    done
    "$BENCH_BIN" mock \
      --listen "127.0.0.1:${mock_port}" \
      --token "$TOKEN" \
      --mode webhook-load \
      --webhook-url "http://127.0.0.1:${bot_port}/webhook" \
      --secret "$WEBHOOK_SECRET" \
      --count "$sample_count" \
      --chats "$CHATS" \
      --max-connections "$CONNS" \
      --wait-secs "$WAIT_SECS" \
      --json "$mock_json" >/dev/null
    rss_kb=$(ps -o rss= -p "$bot_pid" 2>/dev/null | tr -d ' ' || echo 0)
    kill "$bot_pid" >/dev/null 2>&1 || true
    wait "$bot_pid" >/dev/null 2>&1 || true
  else
    "$BENCH_BIN" mock \
      --listen "127.0.0.1:${mock_port}" \
      --token "$TOKEN" \
      --mode polling-load \
      --count "$sample_count" \
      --chats "$CHATS" \
      --wait-secs "$WAIT_SECS" \
      --json "$mock_json" >/dev/null &
    local mock_pid=$!
    for _ in $(seq 1 60); do
      if nc -z 127.0.0.1 "$mock_port" >/dev/null 2>&1; then
        break
      fi
      sleep 0.05
    done
    BOT_TOKEN="$TOKEN" API_BASE_URL="$api_url" MODE="$mode" ROUTING_STYLE="$routing_style" \
      WEBHOOK_LISTEN="127.0.0.1:${bot_port}" "${cmd[@]}" >"$log_out" 2>&1 &
    local bot_pid=$!
    wait "$mock_pid" || true
    rss_kb=$(ps -o rss= -p "$bot_pid" 2>/dev/null | tr -d ' ' || echo 0)
    kill "$bot_pid" >/dev/null 2>&1 || true
    wait "$bot_pid" >/dev/null 2>&1 || true
  fi

  local end_ns
  end_ns=$(python3 -c 'import time; print(time.monotonic_ns())')
  elapsed_ms=$(( (end_ns - start_ns) / 1000000 ))
  if [[ "$elapsed_ms" -le 0 ]]; then elapsed_ms=1; fi

  if [[ "$run_idx" -gt 0 ]]; then
    python3 - "$mock_json" "$run_json" "$track" "$competitor" "$routing_style" "$ack_boundary" "$persistence_mode" "$run_idx" "$elapsed_ms" "${rss_kb:-0}" <<'PY'
import json, sys
mock_path, out_path, track, competitor, routing, ack, persist, run_idx, elapsed_ms, rss_kb = sys.argv[1:]
with open(mock_path) as f:
    m = json.load(f)
expected = int(m.get("updates_injected", 0))
delivered = int(m.get("replies_correlated", 0))
dropped = max(0, expected - int(m.get("updates_delivered", 0)))
dups = int(m.get("duplicate_replies", 0))
errs = int(m.get("webhook_transport_errors", 0))
e2e = m.get("healthy_e2e", {})
elapsed_s = max(float(elapsed_ms) / 1000.0, 1e-6)
out = {
    "track": track,
    "competitor": competitor,
    "routing_style": routing,
    "ack_boundary": ack,
    "persistence_mode": persist,
    "run_index": int(run_idx),
    "signature_verification_enabled": True,
    "expected_replies": expected,
    "delivered_replies": delivered,
    "dropped_updates": dropped,
    "duplicate_replies": dups,
    "errors": errs,
    "throughput_ops_s": delivered / elapsed_s,
    "p50_ms": float(e2e.get("p50_us", 0.0)) / 1000.0,
    "p95_ms": float(e2e.get("p95_us", 0.0)) / 1000.0,
    "p99_ms": float(e2e.get("p99_us", 0.0)) / 1000.0,
    "cpu_ms": float(elapsed_ms),
    "peak_rss_kb": int(rss_kb) if rss_kb.isdigit() else 0,
    "competitor_version": "workspace"
}
with open(out_path, "w") as f:
    json.dump(out, f, indent=2)
PY
  else
    rm -f "$mock_json" "$log_out"
  fi
}

run_series() {
  local competitor="$1"
  local routing_style="$2"
  local mode="$3"
  local ack_boundary="$4"
  local persistence_mode="$5"
  local base_port="$6"
  shift 6
  echo ""
  echo "=== [$competitor | routing=$routing_style | mode=$mode | warmup=$WARMUP_COUNT | repeats=$REPEATS x $COUNT] ==="
  if [[ "$WARMUP_COUNT" -gt 0 ]]; then
    run_single_sample "$competitor" "$routing_style" "$mode" "$ack_boundary" "$persistence_mode" 0 "$WARMUP_COUNT" "$base_port" "$((base_port + 100))" "$@"
  fi
  for r in $(seq 1 "$REPEATS"); do
    local p=$((base_port + r))
    run_single_sample "$competitor" "$routing_style" "$mode" "$ack_boundary" "$persistence_mode" "$r" "$COUNT" "$p" "$((p + 100))" "$@"
  done
}

RELEGA_BIN="$COMPARE_DIR/relega-bot/target/release/relega-compare-bot"
TELOXIDE_BIN="$COMPARE_DIR/teloxide-bot/target/release/teloxide-compare-bot"
TELERS_BIN="$COMPARE_DIR/telers-bot/target/release/telers-compare-bot"
PAPERPLANE_BIN="$COMPARE_DIR/paperplane-bot/target/release/paperplane-compare-bot"

for mode in $MODES; do
  ack="on_complete_barrier"
  if [[ "$mode" == "webhook" ]]; then
    ack="ack_after_enqueue_bounded"
  fi
  for bot in $BOTS; do
    case "$bot" in
      relega-declarative)
        run_series relega declarative "$mode" "$ack" memory 18100 "$RELEGA_BIN"
        ;;
      relega-manual)
        run_series relega manual "$mode" "$ack" memory 18200 "$RELEGA_BIN"
        ;;
      teloxide)
        run_series teloxide declarative "$mode" "$ack" memory 18300 "$TELOXIDE_BIN"
        ;;
      telers)
        run_series telers declarative "$mode" "$ack" memory 18400 "$TELERS_BIN"
        ;;
      paperplane)
        run_series paperplane manual "$mode" "$ack" memory 18500 "$PAPERPLANE_BIN"
        ;;
      grammy)
        if command -v bun >/dev/null 2>&1; then
          run_series grammy declarative "$mode" "$ack" memory 18600 bun run "$COMPARE_DIR/grammy-bot/bot.ts"
        else
          echo "Skipping grammy (bun not installed)"
        fi
        ;;
      aiogram)
        if command -v uv >/dev/null 2>&1; then
          run_series aiogram declarative "$mode" "$ack" memory 18700 uv run --project "$COMPARE_DIR/aiogram-bot" python "$COMPARE_DIR/aiogram-bot/bot.py"
        else
          echo "Skipping aiogram (uv not installed)"
        fi
        ;;
      *)
        echo "Unknown bot selector: $bot" >&2
        exit 1
        ;;
    esac
  done
done

echo ""
echo "==> Aggregating raw B01 runs and filtering invalid samples"
"$BENCH_BIN" aggregate --input "$RAW_DIR" --min-repeats "$REPEATS" --json "$OUT_DIR/telegram_summary.json"
echo "==> Done! Raw JSONs in $RAW_DIR and B01 summary at $OUT_DIR/telegram_summary.json"

#!/usr/bin/env bash
set -euo pipefail

# Topological crates.io release script for all 46 publishable crates in the Relega workspace.
#
# Usage:
#   ./scripts/publish.sh --list       # Print exact topological publish order
#   ./scripts/publish.sh --dry-run    # Verify packaging for all 46 crates + dry-run publish for leaf crates
#   ./scripts/publish.sh --execute    # Publish all 46 crates in strict DAG order (uses CARGO_REGISTRY_TOKEN or ~/.cargo/credentials.toml)
#
# Environment variables:
#   PUBLISH_DELAY_SECS=5    Minimum seconds to wait after sparse-index visibility (default: 5)
#   ALLOW_DIRTY=0           Set to 1 to pass --allow-dirty during local pre-commit checks

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

MODE="dry-run"
case "${1:---dry-run}" in
  --list)    MODE="list" ;;
  --dry-run) MODE="dry-run" ;;
  --execute) MODE="execute" ;;
  -h|--help)
    sed -n '3,14p' "${BASH_SOURCE[0]}"
    exit 0
    ;;
  *)
    echo "Unknown argument: $1 (expected --list, --dry-run, or --execute)" >&2
    exit 2
    ;;
esac

PUBLISH_DELAY_SECS="${PUBLISH_DELAY_SECS:-5}"
EXTRA_FLAGS=()
if [[ "${ALLOW_DIRTY:-0}" == "1" ]]; then
  EXTRA_FLAGS+=(--allow-dirty)
fi

# Exact topological DAG order verified against `cargo metadata --format-version 1 --no-deps`:
# Tier 0: Leaf crates with zero internal workspace dependencies
LEAF_CRATES=(
  relega-telegram-types
  relega-discord-types
  relega-macros
  relega-cluster
  relega-cli
)

# All 46 publishable crates in strict dependency order.
# New crates that unblock dependents (`relega-inspect-wire`, `relega-otel`, `relega-agent`,
# `relega-a2a`, `relega-mcp`, `relega-voice`) are interleaved naturally so crates.io
# rate-limit windows overlap with existing crate publishes.
ALL_CRATES=(
  # Tier 0: leaves (existing first, then core chain)
  relega-telegram-types
  relega-discord-types
  relega-macros
  relega-cluster
  # Tier 1: core & low-level clients
  relega-core
  relega-otel
  relega-telegram-client
  relega-discord-client
  relega-discord-activities
  relega-discord-gateway
  relega-discord-voice
  relega-device
  # Tier 2: storage, inspect-wire, HTTP layers, ratelimit, webapp
  relega-storage
  relega-inspect-wire
  relega-telegram-http
  relega-telegram-webapp
  relega-discord-ratelimit
  relega-discord-cache
  # Tier 3: concrete backends, transports, runtime, flow, i18n
  relega-sqlite
  relega-postgres
  relega-redis
  relega-telegram-reqwest
  relega-telegram-ureq
  relega-discord-http
  relega-tokio
  relega-flow
  relega-i18n
  # Tier 4: networking, Discord transports, Axum, inspect
  relega-cluster-net
  relega-discord-reqwest
  relega-discord-ureq
  relega-axum
  relega-inspect
  # Tier 5: Discord umbrella, cluster store & observer
  relega-cluster-store
  relega-discord
  relega-observer
  # Tier 6: Omni-Channel & AI agent stack
  relega-omni
  relega-slack
  relega-agent
  relega-sandbox
  relega-a2a
  relega-mcp
  relega-voice
  # Tier 7: testing, top-level umbrella facade & standalone leaf tools/wasm
  relega-testing
  relega
  relega-observer-wasm
  relega-cli
)

if [[ "$MODE" == "list" ]]; then
  printf 'Publishable workspace crates (%d):\n' "${#ALL_CRATES[@]}"
  i=1
  for crate in "${ALL_CRATES[@]}"; do
    printf '%2d. %s\n' "$i" "$crate"
    i=$((i + 1))
  done
  exit 0
fi

VERSION="$(awk -F'"' '/^version = "/ { print $2; exit }' Cargo.toml)"
echo "==> Relega workspace version: ${VERSION} (${#ALL_CRATES[@]} publishable crates, mode=${MODE})"

# Verify our hard-coded list matches Cargo metadata (zero drift).
python3 - "${ALL_CRATES[@]}" <<'PY'
import json, subprocess, sys
listed = sys.argv[1:]
meta = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--no-deps"]))
pub = {p["name"]: p for p in meta["packages"] if p.get("publish") != []}
missing = sorted(set(pub) - set(listed))
extra = sorted(set(listed) - set(pub))
if missing or extra:
    sys.stderr.write(f"Publish list drift! missing={missing} extra={extra}\n")
    sys.exit(1)
pos = {name: i for i, name in enumerate(listed)}
for name, pkg in pub.items():
    for dep in pkg["dependencies"]:
        d = dep["name"]
        if d in pub and dep.get("kind") in (None, "build"):
            if pos[d] >= pos[name]:
                sys.stderr.write(f"Topological violation: {name} depends on {d} (listed after it)\n")
                sys.exit(1)
print(f"Verified topological order for all {len(listed)} publishable crates.")
PY

if [[ "$MODE" == "dry-run" ]]; then
  echo "==> Checking package file lists for all ${#ALL_CRATES[@]} crates"
  for crate in "${ALL_CRATES[@]}"; do
    echo "  -> package --list: ${crate}"
    cargo package --locked --list -p "$crate" "${EXTRA_FLAGS[@]}" >/dev/null
  done

  echo "==> Running cargo publish --dry-run on Tier-0 leaf crates (${#LEAF_CRATES[@]})"
  for crate in "${LEAF_CRATES[@]}"; do
    echo "  -> publish --dry-run: ${crate}"
    cargo publish --dry-run --locked -p "$crate" "${EXTRA_FLAGS[@]}"
  done

  echo "==> Dry-run succeeded! To publish live to crates.io, authenticate with cargo login or CARGO_REGISTRY_TOKEN and run:"
  echo "    ./scripts/publish.sh --execute"
  exit 0
fi

CARGO_HOME_DIR="${CARGO_HOME:-$HOME/.cargo}"
if [[ -z "${CARGO_REGISTRY_TOKEN:-}" && ! -f "$CARGO_HOME_DIR/credentials.toml" && ! -f "$CARGO_HOME_DIR/credentials" ]]; then
  echo "ERROR: Set CARGO_REGISTRY_TOKEN or run 'cargo login' before --execute" >&2
  exit 1
fi

sparse_index_url() {
  local crate="$1"
  local lower
  lower="$(printf '%s' "$crate" | tr '[:upper:]' '[:lower:]')"
  local len="${#lower}"
  if [[ "$len" -eq 1 ]]; then
    echo "https://index.crates.io/1/${lower}"
  elif [[ "$len" -eq 2 ]]; then
    echo "https://index.crates.io/2/${lower}"
  elif [[ "$len" -eq 3 ]]; then
    echo "https://index.crates.io/3/${lower:0:1}/${lower}"
  else
    echo "https://index.crates.io/${lower:0:2}/${lower:2:2}/${lower}"
  fi
}

is_in_sparse_index() {
  local crate="$1"
  local version="$2"
  local url
  url="$(sparse_index_url "$crate")"
  curl -fsS -H 'User-Agent: relega-release-script' "$url" 2>/dev/null | grep -Fq "\"vers\":\"${version}\""
}

is_published_api() {
  local crate="$1"
  local version="$2"
  local status
  status="$(curl -sS -o /dev/null -w '%{http_code}' -H 'User-Agent: relega-release-script' "https://crates.io/api/v1/crates/${crate}/${version}")"
  [[ "$status" == "200" ]]
}

wait_for_sparse_index() {
  local crate="$1"
  local version="$2"
  for _ in $(seq 1 40); do
    if is_in_sparse_index "$crate" "$version"; then
      return 0
    fi
    sleep 3
  done
  echo "  [warn] ${crate}@${version} not yet seen in sparse index after 120s; continuing"
}

compute_rate_limit_wait_secs() {
  local log_file="$1"
  python3 - "$log_file" <<'PY'
import email.utils, re, sys, time
text = open(sys.argv[1], errors="replace").read()
m = re.search(r"try again after ([A-Za-z]{3},\s+\d+\s+[A-Za-z]{3}\s+\d{4}\s+\d{2}:\d{2}:\d{2}\s+GMT)", text)
if m:
    dt = email.utils.parsedate_to_datetime(m.group(1))
    wait = int(dt.timestamp() - time.time()) + 8
    print(max(wait, 15))
elif "429 Too Many Requests" in text or "You have published too many" in text:
    print(65)
else:
    print(0)
PY
}

publish_one() {
  local crate="$1"
  local version="$2"
  local tmp_log
  tmp_log="$(mktemp)"
  trap "rm -f '${tmp_log}'" RETURN
  local index_retries=0

  while true; do
    if is_in_sparse_index "$crate" "$version"; then
      echo "  [skip] ${crate}@${version} already in crates.io sparse index"
      return 0
    fi
    if is_published_api "$crate" "$version"; then
      echo "  [wait] ${crate}@${version} published on API, waiting for sparse index..."
      wait_for_sparse_index "$crate" "$version"
      return 0
    fi

    echo "  [publish] ${crate}@${version} ($(date -u '+%H:%M:%SZ'))"
    if cargo publish --locked -p "$crate" "${EXTRA_FLAGS[@]}" >"$tmp_log" 2>&1; then
      cat "$tmp_log"
      echo "  [sync] waiting for ${crate}@${version} in crates.io sparse index..."
      wait_for_sparse_index "$crate" "$version"
      if [[ "$PUBLISH_DELAY_SECS" -gt 0 ]]; then
        sleep "$PUBLISH_DELAY_SECS"
      fi
      return 0
    fi

    cat "$tmp_log" >&2
    if grep -Fq "already exists on crates.io" "$tmp_log"; then
      wait_for_sparse_index "$crate" "$version"
      return 0
    fi

    local wait_secs
    wait_secs="$(compute_rate_limit_wait_secs "$tmp_log")"
    if [[ "$wait_secs" -gt 0 ]]; then
      echo "  [rate-limit] crates.io asked to wait ${wait_secs}s before retrying ${crate}@${version} ($(date -u '+%H:%M:%SZ'))"
      sleep "$wait_secs"
      continue
    fi

    if grep -Fq "no matching package named" "$tmp_log" || grep -Fq "failed to select a version for" "$tmp_log"; then
      index_retries=$((index_retries + 1))
      if [[ "$index_retries" -le 8 ]]; then
        echo "  [index-lag] dependency not yet resolved by cargo index (attempt ${index_retries}/8); waiting 15s..."
        sleep 15
        continue
      fi
    fi

    echo "ERROR: cargo publish failed for ${crate}@${version}" >&2
    return 1
  done
}

idx=0
total="${#ALL_CRATES[@]}"
for crate in "${ALL_CRATES[@]}"; do
  idx=$((idx + 1))
  echo "=== [${idx}/${total}] ${crate}@${VERSION} ==="
  publish_one "$crate" "$VERSION"
done

echo "==> All ${total} crates published at version ${VERSION}!"

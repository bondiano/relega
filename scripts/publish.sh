#!/usr/bin/env bash
set -euo pipefail

# Topological crates.io release script for all 43 publishable crates in the Relega workspace.
#
# Usage:
#   ./scripts/publish.sh --list       # Print exact topological publish order
#   ./scripts/publish.sh --dry-run    # Verify packaging for all 43 crates + dry-run publish for leaf crates
#   ./scripts/publish.sh --execute    # Publish all 43 crates in strict DAG order (requires CARGO_REGISTRY_TOKEN)
#
# Environment variables:
#   PUBLISH_DELAY_SECS=20   Seconds to sleep after each newly published crate for sparse-index propagation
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

PUBLISH_DELAY_SECS="${PUBLISH_DELAY_SECS:-20}"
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

# All 43 publishable crates in strict dependency order
ALL_CRATES=(
  # Tier 0: leaves
  relega-telegram-types
  relega-discord-types
  relega-macros
  relega-cluster
  relega-cli
  # Tier 1: core & low-level clients
  relega-core
  relega-telegram-client
  relega-discord-client
  relega-discord-activities
  relega-discord-gateway
  relega-discord-voice
  relega-otel
  relega-device
  # Tier 2: storage, HTTP layers, ratelimit, webapp
  relega-storage
  relega-telegram-http
  relega-telegram-webapp
  relega-discord-ratelimit
  relega-discord-cache
  # Tier 3: concrete backends, transports, runtime, flow, i18n, inspect-wire
  relega-sqlite
  relega-postgres
  relega-redis
  relega-inspect-wire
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
  # Tier 5: Discord umbrella & observer
  relega-discord
  relega-observer
  relega-observer-wasm
  # Tier 6: Omni-Channel & AI agent stack
  relega-omni
  relega-agent
  relega-a2a
  relega-mcp
  relega-voice
  # Tier 7: testing & top-level umbrella facade
  relega-testing
  relega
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

  echo "==> Dry-run succeeded! To publish live to crates.io, set CARGO_REGISTRY_TOKEN and run:"
  echo "    ./scripts/publish.sh --execute"
  exit 0
fi

if [[ -z "${CARGO_REGISTRY_TOKEN:-}" ]]; then
  echo "ERROR: CARGO_REGISTRY_TOKEN must be set for --execute" >&2
  exit 1
fi

is_published() {
  local crate="$1"
  local version="$2"
  local status
  status="$(curl -sS -o /dev/null -w '%{http_code}' -H 'User-Agent: relega-release-script' "https://crates.io/api/v1/crates/${crate}/${version}")"
  [[ "$status" == "200" ]]
}

for crate in "${ALL_CRATES[@]}"; do
  if is_published "$crate" "$VERSION"; then
    echo "  [skip] ${crate}@${VERSION} already published on crates.io"
    continue
  fi
  echo "  [publish] ${crate}@${VERSION}"
  cargo publish --locked -p "$crate" "${EXTRA_FLAGS[@]}"
  if [[ "$PUBLISH_DELAY_SECS" -gt 0 ]]; then
    sleep "$PUBLISH_DELAY_SECS"
  fi
done

echo "==> All ${#ALL_CRATES[@]} crates published at version ${VERSION}."

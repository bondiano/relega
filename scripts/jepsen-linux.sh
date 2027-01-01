#!/usr/bin/env bash
# Level 4 Linux Kernel Nemesis Extension (`tc netem` + dynamic voter-port `iptables` + `tmpfs ENOSPC`).
#
# Runs the real multi-process Jepsen/Vörtex suite inside a Linux Docker container with:
#   - `tc qdisc netem` packet latency/jitter/loss/reordering on loopback,
#   - REAL dynamic `iptables` packet drops targeting the live voter TCP ports published via
#     `RELEGA_LINUX_PORT_FILE` (asymmetric leader isolation, NOT a dummy `--dport 1` rule!),
#   - a 4 MiB `tmpfs` mount (`RELEGA_ENOSPC_DIR=/tmp/relega-enospc`) triggering real kernel
#     `ENOSPC` on `RedbShardStore` + `NodeGroupWal` -> `StorageFailed -> Halted` safety and recovery,
#   - Helical bitrot (`.wal`/`.snap`/`group_wal`/`.redb`) and live `v3 <-> v4` rolling upgrade.
#
# Usage:
#   ./scripts/jepsen-linux.sh

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="${RELEGA_JEPSEN_IMAGE:-rust:1.100.1-bookworm}"
DOCKER_TARGET_VOL="${RELEGA_JEPSEN_TARGET_VOL:-relega-jepsen-linux-target}"

echo "+ Running Level 4 Linux Jepsen/Vörtex (tc netem + dynamic voter-port iptables + tmpfs ENOSPC) in Docker ($IMAGE)"

docker run --rm \
  --cap-add=NET_ADMIN \
  --tmpfs /tmp/relega-enospc:rw,size=4m \
  -v "$ROOT_DIR":/src:ro \
  -v "$DOCKER_TARGET_VOL":/target \
  -e CARGO_TARGET_DIR=/target \
  -e RELEGA_ENOSPC_DIR=/tmp/relega-enospc \
  "$IMAGE" \
  bash -euxo pipefail -c '
    apt-get update -qq
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq iproute2 iptables pkg-config libssl-dev >/dev/null
    cd /src

    # 1. Verify real kernel ENOSPC (RedbShardStore + NodeGroupWal) -> Halted -> recovery on 4 MiB tmpfs!
    cargo test --locked --release -p relega-cluster-store --test jepsen_vortex jepsen_enospc_disk_full_halted_and_recovery -- --exact --nocapture

    # 2. Apply real Linux tc netem (jitter + packet loss + reorder) on loopback + dynamic iptables
    #    asymmetric leader port isolation reading live voter ports from RELEGA_LINUX_PORT_FILE!
    PORT_FILE="/tmp/relega-voter-ports.txt"
    rm -f "$PORT_FILE"
    IPTABLES_PORT=""

    cleanup() {
      tc qdisc del dev lo root 2>/dev/null || true
      if [ -n "${IPTABLES_PORT:-}" ]; then
        iptables -D OUTPUT -o lo -p tcp --dport "$IPTABLES_PORT" -j DROP 2>/dev/null || true
      fi
      rm -f "$PORT_FILE"
    }
    trap cleanup EXIT

    tc qdisc replace dev lo root netem delay 8ms 4ms loss 1% reorder 5% 50%

    # Background kernel-iptables nemesis: waits for live voter port table, isolates voter 1 port
    # asymmetrically for 1.5s using real netfilter DROP, then heals!
    (
      for _ in $(seq 1 100); do
        if [ -s "$PORT_FILE" ]; then
          PORT=$(awk -F= "$1 == 1 { print \$2; exit }" "$PORT_FILE" || true)
          if [ -n "$PORT" ]; then
            echo "+ Linux iptables nemesis: asymmetrically dropping lo tcp dport=$PORT for 1.5s"
            iptables -A OUTPUT -o lo -p tcp --dport "$PORT" -j DROP
            sleep 1.5
            iptables -D OUTPUT -o lo -p tcp --dport "$PORT" -j DROP || true
            echo "+ Linux iptables nemesis: healed lo tcp dport=$PORT"
          fi
          break
        fi
        sleep 0.1
      done
    ) &
    NEMESIS_PID=$!

    RELEGA_LINUX_PORT_FILE="$PORT_FILE" \
      cargo test --locked --release -p relega-cluster-store --test jepsen_vortex jepsen_vortex_5_os_processes_sigkill_sigstop_proxy_porcupine_elle_and_delivery -- --exact --nocapture
    wait "$NEMESIS_PID" || true

    # 3. Run Helical bitrot, live v3<->v4 rolling upgrade, and Porcupine/Elle negative controls!
    cargo test --locked --release -p relega-cluster-store --test jepsen_vortex jepsen_helical_bitrot_wal_snap_group_wal_and_redb -- --exact --nocapture
    cargo test --locked --release -p relega-cluster-store --test jepsen_vortex jepsen_live_rolling_upgrade_v3_to_v4_five_os_processes -- --exact --nocapture
    cargo test --locked --release -p relega-cluster-store --test jepsen_vortex porcupine_and_elle_negative_controls_reject_violations -- --exact --nocapture
  '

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
  -e RELEGA_RUN_NETEM_BENCH="${RELEGA_RUN_NETEM_BENCH:-0}" \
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
    IPTABLES_PORT_FILE="/tmp/relega-iptables-port.txt"
    rm -f "$PORT_FILE" "$IPTABLES_PORT_FILE"

    cleanup() {
      tc qdisc del dev lo root 2>/dev/null || true
      if [ -s "$IPTABLES_PORT_FILE" ]; then
        local dropped_port
        dropped_port="$(cat "$IPTABLES_PORT_FILE" 2>/dev/null || true)"
        if [ -n "$dropped_port" ]; then
          iptables -D OUTPUT -o lo -p tcp --dport "$dropped_port" -j DROP 2>/dev/null || true
        fi
      fi
      rm -f "$PORT_FILE" "$IPTABLES_PORT_FILE"
    }
    trap cleanup EXIT

    tc qdisc replace dev lo root netem delay 8ms 4ms loss 1% reorder 5% 50%

    # Background kernel-iptables nemesis: waits for live voter port table, isolates voter 1 port
    # asymmetrically for 1.5s using real netfilter DROP, then heals!
    (
      set -euo pipefail
      PORT=""
      for _ in $(seq 1 200); do
        if [ -s "$PORT_FILE" ]; then
          PORT="$(grep -m1 "^1=" "$PORT_FILE" | cut -d= -f2 || true)"
          if [ -n "$PORT" ]; then
            break
          fi
        fi
        sleep 0.1
      done
      if [ -z "$PORT" ]; then
        echo "ERROR: Linux iptables nemesis timed out waiting for voter 1 port in $PORT_FILE" >&2
        exit 1
      fi
      echo "$PORT" > "$IPTABLES_PORT_FILE"
      echo "+ Linux iptables nemesis: asymmetrically dropping lo tcp dport=$PORT for 1.5s"
      iptables -A OUTPUT -o lo -p tcp --dport "$PORT" -j DROP
      sleep 1.5
      iptables -D OUTPUT -o lo -p tcp --dport "$PORT" -j DROP
      rm -f "$IPTABLES_PORT_FILE"
      echo "+ Linux iptables nemesis: healed lo tcp dport=$PORT"
    ) &
    NEMESIS_PID=$!

    RELEGA_LINUX_PORT_FILE="$PORT_FILE" \
      cargo test --locked --release -p relega-cluster-store --test jepsen_vortex jepsen_vortex_5_os_processes_sigkill_sigstop_proxy_porcupine_elle_and_delivery -- --exact --nocapture
    wait "$NEMESIS_PID"

    # 3. Run Helical bitrot, live v3<->v4 rolling upgrade, and Porcupine/Elle negative controls!
    cargo test --locked --release -p relega-cluster-store --test jepsen_vortex jepsen_helical_bitrot_wal_snap_group_wal_and_redb -- --exact --nocapture
    cargo test --locked --release -p relega-cluster-store --test jepsen_vortex jepsen_live_rolling_upgrade_v3_to_v4_five_os_processes -- --exact --nocapture
    cargo test --locked --release -p relega-cluster-store --test jepsen_vortex porcupine_and_elle_negative_controls_reject_violations -- --exact --nocapture

    # 4. Optional realistic multi-AZ RTT benchmark (`tc netem delay 2ms 0.5ms`) for Phase 6 evidence!
    if [ "${RELEGA_RUN_NETEM_BENCH:-0}" = "1" ]; then
      echo "+ Running Phase 6 realistic multi-AZ RTT benchmark (tc netem delay 2ms 0.5ms)"
      tc qdisc replace dev lo root netem delay 2ms 0.5ms
      cargo test --locked --release -p relega-cluster-store --test cluster_store_bench bench_0_durable_host_redb_baseline -- --ignored --exact --nocapture
    fi
  '

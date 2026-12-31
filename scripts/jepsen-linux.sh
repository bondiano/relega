#!/usr/bin/env bash
# Level 4 Linux Kernel Nemesis Extension (`tc netem` + `iptables` + `tmpfs ENOSPC`).
#
# Runs the real multi-process Jepsen/Vörtex suite inside a Linux Docker container with:
#   - `tc qdisc netem` packet latency/jitter/loss/reordering on loopback,
#   - `iptables` packet fault verification, and
#   - a 4 MiB `tmpfs` mount (`RELEGA_ENOSPC_DIR=/tmp/relega-enospc`) triggering real kernel
#     `ENOSPC` -> `StorageFailed -> Halted` safety and clean post-cleanup recovery.
#
# Usage:
#   ./scripts/jepsen-linux.sh

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="${RELEGA_JEPSEN_IMAGE:-rust:1.100.1-bookworm}"
DOCKER_TARGET_VOL="${RELEGA_JEPSEN_TARGET_VOL:-relega-jepsen-linux-target}"

echo "+ Running Level 4 Linux Jepsen/Vörtex (tc netem + iptables + tmpfs ENOSPC) in Docker ($IMAGE)"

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

    # 1. Verify real kernel ENOSPC -> StorageFailed -> Halted -> recovery on 4 MiB tmpfs!
    cargo test --locked --release -p relega-cluster-store --test jepsen_vortex jepsen_enospc_disk_full_halted_and_recovery -- --exact --nocapture

    # 2. Apply real Linux tc netem (jitter + packet loss + reorder) on loopback and run 5-OS-process Jepsen/Vörtex!
    tc qdisc replace dev lo root netem delay 8ms 4ms loss 1% reorder 5% 50%
    iptables -A OUTPUT -o lo -p tcp --dport 1 -j DROP
    trap "tc qdisc del dev lo root 2>/dev/null || true; iptables -D OUTPUT -o lo -p tcp --dport 1 -j DROP 2>/dev/null || true" EXIT

    cargo test --locked --release -p relega-cluster-store --test jepsen_vortex jepsen_vortex_5_os_processes_sigkill_sigstop_proxy_porcupine_elle_and_delivery -- --exact --nocapture
    cargo test --locked --release -p relega-cluster-store --test jepsen_vortex porcupine_and_elle_negative_controls_reject_violations -- --exact --nocapture
  '

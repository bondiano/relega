# Relega Production Deploy Kits (`v0.4.0`)

Reference container, Docker Compose, and Kubernetes Helm deployment kits for Relega bots, durable AI agents, and replicated `relega-cluster-net` StatefulSets.

## Contents

- [`Dockerfile`](Dockerfile): Multi-stage Rust 1.94 build producing both a `runtime-distroless` target (`gcr.io/distroless/cc-debian12:nonroot`, default) and a `runtime-cluster` non-root slim target with `curl` for Kubernetes `preStop` cluster drain hooks.
- [`docker-compose.yml`](docker-compose.yml): Complete local/staging production stack wiring your Relega service with PostgreSQL 17 (`pgvector`), Valkey 8 / Redis, Jaeger v2 (OTLP HTTP `4318`), Prometheus, and Grafana pre-loaded with [`examples/grafana/relega.json`](../examples/grafana/relega.json).
- [`helm/relega/`](helm/relega/Chart.yaml): Helm v3 chart deploying a `relega-cluster-net` `StatefulSet` with headless Service DNS seed discovery (`SeedEndpoint::HostPort`), mTLS volume mounts, quorum-preserving `PodDisruptionBudget`, `/healthz` + `/readyz` probes, and `lifecycle.preStop` calling `POST /_relega/cluster/drain`.

## Quick Start

```sh
# 1. Build a minimal distroless container for any workspace binary
docker build -f deploy/Dockerfile --build-arg BIN_NAME=relega-agent-example -t relega-agent:0.4.0 .

# 2. Launch the full observability + database stack
docker compose -f deploy/docker-compose.yml up -d

# 3. Render or install the 3-voter Kubernetes StatefulSet Helm chart
helm template relega deploy/helm/relega --set image.repository=ghcr.io/your-org/relega-bot
```

To generate customized deployment files for a brand-new standalone project, use `relega-cli`:

```sh
relega new my-agent --template agent --storage postgres --otel --deploy all
```

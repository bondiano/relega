# syntax=docker/dockerfile:1.7

ARG RUST_VERSION=1.94
ARG BIN_NAME=relega-agent-example
# Pass `--build-arg CARGO_FEATURES=cluster` (or target a cluster binary) to enable Bifrost cluster mode.
ARG CARGO_FEATURES=""

FROM rust:${RUST_VERSION}-bookworm AS builder

WORKDIR /app

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    libssl-dev \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY . .

ARG BIN_NAME
ARG CARGO_FEATURES
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/app/target \
    if [ -n "${CARGO_FEATURES}" ]; then \
        cargo build --release --locked --bin "${BIN_NAME}" --features "${CARGO_FEATURES}"; \
    else \
        cargo build --release --locked --bin "${BIN_NAME}"; \
    fi && \
    cp "/app/target/release/${BIN_NAME}" /usr/local/bin/relega-app

# Hardened non-root cluster runtime. Uses native `--drain` CLI flag for Kubernetes `preStop`
# hooks (zero `/bin/sh` or `curl` dependency, matching `runtime-distroless`).
FROM debian:bookworm-slim AS runtime-cluster

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    libssl3 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home --shell /usr/sbin/nologin relega \
    && mkdir -p /var/lib/relega /etc/relega/tls \
    && chown -R 10001:10001 /var/lib/relega /etc/relega

COPY --from=builder /usr/local/bin/relega-app /usr/local/bin/relega-app

USER 10001:10001
WORKDIR /var/lib/relega

ENV RUST_LOG=info,relega=info \
    RELEGA_DATA_DIR=/var/lib/relega

EXPOSE 8080 7000 9091

ENTRYPOINT ["/usr/local/bin/relega-app"]

# Minimal distroless runtime (default final stage) for single-node bots and stateless webhooks.
FROM gcr.io/distroless/cc-debian12:nonroot AS runtime-distroless

COPY --from=builder /usr/local/bin/relega-app /usr/local/bin/relega-app

USER 65532:65532
WORKDIR /tmp

ENV RUST_LOG=info,relega=info

EXPOSE 8080 9091

ENTRYPOINT ["/usr/local/bin/relega-app"]

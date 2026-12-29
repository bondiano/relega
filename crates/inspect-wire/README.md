# relega-inspect-wire

Transport-agnostic JSON wire data-transfer objects, cluster topology snapshots, and deterministic Rust reproducer formatters shared between `relega-inspect`, `relega-cluster-net`, `relega-observer`, and `relega-observer-wasm`.

Designed with zero async runtime, HTTP, TLS, or OS-socket dependencies so both native binaries and `wasm32-unknown-unknown` browser observers share the exact same wire schema.

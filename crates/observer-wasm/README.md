# relega-observer-wasm

Browser WebAssembly bridge and deterministic incident-response simulator powering the interactive Relega TUI Operations mini-course (`/course/observer/`).

Compiles the real pure MVU core of `relega-observer` (`ratatui 0.30` + `tachyonfx 0.25`) together with `relega-cluster::sim::Network` and `relega-storage::MemoryDurableHost`, rendered to HTML5 Canvas via `ratzilla 0.3`.

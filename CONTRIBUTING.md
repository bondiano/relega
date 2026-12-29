# Contributing to Relega

Thanks for your interest in contributing to Relega!

## Prerequisites

- Rust toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml) (MSRV: `1.94`, Edition `2024`)
- [`just`](https://github.com/casey/just) (optional, wraps `cargo relega` commands from [`justfile`](justfile))

## Local Checks

Run the same checks CI executes before opening a pull request:

```sh
just fmt      # format workspace
just lint     # dependency graph, codegen sync, style, clippy, cargo-machete, cargo-deny
just test     # workspace unit, integration, and doc tests
just doc      # rustdoc across feature combinations with warnings denied
```

Or run everything in one command:

```sh
just check
```

To preview the bilingual documentation site locally:

```sh
just book-serve
```

## Guidelines

- Keep crate boundaries clean (`just graph` / `cargo relega graph` enforces layering, including zero Telegram dependencies in neutral/Discord builds and `#![no_std]` compatibility in core/client crates).
- Do not introduce `unsafe` code (`unsafe_code = "forbid"` workspace-wide).
- Keep generated Telegram Bot API and Discord API tables in sync (`just codegen-check` and `just api-check`).
- Add focused tests covering observable behavior and feature combinations.

## Licensing

By contributing to Relega, you agree that your contributions are dual-licensed under the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option.

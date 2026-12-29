# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users
Rust systems engineers, backend and distributed-systems architects, and infrastructure builders evaluating or adopting a deterministic stateful actor framework that spans single-node services, multi-channel agents (Telegram, Discord, Web, ESP32), transactional domain models, and replicated clusters.

## Product Purpose
Relega is a typed Rust framework (`edition = 2024`, `unsafe_code = "forbid"`) for stateful actors and distributed systems. Applied channels (**Telegram Bot API 10.5**, **native Discord API v10** without `twilight`, **LLM streaming & multi-turn bots**, Web/Axum WebSockets, Omni-Channel shared sessions, ESP32 `#![no_std]` devices) and transactional domains (TigerBeetle-inspired double-entry ledgers, two-phase holds, bookings, workflows) run as applications on top of a single `#![no_std]` actor core (`decide → evolve`).

The public web presence (`https://bondiano.github.io/relega/`, bilingual EN + RU) must:
1. Position Relega unmistakably as a serious stateful actor & distributed-systems framework in Rust while showcasing Telegram, Discord, and LLM bots as concrete applied examples alongside transactional actors.
2. Provide deep, readable, technically authoritative documentation (Starlight) covering all crates, DSLs, channels, storage, and cluster internals.
3. Offer an interactive **Architecture** explorer (renamed from "Atlas" / «Атлас» to **Architecture** / **«Архитектура»** in all user-facing navigation and copy, while keeping existing `/atlas/` and `/ru/atlas/` routes live for URL continuity) that deeply explains Relega's architecture, approaches, and transactional actor examples inspired by TigerBeetle—with the old "Verification / Checks" («Проверки») tab removed.
4. Provide an interactive **Courses** hub (`/course/` and `/ru/course/`) unifying three browser-native tracks with shared `localStorage` progress:
   - **Actor Model Fundamentals** (`/course/actors/`, 10 bilingual lessons + 5 vanilla TS labs + quizzes adapted from `batschool` onto real Relega & Rust primitives),
   - **Distributed Systems Course** (`/course/distributed-systems/`, inspired by Fly.io's Gossip Glomers / Maelstrom challenges 1–6, with client-side redirects from legacy `/course/#<slug>` hashes), and
   - **TUI Operations Mini-Course** (`/course/observer/`, 10 live incident cases + Chaos Lab running the real Rust `relega-observer` TUI compiled to WebAssembly via `ratzilla` over `relega-cluster::sim::Network` and `MemoryDurableHost`).

## Positioning
One `#![no_std]` Rust actor core (`relega-core`) and zero-dependency Sans-I/O Paxos consensus engine (`relega-cluster`, verified with TLA+/TLC and 64-seed DST) execute the same typed domain state machines across in-memory FIFO mailboxes, SQLite WAL / PostgreSQL 17 / Redis durable two-transaction hosts, ESP32 flash storage, and live TCP+mTLS clusters—catching missing dependencies (`Res<T>`), missing permissions (`Grant<T>`), oversized callbacks, and broken dialog transitions at `cargo build`.

## Operating Context
Developers read Relega's landing page, Starlight documentation, Architecture Atlas, and Distributed Systems Course on desktop and mobile browsers (light and dark themes) while building Rust services, reviewing architecture decisions, comparing actor/consensus models, or migrating from `teloxide`, `aiogram v3`, or `Telega`. The site is built with Astro 7 + Starlight (`website/`) and deployed statically to GitHub Pages under base path `/relega/`.

## Capabilities and Constraints
- **Repository & Build:** Astro 7 + Starlight in `website/`, using `bun run build` (`sync-assets` + `astro build` + `post-build.mjs`), Pagefind search, and Shiki/Expressive Code syntax highlighting.
- **Bilingual parity:** Full English (`/`, `/docs/`, `/atlas/`, `/course/`) and Russian (`/ru/`, `/ru/docs/`, `/ru/atlas/`, `/ru/course/`) routes must stay synchronized with working locale switching and `hreflang` links.
- **Preserve documentation chapters:** Keep the existing Starlight documentation chapter routes and technical facts accurate to the workspace crates (`relega-core`, `relega-tokio`, `relega-flow`, `relega-storage`, `relega-sqlite`, `relega-postgres`, `relega-redis`, `relega-cluster`, `relega-cluster-net`, `relega-device`, `relega-discord`, `relega-omni`, `relega-telegram-*`, `relega-testing`).
- **Architecture explorer naming & scope:** Rename all user-facing labels from "Atlas" / «Атлас» to **"Architecture" / «Архитектура»** while preserving existing `/atlas/` and `/ru/atlas/` routes so existing links never break. Remove the "Verification / Checks" (`checks`) section and test-suite listing; deepen architectural explanations, design approaches, and add transactional actor examples inspired by TigerBeetle (double-entry transfers, two-phase holds, idempotent keys, per-account serialization, crash recovery) plus applied Telegram/Discord/LLM bot examples.
- **Anti-patterns to avoid:** Never ship a flat white/blue generic SaaS look with plain buttons and abstract gradients in place of concrete subject illustrations, and never simplify away technical depth (real Rust types, consensus/Paxos boundaries, transactional invariants).
- **Course scope:** Dedicated top-level `/course/` and `/ru/course/` interactive distributed systems course inspired by Fly.io `dist-sys` (Gossip Glomers 1–6: Echo, Unique IDs, Broadcast & Network Partitions, Grow-Only Counter, Kafka-Style Replicated Log, Totally-Available Transactions) with live interactive network topology & packet/partition visualization and Relega-aligned Rust explanations.
- **Truthfulness:** Never invent fake benchmarks, customer logos, testimonials, or unimplemented Rust APIs. Clearly label simulated/demonstration topologies and transactional examples as interactive illustrations of Relega's real primitives.

## Brand Commitments
- **Name:** `Relega` (must be preserved).
- **Routes & docs structure:** Preserve EN/RU route structure and Starlight docs chapter slugs; add `/course/` and `/ru/course/` in primary navigation alongside Docs, Atlas, and API.
- **Logo & visual assets:** Existing `relega.svg` mark and old raster illustrations (`docs/assets/*.jpg`) may be reimagined and replaced with new bespoke authored artwork and an upgraded mark that fits the new visual world. Existing D2 and TLA+ technical diagrams under `docs/diagrams/` remain available for technical documentation pages.
- **Reference bar (not literal clone):** User referenced `tigerbeetle.com` for transactional actor examples & depth, and `fly.io/dist-sys/` for distributed-systems pedagogy.

## Evidence on Hand
- Real Rust workspace crates (`crates/*`), verified TLA+ specs (`specs/tla/`), 28 D2 architecture diagrams & 3 TLC quotient graphs (`docs/diagrams/`), 13 runnable examples (`examples/*`), and complete bilingual Markdown docs (`website/src/content/docs/`).
- No third-party customer testimonials or production case studies on hand—do not fabricate any.

## Product Principles
1. **Mechanism over slogans:** Show real Rust types, real state transitions, live network packets, and concrete failure boundaries instead of abstract marketing claims.
2. **One core, many hosts:** Always make the separation between pure domain logic (`decide → evolve`), state ownership/durability, and channel I/O visually and structurally unmistakable.
3. **Interactive understanding:** Architecture and distributed systems are best understood by stepping through partitions, fencing epochs, outboxes, and transactional ledgers interactively.
4. **Compile-time honesty:** Surface exact guarantees and exact trade-offs (CAP, isolation levels, `Unknown` outbox states, quorum loss) plainly without hand-waving.

## Accessibility & Inclusion
- Full keyboard navigation, visible focus states, WCAG AA contrast in both light and dark modes, `prefers-reduced-motion` support for all network/diagram animations, and full Cyrillic + Latin typographic fidelity.

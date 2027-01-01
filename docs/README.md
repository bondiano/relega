# Relega Documentation & Assets

The full bilingual Relega documentation site (built with Astro + Starlight) lives online:

- **English Site & Docs:** [bondiano.github.io/relega/](https://bondiano.github.io/relega/) · [Documentation Hub](https://bondiano.github.io/relega/docs/) · [Interactive Atlas](https://bondiano.github.io/relega/atlas/)
- **Русский сайт и документация:** [bondiano.github.io/relega/ru/](https://bondiano.github.io/relega/ru/) · [Центр документации](https://bondiano.github.io/relega/ru/docs/) · [Интерактивный атлас](https://bondiano.github.io/relega/ru/atlas/)
- **API reference:** [API Explorer](https://bondiano.github.io/relega/api/) · [Справочник API](https://bondiano.github.io/relega/ru/api/) · [Rustdoc](https://bondiano.github.io/relega/rustdoc/relega/index.html)

## Repository Layout

- **Documentation sources (EN + RU):** [`website/src/content/docs/`](../website/src/content/docs/) (build locally with `cargo relega book` or `cargo relega book --serve --open`).
- **Process & architecture diagrams (D2 & TLA+):** [`docs/diagrams/`](diagrams/README.md)
- **Architecture Decision Records (ADRs):** [`docs/decisions/`](decisions/README.md)
- **Shared crate & README imagery:** [`docs/assets/`](assets/)

---
name: Relega
description: Braun/Ulm precision engineering manual and anodized-charcoal drafting apparatus for a typed Rust stateful actor framework.
colors:
  signal-vermilion: "#cf4520"
  vermilion-ink: "#c8441e"
  vermilion-deep: "#a83413"
  vermilion-lifted: "#df562e"
  vermilion-dark-accent: "#eb663f"
  vermilion-tint: "#f3e2d8"
  vermilion-tint-dark: "#34211c"
  blueprint-cobalt: "#1d4e89"
  blueprint-cobalt-dark: "#74a9eb"
  oxidized-brass: "#b47b19"
  runtime-ochre: "#9b6712"
  runtime-ochre-dark: "#e0b254"
  verdigris-core: "#146a5d"
  verdigris-core-dark: "#4ec8b3"
  terracotta-storage: "#a84e1b"
  terracotta-storage-dark: "#eb9356"
  cluster-crimson: "#be3626"
  cluster-crimson-dark: "#f27263"
  limestone-ground: "#f1eee5"
  limestone-paper: "#e8e6d9"
  limestone-surface: "#e3dfd2"
  limestone-chrome: "#f6f4ec"
  limestone-code: "#eae7dc"
  limestone-code-border: "#cbc6b5"
  limestone-rule: "#d0cbb9"
  limestone-rule-strong: "#aaa38e"
  graphite-prose: "#2b2e35"
  drafting-slate: "#55575d"
  ash-quiet: "#717378"
  anodized-charcoal: "#181a20"
  charcoal-ground-dark: "#17191f"
  charcoal-paper-dark: "#1d2028"
  anodized-bay-surface: "#21242c"
  charcoal-surface-dark: "#232731"
  brushed-steel: "#2b2f38"
  brushed-steel-hover: "#3c424d"
  recessed-rail-dark: "#13151a"
  anodized-bay-rule: "#313642"
  anodized-bay-rule-strong: "#464e5e"
  archival-cream: "#efece0"
  warm-ivory: "#fffaf4"
  cream-prose: "#d2d0c5"
  pewter-muted: "#9b9c95"
typography:
  display:
    fontFamily: "'Carlito', system-ui, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif"
    fontSize: "3.95rem"
    fontWeight: 700
    lineHeight: 1.02
    letterSpacing: "-0.025em"
  headline:
    fontFamily: "'Carlito', system-ui, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif"
    fontSize: "2.65rem"
    fontWeight: 700
    lineHeight: 1.1
    letterSpacing: "-0.028em"
  title:
    fontFamily: "'Carlito', system-ui, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif"
    fontSize: "1.55rem"
    fontWeight: 700
    lineHeight: 1.2
    letterSpacing: "-0.022em"
  subtitle:
    fontFamily: "'Carlito', system-ui, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif"
    fontSize: "1.22rem"
    fontWeight: 700
    lineHeight: 1.25
    letterSpacing: "-0.015em"
  body:
    fontFamily: "'Carlito', system-ui, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif"
    fontSize: "1rem"
    fontWeight: 400
    lineHeight: 1.7
    letterSpacing: "0em"
  ui-label:
    fontFamily: "'Carlito', system-ui, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif"
    fontSize: "0.94rem"
    fontWeight: 700
    lineHeight: 1.22
    letterSpacing: "-0.005em"
  code-block:
    fontFamily: "'JetBrains Mono', ui-monospace, 'SFMono-Regular', Menlo, Consolas, monospace"
    fontSize: "0.84rem"
    fontWeight: 400
    lineHeight: 1.6
    letterSpacing: "0em"
    fontFeature: '"liga" 0, "calt" 0'
  mono-label:
    fontFamily: "'JetBrains Mono', ui-monospace, 'SFMono-Regular', Menlo, Consolas, monospace"
    fontSize: "0.75rem"
    fontWeight: 700
    lineHeight: 1.3
    letterSpacing: "0.04em"
    fontFeature: '"tnum" 1'
rounded:
  xs: "4px"
  sm: "5px"
  md: "6px"
  control: "7px"
  card: "8px"
  panel: "9px"
  frame: "10px"
  pill: "999px"
spacing:
  xs: "4px"
  sm: "8px"
  md: "16px"
  lg: "24px"
  xl: "32px"
  2xl: "52px"
  header-height: "56px"
  subbar-height: "48px"
  spine-width: "22px"
  sidebar-width: "18.25rem"
  content-measure: "50rem"
  container-max: "1320px"
components:
  button-primary:
    backgroundColor: "{colors.signal-vermilion}"
    textColor: "{colors.warm-ivory}"
    typography: "{typography.ui-label}"
    rounded: "{rounded.control}"
    padding: "10px 18px"
    height: "44px"
  button-primary-hover:
    backgroundColor: "{colors.vermilion-lifted}"
    textColor: "{colors.warm-ivory}"
  button-secondary:
    backgroundColor: "{colors.brushed-steel}"
    textColor: "{colors.archival-cream}"
    typography: "{typography.ui-label}"
    rounded: "{rounded.control}"
    padding: "10px 18px"
    height: "44px"
  button-secondary-hover:
    backgroundColor: "{colors.brushed-steel-hover}"
    textColor: "{colors.archival-cream}"
  button-limestone:
    backgroundColor: "{colors.limestone-paper}"
    textColor: "{colors.anodized-charcoal}"
    typography: "{typography.ui-label}"
    rounded: "{rounded.control}"
    padding: "10px 18px"
    height: "44px"
  button-limestone-hover:
    backgroundColor: "{colors.limestone-chrome}"
    textColor: "{colors.anodized-charcoal}"
  nav-tab:
    backgroundColor: "{colors.charcoal-surface-dark}"
    textColor: "{colors.cream-prose}"
    typography: "{typography.ui-label}"
    padding: "0 20px 0 14px"
    height: "40px"
  nav-tab-active:
    backgroundColor: "{colors.limestone-paper}"
    textColor: "{colors.anodized-charcoal}"
    height: "43px"
  install-rail:
    backgroundColor: "{colors.recessed-rail-dark}"
    textColor: "{colors.cream-prose}"
    typography: "{typography.code-block}"
    rounded: "{rounded.control}"
    padding: "0 7px 0 12px"
    height: "44px"
  sidebar-bus-item:
    backgroundColor: "{colors.limestone-ground}"
    textColor: "{colors.drafting-slate}"
    rounded: "{rounded.sm}"
    padding: "4px 10px"
    height: "30px"
  sidebar-bus-item-active:
    backgroundColor: "{colors.limestone-chrome}"
    textColor: "{colors.anodized-charcoal}"
  datasheet-card:
    backgroundColor: "{colors.limestone-chrome}"
    textColor: "{colors.anodized-charcoal}"
    rounded: "{rounded.panel}"
    padding: "12px 15px"
---

# Design System: Relega

## Overview
**Creative North Star: "The Drafting Apparatus"**

Relega's web presence behaves like a Braun/Ulm technical instruction manual bound directly to a machined anodized-charcoal control bay. Rather than borrowing the generic white-and-cobalt SaaS developer template, flat paper-thin buttons, or decorative marketing gradients, every surface treats stateful Rust actors, transactional ledgers, and Paxos consensus clusters as physical switching machinery documented on toothy drafted limestone paper (`limestone-texture.png`) and operated inside matte charcoal consoles (`charcoal-texture.png`).

Across all five surfaces—Landing (`/`), Starlight Documentation (`/docs/`), Interactive Architecture Explorer (`/atlas/`), Distributed Systems Course (`/course/`), and Native Workspace API Reference (`/api/`) in both English and Russian—one continuous material grammar holds the site together. Fixed anodized-charcoal masthead chrome anchors chamfered archival cardstock folder tabs; millimeter-ruled drafting surfaces carry isometric cutaway plates and live Rust signatures; and tactile beveled push-buttons, recessed CLI cavities, and continuous schematic bus sidebars turn navigation and simulation into physical instrumentation.

**Key Characteristics:**
- Dual-material polarity pairing warm drafted limestone archival stock (`#f1eee5` / `#e8e6d9`) against deep matte anodized charcoal apparatus bays (`#181a20`).
- Tactile mechanical push-buttons with specular top-edge highlights, subtle vertical material shading, and solid `3px` machined base lips that physically depress on click.
- Five functional industrial drafting pigments—Blueprint Cobalt, Runtime Ochre, Verdigris Core, Terracotta Storage, and Cluster Crimson—consistently encoding both architectural strata and Rust API symbol kinds.
- Unbroken vertical architectural bus navigation in Documentation and API Reference connecting root entries, collapsible tracks, and child leaves via horizontal schematic spurs and circular vias.
- Full bilingual Latin and Cyrillic metric parity using self-hosted `Carlito` (`400`, `700`) and ligature-free tabular `JetBrains Mono` (`400..700`).

## Colors

Warm limestone archival stock and matte anodized charcoal carry the entire typographic load, reserving saturated Signal Vermilion for commit actions and five calibrated industrial pigments for Relega's five architectural strata.

### Primary
- **Signal Vermilion** (`#cf4520`, `--relega-button`): Primary sculpted CTA push-button base, active folder-tab filing edge, right-margin chapter tab selection, CLI prompt sigil, reading-progress hairline, and active CAD leader wire.
- **Vermilion Ink** (`#c8441e`, `--relega-accent` light): Text links, active TOC entries, keyboard focus outlines (`2px solid`), and active interactive markers on limestone surfaces.
- **Vermilion Deep** (`#a83413`, `--relega-accent-hover` light): Link hover darkening on light drafting paper.
- **Vermilion Lifted** (`#df562e`): Upper bevel stop on primary sculpted push-buttons (`#df562e` to `#c6401b`, lifting to `#ea633a` to `#d14822` on hover; `--relega-button-hover` dark is `#df542e`).
- **Vermilion Dark Accent** (`#eb663f`, `--relega-accent` dark): WCAG AA calibrated links, active TOC indicators, and footer hovers on dark anodized surfaces (`#f5825e` on hover).
- **Vermilion Tint / Dark Tint** (`#f3e2d8` light / `#34211c` dark, `--relega-tint`): Highlight fill for the Relega comparison row, course lab callouts, and inline linked code chips.

### Secondary
- **Blueprint Cobalt** (`#1d4e89` light / `#74a9eb` dark, `--relega-layer-channels` / `--relega-cobalt`): Channels stratum (Telegram, Discord, Web, LLM), Starlight note callouts, API `trait` badges, and Shiki function tokens (`#1d4e89` light / `#84b7f0` dark).
- **Oxidized Brass** (`#b47b19` light, `--relega-brass`; `#d49f3f` dark): Archival catalog numerals (`01 /`), folder tab index indices, partition knife-switch borders, and Shiki numeric/attribute tokens (`#e4b861` dark).
- **Runtime Ochre** (`#9b6712` light / `#e0b254` dark, `--relega-layer-runtime`): FIFO Runtime stratum (`relega-tokio`), Starlight caution callouts, and API `fn` badges.
- **Verdigris Core** (`#146a5d` light / `#4ec8b3` dark, `--relega-layer-core` / `--relega-green`): `#![no_std]` Core stratum (`relega-core`), Starlight tip callouts, API `struct` and `#![no_std]` pills, invariant badges, copied confirmation states, and Shiki type tokens (`#146a5d` light / `#5cd0bc` dark).
- **Terracotta Storage** (`#a84e1b` light / `#eb9356` dark, `--relega-layer-storage`): Durable storage stratum (SQLite WAL, PostgreSQL, Redis, ESP32 flash) and API `enum` badges.
- **Cluster Crimson** (`#be3626` light / `#f27263` dark, `--relega-layer-cluster`): Sans-I/O Paxos consensus stratum (`relega-cluster`), Starlight danger callouts, API `macro` badges, and network partition fault lines.

### Neutral
- **Limestone Ground** (`#f1eee5`, `--relega-bg` light): Primary reading sheet for Starlight Documentation, API Reference, Architecture reading pane, and Course hero band.
- **Limestone Paper** (`#e8e6d9`, `--relega-paper` light): Toothy drafted background bands (`limestone-texture.png`), documentation sidebar tint, card headers, and dialog bars.
- **Limestone Surface** (`#e3dfd2`, `--relega-surface` light): Inline code chip fill, ruled ledger table headers, code-panel toolbars, and muted hover wells (`#dad5c6` hover).
- **Limestone Chrome** (`#f6f4ec`, `--relega-chrome` light): Raised card interiors, Starlight callouts, API datasheet cards, active sidebar pills, and pagination cards.
- **Limestone Code & Border** (`#eae7dc` / `#cbc6b5`, `--relega-code-bg` / `--relega-code-border`): Drafting-light code panels (`relega-light` Shiki background), diagram plate mats, and inline code chip hairlines.
- **Limestone Rules** (`#d0cbb9` subtle `--relega-line`, `#aaa38e` structural `--relega-line-strong`): Hairline table rows, section seams, framed borders, and vertical bus base rules.
- **Graphite Ink Ramp (Light)** (`#181a20` primary ink, `#2b2e35` prose, `#55575d` muted metadata, `#717378` quiet counters): High-contrast neutral ink ladder on warm limestone stock.
- **Anodized Charcoal Chassis** (`#181a20` bay bg, `#21242c` bay surface, `#313642` subtle rule, `#464e5e` strong border): Permanently dark apparatus housings for masthead, hero control bay, transactional ledger workbench, cluster simulator deck, footer plinth, and API signature plates.
- **Dark Theme Charcoal Ramp** (`#17191f` ground, `#1d2028` paper, `#232731` surface, `#13151a` recessed rail & dark code cavities): Full dark-theme inversion (`:root[data-theme='dark']`) preserving warm contrast via **Archival Cream** (`#efece0`), **Warm Ivory** (`#fffaf4`), **Cream Prose** (`#d2d0c5` bay / `#d4d2c7` dark prose), and **Pewter Muted** (`#9b9c95` bay / `#9e9e96` dark muted).
- **Brushed Steel** (`#2b2f38` base / `#3c424d` upper stop): Secondary mechanical hardware button surfaces on charcoal bays.

### Named Rules
**The Limestone vs. Charcoal Polarity Rule.** Limestone (`#f1eee5` / `#e8e6d9` with `limestone-texture.png`) is reserved for reading sheets, cutaway diagrams, and drafting tables, while matte anodized charcoal (`#181a20` with `charcoal-texture.png`) is permanently dark for control bays, interactive consoles, API signature plates, and the global masthead/footer plinth. Switching to `data-theme="dark"` inverts limestone reading surfaces into the charcoal ramp (`#17191f` / `#1d2028`), never washing apparatus bays out into light grey.

**The Five-Strata Pigment Discipline Rule.** Every Relega subsystem binds its color solely through `--track` via `[data-layer]` (`channels` = `#1d4e89`, `runtime` = `#9b6712`, `core` = `#146a5d`, `storage` = `#a84e1b`, `cluster` = `#be3626` in light mode, switching to their calibrated dark counterparts under `data-theme="dark"`). API Reference kind badges (`trait`, `fn`, `struct`, `enum`, `macro`) reuse the exact same five pigments so architecture diagrams, sidebar tracks, and Rust API symbols share one color legend.

## Typography

**Display & Body Font:** Self-hosted `Carlito` (`'Carlito', system-ui, -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif`) in static weights `400` and `700` across Latin, Latin-Ext, Cyrillic, and Cyrillic-Ext subsets. Its compact humanist-technical proportions keep bilingual English and Russian technical copy crisp and dense without decorative flair.

**Label-Mono & Code Font:** Self-hosted variable `JetBrains Mono` (`'JetBrains Mono', ui-monospace, 'SFMono-Regular', Menlo, Consolas, monospace`, weights `400..700`, Latin, Latin-Ext, Cyrillic) with programming ligatures explicitly disabled (`font-variant-ligatures: none`) so Rust operators (`->`, `=>`, `::`, `!=`) read literally as source tokens, paired with `font-variant-numeric: tabular-nums` on every counter, table, and ledger readout.

### Hierarchy
- **Display** (`700`, `clamp(2.85rem, 4.7vw, 3.95rem)`, line-height `1.02`, tracking `-0.025em`): Landing hero headline inside the left anodized charcoal folio only.
- **Headline** (`700`, `clamp(1.85rem, 3.1vw, 2.65rem)` on landing spreads and `clamp(2rem, 3.2vw, 2.7rem)` on Starlight page titles, line-height `1.06–1.1`, tracking `-0.028em`, `text-wrap: balance`): Page `h1` and major manual spread `h2` headings.
- **Title** (`700`, `1.55rem` docs `h2` with hairline bottom rule, `clamp(1.55rem, 2.5vw, 2.15rem)` course lesson `h2`, line-height `1.12–1.2`, tracking `-0.022em`): Major document and lesson sections.
- **Subtitle** (`700`, `1.15rem–1.22rem`, line-height `1.25`, tracking `-0.015em`): Documentation `h3`, comparison cards, invariant panels, and approach cards.
- **Body** (`400`, `1rem` / `16px` landing at `1.58`, `1rem` docs at `1.7` capped at `72ch` max-width, `15px–15.5px` at `1.56–1.58` in Architecture and Course workbenches): Technical prose and explanations.
- **UI Label** (`700`, `0.86rem–0.94rem`, line-height `1.22`, tracking `-0.005em`): Sculpted hardware buttons, archival nav tabs, sidebar group summaries, and catalog titles.
- **Code Block** (`400`, `0.775rem` in hero/console plates, `0.84rem` in landing code panels, `0.885rem` in Starlight Expressive Code, line-height `1.44–1.62`, ligatures off): Syntax-highlighted Rust, JSON, and TOML listings (`relega-light` and `relega-dark` Shiki themes).
- **Mono Label** (`700`, `0.68rem–0.78rem`, line-height `1.3`, tracking `0.04em–0.06em`, `tabular-nums`): Plate stamps (`FIG. 01–04`), catalog numerals (`01 /`), table column headers, API kind badges, simulator telemetry, and copy buttons.

### Named Rules
**The Bilingual Metric Parity Rule.** Every visible text surface ships self-hosted Latin and Cyrillic `Carlito` (`400`/`700`) and `JetBrains Mono` (`400..700`) so English and Russian layouts preserve identical line metrics, cap-height alignment, and bold hierarchy without OS fallback swaps or synthetic intermediate weights.

**The No-Kicker Heading Rule.** Page titles (`h1`) and section titles (`h2`) sit directly on the drafting surface without uppercase eyebrow kickers stacked above them; structural indexing belongs inside catalog cells (`01 /`), folder tabs (`01–04`), and schematic plate corners (`FIG. 01–04`).

## Layout

All pages sit beneath a fixed `56px` (`--relega-header-h`) anodized-charcoal masthead with `view-transition-name: relega-header` (`180ms` cross-document transitions, `0ms` under `prefers-reduced-motion`). Below the masthead, each mode selects a task-specific spatial grid:

- **Landing (Persuade):** Asymmetric desktop double-spread (`grid-template-columns: minmax(0, 48.55fr) 22px minmax(0, 51.45fr)`, `min-height: clamp(628px, 46.7vw, 680px)`) pairing the dark charcoal left folio against the drafted limestone 2.5D parallax folio across the `22px` millimeter coordinate spine, anchored above the fold by a 3-column indexed limestone catalog strip. Below-the-fold manual bands alternate `--sheet`, `--charcoal`, and `--limestone` grounds inside a `1320px` max-width `.dossier-inner` container with `clamp(3.25rem, 6vw, 5.25rem)` vertical padding.
- **Documentation (Read):** Starlight three-column manual shell with an `18.25rem` (`--sl-sidebar-width`) drafting-grid left sidebar, `50rem` (`--sl-content-width`) main reading column (`72ch` prose measure), and hairline-separated right table of contents.
- **Architecture Explorer (Operate):** Fixed `48px` sub-navigation bar below the masthead, opening either a split workspace (`clamp(390px, 38vw, 560px)` scrollable reading pane + fluid limestone stage) for System Map / Applied Flows, or a `1320px` `.arch-folio` for Design Approaches and the Transactional Actors workbench.
- **Distributed Systems Course (Experience):** Full-width limestone hero band (`1320px` inner grid `1.2fr / 0.88fr`) above a `1320px` two-column shell pairing a sticky `270px` syllabus rail with the dark anodized cluster simulator deck and dual-column protocol/Rust code cards.
- **API Reference (Datasheet):** Sticky `52px` crate-switcher and instant global search subbar above a two-column layout pairing a sticky `296px` continuous-bus workspace crate rail with a `1060px` max-width datasheet column.

**Breakpoints:** `1200px` (landing masthead fixed `28px` edge alignment), `1120px` (hero double-spread stacks, spine hides, landing multi-column grids collapse), `1080px` (compact nav tabs, GitHub label hides, course shell stacks), `1020px` (architecture workspace & ledger workbench stack), `960px` (API sidebar shifts into slide-over drawer, architecture course shortcut hides), `860px` (desktop folder tabs collapse to mobile popover drawer), `820px` (hero catalog strip stacks and parallax switches to 2×2 mobile callout cards without SVG wires), `50rem` / `800px` (Starlight mobile menu), `720px` (docs hub grid single-column), `680px` (compact architecture subnav labels, 2×2 simulator stats), `640px` (single-column docs pager, wrapping API subbar), `560px` (GitHub link hidden in header, wrapped hero code tabs).

### Named Rules
**The Double-Spread Spine Rule.** Above `1120px`, the landing hero strictly divides the anodized charcoal control folio (`48.55fr`) from the drafted limestone isometric plate (`51.45fr`) using a `22px` engraved vertical millimeter spine (`6px` minor ticks at 42% cream, `30px` major ticks at 82% cream); below `1120px`, the spine disappears and a `2px` charcoal seam cleanly stacks the two folios.

## Elevation & Depth

Relega builds depth from machined hardware and layered archival paper rather than floating SaaS blur shadows. Interactive controls rise off the panel with vertical bevels and solid base lips; structural containers stay grounded with `1px` full-perimeter borders and hairline tonal separation (`--relega-bg` → `--relega-paper` → `--relega-chrome`); and recessed inputs sink inward via dark inner cavities. The hero schematic adds controlled 2.5D orthographic depth (`perspective: 1100px`, damped spring gimbal tilt, and stratum `drop-shadow` separation).

**Shadow Vocabulary:**
- **Hairline Surface Shadow (`--relega-shadow-sm`):** `0 2px 4px rgba(20, 22, 26, 0.08), 0 0 0 1px rgba(24, 26, 32, 0.08)` in light mode (`0 3px 10px rgba(0, 0, 0, 0.4), 0 0 0 1px rgba(239, 236, 224, 0.08)` in dark) — used on code panels, Starlight callouts, approach cards, course sidebar, and diagram plates.
- **Framed Plate Elevation (`--relega-shadow-md`):** `0 8px 22px rgba(20, 22, 26, 0.12), 0 0 0 1px rgba(24, 26, 32, 0.09)` in light mode (`0 12px 30px rgba(0, 0, 0, 0.52), 0 0 0 1px rgba(239, 236, 224, 0.1)` in dark) — used on framed cutaway figures, simulator decks, ledger consoles, and callout cards.
- **Modal & Drawer Depth (`--relega-shadow-dialog`):** `0 24px 64px rgba(10, 12, 16, 0.36)` light / `0 28px 80px rgba(0, 0, 0, 0.78)` dark — reserved for Pagefind search dialogs, diagram lightboxes, and slide-over mobile drawers.
- **Primary Button Bevel:** `inset 0 1px 0 rgba(255, 224, 206, 0.38), inset 0 -1px 0 rgba(95, 22, 6, 0.45), 0 3px 0 #701f0a, 0 6px 14px rgba(14, 16, 20, 0.28)` — rising to `0 4px 0 #701f0a` on hover and compressing to `0 1px 0 #701f0a` on press.
- **Brushed Steel & Limestone Keycap Bevels:** Solid `3px` vertical machined lips (`0 3px 0 #111318` for dark steel, `0 3px 0 #9f9882` for light limestone) paired with crisp `inset 0 1px 0` top highlights.
- **Interactive Card Ledger Lip:** `0 2px 0 var(--relega-line-strong)` (lifting to `0 3px 0` tinted by `--track` or `--relega-accent` on hover) on docs pagination cards, docs hub cards, and Architecture layer rows.
- **Recessed Instrument Cavity:** `inset 0 2px 4px rgba(0, 0, 0, 0.55)` on CLI install rails and `inset 0 1px 3px rgba(0, 0, 0, 0.45–0.6)` on masthead search and theme toggle tracks.

### Named Rules
**The Tactile Bevel Rule.** Every push-button behaves as a physical instrument switch: a specular `inset 0 1px 0` top bevel, a tight two-stop vertical material shade, a solid `3px` vertical machined base lip, `-1px` hover lift (`120ms cubic-bezier(0.16, 1, 0.3, 1)`), and `+2px` downward travel depressing the lip to `1px` on `:active`. Never apply diagonal hard offset shadows (`4px 4px 0`) or flat zero-depth fill rectangles to primary controls.

## Shapes

Corner geometry stays tight, architectural, and calibrated across a `4px`–`10px` functional scale so surfaces feel milled rather than inflated:

- **Micro tags & inline code (`4px`):** `code.inline-code`, API kind badges, syllabus index squares, code panel badges.
- **Navigation & rail controls (`5px`):** Sidebar bus links, crate rail items, copy buttons, tab chips, layer pills.
- **Utility inputs & compact switches (`6px`):** Masthead search trigger, Expressive Code blocks, channel selector tabs, catalog icon sockets, API search inputs.
- **Tactile hardware controls (`7px`):** Sculpted push-buttons (`.btn-primary`, `.btn-secondary`, `.btn-limestone`), CLI install rails, partition knife switch, Architecture list rows.
- **Reading cards & tables (`8px`):** Starlight callouts, ruled ledger tables, prev/next pagination cards, docs hub cards, API overview drawers.
- **Datasheet & code frames (`9px`):** Hero code ledger window, `.code-panel`, API item datasheet cards, Design Approach spreads, course sidebar, invariants panel.
- **Apparatus plates & modals (`10px`):** Cutaway `.plate-figure` frames, cluster `.sim-deck`, transactional `.ledger-console`, search dialogs, and diagram lightboxes.
- **Toggle pill (`999px`):** Exclusively reserved for the `44×24px` mechanical sliding theme toggle track (`.relega-theme-pill`) housing an `18px` circular knob.

Two signature non-rectangular forms anchor the brand's silhouette: the **die-cut archival folder tab** (`clip-path: polygon(0 5px, 5px 0, calc(100% - 13px) 0, 100% 13px, 100% 100%, 0 100%)`) with a `13px` chamfered top-right filing corner, and the **continuous schematic bus** combining `1.5px` vertical spines, `9px` circular pads, `8px` rotated `45deg` diamond root nodes, and `10px` horizontal tap spurs.

### Named Rules
**The No One-Sided Stripes Rule.** Callouts, alert boxes, comparison rows, and cards always carry a complete four-sided `1px` border (`border: 1px solid`) tinted by layer pigment or `--relega-accent` on semantic states—never a thick left-only accent stripe (`border-inline-start` in Starlight asides is explicitly neutralized to `1px`).

**The Continuous Architectural Bus Rule.** Documentation and API Reference sidebars join every root entry, collapsible layer group, and child link onto one unbroken `1.5px` vertical schematic bus (`--bus-x: 0.65rem`), lighting expanded tracks with a `2px` `--track` overlay and branching each leaf through a `10px` horizontal spur into a `5px` (`7px` active) circular via.

## Components

### Primary Sculpted Button (`.btn-primary`)
High-priority vermilion hardware push-button engineered for immediate physical affordance on both anodized charcoal and drafted limestone surfaces.
- **Shape & Layout:** `7px` radius, `min-height: 44px` (`38px` inside dense simulator toolbars), padding `0.62rem 1.15rem`, `gap: 0.5rem`, `Carlito` `700` at `0.94rem`.
- **Colors:** `linear-gradient(180deg, #df562e 0%, #c6401b 100%)` over `#cf4520` base, `1px solid #7f240c` border, `#fffaf4` ink with subtle engraved text shadow (`0 1px 0 rgba(88, 20, 4, 0.45)`), `#701f0a` `3px` base lip.
- **States:** `:hover` brightens to `#ea633a → #d14822`, pure `#ffffff` ink, `translateY(-1px)`, `4px` base lip; `:active` depresses `translateY(2px)` with `1px` base lip and inset depression shadow; `:focus-visible` shows `2px solid var(--relega-accent)` at `2px` offset.

### Brushed Steel Secondary Button (`.btn-secondary`)
Machined dark-steel companion switch built for charcoal control bays, hero secondary actions, and dark simulator toolbars.
- **Shape & Layout:** Matches `.btn-primary` geometry (`7px` radius, `min-height: 44px`, `0.62rem 1.15rem` padding).
- **Colors:** `linear-gradient(180deg, #3c424d 0%, #2b2f38 100%)`, `1px solid #484f5d`, `#efece0` cream ink, `inset 0 1px 0 rgba(255, 255, 255, 0.16)`, `0 3px 0 #111318` lip.
- **States:** `:hover` shifts to `#464d5a → #333843` with `#656f82` border, `#ffffff` ink, and `-1px` lift; `:active` travels `+2px` into `1px` lip; `:focus-visible` draws `2px solid var(--relega-accent)` at `2px` offset.

### Limestone Keycap Button (`.btn-limestone`)
Milled limestone mechanical keycap switch for secondary actions resting on warm drafting paper.
- **Shape & Layout:** Matches `.btn-primary` geometry (`7px` radius, `min-height: 44px`, `0.62rem 1.15rem` padding).
- **Colors:** Light mode uses `linear-gradient(180deg, #f8f6ee 0%, #e4e0d2 100%)`, `1px solid #a8a18c`, `#181a20` ink, `0 3px 0 #9f9882` lip; dark mode adapts automatically to `#353a45 → #252931`, `#484f5d` border, `#efece0` ink, and `0 3px 0 #0f1116` lip.
- **States:** `:hover` lifts `-1px` to `#fdfcf7 → #ebe7da` (`#7f7865` border) with `4px` lip; `:active` depresses `+2px` into `1px` lip; `:focus-visible` shows `2px solid var(--relega-accent)` at `2px` offset.

### Partition Knife Switch (`.btn-knife`)
Specialized brass-trimmed mechanical hazard toggle inside the Distributed Systems Course simulator for severing and healing network partitions.
- **Shape & Layout:** `7px` radius, `min-height: 38px`, `0 0.95rem` padding, `0 3px 0 #141008` machined lip.
- **States:** Idle uses oxidized brass border (`#b47b19`) over dark bronze `#3c321c → #272013` with `#f3d284` ink; `.is-partitioned` switches to verdigris heal state (`#4ec8b3` border, `#1b4f46 → #123630` fill, `#82f0dc` ink).

### Die-Cut Archival Nav Tab (`.relega-nav-tab`)
Chamfered filing-folder tabs anchored along the bottom edge of the fixed `56px` anodized-charcoal masthead (`01 Docs`, `02 Architecture`, `03 Course`, `04 API`).
- **Shape & Layout:** `height: 40px` idle (`43px` active), `padding: 0 1.22rem 0 0.85rem`, `gap: 0.45rem`, `clip-path: polygon(0 5px, 5px 0, calc(100% - 13px) 0, 100% 13px, 100% 100%, 0 100%)` chamfered corner, sitting `-1px` into the masthead seam.
- **Colors:** Idle tabs sit in dark charcoal (`#252830`, closely tracking `charcoal-surface-dark`) with `#d6d4c8` label and `#b48530` monospace numeral; active (`aria-current="page"`) pops to drafted limestone (`#eae6dc` with `limestone-texture.png`), `#181a20` ink, `#a66912` numeral, and an `inset 0 3px 0 #cf4520` vermilion top filing edge.
- **States:** `:hover` lifts `-2px` (`150ms`) to `#303542` with `#f6f4ec` text; `:focus-visible` shows vermilion focus outline.

### Masthead Utility Controls (Search, Sliding Theme Toggle, Locale Switch)
Compact recessed instrument utilities grouped on the right edge of the masthead.
- **Search Trigger (`.relega-search-btn`):** `32px` height, `6px` radius, recessed `#13151a` cavity (`1px solid #383e4b`), inline `14px` stroke magnifier SVG, and `⌘K` / `Ctrl K` mono hint.
- **Sliding Theme Pill (`.relega-theme-pill`):** `44×24px` `999px` recessed `#13151a` slot with `18px` circular knob sliding `translateX(20px)` (`180ms`) from warm limestone gradient (`#f3f0e5 → #cfcbbd`, sun icon) in light mode to signal vermilion (`#df562e → #b83816`, moon icon) in dark mode.
- **Locale Switch (`.relega-locale-switch`):** Monospace `RU / EN` toggle underlining the current locale with a `2px` `#cf4520` underline at `4px` offset.

### Recessed CLI Install Rail (`.hero-install-rail` / `.api-install-rail`)
Sunken dark terminal slot for one-click `cargo add` installation directly beside primary CTAs or crate headers.
- **Shape & Layout:** `7px` radius, `height: 44px` (hero) or compact padded rail (API), `padding: 0 0.45rem 0 0.78rem`, `gap: 0.5rem`, `JetBrains Mono` `0.79rem–0.81rem` `600`.
- **Colors:** Recessed `#13151a` cavity (`#181a20` in API), `1px solid #3c424f`, `inset 0 2px 4px rgba(0, 0, 0, 0.55)`, `#cf4520` `$ ` prompt sigil, `#d4d2c7` command text, `28×28px` copy icon button (`5px` radius).
- **States:** Copy button `:hover` fills `#232731` with `#464e5e` border and `#efece0` icon; `.is-copied` confirms in Verdigris `#4ec8b3` for `1600ms`; `:focus-visible` shows vermilion outline.

### Continuous-Bus Sidebar Item (`.relega-sidebar-nav` / `.api-rail-nav`)
Schematic bus navigation unifying Starlight Docs chapters and the 40-crate Workspace API Reference onto one vertical trace.
- **Shape & Layout:** Unbroken `1.5px` vertical spine at `--bus-x: 0.65rem`; root items use an `8px` `45deg` diamond pad; collapsible group `<summary>` rows use `9px` circular pads + tabular item count + rotating chevron; open child lists overlay a `2px` `--track`-colored segment and join each `30px` child link (`5px` radius, `0.24rem 0.6rem` padding) via a `10px` horizontal tap spur and `5px` circular via.
- **Colors:** Limestone sidebar sheet (`#f1efe7` light / `#171a21` dark); idle links in `--relega-muted`, active (`aria-current="page"`) raised in `--relega-chrome` (`#f6f4ec` / `#20242d`) with `--track`-tinted `1px` border, bold `--relega-text`, and enlarged `7px` filled `--track` via.
- **States:** `:hover` tints row surface (`rgba(24, 26, 32, 0.045)` light / `rgba(255, 255, 255, 0.055)` dark) and illuminates both the spur and via in `--track`; `:focus-visible` displays the vermilion focus ring.

### API & Code Datasheet Card (`.api-item-card` / `.code-panel`)
Full-bordered drafting-paper specification plate pairing metadata headers, dark anodized syntax signatures, and expandable member ledgers.
- **Shape & Layout:** `9px` radius, `1px solid var(--relega-line-strong)`, `overflow: hidden`. Header bar (`0.72rem 0.95rem` padding) holds a `4px`-radius layer-pigmented kind badge (`struct`, `enum`, `trait`, `fn`, `macro`), monospace symbol title (`0.96rem` `700`), module chip, and source line reference.
- **Colors:** `--relega-chrome` body, `--relega-paper` header bar, and a permanently dark `#191c22` signature strip (`.api-sig-plate`) highlighted with `relegaDarkTheme` tokens (`#e58e64` keywords, `#5cd0bc` types, `#84b7f0` functions, `#f0826c` macros, `#e4b861` numbers/attributes) so Rust signatures scan identically in light and dark modes.
- **States:** Target anchor (`.is-target`) borders in `--relega-accent` with a `2px` tinted halo; symbol/module/source links shift to `--relega-accent` on `:hover`; expandable member drawers reveal zebra-striped ledger rows (`color-mix(in srgb, var(--relega-paper) 45%, transparent)`).

### 2.5D Isometric Schematic Rig & Margin Index Tabs (`HeroParallaxStack`)
Signature interactive cutaway apparatus presenting Relega's four strata (`Channels`, `FIFO Runtime`, `Core #![no_std]`, `Paxos Cluster + SQLite WAL`) on the right hero folio.
- **Geometry & Motion:** `perspective: 1100px` 3D stack with damped spring gimbal (`k=0.085, d=0.78`) and per-stratum spring lift (`k=0.13, d=0.74`), live-tracked orthogonal `45deg` SVG CAD leader wires (`#325a8c` idle, `#cf4520` active with travelling pulse bead), `FIG. 01–04` corner stamp, and four right-edge `24×44px` paper chapter tabs (`1–4`) that expand to `30px` in `#cf4520` when hovered or locked (`Escape` clears lock; `prefers-reduced-motion` freezes springs and renders static wires).

## Do's and Don'ts

### Do:
- **Do** preserve the dual-material contrast by placing reading prose and cutaway schematics on warm drafted limestone (`#f1eee5` / `#e8e6d9`) and housing interactive consoles, code signature readouts, masthead chrome, and hero primary controls inside matte anodized charcoal (`#181a20`).
- **Do** color-code every architectural layer, sidebar track, and API symbol kind through the five `--relega-layer-*` industrial pigments (`#1d4e89`, `#9b6712`, `#146a5d`, `#a84e1b`, `#be3626` in light mode; `#74a9eb`, `#e0b254`, `#4ec8b3`, `#eb9356`, `#f27263` in dark mode).
- **Do** give every interactive push-button the full tactile hardware bevel: specular `inset 0 1px 0` top lip, vertical two-stop material shade, solid `3px` machined base lip, `-1px` hover rise, and `+2px` active depression.
- **Do** frame all cards, Starlight callouts, tables, and diagram plates with complete four-sided `1px` hairline borders (`--relega-line-strong` or pigment-tinted).
- **Do** set all code blocks, CLI rails, tables, and telemetry counters in `JetBrains Mono` with `font-variant-ligatures: none` and `font-variant-numeric: tabular-nums`.
- **Do** author icons exclusively as crisp inline geometric `<svg>` paths (`1.6px`–`2.2px` stroke, `stroke-linecap="round"`) and maintain full English + Russian copy parity using self-hosted `Carlito` (`400`, `700`).
- **Do** honor `prefers-reduced-motion: reduce` by collapsing cross-document view transitions to `0ms` and disabling spring/parallax animation loops while keeping static CAD leader wires intact.

### Don't:
- **Don't** place uppercase eyebrow kickers or category tags above page `h1` or section `h2` headings—let titles anchor directly to the drafting grid and reserve monospace indices for inline catalog cells (`01 /`), folder tabs (`01–04`), and figure corners (`FIG. 01–04`).
- **Don't** use thick one-sided left accent stripes (`border-left: 3px–4px`) on callouts, alerts, or cards—always enclose containers with uniform `1px` four-sided hairlines.
- **Don't** apply neobrutalist diagonal hard offset shadows (`4px 4px 0`) or borderless blurry SaaS elevation cards—keep tactile elevation strictly vertical (`0 3px 0` machined lips plus soft grounded ambient depth).
- **Don't** substitute generic abstract SaaS gradients, pastel glass blobs, or stock badges for concrete cutaway engineering plates and live Rust type definitions.
- **Don't** introduce emoji icons, external icon font packs, CDN fonts, or synthetic intermediate `Carlito` weights (such as `600` or `650`) that break Latin/Cyrillic weight parity.
- **Don't** enable monospace programming ligatures in Rust snippets or allow dark mode to invert dark apparatus bays (`#181a20`) into pale grey surfaces.

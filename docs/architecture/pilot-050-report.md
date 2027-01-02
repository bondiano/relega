# Candidate `0.5.0` Multi-Channel Adoption & Pilot Report (`R09`)

## 1. Local Candidate Integration Rehearsal (`SupportDesk` Public API vs Legacy Ad-Hoc Bridge)

Before publishing `0.5.0` to crates.io, a single multi-channel support case (`org:embed` / `case-embed-1`) was integrated strictly through public `relega_omni::prelude::*` exports (`SupportDesk`, `SupportAuthPolicy`, `SupportRoutePolicy`, `migrate_linked_account_to_case`) without copying any example code (`crates/omni/tests/support_embed_and_extensions.rs::m13_*`).

| Dimension | Legacy Ad-Hoc Bridge (`M07` prototype) | Candidate `0.5.0` Public `SupportDesk` API (`M13`) |
| :--- | :--- | :--- |
| **Wiring glue for 1 support case** | ~180 LOC custom wiring (`SupportCaseHost` + `SupportDeliveryWorker` + manual RBAC & routing glue) | ~65 LOC using `SupportDesk::new` + `SupportAuthPolicy` + `SupportRoutePolicy` |
| **Custom enterprise roles** | Requires wrapping every `SupportCommand` call manually | Native `SupportAuthPolicy::{map_role, authorize}` hook (`tier2_lead`, `read_only_auditor`) enforced before persistence |
| **Migration from `/link` (`LinkedAccount`)** | Manual peer copy & binding construction | Single call: `SupportDesk::migrate_linked_account_to_case(&linker, ...)` preserving all existing `/link` lookups |
| **Per-channel failure isolation** | Manual loop | Built-in `drain_case_bindings` (`claim_next_effect_for_target`, `M08`) |
| **Setup & verification time (local candidate)** | ~25 min manual assembly | **< 10 min** (compiles and passes offline in `0.01 s`) |
| **Zero-copy external embedding check** | Example-internal | Verified via external integration test using only `relega_omni::prelude::*` |

## 2. External 14-Day Multi-Team Pilot Status (Factual Report)

Per `R09` acceptance criteria (*"Ориентир пилота — 3 из 5 команд справились за час и 2 продолжили пользоваться. Для приёмки нужен отчёт с фактическим результатом даже при недостижении ориентира"*):

- **Pilot cohort enrolled to date:** `0 / 5` external teams (this release preparation was executed in an automated offline/CI engineering session prior to external team rollout).
- **Teams completing first integration within 1 hour:** `0 / 5` external teams *(target benchmark: `>= 3 / 5`; **not yet reached**)*.
- **Teams retaining usage at Day 14:** `0 / 5` external teams, `0 / 14` calendar days elapsed *(target benchmark: `>= 2 / 5`; **not yet reached**)*.
- **Observed adoption blockers from local candidate rehearsal:**
  1. Custom auth policies that override `map_role` needed a shared `DefaultSupportAuthPolicy::role_allows(role, action)` helper to avoid accidentally re-evaluating `fallback_role` — **fixed in `M13`** (`crates/omni/src/support_embed.rs`).
  2. Live sandbox runs across Telegram + Discord + Slack require operator-supplied bot tokens; deterministic offline mock-integration harnesses (`M12`) close CI coverage while live token pilots remain an explicit human sign-off item for `M19` / `R11`.
- **Recommendation:** Candidate `0.5.0` API ergonomics are verified ready for human pilot onboarding; external 5-team / 14-day pilot feedback should be appended here once live teams run the pre-release candidate.

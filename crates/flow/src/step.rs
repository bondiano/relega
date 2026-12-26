//! Refactor-safe on-disk step keys (`D2`).

use core::hash::Hash;

/// Stable step identifier for a persistent [`crate::Flow`].
///
/// On-disk wire names are decoupled from Rust enum variant names so refactoring
/// Rust identifiers never breaks persisted flow records. Use `#[derive(FlowStep)]`
/// with mandatory `#[step("...")]` attributes on every variant.
pub trait FlowStep: Copy + Eq + Hash + Send + Sync + 'static {
    /// All declared step variants in definition order.
    const ALL_STEPS: &'static [Self];

    /// Stable wire name persisted to storage for this step.
    fn wire_name(self) -> &'static str;

    /// Resolve a persisted wire name back into a typed step variant.
    fn from_wire_name(name: &str) -> Option<Self>;
}

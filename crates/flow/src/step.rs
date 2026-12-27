//! Refactor-safe on-disk step keys (`D2`, `D3`, `D4`).

use core::fmt;
use core::hash::Hash;

use serde::{Deserialize, Serialize};

use crate::engine::FlowBuildError;

/// Stable step identifier for a persistent [`crate::Flow`].
///
/// On-disk wire names are decoupled from Rust enum variant names so refactoring
/// Rust identifiers never breaks persisted flow records. Use `#[derive(FlowStep)]`
/// with mandatory `#[step("...")]` attributes on every variant.
pub trait FlowStep: Copy + Eq + Hash + Send + Sync + 'static {
    /// All declared step variants in definition order.
    const ALL_STEPS: &'static [Self];

    /// Stable wire names in definition order (populated automatically by `#[derive(FlowStep)]`).
    const WIRE_NAMES: &'static [&'static str] = &[];

    /// Stable wire name persisted to storage for this step.
    fn wire_name(self) -> &'static str;

    /// Resolve a persisted wire name back into a typed step variant.
    fn from_wire_name(name: &str) -> Option<Self>;
}

/// Dynamic string-backed step key for embedded namespaced subflows (`D3`),
/// composed flows (`D3`), and compiled dialogs (`D4`/`D5`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DynStep(pub String);

impl DynStep {
    /// Create a dynamic step identifier from any string-like value.
    #[must_use]
    pub fn new(wire_name: impl Into<String>) -> Self {
        Self(wire_name.into())
    }

    /// Borrow the underlying wire name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for DynStep {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for DynStep {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl AsRef<str> for DynStep {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DynStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Unified step identifier trait satisfied by every [`FlowStep`] enum and by [`DynStep`].
pub trait StepId: Clone + Eq + Hash + Send + Sync + 'static {
    /// Wire name persisted for this step.
    fn step_wire_name(&self) -> &str;

    /// Parse a persisted wire name back into `Self`.
    fn parse_step_wire_name(name: &str) -> Option<Self>;

    /// Optional static validation hook checked during [`crate::FlowBuilder::build`].
    fn validate_all_static_names(
        visit: &mut dyn FnMut(&str) -> Result<(), FlowBuildError>,
    ) -> Result<(), FlowBuildError> {
        let _ = visit;
        Ok(())
    }
}

impl<T: FlowStep> StepId for T {
    fn step_wire_name(&self) -> &str {
        (*self).wire_name()
    }

    fn parse_step_wire_name(name: &str) -> Option<Self> {
        T::from_wire_name(name)
    }

    fn validate_all_static_names(
        visit: &mut dyn FnMut(&str) -> Result<(), FlowBuildError>,
    ) -> Result<(), FlowBuildError> {
        for &step in T::ALL_STEPS {
            visit(step.wire_name())?;
        }
        Ok(())
    }
}

impl StepId for DynStep {
    fn step_wire_name(&self) -> &str {
        self.0.as_str()
    }

    fn parse_step_wire_name(name: &str) -> Option<Self> {
        Some(Self(name.to_owned()))
    }
}

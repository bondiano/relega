//! Borrow a typed event from the raw update without cloning a Telegram payload.

use std::fmt::Write as _;

use super::{map_field_name, snake_to_pascal};

pub(super) fn emit_events(out: &mut String, fields: &[(&str, &str)]) {
    out.push_str(
        r"
use alloc::collections::BTreeMap;
use alloc::string::String;
use core::error::Error;

use serde_json::Value;

use crate::model;

/// A borrowed view of the event in a Telegram [`model::Update`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UpdateEvent<'a> {
",
    );
    for &(field, carried) in fields {
        let variant = snake_to_pascal(field);
        let _ = writeln!(
            out,
            "/// Payload of `{field}`.\n{variant}(&'a model::{carried}),"
        );
    }
    out.push_str(
        r"
    /// No known event. The map contains all unrecognized top-level fields.
    Unknown(&'a BTreeMap<String, Value>),
}

impl UpdateEvent<'_> {
    /// Returns the subscription kind, or `None` for an unknown event.
    pub const fn kind(self) -> Option<UpdateKind> {
        match self {
",
    );
    for &(field, _) in fields {
        let variant = snake_to_pascal(field);
        let _ = writeln!(out, "Self::{variant}(_) => Some(UpdateKind::{variant}),");
    }
    out.push_str(
        r"
            Self::Unknown(_) => None,
        }
    }

    fn record(self, slot: &mut Option<Self>) -> Result<(), UpdateEventError> {
        if let (Some(first), Some(second)) = (slot.and_then(Self::kind), self.kind()) {
            return Err(UpdateEventError::Multiple { first, second });
        }
        *slot = Some(self);
        Ok(())
    }
}

impl model::Update {
    /// Borrows the known payload, or all extension fields if no known payload exists.
    /// Additional top-level fields are preserved in `self.extra` in both cases.
    ///
    /// # Errors
    /// Returns [`UpdateEventError::Empty`] for an update without any payload and
    /// [`UpdateEventError::Multiple`] for two or more known payloads.
    pub fn event(&self) -> Result<UpdateEvent<'_>, UpdateEventError> {
        let mut found = None;
",
    );
    for &(field, _) in fields {
        let name = map_field_name(field);
        let variant = snake_to_pascal(field);
        let _ = writeln!(
            out,
            "if let Some(value) = &self.{name} {{ UpdateEvent::{variant}(value).record(&mut found)?; }}"
        );
    }
    out.push_str(
        r"
        match found {
            Some(event) => Ok(event),
            None if self.extra.is_empty() => Err(UpdateEventError::Empty),
            None => Ok(UpdateEvent::Unknown(&self.extra)),
        }
    }
}
",
    );
    out.push_str(EVENT_ERROR);
}

const EVENT_ERROR: &str = r#"
/// An update that cannot be interpreted as a single event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateEventError {
    /// Only the update identifier was supplied.
    Empty,
    /// Two or more known payloads were supplied, in specification order.
    Multiple {
        /// First known field.
        first: UpdateKind,
        /// Conflicting known field.
        second: UpdateKind,
    },
}

impl fmt::Display for UpdateEventError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("update has no event payload"),
            Self::Multiple { first, second } => {
                write!(f, "update has conflicting event fields `{first}` and `{second}`")
            }
        }
    }
}

impl Error for UpdateEventError {}
"#;

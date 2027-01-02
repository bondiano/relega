//! Typed Discord component `custom_id` codec (`<= 100` bytes) and `@<rev>` fencing.

use thiserror::Error;

/// Maximum Discord component/modal `custom_id` length in bytes.
pub const MAX_CUSTOM_ID_BYTES: usize = 100;

/// Failure encoding or decoding a typed [`CustomId`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum CustomIdError {
    /// Encoded `custom_id` exceeded Discord's 100-byte cap.
    #[error("encoded Discord custom_id is {0} bytes (maximum is 100)")]
    TooLong(usize),
    /// A serialized field contained the configured separator character.
    #[error("field value contains the CustomId separator")]
    ContainsSeparator,
    /// Incoming `custom_id` did not start with `Self::PREFIX`.
    #[error("custom_id prefix mismatch")]
    PrefixMismatch,
    /// Number of fields did not match the variant/struct definition.
    #[error("custom_id field count mismatch")]
    ArityMismatch,
    /// Enum variant tag was not recognized.
    #[error("unknown custom_id variant")]
    UnknownVariant,
    /// A field failed `FromStr` parsing.
    #[error("invalid custom_id field value")]
    InvalidField,
    /// Missing or invalid `@<rev>` revision suffix.
    #[error("missing or invalid @<rev> fence suffix")]
    InvalidRevision,
}

/// Trait implemented by `#[derive(CustomId)]` for typed Discord button/select/modal IDs.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `CustomId`",
    label = "component payload must derive `CustomId`",
    note = "add `#[derive(CustomId)]` with `#[custom_id(prefix = \"...\")]` to `{Self}`"
)]
pub trait CustomId: Sized {
    /// Stable prefix identifying this component namespace.
    const PREFIX: &'static str;
    /// Field delimiter (defaults to `":"`).
    const SEPARATOR: &'static str = ":";

    /// Encode this value into a validated Discord `custom_id` (`<= 100` bytes).
    fn encode(&self) -> Result<String, CustomIdError>;

    /// Decode a Discord `custom_id` string into `Self`.
    fn decode(raw: &str) -> Result<Self, CustomIdError>;

    /// Fast prefix match check before attempting full decode.
    #[must_use]
    fn matches(raw: &str) -> bool {
        raw == Self::PREFIX
            || raw
                .strip_prefix(Self::PREFIX)
                .is_some_and(|rest| rest.starts_with(Self::SEPARATOR))
    }
}

/// Wrapper appending an optimistic `@<rev>` concurrency fence to any [`CustomId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FencedCustomId<T> {
    /// Underlying typed custom ID payload.
    pub inner: T,
    /// Screen revision number embedded as `@<rev>`.
    pub rev: u64,
}

impl<T: CustomId> FencedCustomId<T> {
    /// Wrap `inner` with revision `rev`.
    #[must_use]
    pub const fn new(inner: T, rev: u64) -> Self {
        Self { inner, rev }
    }

    /// Encode as `<encoded_inner>@<rev>`, enforcing Discord's 100-byte limit.
    pub fn encode(&self) -> Result<String, CustomIdError> {
        let base = self.inner.encode()?;
        let full = format!("{base}@{}", self.rev);
        if full.len() > MAX_CUSTOM_ID_BYTES {
            return Err(CustomIdError::TooLong(full.len()));
        }
        Ok(full)
    }

    /// Decode `<encoded_inner>@<rev>` into [`FencedCustomId<T>`].
    pub fn decode(raw: &str) -> Result<Self, CustomIdError> {
        let (head, rev_str) = raw.rsplit_once('@').ok_or(CustomIdError::InvalidRevision)?;
        let rev = rev_str
            .parse::<u64>()
            .map_err(|_| CustomIdError::InvalidRevision)?;
        let inner = T::decode(head)?;
        Ok(Self { inner, rev })
    }
}

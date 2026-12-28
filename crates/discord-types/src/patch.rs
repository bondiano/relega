//! Three-state PATCH field semantics (`Unchanged` / `Set(T)` / `Clear`).
//!
//! Discord `PATCH` endpoints distinguish between omitting a field (leaving the
//! existing value untouched), sending `null` (clearing the value), and sending a
//! new value. [`Patch<T>`] makes all three states explicit in the type system.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Three-state value for nullable Discord `PATCH` and partial update payloads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Patch<T> {
    /// Omit this field from the JSON object, leaving Discord's stored value unchanged.
    #[default]
    Unchanged,
    /// Send a concrete replacement value.
    Set(T),
    /// Explicitly send JSON `null` to clear the field on Discord.
    Clear,
}

impl<T> Patch<T> {
    /// Returns `true` when the field should be skipped during serialization.
    #[must_use]
    pub const fn is_unchanged(&self) -> bool {
        matches!(self, Self::Unchanged)
    }

    /// Returns `true` when the field explicitly clears the value (`null`).
    #[must_use]
    pub const fn is_clear(&self) -> bool {
        matches!(self, Self::Clear)
    }

    /// Returns `Some(&T)` when set to a replacement value.
    #[must_use]
    pub const fn as_ref(&self) -> Option<&T> {
        match self {
            Self::Set(v) => Some(v),
            Self::Unchanged | Self::Clear => None,
        }
    }

    /// Map the contained value while preserving `Unchanged` and `Clear`.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Patch<U> {
        match self {
            Self::Unchanged => Patch::Unchanged,
            Self::Set(v) => Patch::Set(f(v)),
            Self::Clear => Patch::Clear,
        }
    }

    /// Convert an `Option<T>` into `Patch::Set` or `Patch::Clear`.
    #[must_use]
    pub fn from_nullable(opt: Option<T>) -> Self {
        match opt {
            Some(v) => Self::Set(v),
            None => Self::Clear,
        }
    }
}

impl<T> From<T> for Patch<T> {
    fn from(value: T) -> Self {
        Self::Set(value)
    }
}

impl<T: Serialize> Serialize for Patch<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Set(v) => v.serialize(serializer),
            Self::Unchanged | Self::Clear => serializer.serialize_none(),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Patch<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Option::<T>::deserialize(deserializer)? {
            Some(v) => Ok(Self::Set(v)),
            None => Ok(Self::Clear),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;
    use pretty_assertions::assert_eq;

    #[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct SamplePatch {
        #[serde(default, skip_serializing_if = "Patch::is_unchanged")]
        nick: Patch<String>,
    }

    #[test]
    fn three_state_round_trip() {
        let unchanged = SamplePatch {
            nick: Patch::Unchanged,
        };
        assert_eq!(serde_json::to_string(&unchanged).expect("ser"), "{}");
        assert_eq!(
            serde_json::from_str::<SamplePatch>("{}").expect("de"),
            unchanged
        );

        let cleared = SamplePatch { nick: Patch::Clear };
        assert_eq!(
            serde_json::to_string(&cleared).expect("ser"),
            r#"{"nick":null}"#
        );
        assert_eq!(
            serde_json::from_str::<SamplePatch>(r#"{"nick":null}"#).expect("de"),
            cleared
        );

        let set = SamplePatch {
            nick: Patch::Set(String::from("Anya")),
        };
        assert_eq!(
            serde_json::to_string(&set).expect("ser"),
            r#"{"nick":"Anya"}"#
        );
        assert_eq!(
            serde_json::from_str::<SamplePatch>(r#"{"nick":"Anya"}"#).expect("de"),
            set
        );
    }
}

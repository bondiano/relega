//! Routing-key encoding, state/event JSON codecs, secret redaction, and RFC 7396
//! JSON Merge Patch helpers.

use std::hash::Hash;
use std::marker::PhantomData;
use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// Bijective canonical string encoding for actor routing keys used in admin URLs.
pub trait InspectKey: Clone + Eq + Hash + Send + Sync + 'static {
    /// Encode this routing key into a stable, URL-safe canonical string.
    fn encode_key(&self) -> String;

    /// Parse a canonical key string back into `Self`.
    fn decode_key(raw: &str) -> Result<Self, String>;
}

impl InspectKey for String {
    fn encode_key(&self) -> String {
        self.clone()
    }

    fn decode_key(raw: &str) -> Result<Self, String> {
        Ok(raw.to_owned())
    }
}

impl InspectKey for Arc<str> {
    fn encode_key(&self) -> String {
        self.as_ref().to_owned()
    }

    fn decode_key(raw: &str) -> Result<Self, String> {
        Ok(Self::from(raw))
    }
}

macro_rules! impl_int_inspect_key {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl InspectKey for $ty {
                fn encode_key(&self) -> String {
                    self.to_string()
                }

                fn decode_key(raw: &str) -> Result<Self, String> {
                    raw.parse::<Self>()
                        .map_err(|err| format!("invalid key `{raw}`: {err}"))
                }
            }
        )+
    };
}

impl_int_inspect_key!(i64, u64, i32, u32, usize);

/// Field-name substrings automatically redacted by [`redact_sensitive_keys`].
const SENSITIVE_SUBSTRINGS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "api_key",
    "apikey",
    "authorization",
    "cookie",
    "credential",
    "private_key",
];

/// Recursively scrub values stored under sensitive JSON object keys with `"[REDACTED]"`.
pub fn redact_sensitive_keys(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                let lower = k.to_ascii_lowercase();
                if SENSITIVE_SUBSTRINGS
                    .iter()
                    .any(|needle| lower.contains(needle))
                {
                    *v = Value::String(String::from("[REDACTED]"));
                } else {
                    redact_sensitive_keys(v);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_sensitive_keys(item);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// Apply an RFC 7396 JSON Merge Patch in place.
///
/// - When `patch` is a JSON object, `target` is coerced to an object if needed;
///   keys mapped to `null` are deleted, and nested objects are merged recursively.
/// - Any non-object `patch` replaces `target` wholesale.
pub fn apply_json_merge_patch(target: &mut Value, patch: Value) {
    match patch {
        Value::Object(patch_map) => {
            if !target.is_object() {
                *target = Value::Object(Map::new());
            }
            if let Value::Object(target_map) = target {
                for (key, value) in patch_map {
                    if value.is_null() {
                        target_map.remove(&key);
                    } else if let Some(existing) = target_map.get_mut(&key) {
                        apply_json_merge_patch(existing, value);
                    } else {
                        let mut fresh = Value::Null;
                        apply_json_merge_patch(&mut fresh, value);
                        target_map.insert(key, fresh);
                    }
                }
            }
        }
        other => {
            *target = other;
        }
    }
}

/// State and synthetic-event JSON codec with redaction support for `relega-inspect`.
pub trait InspectCodec<S, M>: Send + Sync + 'static {
    /// Serialize and redact an actor's state snapshot for operator inspection.
    fn encode_state(&self, state: &S) -> Result<Value, String>;

    /// Serialize an actor's raw unredacted state for RFC 7396 merge patching before decoding.
    ///
    /// Defaults to [`Self::encode_state`].
    fn encode_state_for_patch(&self, state: &S) -> Result<Value, String> {
        self.encode_state(state)
    }

    /// Decode a modified JSON state back into `S` for `PATCH /_relega/actors/{key}/state`.
    fn decode_state(&self, _value: Value) -> Result<S, String> {
        Err(String::from("state editing is not enabled on this codec"))
    }

    /// Whether [`Self::decode_state`] is implemented for live state editing.
    fn supports_state_edit(&self) -> bool {
        false
    }

    /// Decode a synthetic event JSON payload for `POST /_relega/actors/{key}/inject`.
    fn decode_event(&self, _key: &str, _value: Value) -> Result<M, String> {
        Err(String::from("event injection is not enabled on this codec"))
    }

    /// Whether [`Self::decode_event`] is implemented for synthetic event injection.
    fn supports_event_inject(&self) -> bool {
        false
    }
}

type RedactFn = Arc<dyn Fn(&mut Value) + Send + Sync>;

/// Read-write JSON codec for actors whose state `S` implements `Serialize + DeserializeOwned`
/// and whose event `M` implements `DeserializeOwned`.
///
/// Automatically scrubs sensitive keys (`token`, `secret`, `password`, etc.) on read
/// unless disabled with [`Self::with_default_redaction`].
pub struct JsonInspectCodec<S, M> {
    default_redaction: bool,
    custom_redactor: Option<RedactFn>,
    _marker: PhantomData<fn() -> (S, M)>,
}

impl<S, M> Default for JsonInspectCodec<S, M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S, M> JsonInspectCodec<S, M> {
    /// Create a JSON inspect codec with default sensitive-key redaction enabled.
    #[must_use]
    pub fn new() -> Self {
        Self {
            default_redaction: true,
            custom_redactor: None,
            _marker: PhantomData,
        }
    }

    /// Toggle automatic sensitive-key redaction (`true` by default).
    #[must_use]
    pub const fn with_default_redaction(mut self, enabled: bool) -> Self {
        self.default_redaction = enabled;
        self
    }

    /// Attach an additional custom redactor applied to serialized state JSON.
    #[must_use]
    pub fn with_redactor<F>(mut self, redactor: F) -> Self
    where
        F: Fn(&mut Value) + Send + Sync + 'static,
    {
        self.custom_redactor = Some(Arc::new(redactor));
        self
    }

    fn apply_redaction(&self, val: &mut Value) {
        if self.default_redaction {
            redact_sensitive_keys(val);
        }
        if let Some(custom) = &self.custom_redactor {
            custom(val);
        }
    }
}

impl<S, M> InspectCodec<S, M> for JsonInspectCodec<S, M>
where
    S: Serialize + DeserializeOwned + 'static,
    M: DeserializeOwned + 'static,
{
    fn encode_state(&self, state: &S) -> Result<Value, String> {
        let mut val = serde_json::to_value(state).map_err(|e| e.to_string())?;
        self.apply_redaction(&mut val);
        Ok(val)
    }

    fn encode_state_for_patch(&self, state: &S) -> Result<Value, String> {
        serde_json::to_value(state).map_err(|e| e.to_string())
    }

    fn decode_state(&self, value: Value) -> Result<S, String> {
        serde_json::from_value(value).map_err(|e| format!("invalid state JSON: {e}"))
    }

    fn supports_state_edit(&self) -> bool {
        true
    }

    fn decode_event(&self, _key: &str, value: Value) -> Result<M, String> {
        serde_json::from_value(value).map_err(|e| format!("invalid event JSON: {e}"))
    }

    fn supports_event_inject(&self) -> bool {
        true
    }
}

/// Read-only JSON codec for actors whose state implements `Serialize`, without requiring
/// `DeserializeOwned` on either `S` or `M`.
pub struct ReadOnlyJsonCodec<S, M> {
    default_redaction: bool,
    custom_redactor: Option<RedactFn>,
    _marker: PhantomData<fn() -> (S, M)>,
}

impl<S, M> Default for ReadOnlyJsonCodec<S, M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S, M> ReadOnlyJsonCodec<S, M> {
    /// Create a read-only JSON codec with default sensitive-key redaction enabled.
    #[must_use]
    pub fn new() -> Self {
        Self {
            default_redaction: true,
            custom_redactor: None,
            _marker: PhantomData,
        }
    }

    /// Toggle automatic sensitive-key redaction (`true` by default).
    #[must_use]
    pub const fn with_default_redaction(mut self, enabled: bool) -> Self {
        self.default_redaction = enabled;
        self
    }

    /// Attach a custom redactor applied to serialized state JSON.
    #[must_use]
    pub fn with_redactor<F>(mut self, redactor: F) -> Self
    where
        F: Fn(&mut Value) + Send + Sync + 'static,
    {
        self.custom_redactor = Some(Arc::new(redactor));
        self
    }
}

impl<S, M> InspectCodec<S, M> for ReadOnlyJsonCodec<S, M>
where
    S: Serialize + 'static,
    M: 'static,
{
    fn encode_state(&self, state: &S) -> Result<Value, String> {
        let mut val = serde_json::to_value(state).map_err(|e| e.to_string())?;
        if self.default_redaction {
            redact_sensitive_keys(&mut val);
        }
        if let Some(custom) = &self.custom_redactor {
            custom(&mut val);
        }
        Ok(val)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn default_redaction_scrubs_nested_secrets() {
        let mut val = json!({
            "user": "alice",
            "api_token": "secret-123",
            "nested": {
                "db_password": "hunter2",
                "count": 7
            }
        });
        redact_sensitive_keys(&mut val);
        assert_eq!(val["user"], "alice");
        assert_eq!(val["api_token"], "[REDACTED]");
        assert_eq!(val["nested"]["db_password"], "[REDACTED]");
        assert_eq!(val["nested"]["count"], 7);
    }

    #[test]
    fn json_merge_patch_merges_and_deletes_nulls() {
        let mut target = json!({
            "stage": "Idle",
            "count": 1,
            "meta": {"a": 1, "b": 2}
        });
        apply_json_merge_patch(
            &mut target,
            json!({
                "count": 42,
                "meta": {"b": null, "c": 3}
            }),
        );
        assert_eq!(
            target,
            json!({
                "stage": "Idle",
                "count": 42,
                "meta": {"a": 1, "c": 3}
            })
        );
    }
}

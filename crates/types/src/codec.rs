//! Total, panic-free `serde` helpers for constant-tagged Bot API structs and unions.

use alloc::borrow::ToOwned;

use serde::{Serialize, Serializer, ser};
use serde_json::{Value, to_value};

/// Serialize `value` as a JSON object with an injected constant tag pair `(tag_key, tag_value)`.
pub(crate) fn serialize_with_tag<T, S>(
    tag_key: &'static str,
    tag_value: &'static str,
    value: &T,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    T: Serialize + ?Sized,
    S: Serializer,
{
    let json = to_value(value).map_err(ser::Error::custom)?;
    let Value::Object(mut map) = json else {
        return Err(ser::Error::custom(
            "expected JSON object for tagged Telegram Bot API variant",
        ));
    };
    map.insert(tag_key.to_owned(), Value::String(tag_value.to_owned()));
    map.serialize(serializer)
}

/// Serde adapter for standalone fields whose type implements [`crate::TaggedVariant`].
pub(crate) mod tagged {
    use alloc::format;

    use serde::de::DeserializeOwned;
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
    use serde_json::{Value, from_value};

    use super::serialize_with_tag;
    use crate::primitives::TaggedVariant;

    pub(crate) fn serialize<T, S>(value: &T, serializer: S) -> Result<S::Ok, S::Error>
    where
        T: Serialize + TaggedVariant,
        S: Serializer,
    {
        serialize_with_tag(T::TAG_KEY, T::TAG_VALUE, value, serializer)
    }

    pub(crate) fn deserialize<'de, T, D>(deserializer: D) -> Result<T, D::Error>
    where
        T: DeserializeOwned + TaggedVariant,
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let Value::Object(map) = value else {
            return Err(de::Error::custom(
                "expected JSON object for tagged Telegram Bot API variant",
            ));
        };
        let Some(actual) = map.get(T::TAG_KEY).and_then(Value::as_str) else {
            return Err(de::Error::missing_field(T::TAG_KEY));
        };
        if actual != T::TAG_VALUE {
            return Err(de::Error::custom(format!(
                "expected `{}` to be {:?}, got {:?}",
                T::TAG_KEY,
                T::TAG_VALUE,
                actual
            )));
        }
        from_value(Value::Object(map)).map_err(de::Error::custom)
    }
}

/// Serde adapter for optional standalone fields whose inner type implements [`crate::TaggedVariant`].
#[expect(
    dead_code,
    reason = "used by generated optional standalone tagged fields when introduced by Bot API specs"
)]
pub(crate) mod tagged_opt {
    use serde::de::DeserializeOwned;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::tagged;
    use crate::primitives::TaggedVariant;

    #[expect(
        clippy::ref_option,
        reason = "serde(with) requires `&Option<T>` for optional fields"
    )]
    pub(crate) fn serialize<T, S>(value: &Option<T>, serializer: S) -> Result<S::Ok, S::Error>
    where
        T: Serialize + TaggedVariant,
        S: Serializer,
    {
        match value {
            Some(inner) => tagged::serialize(inner, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub(crate) fn deserialize<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
    where
        T: DeserializeOwned + TaggedVariant,
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Helper<T>(
            #[serde(
                bound(deserialize = "T: DeserializeOwned + TaggedVariant"),
                with = "tagged"
            )]
            T,
        );

        Option::<Helper<T>>::deserialize(deserializer).map(|opt| opt.map(|h| h.0))
    }
}

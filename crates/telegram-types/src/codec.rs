//! Total, panic-free `serde` helpers for constant-tagged Bot API structs and unions.

use alloc::borrow::{Cow, ToOwned};
use alloc::string::String;
use alloc::vec::{IntoIter, Vec};
use core::fmt;
use core::marker::PhantomData;

use serde::Serialize;
use serde::de::value::{
    BorrowedStrDeserializer, MapAccessDeserializer, SeqAccessDeserializer, StringDeserializer,
};
use serde::de::{self, Deserialize, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{self, Impossible, SerializeMap, SerializeStruct, Serializer};
use serde_json::Value;

const NON_OBJECT_ERR: &str = "expected JSON object for tagged Telegram Bot API variant";

/// Borrowed-when-possible string wrapper so JSON keys and tags avoid heap allocation on `from_slice`.
struct BorrowedStr<'de>(Cow<'de, str>);

impl<'de> Deserialize<'de> for BorrowedStr<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StrVisitor;

        impl<'de> Visitor<'de> for StrVisitor {
            type Value = BorrowedStr<'de>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a string")
            }

            fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
                Ok(BorrowedStr(Cow::Borrowed(value)))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(BorrowedStr(Cow::Owned(value.to_owned())))
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(BorrowedStr(Cow::Owned(value)))
            }
        }

        deserializer.deserialize_str(StrVisitor)
    }
}

fn deserialize_cow_key<'de, K, E>(key: Cow<'de, str>, seed: K) -> Result<K::Value, E>
where
    K: DeserializeSeed<'de>,
    E: de::Error,
{
    match key {
        Cow::Borrowed(s) => seed.deserialize(BorrowedStrDeserializer::new(s)),
        Cow::Owned(s) => seed.deserialize(StringDeserializer::new(s)),
    }
}

/// Replays any buffered pre-tag entries, an optional pending key whose value still sits in `map`,
/// and then streams all remaining entries straight from `map` without intermediate `Value` nodes.
struct ReplayingMapAccess<'de, A> {
    prefix: IntoIter<(Cow<'de, str>, Value)>,
    pending_value: Option<Value>,
    pending_key: Option<Cow<'de, str>>,
    map: A,
}

impl<'de, A> ReplayingMapAccess<'de, A> {
    fn new(
        prefix: Vec<(Cow<'de, str>, Value)>,
        pending_key: Option<Cow<'de, str>>,
        map: A,
    ) -> Self {
        Self {
            prefix: prefix.into_iter(),
            pending_value: None,
            pending_key,
            map,
        }
    }
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for ReplayingMapAccess<'de, A> {
    type Error = A::Error;

    fn next_key_seed<K>(&mut self, seed: K) -> Result<Option<K::Value>, Self::Error>
    where
        K: DeserializeSeed<'de>,
    {
        if let Some((key, value)) = self.prefix.next() {
            self.pending_value = Some(value);
            return deserialize_cow_key(key, seed).map(Some);
        }
        if let Some(key) = self.pending_key.take() {
            return deserialize_cow_key(key, seed).map(Some);
        }
        self.map.next_key_seed(seed)
    }

    fn next_value_seed<V>(&mut self, seed: V) -> Result<V::Value, Self::Error>
    where
        V: DeserializeSeed<'de>,
    {
        if let Some(value) = self.pending_value.take() {
            seed.deserialize(value).map_err(de::Error::custom)
        } else {
            self.map.next_value_seed(seed)
        }
    }
}

/// Dispatch contract for internally-tagged Bot API unions (e.g. `ChatMember`, `MessageOrigin`).
pub(crate) trait TaggedDispatch<'de>: Sized {
    const TAG_KEY: &'static str;

    fn dispatch<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error>;
}

/// Deserialize an internally-tagged union by streaming directly once `T::TAG_KEY` is observed.
///
/// When `T::TAG_KEY` is the first JSON field (the standard Telegram wire order), no intermediate
/// `serde_json::Value` or `Vec` heap allocation occurs.
pub(crate) fn deserialize_tagged_union<'de, T, D>(deserializer: D) -> Result<T, D::Error>
where
    T: TaggedDispatch<'de>,
    D: Deserializer<'de>,
{
    struct TaggedVisitor<T>(PhantomData<fn() -> T>);

    impl<'de, T: TaggedDispatch<'de>> Visitor<'de> for TaggedVisitor<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(NON_OBJECT_ERR)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut prefix: Vec<(Cow<'de, str>, Value)> = Vec::new();
            while let Some(key) = map.next_key::<BorrowedStr<'de>>()? {
                if key.0.as_ref() == T::TAG_KEY {
                    let tag = map.next_value::<BorrowedStr<'de>>()?;
                    let replay = ReplayingMapAccess::new(prefix, None, map);
                    return T::dispatch(tag.0.as_ref(), MapAccessDeserializer::new(replay));
                }
                let value = map.next_value::<Value>()?;
                prefix.push((key.0, value));
            }
            Err(de::Error::missing_field(T::TAG_KEY))
        }
    }

    deserializer.deserialize_map(TaggedVisitor(PhantomData))
}

/// Dispatch contract for `InlineQueryResult` (unique tags + cached/uncached file-ID pairs).
pub(crate) trait InlineQueryDispatch<'de>: Sized {
    fn cached_file_id_key(tag: &str) -> Option<&'static str>;

    fn dispatch<D: Deserializer<'de>>(
        tag: &str,
        cached: bool,
        deserializer: D,
    ) -> Result<Self, D::Error>;
}

/// Stream-deserialize `InlineQueryResult`, avoiding `Value` buffering on unique tags and
/// scanning only until the `<kind>_file_id` key on paired tags.
pub(crate) fn deserialize_inline_query_result<'de, T, D>(deserializer: D) -> Result<T, D::Error>
where
    T: InlineQueryDispatch<'de>,
    D: Deserializer<'de>,
{
    struct InlineVisitor<T>(PhantomData<fn() -> T>);

    impl<'de, T: InlineQueryDispatch<'de>> Visitor<'de> for InlineVisitor<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("expected JSON object for InlineQueryResult")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut prefix: Vec<(Cow<'de, str>, Value)> = Vec::new();
            while let Some(key) = map.next_key::<BorrowedStr<'de>>()? {
                if key.0.as_ref() == "type" {
                    let tag = map.next_value::<BorrowedStr<'de>>()?;
                    if let Some(file_id_key) = T::cached_file_id_key(tag.0.as_ref()) {
                        if prefix.iter().any(|(k, _)| k.as_ref() == file_id_key) {
                            let replay = ReplayingMapAccess::new(prefix, None, map);
                            return T::dispatch(
                                tag.0.as_ref(),
                                true,
                                MapAccessDeserializer::new(replay),
                            );
                        }
                        while let Some(next_key) = map.next_key::<BorrowedStr<'de>>()? {
                            if next_key.0.as_ref() == file_id_key {
                                let replay = ReplayingMapAccess::new(prefix, Some(next_key.0), map);
                                return T::dispatch(
                                    tag.0.as_ref(),
                                    true,
                                    MapAccessDeserializer::new(replay),
                                );
                            }
                            let value = map.next_value::<Value>()?;
                            prefix.push((next_key.0, value));
                        }
                        let replay = ReplayingMapAccess::new(prefix, None, map);
                        return T::dispatch(
                            tag.0.as_ref(),
                            false,
                            MapAccessDeserializer::new(replay),
                        );
                    }
                    let replay = ReplayingMapAccess::new(prefix, None, map);
                    return T::dispatch(tag.0.as_ref(), false, MapAccessDeserializer::new(replay));
                }
                let value = map.next_value::<Value>()?;
                prefix.push((key.0, value));
            }
            Err(de::Error::missing_field("type"))
        }
    }

    deserializer.deserialize_map(InlineVisitor(PhantomData))
}

/// Dispatch contract for untagged `InputMessageContent` keyed by unique fields.
pub(crate) trait InputMessageContentDispatch<'de>: Sized {
    fn immediate_key(key: &str) -> Option<&'static str>;

    fn dispatch<D: Deserializer<'de>>(key: &str, deserializer: D) -> Result<Self, D::Error>;
}

/// Stream-deserialize `InputMessageContent`, dispatching immediately as soon as a uniquely
/// identifying key (such as `"message_text"`) is encountered.
pub(crate) fn deserialize_input_message_content<'de, T, D>(deserializer: D) -> Result<T, D::Error>
where
    T: InputMessageContentDispatch<'de>,
    D: Deserializer<'de>,
{
    struct ContentVisitor<T>(PhantomData<fn() -> T>);

    impl<'de, T: InputMessageContentDispatch<'de>> Visitor<'de> for ContentVisitor<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("expected JSON object for InputMessageContent")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut prefix = Vec::new();
            let mut saw_latitude = false;
            while let Some(key) = map.next_key::<BorrowedStr<'de>>()? {
                if let Some(dispatch_key) = T::immediate_key(key.0.as_ref()) {
                    let replay = ReplayingMapAccess::new(prefix, Some(key.0), map);
                    return T::dispatch(dispatch_key, MapAccessDeserializer::new(replay));
                }
                if key.0.as_ref() == "latitude" {
                    saw_latitude = true;
                }
                let value = map.next_value::<Value>()?;
                prefix.push((key.0, value));
            }
            if saw_latitude {
                let replay = ReplayingMapAccess::new(prefix, None, map);
                return T::dispatch("latitude", MapAccessDeserializer::new(replay));
            }
            Err(de::Error::custom(
                "unrecognized InputMessageContent object shape",
            ))
        }
    }

    deserializer.deserialize_map(ContentVisitor(PhantomData))
}

/// Dispatch contract for `MaybeInaccessibleMessage` (`date == 0` vs accessible `Message`).
pub(crate) trait MaybeInaccessibleDispatch<'de>: Sized {
    fn dispatch<D: Deserializer<'de>>(
        is_inaccessible: bool,
        deserializer: D,
    ) -> Result<Self, D::Error>;
}

/// Stream-deserialize `MaybeInaccessibleMessage`, buffering only keys appearing before `"date"`.
pub(crate) fn deserialize_maybe_inaccessible<'de, T, D>(deserializer: D) -> Result<T, D::Error>
where
    T: MaybeInaccessibleDispatch<'de>,
    D: Deserializer<'de>,
{
    struct MaybeVisitor<T>(PhantomData<fn() -> T>);

    impl<'de, T: MaybeInaccessibleDispatch<'de>> Visitor<'de> for MaybeVisitor<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("expected JSON object for MaybeInaccessibleMessage")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut prefix: Vec<(Cow<'de, str>, Value)> = Vec::new();
            while let Some(key) = map.next_key::<BorrowedStr<'de>>()? {
                let is_date = key.0.as_ref() == "date";
                let value = map.next_value::<Value>()?;
                if is_date {
                    let is_inaccessible = value.as_i64() == Some(0);
                    prefix.push((key.0, value));
                    let replay = ReplayingMapAccess::new(prefix, None, map);
                    return T::dispatch(is_inaccessible, MapAccessDeserializer::new(replay));
                }
                prefix.push((key.0, value));
            }
            let replay = ReplayingMapAccess::new(prefix, None, map);
            T::dispatch(false, MapAccessDeserializer::new(replay))
        }
    }

    deserializer.deserialize_map(MaybeVisitor(PhantomData))
}

/// Dispatch contract for `RichText` (`String` | `Vec<Self>` | internally-tagged object).
pub(crate) trait RichTextDispatch<'de>: Deserialize<'de> + Sized {
    fn from_plain(text: String) -> Self;
    fn from_group(items: Vec<Self>) -> Self;
    fn dispatch_object<D: Deserializer<'de>>(tag: &str, deserializer: D) -> Result<Self, D::Error>;
}

/// Stream-deserialize `RichText` without allocating an intermediate `serde_json::Value` tree.
pub(crate) fn deserialize_rich_text<'de, T, D>(deserializer: D) -> Result<T, D::Error>
where
    T: RichTextDispatch<'de>,
    D: Deserializer<'de>,
{
    struct RichVisitor<T>(PhantomData<fn() -> T>);

    impl<'de, T: RichTextDispatch<'de>> Visitor<'de> for RichVisitor<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("expected string, array, or object for RichText")
        }

        fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
            Ok(T::from_plain(value.to_owned()))
        }

        fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
            Ok(T::from_plain(value))
        }

        fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
            let items = Vec::<T>::deserialize(SeqAccessDeserializer::new(seq))?;
            Ok(T::from_group(items))
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut prefix: Vec<(Cow<'de, str>, Value)> = Vec::new();
            while let Some(key) = map.next_key::<BorrowedStr<'de>>()? {
                if key.0.as_ref() == "type" {
                    let tag = map.next_value::<BorrowedStr<'de>>()?;
                    let replay = ReplayingMapAccess::new(prefix, None, map);
                    return T::dispatch_object(tag.0.as_ref(), MapAccessDeserializer::new(replay));
                }
                let value = map.next_value::<Value>()?;
                prefix.push((key.0, value));
            }
            Err(de::Error::missing_field("type"))
        }
    }

    deserializer.deserialize_any(RichVisitor(PhantomData))
}

/// Serialize `value` as a JSON object with an injected constant tag pair `(tag_key, tag_value)`,
/// streaming directly to `serializer` without allocating an intermediate `serde_json::Value`.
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
    value.serialize(TagInjectingSerializer {
        inner: serializer,
        tag_key,
        tag_value,
    })
}

struct TagInjectingSerializer<S> {
    inner: S,
    tag_key: &'static str,
    tag_value: &'static str,
}

struct TagInjectingStruct<M> {
    map: M,
    tag_key: &'static str,
}

impl<M: SerializeMap> SerializeStruct for TagInjectingStruct<M> {
    type Ok = M::Ok;
    type Error = M::Error;

    fn serialize_field<T>(&mut self, key: &'static str, value: &T) -> Result<(), Self::Error>
    where
        T: ?Sized + Serialize,
    {
        if key != self.tag_key {
            self.map.serialize_entry(key, value)?;
        }
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.map.end()
    }
}

impl<S: Serializer> Serializer for TagInjectingSerializer<S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = Impossible<S::Ok, S::Error>;
    type SerializeTuple = Impossible<S::Ok, S::Error>;
    type SerializeTupleStruct = Impossible<S::Ok, S::Error>;
    type SerializeTupleVariant = Impossible<S::Ok, S::Error>;
    type SerializeMap = S::SerializeMap;
    type SerializeStruct = TagInjectingStruct<S::SerializeMap>;
    type SerializeStructVariant = Impossible<S::Ok, S::Error>;

    fn serialize_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        let mut map = self.inner.serialize_map(Some(len.saturating_add(1)))?;
        map.serialize_entry(self.tag_key, self.tag_value)?;
        Ok(TagInjectingStruct {
            map,
            tag_key: self.tag_key,
        })
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        let mut map = self.inner.serialize_map(len.map(|n| n.saturating_add(1)))?;
        map.serialize_entry(self.tag_key, self.tag_value)?;
        Ok(map)
    }

    fn serialize_newtype_struct<T>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error>
    where
        T: ?Sized + Serialize,
    {
        value.serialize(self)
    }

    fn serialize_bool(self, _: bool) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_i8(self, _: i8) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_i16(self, _: i16) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_i32(self, _: i32) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_i64(self, _: i64) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_u8(self, _: u8) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_u16(self, _: u16) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_u32(self, _: u32) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_u64(self, _: u64) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_f32(self, _: f32) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_f64(self, _: f64) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_char(self, _: char) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_str(self, _: &str) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_bytes(self, _: &[u8]) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_some<T>(self, _: &T) -> Result<Self::Ok, Self::Error>
    where
        T: ?Sized + Serialize,
    {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_unit_struct(self, _: &'static str) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_newtype_variant<T>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<Self::Ok, Self::Error>
    where
        T: ?Sized + Serialize,
    {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(ser::Error::custom(NON_OBJECT_ERR))
    }

    fn is_human_readable(&self) -> bool {
        self.inner.is_human_readable()
    }
}

/// Serde adapter for standalone fields whose type implements [`crate::TaggedVariant`].
pub(crate) mod tagged {
    use alloc::format;
    use core::fmt;
    use core::marker::PhantomData;

    use serde::de::value::MapAccessDeserializer;
    use serde::de::{
        self, Deserialize, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor,
    };
    use serde::{Serialize, Serializer};

    use super::{BorrowedStr, NON_OBJECT_ERR, deserialize_cow_key, serialize_with_tag};
    use crate::primitives::TaggedVariant;

    pub(crate) fn serialize<T, S>(value: &T, serializer: S) -> Result<S::Ok, S::Error>
    where
        T: Serialize + TaggedVariant,
        S: Serializer,
    {
        serialize_with_tag(T::TAG_KEY, T::TAG_VALUE, value, serializer)
    }

    struct TagCheckingMapAccess<'de, A> {
        map: A,
        tag_key: &'static str,
        tag_value: &'static str,
        seen_tag: bool,
        _marker: PhantomData<&'de ()>,
    }

    impl<'de, A: MapAccess<'de>> TagCheckingMapAccess<'de, A> {
        fn check_tag_value(&mut self) -> Result<(), A::Error> {
            let actual = self.map.next_value::<BorrowedStr<'de>>()?;
            if actual.0.as_ref() != self.tag_value {
                return Err(de::Error::custom(format!(
                    "expected `{}` to be {:?}, got {:?}",
                    self.tag_key, self.tag_value, actual.0
                )));
            }
            self.seen_tag = true;
            Ok(())
        }
    }

    impl<'de, A: MapAccess<'de>> MapAccess<'de> for TagCheckingMapAccess<'de, A> {
        type Error = A::Error;

        fn next_key_seed<K>(&mut self, seed: K) -> Result<Option<K::Value>, Self::Error>
        where
            K: DeserializeSeed<'de>,
        {
            while let Some(key) = self.map.next_key::<BorrowedStr<'de>>()? {
                if key.0.as_ref() == self.tag_key {
                    self.check_tag_value()?;
                    continue;
                }
                return deserialize_cow_key(key.0, seed).map(Some);
            }
            Ok(None)
        }

        fn next_value_seed<V>(&mut self, seed: V) -> Result<V::Value, Self::Error>
        where
            V: DeserializeSeed<'de>,
        {
            self.map.next_value_seed(seed)
        }
    }

    pub(crate) fn deserialize<'de, T, D>(deserializer: D) -> Result<T, D::Error>
    where
        T: Deserialize<'de> + TaggedVariant,
        D: Deserializer<'de>,
    {
        struct StandaloneVisitor<T>(PhantomData<fn() -> T>);

        impl<'de, T: Deserialize<'de> + TaggedVariant> Visitor<'de> for StandaloneVisitor<T> {
            type Value = T;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(NON_OBJECT_ERR)
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                let mut wrapper = TagCheckingMapAccess {
                    map,
                    tag_key: T::TAG_KEY,
                    tag_value: T::TAG_VALUE,
                    seen_tag: false,
                    _marker: PhantomData,
                };
                let value = T::deserialize(MapAccessDeserializer::new(&mut wrapper))?;
                if !wrapper.seen_tag {
                    while let Some(key) = wrapper.map.next_key::<BorrowedStr<'de>>()? {
                        if key.0.as_ref() == wrapper.tag_key {
                            wrapper.check_tag_value()?;
                        } else {
                            let _ = wrapper.map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                if !wrapper.seen_tag {
                    return Err(de::Error::missing_field(T::TAG_KEY));
                }
                Ok(value)
            }
        }

        deserializer.deserialize_map(StandaloneVisitor(PhantomData))
    }
}

/// Serde adapter for optional standalone fields whose inner type implements [`crate::TaggedVariant`].
#[expect(
    dead_code,
    reason = "used by generated optional standalone tagged fields when introduced by Bot API specs"
)]
pub(crate) mod tagged_opt {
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
        T: Deserialize<'de> + TaggedVariant,
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Helper<T>(
            #[serde(
                bound(deserialize = "T: Deserialize<'de> + TaggedVariant"),
                with = "tagged"
            )]
            T,
        );

        Option::<Helper<T>>::deserialize(deserializer).map(|opt| opt.map(|h| h.0))
    }
}

//! Persistent [`FlowInstance`] data model, wait kinds, scratch data, dual-deadline
//! expiration, and fail-closed versioned envelope encoding.

use std::collections::{BTreeMap, VecDeque};
use std::marker::PhantomData;

use relega_storage::{CodecError, SessionCodec};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use thiserror::Error;

#[cfg(feature = "telegram")]
use relega_core::session::{Sender as SessionSender, SessionKey};
#[cfg(feature = "telegram")]
use relega_core::update::UpdateView;
#[cfg(feature = "telegram")]
use relega_telegram_types::model::{Message, Update};

/// Current envelope format version written for persisted [`FlowInstance`] records.
pub const FLOW_ENVELOPE_VERSION: u32 = 1;

/// Maximum number of recently consumed delivery IDs retained per instance for deduplication.
pub const RECENT_DELIVERY_CAP: usize = 16;

/// Errors returned when encoding or decoding a persisted [`FlowInstance`].
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum FlowCodecError {
    /// Stored bytes were not valid UTF-8 JSON or did not match the envelope structure.
    #[error("corrupt flow instance JSON: {0}")]
    CorruptJson(String),
    /// Envelope version was written by a newer incompatible build.
    #[error("unsupported future flow envelope version {found} (max supported {max_supported})")]
    UnsupportedEnvelopeVersion {
        /// Envelope version found on disk.
        found: u32,
        /// Highest envelope version understood by this build.
        max_supported: u32,
    },
    /// Application form data codec error (including unsupported future `data_version`).
    #[error("flow data codec error: {0}")]
    DataCodec(#[from] CodecError),
    /// Serialization error.
    #[error("flow encode error: {0}")]
    Encode(String),
}

/// Default JSON [`SessionCodec`] at schema version `1` for any `Serialize + DeserializeOwned` form data.
#[derive(Debug, Clone, Copy, Default)]
pub struct JsonCodec<D>(PhantomData<fn() -> D>);

impl<D> JsonCodec<D> {
    /// Construct a version-1 JSON codec for `D`.
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<D> SessionCodec<D> for JsonCodec<D>
where
    D: Serialize + DeserializeOwned + Send + Sync + 'static,
{
    const CURRENT_VERSION: u32 = 1;

    fn encode(&self, state: &D) -> Result<Value, CodecError> {
        serde_json::to_value(state).map_err(|err| CodecError::Encode(err.to_string()))
    }

    fn decode_version(&self, version: u32, raw: Value) -> Result<D, CodecError> {
        if version > Self::CURRENT_VERSION {
            return Err(CodecError::UnsupportedFutureVersion {
                found: version,
                max_supported: Self::CURRENT_VERSION,
            });
        }
        serde_json::from_value(raw).map_err(|err| CodecError::CorruptJson(err.to_string()))
    }

    fn encode_json_into(&self, state: &D, out: &mut Vec<u8>) -> Result<bool, CodecError> {
        let encoded =
            serde_json::to_vec(state).map_err(|err| CodecError::Encode(err.to_string()))?;
        out.extend_from_slice(&encoded);
        Ok(true)
    }

    fn decode_json_slice(&self, version: u32, raw: &[u8]) -> Result<Option<D>, CodecError> {
        if version > Self::CURRENT_VERSION {
            return Err(CodecError::UnsupportedFutureVersion {
                found: version,
                max_supported: Self::CURRENT_VERSION,
            });
        }
        serde_json::from_slice(raw)
            .map(Some)
            .map_err(|err| CodecError::CorruptJson(err.to_string()))
    }
}

/// Persisted expectation describing which input type can wake a waiting step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaitKind {
    /// Accept any non-pending input.
    Any,
    /// Accept plain text input only.
    Text,
    /// Accept any message payload (`Text`, media, `Location`, or `OtherMessage`), never `Command` or `Callback`.
    Message,
    /// Accept callback query input only (never plain text!), optionally filtered by prefix.
    Callback {
        /// Optional required callback data prefix.
        prefix: Option<String>,
    },
    /// Accept photo input only.
    Photo,
    /// Accept audio input only.
    Audio,
    /// Accept video input only.
    Video,
    /// Accept voice input only.
    Voice,
    /// Accept location input only.
    Location,
    /// Accept command input only.
    Command,
    /// Accept an input if any inner [`WaitKind`] accepts it.
    AnyOf(Vec<Self>),
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WaitKindWireRef<'a> {
    Any,
    Text,
    Message,
    Callback {
        #[serde(skip_serializing_if = "Option::is_none")]
        prefix: Option<&'a str>,
    },
    Photo,
    Audio,
    Video,
    Voice,
    Location,
    Command,
    AnyOf {
        kinds: &'a [WaitKind],
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WaitKindWire {
    Any,
    Text,
    Message,
    Callback {
        #[serde(default)]
        prefix: Option<String>,
    },
    Photo,
    Audio,
    Video,
    Voice,
    Location,
    Command,
    AnyOf {
        kinds: Vec<WaitKind>,
    },
}

impl Serialize for WaitKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let wire = match self {
            Self::Any => WaitKindWireRef::Any,
            Self::Text => WaitKindWireRef::Text,
            Self::Message => WaitKindWireRef::Message,
            Self::Callback { prefix } => WaitKindWireRef::Callback {
                prefix: prefix.as_deref(),
            },
            Self::Photo => WaitKindWireRef::Photo,
            Self::Audio => WaitKindWireRef::Audio,
            Self::Video => WaitKindWireRef::Video,
            Self::Voice => WaitKindWireRef::Voice,
            Self::Location => WaitKindWireRef::Location,
            Self::Command => WaitKindWireRef::Command,
            Self::AnyOf(kinds) => WaitKindWireRef::AnyOf { kinds },
        };
        wire.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for WaitKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = WaitKindWire::deserialize(deserializer)?;
        Ok(match wire {
            WaitKindWire::Any => Self::Any,
            WaitKindWire::Text => Self::Text,
            WaitKindWire::Message => Self::Message,
            WaitKindWire::Callback { prefix } => Self::Callback { prefix },
            WaitKindWire::Photo => Self::Photo,
            WaitKindWire::Audio => Self::Audio,
            WaitKindWire::Video => Self::Video,
            WaitKindWire::Voice => Self::Voice,
            WaitKindWire::Location => Self::Location,
            WaitKindWire::Command => Self::Command,
            WaitKindWire::AnyOf { kinds } => Self::AnyOf(kinds),
        })
    }
}

impl WaitKind {
    /// Callback wait accepting any callback payload.
    pub const fn callback() -> Self {
        Self::Callback { prefix: None }
    }

    /// Callback wait accepting only payloads starting with `prefix`.
    pub fn callback_prefix(prefix: impl Into<String>) -> Self {
        Self::Callback {
            prefix: Some(prefix.into()),
        }
    }

    /// Check whether an incoming [`WaitInput`] is compatible with this wait kind.
    ///
    /// A text message never satisfies [`WaitKind::Callback`], a callback with
    /// a foreign prefix never satisfies [`WaitKind::Callback`] with a configured prefix,
    /// and [`WaitKind::Message`] never satisfies `Command`, `Callback`, or `Pending`.
    #[must_use]
    pub fn accepts(&self, input: &WaitInput) -> bool {
        if matches!(input, WaitInput::Pending) {
            return false;
        }
        match (self, input) {
            (Self::Any, _)
            | (Self::Text, WaitInput::Text(_))
            | (
                Self::Message,
                WaitInput::Text(_)
                | WaitInput::Photo { .. }
                | WaitInput::Audio { .. }
                | WaitInput::Video { .. }
                | WaitInput::Voice { .. }
                | WaitInput::Location { .. }
                | WaitInput::OtherMessage { .. },
            )
            | (Self::Callback { prefix: None }, WaitInput::Callback { .. })
            | (Self::Photo, WaitInput::Photo { .. })
            | (Self::Audio, WaitInput::Audio { .. })
            | (Self::Video, WaitInput::Video { .. })
            | (Self::Voice, WaitInput::Voice { .. })
            | (Self::Location, WaitInput::Location { .. })
            | (Self::Command, WaitInput::Command { .. }) => true,
            (
                Self::Callback {
                    prefix: Some(expected),
                },
                WaitInput::Callback { data, .. },
            ) => data.starts_with(expected.as_str()),
            (Self::AnyOf(kinds), _) => kinds.iter().any(|kind| kind.accepts(input)),
            _ => false,
        }
    }
}

/// Input delivered to a re-entrant flow step (`Pending` on first entry, or user reply on resume).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum WaitInput {
    /// Initial visit to a step before the user has replied.
    #[default]
    Pending,
    /// Plain text reply (without a leading command).
    Text(String),
    /// Inline keyboard callback press.
    Callback {
        /// Telegram callback query ID (or transport correlation ID).
        id: String,
        /// Callback data payload.
        data: String,
    },
    /// Photo upload.
    Photo {
        /// Largest supplied `file_id`.
        file_id: String,
        /// All supplied photo `file_id` sizes.
        file_ids: Vec<String>,
    },
    /// Audio upload.
    Audio {
        /// Telegram audio `file_id`.
        file_id: String,
    },
    /// Video upload.
    Video {
        /// Telegram video `file_id`.
        file_id: String,
    },
    /// Voice upload.
    Voice {
        /// Telegram voice `file_id`.
        file_id: String,
    },
    /// Geographic location.
    Location {
        /// Latitude in degrees.
        latitude: f64,
        /// Longitude in degrees.
        longitude: f64,
    },
    /// Leading slash command.
    Command {
        /// Command name without leading `/`.
        name: String,
        /// Trimmed argument text after the command token.
        args: String,
    },
    /// Any non-text/photo/audio/video/voice/location message (such as `document`,
    /// `animation`, `sticker`, `contact`, `video_note`, `venue`, `poll`, or `dice`).
    OtherMessage {
        /// Message payload kind identifier (e.g. `"document"`, `"animation"`, `"sticker"`, `"contact"`).
        kind: String,
        /// Associated Telegram `file_id`, when the payload carries one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_id: Option<String>,
    },
}

impl WaitInput {
    /// Borrow plain text when this input is [`WaitInput::Text`].
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text.as_str()),
            _ => None,
        }
    }

    /// Borrow `(id, data)` when this input is [`WaitInput::Callback`].
    #[must_use]
    pub fn as_callback(&self) -> Option<(&str, &str)> {
        match self {
            Self::Callback { id, data } => Some((id.as_str(), data.as_str())),
            _ => None,
        }
    }

    /// Whether this input represents the initial prompt phase ([`WaitInput::Pending`]).
    #[must_use]
    pub const fn is_pending(&self) -> bool {
        matches!(self, Self::Pending)
    }

    /// Extract a [`WaitInput`] from a normalized Telegram [`Update`].
    ///
    /// Commands targeting another bot (`/cmd@other_bot`) are ignored (`None`).
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn from_update(update: &Update) -> Option<Self> {
        Self::from_update_for_bot(update, None)
    }

    /// Extract a [`WaitInput`] from a normalized Telegram [`Update`], filtering `@bot`
    /// command mentions against `bot_username`.
    ///
    /// Commands addressed to a different bot return `None` rather than hijacking this
    /// bot's triggers or falling through as plain text.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn from_update_for_bot(update: &Update, bot_username: Option<&str>) -> Option<Self> {
        let view = UpdateView::parse(update).ok()?;
        if let Some(query) = view.callback_query() {
            let data = query.data.as_deref()?;
            return Some(Self::Callback {
                id: query.id.clone(),
                data: data.to_owned(),
            });
        }
        if let Some(cmd) = view.command() {
            if !cmd.matches_bot(bot_username) {
                return None;
            }
            return Some(Self::Command {
                name: cmd.name.to_owned(),
                args: cmd.args.to_owned(),
            });
        }
        let msg = view.message()?;
        Some(extract_message_input(msg))
    }
}

#[cfg(feature = "telegram")]
fn extract_message_input(msg: &Message) -> WaitInput {
    if let Some(text) = msg.text.as_deref() {
        return WaitInput::Text(text.to_owned());
    }
    if let Some(sizes) = msg.photo.as_ref()
        && let Some(largest) = sizes.last()
    {
        return WaitInput::Photo {
            file_id: largest.file_id.clone(),
            file_ids: sizes.iter().map(|s| s.file_id.clone()).collect(),
        };
    }
    if let Some(audio) = msg.audio.as_deref() {
        return WaitInput::Audio {
            file_id: audio.file_id.clone(),
        };
    }
    if let Some(video) = msg.video.as_deref() {
        return WaitInput::Video {
            file_id: video.file_id.clone(),
        };
    }
    if let Some(voice) = msg.voice.as_deref() {
        return WaitInput::Voice {
            file_id: voice.file_id.clone(),
        };
    }
    if let Some(loc) = msg.location.as_deref() {
        return WaitInput::Location {
            latitude: loc.latitude,
            longitude: loc.longitude,
        };
    }
    if let Some(anim) = msg.animation.as_deref() {
        return WaitInput::OtherMessage {
            kind: String::from("animation"),
            file_id: Some(anim.file_id.clone()),
        };
    }
    if let Some(doc) = msg.document.as_deref() {
        return WaitInput::OtherMessage {
            kind: String::from("document"),
            file_id: Some(doc.file_id.clone()),
        };
    }
    if let Some(sticker) = msg.sticker.as_deref() {
        return WaitInput::OtherMessage {
            kind: String::from("sticker"),
            file_id: Some(sticker.file_id.clone()),
        };
    }
    if let Some(video_note) = msg.video_note.as_deref() {
        return WaitInput::OtherMessage {
            kind: String::from("video_note"),
            file_id: Some(video_note.file_id.clone()),
        };
    }
    let kind = if msg.contact.is_some() {
        "contact"
    } else if msg.venue.is_some() {
        "venue"
    } else if msg.poll.is_some() {
        "poll"
    } else if msg.dice.is_some() {
        "dice"
    } else {
        "other"
    };
    WaitInput::OtherMessage {
        kind: String::from(kind),
        file_id: None,
    }
}

/// Encode a Telegram [`SessionKey`] into a collision-free canonical string key.
#[cfg(feature = "telegram")]
#[must_use]
pub fn canonical_session_key(key: &SessionKey) -> String {
    match key {
        SessionKey::ChatSender(chat, user) => format!("cs:{chat}:{user}"),
        SessionKey::Chat(chat) => format!("c:{chat}"),
        SessionKey::User(user) => format!("u:{user}"),
        SessionKey::SenderChat(chat, sender) => format!("sc:{chat}:{sender}"),
        SessionKey::Business {
            connection,
            chat,
            sender,
        } => {
            let sender_part = match sender {
                Some(SessionSender::User(id)) => format!("u:{id}"),
                Some(SessionSender::Chat(id)) => format!("c:{id}"),
                None => String::from("none"),
            };
            format!("biz:{}:{connection}:{chat}:{sender_part}", connection.len())
        }
        SessionKey::Poll(poll_id) => format!("poll:{}:{poll_id}", poll_id.len()),
        SessionKey::Unknown(update_id) => format!("unk:{update_id}"),
        _ => format!("other:{key:?}"),
    }
}

/// Step-local scratch state cleared on step transitions and `reset_to`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StepScratch {
    /// Current input for this step (`Pending` on first entry or after re-wait clears prior reply).
    #[serde(default)]
    pub input: WaitInput,
    /// Number of failed validation attempts on the current step.
    #[serde(default)]
    pub attempts: u32,
    /// Last validation hint shown to the user, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_hint: Option<String>,
    /// Arbitrary step-local JSON scratch values.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

impl StepScratch {
    /// Clear the current step input back to [`WaitInput::Pending`], keeping attempt counters
    /// and step-local scratch entries intact across re-waits on the same step.
    pub fn clear_input(&mut self) {
        self.input = WaitInput::Pending;
    }

    /// Increment and return the updated validation attempt counter.
    pub fn record_attempt(&mut self, hint: Option<String>) -> u32 {
        self.attempts = self.attempts.saturating_add(1);
        self.last_hint = hint;
        self.attempts
    }

    /// Insert a typed scratch value under `key`.
    pub fn set(&mut self, key: impl Into<String>, value: Value) {
        self.extra.insert(key.into(), value);
    }

    /// Borrow a scratch value by `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.extra.get(key)
    }

    /// Remove a scratch value by `key`.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.extra.remove(key)
    }

    /// Reset all step-local scratch state (used on step transitions and `reset_to`).
    pub fn clear_all(&mut self) {
        self.input = WaitInput::Pending;
        self.attempts = 0;
        self.last_hint = None;
        self.extra.clear();
    }
}

/// Saved parent frame on [`FlowInstance::call_stack`] persisted across nested subflows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallFrame {
    /// Parent flow name.
    pub flow_name: String,
    /// Wire step name in the parent flow to resume upon child return.
    pub return_step: String,
    /// Serialized parent state preserved across child execution.
    pub saved_data: Value,
    /// Registered subflow identifier currently running on top of this frame.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subflow_id: String,
    /// Parent step history preserved across child execution.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_history: Vec<String>,
}

/// Persisted child subflow runtime cursor embedded inside the parent envelope.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubflowRuntimeState {
    /// Registered child subflow attachment name in the parent flow.
    pub subflow_name: String,
    /// Current wire step name inside the child subflow.
    pub child_step: String,
    /// Serialized child form data (`data_version` tracked alongside).
    pub child_data: Value,
    /// Schema version of `child_data`.
    pub child_data_version: u32,
    /// Step history local to the child subflow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub child_history: Vec<String>,
    /// Step-local scratch state inside the child subflow.
    #[serde(default)]
    pub child_scratch: StepScratch,
    /// Nested child parallel state, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_parallel_state: Option<ParallelState>,
    /// Collected fork/join branch results inside the child subflow, if any.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub child_parallel_results: BTreeMap<String, Value>,
    /// Nested call frames inside the child subflow when invoking grandchild subflows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub child_call_stack: Vec<CallFrame>,
    /// Active nested grandchild subflow state when suspended inside a nested subflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_subflow_state: Option<Box<Self>>,
    /// Whether the child flow's `on_flow_enter` hook has already executed.
    #[serde(default)]
    pub child_entered: bool,
    /// Creation timestamp in milliseconds for the child subflow (preserved across resumes for child `ttl_ms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_created_at_ms: Option<u64>,
    /// Child's currently parked [`WaitKind`], preserved on empty `Back`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_wait_kind: Option<WaitKind>,
    /// Child's currently parked wait expiration timestamp in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_wait_timeout_at_ms: Option<u64>,
}

impl SubflowRuntimeState {
    /// Borrow the innermost active [`StepScratch`] across arbitrarily nested subflows.
    #[must_use]
    pub fn innermost_scratch_mut(&mut self) -> &mut StepScratch {
        match self.child_subflow_state.as_deref_mut() {
            Some(nested) => nested.innermost_scratch_mut(),
            None => &mut self.child_scratch,
        }
    }
}

/// Persisted fork/join state executing branches in declared order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParallelState {
    /// Remaining branch step wire names in declared execution order.
    pub pending_steps: Vec<String>,
    /// Completed branch step wire names in execution order.
    pub completed_steps: Vec<String>,
    /// Collected JSON results keyed by branch step wire name.
    pub results: BTreeMap<String, Value>,
    /// Wire step name resumed once `pending_steps` becomes empty.
    pub join_step: String,
}

/// Lightweight envelope metadata decoded without knowing the flow's concrete data type `D`.
///
/// Used by `FlowRegistry` to rank waiting flows by `updated_at_ms` and
/// check expiration/wait compatibility before routing to the winning flow.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct EnvelopeHeader {
    /// Persisted envelope format version.
    pub envelope_version: u32,
    /// Unique identifier for this flow instance.
    pub instance_id: String,
    /// Logical flow name.
    pub flow_name: String,
    /// Current wire step name.
    pub step: String,
    /// Expected input kind while parked on a step.
    pub wait_kind: Option<WaitKind>,
    /// Creation timestamp in milliseconds.
    pub created_at_ms: u64,
    /// Last activity timestamp in milliseconds.
    pub updated_at_ms: u64,
    /// Optional total flow TTL in milliseconds.
    pub ttl_ms: Option<u64>,
    /// Optional per-wait expiration deadline in milliseconds.
    pub wait_timeout_at_ms: Option<u64>,
}

fn validate_envelope_version(obj: &Map<String, Value>) -> Result<u32, FlowCodecError> {
    let envelope_version = obj
        .get("envelope_version")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| {
            FlowCodecError::CorruptJson("missing or invalid integer `envelope_version`".into())
        })?;
    if envelope_version == 0 || envelope_version > FLOW_ENVELOPE_VERSION {
        return Err(FlowCodecError::UnsupportedEnvelopeVersion {
            found: envelope_version,
            max_supported: FLOW_ENVELOPE_VERSION,
        });
    }
    Ok(envelope_version)
}

impl EnvelopeHeader {
    /// Decode lightweight routing metadata from raw persisted envelope bytes.
    ///
    /// Validates `envelope_version` before deserializing typed fields so future
    /// incompatible envelope versions fail closed with
    /// [`FlowCodecError::UnsupportedEnvelopeVersion`].
    pub fn decode(bytes: &[u8]) -> Result<Self, FlowCodecError> {
        match serde_json::from_slice::<Self>(bytes) {
            Ok(header) => {
                if header.envelope_version == 0 || header.envelope_version > FLOW_ENVELOPE_VERSION {
                    return Err(FlowCodecError::UnsupportedEnvelopeVersion {
                        found: header.envelope_version,
                        max_supported: FLOW_ENVELOPE_VERSION,
                    });
                }
                Ok(header)
            }
            Err(first_err) => {
                if let Ok(raw) = serde_json::from_slice::<Value>(bytes)
                    && let Some(obj) = raw.as_object()
                {
                    let _ = validate_envelope_version(obj)?;
                }
                Err(FlowCodecError::CorruptJson(first_err.to_string()))
            }
        }
    }

    /// Dual-deadline logical expiration check matching [`FlowInstance::is_expired`].
    #[must_use]
    pub const fn is_expired(&self, now_ms: u64) -> bool {
        let ttl_expired = match self.ttl_ms {
            Some(ttl) => now_ms.saturating_sub(self.created_at_ms) > ttl,
            None => false,
        };
        let wait_expired = match self.wait_timeout_at_ms {
            Some(deadline) => now_ms > deadline,
            None => false,
        };
        ttl_expired || wait_expired
    }
}

/// Complete persistent flow instance.
///
/// Contains only serializable data and stable identifiers — never closures,
/// live sockets, or suspended futures.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowInstance<D> {
    /// Persisted envelope format version (currently [`FLOW_ENVELOPE_VERSION`]).
    pub envelope_version: u32,
    /// Schema version of [`Self::data`] owned by the flow's [`SessionCodec`].
    pub data_version: u32,
    /// Unique identifier for this flow instance.
    pub instance_id: String,
    /// Logical flow name (for example `"register"`).
    pub flow_name: String,
    /// Bot or application namespace key preventing cross-bot collisions.
    pub bot_key: String,
    /// Canonical session owner key within `bot_key`.
    pub session_key: String,
    /// Current wire step name (independent of Rust enum variant identifiers).
    pub step: String,
    /// Typed persistent form data surviving across steps and process restarts.
    pub data: D,
    /// Step-local scratch state (input, attempts, hints, temporary keys).
    pub scratch: StepScratch,
    /// Previously visited non-routing step wire names (empty on start and after `reset_to`).
    pub history: Vec<String>,
    /// Nested subflow call stack persisted for restart-safe subflow recovery.
    pub call_stack: Vec<CallFrame>,
    /// Active child subflow cursor when suspended inside a subflow.
    pub subflow_state: Option<SubflowRuntimeState>,
    /// Active sequential fork/join progress, if any.
    pub parallel_state: Option<ParallelState>,
    /// Collected fork/join branch results preserved across routing steps onto the join step.
    pub parallel_results: BTreeMap<String, Value>,
    /// Expected input kind while parked on a step (`None` before first wait).
    pub wait_kind: Option<WaitKind>,
    /// Monotonic wait-attempt counter incremented each time a step parks on a wait.
    pub attempt_seq: u64,
    /// Stable attempt token checked before applying replies or delayed timeouts.
    pub attempt_token: String,
    /// Bounded ring of recently applied delivery IDs preventing duplicate transitions.
    pub recent_deliveries: VecDeque<String>,
    /// Creation timestamp in milliseconds (immutable; activity never extends total TTL).
    pub created_at_ms: u64,
    /// Last activity timestamp in milliseconds.
    pub updated_at_ms: u64,
    /// Optional total flow TTL in milliseconds relative to `created_at_ms`.
    pub ttl_ms: Option<u64>,
    /// Optional per-wait expiration deadline in milliseconds.
    pub wait_timeout_at_ms: Option<u64>,
}

impl<D> FlowInstance<D> {
    /// Construct a fresh flow instance at `initial_step`.
    #[expect(
        clippy::too_many_arguments,
        reason = "constructs a full FlowInstance from explicit envelope fields"
    )]
    pub fn new(
        instance_id: impl Into<String>,
        flow_name: impl Into<String>,
        bot_key: impl Into<String>,
        session_key: impl Into<String>,
        data_version: u32,
        initial_step: impl Into<String>,
        data: D,
        now_ms: u64,
        ttl_ms: Option<u64>,
    ) -> Self {
        let instance_id = instance_id.into();
        let attempt_token = format!("{instance_id}:a0");
        Self {
            envelope_version: FLOW_ENVELOPE_VERSION,
            data_version,
            instance_id,
            flow_name: flow_name.into(),
            bot_key: bot_key.into(),
            session_key: session_key.into(),
            step: initial_step.into(),
            data,
            scratch: StepScratch::default(),
            history: Vec::new(),
            call_stack: Vec::new(),
            subflow_state: None,
            parallel_state: None,
            parallel_results: BTreeMap::new(),
            wait_kind: None,
            attempt_seq: 0,
            attempt_token,
            recent_deliveries: VecDeque::new(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            ttl_ms,
            wait_timeout_at_ms: None,
        }
    }

    /// Check dual-deadline logical expiration:
    /// expires strictly when `now - created_at > ttl` OR `now > wait_timeout_at`.
    ///
    /// Exact equality (`now - created_at == ttl` or `now == wait_timeout_at`) is
    /// **not** expired; `+1 ms` is expired.
    #[must_use]
    pub const fn is_expired(&self, now_ms: u64) -> bool {
        let ttl_expired = match self.ttl_ms {
            Some(ttl) => now_ms.saturating_sub(self.created_at_ms) > ttl,
            None => false,
        };
        let wait_expired = match self.wait_timeout_at_ms {
            Some(deadline) => now_ms > deadline,
            None => false,
        };
        ttl_expired || wait_expired
    }

    /// Advance the monotonic wait attempt token for a newly armed wait.
    pub fn next_attempt_token(&mut self) -> String {
        self.attempt_seq = self.attempt_seq.saturating_add(1);
        self.attempt_token = format!("{}:a{}", self.instance_id, self.attempt_seq);
        self.attempt_token.clone()
    }

    /// Whether `delivery_id` was already applied to this instance.
    #[must_use]
    pub fn has_seen_delivery(&self, delivery_id: &str) -> bool {
        self.recent_deliveries
            .iter()
            .any(|seen| seen == delivery_id)
    }

    /// Record `delivery_id` in the bounded deduplication ring.
    pub fn record_delivery(&mut self, delivery_id: impl Into<String>) {
        let id = delivery_id.into();
        if self.has_seen_delivery(&id) {
            return;
        }
        if self.recent_deliveries.len() >= RECENT_DELIVERY_CAP {
            let _ = self.recent_deliveries.pop_front();
        }
        self.recent_deliveries.push_back(id);
    }

    /// Current step input borrowed from [`Self::scratch`].
    #[must_use]
    pub const fn input(&self) -> &WaitInput {
        &self.scratch.input
    }

    /// Borrow collected fork/join branch results stored on the join step.
    #[must_use]
    pub fn parallel_results(&self) -> Option<&BTreeMap<String, Value>> {
        (!self.parallel_results.is_empty()).then_some(&self.parallel_results)
    }
}

#[derive(Serialize)]
struct PersistedEnvelopeRef<'a> {
    envelope_version: u32,
    data_version: u32,
    instance_id: &'a str,
    flow_name: &'a str,
    bot_key: &'a str,
    session_key: &'a str,
    step: &'a str,
    scratch: &'a StepScratch,
    history: &'a [String],
    call_stack: &'a [CallFrame],
    #[serde(skip_serializing_if = "Option::is_none")]
    subflow_state: Option<&'a SubflowRuntimeState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parallel_state: Option<&'a ParallelState>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    parallel_results: &'a BTreeMap<String, Value>,
    wait_kind: Option<&'a WaitKind>,
    attempt_seq: u64,
    attempt_token: &'a str,
    recent_deliveries: &'a VecDeque<String>,
    created_at_ms: u64,
    updated_at_ms: u64,
    ttl_ms: Option<u64>,
    wait_timeout_at_ms: Option<u64>,
}

#[derive(Deserialize)]
struct PersistedEnvelopeNoData {
    envelope_version: u32,
    data_version: u32,
    instance_id: String,
    flow_name: String,
    bot_key: String,
    session_key: String,
    step: String,
    scratch: StepScratch,
    history: Vec<String>,
    call_stack: Vec<CallFrame>,
    #[serde(default)]
    subflow_state: Option<SubflowRuntimeState>,
    #[serde(default)]
    parallel_state: Option<ParallelState>,
    #[serde(default)]
    parallel_results: BTreeMap<String, Value>,
    wait_kind: Option<WaitKind>,
    attempt_seq: u64,
    attempt_token: String,
    recent_deliveries: VecDeque<String>,
    created_at_ms: u64,
    updated_at_ms: u64,
    ttl_ms: Option<u64>,
    wait_timeout_at_ms: Option<u64>,
}

#[derive(Deserialize)]
struct PersistedEnvelope {
    envelope_version: u32,
    data_version: u32,
    instance_id: String,
    flow_name: String,
    bot_key: String,
    session_key: String,
    step: String,
    data: Value,
    scratch: StepScratch,
    history: Vec<String>,
    call_stack: Vec<CallFrame>,
    #[serde(default)]
    subflow_state: Option<SubflowRuntimeState>,
    #[serde(default)]
    parallel_state: Option<ParallelState>,
    #[serde(default)]
    parallel_results: BTreeMap<String, Value>,
    wait_kind: Option<WaitKind>,
    attempt_seq: u64,
    attempt_token: String,
    recent_deliveries: VecDeque<String>,
    created_at_ms: u64,
    updated_at_ms: u64,
    ttl_ms: Option<u64>,
    wait_timeout_at_ms: Option<u64>,
}

fn skip_json_ws(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t' | b'\r' | b'\n') {
        pos += 1;
    }
    pos
}

fn skip_json_string(bytes: &[u8], pos: usize) -> Option<usize> {
    if bytes.get(pos) != Some(&b'"') {
        return None;
    }
    let mut i = pos + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i = i.checked_add(2)?,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

fn skip_json_value(bytes: &[u8], pos: usize) -> Option<usize> {
    let start = skip_json_ws(bytes, pos);
    let first = *bytes.get(start)?;
    match first {
        b'"' => skip_json_string(bytes, start),
        b'{' | b'[' => {
            let mut depth = 1_usize;
            let mut i = start + 1;
            while i < bytes.len() {
                match bytes[i] {
                    b'"' => i = skip_json_string(bytes, i)?,
                    b'{' | b'[' => {
                        depth += 1;
                        i += 1;
                    }
                    b'}' | b']' => {
                        depth -= 1;
                        i += 1;
                        if depth == 0 {
                            return Some(i);
                        }
                    }
                    _ => i += 1,
                }
            }
            None
        }
        _ => {
            let mut i = start;
            while i < bytes.len()
                && !matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b',' | b'}' | b']')
            {
                i += 1;
            }
            (i > start).then_some(i)
        }
    }
}

/// Locate the raw byte slice of a top-level unescaped JSON object field (last occurrence).
fn find_top_level_json_field(bytes: &[u8], target: &[u8]) -> Option<(usize, usize)> {
    let mut pos = skip_json_ws(bytes, 0);
    if bytes.get(pos) != Some(&b'{') {
        return None;
    }
    pos = skip_json_ws(bytes, pos + 1);
    if bytes.get(pos) == Some(&b'}') {
        return None;
    }
    let mut found = None;
    while pos < bytes.len() {
        let key_start = pos;
        let key_end = skip_json_string(bytes, key_start)?;
        let raw_key = &bytes[key_start + 1..key_end - 1];
        if raw_key.contains(&b'\\') {
            return None;
        }
        pos = skip_json_ws(bytes, key_end);
        if bytes.get(pos) != Some(&b':') {
            return None;
        }
        let val_start = skip_json_ws(bytes, pos + 1);
        let val_end = skip_json_value(bytes, val_start)?;
        if raw_key == target {
            found = Some((val_start, val_end));
        }
        pos = skip_json_ws(bytes, val_end);
        match bytes.get(pos) {
            Some(b',') => pos = skip_json_ws(bytes, pos + 1),
            Some(b'}') => return found,
            _ => return None,
        }
    }
    None
}

/// Encode `instance` into versioned JSON bytes using `codec`.
pub fn encode_instance<D, C>(
    instance: &FlowInstance<D>,
    codec: &C,
) -> Result<Vec<u8>, FlowCodecError>
where
    C: SessionCodec<D>,
{
    let head = PersistedEnvelopeRef {
        envelope_version: FLOW_ENVELOPE_VERSION,
        data_version: C::CURRENT_VERSION,
        instance_id: &instance.instance_id,
        flow_name: &instance.flow_name,
        bot_key: &instance.bot_key,
        session_key: &instance.session_key,
        step: &instance.step,
        scratch: &instance.scratch,
        history: &instance.history,
        call_stack: &instance.call_stack,
        subflow_state: instance.subflow_state.as_ref(),
        parallel_state: instance.parallel_state.as_ref(),
        parallel_results: &instance.parallel_results,
        wait_kind: instance.wait_kind.as_ref(),
        attempt_seq: instance.attempt_seq,
        attempt_token: &instance.attempt_token,
        recent_deliveries: &instance.recent_deliveries,
        created_at_ms: instance.created_at_ms,
        updated_at_ms: instance.updated_at_ms,
        ttl_ms: instance.ttl_ms,
        wait_timeout_at_ms: instance.wait_timeout_at_ms,
    };
    let mut out =
        serde_json::to_vec(&head).map_err(|err| FlowCodecError::Encode(err.to_string()))?;
    if out.last() != Some(&b'}') {
        return Err(FlowCodecError::Encode(
            "serialized flow envelope did not end with `}`".into(),
        ));
    }
    let _ = out.pop();
    out.extend_from_slice(br#","data":"#);
    if !codec.encode_json_into(&instance.data, &mut out)? {
        let data = codec.encode(&instance.data)?;
        let encoded =
            serde_json::to_vec(&data).map_err(|err| FlowCodecError::Encode(err.to_string()))?;
        out.extend_from_slice(&encoded);
    }
    out.push(b'}');
    Ok(out)
}

/// Decode versioned JSON bytes into a [`FlowInstance`] using `codec`.
///
/// Checks both `envelope_version` and `data_version` **before** constructing any
/// partial instance so a newer incompatible build is never partially read.
pub fn decode_instance<D, C>(bytes: &[u8], codec: &C) -> Result<FlowInstance<D>, FlowCodecError>
where
    C: SessionCodec<D>,
{
    if let Some((data_start, data_end)) = find_top_level_json_field(bytes, b"data")
        && let Ok(envelope) = serde_json::from_slice::<PersistedEnvelopeNoData>(bytes)
    {
        if envelope.envelope_version == 0 || envelope.envelope_version > FLOW_ENVELOPE_VERSION {
            return Err(FlowCodecError::UnsupportedEnvelopeVersion {
                found: envelope.envelope_version,
                max_supported: FLOW_ENVELOPE_VERSION,
            });
        }
        if envelope.data_version > C::CURRENT_VERSION {
            return Err(FlowCodecError::DataCodec(
                CodecError::UnsupportedFutureVersion {
                    found: envelope.data_version,
                    max_supported: C::CURRENT_VERSION,
                },
            ));
        }
        let data_slice = &bytes[data_start..data_end];
        let data =
            if let Some(decoded) = codec.decode_json_slice(envelope.data_version, data_slice)? {
                decoded
            } else {
                let raw_data: Value = serde_json::from_slice(data_slice)
                    .map_err(|err| FlowCodecError::CorruptJson(err.to_string()))?;
                codec.decode_version(envelope.data_version, raw_data)?
            };
        return Ok(FlowInstance {
            envelope_version: envelope.envelope_version,
            data_version: envelope.data_version,
            instance_id: envelope.instance_id,
            flow_name: envelope.flow_name,
            bot_key: envelope.bot_key,
            session_key: envelope.session_key,
            step: envelope.step,
            data,
            scratch: envelope.scratch,
            history: envelope.history,
            call_stack: envelope.call_stack,
            subflow_state: envelope.subflow_state,
            parallel_state: envelope.parallel_state,
            parallel_results: envelope.parallel_results,
            wait_kind: envelope.wait_kind,
            attempt_seq: envelope.attempt_seq,
            attempt_token: envelope.attempt_token,
            recent_deliveries: envelope.recent_deliveries,
            created_at_ms: envelope.created_at_ms,
            updated_at_ms: envelope.updated_at_ms,
            ttl_ms: envelope.ttl_ms,
            wait_timeout_at_ms: envelope.wait_timeout_at_ms,
        });
    }

    decode_instance_fallback(bytes, codec)
}

fn decode_instance_fallback<D, C>(
    bytes: &[u8],
    codec: &C,
) -> Result<FlowInstance<D>, FlowCodecError>
where
    C: SessionCodec<D>,
{
    let raw: Value = serde_json::from_slice(bytes)
        .map_err(|err| FlowCodecError::CorruptJson(err.to_string()))?;
    let obj: &Map<String, Value> = raw
        .as_object()
        .ok_or_else(|| FlowCodecError::CorruptJson("flow envelope must be a JSON object".into()))?;

    let _ = validate_envelope_version(obj)?;

    let data_version = obj
        .get("data_version")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| {
            FlowCodecError::CorruptJson("missing or invalid integer `data_version`".into())
        })?;
    if data_version > C::CURRENT_VERSION {
        return Err(FlowCodecError::DataCodec(
            CodecError::UnsupportedFutureVersion {
                found: data_version,
                max_supported: C::CURRENT_VERSION,
            },
        ));
    }

    let envelope: PersistedEnvelope =
        serde_json::from_value(raw).map_err(|err| FlowCodecError::CorruptJson(err.to_string()))?;
    let data = codec.decode_version(envelope.data_version, envelope.data)?;

    Ok(FlowInstance {
        envelope_version: envelope.envelope_version,
        data_version: envelope.data_version,
        instance_id: envelope.instance_id,
        flow_name: envelope.flow_name,
        bot_key: envelope.bot_key,
        session_key: envelope.session_key,
        step: envelope.step,
        data,
        scratch: envelope.scratch,
        history: envelope.history,
        call_stack: envelope.call_stack,
        subflow_state: envelope.subflow_state,
        parallel_state: envelope.parallel_state,
        parallel_results: envelope.parallel_results,
        wait_kind: envelope.wait_kind,
        attempt_seq: envelope.attempt_seq,
        attempt_token: envelope.attempt_token,
        recent_deliveries: envelope.recent_deliveries,
        created_at_ms: envelope.created_at_ms,
        updated_at_ms: envelope.updated_at_ms,
        ttl_ms: envelope.ttl_ms,
        wait_timeout_at_ms: envelope.wait_timeout_at_ms,
    })
}

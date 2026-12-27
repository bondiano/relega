//! Sans-I/O inbound media-group (`album`) assembler with sliding-window debounce,
//! sender isolation, bounded buffers, and optional durable state serialization (`P7`: `AC-P7.2`, `AC-P7.3`).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::mem;
use core::time::Duration;

use relega_types::model::Message;
use serde::{Deserialize, Serialize};

use crate::update::Initiator;

/// Default sliding debounce window before flushing an assembled album.
pub const DEFAULT_ALBUM_DEBOUNCE: Duration = Duration::from_millis(500);
/// Telegram's maximum number of items in a single media group.
pub const DEFAULT_MAX_ALBUM_PARTS: usize = 10;
/// Default maximum number of concurrently buffered media groups per actor/assembler.
pub const DEFAULT_MAX_BUFFERED_GROUPS: usize = 32;

/// Behavior when an intake runtime shuts down with open media-group buffers (`AC-P7.2`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlbumShutdown {
    /// Flush every open buffered album to the program before stopping (default).
    #[default]
    Flush,
    /// Drop buffered incomplete albums immediately without dispatching.
    Drop,
}

/// Opt-in inbound album assembly configuration (`AC-P7.2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlbumConfig {
    /// Sliding window extended by every arriving fragment of the same media group.
    pub debounce: Duration,
    /// Maximum fragments buffered per group before flushing immediately (Telegram limit: 10).
    pub max_parts_per_group: usize,
    /// Maximum open media groups held concurrently before flushing the oldest group.
    pub max_buffered_groups: usize,
    /// Policy applied to remaining open buffers during graceful shutdown.
    pub shutdown: AlbumShutdown,
}

impl Default for AlbumConfig {
    fn default() -> Self {
        Self::new()
    }
}

impl AlbumConfig {
    /// Default configuration: 500 ms sliding window, 10 parts/group, 32 groups, flush on shutdown.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            debounce: DEFAULT_ALBUM_DEBOUNCE,
            max_parts_per_group: DEFAULT_MAX_ALBUM_PARTS,
            max_buffered_groups: DEFAULT_MAX_BUFFERED_GROUPS,
            shutdown: AlbumShutdown::Flush,
        }
    }

    /// Set the sliding debounce window extended on each arriving fragment.
    #[must_use]
    pub const fn debounce(mut self, debounce: Duration) -> Self {
        self.debounce = debounce;
        self
    }

    /// Set the maximum fragments buffered per media group (clamped to at least 1).
    #[must_use]
    pub const fn max_parts_per_group(mut self, max: usize) -> Self {
        self.max_parts_per_group = if max == 0 { 1 } else { max };
        self
    }

    /// Set the maximum concurrent open groups held in memory (clamped to at least 1).
    #[must_use]
    pub const fn max_buffered_groups(mut self, max: usize) -> Self {
        self.max_buffered_groups = if max == 0 { 1 } else { max };
        self
    }

    /// Set behavior when the runtime drains on graceful shutdown.
    #[must_use]
    pub const fn shutdown(mut self, shutdown: AlbumShutdown) -> Self {
        self.shutdown = shutdown;
        self
    }
}

/// Sender identity key isolating fragments from distinct senders (`AC-P7.3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AlbumSender {
    /// Individual user (`Message.from.id`).
    User(i64),
    /// Channel or anonymous chat administrator (`Message.sender_chat.id` or `Message.chat.id`).
    Chat(i64),
}

impl From<AlbumSender> for Initiator {
    fn from(sender: AlbumSender) -> Self {
        match sender {
            AlbumSender::User(id) => Self::User(id),
            AlbumSender::Chat(id) => Self::Chat(id),
        }
    }
}

fn sender_of(message: &Message) -> AlbumSender {
    if let Some(chat) = message.sender_chat.as_deref() {
        return AlbumSender::Chat(chat.id);
    }
    if let Some(user) = message.from.as_deref() {
        return AlbumSender::User(user.id);
    }
    AlbumSender::Chat(message.chat.id)
}

/// Unique key for one open media group, preventing cross-chat and cross-sender mixing (`AC-P7.2`, `AC-P7.3`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AlbumKey {
    /// Chat identifier (`Message.chat.id`).
    pub chat_id: i64,
    /// Telegram `media_group_id`.
    pub media_group_id: String,
    /// Sender provenance isolated per author so first sender's metadata never leaks.
    pub sender: AlbumSender,
}

/// An assembled incoming Telegram media group (`AC-P7.2`, `AC-P7.3`).
#[derive(Clone, Debug, PartialEq)]
pub struct IncomingAlbum {
    /// Telegram `media_group_id` shared by all messages in this group.
    pub media_group_id: String,
    /// Chat that received the media group.
    pub chat_id: i64,
    /// Author provenance common to every fragment in this assembled group.
    pub sender: Initiator,
    /// Optional forum topic thread ID copied from the lead message.
    pub message_thread_id: Option<i64>,
    /// Optional business connection ID copied from the lead message.
    pub business_connection_id: Option<String>,
    /// Lead Telegram `update_id` that initiated this assembled group.
    pub lead_update_id: i64,
    /// Ordered messages belonging to this media group.
    pub messages: Vec<Message>,
}

impl IncomingAlbum {
    /// Number of media items in the assembled album.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.messages.len()
    }

    /// Whether the album contains zero messages.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// Borrow the first message in the media group.
    #[must_use]
    pub fn first(&self) -> Option<&Message> {
        self.messages.first()
    }

    /// Borrow the first non-empty caption present across the album's messages.
    #[must_use]
    pub fn caption(&self) -> Option<&str> {
        self.messages
            .iter()
            .find_map(|msg| msg.caption.as_deref().filter(|c| !c.is_empty()))
    }

    /// Extract the largest `file_id` for every photo message in this album.
    #[must_use]
    pub fn photo_file_ids(&self) -> Vec<&str> {
        self.messages
            .iter()
            .filter_map(|msg| {
                msg.photo
                    .as_deref()
                    .and_then(|sizes| sizes.last())
                    .map(|size| size.file_id.as_str())
            })
            .collect()
    }
}

/// Serializable staged album entry for `S7` logged-mode recovery across restarts (`AC-P7.3`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StagedAlbum {
    /// Buffer key isolating `(chat_id, media_group_id, sender)`.
    pub key: AlbumKey,
    /// Monotonic generation guard rejecting stale flush timers.
    pub generation: u64,
    /// Insertion sequence number used to evict/flush oldest groups deterministically.
    pub order: u64,
    /// Millisecond timestamp when this group becomes eligible to flush.
    pub deadline_ms: u64,
    /// Lead `update_id` of the first staged fragment.
    pub lead_update_id: i64,
    /// Staged messages in arrival order.
    pub messages: Vec<Message>,
}

impl StagedAlbum {
    /// Convert this staged entry into an [`IncomingAlbum`] ready for dispatch.
    #[must_use]
    pub fn into_incoming(self) -> IncomingAlbum {
        let message_thread_id = self.messages.first().and_then(|m| m.message_thread_id);
        let business_connection_id = self
            .messages
            .first()
            .and_then(|m| m.business_connection_id.clone());
        IncomingAlbum {
            media_group_id: self.key.media_group_id,
            chat_id: self.key.chat_id,
            sender: self.key.sender.into(),
            message_thread_id,
            business_connection_id,
            lead_update_id: self.lead_update_id,
            messages: self.messages,
        }
    }
}

/// Timer scheduling instruction emitted whenever a media group is buffered or refreshed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumTimer {
    /// Key identifying the buffered group.
    pub key: AlbumKey,
    /// Generation token; stale timers carrying an older generation are ignored.
    pub generation: u64,
    /// Millisecond deadline at which the group should flush if not refreshed.
    pub deadline_ms: u64,
}

/// Output of pushing one message fragment into [`AlbumBuffer`].
#[derive(Clone, Debug, PartialEq)]
pub struct AlbumPushOutcome {
    /// Any groups that flushed immediately (due to group switch, part limit, or buffer limit).
    pub flushed: Vec<IncomingAlbum>,
    /// Newly armed or extended timer for the buffered fragment, if still open.
    pub timer: Option<AlbumTimer>,
}

/// Serializable snapshot of all open buffered groups for `S7` logged-mode persistence (`AC-P7.3`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AlbumBufferSnapshot {
    /// Next generation number to assign.
    pub next_generation: u64,
    /// Next insertion order counter.
    pub next_order: u64,
    /// Open staged groups.
    pub entries: Vec<StagedAlbum>,
}

/// Sans-I/O inbound media-group buffer keyed by `(chat_id, media_group_id, sender)` (`AC-P7.2`, `AC-P7.3`).
#[derive(Clone, Debug)]
pub struct AlbumBuffer {
    config: AlbumConfig,
    next_generation: u64,
    next_order: u64,
    entries: BTreeMap<AlbumKey, StagedAlbum>,
}

impl AlbumBuffer {
    /// Create a new empty buffer with `config`.
    #[must_use]
    pub const fn new(config: AlbumConfig) -> Self {
        Self {
            config,
            next_generation: 0,
            next_order: 0,
            entries: BTreeMap::new(),
        }
    }

    /// Borrow the active configuration.
    #[must_use]
    pub const fn config(&self) -> AlbumConfig {
        self.config
    }

    /// Number of currently open buffered groups.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are zero open buffered groups.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Export a serializable snapshot of all currently staged groups for `S7` durability (`AC-P7.3`).
    #[must_use]
    pub fn snapshot(&self) -> AlbumBufferSnapshot {
        let mut entries: Vec<StagedAlbum> = self.entries.values().cloned().collect();
        entries.sort_by_key(|entry| entry.order);
        AlbumBufferSnapshot {
            next_generation: self.next_generation,
            next_order: self.next_order,
            entries,
        }
    }

    /// Restore a buffer from an `S7` persisted snapshot (`AC-P7.3`).
    #[must_use]
    pub fn restore(config: AlbumConfig, snapshot: AlbumBufferSnapshot) -> Self {
        let mut entries = BTreeMap::new();
        for entry in snapshot.entries {
            entries.insert(entry.key.clone(), entry);
        }
        Self {
            config,
            next_generation: snapshot.next_generation,
            next_order: snapshot.next_order,
            entries,
        }
    }

    /// Push a message that carries `media_group_id` at `now_ms`.
    ///
    /// Returns `None` if `message.media_group_id` is absent or empty.
    pub fn push(
        &mut self,
        update_id: i64,
        message: Message,
        now_ms: u64,
    ) -> Option<AlbumPushOutcome> {
        let group_id = message
            .media_group_id
            .as_deref()
            .filter(|id| !id.is_empty())?
            .into();
        let sender = sender_of(&message);
        let chat_id = message.chat.id;
        let key = AlbumKey {
            chat_id,
            media_group_id: group_id,
            sender,
        };

        let debounce_ms = u64::try_from(self.config.debounce.as_millis()).unwrap_or(u64::MAX);
        let deadline_ms = now_ms.saturating_add(debounce_ms);
        let mut flushed = Vec::new();

        // Switching to a new media_group_id from the same (chat, sender) immediately flushes
        // any earlier open media group belonging to that sender (`AC-P7.2`).
        let previous_keys: Vec<AlbumKey> = self
            .entries
            .keys()
            .filter(|existing| {
                existing.chat_id == chat_id
                    && existing.sender == sender
                    && existing.media_group_id != key.media_group_id
            })
            .cloned()
            .collect();
        for prev in previous_keys {
            if let Some(entry) = self.entries.remove(&prev) {
                flushed.push(entry.into_incoming());
            }
        }

        if let Some(existing) = self.entries.get_mut(&key) {
            self.next_generation = self.next_generation.saturating_add(1);
            existing.generation = self.next_generation;
            existing.deadline_ms = deadline_ms;
            existing.messages.push(message);
            if existing.messages.len() >= self.config.max_parts_per_group {
                if let Some(done) = self.entries.remove(&key) {
                    flushed.push(done.into_incoming());
                }
                return Some(AlbumPushOutcome {
                    flushed,
                    timer: None,
                });
            }
            let generation = existing.generation;
            return Some(AlbumPushOutcome {
                flushed,
                timer: Some(AlbumTimer {
                    key,
                    generation,
                    deadline_ms,
                }),
            });
        }

        // Enforce max concurrent buffered groups by flushing the oldest entry (`AC-P7.2`).
        while self.entries.len() >= self.config.max_buffered_groups {
            let oldest_key = self
                .entries
                .values()
                .min_by_key(|entry| entry.order)
                .map(|entry| entry.key.clone());
            let Some(oldest_key) = oldest_key else {
                break;
            };
            if let Some(oldest) = self.entries.remove(&oldest_key) {
                flushed.push(oldest.into_incoming());
            }
        }

        self.next_generation = self.next_generation.saturating_add(1);
        self.next_order = self.next_order.saturating_add(1);
        let generation = self.next_generation;
        let entry = StagedAlbum {
            key: key.clone(),
            generation,
            order: self.next_order,
            deadline_ms,
            lead_update_id: update_id,
            messages: vec![message],
        };

        if self.config.max_parts_per_group <= 1 {
            flushed.push(entry.into_incoming());
            return Some(AlbumPushOutcome {
                flushed,
                timer: None,
            });
        }

        self.entries.insert(key.clone(), entry);
        Some(AlbumPushOutcome {
            flushed,
            timer: Some(AlbumTimer {
                key,
                generation,
                deadline_ms,
            }),
        })
    }

    /// Fire a debounce timer for `(key, generation)` (`AC-P7.2`).
    ///
    /// Returns `None` if the group was already flushed or refreshed with a newer generation.
    pub fn on_timer(&mut self, key: &AlbumKey, generation: u64) -> Option<IncomingAlbum> {
        let matches = self
            .entries
            .get(key)
            .is_some_and(|entry| entry.generation == generation);
        if !matches {
            return None;
        }
        self.entries.remove(key).map(StagedAlbum::into_incoming)
    }

    /// Flush all buffered groups whose `deadline_ms <= now_ms`, ordered by insertion sequence.
    pub fn drain_due(&mut self, now_ms: u64) -> Vec<IncomingAlbum> {
        let mut due_keys: Vec<(u64, AlbumKey)> = self
            .entries
            .values()
            .filter(|entry| entry.deadline_ms <= now_ms)
            .map(|entry| (entry.order, entry.key.clone()))
            .collect();
        due_keys.sort_by_key(|(order, _)| *order);
        due_keys
            .into_iter()
            .filter_map(|(_, key)| self.entries.remove(&key).map(StagedAlbum::into_incoming))
            .collect()
    }

    /// Earliest pending flush deadline in milliseconds, if any group is open.
    #[must_use]
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.entries.values().map(|entry| entry.deadline_ms).min()
    }

    /// Drain all open groups in deterministic insertion order (used on shutdown flush).
    pub fn drain_all(&mut self) -> Vec<IncomingAlbum> {
        let mut entries: Vec<StagedAlbum> = mem::take(&mut self.entries).into_values().collect();
        entries.sort_by_key(|entry| entry.order);
        entries
            .into_iter()
            .map(StagedAlbum::into_incoming)
            .collect()
    }

    /// Return the earliest pending [`AlbumTimer`] (for generation-checked timer firing).
    #[must_use]
    pub fn next_timer(&self) -> Option<AlbumTimer> {
        self.entries
            .values()
            .min_by_key(|entry| (entry.deadline_ms, entry.order))
            .map(|entry| AlbumTimer {
                key: entry.key.clone(),
                generation: entry.generation,
                deadline_ms: entry.deadline_ms,
            })
    }
}

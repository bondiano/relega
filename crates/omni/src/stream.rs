//! Coalesced durable token streaming (`OmniReply::Stream`) backed by `DurableHost` outbox.
//!
//! Intermediate accumulated draft/edit frames carry `(stream_id, chunk_seq, is_final)` and
//! are marked `idempotent = true` in [`OutboxSpec`] so workers retry transient delivery
//! glitches and resume from the last unacknowledged `chunk_seq` after a crash without
//! triggering spurious `Unknown` deadlocks. Initial non-draft message creations remain
//! `idempotent = false` (fail-closed `Unknown`).

use std::time::Duration;

use std::mem::take;

use relega_storage::OutboxSpec;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ui::ChannelOptions;

/// Coalescing configuration controlling durable stream outbox frame batching.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniStreamConfig {
    /// Minimum interval between coalesced durable frames (default: `200ms`).
    pub batch_interval_ms: u64,
    /// Maximum accumulated delta bytes before flushing a coalesced frame (default: `512`).
    pub max_batch_bytes: usize,
    /// Whether the target channel supports idempotent draft/edit updates for intermediate frames.
    /// When `false`, the initial create frame (`chunk_seq == 0`) is marked `idempotent = false`.
    pub initial_create_non_idempotent: bool,
}

impl Default for OmniStreamConfig {
    fn default() -> Self {
        Self {
            batch_interval_ms: 200,
            max_batch_bytes: 512,
            initial_create_non_idempotent: true,
        }
    }
}

impl OmniStreamConfig {
    /// Construct a custom stream coalescing config.
    #[must_use]
    pub fn new(batch_interval: Duration, max_batch_bytes: usize) -> Self {
        Self {
            batch_interval_ms: u64::try_from(batch_interval.as_millis()).unwrap_or(200),
            max_batch_bytes: max_batch_bytes.max(1),
            initial_create_non_idempotent: true,
        }
    }

    /// Configured batch interval as a [`Duration`].
    #[must_use]
    pub const fn batch_interval(&self) -> Duration {
        Duration::from_millis(self.batch_interval_ms)
    }
}

/// One durable coalesced streaming frame recorded in `DurableHost` outbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniStreamFrame {
    /// Stable stream identifier unique within an actor turn.
    pub stream_id: String,
    /// Strictly monotonic zero-based chunk sequence number.
    pub chunk_seq: u64,
    /// Newly appended text delta in this coalesced batch.
    pub delta: String,
    /// Full accumulated text snapshot through `chunk_seq` (enables idempotent draft/edit).
    pub accumulated: String,
    /// True on the terminal frame of this stream.
    pub is_final: bool,
    /// True when the user cancelled generation mid-stream (e.g. Telegram `stopped_message_generation`).
    #[serde(default)]
    pub cancelled: bool,
}

/// Complete durable stream specification emitted as [`crate::OmniReply::Stream`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniStreamSpec {
    /// Stable stream identifier.
    pub stream_id: String,
    /// Ordered coalesced frames (`chunk_seq = 0, 1, ..., N`).
    pub frames: Vec<OmniStreamFrame>,
    /// Coalescing and idempotency policy.
    pub config: OmniStreamConfig,
    /// Per-channel presentation options.
    pub options: ChannelOptions,
}

impl OmniStreamSpec {
    /// Build a coalesced durable stream from raw token chunks and logical timestamps.
    #[must_use]
    pub fn from_chunks(
        stream_id: impl Into<String>,
        chunks: impl IntoIterator<Item = String>,
        config: OmniStreamConfig,
        options: ChannelOptions,
    ) -> Self {
        let mut collector = OmniStreamCollector::new(stream_id, config);
        for chunk in chunks {
            collector.push_delta(&chunk, 0);
        }
        collector.finish(false, options)
    }

    /// Final accumulated text produced by this stream (empty if no frames).
    #[must_use]
    pub fn final_text(&self) -> &str {
        self.frames
            .last()
            .map_or("", |frame| frame.accumulated.as_str())
    }

    /// Convert all coalesced frames into ordered [`OutboxSpec`] records for `DurableHost`.
    ///
    /// - When `uses_draft_endpoint` is `true` (e.g. Telegram `sendMessageDraft` or Web WS delta),
    ///   every accumulated frame is marked `idempotent = true`.
    /// - When `uses_draft_endpoint` is `false` (initial message send followed by edits),
    ///   frame `0` respects `config.initial_create_non_idempotent` (`idempotent = false` by
    ///   default, fail-closed `Unknown`) while every subsequent accumulated edit frame
    ///   (`chunk_seq > 0`) is marked `idempotent = true`.
    #[must_use]
    pub fn to_outbox_specs(&self, target: &str, uses_draft_endpoint: bool) -> Vec<OutboxSpec> {
        self.frames
            .iter()
            .filter_map(|frame| {
                let payload = serde_json::to_vec(frame).ok()?;
                let idempotent = uses_draft_endpoint
                    || !(frame.chunk_seq == 0 && self.config.initial_create_non_idempotent);
                Some(OutboxSpec {
                    target: format!("{target}:stream:{}", frame.stream_id),
                    payload,
                    idempotent,
                })
            })
            .collect()
    }

    /// Render this stream into a Web JSON payload containing all coalesced frames.
    #[must_use]
    pub fn render_web_json(&self) -> Value {
        json!({
            "kind": "stream",
            "stream_id": self.stream_id,
            "final_text": self.final_text(),
            "frames": self.frames,
            "web": self.options.web,
        })
    }

    /// Return frames strictly after `last_acked_chunk_seq` for crash-resumable delivery.
    #[must_use]
    pub fn pending_frames_after(&self, last_acked_chunk_seq: Option<u64>) -> &[OmniStreamFrame] {
        let Some(last) = last_acked_chunk_seq else {
            return &self.frames;
        };
        let pos = self.frames.partition_point(|frame| frame.chunk_seq <= last);
        &self.frames[pos..]
    }
}

/// Incremental coalescer turning fine-grained LLM token deltas into durable [`OmniStreamFrame`]s.
#[derive(Clone, Debug)]
pub struct OmniStreamCollector {
    stream_id: String,
    config: OmniStreamConfig,
    frames: Vec<OmniStreamFrame>,
    pending_delta: String,
    accumulated: String,
    last_flush_ms: u64,
    next_seq: u64,
}

impl OmniStreamCollector {
    /// Start collecting deltas for `stream_id` under `config`.
    #[must_use]
    pub fn new(stream_id: impl Into<String>, config: OmniStreamConfig) -> Self {
        Self {
            stream_id: stream_id.into(),
            config,
            frames: Vec::new(),
            pending_delta: String::new(),
            accumulated: String::new(),
            last_flush_ms: 0,
            next_seq: 0,
        }
    }

    /// Push one token delta at logical timestamp `now_ms`, flushing a coalesced frame whenever
    /// byte or interval thresholds are reached.
    pub fn push_delta(&mut self, delta: &str, now_ms: u64) -> Option<&OmniStreamFrame> {
        if delta.is_empty() {
            return None;
        }
        if self.next_seq == 0 && self.pending_delta.is_empty() {
            self.last_flush_ms = now_ms;
        }
        self.pending_delta.push_str(delta);
        self.accumulated.push_str(delta);
        let elapsed = now_ms.saturating_sub(self.last_flush_ms);
        let hit_bytes = self.pending_delta.len() >= self.config.max_batch_bytes;
        let hit_time =
            self.config.batch_interval_ms > 0 && elapsed >= self.config.batch_interval_ms;
        if hit_bytes || hit_time {
            self.flush_intermediate(now_ms);
            return self.frames.last();
        }
        None
    }

    fn flush_intermediate(&mut self, now_ms: u64) {
        let delta = take(&mut self.pending_delta);
        let frame = OmniStreamFrame {
            stream_id: self.stream_id.clone(),
            chunk_seq: self.next_seq,
            delta,
            accumulated: self.accumulated.clone(),
            is_final: false,
            cancelled: false,
        };
        self.next_seq = self.next_seq.saturating_add(1);
        self.last_flush_ms = now_ms;
        self.frames.push(frame);
    }

    /// Finalize the stream, emitting the terminal `is_final = true` frame.
    #[must_use]
    pub fn finish(mut self, cancelled: bool, options: ChannelOptions) -> OmniStreamSpec {
        let delta = take(&mut self.pending_delta);
        self.frames.push(OmniStreamFrame {
            stream_id: self.stream_id.clone(),
            chunk_seq: self.next_seq,
            delta,
            accumulated: self.accumulated,
            is_final: true,
            cancelled,
        });
        OmniStreamSpec {
            stream_id: self.stream_id,
            frames: self.frames,
            config: self.config,
            options,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collector_coalesces_by_bytes_and_interval_and_classifies_idempotency() {
        let cfg = OmniStreamConfig {
            batch_interval_ms: 200,
            max_batch_bytes: 10,
            initial_create_non_idempotent: true,
        };
        let mut col = OmniStreamCollector::new("st-1", cfg);
        assert!(col.push_delta("hello", 1_000).is_none());
        assert!(col.push_delta(" world!", 1_050).is_some()); // >= 10 bytes -> seq 0
        assert!(col.push_delta(" more", 1_260).is_some()); // >= 200ms -> seq 1
        let spec = col.finish(false, ChannelOptions::new());

        assert_eq!(spec.frames.len(), 3);
        assert_eq!(spec.frames[0].chunk_seq, 0);
        assert_eq!(spec.frames[0].accumulated, "hello world!");
        assert!(!spec.frames[0].is_final);
        assert_eq!(spec.frames[2].chunk_seq, 2);
        assert!(spec.frames[2].is_final);
        assert_eq!(spec.final_text(), "hello world! more");

        // Non-draft channel: initial create frame 0 is fail-closed (idempotent=false), edits are idempotent=true.
        let edit_specs = spec.to_outbox_specs("discord:ch:1", false);
        assert_eq!(edit_specs.len(), 3);
        assert!(!edit_specs[0].idempotent);
        assert!(edit_specs[1].idempotent);
        assert!(edit_specs[2].idempotent);

        // Draft channel: all accumulated draft frames are idempotent=true.
        let draft_specs = spec.to_outbox_specs("telegram:chat:1", true);
        assert!(draft_specs.iter().all(|s| s.idempotent));

        // Resume after acking chunk 0 yields frames 1 and 2 only.
        let remaining = spec.pending_frames_after(Some(0));
        assert_eq!(remaining.len(), 2);
        assert_eq!(remaining[0].chunk_seq, 1);
    }
}

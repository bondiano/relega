//! Conversation memory policies (`WindowWithSummary`) and pluggable external vector/RAG
//! [`MemoryStore`] contract.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::provider::ChatMessage;

/// Boxed `Send` future returned by async [`MemoryStore`] backends.
pub type MemoryFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Memory retention strategy applied to the agent's conversation history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemoryPolicy {
    /// Keep only the most recent `max_messages` turns without summarization.
    SlidingWindow {
        /// Maximum retained messages (excluding the system prompt).
        max_messages: usize,
    },
    /// Keep `keep_recent` recent turns verbatim and compress older turns via a durable LLM
    /// summarization step whenever history exceeds `summarize_threshold` messages.
    WindowWithSummary {
        /// Recent messages always kept verbatim after compaction.
        keep_recent: usize,
        /// Compaction triggers when non-system messages reach or exceed this count.
        summarize_threshold: usize,
        /// System/user prompt instruction guiding durable summarization.
        summary_prompt: String,
    },
}

impl Default for MemoryPolicy {
    fn default() -> Self {
        Self::WindowWithSummary {
            keep_recent: 10,
            summarize_threshold: 20,
            summary_prompt: String::from(
                "Summarize the earlier conversation concisely, preserving user goals, confirmed facts, tool outputs, and open decisions.",
            ),
        }
    }
}

/// One durable conversation memory buffer persisted inside an agent session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentMemory {
    /// Running summary produced by prior durable summarization steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_summary: Option<String>,
    /// Chronological non-system messages currently in the active window.
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    /// Monotonic counter of summarization compactions performed (used for deterministic `step_id`).
    #[serde(default)]
    pub summary_epoch: u64,
}

impl AgentMemory {
    /// Append one message to conversation history.
    pub fn push(&mut self, msg: ChatMessage) {
        self.messages.push(msg);
    }

    /// Enforce pure sliding-window eviction when configured with [`MemoryPolicy::SlidingWindow`].
    pub fn trim_sliding_window(&mut self, policy: &MemoryPolicy) {
        if let MemoryPolicy::SlidingWindow { max_messages } = policy
            && *max_messages > 0
            && self.messages.len() > *max_messages
        {
            let drop_count = self.messages.len() - *max_messages;
            let _ = self.messages.drain(0..drop_count);
        }
    }

    /// Check whether [`MemoryPolicy::WindowWithSummary`] requires a durable summarization step,
    /// returning `(summary_epoch, summary_prompt, messages_to_compress)` if triggered.
    #[must_use]
    pub fn pending_summarization(
        &self,
        policy: &MemoryPolicy,
    ) -> Option<(u64, String, Vec<ChatMessage>)> {
        let MemoryPolicy::WindowWithSummary {
            keep_recent,
            summarize_threshold,
            summary_prompt,
        } = policy
        else {
            return None;
        };
        if self.messages.len() < *summarize_threshold || self.messages.len() <= *keep_recent {
            return None;
        }
        let split_at = self.messages.len().saturating_sub(*keep_recent);
        Some((
            self.summary_epoch,
            summary_prompt.clone(),
            self.messages[..split_at].to_vec(),
        ))
    }

    /// Commit a freshly produced durable summary and retain only the recent tail of messages.
    pub fn apply_summary(&mut self, summary: String, keep_recent: usize) {
        self.running_summary = Some(summary);
        self.summary_epoch = self.summary_epoch.saturating_add(1);
        if self.messages.len() > keep_recent {
            let drop_count = self.messages.len() - keep_recent;
            let _ = self.messages.drain(0..drop_count);
        }
    }

    /// Render the ordered prompt message list combining `system_prompt`, any `running_summary`,
    /// any retrieved `rag_entries`, and the recent verbatim `messages`.
    #[must_use]
    pub fn build_prompt_messages(
        &self,
        system_prompt: Option<&str>,
        rag_entries: &[MemoryEntry],
    ) -> Vec<ChatMessage> {
        let mut out = Vec::with_capacity(self.messages.len() + 3);
        if let Some(sys) = system_prompt {
            out.push(ChatMessage::system(sys));
        }
        if let Some(summary) = &self.running_summary {
            out.push(ChatMessage::system(format!(
                "Conversation summary so far:\n{summary}"
            )));
        }
        if !rag_entries.is_empty() {
            let mut ctx = String::from("Relevant long-term memory:\n");
            for entry in rag_entries {
                ctx.push_str("- ");
                ctx.push_str(&entry.content);
                ctx.push('\n');
            }
            out.push(ChatMessage::system(ctx));
        }
        out.extend(self.messages.iter().cloned());
        out
    }
}

/// One searchable long-term memory record returned by [`MemoryStore`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MemoryEntry {
    /// Stable record identifier.
    pub id: String,
    /// Textual fact / document chunk.
    pub content: String,
    /// Optional structured metadata (channel, tags, timestamps).
    #[serde(default)]
    pub metadata: Value,
    /// Optional similarity score (`0.0..=1.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
}

/// Pluggable external RAG / vector database store for long-term agent memory.
pub trait MemoryStore: Send + Sync {
    /// Persist or upsert a memory entry scoped to `namespace` (e.g. canonical `OmniKey`).
    fn upsert<'a>(
        &'a self,
        namespace: &'a str,
        entry: MemoryEntry,
    ) -> MemoryFuture<'a, Result<(), String>>;

    /// Retrieve up to `limit` most relevant entries for `query` inside `namespace`.
    fn search<'a>(
        &'a self,
        namespace: &'a str,
        query: &'a str,
        limit: usize,
    ) -> MemoryFuture<'a, Result<Vec<MemoryEntry>, String>>;
}

/// Zero-dependency in-memory lexical [`MemoryStore`] suitable for offline tests and local runs.
#[derive(Debug, Default)]
pub struct InMemoryMemoryStore {
    buckets: Mutex<BTreeMap<String, Vec<MemoryEntry>>>,
}

impl InMemoryMemoryStore {
    /// Create an empty in-memory [`MemoryStore`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl MemoryStore for InMemoryMemoryStore {
    fn upsert<'a>(
        &'a self,
        namespace: &'a str,
        entry: MemoryEntry,
    ) -> MemoryFuture<'a, Result<(), String>> {
        let mut guard = self.buckets.lock().unwrap_or_else(PoisonError::into_inner);
        let list = guard.entry(namespace.to_owned()).or_default();
        if let Some(existing) = list.iter_mut().find(|e| e.id == entry.id) {
            *existing = entry;
        } else {
            list.push(entry);
        }
        Box::pin(async { Ok(()) })
    }

    fn search<'a>(
        &'a self,
        namespace: &'a str,
        query: &'a str,
        limit: usize,
    ) -> MemoryFuture<'a, Result<Vec<MemoryEntry>, String>> {
        let terms: Vec<String> = query
            .to_ascii_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| t.len() >= 2)
            .map(str::to_owned)
            .collect();
        let guard = self.buckets.lock().unwrap_or_else(PoisonError::into_inner);
        let mut scored: Vec<(usize, MemoryEntry)> = guard
            .get(namespace)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|e| {
                        let hay = e.content.to_ascii_lowercase();
                        let hits = terms.iter().filter(|t| hay.contains(t.as_str())).count();
                        if hits == 0 && !terms.is_empty() {
                            return None;
                        }
                        let mut cloned = e.clone();
                        let denom = terms.len().max(1);
                        let num_u16 = u16::try_from(hits).unwrap_or(u16::MAX);
                        let den_u16 = u16::try_from(denom).unwrap_or(u16::MAX);
                        cloned.score = Some(f32::from(num_u16) / f32::from(den_u16));
                        Some((hits, cloned))
                    })
                    .collect()
            })
            .unwrap_or_default();
        scored.sort_by_key(|a| Reverse(a.0));
        let results: Vec<MemoryEntry> = scored.into_iter().take(limit).map(|(_, e)| e).collect();
        Box::pin(async move { Ok(results) })
    }
}

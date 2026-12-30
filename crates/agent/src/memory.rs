//! Conversation memory policies (`WindowWithSummary`) and pluggable long-term hybrid
//! [`MemoryStore`] contracts re-exported from [`relega_storage::agent_memory`].

#[cfg(any(feature = "openai-compat", feature = "gemini"))]
use std::fmt;

pub use relega_storage::agent_memory::{
    AgentMemoryStore as MemoryStore, EmbeddingProvider, HybridSearchConfig,
    InMemoryAgentMemoryStore as InMemoryMemoryStore, MemoryEntry, MemoryFuture, NoEmbeddings,
};
#[cfg(any(feature = "openai-compat", feature = "gemini"))]
use reqwest::Client;
use serde::{Deserialize, Serialize};
#[cfg(any(feature = "openai-compat", feature = "gemini"))]
use serde_json::{Value, json};

use crate::provider::ChatMessage;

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

/// Built-in OpenAI-compatible `/embeddings` client (`OpenAI`, Ollama `/v1`, vLLM, llama.cpp)
/// implementing [`EmbeddingProvider`] (`feature = "openai-compat"`).
#[cfg(feature = "openai-compat")]
#[derive(Clone)]
pub struct OpenAiCompatEmbedder {
    client: Client,
    base_url: String,
    api_key: Option<String>,
    model: String,
    dimensions: Option<usize>,
}

#[cfg(feature = "openai-compat")]
impl fmt::Debug for OpenAiCompatEmbedder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiCompatEmbedder")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("dimensions", &self.dimensions)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "openai-compat")]
impl OpenAiCompatEmbedder {
    /// Construct an embeddings client targeting `base_url` (e.g. `"https://api.openai.com/v1"`
    /// or `"http://127.0.0.1:11434/v1"` for local Ollama).
    #[must_use]
    pub fn new(
        base_url: impl Into<String>,
        api_key: Option<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            client: Client::new(),
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            api_key,
            model: model.into(),
            dimensions: None,
        }
    }

    /// Advertise and request fixed output `dimensions` when supported by the embedding model.
    #[must_use]
    pub const fn with_dimensions(mut self, dimensions: usize) -> Self {
        self.dimensions = Some(dimensions);
        self
    }
}

#[cfg(feature = "openai-compat")]
impl EmbeddingProvider for OpenAiCompatEmbedder {
    fn dimensions(&self) -> Option<usize> {
        self.dimensions
    }

    fn embed<'a>(&'a self, text: &'a str) -> MemoryFuture<'a, Result<Vec<f32>, String>> {
        Box::pin(async move {
            let url = format!("{}/embeddings", self.base_url);
            let mut body = json!({
                "model": self.model,
                "input": text,
            });
            if let Some(dims) = self.dimensions
                && let Some(obj) = body.as_object_mut()
            {
                let _ = obj.insert(String::from("dimensions"), json!(dims));
            }
            let payload = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
            let mut req = self
                .client
                .post(url)
                .header("content-type", "application/json")
                .body(payload);
            if let Some(key) = &self.api_key {
                req = req.bearer_auth(key);
            }
            let resp = req.send().await.map_err(|e| e.to_string())?;
            let status = resp.status().as_u16();
            let raw = resp.bytes().await.map_err(|e| e.to_string())?;
            if !(200..300).contains(&status) {
                return Err(format!(
                    "embeddings HTTP {status}: {}",
                    String::from_utf8_lossy(&raw)
                ));
            }
            let parsed: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
            let arr = parsed
                .get("data")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|item| item.get("embedding"))
                .and_then(Value::as_array)
                .ok_or_else(|| String::from("missing data[0].embedding in response"))?;
            let mut out = Vec::with_capacity(arr.len());
            for v in arr {
                let Some(f) = v.as_f64() else {
                    return Err(String::from("non-numeric embedding component"));
                };
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "embedding vectors are stored as f32"
                )]
                out.push(f as f32);
            }
            Ok(out)
        })
    }
}

/// Built-in Google Gemini `:embedContent` client implementing [`EmbeddingProvider`]
/// (`feature = "gemini"`).
#[cfg(feature = "gemini")]
#[derive(Clone)]
pub struct GeminiEmbedder {
    client: Client,
    base_url: String,
    api_key: String,
    model: String,
    dimensions: Option<usize>,
}

#[cfg(feature = "gemini")]
impl fmt::Debug for GeminiEmbedder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeminiEmbedder")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("dimensions", &self.dimensions)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "gemini")]
impl GeminiEmbedder {
    /// Construct a Gemini embeddings client (e.g. model `"text-embedding-004"`).
    #[must_use]
    pub fn new(api_key: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            client: Client::new(),
            base_url: String::from("https://generativelanguage.googleapis.com/v1beta"),
            api_key: api_key.into(),
            model: model.into(),
            dimensions: None,
        }
    }

    /// Override the API base URL (e.g. for local mocks or proxies).
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        base_url
            .into()
            .trim_end_matches('/')
            .clone_into(&mut self.base_url);
        self
    }

    /// Advertise and request `outputDimensionality` when supported.
    #[must_use]
    pub const fn with_dimensions(mut self, dimensions: usize) -> Self {
        self.dimensions = Some(dimensions);
        self
    }
}

#[cfg(feature = "gemini")]
impl EmbeddingProvider for GeminiEmbedder {
    fn dimensions(&self) -> Option<usize> {
        self.dimensions
    }

    fn embed<'a>(&'a self, text: &'a str) -> MemoryFuture<'a, Result<Vec<f32>, String>> {
        Box::pin(async move {
            let url = format!("{}/models/{}:embedContent", self.base_url, self.model);
            let mut body = json!({
                "content": { "parts": [{ "text": text }] },
            });
            if let Some(dims) = self.dimensions
                && let Some(obj) = body.as_object_mut()
            {
                let _ = obj.insert(String::from("outputDimensionality"), json!(dims));
            }
            let payload = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
            let resp = self
                .client
                .post(url)
                .header("content-type", "application/json")
                .header("x-goog-api-key", &self.api_key)
                .body(payload)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = resp.status().as_u16();
            let raw = resp.bytes().await.map_err(|e| e.to_string())?;
            if !(200..300).contains(&status) {
                return Err(format!(
                    "gemini embedContent HTTP {status}: {}",
                    String::from_utf8_lossy(&raw)
                ));
            }
            let parsed: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
            let arr = parsed
                .get("embedding")
                .and_then(|e| e.get("values"))
                .and_then(Value::as_array)
                .ok_or_else(|| String::from("missing embedding.values in response"))?;
            let mut out = Vec::with_capacity(arr.len());
            for v in arr {
                let Some(f) = v.as_f64() else {
                    return Err(String::from("non-numeric embedding component"));
                };
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "embedding vectors are stored as f32"
                )]
                out.push(f as f32);
            }
            Ok(out)
        })
    }
}

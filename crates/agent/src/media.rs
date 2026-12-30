//! Multimodal content parts ([`ContentPart`]), reference-first [`MediaRef`], lazy
//! [`MediaResolver`] backed by [`relega_storage::BlobStore`], and unified [`PromptCachePolicy`].
//!
//! Storing compact [`MediaRef`] pointers (`BlobRef`, `ChannelFile`, `Url`, or bounded
//! `InlineBase64`) inside `ChatMessage` keeps `DurableHost` / `StepJournal` snapshots small and
//! prevents channel access tokens from ever entering durable storage.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use relega_omni::{ChannelId, OmniAttachment, OmniAttachmentKind, OmniMediaSource};
use relega_storage::{BlobRef, BlobStore, BlobStoreError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Default inline base64 limit when no [`BlobStore`] is attached (256 KiB).
pub const DEFAULT_MAX_INLINE_BASE64_BYTES: usize = 256 * 1024;
/// Default maximum attachment download / ingest size (20 MiB).
pub const DEFAULT_MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;

/// Boxed `Send` future returned by [`ChannelFileFetcher`].
pub type MediaFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Broad modality category carried by a [`MediaRef`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    /// Raster image (PNG, JPEG, WebP, GIF).
    Image,
    /// Audio clip or voice note (WAV, MP3, OGG, PCM).
    Audio,
    /// Document (PDF, plain text, CSV, markdown).
    Document,
    /// Video clip (MP4, `WebM`).
    Video,
}

impl MediaKind {
    /// Fallback MIME type when none was explicitly supplied.
    #[must_use]
    pub const fn default_mime(self) -> &'static str {
        match self {
            Self::Image => "image/png",
            Self::Audio => "audio/ogg",
            Self::Document => "application/pdf",
            Self::Video => "video/mp4",
        }
    }

    /// Map an [`OmniAttachmentKind`] into a multimodal [`MediaKind`].
    #[must_use]
    pub const fn from_omni(kind: OmniAttachmentKind) -> Self {
        match kind {
            OmniAttachmentKind::Photo => Self::Image,
            OmniAttachmentKind::Voice | OmniAttachmentKind::Audio => Self::Audio,
            OmniAttachmentKind::Document => Self::Document,
            OmniAttachmentKind::Video => Self::Video,
        }
    }
}

/// Compact reference-first pointer to multimodal media stored inside [`ContentPart::Media`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ref_kind", rename_all = "snake_case")]
pub enum MediaRef {
    /// Remote HTTP(S) URL (passed directly to providers supporting URLs or resolved lazily).
    Url {
        /// Media modality.
        kind: MediaKind,
        /// Remote URL.
        url: String,
        /// Optional MIME type hint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
    },
    /// Content-addressed or keyed reference stored in [`BlobStore`] (keeps `StepJournal` tiny).
    BlobRef {
        /// Media modality.
        kind: MediaKind,
        /// Compact storage pointer (`key`, `sha256`, `mime_type`, `size_bytes`).
        blob: BlobRef,
    },
    /// Lazy channel-native file reference downloaded on demand with channel credentials
    /// (never embeds channel tokens inside `StepJournal`).
    ChannelFile {
        /// Media modality.
        kind: MediaKind,
        /// Originating channel (`telegram`, `discord`, `slack`, ...).
        channel: ChannelId,
        /// Channel-native file identifier.
        file_id: String,
        /// Optional MIME type hint.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
    },
    /// Small inline base64 payload capped by [`DEFAULT_MAX_INLINE_BASE64_BYTES`].
    InlineBase64 {
        /// Media modality.
        kind: MediaKind,
        /// MIME content type (e.g. `"image/png"`, `"application/pdf"`).
        mime_type: String,
        /// Standard RFC 4648 base64 encoded payload.
        data_base64: String,
    },
}

impl MediaRef {
    /// Modality category of this media reference.
    #[must_use]
    pub const fn kind(&self) -> MediaKind {
        match self {
            Self::Url { kind, .. }
            | Self::BlobRef { kind, .. }
            | Self::ChannelFile { kind, .. }
            | Self::InlineBase64 { kind, .. } => *kind,
        }
    }

    /// Best-effort MIME content type for this media reference.
    #[must_use]
    pub fn mime_type(&self) -> &str {
        match self {
            Self::Url {
                kind, mime_type, ..
            }
            | Self::ChannelFile {
                kind, mime_type, ..
            } => mime_type.as_deref().unwrap_or_else(|| kind.default_mime()),
            Self::BlobRef { blob, .. } => blob.mime_type.as_str(),
            Self::InlineBase64 { mime_type, .. } => mime_type.as_str(),
        }
    }

    /// Create an inline base64 image reference from raw bytes.
    #[must_use]
    pub fn inline_bytes(kind: MediaKind, mime_type: impl Into<String>, bytes: &[u8]) -> Self {
        Self::InlineBase64 {
            kind,
            mime_type: mime_type.into(),
            data_base64: encode_base64(bytes),
        }
    }
}

/// One typed content part inside a multimodal [`crate::ChatMessage`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    /// Plain textual segment.
    Text {
        /// UTF-8 text content.
        text: String,
    },
    /// Reference-first multimodal attachment (image, audio, PDF/document, video).
    Media {
        /// Media reference.
        media: MediaRef,
    },
    /// Extended thinking / reasoning block emitted by reasoning models (with optional opaque
    /// provider signature preserved verbatim for multi-turn Anthropic / Gemini continuity).
    Reasoning {
        /// Visible reasoning / thought summary text.
        text: String,
        /// Optional opaque provider signature required when sending reasoning back on subsequent turns.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
}

impl ContentPart {
    /// Construct a [`Self::Text`] part.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    /// Construct a [`Self::Media`] part.
    #[must_use]
    pub const fn media(media: MediaRef) -> Self {
        Self::Media { media }
    }

    /// Construct a [`Self::Reasoning`] part.
    #[must_use]
    pub fn reasoning(text: impl Into<String>, signature: Option<String>) -> Self {
        Self::Reasoning {
            text: text.into(),
            signature,
        }
    }
}

/// Unified prompt caching strategy translated to `OpenAI`, Anthropic, and Gemini wire options.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PromptCachePolicy {
    /// Do not emit explicit prompt cache markers (default).
    #[default]
    Disabled,
    /// Enable automatic provider-appropriate caching (Anthropic ephemeral markers on system +
    /// tools + conversation prefix; `OpenAI` `prompt_cache_key` hint; Gemini context cache hint).
    Auto,
    /// Fine-grained explicit prompt cache configuration.
    Explicit {
        /// Optional stable `OpenAI` `prompt_cache_key` / routing key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_key: Option<String>,
        /// Optional Gemini `cachedContent` resource name (`cachedContents/...`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gemini_cached_content: Option<String>,
        /// Mark system prompt blocks as cacheable (Anthropic `cache_control: ephemeral`).
        #[serde(default)]
        cache_system: bool,
        /// Mark tool schemas as cacheable (Anthropic `cache_control: ephemeral`).
        #[serde(default)]
        cache_tools: bool,
    },
}

impl PromptCachePolicy {
    /// True if system prompt blocks should carry ephemeral cache markers.
    #[must_use]
    pub const fn caches_system(&self) -> bool {
        match self {
            Self::Disabled => false,
            Self::Auto => true,
            Self::Explicit { cache_system, .. } => *cache_system,
        }
    }

    /// True if tool schemas should carry ephemeral cache markers.
    #[must_use]
    pub const fn caches_tools(&self) -> bool {
        match self {
            Self::Disabled => false,
            Self::Auto => true,
            Self::Explicit { cache_tools, .. } => *cache_tools,
        }
    }
}

/// Errors returned while ingesting or lazily resolving multimodal media.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum MediaError {
    /// Attachment exceeded `max_attachment_bytes` or `max_inline_base64_bytes`.
    #[error("media payload too large ({size} bytes > {limit} bytes limit)")]
    TooLarge {
        /// Observed size.
        size: usize,
        /// Configured ceiling.
        limit: usize,
    },
    /// Backing [`BlobStore`] returned an error.
    #[error("blob store error: {0}")]
    Blob(#[from] BlobStoreError),
    /// Referenced blob key was not found in [`BlobStore`].
    #[error("blob `{0}` not found")]
    BlobNotFound(String),
    /// No [`ChannelFileFetcher`] was registered for the originating channel.
    #[error("no media fetcher registered for channel `{0}`")]
    MissingChannelFetcher(String),
    /// Remote download or base64 decode failed.
    #[error("media fetch/decode failed: {0}")]
    Resolve(String),
}

/// Materialized bytes returned by [`MediaResolver::resolve`] right before provider encoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedMedia {
    /// Media modality.
    pub kind: MediaKind,
    /// Verified MIME content type.
    pub mime_type: String,
    /// Raw payload bytes.
    pub bytes: Vec<u8>,
}

impl ResolvedMedia {
    /// Encode raw bytes as standard RFC 4648 base64.
    #[must_use]
    pub fn to_base64(&self) -> String {
        encode_base64(&self.bytes)
    }

    /// Format as a `data:<mime>;base64,<data>` URI (used by `OpenAI` `image_url` payloads).
    #[must_use]
    pub fn to_data_uri(&self) -> String {
        format!("data:{};base64,{}", self.mime_type, self.to_base64())
    }
}

/// Raw downloaded media bytes paired with an optional detected MIME type.
pub type FetchedMedia = (Vec<u8>, Option<String>);

/// Channel-specific downloader registered on [`MediaResolver`] to fetch private channel files
/// (Telegram `getFile`, Slack `url_private_download`, Discord attachments) using channel credentials
/// that never enter `StepJournal`.
pub trait ChannelFileFetcher: Send + Sync {
    /// Download `file_id` from `channel`, enforcing `max_bytes` ceiling.
    fn fetch<'a>(
        &'a self,
        channel: &'a ChannelId,
        file_id: &'a str,
        max_bytes: usize,
    ) -> MediaFuture<'a, Result<FetchedMedia, MediaError>>;
}

/// Lazy multimodal media ingester & resolver bridging [`OmniAttachment`], [`BlobStore`], and
/// channel-scoped [`ChannelFileFetcher`]s into [`crate::LlmProvider`] requests.
#[derive(Clone)]
pub struct MediaResolver {
    blob_store: Option<Arc<dyn BlobStore>>,
    fetchers: BTreeMap<ChannelId, Arc<dyn ChannelFileFetcher>>,
    max_attachment_bytes: usize,
    max_inline_base64_bytes: usize,
}

impl fmt::Debug for MediaResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaResolver")
            .field("has_blob_store", &self.blob_store.is_some())
            .field(
                "fetcher_channels",
                &self.fetchers.keys().collect::<Vec<_>>(),
            )
            .field("max_attachment_bytes", &self.max_attachment_bytes)
            .field("max_inline_base64_bytes", &self.max_inline_base64_bytes)
            .finish()
    }
}

impl Default for MediaResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaResolver {
    /// Create a [`MediaResolver`] with default caps (20 MiB attachment, 256 KiB inline base64).
    #[must_use]
    pub fn new() -> Self {
        Self {
            blob_store: None,
            fetchers: BTreeMap::new(),
            max_attachment_bytes: DEFAULT_MAX_ATTACHMENT_BYTES,
            max_inline_base64_bytes: DEFAULT_MAX_INLINE_BASE64_BYTES,
        }
    }

    /// Attach a [`BlobStore`] used to offload raw bytes and cache lazily fetched channel files.
    #[must_use]
    pub fn with_blob_store(mut self, store: Arc<dyn BlobStore>) -> Self {
        self.blob_store = Some(store);
        self
    }

    /// Register a channel-scoped [`ChannelFileFetcher`] (e.g. Telegram, Slack, Discord).
    #[must_use]
    pub fn with_channel_fetcher(
        mut self,
        channel: ChannelId,
        fetcher: Arc<dyn ChannelFileFetcher>,
    ) -> Self {
        self.fetchers.insert(channel, fetcher);
        self
    }

    /// Override maximum attachment bytes allowed during ingest and lazy downloads (default: 20 MiB).
    #[must_use]
    pub const fn with_max_attachment_bytes(mut self, limit: usize) -> Self {
        self.max_attachment_bytes = limit;
        self
    }

    /// Override maximum inline base64 byte ceiling when no [`BlobStore`] is configured (default: 256 KiB).
    #[must_use]
    pub const fn with_max_inline_base64_bytes(mut self, limit: usize) -> Self {
        self.max_inline_base64_bytes = limit;
        self
    }

    /// Convert an inbound [`OmniAttachment`] into a compact [`MediaRef`] safe for `StepJournal`.
    ///
    /// - Raw bytes offload to [`BlobStore`] when attached (falling back to `InlineBase64` only up
    ///   to `max_inline_base64_bytes`).
    /// - Channel file IDs remain lazy [`MediaRef::ChannelFile`] pointers (0 downloads until LLM call).
    ///
    /// # Errors
    /// Returns [`MediaError::TooLarge`] or [`MediaError::Blob`] on size limit or storage failures.
    pub async fn ingest_omni_attachment(
        &self,
        attachment: &OmniAttachment,
    ) -> Result<MediaRef, MediaError> {
        let kind = MediaKind::from_omni(attachment.kind);
        match &attachment.source {
            OmniMediaSource::Bytes {
                data, mime_type, ..
            } => {
                if data.len() > self.max_attachment_bytes {
                    return Err(MediaError::TooLarge {
                        size: data.len(),
                        limit: self.max_attachment_bytes,
                    });
                }
                let mime = mime_type
                    .clone()
                    .unwrap_or_else(|| kind.default_mime().to_owned());
                if let Some(store) = &self.blob_store {
                    let blob = store.put(None, &mime, data).await?;
                    Ok(MediaRef::BlobRef { kind, blob })
                } else if data.len() <= self.max_inline_base64_bytes {
                    Ok(MediaRef::inline_bytes(kind, mime, data))
                } else {
                    Err(MediaError::TooLarge {
                        size: data.len(),
                        limit: self.max_inline_base64_bytes,
                    })
                }
            }
            OmniMediaSource::Url { url, .. } => Ok(MediaRef::Url {
                kind,
                url: url.clone(),
                mime_type: None,
            }),
            OmniMediaSource::ChannelFileId { channel, file_id } => Ok(MediaRef::ChannelFile {
                kind,
                channel: channel.clone(),
                file_id: file_id.clone(),
                mime_type: None,
            }),
        }
    }

    /// Lazily materialize bytes for `media`, consulting [`BlobStore`] cache before invoking any
    /// [`ChannelFileFetcher`].
    ///
    /// # Errors
    /// Returns [`MediaError`] if the blob is missing, fetcher is absent, or size exceeds limits.
    pub async fn resolve(&self, media: &MediaRef) -> Result<ResolvedMedia, MediaError> {
        match media {
            MediaRef::InlineBase64 {
                kind,
                mime_type,
                data_base64,
            } => {
                let bytes = decode_base64(data_base64)
                    .ok_or_else(|| MediaError::Resolve(String::from("invalid base64 payload")))?;
                if bytes.len() > self.max_attachment_bytes {
                    return Err(MediaError::TooLarge {
                        size: bytes.len(),
                        limit: self.max_attachment_bytes,
                    });
                }
                Ok(ResolvedMedia {
                    kind: *kind,
                    mime_type: mime_type.clone(),
                    bytes,
                })
            }
            MediaRef::BlobRef { kind, blob } => {
                let store = self
                    .blob_store
                    .as_ref()
                    .ok_or_else(|| MediaError::BlobNotFound(blob.key.clone()))?;
                let data = store
                    .get(&blob.key)
                    .await?
                    .ok_or_else(|| MediaError::BlobNotFound(blob.key.clone()))?;
                if data.bytes.len() > self.max_attachment_bytes {
                    return Err(MediaError::TooLarge {
                        size: data.bytes.len(),
                        limit: self.max_attachment_bytes,
                    });
                }
                Ok(ResolvedMedia {
                    kind: *kind,
                    mime_type: data.mime_type,
                    bytes: data.bytes,
                })
            }
            MediaRef::ChannelFile {
                kind,
                channel,
                file_id,
                mime_type,
            } => {
                let cache_key = format!("ch:{}:{file_id}", channel.as_str());
                if let Some(store) = &self.blob_store
                    && let Ok(Some(cached)) = store.get(&cache_key).await
                {
                    return Ok(ResolvedMedia {
                        kind: *kind,
                        mime_type: cached.mime_type,
                        bytes: cached.bytes,
                    });
                }
                let fetcher = self.fetchers.get(channel).ok_or_else(|| {
                    MediaError::MissingChannelFetcher(channel.as_str().to_owned())
                })?;
                let (bytes, detected_mime) = fetcher
                    .fetch(channel, file_id, self.max_attachment_bytes)
                    .await?;
                if bytes.len() > self.max_attachment_bytes {
                    return Err(MediaError::TooLarge {
                        size: bytes.len(),
                        limit: self.max_attachment_bytes,
                    });
                }
                let final_mime = detected_mime
                    .or_else(|| mime_type.clone())
                    .unwrap_or_else(|| kind.default_mime().to_owned());
                if let Some(store) = &self.blob_store {
                    let _ = store.put(Some(&cache_key), &final_mime, &bytes).await;
                }
                Ok(ResolvedMedia {
                    kind: *kind,
                    mime_type: final_mime,
                    bytes,
                })
            }
            MediaRef::Url {
                kind,
                url,
                mime_type,
            } => Err(MediaError::Resolve(format!(
                "URL media `{url}` ({kind:?}, {mime_type:?}) should be sent directly as URL or fetched via custom BlobStore"
            ))),
        }
    }

    /// Materialize every `BlobRef` and `ChannelFile` inside `parts` into `InlineBase64` right
    /// before sending to an LLM provider (without mutating the persisted `AgentMemory`!).
    ///
    /// # Errors
    /// Returns [`MediaError`] if any referenced media fails to resolve.
    pub async fn materialize_parts(
        &self,
        parts: &[ContentPart],
    ) -> Result<Vec<ContentPart>, MediaError> {
        let mut out = Vec::with_capacity(parts.len());
        for part in parts {
            match part {
                ContentPart::Media {
                    media: media @ (MediaRef::BlobRef { .. } | MediaRef::ChannelFile { .. }),
                } => {
                    let resolved = self.resolve(media).await?;
                    let data_base64 = resolved.to_base64();
                    out.push(ContentPart::Media {
                        media: MediaRef::InlineBase64 {
                            kind: resolved.kind,
                            mime_type: resolved.mime_type,
                            data_base64,
                        },
                    });
                }
                other => out.push(other.clone()),
            }
        }
        Ok(out)
    }
}

/// Pure-Rust standard RFC 4648 base64 encoder.
#[must_use]
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(char::from(TABLE[((n >> 18) & 0x3f) as usize]));
        out.push(char::from(TABLE[((n >> 12) & 0x3f) as usize]));
        if chunk.len() > 1 {
            out.push(char::from(TABLE[((n >> 6) & 0x3f) as usize]));
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(char::from(TABLE[(n & 0x3f) as usize]));
        } else {
            out.push('=');
        }
    }
    out
}

/// Pure-Rust standard RFC 4648 base64 decoder.
#[must_use]
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.as_chunks::<4>().0 {
        let v0 = b64_val(chunk[0])?;
        let v1 = b64_val(chunk[1])?;
        out.push((v0 << 2) | (v1 >> 4));
        if chunk[2] != b'=' {
            let v2 = b64_val(chunk[2])?;
            out.push((v1 << 4) | (v2 >> 2));
            if chunk[3] != b'=' {
                let v3 = b64_val(chunk[3])?;
                out.push((v2 << 6) | v3);
            }
        }
    }
    Some(out)
}

const fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

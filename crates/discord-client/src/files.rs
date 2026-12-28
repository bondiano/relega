//! Binary file upload descriptor for Discord `multipart/form-data` endpoints.

use alloc::string::String;
use alloc::vec::Vec;

/// A file uploaded as `files[N]` alongside `payload_json` on Discord multipart endpoints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscordFile {
    /// Filename reported in `Content-Disposition` (e.g. `"chart.png"`).
    pub filename: String,
    /// Raw file bytes.
    pub bytes: Vec<u8>,
    /// Optional MIME type (defaults to `application/octet-stream` in HTTP transports).
    pub content_type: Option<String>,
}

impl DiscordFile {
    /// Create a file upload from a filename and byte buffer.
    #[must_use]
    pub fn new(filename: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            filename: filename.into(),
            bytes: bytes.into(),
            content_type: None,
        }
    }

    /// Attach an explicit MIME content type (e.g. `"image/png"`).
    #[must_use]
    pub fn with_content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = Some(content_type.into());
        self
    }
}

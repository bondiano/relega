//! Multipart upload helpers for Bot API 10.x [`SendRichMessage`] requests.
//!
//! `relega_core::rich::RichMessage` builds `InputRichMessage` blocks using string references
//! (`file_id`, HTTPS URLs, or `attach://<name>`). When a rich message embeds local files
//! ([`InputFile`] bytes, disk paths, or streams), [`RichMessageUploads`] allocates deterministic
//! `attach://` names and binds the binary parts onto [`Attached<SendRichMessage>`].

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::requests::SendRichMessage;
use crate::{Attached, InputFile, Request as _};

/// Collects local [`InputFile`] uploads referenced inside a Bot API 10.x `InputRichMessage`.
///
/// ```
/// use relega_telegram_client::InputFile;
/// use relega_telegram_client::rich::RichMessageUploads;
/// use relega_telegram_client::requests::SendRichMessage;
/// use relega_telegram_client::model::{InputMediaPhoto, InputRichBlock, InputRichBlockPhoto, InputRichMessage};
///
/// let mut uploads = RichMessageUploads::new();
/// let photo_ref = uploads.add(InputFile::bytes("chart.png", vec![1, 2, 3]));
/// let rich = InputRichMessage::new().blocks(vec![InputRichBlock::Photo(Box::new(
///     InputRichBlockPhoto::new(InputMediaPhoto::new(photo_ref)),
/// ))]);
/// let req = uploads.attach_to(SendRichMessage::new(42, rich));
/// assert_eq!(req.request().chat_id, Some(42.into()));
/// ```
#[derive(Debug, Default)]
pub struct RichMessageUploads {
    files: Vec<(String, InputFile)>,
}

impl RichMessageUploads {
    /// Start an empty upload collector.
    #[must_use]
    pub const fn new() -> Self {
        Self { files: Vec::new() }
    }

    /// Number of queued binary parts.
    #[must_use]
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Returns `true` if no local uploads have been added.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Register `file` under an automatically generated attachment name and return
    /// the corresponding `"attach://<name>"` media URI to embed into `RichMessage::photo`
    /// or `RichMessage::document`.
    #[must_use]
    pub fn add(&mut self, file: InputFile) -> String {
        let name = format!("rich_media_{}", self.files.len());
        let uri = format!("attach://{name}");
        self.files.push((name, file));
        uri
    }

    /// Register `file` under an explicit attachment `name` and return `"attach://<name>"`.
    #[must_use]
    pub fn add_named(&mut self, name: impl Into<String>, file: InputFile) -> String {
        let name = name.into();
        let uri = format!("attach://{name}");
        self.files.push((name, file));
        uri
    }

    /// Attach all collected files onto `request` for multipart transmission.
    #[must_use]
    pub fn attach_to(self, request: SendRichMessage) -> Attached<SendRichMessage> {
        let mut iter = self.files.into_iter();
        let Some((first_name, first_file)) = iter.next() else {
            return Attached {
                request,
                files: Vec::new(),
            };
        };
        let mut attached = request.attach(first_name, first_file);
        for (name, file) in iter {
            attached = attached.attach(name, file);
        }
        attached
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Request;
    use relega_telegram_types::model::{
        InputMediaPhoto, InputRichBlock, InputRichBlockPhoto, InputRichMessage,
    };

    #[test]
    fn uploads_bind_deterministic_attach_uris_and_parts() {
        let mut uploads = RichMessageUploads::new();
        let uri = uploads.add(InputFile::bytes("a.png", vec![9, 8, 7]));
        assert_eq!(uri, "attach://rich_media_0");
        let rich = InputRichMessage::new().blocks(vec![InputRichBlock::Photo(Box::new(
            InputRichBlockPhoto::new(InputMediaPhoto::new(uri)),
        ))]);
        let req = uploads.attach_to(SendRichMessage::new(10, rich));
        let files = req.into_files();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "rich_media_0");
    }
}

//! Typed Telegram chat actions (`typing`, `upload_photo`, etc.) and default heartbeat interval.

use core::fmt;
use core::time::Duration;

use relega_telegram_types::target::ChatTarget;

use crate::requests::SendChatAction;

/// Default repeat interval (4 seconds) for keeping a Telegram chat-action indicator active
/// (Telegram clears indicators after 5 seconds).
pub const DEFAULT_CHAT_ACTION_INTERVAL: Duration = Duration::from_secs(4);

/// Strongly typed Telegram `sendChatAction` status indicator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ChatAction {
    /// `"typing"` for text messages.
    Typing,
    /// `"upload_photo"` for photos.
    UploadPhoto,
    /// `"record_video"` for recording videos.
    RecordVideo,
    /// `"upload_video"` for uploading videos.
    UploadVideo,
    /// `"record_voice"` for recording voice notes.
    RecordVoice,
    /// `"upload_voice"` for uploading voice notes.
    UploadVoice,
    /// `"upload_document"` for general files.
    UploadDocument,
    /// `"choose_sticker"` for stickers.
    ChooseSticker,
    /// `"find_location"` for location data.
    FindLocation,
    /// `"record_video_note"` for recording video notes.
    RecordVideoNote,
    /// `"upload_video_note"` for uploading video notes.
    UploadVideoNote,
}

impl ChatAction {
    /// Telegram Bot API wire value for `sendChatAction.action`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Typing => "typing",
            Self::UploadPhoto => "upload_photo",
            Self::RecordVideo => "record_video",
            Self::UploadVideo => "upload_video",
            Self::RecordVoice => "record_voice",
            Self::UploadVoice => "upload_voice",
            Self::UploadDocument => "upload_document",
            Self::ChooseSticker => "choose_sticker",
            Self::FindLocation => "find_location",
            Self::RecordVideoNote => "record_video_note",
            Self::UploadVideoNote => "upload_video_note",
        }
    }

    /// Build a [`SendChatAction`] targeting `target`, preserving forum topic and business fields.
    #[must_use]
    pub fn request_for(self, target: &ChatTarget) -> SendChatAction {
        SendChatAction::to_target(target, self.as_str())
    }
}

impl fmt::Display for ChatAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

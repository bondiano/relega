//! Type-safe builder for `sendMediaGroup` albums mixing IDs, URLs, paths, bytes, and streams.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use relega_telegram_types::model::{
    InputMediaAudio, InputMediaDocument, InputMediaLivePhoto, InputMediaPhoto, InputMediaVideo,
};

use crate::requests::AlbumItem;
use crate::{FileSource, InputFile};

/// Validation failure while constructing a media album.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AlbumError {
    /// No media items were added to the album.
    #[error("media album must not be empty")]
    Empty,
    /// Telegram requires between 2 and 10 items per media group.
    #[error("media album must contain between 2 and 10 items, got {0}")]
    InvalidCount(usize),
    /// Documents and audio items cannot be mixed with photos, videos, or each other.
    #[error("media album mixes incompatible media types")]
    IncompatibleMediaTypes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaFamily {
    Visual,
    Audio,
    Document,
}

/// Fluent builder for `sendMediaGroup` albums.
///
/// IDs and URLs stay plain JSON strings; adding at least one uploaded file
/// (bytes, local path, or stream) automatically generates unique `attach://`
/// keys so identical filenames never collide, and switches `sendMediaGroup` to
/// `multipart/form-data`.
#[derive(Debug, Default, Clone)]
pub struct Album {
    media: Vec<AlbumItem>,
    attachments: Vec<(String, InputFile)>,
    families: Vec<MediaFamily>,
}

impl Album {
    /// Start an empty album.
    pub const fn new() -> Self {
        Self {
            media: Vec::new(),
            attachments: Vec::new(),
            families: Vec::new(),
        }
    }

    fn push_source(&mut self, source: FileSource) -> String {
        match source {
            FileSource::Reference(reference) => reference,
            FileSource::Upload(file) => {
                let key = format!("album_part_{}", self.attachments.len());
                self.attachments.push((key.clone(), file));
                format!("attach://{key}")
            }
        }
    }

    /// Add a photo from a Telegram ID, URL, byte buffer, local path, or stream.
    #[must_use]
    pub fn photo(self, media: impl Into<FileSource>) -> Self {
        self.photo_with(media, |p| p)
    }

    /// Add a photo and customize its [`InputMediaPhoto`] fields (caption, spoiler, etc.).
    #[must_use]
    pub fn photo_with(
        mut self,
        media: impl Into<FileSource>,
        configure: impl FnOnce(InputMediaPhoto) -> InputMediaPhoto,
    ) -> Self {
        let wire = self.push_source(media.into());
        self.media
            .push(AlbumItem::Photo(configure(InputMediaPhoto::new(wire))));
        self.families.push(MediaFamily::Visual);
        self
    }

    /// Add a video from a Telegram ID, URL, byte buffer, local path, or stream.
    #[must_use]
    pub fn video(self, media: impl Into<FileSource>) -> Self {
        self.video_with(media, |v| v)
    }

    /// Add a video and customize its [`InputMediaVideo`] fields.
    #[must_use]
    pub fn video_with(
        self,
        media: impl Into<FileSource>,
        configure: impl FnOnce(InputMediaVideo) -> InputMediaVideo,
    ) -> Self {
        self.video_with_attachments(media, None, None, configure)
    }

    /// Add a video with optional uploaded or referenced `thumbnail` and `cover`.
    #[must_use]
    pub fn video_with_attachments(
        mut self,
        media: impl Into<FileSource>,
        thumbnail: Option<FileSource>,
        cover: Option<FileSource>,
        configure: impl FnOnce(InputMediaVideo) -> InputMediaVideo,
    ) -> Self {
        let wire = self.push_source(media.into());
        let mut item = InputMediaVideo::new(wire);
        if let Some(thumb) = thumbnail {
            item = item.thumbnail(self.push_source(thumb));
        }
        if let Some(cover_src) = cover {
            item = item.cover(self.push_source(cover_src));
        }
        self.media.push(AlbumItem::Video(configure(item)));
        self.families.push(MediaFamily::Visual);
        self
    }

    /// Add a live photo item (video + photo pair).
    #[must_use]
    pub fn live_photo(self, video: impl Into<FileSource>, photo: impl Into<FileSource>) -> Self {
        self.live_photo_with(video, photo, |item| item)
    }

    /// Add a live photo item and customize its [`InputMediaLivePhoto`] fields.
    #[must_use]
    pub fn live_photo_with(
        mut self,
        video: impl Into<FileSource>,
        photo: impl Into<FileSource>,
        configure: impl FnOnce(InputMediaLivePhoto) -> InputMediaLivePhoto,
    ) -> Self {
        let video_wire = self.push_source(video.into());
        let photo_wire = self.push_source(photo.into());
        self.media
            .push(AlbumItem::LivePhoto(configure(InputMediaLivePhoto::new(
                video_wire, photo_wire,
            ))));
        self.families.push(MediaFamily::Visual);
        self
    }

    /// Add an audio item.
    #[must_use]
    pub fn audio(self, media: impl Into<FileSource>) -> Self {
        self.audio_with(media, None, |a| a)
    }

    /// Add an audio item with an optional thumbnail and custom fields.
    #[must_use]
    pub fn audio_with(
        mut self,
        media: impl Into<FileSource>,
        thumbnail: Option<FileSource>,
        configure: impl FnOnce(InputMediaAudio) -> InputMediaAudio,
    ) -> Self {
        let wire = self.push_source(media.into());
        let mut item = InputMediaAudio::new(wire);
        if let Some(thumb) = thumbnail {
            item = item.thumbnail(self.push_source(thumb));
        }
        self.media.push(AlbumItem::Audio(configure(item)));
        self.families.push(MediaFamily::Audio);
        self
    }

    /// Add a document item.
    #[must_use]
    pub fn document(self, media: impl Into<FileSource>) -> Self {
        self.document_with(media, None, |d| d)
    }

    /// Add a document item with an optional thumbnail and custom fields.
    #[must_use]
    pub fn document_with(
        mut self,
        media: impl Into<FileSource>,
        thumbnail: Option<FileSource>,
        configure: impl FnOnce(InputMediaDocument) -> InputMediaDocument,
    ) -> Self {
        let wire = self.push_source(media.into());
        let mut item = InputMediaDocument::new(wire);
        if let Some(thumb) = thumbnail {
            item = item.thumbnail(self.push_source(thumb));
        }
        self.media.push(AlbumItem::Document(configure(item)));
        self.families.push(MediaFamily::Document);
        self
    }

    /// Validate item count (2..=10) and media compatibility and produce a [`BuiltAlbum`].
    pub fn build(self) -> Result<BuiltAlbum, AlbumError> {
        let count = self.media.len();
        if count == 0 {
            return Err(AlbumError::Empty);
        }
        if !(2..=10).contains(&count) {
            return Err(AlbumError::InvalidCount(count));
        }
        if let Some(&first) = self.families.first()
            && self.families.iter().any(|&family| family != first)
        {
            return Err(AlbumError::IncompatibleMediaTypes);
        }
        Ok(BuiltAlbum {
            media: self.media,
            attachments: self.attachments,
        })
    }
}

/// Validated media album ready to pass directly into [`crate::requests::SendMediaGroup::new`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltAlbum {
    pub(crate) media: Vec<AlbumItem>,
    pub(crate) attachments: Vec<(String, InputFile)>,
}

impl BuiltAlbum {
    /// Media items in album order.
    pub fn items(&self) -> &[AlbumItem] {
        &self.media
    }

    /// Whether any item or nested thumbnail/cover requires `multipart/form-data`.
    pub const fn requires_multipart(&self) -> bool {
        !self.attachments.is_empty()
    }
}

/// Accepted input for [`crate::requests::SendMediaGroup::new`]: either a validated [`BuiltAlbum`]
/// or a raw `Vec<AlbumItem>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumInput {
    pub(crate) media: Vec<AlbumItem>,
    pub(crate) attachments: Vec<(String, InputFile)>,
}

impl From<BuiltAlbum> for AlbumInput {
    fn from(album: BuiltAlbum) -> Self {
        Self {
            media: album.media,
            attachments: album.attachments,
        }
    }
}

impl From<Vec<AlbumItem>> for AlbumInput {
    fn from(media: Vec<AlbumItem>) -> Self {
        Self {
            media,
            attachments: Vec::new(),
        }
    }
}

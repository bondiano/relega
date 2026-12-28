//! Binary values remain outside the JSON parameters throughout serialization.
//!
//! File sources are always chosen explicitly: Telegram file IDs and URLs use
//! [`InputFile::id`] / [`InputFile::url`] (or [`FileSource::Reference`]), while
//! local paths, byte buffers, and streams use [`InputFile::path`],
//! [`InputFile::bytes`], [`InputFile::reader`], and [`InputFile::stream`].

use alloc::borrow::ToOwned;
#[cfg(feature = "std")]
use alloc::format;
use alloc::string::String;
#[cfg(feature = "std")]
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
#[cfg(feature = "std")]
use core::pin::Pin;
#[cfg(feature = "std")]
use core::task::{Context, Poll};
#[cfg(feature = "std")]
use std::fs::{self, File};
#[cfg(feature = "std")]
use std::io::Read;
#[cfg(feature = "std")]
use std::path::PathBuf;
#[cfg(feature = "std")]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(feature = "std")]
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::{Value, from_slice};

use crate::Request;
use crate::requests::NESTED_FILE_KEYS;

#[cfg(feature = "std")]
const READER_CHUNK_SIZE: usize = 64 * 1024;

#[cfg(feature = "std")]
static NEXT_STREAM_ID: AtomicU64 = AtomicU64::new(1);

/// Error reported by a streaming upload or download source.
/// Diagnostics never include bot tokens or credential-bearing URLs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct StreamError {
    message: String,
    transient: bool,
}

impl StreamError {
    /// Create a non-transient stream error with a credential-free message.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            transient: false,
        }
    }

    /// Create a stream error with an explicit transience hint.
    pub fn with_transient(message: impl Into<String>, transient: bool) -> Self {
        Self {
            message: message.into(),
            transient,
        }
    }

    /// Safe human-readable description.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether the underlying I/O failure is likely transient.
    pub const fn is_transient(&self) -> bool {
        self.transient
    }
}

/// One-shot pull-based byte stream for uploads and downloads.
/// Dropping the stream immediately closes the underlying source (including on cancellation).
#[cfg(feature = "std")]
pub trait ByteStream: Send {
    /// Pull the next non-empty chunk, `None` on EOF, or a stream error.
    fn poll_next(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Vec<u8>, StreamError>>>;
}

/// A synchronous `std::io::Read` adapted into bounded [`ByteStream`] chunks.
#[cfg(feature = "std")]
struct ReaderStream {
    reader: Box<dyn Read + Send>,
    chunk_size: usize,
    done: bool,
}

#[cfg(feature = "std")]
impl ByteStream for ReaderStream {
    fn poll_next(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Vec<u8>, StreamError>>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        let mut buf = vec![0_u8; this.chunk_size];
        match this.reader.read(&mut buf) {
            Ok(0) => {
                this.done = true;
                Poll::Ready(None)
            }
            Ok(n) => {
                buf.truncate(n);
                Poll::Ready(Some(Ok(buf)))
            }
            Err(err) => {
                this.done = true;
                Poll::Ready(Some(Err(StreamError::new(format!(
                    "upload read error: {}",
                    err.kind()
                )))))
            }
        }
    }
}

#[cfg(feature = "std")]
type SharedByteStream = Arc<Mutex<Option<Pin<Box<dyn ByteStream>>>>>;

/// Take-once handle for a non-replayable byte stream.
/// Cloning shares ownership of the same underlying stream; taking it once consumes it.
#[cfg(feature = "std")]
#[derive(Clone)]
pub struct OnceStream {
    id: u64,
    inner: SharedByteStream,
}

#[cfg(feature = "std")]
impl OnceStream {
    /// Wrap a [`ByteStream`] so it can be consumed at most once.
    pub fn new(stream: impl ByteStream + 'static) -> Self {
        Self {
            id: NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed),
            inner: Arc::new(Mutex::new(Some(Box::pin(stream)))),
        }
    }

    /// Take the underlying stream for a single transmission attempt.
    /// Returns `None` if it was already consumed by a previous attempt.
    pub fn take(&self) -> Option<Pin<Box<dyn ByteStream>>> {
        self.inner.lock().expect("stream lock poisoned").take()
    }

    /// Returns `true` if the stream has already been taken.
    pub fn is_consumed(&self) -> bool {
        self.inner.lock().expect("stream lock poisoned").is_none()
    }
}

#[cfg(feature = "std")]
impl PartialEq for OnceStream {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

#[cfg(feature = "std")]
impl Eq for OnceStream {}

#[cfg(feature = "std")]
impl fmt::Debug for OnceStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OnceStream")
            .field("id", &self.id)
            .field("consumed", &self.is_consumed())
            .finish_non_exhaustive()
    }
}

/// Backing data source for an [`InputFile`] upload.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum InputSource {
    /// Complete file contents in memory (replayable across retries).
    Bytes(Vec<u8>),
    /// Local filesystem path opened on demand (replayable by reopening).
    #[cfg(feature = "std")]
    Path(PathBuf),
    /// One-shot stream that cannot be replayed after its first attempt.
    #[cfg(feature = "std")]
    Stream(OnceStream),
}

impl fmt::Debug for InputSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bytes(bytes) => f.debug_struct("Bytes").field("len", &bytes.len()).finish(),
            #[cfg(feature = "std")]
            Self::Path(_) => f.debug_struct("Path").finish_non_exhaustive(),
            #[cfg(feature = "std")]
            Self::Stream(stream) => fmt::Debug::fmt(stream, f),
        }
    }
}

/// A binary upload. The form field name comes from the request, independently of `filename`.
///
/// Construct Telegram references explicitly with [`InputFile::id`] or [`InputFile::url`],
/// and local uploads with [`InputFile::bytes`], `InputFile::path`, `InputFile::reader`,
/// or `InputFile::stream` (file/reader/stream require the `std` feature).
#[derive(Clone, PartialEq, Eq)]
pub struct InputFile {
    /// Filename supplied to the multipart encoder.
    pub filename: String,
    /// Optional MIME type (`type/subtype`) sent as the part's `Content-Type`.
    pub mime_type: Option<String>,
    pub(crate) source: InputSource,
}

impl InputFile {
    /// Reference a Telegram `file_id` (sent as a plain JSON string, never read from disk).
    pub fn id(file_id: impl Into<String>) -> FileSource {
        FileSource::Reference(file_id.into())
    }

    /// Reference an HTTP(S) URL supported by Telegram (sent as a plain JSON string).
    pub fn url(url: impl Into<String>) -> FileSource {
        FileSource::Reference(url.into())
    }

    /// Prepare an in-memory binary upload without performing I/O.
    pub fn bytes(filename: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            filename: filename.into(),
            mime_type: None,
            source: InputSource::Bytes(bytes.into()),
        }
    }

    /// Prepare an upload streamed from a local filesystem path.
    /// The file is checked before transport dispatch and opened on demand.
    #[cfg(feature = "std")]
    pub fn path(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        Self {
            filename,
            mime_type: None,
            source: InputSource::Path(path),
        }
    }

    /// Prepare a one-shot streaming upload from an async [`ByteStream`].
    /// Cannot be replayed on retry; dropping the upload closes the stream.
    #[cfg(feature = "std")]
    pub fn stream(filename: impl Into<String>, stream: impl ByteStream + 'static) -> Self {
        Self {
            filename: filename.into(),
            mime_type: None,
            source: InputSource::Stream(OnceStream::new(stream)),
        }
    }

    /// Prepare a one-shot streaming upload from any `std::io::Read + Send + 'static`.
    /// Reads in bounded 64 KiB chunks; dropping the upload closes the reader.
    #[cfg(feature = "std")]
    pub fn reader(filename: impl Into<String>, reader: impl Read + Send + 'static) -> Self {
        Self::stream(
            filename,
            ReaderStream {
                reader: Box::new(reader),
                chunk_size: READER_CHUNK_SIZE,
                done: false,
            },
        )
    }

    /// Override the filename sent in `Content-Disposition`.
    #[must_use]
    pub fn filename(mut self, name: impl Into<String>) -> Self {
        self.filename = name.into();
        self
    }

    /// Set an explicit MIME type (`type/subtype`) for this upload part.
    #[must_use]
    pub fn mime_type(mut self, mime: impl Into<String>) -> Self {
        self.mime_type = Some(mime.into());
        self
    }

    /// Return the underlying byte slice if this file was created with [`Self::bytes`].
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match &self.source {
            InputSource::Bytes(bytes) => Some(bytes.as_slice()),
            #[cfg(feature = "std")]
            InputSource::Path(_) | InputSource::Stream(_) => None,
        }
    }

    /// Inspect the backing upload source.
    pub const fn source(&self) -> &InputSource {
        &self.source
    }

    /// Consume the upload and return its filename, optional MIME type, and backing source.
    pub fn into_parts(self) -> (String, Option<String>, InputSource) {
        (self.filename, self.mime_type, self.source)
    }

    /// Whether this upload can be safely sent again on a retry attempt.
    /// In-memory buffers and disk paths are replayable; one-shot streams are not.
    pub fn is_replayable(&self) -> bool {
        match &self.source {
            InputSource::Bytes(_) => true,
            #[cfg(feature = "std")]
            InputSource::Path(_) => true,
            #[cfg(feature = "std")]
            InputSource::Stream(_) => false,
        }
    }
}

impl fmt::Debug for InputFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InputFile")
            .field("filename", &self.filename)
            .field("mime_type", &self.mime_type)
            .field("source", &self.source)
            .finish()
    }
}

#[cfg(any(test, feature = "serde-deserialize"))]
impl<'de> serde::Deserialize<'de> for InputFile {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct RawInputFile {
            filename: String,
            #[serde(default)]
            bytes: Vec<u8>,
            #[serde(default)]
            mime_type: Option<String>,
        }
        let raw = RawInputFile::deserialize(deserializer)?;
        Ok(Self {
            filename: raw.filename,
            mime_type: raw.mime_type,
            source: InputSource::Bytes(raw.bytes),
        })
    }
}

/// A Bot API `InputFile or String` field. Strings are Telegram references, never local paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(any(test, feature = "serde-deserialize"), derive(serde::Deserialize))]
#[serde(untagged)]
pub enum FileSource {
    /// A Telegram file identifier or a URL supported by the method.
    Reference(String),
    /// A new binary part carried by [`Request::into_files`].
    #[serde(skip_serializing)]
    Upload(InputFile),
}

impl FileSource {
    pub(crate) const fn is_upload(&self) -> bool {
        matches!(self, Self::Upload(_))
    }

    #[expect(
        clippy::ref_option,
        reason = "serde skip_serializing_if takes a reference to the field"
    )]
    pub(crate) fn omit_from_json(value: &Option<Self>) -> bool {
        value.as_ref().is_none_or(Self::is_upload)
    }

    pub(crate) fn into_upload(self) -> Option<InputFile> {
        match self {
            Self::Reference(_) => None,
            Self::Upload(file) => Some(file),
        }
    }
}

impl From<InputFile> for FileSource {
    fn from(file: InputFile) -> Self {
        Self::Upload(file)
    }
}

impl From<String> for FileSource {
    fn from(reference: String) -> Self {
        Self::Reference(reference)
    }
}

impl From<&str> for FileSource {
    fn from(reference: &str) -> Self {
        Self::Reference(reference.to_owned())
    }
}

/// Validate that a MIME type is a safe RFC 9110 `type/subtype` token without header injection.
pub fn is_valid_mime_type(mime: &str) -> bool {
    let Some((major, minor)) = mime.split_once('/') else {
        return false;
    };
    if major.is_empty() || minor.is_empty() || minor.contains('/') {
        return false;
    }
    let is_tchar = |b: u8| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'#'
                    | b'$'
                    | b'%'
                    | b'&'
                    | b'\''
                    | b'*'
                    | b'+'
                    | b'-'
                    | b'.'
                    | b'^'
                    | b'_'
                    | b'`'
                    | b'|'
                    | b'~'
            )
    };
    major.bytes().all(is_tchar) && minor.bytes().all(is_tchar)
}

/// Validation failure category for a prepared multipart request.
pub(crate) enum MultipartError {
    Invalid(&'static str),
    #[cfg(feature = "std")]
    FileIo(&'static str),
    #[cfg(feature = "std")]
    NonReplayable(&'static str),
}

/// Structured multipart data. The transport chooses the boundary and encodes the form.
/// Strings become plain text fields, arrays and objects become JSON fields.
#[derive(Clone, PartialEq, Eq)]
pub struct Multipart {
    /// The JSON object containing all non-binary method parameters.
    pub parameters: Vec<u8>,
    /// Each form field name and the file source to send for it.
    pub files: Vec<(String, InputFile)>,
}

impl Multipart {
    /// Returns `true` if every attached file can be replayed on a subsequent attempt.
    pub fn is_replayable(&self) -> bool {
        self.files.iter().all(|(_, file)| file.is_replayable())
    }

    pub(crate) fn validate(&self, direct: &[&str]) -> Result<(), MultipartError> {
        if self.files.is_empty() && !self.parameters.windows(9).any(|w| w == b"attach://") {
            return Ok(());
        }
        let params: Value = from_slice(&self.parameters)
            .map_err(|_| MultipartError::Invalid("invalid multipart parameters"))?;
        let mut refs = Vec::new();
        attachment_names(&params, direct, &mut refs);
        for (i, (name, file)) in self.files.iter().enumerate() {
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                return Err(MultipartError::Invalid("invalid multipart field name"));
            }
            if self.files[..i].iter().any(|(key, _)| key == name) {
                return Err(MultipartError::Invalid("duplicate multipart field name"));
            }
            if params.get(name).is_some() {
                return Err(MultipartError::Invalid(
                    "file name conflicts with a method parameter",
                ));
            }
            if !direct.contains(&name.as_str()) && !refs.contains(&name.as_str()) {
                return Err(MultipartError::Invalid(
                    "multipart file has no matching attach:// reference",
                ));
            }
            if file.filename.is_empty()
                || file.filename.contains(['"', '\\'])
                || file.filename.contains(char::is_control)
            {
                return Err(MultipartError::Invalid("invalid multipart filename"));
            }
            if let Some(mime) = &file.mime_type
                && !is_valid_mime_type(mime)
            {
                return Err(MultipartError::Invalid("invalid multipart MIME type"));
            }
            #[cfg(feature = "std")]
            match &file.source {
                InputSource::Bytes(_) => {}
                InputSource::Path(path) => {
                    let meta = fs::metadata(path).map_err(|_| {
                        MultipartError::FileIo("upload file does not exist or cannot be accessed")
                    })?;
                    if !meta.is_file() {
                        return Err(MultipartError::FileIo("upload path is not a regular file"));
                    }
                    File::open(path).map_err(|_| {
                        MultipartError::FileIo("upload file cannot be opened for reading")
                    })?;
                }
                InputSource::Stream(stream) => {
                    if stream.is_consumed() {
                        return Err(MultipartError::NonReplayable(
                            "one-shot upload stream has already been consumed and cannot be replayed",
                        ));
                    }
                }
            }
        }
        for name in refs {
            if !self.files.iter().any(|(key, _)| key == name) {
                return Err(MultipartError::Invalid(
                    "attach:// reference has no matching multipart file",
                ));
            }
        }
        Ok(())
    }
}

// Plain message text, captions and user-defined strings can also start with "attach://".
fn attachment_names<'a>(value: &'a Value, keys: &[&str], out: &mut Vec<&'a str>) {
    if let Value::Array(values) = value {
        for item in values {
            attachment_names(item, NESTED_FILE_KEYS, out);
        }
    } else if let Value::Object(object) = value {
        for (key, value) in object {
            if keys.contains(&key.as_str())
                && let Some(name) = value.as_str().and_then(|s| s.strip_prefix("attach://"))
            {
                out.push(name);
            } else {
                attachment_names(value, NESTED_FILE_KEYS, out);
            }
        }
    }
}

impl fmt::Debug for Multipart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Multipart")
            .field("files", &self.files.len())
            .finish_non_exhaustive()
    }
}

/// A request annotated with an explicit queue rule name without manual JSON.
#[derive(Clone, Debug, Serialize)]
#[serde(transparent)]
pub struct WithRule<R> {
    pub(crate) request: R,
    #[serde(skip)]
    pub(crate) rule: String,
}

impl<R> WithRule<R> {
    /// Inspect the selected queue rule name.
    pub fn rule(&self) -> &str {
        &self.rule
    }

    /// Borrow the underlying typed request.
    pub const fn request(&self) -> &R {
        &self.request
    }
}

impl<R: Request> Request for WithRule<R> {
    const METHOD: &'static str = R::METHOD;
    type Output = R::Output;
    const FILE_FIELDS: &'static [&'static str] = R::FILE_FIELDS;

    fn validate(&self) -> Result<(), &'static str> {
        self.request.validate()
    }

    fn target_chat_id(&self) -> Option<i64> {
        self.request.target_chat_id()
    }

    fn queue_rule(&self) -> Option<&str> {
        Some(&self.rule)
    }

    fn is_paid_broadcast(&self) -> bool {
        self.request.is_paid_broadcast()
    }

    fn into_files(self) -> Vec<(String, InputFile)> {
        self.request.into_files()
    }
}

/// A request with explicit parts for nested `attach://name` references.
#[derive(Clone, Debug, Serialize)]
#[serde(transparent)]
pub struct Attached<R> {
    pub(crate) request: R,
    #[serde(skip)]
    pub(crate) files: Vec<(String, InputFile)>,
}

impl<R> Attached<R> {
    /// Supply another nested file by its attachment name.
    #[must_use]
    pub fn attach(mut self, name: impl Into<String>, file: InputFile) -> Self {
        self.files.push((name.into(), file));
        self
    }

    /// Transform the underlying typed request while preserving all attached files.
    #[must_use]
    pub fn map_request(mut self, f: impl FnOnce(R) -> R) -> Self {
        self.request = f(self.request);
        self
    }

    /// Borrow the underlying typed request.
    pub const fn request(&self) -> &R {
        &self.request
    }
}

impl<R: Request> Request for Attached<R> {
    const METHOD: &'static str = R::METHOD;
    type Output = R::Output;
    const FILE_FIELDS: &'static [&'static str] = R::FILE_FIELDS;

    fn validate(&self) -> Result<(), &'static str> {
        self.request.validate()
    }

    fn target_chat_id(&self) -> Option<i64> {
        self.request.target_chat_id()
    }

    fn queue_rule(&self) -> Option<&str> {
        self.request.queue_rule()
    }

    fn is_paid_broadcast(&self) -> bool {
        self.request.is_paid_broadcast()
    }

    fn into_files(self) -> Vec<(String, InputFile)> {
        let mut files = self.request.into_files();
        files.extend(self.files);
        files
    }
}

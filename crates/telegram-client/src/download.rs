//! Streaming and bounded-buffer Telegram file downloads (`getFile` -> bytes, file, or stream).

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use core::future::poll_fn;
use core::marker::PhantomData;
use core::pin::Pin;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::requests::GetFile;
use crate::{ByteStream, Client, ClientError, Execute, SyncTransport, Transport};

/// Default chunk size (64 KiB) used for streaming downloads and disk writes.
pub const DEFAULT_DOWNLOAD_CHUNK_SIZE: usize = 64 * 1024;

/// Default maximum download size (50 MiB).
pub const DEFAULT_MAX_DOWNLOAD_BYTES: u64 = 50 * 1024 * 1024;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

/// Bounds for file downloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadOptions {
    /// Maximum accepted file size in bytes. `None` removes the cap.
    pub max_bytes: Option<u64>,
    /// Upper bound for each streamed chunk / disk write buffer.
    pub chunk_size: usize,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            max_bytes: Some(DEFAULT_MAX_DOWNLOAD_BYTES),
            chunk_size: DEFAULT_DOWNLOAD_CHUNK_SIZE,
        }
    }
}

impl DownloadOptions {
    /// Start from the default 50 MiB cap and 64 KiB chunk buffer.
    pub const fn new() -> Self {
        Self {
            max_bytes: Some(DEFAULT_MAX_DOWNLOAD_BYTES),
            chunk_size: DEFAULT_DOWNLOAD_CHUNK_SIZE,
        }
    }

    /// Override the maximum accepted file size in bytes.
    #[must_use]
    pub const fn max_bytes(mut self, limit: u64) -> Self {
        self.max_bytes = Some(limit);
        self
    }

    /// Disable the size cap.
    #[must_use]
    pub const fn unlimited(mut self) -> Self {
        self.max_bytes = None;
        self
    }

    /// Set the bounded chunk size used when streaming or writing to disk (clamped to >= 1024).
    #[must_use]
    pub const fn chunk_size(mut self, bytes: usize) -> Self {
        self.chunk_size = if bytes < 1024 { 1024 } else { bytes };
        self
    }
}

/// Failures when resolving `getFile` or streaming file bytes from Telegram.
/// Diagnostics never include bot tokens or credential-bearing URLs.
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum DownloadError<E> {
    /// The preceding `getFile` RPC failed.
    #[error("getFile failed: {0}")]
    GetFile(#[from] ClientError<E>),
    /// Telegram did not return a downloadable `file_path` for this `file_id`.
    #[error("Telegram returned no file_path for file `{file_id}`")]
    MissingFilePath {
        /// Requested Telegram `file_id`.
        file_id: String,
    },
    /// Declared `Content-Length` or streamed bytes exceeded the configured limit.
    #[error("downloaded file exceeds the configured limit of {limit} bytes")]
    TooLarge {
        /// Configured upper bound in bytes.
        limit: u64,
    },
    /// The HTTP download request failed before or during streaming.
    #[error("file download failed: {message}")]
    Transport {
        /// Safe credential-free diagnostic supplied by the transport.
        message: String,
        /// Transport transience hint.
        transient: bool,
        /// Explicit access only; excluded from Display, Debug, and source chains.
        cause: E,
    },
    /// The response stream failed mid-transfer.
    #[error("file stream interrupted: {message}")]
    Stream {
        /// Safe credential-free diagnostic.
        message: String,
        /// Whether the interruption may be transient.
        transient: bool,
    },
    /// Writing or renaming the local destination file failed.
    #[error("local file I/O failed: {0}")]
    Io(#[from] io::Error),
}

impl<E> fmt::Debug for DownloadError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Raw streaming download handle returned by [`FileDownload::download_file`].
pub struct DownloadBody {
    /// Optional `Content-Length` declared by the server.
    pub content_length: Option<u64>,
    /// Pull-based chunk stream. Dropping it cancels and closes the HTTP response.
    pub stream: Pin<Box<dyn ByteStream>>,
}

impl DownloadBody {
    /// Wrap a [`ByteStream`] and optional `Content-Length`.
    pub fn new(content_length: Option<u64>, stream: impl ByteStream + 'static) -> Self {
        Self {
            content_length,
            stream: Box::pin(stream),
        }
    }
}

impl fmt::Debug for DownloadBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DownloadBody")
            .field("content_length", &self.content_length)
            .finish_non_exhaustive()
    }
}

/// Async transport capability for streaming Telegram files from `/file/bot<token>/<file_path>`.
pub trait FileDownload: Transport {
    /// Open a streaming download for `file_path`.
    /// Transports must reject credential leaks and enforce `max_bytes` against `Content-Length`.
    fn download_file(
        &self,
        file_path: &str,
        options: DownloadOptions,
    ) -> impl Future<Output = Result<DownloadBody, Self::Error>> + Send;
}

/// Bounded streaming file reader returned by [`Client::download_stream`].
pub struct DownloadStream<E> {
    body: DownloadBody,
    options: DownloadOptions,
    bytes_read: u64,
    pending: Vec<u8>,
    pending_offset: usize,
    _marker: PhantomData<fn() -> E>,
}

impl<E> fmt::Debug for DownloadStream<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DownloadStream")
            .field("content_length", &self.body.content_length)
            .field("bytes_read", &self.bytes_read)
            .field("max_bytes", &self.options.max_bytes)
            .finish_non_exhaustive()
    }
}

impl<E> DownloadStream<E> {
    fn new(body: DownloadBody, options: DownloadOptions) -> Result<Self, DownloadError<E>> {
        if let (Some(limit), Some(declared)) = (options.max_bytes, body.content_length)
            && declared > limit
        {
            return Err(DownloadError::TooLarge { limit });
        }
        Ok(Self {
            body,
            options,
            bytes_read: 0,
            pending: Vec::new(),
            pending_offset: 0,
            _marker: PhantomData,
        })
    }

    /// Declared `Content-Length`, if sent by the server.
    pub const fn content_length(&self) -> Option<u64> {
        self.body.content_length
    }

    /// Total bytes yielded so far.
    pub const fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    /// Pull the next bounded chunk (at most `options.chunk_size` bytes), or `None` on EOF.
    pub async fn next_chunk(&mut self) -> Option<Result<Vec<u8>, DownloadError<E>>> {
        let max_chunk = self.options.chunk_size.max(1024);
        if self.pending_offset < self.pending.len() {
            let end = (self.pending_offset + max_chunk).min(self.pending.len());
            let slice = self.pending[self.pending_offset..end].to_vec();
            self.pending_offset = end;
            if self.pending_offset == self.pending.len() {
                self.pending.clear();
                self.pending_offset = 0;
            }
            return Some(self.account(slice));
        }

        loop {
            let item = poll_fn(|cx| self.body.stream.as_mut().poll_next(cx)).await;
            match item {
                None => return None,
                Some(Err(err)) => {
                    return Some(Err(DownloadError::Stream {
                        message: err.message().to_owned(),
                        transient: err.is_transient(),
                    }));
                }
                Some(Ok(chunk)) if chunk.is_empty() => {}
                Some(Ok(chunk)) => {
                    if chunk.len() <= max_chunk {
                        return Some(self.account(chunk));
                    }
                    self.pending = chunk;
                    let slice = self.pending[..max_chunk].to_vec();
                    self.pending_offset = max_chunk;
                    return Some(self.account(slice));
                }
            }
        }
    }

    fn account(&mut self, chunk: Vec<u8>) -> Result<Vec<u8>, DownloadError<E>> {
        let len = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
        let next = self.bytes_read.saturating_add(len);
        if let Some(limit) = self.options.max_bytes
            && next > limit
        {
            return Err(DownloadError::TooLarge { limit });
        }
        self.bytes_read = next;
        Ok(chunk)
    }
}

/// Blocking download handle returned by [`SyncFileDownload::download_file_sync`].
pub struct SyncDownloadBody {
    /// Optional `Content-Length` declared by the server.
    pub content_length: Option<u64>,
    /// Blocking reader over the HTTP response body.
    pub reader: Box<dyn Read + Send>,
}

impl SyncDownloadBody {
    /// Wrap a blocking reader and optional `Content-Length`.
    pub fn new(content_length: Option<u64>, reader: impl Read + Send + 'static) -> Self {
        Self {
            content_length,
            reader: Box::new(reader),
        }
    }
}

impl fmt::Debug for SyncDownloadBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyncDownloadBody")
            .field("content_length", &self.content_length)
            .finish_non_exhaustive()
    }
}

/// Blocking transport capability for streaming Telegram files from `/file/bot<token>/<file_path>`.
pub trait SyncFileDownload: SyncTransport {
    /// Open a blocking download stream for `file_path`.
    fn download_file_sync(
        &self,
        file_path: &str,
        options: DownloadOptions,
    ) -> Result<SyncDownloadBody, Self::Error>;
}

/// Blocking reader enforcing [`DownloadOptions::max_bytes`] incrementally.
pub struct BoundedDownloadReader<E> {
    body: SyncDownloadBody,
    options: DownloadOptions,
    bytes_read: u64,
    _marker: PhantomData<fn() -> E>,
}

impl<E> fmt::Debug for BoundedDownloadReader<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoundedDownloadReader")
            .field("content_length", &self.body.content_length)
            .field("bytes_read", &self.bytes_read)
            .field("max_bytes", &self.options.max_bytes)
            .finish()
    }
}

impl<E> BoundedDownloadReader<E> {
    fn new(body: SyncDownloadBody, options: DownloadOptions) -> Result<Self, DownloadError<E>> {
        if let (Some(limit), Some(declared)) = (options.max_bytes, body.content_length)
            && declared > limit
        {
            return Err(DownloadError::TooLarge { limit });
        }
        Ok(Self {
            body,
            options,
            bytes_read: 0,
            _marker: PhantomData,
        })
    }

    /// Declared `Content-Length`, if sent by the server.
    pub const fn content_length(&self) -> Option<u64> {
        self.body.content_length
    }

    /// Total bytes read so far.
    pub const fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    /// Read the next bounded chunk (at most `options.chunk_size` bytes).
    pub fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, DownloadError<E>> {
        let mut buf = vec![0_u8; self.options.chunk_size.max(1024)];
        let n = self
            .body
            .reader
            .read(&mut buf)
            .map_err(|err| DownloadError::Stream {
                message: format!("file download stream error: {}", err.kind()),
                transient: matches!(
                    err.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::UnexpectedEof
                ),
            })?;
        if n == 0 {
            return Ok(None);
        }
        buf.truncate(n);
        let len = u64::try_from(n).unwrap_or(u64::MAX);
        let next = self.bytes_read.saturating_add(len);
        if let Some(limit) = self.options.max_bytes
            && next > limit
        {
            return Err(DownloadError::TooLarge { limit });
        }
        self.bytes_read = next;
        Ok(Some(buf))
    }
}

/// RAII temporary file deleted automatically on drop (including errors or future cancellation).
struct TempFileGuard {
    path: PathBuf,
    file: Option<File>,
    armed: bool,
}

impl TempFileGuard {
    fn create_for(dest: &Path) -> io::Result<Self> {
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let pid = process::id();
        for _ in 0..64 {
            let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".relega-dl-{pid}-{seq}.part"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    return Ok(Self {
                        path: candidate,
                        file: Some(file),
                        armed: true,
                    });
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate unique temporary download file",
        ))
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        if let Some(file) = &mut self.file {
            file.write_all(bytes)
        } else {
            Err(io::Error::other(
                "temporary download file already finalized",
            ))
        }
    }

    fn persist(mut self, dest: &Path) -> io::Result<()> {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
        }
        fs::rename(&self.path, dest)?;
        self.armed = false;
        Ok(())
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        self.file.take();
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl<T: FileDownload> Client<T> {
    async fn resolve_file_path(&self, file_id: String) -> Result<String, DownloadError<T::Error>> {
        let file = self.execute(GetFile::new(file_id.clone())).await?;
        match file.file_path {
            Some(path) if !path.is_empty() => Ok(path),
            _ => Err(DownloadError::MissingFilePath { file_id }),
        }
    }

    /// Resolve `file_id` via `getFile` and open a bounded chunk stream with default options.
    pub async fn download_stream(
        &self,
        file_id: impl Into<String>,
    ) -> Result<DownloadStream<T::Error>, DownloadError<T::Error>> {
        self.download_stream_with(file_id, DownloadOptions::default())
            .await
    }

    /// Resolve `file_id` via `getFile` and open a bounded chunk stream with explicit options.
    pub async fn download_stream_with(
        &self,
        file_id: impl Into<String>,
        options: DownloadOptions,
    ) -> Result<DownloadStream<T::Error>, DownloadError<T::Error>> {
        let path = self.resolve_file_path(file_id.into()).await?;
        self.download_path_stream(&path, options).await
    }

    /// Open a bounded chunk stream directly for a `file_path` previously returned by `getFile`.
    pub async fn download_path_stream(
        &self,
        file_path: &str,
        options: DownloadOptions,
    ) -> Result<DownloadStream<T::Error>, DownloadError<T::Error>> {
        let body = self
            .transport
            .download_file(file_path, options)
            .await
            .map_err(|cause| DownloadError::Transport {
                message: T::error_message(&cause),
                transient: T::is_transient(&cause),
                cause,
            })?;
        DownloadStream::new(body, options)
    }

    /// Resolve `file_id` via `getFile` and download the file into memory using default bounds.
    pub async fn download_bytes(
        &self,
        file_id: impl Into<String>,
    ) -> Result<Vec<u8>, DownloadError<T::Error>> {
        self.download_bytes_with(file_id, DownloadOptions::default())
            .await
    }

    /// Resolve `file_id` via `getFile` and download the file into memory with explicit bounds.
    pub async fn download_bytes_with(
        &self,
        file_id: impl Into<String>,
        options: DownloadOptions,
    ) -> Result<Vec<u8>, DownloadError<T::Error>> {
        let path = self.resolve_file_path(file_id.into()).await?;
        self.download_path_bytes(&path, options).await
    }

    /// Download a `file_path` returned by `getFile` into memory.
    pub async fn download_path_bytes(
        &self,
        file_path: &str,
        options: DownloadOptions,
    ) -> Result<Vec<u8>, DownloadError<T::Error>> {
        let mut stream = self.download_path_stream(file_path, options).await?;
        let mut out = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            out.extend_from_slice(&chunk?);
        }
        Ok(out)
    }

    /// Resolve `file_id` via `getFile` and stream directly to `dest` via an atomic temporary file.
    /// Incomplete temporary files are deleted on error or cancellation.
    pub async fn download_to_file(
        &self,
        file_id: impl Into<String>,
        dest: impl AsRef<Path>,
    ) -> Result<u64, DownloadError<T::Error>> {
        self.download_to_file_with(file_id, dest, DownloadOptions::default())
            .await
    }

    /// Resolve `file_id` via `getFile` and stream directly to `dest` with explicit bounds.
    pub async fn download_to_file_with(
        &self,
        file_id: impl Into<String>,
        dest: impl AsRef<Path>,
        options: DownloadOptions,
    ) -> Result<u64, DownloadError<T::Error>> {
        let path = self.resolve_file_path(file_id.into()).await?;
        self.download_path_to_file(&path, dest, options).await
    }

    /// Stream a `file_path` returned by `getFile` directly to `dest` with bounded memory usage.
    pub async fn download_path_to_file(
        &self,
        file_path: &str,
        dest: impl AsRef<Path>,
        options: DownloadOptions,
    ) -> Result<u64, DownloadError<T::Error>> {
        let dest = dest.as_ref();
        let mut stream = self.download_path_stream(file_path, options).await?;
        let mut guard = TempFileGuard::create_for(dest)?;
        while let Some(chunk) = stream.next_chunk().await {
            let bytes = chunk?;
            guard.write_all(&bytes)?;
        }
        let total = stream.bytes_read();
        guard.persist(dest)?;
        Ok(total)
    }
}

impl<T: SyncFileDownload> Client<T> {
    fn resolve_file_path_sync(&self, file_id: String) -> Result<String, DownloadError<T::Error>> {
        let file = self.execute_sync(GetFile::new(file_id.clone()))?;
        match file.file_path {
            Some(path) if !path.is_empty() => Ok(path),
            _ => Err(DownloadError::MissingFilePath { file_id }),
        }
    }

    /// Synchronously resolve `file_id` via `getFile` and open a bounded download reader.
    pub fn download_reader_sync(
        &self,
        file_id: impl Into<String>,
        options: DownloadOptions,
    ) -> Result<BoundedDownloadReader<T::Error>, DownloadError<T::Error>> {
        let path = self.resolve_file_path_sync(file_id.into())?;
        self.download_path_reader_sync(&path, options)
    }

    /// Synchronously open a bounded download reader for a `file_path`.
    pub fn download_path_reader_sync(
        &self,
        file_path: &str,
        options: DownloadOptions,
    ) -> Result<BoundedDownloadReader<T::Error>, DownloadError<T::Error>> {
        let body = self
            .transport
            .download_file_sync(file_path, options)
            .map_err(|cause| DownloadError::Transport {
                message: T::error_message(&cause),
                transient: T::is_transient(&cause),
                cause,
            })?;
        BoundedDownloadReader::new(body, options)
    }

    /// Synchronously download `file_id` into memory.
    pub fn download_bytes_sync(
        &self,
        file_id: impl Into<String>,
        options: DownloadOptions,
    ) -> Result<Vec<u8>, DownloadError<T::Error>> {
        let mut reader = self.download_reader_sync(file_id, options)?;
        let mut out = Vec::new();
        while let Some(chunk) = reader.next_chunk()? {
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    /// Synchronously stream `file_id` directly to `dest` via an atomic temporary file.
    pub fn download_to_file_sync(
        &self,
        file_id: impl Into<String>,
        dest: impl AsRef<Path>,
        options: DownloadOptions,
    ) -> Result<u64, DownloadError<T::Error>> {
        let dest = dest.as_ref();
        let mut reader = self.download_reader_sync(file_id, options)?;
        let mut guard = TempFileGuard::create_for(dest)?;
        while let Some(chunk) = reader.next_chunk()? {
            guard.write_all(&chunk)?;
        }
        let total = reader.bytes_read();
        guard.persist(dest)?;
        Ok(total)
    }
}

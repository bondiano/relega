//! Pure-Rust bounded Discord Gateway transport decompression (`zlib-stream` & `zstd-stream`).

#[cfg(feature = "zstd")]
use std::collections::VecDeque;
#[cfg(feature = "zstd")]
use std::io::{self, Read};

#[cfg(feature = "zlib")]
use flate2::{Decompress, FlushDecompress, Status};
#[cfg(feature = "zstd")]
use ruzstd::decoding::{FrameDecoder, StreamingDecoder};
use thiserror::Error;

/// Discord `zlib-stream` sync-flush marker terminating each compressed WebSocket message.
pub const ZLIB_SUFFIX: [u8; 4] = [0x00, 0x00, 0xFF, 0xFF];
/// Default upper bound for a single decompressed Gateway frame (32 MiB) to stop zip bombs.
pub const DEFAULT_MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

/// Transport-level WebSocket compression negotiated via `?compress=...`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TransportCompression {
    /// Uncompressed JSON text frames.
    #[default]
    None,
    /// Continuous `zlib-stream` across binary WebSocket frames (requires feature `zlib`).
    #[cfg(feature = "zlib")]
    ZlibStream,
    /// Continuous `zstd-stream` across binary WebSocket frames (requires feature `zstd`).
    #[cfg(feature = "zstd")]
    ZstdStream,
}

impl TransportCompression {
    /// Query parameter value for `?compress=<value>`, or `None` when uncompressed.
    #[must_use]
    pub const fn query_param(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            #[cfg(feature = "zlib")]
            Self::ZlibStream => Some("zlib-stream"),
            #[cfg(feature = "zstd")]
            Self::ZstdStream => Some("zstd-stream"),
        }
    }
}

/// Errors produced while inflating compressed Gateway transport frames.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CompressionError {
    /// Compressed stream violated `zlib` or `zstd` framing.
    #[error("Discord Gateway decompression failed: {0}")]
    Decode(String),
    /// Inflated payload exceeded the configured memory cap.
    #[error("decompressed Discord Gateway frame exceeds {0} bytes")]
    FrameTooLarge(usize),
    /// Decompressed frame was not valid UTF-8 JSON.
    #[error("decompressed Discord Gateway frame is not valid UTF-8")]
    InvalidUtf8,
}

#[cfg(feature = "zstd")]
#[derive(Default)]
struct ChunkReader {
    buf: VecDeque<u8>,
}

#[cfg(feature = "zstd")]
impl Read for ChunkReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.buf.is_empty() {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "need more bytes"));
        }
        let n = out.len().min(self.buf.len());
        for slot in &mut out[..n] {
            if let Some(b) = self.buf.pop_front() {
                *slot = b;
            }
        }
        Ok(n)
    }
}

/// Stateful per-connection decompressor preserving dictionary state across frames.
pub struct TransportDecompressor {
    max_frame_bytes: usize,
    inner: DecompressorInner,
}

enum DecompressorInner {
    None,
    #[cfg(feature = "zlib")]
    Zlib {
        inflater: Decompress,
        pending_in: Vec<u8>,
    },
    #[cfg(feature = "zstd")]
    Zstd {
        decoder: Option<Box<StreamingDecoder<ChunkReader, FrameDecoder>>>,
        staged: Vec<u8>,
    },
}

impl TransportDecompressor {
    /// Construct a fresh decompressor for a new WebSocket connection.
    #[must_use]
    pub fn new(mode: TransportCompression, max_frame_bytes: usize) -> Self {
        let inner = match mode {
            TransportCompression::None => DecompressorInner::None,
            #[cfg(feature = "zlib")]
            TransportCompression::ZlibStream => DecompressorInner::Zlib {
                inflater: Decompress::new(true),
                pending_in: Vec::new(),
            },
            #[cfg(feature = "zstd")]
            TransportCompression::ZstdStream => DecompressorInner::Zstd {
                decoder: None,
                staged: Vec::new(),
            },
        };
        Self {
            max_frame_bytes,
            inner,
        }
    }

    /// Reset dictionary state upon WebSocket reconnect.
    pub fn reset(&mut self) {
        match &mut self.inner {
            DecompressorInner::None => {}
            #[cfg(feature = "zlib")]
            DecompressorInner::Zlib {
                inflater,
                pending_in,
            } => {
                inflater.reset(true);
                pending_in.clear();
            }
            #[cfg(feature = "zstd")]
            DecompressorInner::Zstd { decoder, staged } => {
                *decoder = None;
                staged.clear();
            }
        }
    }

    /// Feed a binary WebSocket frame chunk and return `Ok(Some(json_text))` once a complete
    /// Discord payload has been assembled and inflated.
    pub fn feed_binary(&mut self, chunk: &[u8]) -> Result<Option<String>, CompressionError> {
        match &mut self.inner {
            DecompressorInner::None => {
                if chunk.len() > self.max_frame_bytes {
                    return Err(CompressionError::FrameTooLarge(self.max_frame_bytes));
                }
                String::from_utf8(chunk.to_vec())
                    .map(Some)
                    .map_err(|_| CompressionError::InvalidUtf8)
            }
            #[cfg(feature = "zlib")]
            DecompressorInner::Zlib {
                inflater,
                pending_in,
            } => {
                pending_in.extend_from_slice(chunk);
                if pending_in.len() < 4 || pending_in[pending_in.len() - 4..] != ZLIB_SUFFIX {
                    if pending_in.len() > self.max_frame_bytes {
                        pending_in.clear();
                        return Err(CompressionError::FrameTooLarge(self.max_frame_bytes));
                    }
                    return Ok(None);
                }
                let mut out = Vec::with_capacity(pending_in.len().saturating_mul(2));
                let mut cursor = 0_usize;
                let mut scratch = [0_u8; 8_192];
                while cursor < pending_in.len() {
                    let before_in = inflater.total_in();
                    let before_out = inflater.total_out();
                    let status = inflater
                        .decompress(&pending_in[cursor..], &mut scratch, FlushDecompress::Sync)
                        .map_err(|e| CompressionError::Decode(e.to_string()))?;
                    let consumed = usize::try_from(inflater.total_in() - before_in).unwrap_or(0);
                    let produced = usize::try_from(inflater.total_out() - before_out).unwrap_or(0);
                    cursor = cursor.saturating_add(consumed);
                    if produced > 0 {
                        if out.len().saturating_add(produced) > self.max_frame_bytes {
                            pending_in.clear();
                            return Err(CompressionError::FrameTooLarge(self.max_frame_bytes));
                        }
                        out.extend_from_slice(&scratch[..produced]);
                    }
                    if matches!(status, Status::StreamEnd) || (consumed == 0 && produced == 0) {
                        break;
                    }
                }
                pending_in.clear();
                String::from_utf8(out)
                    .map(Some)
                    .map_err(|_| CompressionError::InvalidUtf8)
            }
            #[cfg(feature = "zstd")]
            DecompressorInner::Zstd { decoder, staged } => {
                if let Some(dec) = decoder.as_mut() {
                    dec.get_mut().buf.extend(chunk);
                } else {
                    staged.extend_from_slice(chunk);
                    let mut reader = ChunkReader::default();
                    reader.buf.extend(staged.iter().copied());
                    match StreamingDecoder::new(reader) {
                        Ok(dec) => {
                            staged.clear();
                            *decoder = Some(Box::new(dec));
                        }
                        Err(err) => {
                            if staged.len() > self.max_frame_bytes {
                                staged.clear();
                                return Err(CompressionError::FrameTooLarge(self.max_frame_bytes));
                            }
                            return Err(CompressionError::Decode(err.to_string()));
                        }
                    }
                }

                let mut out = Vec::new();
                let mut scratch = [0_u8; 8_192];
                if let Some(dec) = decoder.as_mut() {
                    loop {
                        match dec.read(&mut scratch) {
                            Ok(0) => break,
                            Ok(n) => {
                                if out.len().saturating_add(n) > self.max_frame_bytes {
                                    return Err(CompressionError::FrameTooLarge(
                                        self.max_frame_bytes,
                                    ));
                                }
                                out.extend_from_slice(&scratch[..n]);
                            }
                            Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                            Err(err) => return Err(CompressionError::Decode(err.to_string())),
                        }
                    }
                }
                if out.is_empty() {
                    Ok(None)
                } else {
                    String::from_utf8(out)
                        .map(Some)
                        .map_err(|_| CompressionError::InvalidUtf8)
                }
            }
        }
    }
}

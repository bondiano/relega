//! PCM16 audio frames, resampling, WAV RIFF encoding/decoding, base64 helpers,
//! and pluggable [`AudioCodec`] implementations (`Pcm16Codec` and pure-Rust `OpusCodec`).

#[cfg(feature = "opus")]
use opus_pure::{Application, MAX_PACKET_BYTES, OpusDecoder, OpusEncoder};

use crate::VoiceError;

/// Audio stream geometry (sample rate in Hz and channel count).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AudioFormat {
    /// Sample rate in Hz (for example `48_000`, `24_000`, `16_000`).
    pub sample_rate: u32,
    /// Number of interleaved channels (`1` mono, `2` stereo).
    pub channels: u8,
}

impl AudioFormat {
    /// Discord Voice native format (`48 kHz`, stereo).
    pub const DISCORD_48K_STEREO: Self = Self {
        sample_rate: 48_000,
        channels: 2,
    };
    /// Standard WebRTC Opus mono voice format (`48 kHz`, mono).
    pub const WEBRTC_48K_MONO: Self = Self {
        sample_rate: 48_000,
        channels: 1,
    };
    /// `OpenAI` Realtime API & `OpenAI` TTS PCM16 format (`24 kHz`, mono).
    pub const OPENAI_24K_MONO: Self = Self {
        sample_rate: 24_000,
        channels: 1,
    };
    /// Gemini Live input & Deepgram/Whisper optimal speech format (`16 kHz`, mono).
    pub const SPEECH_16K_MONO: Self = Self {
        sample_rate: 16_000,
        channels: 1,
    };

    /// Number of samples per channel in one 20ms audio frame.
    #[must_use]
    pub const fn frame_samples_20ms(self) -> usize {
        (self.sample_rate as usize) / 50
    }
}

/// One interleaved signed 16-bit PCM audio frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioFrame {
    /// Interleaved signed 16-bit little-endian samples (`samples_per_channel * channels`).
    pub samples: Vec<i16>,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Channel count (`1` = mono, `2` = stereo).
    pub channels: u8,
    /// Monotonic frame timestamp in milliseconds.
    pub timestamp_ms: u64,
}

impl AudioFrame {
    /// Construct a validated PCM16 frame.
    pub fn new(
        samples: Vec<i16>,
        sample_rate: u32,
        channels: u8,
        timestamp_ms: u64,
    ) -> Result<Self, VoiceError> {
        if sample_rate == 0 {
            return Err(VoiceError::InvalidAudio(String::from(
                "sample_rate must be non-zero",
            )));
        }
        if channels == 0 || channels > 2 {
            return Err(VoiceError::InvalidAudio(format!(
                "unsupported channel count: {channels} (expected 1 or 2)"
            )));
        }
        if !samples.len().is_multiple_of(usize::from(channels)) {
            return Err(VoiceError::InvalidAudio(format!(
                "sample count {} is not divisible by channels {channels}",
                samples.len()
            )));
        }
        Ok(Self {
            samples,
            sample_rate,
            channels,
            timestamp_ms,
        })
    }

    /// Generate a silent 20ms frame in `format` at `timestamp_ms`.
    #[must_use]
    pub fn silence_20ms(format: AudioFormat, timestamp_ms: u64) -> Self {
        let count = format.frame_samples_20ms() * usize::from(format.channels.max(1));
        Self {
            samples: vec![0_i16; count],
            sample_rate: format.sample_rate,
            channels: format.channels.max(1),
            timestamp_ms,
        }
    }

    /// Format descriptor of this frame.
    #[must_use]
    pub const fn format(&self) -> AudioFormat {
        AudioFormat {
            sample_rate: self.sample_rate,
            channels: self.channels,
        }
    }

    /// Number of samples per channel.
    #[must_use]
    pub fn samples_per_channel(&self) -> usize {
        self.samples.len() / usize::from(self.channels.max(1))
    }

    /// Duration of this frame in milliseconds.
    #[must_use]
    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            return 0;
        }
        let per_ch = self.samples_per_channel() as u64;
        per_ch.saturating_mul(1_000) / u64::from(self.sample_rate)
    }

    /// Serialize interleaved samples as little-endian PCM16 bytes.
    #[must_use]
    pub fn to_le_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.samples.len() * 2);
        for &s in &self.samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    /// Decode little-endian PCM16 bytes into an [`AudioFrame`].
    pub fn from_le_bytes(
        bytes: &[u8],
        format: AudioFormat,
        timestamp_ms: u64,
    ) -> Result<Self, VoiceError> {
        let (chunks, rem) = bytes.as_chunks::<2>();
        if !rem.is_empty() {
            return Err(VoiceError::InvalidAudio(format!(
                "PCM16 byte length {} must be even",
                bytes.len()
            )));
        }
        let samples: Vec<i16> = chunks.iter().map(|&c| i16::from_le_bytes(c)).collect();
        Self::new(samples, format.sample_rate, format.channels, timestamp_ms)
    }

    /// Downmix stereo to mono (or return a clone if already mono).
    #[must_use]
    pub fn to_mono(&self) -> Self {
        if self.channels == 1 {
            return self.clone();
        }
        let (pairs, _) = self.samples.as_chunks::<2>();
        let mono = pairs.iter().map(|&[l, r]| l.midpoint(r)).collect();
        Self {
            samples: mono,
            sample_rate: self.sample_rate,
            channels: 1,
            timestamp_ms: self.timestamp_ms,
        }
    }

    /// Upmix mono to interleaved stereo (or return a clone if already stereo).
    #[must_use]
    pub fn to_stereo(&self) -> Self {
        if self.channels == 2 {
            return self.clone();
        }
        let mut stereo = Vec::with_capacity(self.samples.len() * 2);
        for &s in &self.samples {
            stereo.push(s);
            stereo.push(s);
        }
        Self {
            samples: stereo,
            sample_rate: self.sample_rate,
            channels: 2,
            timestamp_ms: self.timestamp_ms,
        }
    }

    /// Convert both channel count and sample rate to `target` using linear interpolation.
    pub fn convert(&self, target: AudioFormat) -> Result<Self, VoiceError> {
        if target.sample_rate == 0 || target.channels == 0 || target.channels > 2 {
            return Err(VoiceError::InvalidAudio(format!(
                "invalid target format: {target:?}"
            )));
        }
        let ch_matched = match target.channels {
            1 => self.to_mono(),
            2 => self.to_stereo(),
            _ => unreachable!(),
        };
        if ch_matched.sample_rate == target.sample_rate {
            return Ok(ch_matched);
        }
        let ch = usize::from(ch_matched.channels);
        let src_frames = ch_matched.samples_per_channel();
        if src_frames == 0 {
            return Ok(Self {
                samples: Vec::new(),
                sample_rate: target.sample_rate,
                channels: target.channels,
                timestamp_ms: self.timestamp_ms,
            });
        }
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "audio frame lengths fit well within exact f64 range (< 2^53) and target length is non-negative"
        )]
        let dst_frames = ((src_frames as f64) * f64::from(target.sample_rate)
            / f64::from(ch_matched.sample_rate))
        .round()
        .max(1.0) as usize;
        let ratio = f64::from(ch_matched.sample_rate) / f64::from(target.sample_rate);
        let mut out = Vec::with_capacity(dst_frames * ch);
        for dst_i in 0..dst_frames {
            #[expect(
                clippy::cast_precision_loss,
                reason = "frame index interpolation over small PCM buffers"
            )]
            let src_pos = (dst_i as f64) * ratio;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "src_pos >= 0.0 and clamped to src_frames - 1"
            )]
            let i0 = (src_pos.floor() as usize).min(src_frames - 1);
            let i1 = (i0 + 1).min(src_frames - 1);
            #[expect(
                clippy::cast_precision_loss,
                reason = "fractional interpolation weight in [0.0, 1.0]"
            )]
            let frac = (src_pos - (i0 as f64)).clamp(0.0, 1.0);
            for c in 0..ch {
                let s0 = f64::from(ch_matched.samples[i0 * ch + c]);
                let s1 = f64::from(ch_matched.samples[i1 * ch + c]);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "clamped strictly to [i16::MIN, i16::MAX]"
                )]
                let interp = (s0 + (s1 - s0) * frac)
                    .round()
                    .clamp(f64::from(i16::MIN), f64::from(i16::MAX))
                    as i16;
                out.push(interp);
            }
        }
        Ok(Self {
            samples: out,
            sample_rate: target.sample_rate,
            channels: target.channels,
            timestamp_ms: self.timestamp_ms,
        })
    }

    /// Root-mean-square (RMS) normalized energy in `[0.0, 1.0]`.
    #[must_use]
    pub fn rms_energy(&self) -> f32 {
        if self.samples.is_empty() {
            return 0.0;
        }
        let sum_sq: f64 = self
            .samples
            .iter()
            .map(|&s| {
                let n = f64::from(s) / 32_768.0;
                n * n
            })
            .sum();
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "RMS amplitude in [0.0, 1.0] fits cleanly in f32"
        )]
        let rms = (sum_sq / (self.samples.len() as f64)).sqrt() as f32;
        rms
    }

    /// Zero-crossing rate in `[0.0, 1.0]` computed on mono-downmixed samples.
    #[must_use]
    pub fn zero_crossing_rate(&self) -> f32 {
        let mono = if self.channels == 1 {
            self.samples.as_slice()
        } else {
            return self.to_mono().zero_crossing_rate();
        };
        if mono.len() < 2 {
            return 0.0;
        }
        let crossings = mono
            .windows(2)
            .filter(|w| (w[0] >= 0 && w[1] < 0) || (w[0] < 0 && w[1] >= 0))
            .count();
        #[expect(
            clippy::cast_precision_loss,
            reason = "ratio of crossings to sample pairs fits in f32"
        )]
        let rate = (crossings as f32) / ((mono.len() - 1) as f32);
        rate
    }

    /// Split a long PCM buffer into fixed-size 20ms frames advancing `timestamp_ms`.
    #[must_use]
    pub fn chunk_20ms(&self) -> Vec<Self> {
        let chunk_len = self.format().frame_samples_20ms() * usize::from(self.channels.max(1));
        if chunk_len == 0 || self.samples.is_empty() {
            return Vec::new();
        }
        self.samples
            .chunks(chunk_len)
            .enumerate()
            .map(|(idx, slice)| {
                let mut padded = slice.to_vec();
                if padded.len() < chunk_len {
                    padded.resize(chunk_len, 0);
                }
                Self {
                    samples: padded,
                    sample_rate: self.sample_rate,
                    channels: self.channels,
                    timestamp_ms: self.timestamp_ms.saturating_add((idx as u64) * 20),
                }
            })
            .collect()
    }
}

/// Encode one or more [`AudioFrame`]s (converted to `format`) into a standard RIFF PCM16 WAV buffer.
pub fn encode_wav_pcm16(frames: &[AudioFrame], format: AudioFormat) -> Result<Vec<u8>, VoiceError> {
    let mut pcm_bytes = Vec::new();
    for frame in frames {
        let converted = frame.convert(format)?;
        pcm_bytes.extend_from_slice(&converted.to_le_bytes());
    }
    let data_len = u32::try_from(pcm_bytes.len())
        .map_err(|_| VoiceError::InvalidAudio(String::from("WAV payload exceeds 4 GiB")))?;
    let channels = u16::from(format.channels);
    let bits_per_sample: u16 = 16;
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = format.sample_rate.saturating_mul(u32::from(block_align));
    let riff_size = 36_u32.saturating_add(data_len);

    let mut wav = Vec::with_capacity(44 + pcm_bytes.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes()); // PCM fmt chunk size
    wav.extend_from_slice(&1_u16.to_le_bytes()); // PCM format = 1
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&format.sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits_per_sample.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&pcm_bytes);
    Ok(wav)
}

/// Decode a standard uncompressed PCM16 RIFF WAV buffer into an [`AudioFrame`].
pub fn decode_wav_pcm16(wav: &[u8]) -> Result<AudioFrame, VoiceError> {
    if wav.len() < 44 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err(VoiceError::InvalidAudio(String::from(
            "not a RIFF/WAVE audio file",
        )));
    }
    let mut offset = 12_usize;
    let mut sample_rate = 0_u32;
    let mut channels = 0_u8;
    let mut data_slice: Option<&[u8]> = None;

    while offset + 8 <= wav.len() {
        let id = &wav[offset..offset + 4];
        let size = u32::from_le_bytes([
            wav[offset + 4],
            wav[offset + 5],
            wav[offset + 6],
            wav[offset + 7],
        ]) as usize;
        offset += 8;
        if offset + size > wav.len() {
            return Err(VoiceError::InvalidAudio(String::from(
                "truncated WAV chunk",
            )));
        }
        let body = &wav[offset..offset + size];
        if id == b"fmt " {
            if body.len() < 16 {
                return Err(VoiceError::InvalidAudio(String::from(
                    "WAV fmt chunk shorter than 16 bytes",
                )));
            }
            let audio_fmt = u16::from_le_bytes([body[0], body[1]]);
            let ch = u16::from_le_bytes([body[2], body[3]]);
            let sr = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            let bps = u16::from_le_bytes([body[14], body[15]]);
            if audio_fmt != 1 || bps != 16 {
                return Err(VoiceError::InvalidAudio(format!(
                    "expected PCM16 WAV, got format={audio_fmt} bits={bps}"
                )));
            }
            sample_rate = sr;
            channels = u8::try_from(ch).unwrap_or(0);
        } else if id == b"data" {
            data_slice = Some(body);
        }
        offset += size + (size & 1);
    }

    let data = data_slice
        .ok_or_else(|| VoiceError::InvalidAudio(String::from("WAV missing data chunk")))?;
    AudioFrame::from_le_bytes(
        data,
        AudioFormat {
            sample_rate,
            channels,
        },
        0,
    )
}

/// Pluggable audio codec converting between [`AudioFrame`] (PCM16) and wire packets.
pub trait AudioCodec: Send {
    /// Encode one PCM16 audio frame into wire packet bytes.
    fn encode(&mut self, frame: &AudioFrame) -> Result<Vec<u8>, VoiceError>;

    /// Decode one wire packet into a PCM16 [`AudioFrame`].
    fn decode(
        &mut self,
        packet: &[u8],
        format: AudioFormat,
        timestamp_ms: u64,
    ) -> Result<AudioFrame, VoiceError>;
}

/// Pass-through little-endian PCM16 codec (always available, zero compression overhead).
#[derive(Clone, Copy, Debug, Default)]
pub struct Pcm16Codec;

impl AudioCodec for Pcm16Codec {
    fn encode(&mut self, frame: &AudioFrame) -> Result<Vec<u8>, VoiceError> {
        Ok(frame.to_le_bytes())
    }

    fn decode(
        &mut self,
        packet: &[u8],
        format: AudioFormat,
        timestamp_ms: u64,
    ) -> Result<AudioFrame, VoiceError> {
        AudioFrame::from_le_bytes(packet, format, timestamp_ms)
    }
}

/// Pure-Rust RFC 6716 Opus audio codec (`feature = "opus"`, zero C/FFI via `opus-pure`).
#[cfg(feature = "opus")]
pub struct OpusCodec {
    format: AudioFormat,
    encoder: OpusEncoder,
    decoder: OpusDecoder,
}

#[cfg(feature = "opus")]
impl OpusCodec {
    /// Construct a new pure-Rust Opus encoder/decoder pair tuned for `VoIP` voice at `format`.
    pub fn new(format: AudioFormat) -> Result<Self, VoiceError> {
        let sr = i32::try_from(format.sample_rate).map_err(|_| {
            VoiceError::InvalidAudio(format!("sample rate out of range: {}", format.sample_rate))
        })?;
        let ch = usize::from(format.channels);
        let encoder = OpusEncoder::new(sr, ch, Application::Voip)
            .map_err(|e| VoiceError::Codec(e.to_string()))?;
        let decoder = OpusDecoder::new(sr, ch).map_err(|e| VoiceError::Codec(e.to_string()))?;
        Ok(Self {
            format,
            encoder,
            decoder,
        })
    }

    /// Construct a Discord-ready 48 kHz stereo Opus codec.
    pub fn discord_stereo() -> Result<Self, VoiceError> {
        Self::new(AudioFormat::DISCORD_48K_STEREO)
    }

    /// Construct a WebRTC-ready 48 kHz mono Opus codec.
    pub fn webrtc_mono() -> Result<Self, VoiceError> {
        Self::new(AudioFormat::WEBRTC_48K_MONO)
    }

    /// Configure target encoder bitrate in bits per second (for example `64_000`).
    pub const fn set_bitrate_bps(&mut self, bitrate_bps: i32) {
        self.encoder.bitrate_bps = bitrate_bps;
    }
}

#[cfg(feature = "opus")]
impl AudioCodec for OpusCodec {
    fn encode(&mut self, frame: &AudioFrame) -> Result<Vec<u8>, VoiceError> {
        let matched = frame.convert(self.format)?;
        let frame_size = matched.samples_per_channel();
        let mut out = vec![0_u8; MAX_PACKET_BYTES];
        let written = self
            .encoder
            .encode_s16(&matched.samples, frame_size, &mut out)
            .map_err(|e| VoiceError::Codec(e.to_string()))?;
        out.truncate(written);
        Ok(out)
    }

    fn decode(
        &mut self,
        packet: &[u8],
        format: AudioFormat,
        timestamp_ms: u64,
    ) -> Result<AudioFrame, VoiceError> {
        let max_samples = self.format.frame_samples_20ms().max(960) * 6;
        let ch = usize::from(self.format.channels);
        let mut pcm = vec![0_i16; max_samples * ch];
        let decoded_per_ch = self
            .decoder
            .decode_s16(packet, max_samples, &mut pcm)
            .map_err(|e| VoiceError::Codec(e.to_string()))?;
        pcm.truncate(decoded_per_ch * ch);
        let raw = AudioFrame::new(
            pcm,
            self.format.sample_rate,
            self.format.channels,
            timestamp_ms,
        )?;
        raw.convert(format)
    }
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encode raw bytes as standard RFC 4648 base64 (used by `OpenAI` Realtime & Gemini Live PCM chunks).
#[must_use]
pub fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, rem) = input.as_chunks::<3>();
    for &[a, b, c] in chunks {
        let n = (u32::from(a) << 16) | (u32::from(b) << 8) | u32::from(c);
        out.push(char::from(B64_TABLE[((n >> 18) & 0x3F) as usize]));
        out.push(char::from(B64_TABLE[((n >> 12) & 0x3F) as usize]));
        out.push(char::from(B64_TABLE[((n >> 6) & 0x3F) as usize]));
        out.push(char::from(B64_TABLE[(n & 0x3F) as usize]));
    }
    if let [a] = rem {
        let n = u32::from(*a) << 16;
        out.push(char::from(B64_TABLE[((n >> 18) & 0x3F) as usize]));
        out.push(char::from(B64_TABLE[((n >> 12) & 0x3F) as usize]));
        out.push('=');
        out.push('=');
    } else if let [a, b] = rem {
        let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
        out.push(char::from(B64_TABLE[((n >> 18) & 0x3F) as usize]));
        out.push(char::from(B64_TABLE[((n >> 12) & 0x3F) as usize]));
        out.push(char::from(B64_TABLE[((n >> 6) & 0x3F) as usize]));
        out.push('=');
    }
    out
}

/// Decode standard RFC 4648 base64 (ignoring ASCII whitespace).
pub fn decode_base64(input: &str) -> Result<Vec<u8>, VoiceError> {
    let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !cleaned.len().is_multiple_of(4) {
        return Err(VoiceError::Serialization(String::from(
            "invalid base64 length",
        )));
    }
    let mut out = Vec::with_capacity((cleaned.len() / 4) * 3);
    let (quads, _) = cleaned.as_chunks::<4>();
    for &[a, b, c, d] in quads {
        let va = b64_val(a)?;
        let vb = b64_val(b)?;
        out.push((va << 2) | (vb >> 4));
        if c != b'=' {
            let vc = b64_val(c)?;
            out.push((vb << 4) | (vc >> 2));
            if d != b'=' {
                let vd = b64_val(d)?;
                out.push((vc << 6) | vd);
            }
        }
    }
    Ok(out)
}

fn b64_val(b: u8) -> Result<u8, VoiceError> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        other => Err(VoiceError::Serialization(format!(
            "invalid base64 byte: {other}"
        ))),
    }
}

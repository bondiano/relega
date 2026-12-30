//! Energy + zero-crossing-rate Voice Activity Detection (VAD) and instant
//! [`BargeInController`] playback interruption.

use std::mem;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::sync::Notify;

use crate::audio::AudioFrame;

/// Configuration for [`VoiceActivityDetector`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VadConfig {
    /// Minimum normalized RMS energy in `[0.0, 1.0]` treated as speech.
    pub energy_threshold: f32,
    /// Maximum zero-crossing rate allowed for voiced speech (filters high-frequency hiss).
    pub max_zero_crossing_rate: f32,
    /// Consecutive speech frames required to confirm utterance onset (`SpeechStart`).
    pub min_speech_frames: usize,
    /// Consecutive silence frames required to close an active utterance (`SpeechEnd`).
    pub silence_hangover_frames: usize,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            energy_threshold: 0.02,
            max_zero_crossing_rate: 0.45,
            min_speech_frames: 2,
            silence_hangover_frames: 15,
        }
    }
}

/// Output transition emitted by [`VoiceActivityDetector::push_frame`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VadEvent {
    /// No active utterance detected.
    Silence,
    /// Confirmed user speech onset (trigger [`BargeInController::trigger_barge_in`] here).
    SpeechStart,
    /// Speech utterance is continuing.
    SpeechActive,
    /// Utterance completed after hangover silence; carries buffered PCM frames for STT.
    SpeechEnd {
        /// Complete captured utterance audio frames.
        frames: Vec<AudioFrame>,
    },
}

/// Stateful pure-Rust Voice Activity Detector using RMS energy + zero-crossing rate.
#[derive(Clone, Debug)]
pub struct VoiceActivityDetector {
    config: VadConfig,
    in_speech: bool,
    onset_buffer: Vec<AudioFrame>,
    utterance_frames: Vec<AudioFrame>,
    silence_run: usize,
}

impl VoiceActivityDetector {
    /// Create a detector with `config`.
    #[must_use]
    pub const fn new(config: VadConfig) -> Self {
        Self {
            config,
            in_speech: false,
            onset_buffer: Vec::new(),
            utterance_frames: Vec::new(),
            silence_run: 0,
        }
    }

    /// Return `true` if a speech utterance is currently open.
    #[must_use]
    pub const fn is_speaking(&self) -> bool {
        self.in_speech
    }

    /// Reset internal speech and silence buffers.
    pub fn reset(&mut self) {
        self.in_speech = false;
        self.onset_buffer.clear();
        self.utterance_frames.clear();
        self.silence_run = 0;
    }

    /// Flush any currently open utterance immediately (for example on stream EOF).
    pub fn flush(&mut self) -> Option<Vec<AudioFrame>> {
        if !self.in_speech || self.utterance_frames.is_empty() {
            self.reset();
            return None;
        }
        let frames = mem::take(&mut self.utterance_frames);
        self.reset();
        Some(frames)
    }

    /// Feed one incoming PCM16 frame and return the resulting [`VadEvent`].
    pub fn push_frame(&mut self, frame: AudioFrame) -> VadEvent {
        let rms = frame.rms_energy();
        let zcr = frame.zero_crossing_rate();
        let is_voice =
            rms >= self.config.energy_threshold && zcr <= self.config.max_zero_crossing_rate;

        if !self.in_speech {
            if is_voice {
                self.onset_buffer.push(frame);
                if self.onset_buffer.len() >= self.config.min_speech_frames.max(1) {
                    self.in_speech = true;
                    self.silence_run = 0;
                    self.utterance_frames.append(&mut self.onset_buffer);
                    return VadEvent::SpeechStart;
                }
            } else {
                self.onset_buffer.clear();
            }
            return VadEvent::Silence;
        }

        // Currently in active speech.
        self.utterance_frames.push(frame);
        if is_voice {
            self.silence_run = 0;
            VadEvent::SpeechActive
        } else {
            self.silence_run += 1;
            if self.silence_run >= self.config.silence_hangover_frames.max(1) {
                let frames = mem::take(&mut self.utterance_frames);
                self.in_speech = false;
                self.silence_run = 0;
                self.onset_buffer.clear();
                VadEvent::SpeechEnd { frames }
            } else {
                VadEvent::SpeechActive
            }
        }
    }
}

/// Shared playback cancellation coordinator enabling instant barge-in when the user speaks.
#[derive(Clone, Debug, Default)]
pub struct BargeInController {
    inner: Arc<BargeInInner>,
}

#[derive(Debug, Default)]
struct BargeInInner {
    generation: AtomicU64,
    playing: AtomicBool,
    notify: Notify,
}

/// RAII handle representing one active assistant playback turn.
#[derive(Debug)]
pub struct PlaybackGuard {
    controller: BargeInController,
    generation: u64,
}

impl PlaybackGuard {
    /// Generation identifier of this playback turn.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Return `true` if the user barged in or a newer playback superseded this turn.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.controller.is_cancelled(self.generation)
    }
}

impl Drop for PlaybackGuard {
    fn drop(&mut self) {
        if self.controller.inner.generation.load(Ordering::Acquire) == self.generation {
            self.controller
                .inner
                .playing
                .store(false, Ordering::Release);
        }
    }
}

impl BargeInController {
    /// Create a fresh controller with no active playback.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Start a new assistant audio playback turn, cancelling any prior playback.
    #[must_use]
    pub fn begin_playback(&self) -> PlaybackGuard {
        let generation = self.inner.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.inner.playing.store(true, Ordering::Release);
        self.inner.notify.notify_waiters();
        PlaybackGuard {
            controller: self.clone(),
            generation,
        }
    }

    /// Return `true` if an assistant audio playback turn is currently active.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.inner.playing.load(Ordering::Acquire)
    }

    /// Trigger barge-in cancellation immediately; returns `true` if an active playback was interrupted.
    pub fn trigger_barge_in(&self) -> bool {
        let was_playing = self.inner.playing.swap(false, Ordering::AcqRel);
        let _ = self.inner.generation.fetch_add(1, Ordering::AcqRel);
        self.inner.notify.notify_waiters();
        was_playing
    }

    /// Check whether `generation` has been cancelled by barge-in or superseded.
    #[must_use]
    pub fn is_cancelled(&self, generation: u64) -> bool {
        self.inner.generation.load(Ordering::Acquire) != generation
            || !self.inner.playing.load(Ordering::Acquire)
    }

    /// Await cancellation of `generation`.
    pub async fn wait_cancelled(&self, generation: u64) {
        while !self.is_cancelled(generation) {
            self.inner.notify.notified().await;
        }
    }
}

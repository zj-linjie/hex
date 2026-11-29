//! The voice assistant's tones: its start, its epoch-checked stop, and the
//! source that stops producing samples the moment another capture starts.

use super::*;
use std::sync::atomic::AtomicU64;

/// A warm microphone plays a retractable press; a cold one only prepares
/// the output until the microphone confirms an intentional recording.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn assistant_start(release_while_idle: bool) {
    if release_while_idle {
        prepare();
    } else {
        play_provisional_start();
    }
}

/// Assistant release uses the same sound without changing a dictation job's
/// stop timestamp, which governs its independently arriving completion tone.
pub fn assistant_stop_current(epoch: u64) -> bool {
    CAPTURE_EPOCH.load(Ordering::Acquire) == epoch
}

pub(super) fn assistant_stop_tone(epoch: u64) -> Option<Tone> {
    assistant_stop_current(epoch).then_some(Tone::DictationStop)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn play_assistant_stop(epoch: u64, start_owed: bool) {
    if assistant_stop_current(epoch) {
        assistant_stop_to(DICTATION_PLAYER.get(), sounds_enabled(), epoch, start_owed);
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn assistant_stop_to(
    player: Option<&SyncSender<Request>>,
    enabled: bool,
    epoch: u64,
    start_owed: bool,
) {
    if enabled {
        enqueue(
            player,
            if start_owed {
                Request::AssistantStartStop(epoch)
            } else {
                Request::AssistantStop(epoch)
            },
        );
    }
}

/// A delayed assistant cue stops producing samples as soon as another capture
/// starts, including after the mixer has accepted it.
pub(super) struct EpochSource<S> {
    pub(super) inner: S,
    pub(super) epoch: u64,
}

impl<S: Source> Iterator for EpochSource<S> {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<Self::Item> {
        if assistant_stop_current(self.epoch) {
            self.inner.next()
        } else {
            None
        }
    }
}

impl<S: Source> Source for EpochSource<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.inner.current_span_len()
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
}

pub(super) fn cue_allowed_after_open(enabled: bool, still_current: impl FnOnce() -> bool) -> bool {
    enabled && still_current()
}

/// Bumped at each capture start, so a delayed assistant cue knows whether it
/// still belongs to the current one.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
static CAPTURE_EPOCH: AtomicU64 = AtomicU64::new(0);

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn capture_started() -> u64 {
    CAPTURE_EPOCH.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
}

/// The start cue chained before the stop cue, at the start sound's format.
pub(super) fn ordered_cues(start: SamplesBuffer, stop: SamplesBuffer) -> Result<SamplesBuffer> {
    let channels = start.channels();
    let rate = start.sample_rate();
    if channels != stop.channels() || rate != stop.sample_rate() {
        return Err(eyre!("feedback start and stop formats differ"));
    }
    Ok(SamplesBuffer::new(
        channels,
        rate,
        start.chain(stop).collect::<Vec<_>>(),
    ))
}

impl FeedbackOutput<MixerDeviceSink> {
    pub(super) fn play_feedback(
        &mut self,
        sounds: &Sounds,
        request: Option<Request>,
        tone: Tone,
        percent: u8,
        assistant_stop_epoch: Option<u64>,
    ) {
        let sound = if matches!(request, Some(Request::AssistantStartStop(_))) {
            Some(sounds.set(sound_set()).start_stop.clone())
        } else {
            sounds.get(sound_set(), tone).cloned()
        };
        if let Some(sound) = sound {
            let sound = sound.amplify(f32::from(percent) / 100.0);
            if let Some(epoch) = assistant_stop_epoch {
                self.play_if(
                    EpochSource {
                        inner: sound,
                        epoch,
                    },
                    tone,
                    || assistant_stop_current(epoch),
                );
            } else {
                self.play(sound, tone);
            }
        }
    }

    /// Plays a sound that may have gone stale while the output opened, gating
    /// it on `still_current` after the open. Returns whether it reached the
    /// mixer.
    pub(super) fn play_if(
        &mut self,
        sound: impl Source + Send + 'static,
        tone: impl std::fmt::Debug,
        still_current: impl FnOnce() -> bool,
    ) -> bool {
        self.prepare(Instant::now());
        // Opening may have been slow; recheck the latest preference before
        // retaining the output or playing the queued sound.
        let Some(level) = feedback_volume() else {
            self.release_when_idle(false, Instant::now());
            return false;
        };
        if !cue_allowed_after_open(true, still_current) {
            return false;
        }
        self.add(sound.amplify(level), tone)
    }
}

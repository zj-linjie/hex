//! Labs › Learn from corrections: after a dictation is pasted, one watch
//! reads that field back while the person fixes it, and
//! [`learned_terms`](crate::dictation::correction_terms::learned_terms)
//! decides which words the fix taught.
//!
//! This module owns when the watch reads, when it stops, and how what it
//! learns reaches the local review queue. It never logs a field's text or a learned
//! term: its one event says how many terms were learned. Nothing leaves the
//! Mac.

/// How often the watched field is read.
#[cfg(target_os = "macos")]
const POLL: std::time::Duration = std::time::Duration::from_millis(100);
/// How long the app may take to show a paste Hex already posted: ⌘V is
/// handled after Hex's paste returns, so the first read is retried this long.
#[cfg(target_os = "macos")]
const LANDING: std::time::Duration = std::time::Duration::from_secs(1);
/// How long one watch follows its field. A correction usually lands within
/// seconds; five minutes keeps a forgotten field from being watched longer.
#[cfg(target_os = "macos")]
const WATCH: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Why a tick ended the watch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stop {
    /// Labs › Learn from corrections turned off: learn nothing.
    Off,
    /// A newer paste started, so only text read before it is compared.
    Superseded,
    /// The five minutes passed; the last text read is compared.
    Timeout,
    /// The focused window or field changed.
    Focus,
    /// The field is gone or blank.
    Empty,
}

impl Stop {
    /// Whether the field's final text still teaches its correction. Only the
    /// lab turning off discards it.
    fn learns(self) -> bool {
        !matches!(self, Self::Off)
    }
}

/// Why a tick ends the watch before its field is read, checked in this
/// order: the lab (off learns nothing, so it wins every later reason), a
/// newer paste, then the deadline.
fn ending(current: bool, gate: bool, expired: bool) -> Option<Stop> {
    if !gate {
        return Some(Stop::Off);
    }
    if !current {
        return Some(Stop::Superseded);
    }
    expired.then_some(Stop::Timeout)
}

/// What one read of the watched field means. A paste generation that moved
/// during the read discards it: the field may already hold that paste's text,
/// so a superseded watch learns only from readings taken before the newer
/// paste. `None` or a blank field ends the watch.
fn reading(current: bool, text: Option<String>) -> Result<String, Stop> {
    if !current {
        return Err(Stop::Superseded);
    }
    match text {
        Some(text) if !text.trim().is_empty() => Ok(text),
        _ => Err(Stop::Empty),
    }
}

/// Whether a finished output leaves a field to watch: it pasted into one
/// (`pasted`), never copied instead, and never sent it away.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn watches(pasted: bool, copied: bool, sent: bool) -> bool {
    pasted && !copied && !sent
}

/// Capture focus at paste time, but do not read the field until the same
/// delivery supplies its History ID. Failed or disabled History drops this.
#[cfg(target_os = "macos")]
pub(crate) struct Watch {
    focus: crate::accessibility::PasteFocus,
    inserted: String,
    generation: u64,
    epoch: u64,
}

#[cfg(target_os = "macos")]
pub(crate) fn capture(
    inserted: String,
    target: crate::parakeet::TranscriptionTarget,
    mode: crate::paste::PasteMode,
    sent: bool,
) -> Option<Watch> {
    if !watches(
        matches!(
            target,
            crate::parakeet::TranscriptionTarget::Paste
                | crate::parakeet::TranscriptionTarget::RawPaste
        ),
        matches!(mode, crate::paste::PasteMode::CopyOnly),
        sent,
    ) || !crate::labs::learn_from_corrections()
        || inserted.trim().is_empty()
    {
        return None;
    }
    let epoch = crate::hotfix::learning_epoch()?;
    let generation = crate::paste::paste_generation();
    let focus = crate::dictation::context::frontmost_pid()
        .and_then(crate::accessibility::PasteFocus::capture)?;
    Some(Watch {
        focus,
        inserted,
        generation,
        epoch,
    })
}

#[cfg(target_os = "macos")]
impl Watch {
    pub(crate) fn start(self, id: u64) {
        let spawned = std::thread::Builder::new()
            .name("correction-watch".into())
            .spawn(move || follow(self, id));
        if let Err(error) = spawned {
            tracing::warn!(%error, "could not start the correction watch");
        }
    }
}

/// Reads the field back every [`POLL`] until it ends the watch, then
/// compares the last text read with the baseline it started from.
#[cfg(target_os = "macos")]
fn follow(watch: Watch, id: u64) {
    let inserted = watch.inserted.trim();
    let Some(baseline) = landed(&watch) else {
        return;
    };
    let started = std::time::Instant::now();
    let mut latest = baseline.clone();
    loop {
        std::thread::sleep(POLL);
        match tick(&watch, started) {
            Ok(text) => latest = text,
            Err(stop) => {
                let learned = finish(stop, &baseline, inserted, &latest, id, watch.epoch);
                tracing::info!(terms = learned, "correction watch ended");
                return;
            }
        }
    }
}

/// The field's text once the app has taken the paste: the app handles ⌘V
/// after Hex's paste returns, so the first read is retried every [`POLL`]
/// for up to [`LANDING`] until the field holds what was inserted. `None`
/// when the lab turns off, a newer paste starts, the focus moves, the read
/// outlives its generation, or the paste never lands: a paste no watch can
/// see teaches nothing.
#[cfg(target_os = "macos")]
fn landed(watch: &Watch) -> Option<String> {
    let focus = &watch.focus;
    let generation = watch.generation;
    let inserted = watch.inserted.trim();
    let deadline = std::time::Instant::now() + LANDING;
    loop {
        if crate::hotfix::learning_epoch() != Some(watch.epoch)
            || crate::paste::paste_generation() != generation
        {
            return None;
        }
        if !focus.unchanged() {
            return None;
        }
        let text = focus.field_text();
        if crate::paste::paste_generation() != generation {
            return None;
        }
        if let Some(text) = text
            && text.contains(inserted)
        {
            return Some(text);
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(POLL);
    }
}

/// One tick's reading of the watched field: the text to remember, or the
/// reason the watch ended. The cheap checks run first, so a tick that stops
/// for them never reads the field.
#[cfg(target_os = "macos")]
fn tick(watch: &Watch, started: std::time::Instant) -> Result<String, Stop> {
    let focus = &watch.focus;
    let generation = watch.generation;
    if let Some(stop) = ending(
        crate::paste::paste_generation() == generation,
        crate::hotfix::learning_epoch() == Some(watch.epoch),
        started.elapsed() >= WATCH,
    ) {
        return Err(stop);
    }
    if !focus.unchanged() {
        return Err(Stop::Focus);
    }
    let text = focus.field_text();
    reading(crate::paste::paste_generation() == generation, text)
}

/// Send only the proposed pair and History ID, never field contents.
#[cfg(target_os = "macos")]
fn finish(stop: Stop, baseline: &str, inserted: &str, latest: &str, id: u64, epoch: u64) -> usize {
    if !stop.learns() || crate::hotfix::learning_epoch() != Some(epoch) {
        return 0;
    }
    let terms = crate::dictation::correction_terms::learned_terms(
        baseline,
        inserted,
        latest,
        &crate::dictation::vocabulary::entries(),
    );
    let count = terms.len();
    if count > 0
        && let Some(runtime) = crate::macos_rune::runtime()
    {
        let command = crate::hotfix::Command::Learn { id, epoch, terms };
        if runtime
            .send(crate::macos_rune::Request::Hotfix(command))
            .is_ok()
        {
            return count;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tick_stops_in_the_order_the_watch_reads() {
        // A lab turned off learns nothing even on a superseded, expired tick.
        assert_eq!(ending(false, false, true), Some(Stop::Off));
        // A newer paste wins over the deadline.
        assert_eq!(ending(false, true, true), Some(Stop::Superseded));
        assert_eq!(ending(true, true, true), Some(Stop::Timeout));
        assert_eq!(ending(true, true, false), None);
    }

    #[test]
    fn a_reading_a_newer_paste_overtook_is_discarded() {
        // The generation is checked again after the field read: a paste that
        // landed during the read means the text may be its own, not ours.
        assert_eq!(
            reading(false, Some("hi Raunak".to_owned())),
            Err(Stop::Superseded)
        );
        assert_eq!(
            reading(true, Some("hi Raunak".to_owned())),
            Ok("hi Raunak".to_owned())
        );
        assert_eq!(reading(true, None), Err(Stop::Empty));
        assert_eq!(reading(true, Some(" \n\t".to_owned())), Err(Stop::Empty));
    }

    #[test]
    fn only_the_lab_turning_off_discards_a_correction() {
        assert!(!Stop::Off.learns());
        for stop in [Stop::Superseded, Stop::Timeout, Stop::Focus, Stop::Empty] {
            assert!(stop.learns());
        }
    }

    #[test]
    fn only_a_paste_the_person_can_still_fix_is_watched() {
        assert!(watches(true, false, false));
        assert!(
            !watches(false, false, false),
            "Service and Print never paste"
        );
        assert!(!watches(true, true, false), "a copy leaves no field");
        assert!(!watches(true, false, true), "a send took the field away");
    }
}

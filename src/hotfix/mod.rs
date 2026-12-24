//! macOS Labs › Hotword corrections. The menu-bar runtime owns the schedule;
//! one background job at a time prepares or analyzes a frozen history range.

mod analysis;
mod grant;
mod provider;
mod review;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::history::{self, HistoryEntry, HistoryRetention};

pub(crate) use provider::settings_applied;
use provider::{APPLIED, Applied, Config, analyze};

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

pub(crate) fn learning_epoch() -> Option<u64> {
    let applied = lock(&APPLIED);
    applied.learning.then_some(applied.learning_epoch)
}

pub(crate) const DAY: u64 = 86_400_000;
pub(crate) const DEFAULT_DAYS: u16 = 3;
const MAX_DAYS: u16 = 365;
pub(crate) const MAX_PENDING: usize = 250;
const MAX_EVIDENCE: usize = 64;
const STATE_VERSION: u8 = 1;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Target {
    pub url: String,
    pub model: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum Status {
    #[default]
    Idle,
    Preparing,
    Running,
    Ready,
    NoRecords,
    NoDifferences,
    NoCandidates,
    HistoryError,
    InvalidReply,
    Network,
    Timeout,
    Credentials,
    SaveError,
    Canceled,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Coverage {
    pub from: u64,
    pub until: u64,
    pub records: usize,
    pub available_from: Option<u64>,
    pub available_until: Option<u64>,
    pub sent_from: Option<u64>,
    pub sent_until: Option<u64>,
    pub samples: usize,
    pub limited: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Candidate {
    pub id: u64,
    pub term: String,
    pub alias: String,
    pub caution: bool,
    /// AI evidence, kept under its original serialized key for existing queues.
    pub evidence: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local: Vec<u64>,
}

impl Candidate {
    pub(crate) fn count(&self) -> usize {
        self.local
            .iter()
            .chain(&self.evidence)
            .collect::<HashSet<_>>()
            .len()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Example {
    pub local: bool,
    pub before: String,
    pub after: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Schedule {
    pub days: u16,
    pub next: u64,
    cursor: u64,
    grant: String,
    authorization: grant::Id,
    pub paused: bool,
    pub failure: Option<Status>,
}

impl Schedule {
    fn authorized(
        days: u16,
        now: u64,
        grant: String,
        authorization: grant::Id,
        prior: Option<&Self>,
    ) -> Self {
        Self {
            days,
            next: now.saturating_add(u64::from(days) * DAY),
            cursor: prior
                .filter(|prior| prior.grant == grant)
                .map_or(now, |prior| prior.cursor),
            grant,
            authorization,
            paused: false,
            failure: None,
        }
    }

    fn range(&self, until: u64) -> RangeInclusive<u64> {
        self.cursor.saturating_add(1)..=until
    }

    /// Advance by whole periods from the original cadence, even after sleep.
    fn finished(&mut self, until: u64, now: u64, status: Status) {
        let period = u64::from(self.days) * DAY;
        if now >= self.next {
            let periods = (now - self.next) / period + 1;
            self.next = self.next.saturating_add(periods.saturating_mul(period));
        }
        if matches!(
            status,
            Status::Ready | Status::NoCandidates | Status::NoRecords | Status::NoDifferences
        ) {
            self.cursor = self.cursor.max(until);
            self.failure = None;
        } else {
            self.failure = Some(status);
            if status == Status::Credentials {
                self.paused = true;
            }
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Report {
    pub status: Status,
    pub coverage: Option<Coverage>,
    pub scheduled: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Saved {
    version: u8,
    next_id: u64,
    schedule: Option<Schedule>,
    pending: Vec<Candidate>,
    report: Report,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            next_id: 1,
            schedule: None,
            pending: Vec::new(),
            report: Report::default(),
        }
    }
}

impl Saved {
    fn load(path: &Path) -> Option<Self> {
        use std::io::Read;
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Some(Self::default());
            }
            Err(_) => return None,
        };
        let mut bytes = Vec::new();
        file.take(2_000_001).read_to_end(&mut bytes).ok()?;
        if bytes.len() > 2_000_000 {
            return None;
        }
        let mut saved: Self = serde_json::from_slice(&bytes).ok()?;
        review::rank(&mut saved.pending);
        (saved.version == STATE_VERSION
            && saved.pending.len() <= MAX_PENDING
            && saved
                .schedule
                .as_ref()
                .is_none_or(|plan| valid_days(plan.days)))
        .then_some(saved)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Preview {
    pub id: u64,
    pub target: Target,
    pub coverage: Coverage,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct View {
    pub epoch: u64,
    pub target: Option<Target>,
    pub configured: bool,
    pub schedule: Option<Schedule>,
    pub revocation_pending: bool,
    pub report: Report,
    pub busy: bool,
    pub preview: Option<Preview>,
    pub pending: Vec<Candidate>,
    pub ambiguous: HashSet<u64>,
    pub evidence: Option<(u64, Vec<Example>)>,
    pub saved: Vec<review::SaveResult>,
}

pub(crate) use review::{Edit, SaveOutcome, SaveResult};

#[derive(Clone, Debug)]
pub(crate) enum Command {
    Learn {
        id: u64,
        epoch: u64,
        terms: Vec<crate::dictation::correction_terms::Correction>,
    },
    Prepare(RangeInclusive<u64>),
    Confirm(u64),
    CancelPreview,
    Authorize {
        days: u16,
        epoch: u64,
    },
    Revoke,
    RetryRevocation,
    Retry,
    Evidence(u64),
    Remove(u64),
    Save(Vec<Edit>),
}

struct Prepared {
    id: u64,
    epoch: u64,
    coverage: Coverage,
    samples: Vec<analysis::Sample>,
}

enum Completed {
    Prepared(Prepared),
    Analysis {
        coverage: Coverage,
        schedule_epoch: Option<u64>,
        epoch: u64,
        result: Result<Vec<Candidate>, Status>,
    },
}

pub(crate) struct Runtime {
    path: PathBuf,
    history: PathBuf,
    grant_path: PathBuf,
    saved: Option<Saved>,
    attempted_load: bool,
    revocation_retry_at: Option<u64>,
    epoch: u64,
    counter: u64,
    active: Option<Receiver<Completed>>,
    preview: Option<Prepared>,
    report: Option<Report>,
    retry: bool,
    schedule_epoch: Arc<AtomicU64>,
    inspected: Option<(u64, Vec<Example>)>,
    save_results: Vec<SaveResult>,
    history_mark: Option<(u64, u64, u64)>,
    prune_dirty: bool,
    history_live: Option<history::History>,
}

impl Runtime {
    pub(crate) fn open(dir: &Path, history_live: Option<history::History>) -> Self {
        let path = dir.join("hotword-corrections.json");
        let existed = path.exists();
        Self {
            saved: existed.then(|| Saved::load(&path)).flatten(),
            attempted_load: existed,
            revocation_retry_at: None,
            grant_path: dir.join(grant::FILE),
            path,
            history: dir.join("history.json"),
            epoch: lock(&APPLIED).epoch,
            counter: 0,
            active: None,
            preview: None,
            report: None,
            retry: false,
            schedule_epoch: Arc::default(),
            inspected: None,
            save_results: Vec::new(),
            history_mark: None,
            prune_dirty: false,
            history_live,
        }
    }

    fn commit(&mut self, mut saved: Saved) -> bool {
        review::rank(&mut saved.pending);
        if serde_json::to_vec(&saved)
            .ok()
            .is_some_and(|bytes| crate::durable::write_private(&self.path, &bytes).is_ok())
        {
            self.saved = Some(saved);
            self.prune_dirty = false;
            self.revocation_retry_at = None;
            true
        } else {
            self.report = Some(Report {
                status: Status::SaveError,
                ..Report::default()
            });
            false
        }
    }

    pub(crate) fn tick(&mut self, now: u64, retention: HistoryRetention) -> View {
        let applied = lock(&APPLIED).clone();
        let config = applied.config.as_ref();
        if !self.attempted_load && config.is_some() {
            self.attempted_load = true;
            self.saved = Saved::load(&self.path);
        }
        let changed = self.epoch != applied.epoch;
        self.epoch = applied.epoch;
        if changed {
            self.preview = None;
            self.retry = false;
            self.report = None;
        }
        if let Some(mut saved) = self.saved.clone()
            && let Some(plan) = &mut saved.schedule
            && !plan.paused
            && (changed
                || config.is_none_or(|config| plan.grant != config.binding())
                || !grant::matches(&self.grant_path, plan.authorization))
        {
            plan.paused = true;
            self.revoke(saved, now);
        } else if self.revocation_retry_at.is_some_and(|retry| retry <= now)
            && let Some(saved) = self.saved.clone()
        {
            self.revoke(saved, now);
        }

        if let Some(active) = &self.active {
            match active.try_recv() {
                Ok(result) => {
                    self.active = None;
                    self.finish(result, now, &applied);
                }
                Err(TryRecvError::Disconnected) => {
                    self.active = None;
                    self.report = Some(Report {
                        status: Status::HistoryError,
                        ..Report::default()
                    });
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        self.prune(now, retention);
        if self.active.is_none()
            && let Some(config) = config
            && let Some(plan) = self
                .saved
                .as_ref()
                .and_then(|saved| saved.schedule.as_ref())
            && !plan.paused
            && (plan.next <= now || self.retry)
        {
            self.retry = false;
            self.start_scheduled(plan.range(now), retention, applied.epoch, config.clone());
        }
        self.view(&applied)
    }

    pub(crate) fn handle(&mut self, cmd: Command, now: u64, retention: HistoryRetention) {
        let applied = lock(&APPLIED).clone();
        let Some(config) = applied.config else { return };
        if self.epoch != applied.epoch || self.saved.is_none() {
            return;
        }
        match cmd {
            Command::Prepare(range)
                if self.active.is_none() && self.preview.is_none() && config.configured() =>
            {
                if range.is_empty() || *range.end() > now {
                    return;
                }
                self.counter = self.counter.wrapping_add(1);
                let id = self.counter;
                let path = self.history.clone();
                let epoch = applied.epoch;
                self.start(
                    Status::Preparing,
                    false,
                    move || match history::read_snapshot(&path) {
                        Ok(entries) => {
                            let (coverage, samples) = analysis::compare(entries, retention, range);
                            Completed::Prepared(Prepared {
                                id,
                                epoch,
                                coverage,
                                samples,
                            })
                        }
                        Err(_) => Completed::Analysis {
                            coverage: Coverage::default(),
                            schedule_epoch: None,
                            epoch,
                            result: Err(Status::HistoryError),
                        },
                    },
                );
            }
            Command::Confirm(id)
                if self.active.is_none()
                    && self.preview.as_ref().is_some_and(|preview| {
                        preview.id == id && preview.epoch == applied.epoch
                    }) =>
            {
                let preview = self.preview.take().expect("matched preview");
                let history = self.history.clone();
                self.start(Status::Running, false, move || {
                    let result = analyze(&history, &config, preview.epoch, None, &preview.samples);
                    Completed::Analysis {
                        coverage: preview.coverage,
                        schedule_epoch: None,
                        epoch: preview.epoch,
                        result,
                    }
                });
            }
            Command::CancelPreview => {
                self.preview = None;
                if self.active.is_none() {
                    self.report = None;
                }
            }
            Command::Authorize { days, epoch }
                if epoch == applied.epoch
                    && self.revocation_retry_at.is_none()
                    && valid_days(days)
                    && config.configured() =>
            {
                if let Err(status) = config.credential() {
                    self.report = Some(Report {
                        status,
                        ..Report::default()
                    });
                    return;
                }
                // Serialize the two durable grant writes with settings changes.
                let live = lock(&APPLIED);
                if live.epoch != epoch {
                    return;
                }
                self.schedule_epoch.fetch_add(1, Ordering::AcqRel);
                let Ok(authorization) = grant::issue(&self.grant_path) else {
                    self.report = Some(Report {
                        status: Status::SaveError,
                        ..Report::default()
                    });
                    return;
                };
                let mut saved = self.saved.clone().expect("loaded state");
                saved.schedule = Some(Schedule::authorized(
                    days,
                    now,
                    config.binding().to_owned(),
                    authorization,
                    saved.schedule.as_ref(),
                ));
                if self.commit(saved) {
                    self.retry = false;
                    self.report = None;
                }
            }
            Command::Revoke => {
                let mut saved = self.saved.clone().expect("loaded state");
                if saved.schedule.take().is_some() || self.revocation_retry_at.is_some() {
                    self.revoke(saved, now);
                }
            }
            Command::RetryRevocation if self.revocation_retry_at.is_some() => {
                self.revoke(self.saved.clone().expect("loaded state"), now);
            }
            Command::Retry => {
                self.retry = self
                    .saved
                    .as_ref()
                    .and_then(|saved| saved.schedule.as_ref())
                    .is_some_and(|plan| !plan.paused && plan.failure.is_some());
            }
            Command::Learn { id, epoch, terms }
                if !retention.is_off()
                    && applied.learning
                    && applied.learning_epoch == epoch
                    && crate::labs::learn_from_corrections() =>
            {
                self.learn(id, terms)
            }
            Command::Evidence(id) => self.inspect(id, now, retention),
            Command::Remove(id) => {
                let mut saved = self.saved.clone().expect("loaded state");
                saved.pending.retain(|candidate| candidate.id != id);
                self.commit(saved);
            }
            Command::Save(edits) => self.save_review(edits, now, retention),
            _ => {}
        }
    }

    fn revoke(&mut self, saved: Saved, now: u64) {
        self.schedule_epoch.fetch_add(1, Ordering::AcqRel);
        self.retry = false;
        let _ = grant::invalidate(&self.grant_path);
        // Make this session fail closed if both files are unwritable.
        self.saved = Some(saved.clone());
        if !self.commit(saved) {
            self.revocation_retry_at = Some(now.saturating_add(5_000));
        } else if self
            .report
            .as_ref()
            .is_some_and(|report| report.status == Status::SaveError)
        {
            self.report = None;
        }
    }

    fn start(
        &mut self,
        status: Status,
        scheduled: bool,
        work: impl FnOnce() -> Completed + Send + 'static,
    ) {
        let (send, receive) = mpsc::channel();
        self.report = Some(Report {
            status,
            scheduled,
            ..Report::default()
        });
        if std::thread::Builder::new()
            .name("hex-hotword-analysis".into())
            .spawn(move || {
                let _ = send.send(work());
            })
            .is_ok()
        {
            self.active = Some(receive);
        } else {
            self.report = Some(Report {
                status: Status::HistoryError,
                scheduled,
                ..Report::default()
            });
        }
    }

    fn start_scheduled(
        &mut self,
        range: RangeInclusive<u64>,
        retention: HistoryRetention,
        epoch: u64,
        config: Config,
    ) {
        let path = self.history.clone();
        let live = self.history_live.clone();
        let grant = self.schedule_epoch.clone();
        let schedule_epoch = grant.load(Ordering::Acquire);
        self.start(Status::Running, true, move || {
            let until = *range.end();
            let snapshot = match live {
                Some(history) => history.ordered_snapshot(until),
                None => history::read_snapshot(&path).map(|entries| (until, entries)),
            };
            let (coverage, result) = match snapshot {
                Ok((until, entries)) => {
                    let (coverage, samples) =
                        analysis::compare(entries, retention, *range.start()..=until);
                    let result = analyze(
                        &path,
                        &config,
                        epoch,
                        Some((&grant, schedule_epoch)),
                        &samples,
                    );
                    (coverage, result)
                }
                Err(_) => (Coverage::default(), Err(Status::HistoryError)),
            };
            Completed::Analysis {
                coverage,
                schedule_epoch: Some(schedule_epoch),
                epoch,
                result,
            }
        });
    }

    fn finish(&mut self, result: Completed, now: u64, applied: &Applied) {
        let Some(mut saved) = self.saved.clone() else {
            return;
        };
        let report = match result {
            Completed::Prepared(prepared) if prepared.epoch == applied.epoch => {
                if !prepared.samples.is_empty() {
                    self.preview = Some(prepared);
                    self.report = None;
                    return;
                }
                Report {
                    status: empty_status(&prepared.coverage),
                    coverage: Some(prepared.coverage),
                    scheduled: false,
                }
            }
            Completed::Analysis {
                coverage,
                schedule_epoch,
                epoch,
                result,
            } if epoch == applied.epoch
                && schedule_epoch.is_none_or(|expected| {
                    self.schedule_epoch.load(Ordering::Acquire) == expected
                }) =>
            {
                let scheduled = schedule_epoch.is_some();
                let status = match result {
                    Err(status) => status,
                    Ok(_) if coverage.samples == 0 => empty_status(&coverage),
                    Ok(candidates) => self.merge_results(&mut saved, candidates),
                };
                if scheduled && let Some(plan) = &mut saved.schedule {
                    plan.finished(coverage.until, now, status);
                }
                Report {
                    status,
                    coverage: (coverage.until != 0).then_some(coverage),
                    scheduled,
                }
            }
            _ => {
                self.report = Some(Report {
                    status: Status::Canceled,
                    ..Report::default()
                });
                return;
            }
        };
        tracing::info!(scheduled = report.scheduled, status = ?report.status,
            samples = report.coverage.as_ref().map_or(0, |coverage| coverage.samples),
            "hotword analysis completed");
        saved.report = report.clone();
        let live = lock(&APPLIED);
        if live.epoch != applied.epoch {
            return;
        }
        if report.scheduled && report.status == Status::Credentials {
            self.revoke(saved, now);
            if self.revocation_retry_at.is_none() {
                self.report = Some(report);
            }
            return;
        }
        if self.commit(saved) {
            self.report = Some(report);
        } else if report.scheduled
            && let Some(plan) = self
                .saved
                .as_mut()
                .and_then(|saved| saved.schedule.as_mut())
        {
            // A failed disk write cannot advance the cursor or resend on
            // every tick. Keep the ordinary cadence in this process.
            plan.finished(
                report.coverage.as_ref().map_or(0, |c| c.until),
                now,
                Status::SaveError,
            );
        }
    }

    fn view(&self, applied: &Applied) -> View {
        let config = applied.config.as_ref();
        if config.is_none() {
            return View::default();
        }
        let Some(saved) = self.saved.clone() else {
            return View {
                report: Report {
                    status: if config.is_some() {
                        Status::SaveError
                    } else {
                        Status::Idle
                    },
                    ..Report::default()
                },
                ..View::default()
            };
        };
        let vocabulary = crate::dictation::vocabulary::entries();
        View {
            epoch: applied.epoch,
            target: config.map(|config| config.target.clone()),
            configured: config.is_some_and(Config::configured),
            schedule: saved.schedule,
            revocation_pending: self.revocation_retry_at.is_some(),
            report: self.report.clone().unwrap_or(saved.report),
            busy: self.active.is_some(),
            preview: self
                .preview
                .as_ref()
                .zip(config)
                .map(|(preview, config)| Preview {
                    id: preview.id,
                    target: config.target.clone(),
                    coverage: preview.coverage.clone(),
                }),
            ambiguous: analysis::ambiguous_aliases(&saved.pending, &vocabulary),
            pending: saved.pending,
            evidence: self.inspected.clone(),
            saved: self.save_results.clone(),
        }
    }
}

fn valid_days(days: u16) -> bool {
    (1..=MAX_DAYS).contains(&days)
}

fn empty_status(coverage: &Coverage) -> Status {
    if coverage.records == 0 {
        Status::NoRecords
    } else {
        Status::NoDifferences
    }
}

fn retained(
    path: &Path,
    now: u64,
    retention: HistoryRetention,
) -> std::io::Result<Vec<HistoryEntry>> {
    let cutoff = retention.cutoff(now).unwrap_or_default();
    let mut entries = history::read_snapshot(path)?;
    entries.retain(|entry| {
        !entry.cancelled
            && matches!(
                entry.kind,
                history::HistoryKind::Dictation | history::HistoryKind::Raw
            )
            && entry.timestamp_ms >= cutoff
    });
    Ok(entries)
}

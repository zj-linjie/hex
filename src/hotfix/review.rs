//! Evidence stays in History. The review queue holds only candidate terms and IDs.

use std::collections::{HashMap, HashSet};

use crate::dictation::vocabulary::{self, VocabularyEntry};
use crate::history::{HistoryEntry, HistoryRetention};

use super::{Candidate, MAX_EVIDENCE, MAX_PENDING, Runtime, Saved, Status, analysis, retained};

#[derive(Clone, Debug)]
pub(crate) struct Edit {
    pub id: u64,
    pub term: String,
    pub alias: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SaveOutcome {
    Added,
    Supplemented,
    Exists,
    Ambiguous,
    Invalid,
    EvidenceGone,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SaveResult {
    pub term: String,
    pub outcome: SaveOutcome,
}

fn evidence_by_id(entries: &[HistoryEntry]) -> HashMap<u64, &HistoryEntry> {
    entries.iter().map(|entry| (entry.id, entry)).collect()
}

fn retain_evidence(pending: &mut Vec<Candidate>, entries: &[HistoryEntry]) {
    let by_id = evidence_by_id(entries);
    for candidate in pending.iter_mut() {
        let mut retained = candidate.evidence.clone();
        retained.retain(|id| {
            by_id
                .get(id)
                .is_some_and(|entry| analysis::recorded_evidence(entry, candidate).is_some())
        });
        candidate.evidence = retained;
    }
    pending.retain(|candidate| !candidate.evidence.is_empty());
}

impl Runtime {
    pub(super) fn prune(&mut self, now: u64, retention: HistoryRetention) {
        let Some(mut saved) = self.saved.clone() else {
            return;
        };
        if saved.pending.is_empty() {
            return;
        }
        let revision = self
            .history_live
            .as_ref()
            .map_or(0, crate::history::History::revision);
        let mark = (
            revision,
            retention.cutoff(now).unwrap_or_default() / 60_000,
            now / 60_000,
        );
        if self.history_mark == Some(mark) {
            return;
        }
        let Ok(entries) = retained(&self.history, now, retention) else {
            return;
        };
        retain_evidence(&mut saved.pending, &entries);
        if saved.pending != self.saved.as_ref().expect("saved state").pending {
            self.inspected = None;
            if !self.commit(saved) {
                // Deleted History must stop supporting candidates even when
                // the queue cannot currently be rewritten on disk.
                if let Some(saved) = &mut self.saved {
                    retain_evidence(&mut saved.pending, &entries);
                }
                return;
            }
        }
        self.history_mark = Some(mark);
    }

    pub(super) fn merge_results(
        &self,
        saved: &mut Saved,
        mut candidates: Vec<Candidate>,
    ) -> Status {
        let settings = match crate::app_settings::AppSettings::read_from(
            &self.history.with_file_name("settings.json"),
        ) {
            Ok((settings, _)) => settings,
            Err(_) => return Status::SaveError,
        };
        let entries = match retained(
            &self.history,
            crate::history::now_ms(),
            settings.history_retention,
        ) {
            Ok(entries) => entries,
            Err(_) => return Status::HistoryError,
        };
        retain_evidence(&mut candidates, &entries);
        let mut found = false;
        for mut candidate in candidates {
            if analysis::already_saved(&settings.vocabulary, &candidate) {
                continue;
            }
            if let Some(existing) = saved.pending.iter_mut().find(|existing| {
                vocabulary::same(&existing.term, &candidate.term)
                    && vocabulary::same(&existing.alias, &candidate.alias)
            }) {
                let have: HashSet<_> = existing.evidence.iter().copied().collect();
                existing.evidence.extend(
                    candidate
                        .evidence
                        .into_iter()
                        .filter(|id| !have.contains(id))
                        .take(MAX_EVIDENCE.saturating_sub(existing.evidence.len())),
                );
                existing.caution |= candidate.caution;
                found = true;
            } else if saved.pending.len() < MAX_PENDING {
                candidate.id = saved.next_id;
                saved.next_id += 1;
                saved.pending.push(candidate);
                found = true;
            }
        }
        if found {
            Status::Ready
        } else {
            Status::NoCandidates
        }
    }

    pub(super) fn inspect(&mut self, id: u64, now: u64, retention: HistoryRetention) {
        if self
            .inspected
            .as_ref()
            .is_some_and(|(shown, _)| *shown == id)
        {
            self.inspected = None;
            return;
        }
        self.inspected = self.saved.as_ref().and_then(|saved| {
            let candidate = saved.pending.iter().find(|candidate| candidate.id == id)?;
            let entries = retained(&self.history, now, retention).ok()?;
            let by_id = evidence_by_id(&entries);
            let examples = candidate
                .evidence
                .iter()
                .filter_map(|id| {
                    by_id
                        .get(id)
                        .and_then(|entry| analysis::recorded_evidence(entry, candidate))
                })
                .take(3)
                .collect();
            Some((id, examples))
        });
    }

    pub(super) fn save_review(&mut self, edits: Vec<Edit>, now: u64, retention: HistoryRetention) {
        let Some(mut saved) = self.saved.clone() else {
            return;
        };
        let Ok(entries) = retained(&self.history, now, retention) else {
            self.save_results = edits
                .into_iter()
                .map(|edit| SaveResult {
                    term: edit.term,
                    outcome: SaveOutcome::Failed,
                })
                .collect();
            return;
        };
        retain_evidence(&mut saved.pending, &entries);
        let mut edits = edits;
        edits.sort_by_key(|edit| edit.id);
        edits.dedup_by_key(|edit| edit.id);

        let committed = crate::app_settings::AppSettings::edit_vocabulary_at(
            &self.history.with_file_name("settings.json"),
            |vocabulary| {
                edits
                    .iter()
                    .map(|edit| {
                        match saved
                            .pending
                            .iter()
                            .find(|candidate| candidate.id == edit.id)
                        {
                            Some(candidate) => {
                                apply_edit(vocabulary, &saved.pending, candidate, edit)
                            }
                            None => SaveOutcome::EvidenceGone,
                        }
                    })
                    .collect::<Vec<_>>()
            },
        );
        match committed {
            Ok((outcomes, _)) => {
                let mut completed = HashSet::new();
                for (edit, outcome) in edits.iter().zip(&outcomes) {
                    if matches!(
                        outcome,
                        SaveOutcome::Added | SaveOutcome::Supplemented | SaveOutcome::Exists
                    ) {
                        completed.insert(edit.id);
                    }
                }
                self.save_results = edits
                    .into_iter()
                    .zip(outcomes)
                    .map(|(edit, outcome)| SaveResult {
                        term: edit.term,
                        outcome,
                    })
                    .collect();
                saved
                    .pending
                    .retain(|candidate| !completed.contains(&candidate.id));
                if !self.commit(saved.clone()) {
                    // The vocabulary transaction already succeeded. A retry
                    // can only find the same entry and deduplicate it.
                    self.saved = Some(saved);
                }
            }
            Err(_) => {
                self.save_results = edits
                    .into_iter()
                    .map(|edit| SaveResult {
                        term: edit.term,
                        outcome: SaveOutcome::Failed,
                    })
                    .collect();
            }
        }
    }
}

pub(super) fn apply_edit(
    list: &mut Vec<VocabularyEntry>,
    pending: &[Candidate],
    original: &Candidate,
    edit: &Edit,
) -> SaveOutcome {
    let term = vocabulary::clean(&edit.term);
    let alias = vocabulary::clean(&edit.alias);
    let probe = Candidate {
        term: term.clone(),
        alias: alias.clone(),
        ..original.clone()
    };
    if analysis::already_saved(list, &probe) {
        return SaveOutcome::Exists;
    }
    if !analysis::short(&term) || (!alias.is_empty() && !analysis::short(&alias)) {
        return SaveOutcome::Invalid;
    }
    if !alias.is_empty() {
        let changed =
            !vocabulary::same(&alias, &original.alias) || !vocabulary::same(&term, &original.term);
        let same_alias = |other: &Candidate| {
            other.id != original.id
                && vocabulary::same(&other.alias, &alias)
                && !vocabulary::same(&other.term, &term)
        };
        let conflicts = list.iter().any(|entry| {
            !vocabulary::same(&entry.term, &term)
                && (vocabulary::same(&entry.term, &alias)
                    || entry
                        .sounds_like
                        .iter()
                        .any(|saved| vocabulary::same(saved, &alias)))
        });
        if (!changed && original.caution)
            || analysis::ordinary_alias(&alias)
            || conflicts
            || pending.iter().any(same_alias)
            || vocabulary::same(&term, &alias)
        {
            return SaveOutcome::Ambiguous;
        }
    }
    let exists = vocabulary::contains(list, &term);
    let aliases = if alias.is_empty() {
        &[]
    } else {
        std::slice::from_ref(&alias)
    };
    match vocabulary::add(list, &term, aliases) {
        Ok(false) => SaveOutcome::Exists,
        Ok(true) if exists => SaveOutcome::Supplemented,
        Ok(true) => SaveOutcome::Added,
        Err(_) => SaveOutcome::Invalid,
    }
}

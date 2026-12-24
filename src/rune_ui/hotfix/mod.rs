//! History analysis, disclosure and the shared-vocabulary review queue.

use std::collections::HashMap;
use std::sync::Arc;

use rune::{TextEdit, edit_access};
use rune_kit::{Checkbox, TextInput};

use super::controls::{self, ButtonKind, bare_page, button, button_enabled};
use super::*;
use crate::desktop::i18n::tr_named;
use crate::hotfix::{
    Candidate, Command, Coverage, DAY, DEFAULT_DAYS, Edit, SaveOutcome, Status, Target, View,
};
use crate::meeting::query::{iso_local, parse_time};

struct Draft {
    selected: bool,
    term: TextEdit,
    alias: TextEdit,
}

impl Draft {
    fn from(candidate: &Candidate) -> Self {
        Self {
            selected: false,
            term: TextEdit::new(&candidate.term),
            alias: TextEdit::new(&candidate.alias),
        }
    }
}

pub(super) struct PaneState {
    pub(super) view: Arc<View>,
    since: TextEdit,
    until: TextEdit,
    days: TextEdit,
    draft_schedule: Option<(u16, u64, u64)>,
    drafts: HashMap<u64, Draft>,
    detached: TextEdit,
    error: Option<&'static str>,
}

impl Default for PaneState {
    fn default() -> Self {
        Self {
            view: Arc::default(),
            since: TextEdit::new("7d"),
            until: TextEdit::new("now"),
            days: TextEdit::new(DEFAULT_DAYS.to_string()),
            draft_schedule: None,
            drafts: HashMap::new(),
            detached: TextEdit::default(),
            error: None,
        }
    }
}

impl PaneState {
    fn field(&mut self, id: u64, alias: bool) -> &mut TextEdit {
        match self.drafts.get_mut(&id) {
            Some(draft) if alias => &mut draft.alias,
            Some(draft) => &mut draft.term,
            None => {
                self.detached = TextEdit::default();
                &mut self.detached
            }
        }
    }

    fn adopt(&mut self, view: Arc<View>) {
        if self.view.epoch != view.epoch {
            self.draft_schedule = None;
        }
        if let Some(schedule) = &view.schedule
            && self.view.schedule.as_ref().map(|plan| plan.days) != Some(schedule.days)
        {
            self.days = TextEdit::new(schedule.days.to_string());
        }
        self.drafts
            .retain(|id, _| view.pending.iter().any(|candidate| candidate.id == *id));
        for candidate in &view.pending {
            self.drafts
                .entry(candidate.id)
                .or_insert_with(|| Draft::from(candidate));
        }
        self.view = view;
    }
}

pub(super) fn poll(ui: &mut Ui) -> bool {
    if !ui.live() {
        return false;
    }
    let Some(runtime) = crate::macos_rune::runtime() else {
        return false;
    };
    let view = runtime.hotfix();
    if Arc::ptr_eq(&view, &ui.hotfix.view) {
        return false;
    }
    ui.hotfix.adopt(view);
    true
}

fn send(ui: &mut Ui, command: Command) {
    ui.hotfix.error = None;
    if let Some(runtime) = crate::macos_rune::runtime()
        && runtime
            .send(crate::macos_rune::Request::Hotfix(command))
            .is_ok()
    {
        return;
    }
    ui.hotfix.error = Some("Hex could not start the hotword action.");
}

fn analysis_preview(ui: &mut Ui) {
    let now = crate::history::now_ms();
    let parsed = parse_time(ui.hotfix.since.text.trim(), now, false).and_then(|from| {
        parse_time(ui.hotfix.until.text.trim(), now, true).map(|until| (from, until))
    });
    if let Ok((from, end)) = parsed {
        let until = if ui.hotfix.until.text.trim().eq_ignore_ascii_case("now") {
            now
        } else {
            end.saturating_sub(1).min(now)
        };
        if from <= until {
            send(ui, Command::Prepare(from..=until));
            return;
        }
    }
    ui.hotfix.error = Some("Enter a valid start and end date.");
}

fn label(p: Paint, words: impl Into<String>) -> El {
    text(words.into()).font(p.k.ty.ui).color(p.text()).wrap()
}

fn detail(p: Paint, words: impl Into<String>) -> El {
    text(words.into())
        .font(p.k.ty.small)
        .color(p.muted())
        .wrap()
}

fn target_lines(p: Paint, target: &Target) -> El {
    col()
        .gap(4.0)
        .child(detail(p, tr_fill("Service address · {}", &target.url)))
        .child(detail(p, tr_fill("Model · {}", &target.model)))
}

fn date_time(ms: u64) -> String {
    let time = iso_local(ms);
    format!("{} {}", &time[..10], &time[11..16])
}

fn date_range(from: u64, until: u64) -> String {
    format!("{} – {}", date_time(from), date_time(until))
}

fn coverage_lines(p: Paint, coverage: &Coverage) -> El {
    let mut lines = col().gap(4.0).child(detail(
        p,
        tr_fill("Requested · {}", &date_range(coverage.from, coverage.until)),
    ));
    if let Some((first, last)) = coverage.available_from.zip(coverage.available_until) {
        lines = lines.child(detail(
            p,
            tr_named(
                "Retained · {range} · {count} dictations",
                &[
                    ("range", &date_range(first, last)),
                    ("count", &coverage.records.to_string()),
                ],
            ),
        ));
    }
    if let Some((first, last)) = coverage.sent_from.zip(coverage.sent_until) {
        lines = lines.child(detail(
            p,
            tr_named(
                "Samples · {range} · {count} short differences",
                &[
                    ("range", &date_range(first, last)),
                    ("count", &coverage.samples.to_string()),
                ],
            ),
        ));
    }
    if coverage.limited {
        lines = lines.child(detail(
            p,
            tr("The available range is shorter because of retained records or the sample limit."),
        ));
    }
    lines
}

fn disclosure(p: Paint) -> El {
    detail(
        p,
        tr(
            "Hex sends short before-and-after text differences with temporary sample numbers. Audio, app details and your vocabulary stay on this Mac.",
        ),
    )
}

fn field(
    p: Paint,
    key: &str,
    name: &str,
    value: &TextEdit,
    edit: impl for<'a> Fn(&'a mut Ui) -> &'a mut TextEdit + 'static,
) -> El {
    col()
        .key(key)
        .gap(4.0)
        .min_w(0.0)
        .grow(1.0)
        .child(detail(p, name))
        .child(
            TextInput::new(value)
                .label(name)
                .width(None)
                .on_edit(edit)
                .build(p.k)
                .key("input"),
        )
}

pub(super) fn pane(ui: &Ui, p: Paint) -> (Vec<El>, El) {
    let state = &ui.hotfix;
    let view = &state.view;
    let mut body = bare_page("hotfix-page").pb(METRICS.section_gap);
    // Keep explicit send and schedule confirmations in view while reviewing.
    let review_first =
        !view.pending.is_empty() && view.preview.is_none() && state.draft_schedule.is_none();
    if review_first {
        body = body.child(review(ui, p));
    }
    body = body.child(manual(ui, p)).child(schedule(ui, p));
    if view.report.status != Status::Idle {
        let title = if view.report.scheduled {
            tr("Scheduled analysis")
        } else {
            tr("Analysis status")
        };
        body = body.child(
            col()
                .key("hotfix-report")
                .gap(8.0)
                .child(p.section_label(title))
                .child(label(p, status_text(view.report.status)))
                .children(
                    view.report
                        .coverage
                        .as_ref()
                        .map(|coverage| coverage_lines(p, coverage)),
                ),
        );
    }
    if let Some(error) = state.error {
        body = body.child(controls::note("hotfix-error", tr(error), p.danger()));
    }
    if !review_first {
        body = body.child(review(ui, p));
    }
    (
        review_action(ui, p).into_iter().collect(),
        super::scroll_body(p.k, "hotfix-scroll", body),
    )
}

fn manual(ui: &Ui, p: Paint) -> El {
    let state = &ui.hotfix;
    let view = &state.view;
    let mut content = col().key("hotfix-manual").gap(12.0);
    if let Some(preview) = &view.preview {
        let id = preview.id;
        return content
            .child(p.section_label(tr("Confirm this analysis")))
            .child(target_lines(p, &preview.target))
            .child(coverage_lines(p, &preview.coverage))
            .child(disclosure(p))
            .child(
                row()
                    .gap(8.0)
                    .child(button_enabled(
                        p,
                        "hotfix-send",
                        tr("Send and analyze"),
                        ButtonKind::Primary,
                        !view.busy,
                        move |ui, _| send(ui, Command::Confirm(id)),
                    ))
                    .child(button(
                        p,
                        "hotfix-cancel",
                        tr("Cancel"),
                        ButtonKind::Secondary,
                        |ui, _| send(ui, Command::CancelPreview),
                    )),
            );
    }
    content = content.child(p.section_label(tr("Manual analysis")));
    if let Some(target) = view.target.as_ref().filter(|_| view.configured) {
        content = content.child(target_lines(p, target));
    } else {
        content = content
            .child(detail(
                p,
                tr("Choose an OpenAI-compatible service and model in Output."),
            ))
            .child(row().child(button(
                p,
                "hotfix-output",
                tr("Open Output"),
                ButtonKind::Secondary,
                |ui, tx| ui.select_pane(Pane::Output, tx),
            )));
    }
    let kind =
        if state.draft_schedule.is_some() || state.drafts.values().any(|draft| draft.selected) {
            ButtonKind::Secondary
        } else {
            ButtonKind::Primary
        };
    content
        .child(
            row()
                .gap(12.0)
                .child(field(
                    p,
                    "hotfix-since",
                    tr("Start date"),
                    &state.since,
                    |ui| &mut ui.hotfix.since,
                ))
                .child(field(
                    p,
                    "hotfix-until",
                    tr("End date"),
                    &state.until,
                    |ui| &mut ui.hotfix.until,
                )),
        )
        .child(detail(
            p,
            tr("Use YYYY-MM-DD, a relative date such as 7d, or now."),
        ))
        .child(row().child(button_enabled(
            p,
            "hotfix-preview",
            tr("Analyze now…"),
            kind,
            view.configured && !view.busy,
            |ui, _| analysis_preview(ui),
        )))
}

fn schedule(ui: &Ui, p: Paint) -> El {
    let state = &ui.hotfix;
    let view = &state.view;
    let mut section = col()
        .key("hotfix-schedule")
        .gap(12.0)
        .child(p.section_label(tr("Schedule")));
    if view.revocation_pending {
        return section
            .child(label(
                p,
                tr("Scheduled sends are paused. Hex could not save the revocation."),
            ))
            .child(row().child(button(
                p,
                "hotfix-revoke-retry",
                tr("Retry revocation"),
                ButtonKind::Secondary,
                |ui, _| send(ui, Command::RetryRevocation),
            )));
    }
    if let Some((days, epoch, next)) = state.draft_schedule
        && let Some(target) = &view.target
    {
        return section
            .child(target_lines(p, target))
            .child(label(p, tr_fill("Send every {} days", &days.to_string())))
            .child(detail(p, tr_fill("Next analysis · {}", &date_time(next))))
            .child(disclosure(p))
            .child(
                row()
                    .gap(8.0)
                    .child(button(
                        p,
                        "hotfix-authorize",
                        tr("Authorize schedule"),
                        if view.preview.is_some() {
                            ButtonKind::Secondary
                        } else {
                            ButtonKind::Primary
                        },
                        move |ui, _| {
                            ui.hotfix.draft_schedule = None;
                            send(ui, Command::Authorize { days, epoch });
                        },
                    ))
                    .child(button(
                        p,
                        "hotfix-cancel-schedule",
                        tr("Cancel"),
                        ButtonKind::Secondary,
                        |ui, _| ui.hotfix.draft_schedule = None,
                    )),
            );
    }
    let mut actions = row().gap(8.0).flex_wrap();
    if let Some(plan) = &view.schedule {
        if plan.paused {
            let reason = if plan.failure == Some(Status::Credentials) {
                status_text(Status::Credentials)
            } else {
                tr("Schedule paused. Authorize the current service and model to resume.")
            };
            section = section.child(label(p, reason));
        } else {
            section = section.child(label(
                p,
                tr_fill("Next analysis · {}", &date_time(plan.next)),
            ));
            if let Some(failure) = plan.failure {
                section = section.child(detail(p, status_text(failure)));
                actions = actions.child(button_enabled(
                    p,
                    "hotfix-retry",
                    tr("Retry scheduled analysis"),
                    ButtonKind::Secondary,
                    !view.busy,
                    |ui, _| send(ui, Command::Retry),
                ));
            }
        }
        actions = actions.child(button(
            p,
            "hotfix-revoke",
            tr("Turn off and revoke authorization"),
            ButtonKind::Secondary,
            |ui, _| send(ui, Command::Revoke),
        ));
    } else {
        section = section.child(label(p, tr("Scheduled analysis is off.")));
    }
    actions = actions.child(button_enabled(
        p,
        "hotfix-review-schedule",
        tr("Review schedule…"),
        ButtonKind::Secondary,
        view.configured,
        |ui, _| {
            if let Ok(days @ 1..=365) = ui.hotfix.days.text.trim().parse::<u16>() {
                let next = crate::history::now_ms().saturating_add(u64::from(days) * DAY);
                ui.hotfix.error = None;
                ui.hotfix.draft_schedule = Some((days, ui.hotfix.view.epoch, next));
            } else {
                ui.hotfix.error = Some("Enter an interval from 1 to 365 days.");
            }
        },
    ));
    section
        .child(field(
            p,
            "hotfix-days",
            tr("Interval in days"),
            &state.days,
            |ui| &mut ui.hotfix.days,
        ))
        .child(actions)
}

fn review_action(ui: &Ui, p: Paint) -> Option<El> {
    let state = &ui.hotfix;
    if state.view.pending.is_empty() {
        return None;
    }
    let selected = state.drafts.values().any(|draft| draft.selected);
    let kind = if state.view.preview.is_some() || state.draft_schedule.is_some() || !selected {
        ButtonKind::Secondary
    } else {
        ButtonKind::Primary
    };
    Some(button_enabled(
        p,
        "hotfix-save",
        tr("Add to vocabulary"),
        kind,
        selected,
        |ui, _| {
            let edits = ui
                .hotfix
                .drafts
                .iter()
                .filter(|(_, draft)| draft.selected)
                .map(|(&id, draft)| Edit {
                    id,
                    term: draft.term.text.clone(),
                    alias: draft.alias.text.clone(),
                })
                .collect();
            send(ui, Command::Save(edits));
        },
    ))
}

fn review(ui: &Ui, p: Paint) -> El {
    let view = &ui.hotfix.view;
    let state = &ui.hotfix;
    let mut section = col()
        .key("hotfix-review")
        .gap(12.0)
        .child(p.section_label(tr("Review candidates")));
    if view.pending.len() >= crate::hotfix::MAX_PENDING {
        section = section.child(controls::note(
            "full",
            tr("Review queue full. Save or remove candidates to make room."),
            p.danger(),
        ));
    }
    if view.pending.is_empty() {
        section = section.child(detail(p, tr("No candidates to review.")));
    } else {
        for candidate in &view.pending {
            if let Some(draft) = state.drafts.get(&candidate.id) {
                section = section.child(candidate_row(ui, p, candidate, draft));
            }
        }
    }
    for (index, result) in view.saved.iter().enumerate() {
        let outcome = match result.outcome {
            SaveOutcome::Added => tr("Added"),
            SaveOutcome::Supplemented => tr("Spelling added"),
            SaveOutcome::Exists => tr("Already in vocabulary"),
            SaveOutcome::Ambiguous => tr("Clarify or remove the ambiguous spelling"),
            SaveOutcome::Invalid => tr("Check the term, spelling or vocabulary capacity"),
            SaveOutcome::EvidenceGone => tr("Supporting History was removed"),
            SaveOutcome::Failed => tr("Could not save. Try again."),
        };
        section = section.child(
            detail(p, format!("{} · {outcome}", result.term)).key(format!("save-result-{index}")),
        );
    }
    section
}

fn candidate_row(ui: &Ui, p: Paint, candidate: &Candidate, draft: &Draft) -> El {
    let id = candidate.id;
    let view = &ui.hotfix.view;
    let operation =
        if crate::dictation::vocabulary::contains(&ui.settings.vocabulary, &draft.term.text) {
            tr("Supplement an existing term")
        } else {
            tr("Add a new term")
        };
    let evidence_open = view
        .evidence
        .as_ref()
        .is_some_and(|(shown, _)| *shown == id);
    let local = tr("Manual correction");
    let ai = tr("AI analysis");
    let source = if candidate.local.is_empty() {
        ai.to_owned()
    } else if candidate.evidence.is_empty() {
        local.to_owned()
    } else {
        format!("{local} · {ai}")
    };
    let mut candidate = col()
        .key(format!("hotfix-candidate-{id}"))
        .gap(8.0)
        .child(
            Checkbox::new(draft.selected)
                .label(tr_fill("Select {}", &candidate.term))
                .on_toggle(move |ui: &mut Ui| {
                    if let Some(draft) = ui.hotfix.drafts.get_mut(&id) {
                        draft.selected = !draft.selected;
                    }
                })
                .build(p.k)
                .key("select"),
        )
        .child(
            row()
                .gap(12.0)
                .child(field(
                    p,
                    "term",
                    tr("Spell as"),
                    &draft.term,
                    edit_access(move |ui: &mut Ui| ui.hotfix.field(id, false)),
                ))
                .child(field(
                    p,
                    "alias",
                    tr("Misheard as"),
                    &draft.alias,
                    edit_access(move |ui: &mut Ui| ui.hotfix.field(id, true)),
                )),
        )
        .child(detail(
            p,
            format!(
                "{source} · {operation} · {}",
                tr_fill(
                    "From {} distinct dictations",
                    &candidate.count().to_string()
                )
            ),
        ));
    if view.ambiguous.contains(&id) {
        candidate = candidate.child(controls::note("ambiguous",
            tr("The direction or spelling is ambiguous. Edit the correction or clear the spelling."), p.danger()));
    }
    if let Some((_, examples)) = view.evidence.as_ref().filter(|(shown, _)| *shown == id) {
        for (index, example) in examples.iter().enumerate() {
            candidate = candidate.child(
                detail(p, if example.local { local } else { ai }).key(format!("source-{index}")),
            );
            if !example.before.is_empty() {
                candidate = candidate.child(
                    detail(p, tr_fill("Before · {}", &example.before))
                        .key(format!("before-{index}")),
                );
            }
            candidate = candidate.child(
                detail(p, tr_fill("After · {}", &example.after)).key(format!("after-{index}")),
            );
        }
    }
    candidate.child(
        row()
            .gap(8.0)
            .child(button(
                p,
                "evidence",
                if evidence_open {
                    tr("Hide evidence")
                } else {
                    tr("Show evidence")
                },
                ButtonKind::Secondary,
                move |ui, _| send(ui, Command::Evidence(id)),
            ))
            .child(button(
                p,
                "remove",
                tr("Remove candidate"),
                ButtonKind::Secondary,
                move |ui, _| send(ui, Command::Remove(id)),
            )),
    )
}

fn status_text(status: Status) -> &'static str {
    match status {
        Status::Idle => "",
        Status::Preparing => tr("Checking retained dictations…"),
        Status::Running => tr("Analyzing dictation differences…"),
        Status::Ready => tr("Suggestions are ready to review."),
        Status::NoRecords => tr("No retained regular dictations in this range."),
        Status::NoDifferences => tr("Retained dictations had no usable text differences."),
        Status::NoCandidates => tr("No new hotwords found."),
        Status::HistoryError => tr("Hex could not read retained dictations."),
        Status::InvalidReply => tr("Hex could not verify the model response."),
        Status::Network => tr("The model service request failed."),
        Status::Timeout => tr("The model service timed out."),
        Status::Credentials => tr("Check the model service credentials in Output."),
        Status::SaveError => tr("Hex could not save the hotword review state."),
        Status::Canceled => tr("Analysis stopped because authorization or History changed."),
    }
}

pub(super) fn fixture(ui: &mut Ui, status: Status) {
    *ui = mac_fixture();
    ui.settings.labs.hotfix = true;
    ui.pane = Pane::Hotfix;
    let until = 1_796_000_000_000;
    let pending = if status == Status::Ready {
        vec![Candidate {
            id: 1,
            term: "RenderKit".into(),
            alias: "Render Kid".into(),
            caution: false,
            evidence: vec![4, 9],
            local: vec![10],
        }]
    } else {
        Vec::new()
    };
    let show_coverage = matches!(
        status,
        Status::Ready | Status::NoCandidates | Status::Network
    );
    ui.hotfix.adopt(Arc::new(View {
        target: Some(Target {
            url: "https://model.example/v1".into(),
            model: "text-model".into(),
        }),
        configured: true,
        busy: status == Status::Running,
        report: crate::hotfix::Report {
            status,
            coverage: show_coverage.then_some(Coverage {
                from: until - 7 * DAY,
                until,
                records: 12,
                available_from: Some(until - 4 * DAY),
                available_until: Some(until),
                sent_from: Some(until - 2 * DAY),
                sent_until: Some(until),
                samples: 5,
                limited: true,
            }),
            scheduled: status == Status::Network,
        },
        pending,
        ..View::default()
    }));
}

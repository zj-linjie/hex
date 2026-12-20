//! A catalog has no path to assistant execution. Only a copy press emits a request.
use super::{
    METRICS, Paint, Pane, Ui,
    controls::{self, ButtonKind, button},
    icons,
};
use crate::desktop::i18n::{tr, tr_fill};
use crate::voice_assistant::catalog::{
    self, Entry,
    Group::{self, *},
    Snapshot,
    probe::{self, Failure},
};
use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::TextInput;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct State {
    search: TextEdit,
    group: Group,
    expanded: bool,
    rows: Option<Result<Vec<Entry>, Failure>>,
    pending: Option<mpsc::Receiver<Result<Snapshot, Failure>>>,
    pub(super) refresh: bool,
    copied: Option<(String, Instant)>,
}

impl State {
    pub(super) fn clear(&mut self) -> bool {
        if self.search.preedit().is_some() || self.search.text.is_empty() {
            return false;
        }
        self.search.clear();
        true
    }
}

pub(super) fn poll(ui: &mut Ui) -> bool {
    if ui.pane != Pane::Pandadive {
        return false;
    }
    if ui.labs_open || !Pane::Pandadive.shown(ui) {
        ui.catalog = State::default();
        if !Pane::Pandadive.shown(ui) {
            ui.pane = Pane::VoiceAssistant;
            return true;
        }
        return false;
    }
    let live = ui.live();
    let state = &mut ui.catalog;
    let mut changed = false;
    if state
        .copied
        .as_ref()
        .is_some_and(|(_, time)| time.elapsed() >= Duration::from_secs(2))
    {
        state.copied = None;
        changed = true;
    }
    if let Some(rx) = &state.pending {
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return changed,
            Err(_) => Err(Failure::Read),
        };
        state.pending = None;
        state.rows = Some(result.map(|s| s.entries()));
        changed = true;
    }
    if live && (state.refresh || state.rows.is_none()) {
        state.refresh = false;
        let (tx, rx) = mpsc::channel();
        state.pending = Some(rx);
        let _ = std::thread::Builder::new()
            .name("pandadive-catalog".into())
            .spawn(move || {
                let _ = tx.send(probe::load());
            });
    }
    changed
}

pub(super) fn fixture(ui: &mut Ui, query: &str, expanded: bool) {
    ui.settings.labs.voice_assistant = true;
    ui.settings.labs.pandadive = true;
    ui.models = super::models::Models::fixture_pandadive();
    ui.settings.voice_assistant.pandadive_model = "opencode-go/example".into();
    ui.pane = Pane::Pandadive;
    ui.catalog = State {
        rows: Some(Ok(Snapshot::fixture().entries())),
        search: TextEdit::new(query),
        expanded,
        ..Default::default()
    };
}

pub(super) fn search(ui: &Ui, p: Paint) -> El {
    let hint = tr("Search apps or commands");
    let mut field = TextInput::new(&ui.catalog.search)
        .placeholder(hint)
        .width(Some(240.0))
        .leading_icon(p.k.glyph.search)
        .on_edit(|ui: &mut Ui| &mut ui.catalog.search)
        .on_key(|ui: &mut Ui, event, _| event.key == rune::Key::Escape && ui.catalog.clear());
    if !ui.catalog.search.text.is_empty() {
        field = field.clear_button().on_action(|ui: &mut Ui, tx: &mut Tx| {
            tx.settle();
            ui.catalog.search.clear();
        });
    }
    field.build(p.k).key("pandadive-search").label(hint)
}

fn item(ui: &Ui, p: Paint, e: &Entry) -> El {
    let mut label = col()
        .key("copy")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(&e.title)
                .key("title")
                .font(p.strong())
                .color(p.text())
                .wrap(),
        );
    if !e.blocked {
        label = label.child(
            text(&e.phrase)
                .key("example")
                .font(p.description())
                .color(p.muted())
                .wrap(),
        );
    }
    let mut detail = vec![];
    if e.icon_path.is_none() {
        detail.push(if e.approval {
            tr("Approval required")
        } else {
            tr("No approval")
        });
    }
    if !e.note.is_empty() {
        detail.push(&e.note)
    }
    if !detail.is_empty() {
        label = label.child(
            text(detail.join(" · "))
                .key("detail")
                .font(p.meta())
                .color(if e.blocked { p.warning() } else { p.muted() })
                .wrap(),
        );
    }
    let icon = e
        .icon_path
        .as_ref()
        .filter(|path| !path.as_os_str().is_empty())
        .and_then(|path| ui.modes.icon(path))
        .map(|pixels| super::modes::application_icon("app", &pixels, 24.0))
        .unwrap_or_else(|| {
            icons::tile(
                p,
                match e.group {
                    Apps => &icons::PANEL,
                    Music => &icons::MIC,
                    Work => &icons::CALENDAR,
                    _ => &icons::GLOBE,
                },
                32.0,
            )
        });
    let mut line = row()
        .key(&e.key)
        .role("group")
        .label(&e.title)
        .px(METRICS.row_px)
        .py(8.0)
        .min_h(METRICS.row_h_described)
        .gap(12.0)
        .center_y()
        .child(icon)
        .child(label);
    if !e.blocked {
        let key = e.key.clone();
        let phrase = e.phrase.clone();
        let copied = ui.catalog.copied.as_ref().is_some_and(|(id, _)| id == &key);
        line = line.child(
            button(
                p,
                &format!("{key}-copy"),
                if copied { tr("Copied") } else { tr("Copy") },
                ButtonKind::Secondary,
                move |ui, tx| {
                    tx.copy(phrase.clone());
                    ui.catalog.copied = Some((key.clone(), Instant::now()));
                },
            )
            .label(tr_fill("Copy command for {}", &e.title)),
        );
    }
    line
}

fn setup(p: Paint, message: &str, retry: bool) -> El {
    let action = if retry {
        button(
            p,
            "pandadive-retry",
            tr("Retry"),
            ButtonKind::Secondary,
            |ui, _| {
                ui.catalog.rows = None;
                ui.catalog.refresh = true;
            },
        )
    } else {
        button(
            p,
            "pandadive-settings",
            tr("Voice Assistant"),
            ButtonKind::Secondary,
            |ui, tx| ui.select_pane(Pane::VoiceAssistant, tx),
        )
    };
    controls::card(
        p,
        "preparation",
        vec![controls::described_row(
            p,
            "requirements",
            tr("Not ready"),
            Some((message.into(), p.muted())),
            action,
        )],
    )
}

pub(super) fn pane(ui: &Ui, p: Paint, cx: &rune::Cx<Ui>, layer: &mut Vec<El>) -> El {
    let state = &ui.catalog;
    let mut page = controls::page("pandadive")
        .pb(METRICS.section_gap)
        .gap(12.0);
    let model = &ui.settings.voice_assistant.pandadive_model;
    let known = ui.models.catalog();
    if !model.strip_prefix("opencode-go/").is_some_and(|id| {
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }) || known.is_some_and(|c| {
        !c.models
            .iter()
            .any(|m| m.provider == "opencode-go" && m.key == *model)
    }) {
        return page.child(setup(p, tr("Choose an available OpenCode Go model"), false));
    }
    let entries = match &state.rows {
        Some(Ok(entries)) => entries,
        Some(Err(failure)) => {
            return page.child(setup(
                p,
                match failure {
                    Failure::Update => tr("Install or update the PandaDive companion"),
                    Failure::Read => tr("Cannot read PandaDive capabilities"),
                },
                true,
            ));
        }
        None => {
            return page.child(controls::note(
                "loading",
                tr("Reading capabilities…"),
                p.muted(),
            ));
        }
    };
    let query = catalog::query(&state.search.text);
    let mut matches: Vec<_> = entries
        .iter()
        .filter_map(|e| e.rank(state.group, &query).map(|rank| (rank, e)))
        .collect();
    matches.sort_by_key(|(rank, _)| *rank);
    let (ready, blocked): (Vec<_>, Vec<_>) = matches
        .into_iter()
        .map(|(_, e)| e)
        .partition(|e| !e.blocked);
    let approvals = ready.iter().filter(|e| e.approval).count();
    let summary = if query.is_empty() {
        format!(
            "{} {}  ·  {} {}  ·  {} {}  ·  {} {}",
            tr("Try now"),
            ready.len(),
            tr("No approval"),
            ready.len() - approvals,
            tr("Approval required"),
            approvals,
            tr("Not ready"),
            blocked.len()
        )
    } else {
        tr_fill("{} matches", &(ready.len() + blocked.len()).to_string())
    };
    page = page.child(
        row()
            .key("summary")
            .px(METRICS.row_px)
            .gap(12.0)
            .center_y()
            .child(
                text(summary)
                    .font(p.description())
                    .color(p.text())
                    .grow(1.0)
                    .shrink()
                    .wrap(),
            )
            .child(
                text(if known.is_some() {
                    tr("Go connection unverified")
                } else {
                    tr("Model list unknown · Check Voice Assistant")
                })
                .font(p.meta())
                .color(p.muted())
                .shrink()
                .wrap(),
            ),
    );
    let mut chips = row().key("groups").gap(8.0).px(METRICS.row_px);
    let groups = [
        (Home, "all"),
        (Apps, "apps"),
        (Music, "music"),
        (System, "system"),
        (Work, "work"),
    ]
    .map(|(group, key)| {
        let count = entries
            .iter()
            .filter(|e| {
                !e.blocked && ((group == Home && !query.is_empty()) || e.rank(group, "").is_some())
            })
            .count();
        let selected = state.group == group;
        let name = if group == Home && !query.is_empty() {
            tr("All")
        } else {
            group.label()
        };
        let title = format!("{name}  {count}");
        let width = rune::text::measure(&title, &[], p.meta(), None).0 + 24.0;
        (group, key, selected, name, count, title, width)
    });
    let mut space = cx
        .layout_with("pandadive/groups", |r| r[2])
        .unwrap_or_default()
        - 2.0 * METRICS.row_px;
    let overflow = groups.iter().map(|g| g.6).sum::<f32>() > space && space > 0.0;
    if overflow {
        space -= rune::text::measure(tr("More"), &[], p.k.ty.ui, None).0 + 48.0;
        for g in &groups {
            if g.2 || g.0 == Home {
                space -= g.6;
            }
        }
    }
    let mut hidden = Vec::new();
    for (group, key, selected, name, count, title, width) in groups {
        if overflow && !selected && group != Home {
            if width > space {
                hidden.push((group, name, count));
                continue;
            }
            space -= width;
        }
        chips = chips.child(
            super::labs::store::chip_frame(p, selected)
                .key(format!("pandadive-chip-{key}"))
                .role("radio")
                .label(&title)
                .checked(selected)
                .child(text(title).font(p.meta()).color(if selected {
                    p.text()
                } else {
                    p.muted()
                }))
                .on_press_tx(move |ui: &mut Ui, tx: &mut Tx| {
                    tx.settle();
                    ui.catalog.group = group;
                }),
        );
    }
    if !hidden.is_empty() {
        chips = chips.child(super::labs::store::more_menu(
            ui,
            p,
            layer,
            "pandadive-more",
            hidden.into_iter(),
            |ui, group| ui.catalog.group = group,
        ));
    }
    page = page.child(chips);
    let mut list = col().key("results").gap(16.0).pb(METRICS.section_gap);
    if ready.is_empty() && blocked.is_empty() {
        list = list
            .child(controls::note(
                "empty",
                tr("No matching apps or commands"),
                p.muted(),
            ))
            .child(button(
                p,
                "pandadive-clear",
                tr("Clear search"),
                ButtonKind::Secondary,
                |ui, _| {
                    ui.catalog.search.clear();
                    ui.catalog.group = Home;
                },
            ));
    }
    let (apps, commands): (Vec<_>, Vec<_>) = ready.into_iter().partition(|e| e.group == Apps);
    if !commands.is_empty() {
        list = list.child(controls::section(
            p,
            "commands",
            tr("Voice commands"),
            commands.into_iter().map(|e| item(ui, p, e)).collect(),
        ));
    }
    if !apps.is_empty() {
        let mut grid = col()
            .key("apps")
            .gap(8.0)
            .child(p.section_label(tr("Open apps")).mx(METRICS.row_px));
        for (i, pair) in apps.chunks(2).enumerate() {
            grid = grid.child(
                row()
                    .key(format!("pair-{i}"))
                    .gap(8.0)
                    .equal_columns(2)
                    .items_stretch()
                    .children(pair.iter().map(|e| {
                        controls::raised(p, &format!("card-{}", e.key))
                            .min_w(0.0)
                            .child(item(ui, p, e))
                    })),
            );
        }
        list = list.child(grid);
    }
    if !blocked.is_empty() {
        if query.is_empty() {
            let label = if state.expanded {
                tr("Hide unavailable").to_owned()
            } else {
                tr_fill("Show {} unavailable", &blocked.len().to_string())
            };
            list = list.child(button(
                p,
                "pandadive-unavailable",
                &label,
                ButtonKind::Secondary,
                |ui, _| ui.catalog.expanded = !ui.catalog.expanded,
            ));
        }
        if !query.is_empty() || state.expanded {
            list = list.child(controls::section(
                p,
                "blocked",
                tr("Unavailable commands"),
                blocked.into_iter().map(|e| item(ui, p, e)).collect(),
            ));
        }
    }
    page.grow(1.0)
        .shrink()
        .min_h(0.0)
        .child(super::scroll_body(p.k, "pandadive-scroll", list))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rune_ui::accessibility_tests::runtime;
    use rune::{Key, KeyEvent, Mods, accesskit::Action};

    #[test]
    fn pandadive_sidebar_search_and_copy_are_read_only() {
        let mut rt = runtime("mac-pandadive");
        crate::desktop::i18n::apply(Some("zh"));
        assert!(rt.accessibility_action("nav-pandadive", Action::Click, None));
        rt.frame(0.0);
        assert_eq!(rt.state.pane, Pane::Pandadive);
        assert!(rt.state.catalog.pending.is_none());
        rt.update(|ui, _| ui.catalog.rows = Some(Ok(Snapshot::fixture().entries())));
        rt.frame(0.0);
        assert!(rt.find("pandadive-control-song").is_none());
        let (x, y) = rt.find("pandadive-search/value/input").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.key(KeyEvent {
            key: Key::Text("网易云".into()),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.catalog.search.text, "网易云");
        assert!(rt.find("pandadive-control-song").is_some());
        assert!(rt.find("pandadive-control-song-copy").is_none());
        assert!(rt.copy_request.is_none());
        assert!(rt.accessibility_action(
            "pandadive-app-com.netease.163music-copy",
            Action::Click,
            None
        ));
        rt.frame(0.0);
        assert_eq!(rt.copy_request.as_deref(), Some("打开网易云音乐"));
        assert_eq!(rt.state.saved, 0);
        assert!(rt.state.catalog.pending.is_none());
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.catalog.search.text.is_empty());
        assert!(rt.accessibility_action("pandadive-chip-work", Action::Click, None));
        rt.frame(0.0);
        assert!(rt.find("pandadive-control-calendar_events-copy").is_some());
        assert!(rt.find("pandadive-app-com.netease.163music-copy").is_none());
        rt.update(|ui, _| ui.settings.labs.pandadive = false);
        rt.frame(0.0);
        assert_eq!(rt.state.pane, Pane::VoiceAssistant);
        assert!(rt.find("nav-pandadive").is_none());
        assert!(rt.state.catalog.search.text.is_empty());
    }

    #[test]
    fn pandadive_preparation_and_gate() {
        let mut rt = runtime("mac-pandadive-catalog");
        rt.update(|ui, _| {
            ui.settings.voice_assistant.pandadive_model = "opencode-go/missing".to_owned()
        });
        rt.frame(0.0);
        assert!(rt.find("pandadive-settings").is_some());
        assert!(rt.find("pandadive-control-system_info-copy").is_none());
        rt.update(|ui, _| {
            ui.settings.voice_assistant.pandadive_model = "opencode-go/example".to_owned();
            ui.catalog.rows = Some(Err(Failure::Update));
        });
        rt.frame(0.0);
        assert!(rt.find("pandadive-retry").is_some());
        rt.update(|ui, _| ui.settings.labs.voice_assistant = false);
        rt.frame(0.0);
        assert_eq!(rt.state.pane, Pane::VoiceAssistant);
        assert!(rt.find("nav-pandadive").is_none());
        assert!(rt.copy_request.is_none());
    }
}

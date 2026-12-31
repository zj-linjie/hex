use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;
use crate::app_settings::AppSettings;
use crate::control::{ControlCommand, edit_vocabulary};
use crate::dictation::vocabulary::VocabularyEntry;
use crate::history::{HistoryDraft, HistoryKind, HistoryStore};

fn draft(raw: &str, final_text: &str) -> HistoryDraft {
    HistoryDraft {
        kind: HistoryKind::Dictation,
        raw_text: raw.into(),
        final_text: final_text.into(),
        application: Some("PRIVATE APPLICATION MARKER".into()),
        processing: None,
        audio_ms: 0,
        inference_ms: 0,
        total_ms: 0,
        recording: None,
        model: Some("PRIVATE SPEECH MODEL".into()),
    }
}

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("hex-hotfix-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn wait(runtime: &mut Runtime, now: u64, ready: impl Fn(&View) -> bool) -> View {
    let start = Instant::now();
    loop {
        let view = runtime.tick(now, HistoryRetention::Forever);
        if ready(&view) {
            return view;
        }
        assert!(start.elapsed() < Duration::from_secs(8), "{view:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn settings(dir: &Path, url: &str, model: &str, enabled: bool) {
    let path = dir.join("settings.json");
    let mut settings = AppSettings::read_from(&path).unwrap().0;
    settings.history_retention = HistoryRetention::Forever;
    settings.labs.hotfix = enabled;
    let target = &mut settings
        .dictation_processing
        .default_mode
        .post_processing
        .compatible;
    target.base_url = url.into();
    target.model = model.into();
    target.credential_path.clear();
    fs::write(path, serde_json::to_vec(&settings).unwrap()).unwrap();
    settings_applied(&settings);
}

fn suggestions(term: &str, alias: &str, samples: &[usize], caution: bool) -> Value {
    json!({"candidates": [{"term":term,"alias":alias,"samples":samples,"caution":caution}]})
}

type Exchange = (String, Value, mpsc::Sender<(u16, Value)>);

fn service() -> (String, Receiver<Exchange>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (requests, received) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            stream
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut route = String::new();
            reader.read_line(&mut route).unwrap();
            let mut size = None;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some((key, value)) = line.split_once(':')
                    && key.eq_ignore_ascii_case("content-length")
                {
                    size = Some(value.trim().parse().unwrap());
                }
            }
            let mut bytes = vec![0; size.expect("request length")];
            reader.read_exact(&mut bytes).unwrap();
            let body = serde_json::from_slice(&bytes).unwrap();
            let (send, reply) = mpsc::channel::<(u16, Value)>();
            if requests.send((route, body, send)).is_err() {
                break;
            }
            let Ok((code, result)) = reply.recv_timeout(Duration::from_secs(5)) else {
                break;
            };
            let response = json!({"choices":[{"message":{"content": result.to_string()},"finish_reason":"stop"}]}).to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {code} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            );
        }
    });
    (url, received)
}

fn payload((route, body, _): &Exchange, model: &str) -> (String, Vec<Value>) {
    assert!(route.starts_with("POST /v1/chat/completions HTTP/1.1"));
    assert_eq!(body["model"], model);
    let prompt = body["messages"][0]["content"].as_str().unwrap();
    let (_, samples) = prompt.split_once('\n').unwrap();
    (prompt.to_owned(), serde_json::from_str(samples).unwrap())
}

#[test]
fn manual_and_due_runs_use_one_worker_and_review_the_shared_vocabulary() {
    let folder = TestDir::new();
    let dir = folder.0.as_path();
    let path = dir.join("settings.json");
    let history_path = dir.join("history.json");
    let (url, requests) = service();
    let (other_url, other_requests) = service();
    let start = history::now_ms() - 20 * DAY;
    let retention = HistoryRetention::Forever;
    let mut history = HistoryStore::open(history_path.clone(), retention, start);
    let id = history
        .record(
            draft(
                "INTERNAL_PREFIX 用 Render Kid 查看",
                "INTERNAL_PREFIX 用 RenderKit 查看。",
            ),
            start - DAY,
        )
        .unwrap()
        .unwrap();
    let mut voice_action = draft("Private Voice", "PrivateVoice");
    voice_action.kind = HistoryKind::VoiceAction;
    history.record(voice_action, start - DAY).unwrap();
    let mut runtime = Runtime::open(dir, None);

    settings(dir, &url, "model-one", false);
    runtime.tick(start, retention);
    runtime.handle(Command::Prepare(start - 7 * DAY..=start), start, retention);
    assert!(runtime.active.is_none());
    assert!(!runtime.path.exists());

    settings(dir, &url, "model-one", true);
    runtime.tick(start, retention);
    runtime.handle(Command::Prepare(start - 7 * DAY..=start), start, retention);
    let preview = wait(&mut runtime, start, |view| view.preview.is_some())
        .preview
        .unwrap();
    assert_eq!(preview.coverage.records, 1);
    assert_eq!(preview.coverage.samples, 1);
    runtime.handle(Command::CancelPreview, start, retention);
    runtime.handle(Command::Confirm(preview.id), start, retention);
    assert!(requests.try_recv().is_err());

    runtime.handle(Command::Prepare(start - 7 * DAY..=start), start, retention);
    let preview = wait(&mut runtime, start, |view| view.preview.is_some())
        .preview
        .unwrap();
    runtime.handle(Command::Confirm(preview.id), start, retention);
    runtime.handle(Command::Confirm(preview.id), start, retention);
    let exchange = requests.recv_timeout(Duration::from_secs(5)).unwrap();
    let (prompt, samples) = payload(&exchange, "model-one");
    assert!(!prompt.contains("INTERNAL_PREFIX"));
    assert!(!prompt.contains("PRIVATE"));
    assert_eq!(
        samples,
        vec![json!({"number":1,"before":"Render Kid","after":"RenderKit"})]
    );
    exchange
        .2
        .send((
            200,
            suggestions("RenderKit", "Render Kid", &[1, 1, 500], false),
        ))
        .unwrap();
    let ready = wait(&mut runtime, start, |view| {
        view.report.status == Status::Ready
    });
    assert!(ready.schedule.is_none());
    assert!(requests.try_recv().is_err());
    assert_eq!(ready.pending[0].evidence, vec![id]);
    assert_eq!(AppSettings::read_from(&path).unwrap().0.vocabulary.len(), 0);

    let command = ControlCommand::VocabularyAdd {
        term: "renderKIT".into(),
        sounds_like: vec!["render kid".into()],
    };
    let (reply, _) =
        AppSettings::edit_vocabulary_at(&path, |entries| edit_vocabulary(entries, &command))
            .unwrap();
    reply.unwrap();
    runtime.handle(
        Command::Save(vec![Edit {
            id: ready.pending[0].id,
            term: "RenderKit".into(),
            alias: "Render Kid".into(),
        }]),
        start,
        retention,
    );
    let view = runtime.tick(start, retention);
    assert_eq!(view.saved[0].outcome, SaveOutcome::Exists);
    assert!(view.pending.is_empty());
    let list = AppSettings::read_from(&path).unwrap().0.vocabulary;
    assert_eq!(
        list,
        vec![VocabularyEntry {
            term: "renderKIT".into(),
            sounds_like: vec!["render kid".into()]
        }]
    );

    runtime.handle(
        Command::Authorize {
            days: 3,
            epoch: view.epoch,
        },
        start,
        retention,
    );
    let first = start + 3 * DAY;
    assert_eq!(
        runtime.tick(first - 1, retention).schedule.unwrap().next,
        first
    );
    assert!(requests.try_recv().is_err());
    history
        .record(draft("我用 Build Kitt", "我用 BuildKit。"), start + DAY)
        .unwrap();
    let mut runtime = Runtime::open(dir, None);
    let wake = start + 8 * DAY;
    assert!(runtime.tick(wake, retention).busy);
    let exchange = requests.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(payload(&exchange, "model-one").1.len(), 1);
    exchange.2.send((502, json!({}))).unwrap();
    let failed = wait(&mut runtime, wake, |view| {
        view.report.status == Status::Network
    });
    let plan = failed.schedule.unwrap();
    assert_eq!(plan.next, start + 9 * DAY);
    assert_eq!(plan.cursor, start);
    assert!(requests.try_recv().is_err());
    runtime.handle(Command::Retry, wake, retention);
    runtime.tick(wake, retention);
    let bogus = requests.recv_timeout(Duration::from_secs(5)).unwrap();
    bogus
        .2
        .send((200, suggestions("Invented", "Unrelated", &[999], false)))
        .unwrap();
    let unverifiable = wait(&mut runtime, wake, |view| {
        view.report.status == Status::InvalidReply
    });
    assert_eq!(unverifiable.schedule.unwrap().cursor, start);
    runtime.handle(Command::Retry, wake, retention);
    runtime.tick(wake, retention);
    let exchange = requests.recv_timeout(Duration::from_secs(5)).unwrap();
    exchange
        .2
        .send((200, suggestions("BuildKit", "Build Kitt", &[1], false)))
        .unwrap();
    let view = wait(&mut runtime, wake, |view| {
        view.report.status == Status::Ready
    });
    let plan = view.schedule.unwrap();
    assert_eq!(plan.cursor, wake);
    assert_eq!(plan.next, start + 9 * DAY);
    assert_eq!(view.pending[0].term, "BuildKit");
    runtime.handle(Command::Prepare(start..=wake), wake, retention);
    let preview = wait(&mut runtime, wake, |view| view.preview.is_some())
        .preview
        .unwrap();
    runtime.handle(Command::Confirm(preview.id), wake, retention);
    requests
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .2
        .send((200, json!({"candidates":[]})))
        .unwrap();
    let manual = wait(&mut runtime, wake, |view| {
        view.report.status == Status::NoCandidates
    });
    assert_eq!(manual.schedule.unwrap(), plan);

    // A scheduled request that is already in flight may finish, but a
    // revocation prevents its result from entering the queue.
    history
        .record(
            draft("及时通知 Parcel Kid", "及时通知 ParcelKit。"),
            wake + 100,
        )
        .unwrap();
    runtime.tick(plan.next, retention);
    let exchange = requests.recv_timeout(Duration::from_secs(5)).unwrap();
    runtime.handle(Command::Revoke, plan.next, retention);
    exchange
        .2
        .send((200, suggestions("ParcelKit", "Parcel Kid", &[1], false)))
        .unwrap();
    let canceled = wait(&mut runtime, plan.next, |view| !view.busy);
    assert!(canceled.schedule.is_none());
    assert_eq!(canceled.pending.len(), 1);
    assert_eq!(canceled.pending[0].term, "BuildKit");

    runtime.handle(
        Command::Authorize {
            days: 3,
            epoch: canceled.epoch,
        },
        plan.next,
        retention,
    );
    let mut runtime = Runtime::open(dir, None);
    settings(dir, &other_url, "model-two", true);
    let paused = runtime.tick(plan.next + 4 * DAY, retention);
    assert!(paused.schedule.unwrap().paused);
    assert!(other_requests.try_recv().is_err());
    settings(dir, &url, "model-one", true);
    assert!(
        runtime
            .tick(plan.next + 4 * DAY, retention)
            .schedule
            .unwrap()
            .paused
    );

    // Simulate a failure replacing the state file while its stale bytes and
    // the grant file remain available. Restart must fail closed.
    let reauth = runtime.tick(plan.next + 4 * DAY, retention);
    let reauth_at = plan.next + 4 * DAY;
    runtime.handle(
        Command::Authorize {
            days: 3,
            epoch: reauth.epoch,
        },
        reauth_at,
        retention,
    );
    let scheduled = runtime.tick(reauth_at, retention).schedule.unwrap();
    assert!(!scheduled.paused);
    let state_path = runtime.path.clone();
    let backup = state_path.with_extension("backup");
    fs::rename(&state_path, &backup).unwrap();
    fs::create_dir(&state_path).unwrap();
    runtime.handle(Command::Revoke, reauth_at, retention);
    assert!(runtime.tick(reauth_at, retention).revocation_pending);
    assert!(!grant::matches(
        &runtime.grant_path,
        scheduled.authorization
    ));
    fs::remove_dir(&state_path).unwrap();
    fs::rename(&backup, &state_path).unwrap();
    let mut runtime = Runtime::open(dir, None);
    let reopened = runtime.tick(scheduled.next, retention);
    assert!(reopened.schedule.unwrap().paused);
    assert!(requests.try_recv().is_err());

    history.clear().unwrap();
    let cleared = runtime.tick(plan.next + 4 * DAY + 60_000, retention);
    assert!(cleared.pending.is_empty());
    assert!(Saved::load(&runtime.path).unwrap().pending.is_empty());
}

#[test]
fn punctuation_rewrites_fabricated_evidence_and_unrelated_samples_do_not_join() {
    let samples = vec![
        analysis::Sample {
            number: 1,
            history_id: 11,
            before: "Render Kid".into(),
            after: "RenderKit".into(),
        },
        analysis::Sample {
            number: 2,
            history_id: 11,
            before: "Render Kid".into(),
            after: "RenderKit".into(),
        },
        analysis::Sample {
            number: 3,
            history_id: 12,
            before: "new tone".into(),
            after: "Newton".into(),
        },
    ];
    let reply = json!({"candidates":[
        {"term":"RenderKit","alias":"Render Kid","samples":[1,2,3,4],"caution":false},
        {"term":"Invented","alias":null,"samples":[1],"caution":false},
        {"term":"Newton","alias":"Made up","samples":[3],"caution":false},
        {"term":"Newton","alias":null,"samples":[3],"caution":true}
    ]});
    let validated = analysis::validate(&reply.to_string(), &samples).unwrap();
    assert_eq!(validated.len(), 2);
    assert_eq!(validated[0].evidence, vec![11]);
    assert_eq!(validated[1].evidence, vec![12]);
    assert!(validated[1].alias.is_empty());
    assert_eq!(
        analysis::validate("{bad", &samples),
        Err(Status::InvalidReply)
    );
}

#[test]
fn terms_inside_longer_changed_spans_keep_their_evidence() {
    let samples = vec![
        analysis::Sample {
            number: 1,
            history_id: 11,
            before: "Open Code，那个".into(),
            after: "OpenCode 的".into(),
        },
        analysis::Sample {
            number: 2,
            history_id: 12,
            before: "P一".into(),
            after: "P1".into(),
        },
    ];
    let reply = json!({"candidates":[
        {"term":"OpenCode","alias":"Open Code","samples":[1],"caution":false},
        {"term":"Code","alias":"Open Code","samples":[1],"caution":false},
        {"term":"P1","alias":"P一","samples":[2],"caution":false}
    ]});
    let validated = analysis::validate(&reply.to_string(), &samples).unwrap();
    assert_eq!(validated.len(), 2);
    assert_eq!(validated[0].term, "OpenCode");
    assert_eq!(validated[0].alias, "Open Code");
    assert_eq!(validated[0].evidence, [11]);
    assert_eq!(validated[1].term, "P1");
    assert_eq!(validated[1].evidence, [12]);

    let source = entry(
        11,
        0,
        "我们看 Open Code，那个模型",
        "我们看 OpenCode 的模型",
    );
    assert_eq!(
        analysis::recorded_evidence(&source, &validated[0]),
        Some(("Open Code，那个".into(), "OpenCode 的".into()))
    );
    let partial = Candidate {
        term: "Code".into(),
        alias: "Open Code".into(),
        ..validated[0].clone()
    };
    assert_eq!(analysis::recorded_evidence(&source, &partial), None);

    let ungrounded =
        json!({"candidates":[{"term":"Code","alias":null,"samples":[1],"caution":false}]});
    assert_eq!(
        analysis::validate(&ungrounded.to_string(), &samples),
        Err(Status::InvalidReply)
    );
}

fn entry(id: u64, timestamp_ms: u64, raw: &str, after: &str) -> HistoryEntry {
    serde_json::from_value(json!({
        "id": id,
        "timestamp_ms": timestamp_ms,
        "kind": "dictation",
        "raw_text": raw,
        "final_text": after
    }))
    .unwrap()
}

#[test]
fn history_coverage_filters_cancelled_and_unchanged_and_caps_the_wire_payload() {
    let now = 20 * DAY;
    let mut entries: Vec<_> = (1_u64..=66)
        .map(|id| entry(id, now - id * 1000, "观察 Render Kid", "观察 RenderKit！"))
        .collect();
    entries.push(entry(99, now - 66_500, "hello world!", "Hello, world."));
    let mut cancelled = entry(100, now - 200, "very private", "Not a dictation");
    cancelled.cancelled = true;
    entries.push(cancelled);
    entries.push(entry(101, now - 8 * DAY, "Out side", "Outside"));
    let (coverage, samples) = analysis::compare(entries, HistoryRetention::Week, 0..=now);
    assert_eq!(coverage.records, 67);
    assert_eq!(coverage.samples, 64);
    assert_eq!(coverage.sent_until, Some(now - 1000));
    assert_eq!(coverage.sent_from, Some(now - 64_000));
    assert_eq!(coverage.available_from, Some(now - 66_500));
    assert!(coverage.limited);
    assert!(
        samples
            .iter()
            .all(|sample| sample.before == "Render Kid" && sample.after == "RenderKit")
    );
}

#[test]
fn excludes_clipboard_insertions_and_unrelated_rewrites_before_building_the_request() {
    let now = 20 * DAY;
    let entries = vec![
        entry(
            1,
            now - 1,
            "please paste my clipboard now",
            "please paste \"SYNTHETICPRIVATE123\" now",
        ),
        entry(
            2,
            now - 2,
            "The shipment arrives tomorrow",
            "Please plan for the scheduled delivery",
        ),
        entry(3, now - 3, "使用 Render Kid", "使用 RenderKit"),
    ];
    let (coverage, samples) = analysis::compare(entries, HistoryRetention::Forever, 0..=now);
    assert_eq!(coverage.records, 3);
    assert_eq!(coverage.samples, 1);
    let request = analysis::prompt(&samples);
    assert!(!request.contains("SYNTHETICPRIVATE123"));
    assert!(!request.contains("shipment"));
    assert_eq!(samples[0].after, "RenderKit");
}

#[test]
fn review_refuses_ambiguous_aliases_and_can_add_the_term_alone() {
    let original = Candidate {
        id: 1,
        term: "Coffey".into(),
        alias: "Coffee".into(),
        caution: false,
        evidence: vec![1],
        local: vec![],
    };
    let mut list = Vec::new();
    let second = Candidate {
        id: 2,
        term: "BetaKit".into(),
        alias: String::new(),
        ..original.clone()
    };
    let alias_edit = Edit {
        id: 1,
        term: "AlphaKit".into(),
        alias: "BetaKit".into(),
    };
    assert_eq!(
        review::apply_edit(&mut list, &[second], &original, &alias_edit),
        SaveOutcome::Ambiguous
    );
    assert!(list.is_empty());
    let mut edit = Edit {
        id: 1,
        term: original.term.clone(),
        alias: original.alias.clone(),
    };
    assert_eq!(
        review::apply_edit(&mut list, &[], &original, &edit),
        SaveOutcome::Ambiguous
    );
    assert!(list.is_empty());
    edit.alias.clear();
    assert_eq!(
        review::apply_edit(&mut list, &[], &original, &edit),
        SaveOutcome::Added
    );
    assert_eq!(
        review::apply_edit(&mut list, &[], &original, &edit),
        SaveOutcome::Exists
    );
}

#[test]
fn go_changes_the_analysis_grant_without_reading_the_direct_credential() {
    let mut settings = AppSettings::default();
    settings.labs.hotfix = true;
    let direct = &mut settings
        .dictation_processing
        .default_mode
        .post_processing
        .compatible;
    direct.base_url = "https://example.test/v1".into();
    direct.model = "original".into();
    direct.credential_path = "/missing".into();
    let original = Config::from(&settings).unwrap();
    assert!(original.credential().is_err());
    settings.labs.opencode_go = true;
    let go = Config::from(&settings).unwrap();
    assert_ne!(go.binding(), original.binding());
    assert!(go.configured());
    assert_eq!(go.credential().unwrap(), None);
    assert_eq!(go.target.model, "deepseek-v4.1-flash-fast");
    settings.labs.opencode_go = false;
    assert_eq!(Config::from(&settings).unwrap(), original);
}

#[test]
fn local_corrections_require_both_labs_survive_restart_and_save_only_on_review() {
    use crate::dictation::correction_terms::learned_terms;
    let dir = TestDir::new();
    let now = history::now_ms();
    let retention = HistoryRetention::Forever;
    let path = dir.0.join("settings.json");
    let mut store = HistoryStore::open(dir.0.join("history.json"), retention, now);
    let before = "private context 打开render kit";
    let id = store.record(draft(before, before), now).unwrap().unwrap();
    let other = store
        .record(draft("other", "prerender kitchen"), now)
        .unwrap()
        .unwrap();
    let terms = learned_terms(before, before, "private context 打开RenderKit", &[]);
    assert_eq!(terms.len(), 1);
    settings(&dir.0, "", "", true);
    let mut config = AppSettings::read_from(&path).unwrap().0;
    let mut runtime = Runtime::open(&dir.0, None);
    for (hotfix, learn) in [(false, true), (false, false), (true, false), (true, true)] {
        config.labs.hotfix = hotfix;
        config.labs.learn_from_corrections = learn;
        fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        crate::labs::apply(&config.labs);
        settings_applied(&config);
        assert_eq!(crate::labs::learn_from_corrections(), hotfix && learn);
        runtime.tick(now, retention);
        runtime.handle(
            Command::Learn {
                id: other,
                epoch: learning_epoch().unwrap_or_default(),
                terms: terms.clone(),
            },
            now,
            retention,
        );
        assert!(runtime.tick(now, retention).pending.is_empty());
        runtime.handle(
            Command::Learn {
                id,
                epoch: learning_epoch().unwrap_or_default(),
                terms: terms.clone(),
            },
            now,
            retention,
        );
        assert_eq!(
            runtime.tick(now, retention).pending.len(),
            usize::from(hotfix && learn)
        );
    }
    let pending = fs::read_to_string(&runtime.path).unwrap();
    assert!(!pending.contains("private context"));
    assert!(!pending.contains("PRIVATE APPLICATION"));
    let mut runtime = Runtime::open(&dir.0, None);
    runtime.handle(
        Command::Learn {
            id,
            epoch: learning_epoch().unwrap_or_default(),
            terms: terms.clone(),
        },
        now,
        retention,
    );
    let view = runtime.tick(now, retention);
    assert!(!view.busy && view.schedule.is_none());
    assert_eq!(view.pending.len(), 1);
    let row = &view.pending[0];
    assert_eq!(row.local, [id]);
    assert_eq!(row.count(), 1);
    runtime.handle(Command::Evidence(row.id), now, retention);
    let examples = runtime.tick(now, retention).evidence.unwrap().1;
    assert!(examples[0].local);
    assert_eq!(examples[0].before, "render kit");
    runtime.handle(Command::Remove(row.id), now, retention);
    assert!(runtime.tick(now, retention).pending.is_empty());
    let mut raw = draft("private context 打开RenderKit", before);
    raw.kind = HistoryKind::Raw;
    let next = store.record(raw, now).unwrap().unwrap();
    let raw_entries = history::read_snapshot(&dir.0.join("history.json")).unwrap();
    let mut control = raw_entries
        .iter()
        .find(|entry| entry.id == next)
        .unwrap()
        .clone();
    control.kind = HistoryKind::Dictation;
    assert_eq!(
        analysis::compare(vec![control], retention, 0..=now).1.len(),
        1
    );
    let (coverage, samples) = analysis::compare(raw_entries, retention, 0..=now);
    assert_eq!(coverage.records, 2);
    assert!(samples.is_empty());
    let old_epoch = learning_epoch().unwrap();
    config.history_retention = HistoryRetention::Off;
    settings_applied(&config);
    assert!(learning_epoch().is_none());
    config.history_retention = retention;
    settings_applied(&config);
    runtime.handle(
        Command::Learn {
            id: next,
            epoch: old_epoch,
            terms: terms.clone(),
        },
        now,
        retention,
    );
    assert!(runtime.tick(now, retention).pending.is_empty());
    runtime.handle(
        Command::Learn {
            id: next,
            epoch: learning_epoch().unwrap(),
            terms,
        },
        now,
        retention,
    );
    let view = runtime.tick(now, retention);
    let row = &view.pending[0];
    assert!(
        AppSettings::read_from(&path)
            .unwrap()
            .0
            .vocabulary
            .is_empty()
    );
    runtime.handle(
        Command::Save(vec![Edit {
            id: row.id,
            term: row.term.clone(),
            alias: row.alias.clone(),
        }]),
        now,
        retention,
    );
    assert_eq!(
        runtime.tick(now, retention).saved[0].outcome,
        SaveOutcome::Added
    );
    assert_eq!(
        AppSettings::read_from(&path).unwrap().0.vocabulary,
        [VocabularyEntry {
            term: "RenderKit".into(),
            sounds_like: vec!["render kit".into()]
        }]
    );
    assert!(
        Runtime::open(&dir.0, None)
            .tick(now, retention)
            .pending
            .is_empty()
    );
}

#[test]
fn old_ai_queue_merges_local_ids_once_and_prunes_sources_independently() {
    let dir = TestDir::new();
    let now = history::now_ms();
    let retention = HistoryRetention::Forever;
    settings(&dir.0, "", "", true);
    let mut store = HistoryStore::open(dir.0.join("history.json"), retention, now);
    let id = store
        .record(
            draft("Render Kid and Render Kid", "RenderKit and Render Kid"),
            now,
        )
        .unwrap()
        .unwrap();
    let second = store
        .record(draft("Render Kid", "Render Kid"), now)
        .unwrap()
        .unwrap();
    let state = json!({"version":1,"next_id":2,"pending":[{"id":1,"term":"RenderKit","alias":"Render Kid","caution":false,"evidence":[id]}],"schedule":null,"report":Report::default()});
    fs::write(dir.0.join("hotword-corrections.json"), state.to_string()).unwrap();
    let mut runtime = Runtime::open(&dir.0, None);
    assert_eq!(runtime.tick(now, retention).pending[0].evidence, [id]);
    for record in [id, second, id] {
        runtime.learn(
            record,
            vec![crate::dictation::correction_terms::Correction {
                term: "RenderKit".into(),
                alias: "Render Kid".into(),
            }],
        );
    }
    let view = runtime.tick(now, retention);
    assert_eq!(view.pending.len(), 1);
    assert_eq!(view.pending[0].count(), 2);
    assert_eq!(view.pending[0].local, [id, second]);
    runtime.handle(Command::Evidence(1), now, retention);
    assert_eq!(runtime.tick(now, retention).evidence.unwrap().1.len(), 2);
    store.delete(id).unwrap();
    let view = runtime.tick(now + 60_000, retention);
    assert!(view.pending[0].evidence.is_empty());
    assert_eq!(view.pending[0].local, [second]);
    store.delete(second).unwrap();
    runtime.handle(
        Command::Save(vec![Edit {
            id: 1,
            term: "RenderKit".into(),
            alias: "Render Kid".into(),
        }]),
        now,
        retention,
    );
    let view = runtime.tick(now + 120_000, retention);
    assert!(view.pending.is_empty());
    assert_eq!(view.saved[0].outcome, SaveOutcome::EvidenceGone);
    assert!(
        AppSettings::read_from(&dir.0.join("settings.json"))
            .unwrap()
            .0
            .vocabulary
            .is_empty()
    );
}

#[test]
fn local_queue_capacity_and_expiry_do_not_change_the_vocabulary() {
    use crate::dictation::correction_terms::Correction;
    let dir = TestDir::new();
    let now = history::now_ms();
    let retention = HistoryRetention::Forever;
    settings(&dir.0, "", "", true);
    let mut store = HistoryStore::open(dir.0.join("history.json"), retention, now);
    let id = store
        .record(draft("Old Name", "Old Name"), now)
        .unwrap()
        .unwrap();
    let mut runtime = Runtime::open(&dir.0, None);
    runtime.tick(now, retention);
    runtime.learn(
        id,
        (0..=MAX_PENDING)
            .map(|i| Correction {
                term: format!("Project{i}"),
                alias: "Old Name".into(),
            })
            .collect(),
    );
    let view = runtime.tick(now, retention);
    assert_eq!(view.pending.len(), MAX_PENDING);
    assert_eq!(view.ambiguous.len(), MAX_PENDING);
    assert!(
        !view
            .pending
            .iter()
            .any(|c| c.term == format!("Project{MAX_PENDING}"))
    );
    let edits = view.pending[..2]
        .iter()
        .map(|row| Edit {
            id: row.id,
            term: row.term.clone(),
            alias: "Other Name".into(),
        })
        .collect();
    runtime.handle(Command::Save(edits), now, retention);
    let view = runtime.tick(now, retention);
    assert_eq!(view.saved.len(), 2);
    assert!(
        view.saved
            .iter()
            .all(|result| result.outcome == SaveOutcome::Ambiguous)
    );
    assert!(
        runtime
            .tick(now + 2 * DAY, HistoryRetention::Day)
            .pending
            .is_empty()
    );
    assert!(
        AppSettings::read_from(&dir.0.join("settings.json"))
            .unwrap()
            .0
            .vocabulary
            .is_empty()
    );
}

#[test]
fn queue_write_failure_never_falls_back_to_vocabulary() {
    let dir = TestDir::new();
    let now = history::now_ms();
    settings(&dir.0, "", "", true);
    let retention = HistoryRetention::Forever;
    let mut store = HistoryStore::open(dir.0.join("history.json"), retention, now);
    let id = store
        .record(draft("Render Kid", "Render Kid"), now)
        .unwrap()
        .unwrap();
    let mut runtime = Runtime::open(&dir.0, None);
    runtime.tick(now, retention);
    fs::create_dir(&runtime.path).unwrap();
    runtime.learn(
        id,
        vec![crate::dictation::correction_terms::Correction {
            term: "RenderKit".into(),
            alias: "Render Kid".into(),
        }],
    );
    let view = runtime.tick(now, retention);
    assert_eq!(view.report.status, Status::SaveError);
    assert!(view.pending.is_empty());
    assert!(
        AppSettings::read_from(&dir.0.join("settings.json"))
            .unwrap()
            .0
            .vocabulary
            .is_empty()
    );

    fs::remove_dir(&runtime.path).unwrap();
    runtime.learn(
        id,
        vec![crate::dictation::correction_terms::Correction {
            term: "RenderKit".into(),
            alias: "Render Kid".into(),
        }],
    );
    assert_eq!(runtime.tick(now, retention).pending.len(), 1);
    store.clear().unwrap();
    let file = runtime.path.clone();
    runtime.path = dir.0.clone(); // a directory cannot be replaced with a file
    assert!(runtime.tick(now + 60_000, retention).pending.is_empty());
    assert_eq!(Saved::load(&file).unwrap().pending.len(), 1);
    runtime.path = file;
    runtime.tick(now + 120_000, retention);
    assert!(Saved::load(&runtime.path).unwrap().pending.is_empty());
}

//! One single-use task. Hex owns the registered OpenCode connection.
//! The companion owns PandaDive's tool loop and approvals.
use super::*;
use crate::dictation::processor::{Model, ModelCatalog, generate_text_with, load_model_catalog};
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};

pub(super) static MODEL: Mutex<Option<String>> = Mutex::new(None);

const PROTOCOL: u64 = 2;
const MAX_FRAME: usize = 131_072;
const MAX_SEND: usize = 1_048_576;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const TURN_TIMEOUT: Duration = Duration::from_secs(180);
const CANCEL_ACK_TIMEOUT: Duration = Duration::from_secs(3);
static SESSION: Mutex<Option<Arc<Session>>> = Mutex::new(None);
static NEXT_TURN: AtomicU64 = AtomicU64::new(1);
static AUTO_SHOW: AtomicBool = AtomicBool::new(false);

/// Tells the resident companion whether right-Option tasks should reveal the
/// panel automatically. Sent to a live session and remembered for the next
/// spawn. Off, tasks run hidden unless a tool asks for approval.
pub(super) fn set_window(on: bool) {
    if AUTO_SHOW.swap(on, Ordering::SeqCst) == on {
        return;
    }
    let session = SESSION
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .cloned();
    if let Some(session) = session {
        let _ = send_frame(&session, &json!({"kind":"popup","auto":on}));
    }
}

pub(super) fn model() -> Option<String> {
    MODEL.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn available(catalog: &ModelCatalog, key: &str) -> bool {
    key.strip_prefix("opencode-go/").is_some_and(|id| {
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }) && catalog
        .models
        .iter()
        .any(|m| m.provider == "opencode-go" && m.key == key)
}

pub(super) fn directory() -> Result<std::path::PathBuf, String> {
    crate::app_paths::support_dir()
        .map(|p| p.join("pandadive"))
        .map_err(|_| "Application Support is unavailable".into())
}

fn current(generation: u64) -> Result<(), String> {
    if generation == GENERATION.load(Ordering::SeqCst) {
        Ok(())
    } else {
        Err("Cancelled".into())
    }
}

fn trim_recent(mut recent: Vec<Value>) -> Result<Vec<Value>, String> {
    while !recent.is_empty()
        && serde_json::to_vec(&recent)
            .map_err(|_| "Invalid context")?
            .len()
            > 20000
    {
        recent.remove(0);
    }
    Ok(recent)
}

fn turn_frame(id: u64, model: &str, text: &str, recent: Vec<Value>) -> Result<Value, String> {
    let frame = json!({
        "kind": "turn",
        "id": id,
        "model": model,
        "text": text,
        "recent": trim_recent(recent)?,
    });
    if serde_json::to_vec(&frame)
        .map_err(|_| "Invalid task")?
        .len()
        > 65_536
    {
        return Err("Task too long".into());
    }
    Ok(frame)
}

enum Frame {
    Json(Value),
    Closed,
    Invalid,
}

struct Session {
    pid: u32,
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    frames: Mutex<Receiver<Frame>>,
    dead: AtomicBool,
    closed: AtomicBool,
}

enum RelayError {
    Cancelled,
    Failed,
    Lost,
    Protocol,
    TimedOut,
}

struct Reply {
    reply: String,
    remember: bool,
}

fn read_frames(stdout: ChildStdout, tx: mpsc::Sender<Frame>) {
    let mut reader = BufReader::new(stdout);
    loop {
        let mut data = Vec::new();
        let read = (&mut reader)
            .take((MAX_FRAME + 1) as u64)
            .read_until(b'\n', &mut data);
        match read {
            Ok(0) => {
                let _ = tx.send(Frame::Closed);
                break;
            }
            Ok(_) if data.len() > MAX_FRAME || !data.ends_with(b"\n") => {
                let _ = tx.send(Frame::Invalid);
                break;
            }
            Ok(_) => {
                data.pop();
                if data.last() == Some(&b'\r') {
                    data.pop();
                }
                match serde_json::from_slice::<Value>(&data) {
                    Ok(value) => {
                        if tx.send(Frame::Json(value)).is_err() {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = tx.send(Frame::Invalid);
                        break;
                    }
                }
            }
            Err(_) => {
                let _ = tx.send(Frame::Closed);
                break;
            }
        }
    }
}

fn send_frame(session: &Session, value: &Value) -> Result<(), String> {
    let mut line = serde_json::to_vec(value).map_err(|_| "Invalid companion frame".to_string())?;
    if line.len() > MAX_SEND {
        return Err("Invalid companion frame".into());
    }
    line.push(b'\n');
    let mut guard = session.stdin.lock().unwrap_or_else(|e| e.into_inner());
    let Some(stdin) = guard.as_mut() else {
        return Err("PandaDive session closed".into());
    };
    stdin
        .write_all(&line)
        .and_then(|_| stdin.flush())
        .map_err(|_| "PandaDive session closed".to_string())
}

fn terminate(session: &Session, graceful: bool) {
    let first = !session.closed.swap(true, Ordering::SeqCst);
    if graceful && first {
        let _ = send_frame(session, &json!({"kind":"shutdown"}));
    }
    if let Ok(mut stdin) = session.stdin.lock() {
        let _ = stdin.take();
    }
    let deadline = if graceful {
        Instant::now() + Duration::from_millis(200)
    } else {
        Instant::now()
    };
    if let Ok(mut child) = session.child.lock() {
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                _ if Instant::now() >= deadline => {
                    // SAFETY: the child is still the unreaped leader of its private group.
                    unsafe {
                        libc::kill(-(session.pid as i32), libc::SIGKILL);
                    }
                    let _ = child.wait();
                    break;
                }
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
    session.dead.store(true, Ordering::SeqCst);
}

fn alive(session: &Session) -> bool {
    if session.dead.load(Ordering::SeqCst) || session.closed.load(Ordering::SeqCst) {
        return false;
    }
    if let Ok(mut child) = session.child.lock() {
        match child.try_wait() {
            Ok(Some(_)) => {
                session.dead.store(true, Ordering::SeqCst);
                return false;
            }
            Err(_) => return false,
            Ok(None) => {}
        }
    }
    true
}

fn spawn_session(path: &Path) -> Result<Arc<Session>, String> {
    let mut child = crate::desktop::background_process::command(path)
        .arg("--hex-session")
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Install the PandaDive companion for Hex")?;
    let pid = child.id();
    let (stdin, stdout) = match (child.stdin.take(), child.stdout.take()) {
        (Some(stdin), Some(stdout)) => (stdin, stdout),
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            return Err("PandaDive companion unavailable".into());
        }
    };
    let (tx, rx) = mpsc::channel();
    if std::thread::Builder::new()
        .name("pandadive-frames".into())
        .spawn(move || read_frames(stdout, tx))
        .is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err("PandaDive companion unavailable".into());
    }
    let session = Arc::new(Session {
        pid,
        child: Mutex::new(child),
        stdin: Mutex::new(Some(stdin)),
        frames: Mutex::new(rx),
        dead: AtomicBool::new(false),
        closed: AtomicBool::new(false),
    });
    if send_frame(&session, &json!({"kind":"hello","protocol":PROTOCOL})).is_err() {
        terminate(&session, false);
        return Err("Update the PandaDive companion for Hex".into());
    }
    let ready = {
        let frames = session.frames.lock().unwrap_or_else(|e| e.into_inner());
        match frames.recv_timeout(HANDSHAKE_TIMEOUT) {
            Ok(Frame::Json(value)) => {
                value["kind"] == "ready" && value["protocol"].as_u64() == Some(PROTOCOL)
            }
            _ => false,
        }
    };
    if !ready {
        terminate(&session, false);
        return Err("Update the PandaDive companion for Hex".into());
    }
    if send_frame(
        &session,
        &json!({"kind":"popup","auto":AUTO_SHOW.load(Ordering::SeqCst)}),
    )
    .is_err()
    {
        terminate(&session, false);
        return Err("PandaDive companion unavailable".into());
    }
    Ok(session)
}

fn session(path: &Path) -> Result<Arc<Session>, String> {
    let mut guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.as_ref()
        && alive(existing)
    {
        return Ok(existing.clone());
    }
    *guard = None;
    let spawned = spawn_session(path)?;
    *guard = Some(spawned.clone());
    Ok(spawned)
}

fn discard(expected: &Arc<Session>) {
    {
        let mut guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        if guard
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, expected))
        {
            *guard = None;
        }
    }
    terminate(expected, false);
}

pub(super) fn shutdown() {
    let session = SESSION.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(session) = session {
        terminate(&session, true);
    }
}

type PromptGenerator =
    Arc<dyn Fn(&str, &Model, &AtomicBool) -> Result<String, String> + Send + Sync>;

fn live_generator() -> PromptGenerator {
    Arc::new(|prompt, model, stop| {
        generate_text_with(prompt, model, Duration::from_secs(60), stop)
            .map(|generated| generated.text)
            .map_err(|_| "OpenCode Go unavailable".into())
    })
}

fn relay_turn(
    session: Arc<Session>,
    id: u64,
    model: Model,
    generation: u64,
    stop: Arc<AtomicBool>,
    generator: PromptGenerator,
) -> Result<Reply, RelayError> {
    let frames = session.frames.lock().unwrap_or_else(|e| e.into_inner());
    let mut prompts = 0u8;
    let mut actions = 0u8;
    loop {
        let frame = match frames.recv() {
            Ok(Frame::Json(value)) => value,
            Ok(Frame::Closed) | Err(_) => return Err(RelayError::Lost),
            Ok(Frame::Invalid) => return Err(RelayError::Protocol),
        };
        let frame_id = frame["id"].as_u64();
        match frame["kind"].as_str() {
            Some("prompt") => {
                if frame_id != Some(id) {
                    continue;
                }
                if prompts >= 7 {
                    return Err(RelayError::Protocol);
                }
                let (Some(prompt), Some(seq)) = (frame["prompt"].as_str(), frame["seq"].as_u64())
                else {
                    return Err(RelayError::Protocol);
                };
                prompts += 1;
                if stop.load(Ordering::SeqCst) || current(generation).is_err() {
                    let _ = send_frame(
                        &session,
                        &json!({"kind":"prompt_result","id":id,"seq":seq,"error":"Cancelled"}),
                    );
                    continue;
                }
                let result = match generator(prompt, &model, stop.as_ref()) {
                    Ok(text) if text.len() > 65_536 => return Err(RelayError::Protocol),
                    Ok(text) if !stop.load(Ordering::SeqCst) && current(generation).is_ok() => {
                        json!({"kind":"prompt_result","id":id,"seq":seq,"text":text})
                    }
                    Ok(_) => json!({"kind":"prompt_result","id":id,"seq":seq,"error":"Cancelled"}),
                    Err(_) if stop.load(Ordering::SeqCst) || current(generation).is_err() => {
                        json!({"kind":"prompt_result","id":id,"seq":seq,"error":"Cancelled"})
                    }
                    Err(error) => json!({"kind":"prompt_result","id":id,"seq":seq,"error":error}),
                };
                if send_frame(&session, &result).is_err() {
                    return Err(RelayError::Lost);
                }
            }
            Some("netease") => {
                if frame_id != Some(id) {
                    continue;
                }
                if actions >= 6 {
                    return Err(RelayError::Protocol);
                }
                let (Some(arguments), Some(seq)) = (frame.get("arguments"), frame["seq"].as_u64())
                else {
                    return Err(RelayError::Protocol);
                };
                actions += 1;
                let (ok, result) = if stop.load(Ordering::SeqCst) || current(generation).is_err() {
                    (false, "Cancelled".to_string())
                } else {
                    match music::perform(arguments, generation) {
                        Ok(text) => (true, text),
                        Err(error) => (false, error.to_string()),
                    }
                };
                if send_frame(
                    &session,
                    &json!({"kind":"netease_result","id":id,"seq":seq,"ok":ok,"result":result}),
                )
                .is_err()
                {
                    return Err(RelayError::Lost);
                }
            }
            Some("reply") if frame_id == Some(id) => {
                let Some(reply) = frame["reply"].as_str() else {
                    return Err(RelayError::Protocol);
                };
                let reply = reply.to_owned();
                if reply.trim().is_empty() || reply.len() > MAX_TEXT {
                    return Err(RelayError::Protocol);
                }
                return Ok(Reply {
                    reply,
                    remember: frame["remember"] == true,
                });
            }
            Some("turn_error") if frame_id == Some(id) => {
                return if frame["cancelled"] == true {
                    Err(RelayError::Cancelled)
                } else {
                    Err(RelayError::Failed)
                };
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
struct TurnOptions {
    timeout: Duration,
    cancel_ack: Duration,
}

impl Default for TurnOptions {
    fn default() -> Self {
        Self {
            timeout: TURN_TIMEOUT,
            cancel_ack: CANCEL_ACK_TIMEOUT,
        }
    }
}

fn turn_with_options(
    path: &Path,
    model_key: &str,
    text: &str,
    recent: Vec<Value>,
    generation: u64,
    options: TurnOptions,
) -> Result<String, String> {
    turn_with(
        path,
        model_key,
        text,
        recent,
        generation,
        options,
        live_generator(),
    )
}

fn turn_with(
    path: &Path,
    model_key: &str,
    text: &str,
    recent: Vec<Value>,
    generation: u64,
    options: TurnOptions,
    generator: PromptGenerator,
) -> Result<String, String> {
    current(generation)?;
    let id = NEXT_TURN.fetch_add(1, Ordering::SeqCst);
    let frame = turn_frame(id, model_key, text, recent)?;
    let session = session(path)?;
    if send_frame(&session, &frame).is_err() {
        discard(&session);
        return Err("PandaDive failed. Check OpenCode Go access and approvals.".into());
    }
    let model = Model {
        provider: "opencode-go".into(),
        id: model_key
            .strip_prefix("opencode-go/")
            .ok_or("Invalid model")?
            .into(),
        variant: None,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let relay_stop = stop.clone();
    let relay_session = session.clone();
    let (result_tx, result_rx) = mpsc::channel();
    let handle = std::thread::Builder::new()
        .name("pandadive-turn".into())
        .spawn(move || {
            let result = relay_turn(relay_session, id, model, generation, relay_stop, generator);
            let _ = result_tx.send(result);
        })
        .map_err(|_| "PandaDive companion unavailable")?;
    let start = Instant::now();
    let mut cancel_sent = false;
    let mut cancel_deadline: Option<Instant> = None;
    let mut killed = false;
    let outcome = loop {
        if let Ok(result) = result_rx.try_recv() {
            break result;
        }
        if cancel_sent {
            if cancel_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                discard(&session);
                killed = true;
                break Err(RelayError::Cancelled);
            }
        } else if current(generation).is_err() {
            stop.store(true, Ordering::SeqCst);
            if send_frame(&session, &json!({"kind":"cancel","id":id})).is_err() {
                discard(&session);
                killed = true;
                break Err(RelayError::Cancelled);
            }
            cancel_sent = true;
            cancel_deadline = Some(Instant::now() + options.cancel_ack);
            continue;
        } else if start.elapsed() >= options.timeout {
            stop.store(true, Ordering::SeqCst);
            let _ = send_frame(&session, &json!({"kind":"cancel","id":id}));
            discard(&session);
            killed = true;
            break Err(RelayError::TimedOut);
        }
        let wait = if cancel_sent {
            Duration::from_millis(10)
        } else {
            Duration::from_millis(25)
        };
        match result_rx.recv_timeout(wait) {
            Ok(result) => break result,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break Err(RelayError::Lost),
        }
    };
    if !killed {
        let _ = handle.join();
    }
    match outcome {
        Ok(reply) => {
            current(generation)?;
            let frame = json!({"remember": reply.remember});
            let mut history = context::HISTORY.lock().unwrap_or_else(|e| e.into_inner());
            remember_reply(&mut history, Instant::now(), &frame, text, &reply.reply);
            Ok(reply.reply)
        }
        Err(RelayError::Cancelled) => Err("Cancelled".into()),
        Err(RelayError::Failed) => {
            Err("PandaDive failed. Check OpenCode Go access and approvals.".into())
        }
        Err(RelayError::Lost) => {
            if !killed {
                discard(&session);
            }
            Err("PandaDive failed. Check OpenCode Go access and approvals.".into())
        }
        Err(RelayError::TimedOut) => {
            Err("PandaDive cancelled or timed out. Check the outcome before trying again.".into())
        }
        Err(RelayError::Protocol) => {
            if !killed {
                discard(&session);
            }
            Err("Invalid PandaDive response".into())
        }
    }
}

fn execute(model: &str, text: &str, generation: u64) -> Result<String, String> {
    let recent = context::HISTORY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .recent(Instant::now());
    let path = directory()?.join("PandaDive.app/Contents/MacOS/PandaDive");
    turn_with_options(
        &path,
        model,
        text,
        recent,
        generation,
        TurnOptions::default(),
    )
}

fn remember_reply(
    history: &mut context::Context,
    now: Instant,
    frame: &Value,
    request: &str,
    reply: &str,
) -> bool {
    if frame["remember"] != true {
        return false;
    }
    history.remember(now, request, reply);
    true
}

pub(super) fn task(model: &str, samples: Vec<f32>, generation: u64) -> Result<String, String> {
    if model.is_empty() {
        return Err("Choose an OpenCode Go model".into());
    }
    let catalog = load_model_catalog()
        .ok()
        .flatten()
        .ok_or("OpenCode catalog unavailable")?;
    if !available(&catalog, model) {
        return Err("Choose an available OpenCode Go model".into());
    }
    current(generation)?;
    let engine = crate::transcription::engine::TranscriptionEngine::shared()
        .ok_or("Local model unavailable")?;
    let result = engine
        .foreground(
            samples,
            Box::new(|model, clip| {
                model
                    .active()
                    .ok_or("No local model")?
                    .transcribe(clip)
                    .map_err(|e| e.to_string())
            }),
        )
        .map_err(|_| "Local transcription unavailable")?
        .wait()
        .map_err(|_| "Local transcription failed")?;
    let text = result.text.trim();
    if text.is_empty() || text.len() > MAX_TEXT {
        return Err("Empty or oversized transcript".into());
    }
    current(generation)?;
    update(|s| {
        if s.turn_id == Some(generation)
            && let Some(turn) = s.turns.last_mut()
        {
            turn.transcript = text.into()
        }
    });
    let reply = execute(model, text, generation)?;
    current(generation)?;
    update(|s| {
        if s.turn_id == Some(generation)
            && let Some(turn) = s.turns.last_mut()
        {
            turn.reply = reply.clone()
        }
    });
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn fixture(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
        let file = dir.join(name);
        let mut script = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&file)
            .unwrap();
        script.write_all(body.as_bytes()).unwrap();
        drop(script);
        file
    }

    fn temporary(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hex-companion-{name}-{}-{}",
            std::process::id(),
            NEXT_TURN.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn turn_frame_carries_bounded_recent_turns_only() {
        let recent = (0..5)
            .map(|i| json!({"user":format!("问题{i}"),"assistant":"答".repeat(384)}))
            .collect();
        let value = turn_frame(7, "opencode-go/demo", "接下来", recent).unwrap();
        assert_eq!(value["kind"], "turn");
        assert_eq!(value["id"], 7);
        assert_eq!(value["model"], "opencode-go/demo");
        assert_eq!(value["text"], "接下来");
        assert_eq!(value["recent"].as_array().unwrap().len(), 5);
        assert!(value.get("tools").is_none());
        let oversized = vec![json!({"user":"长".repeat(30_000)})];
        let trimmed = turn_frame(7, "opencode-go/demo", "x", oversized).unwrap();
        assert!(trimmed["recent"].as_array().unwrap().is_empty());
    }

    #[test]
    fn exact_go_catalog_key_required() {
        let mut catalog = ModelCatalog {
            models: vec![],
            default_key: None,
            default_name: None,
            default_variant: None,
        };
        assert!(!available(&catalog, "opencode-go/demo"));
        catalog
            .models
            .push(crate::dictation::processor::ModelChoice {
                key: "opencode-go/demo".into(),
                name: "Demo".into(),
                provider: "opencode-go".into(),
                variants: vec![],
            });
        assert!(available(&catalog, "opencode-go/demo"));
        assert!(!available(&catalog, "opencode/demo"));
        assert!(!available(&catalog, "opencode-go/demo\n"));
    }

    #[test]
    fn only_confirmed_replies_enter_context() {
        let mut history = context::Context::default();
        let now = Instant::now();
        assert!(!remember_reply(
            &mut history,
            now,
            &json!({"reply":"failed","remember":false}),
            "打开网易云音乐",
            "failed"
        ));
        assert!(history.recent(now).is_empty());
        assert!(!remember_reply(
            &mut history,
            now,
            &json!({"reply":"no flag"}),
            "打开网易云音乐",
            "no flag"
        ));
        assert!(history.recent(now).is_empty());
        assert!(remember_reply(
            &mut history,
            now,
            &json!({"reply":"已打开","remember":true}),
            "打开网易云音乐",
            "已打开"
        ));
        assert_eq!(
            history.recent(now),
            vec![json!({"user":"打开网易云音乐","assistant":"已打开"})]
        );
    }

    const COMPANION: &str = r#"#!/bin/sh
echo $$ > "@PIDFILE@"
: > "@POPUPFILE@"
while IFS= read -r line; do
  kind=$(printf '%s\n' "$line" | sed -n 's/.*"kind":"\([^"]*\)".*/\1/p')
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  seq=$(printf '%s\n' "$line" | sed -n 's/.*"seq":\([0-9][0-9]*\).*/\1/p')
  case "$kind" in
    hello) printf '{"kind":"ready","protocol":2}\n' ;;
    popup)
      auto=$(printf '%s\n' "$line" | sed -n 's/.*"auto":\([a-z]*\).*/\1/p')
      printf '%s\n' "$auto" >> "@POPUPFILE@" ;;
    turn)
      case "$line" in
        *'"text":"needs-prompt"'*)
          printf '{"kind":"prompt","id":%s,"seq":1,"prompt":"say hi"}\n' "$id" ;;
        *'"text":"hang"'*) ;;
        *'"text":"forget"'*)
          printf '{"kind":"reply","id":%s,"reply":"noted-%s","remember":false}\n' "$id" "$id" ;;
        *)
          printf '{"kind":"reply","id":%s,"reply":"reply-%s","remember":true}\n' "$id" "$id" ;;
      esac ;;
    prompt_result)
      case "$line" in
        *'"text":"hello"'*) printf '{"kind":"reply","id":%s,"reply":"prompt-ok","remember":true}\n' "$id" ;;
        *) printf '{"kind":"turn_error","id":%s,"cancelled":false,"message":"bad prompt"}\n' "$id" ;;
      esac ;;
    cancel) printf '{"kind":"turn_error","id":%s,"cancelled":true,"message":"Cancelled"}\n' "$id" ;;
    shutdown) exit 0 ;;
  esac
done
"#;

    fn companion_fixture(
        dir: &Path,
    ) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let pidfile = dir.join("pid");
        let popupfile = dir.join("popup");
        let body = COMPANION
            .replace("@PIDFILE@", pidfile.to_str().unwrap())
            .replace("@POPUPFILE@", popupfile.to_str().unwrap());
        (fixture(dir, "companion", &body), pidfile, popupfile)
    }

    fn wait_popup(path: &Path, expected: &str) {
        for _ in 0..200 {
            if let Ok(text) = fs::read_to_string(path)
                && text.lines().last() == Some(expected)
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "popup frame {expected} not seen: {:?}",
            fs::read_to_string(path)
        );
    }

    #[test]
    fn persistent_companion_reuses_process_prompts_and_cancel() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_window(false);
        shutdown();
        context::clear();
        set_window(true);
        let dir = temporary("session");
        let (script, pidfile, popupfile) = companion_fixture(&dir);
        let options = TurnOptions {
            timeout: Duration::from_millis(2_000),
            cancel_ack: Duration::from_millis(500),
        };
        let generate: PromptGenerator = Arc::new(|_, _, _| Ok("hello".into()));
        let generation = GENERATION.load(Ordering::SeqCst);
        let first = turn_with(
            &script,
            "opencode-go/demo",
            "plain",
            vec![],
            generation,
            options,
            generate.clone(),
        )
        .unwrap();
        assert!(first.starts_with("reply-"));
        wait_popup(&popupfile, "true");
        let first_pid = fs::read_to_string(&pidfile).unwrap();
        // A live toggle reaches the resident companion without respawning it.
        set_window(false);
        wait_popup(&popupfile, "false");
        set_window(true);
        wait_popup(&popupfile, "true");
        let second = turn_with(
            &script,
            "opencode-go/demo",
            "needs-prompt",
            vec![],
            generation,
            options,
            generate.clone(),
        )
        .unwrap();
        assert_eq!(second, "prompt-ok");
        assert_eq!(fs::read_to_string(&pidfile).unwrap(), first_pid);
        let third = turn_with(
            &script,
            "opencode-go/demo",
            "plain",
            vec![],
            generation,
            options,
            generate.clone(),
        )
        .unwrap();
        assert!(third.starts_with("reply-"));
        assert_eq!(fs::read_to_string(&pidfile).unwrap(), first_pid);
        assert_eq!(
            context::HISTORY
                .lock()
                .unwrap()
                .recent(Instant::now())
                .len(),
            3
        );
        let forgotten = turn_with(
            &script,
            "opencode-go/demo",
            "forget",
            vec![],
            generation,
            options,
            generate.clone(),
        )
        .unwrap();
        assert!(forgotten.starts_with("noted-"));
        assert_eq!(
            context::HISTORY
                .lock()
                .unwrap()
                .recent(Instant::now())
                .len(),
            3
        );
        assert_eq!(fs::read_to_string(&pidfile).unwrap(), first_pid);

        // A cancelled turn keeps the process alive for the next turn.
        let cancel_gen = generation;
        let canceler = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(120));
            GENERATION.fetch_add(1, Ordering::SeqCst);
        });
        let cancelled = turn_with(
            &script,
            "opencode-go/demo",
            "hang",
            vec![],
            cancel_gen,
            options,
            generate.clone(),
        );
        canceler.join().unwrap();
        assert_eq!(cancelled.unwrap_err(), "Cancelled");
        let current_gen = GENERATION.load(Ordering::SeqCst);
        let after = turn_with(
            &script,
            "opencode-go/demo",
            "plain",
            vec![],
            current_gen,
            options,
            generate,
        )
        .unwrap();
        assert!(after.starts_with("reply-"));
        assert_eq!(fs::read_to_string(&pidfile).unwrap(), first_pid);
        set_window(false);
        shutdown();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn timeout_kills_the_session_and_next_turn_rebuilds_it() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_window(false);
        shutdown();
        let dir = temporary("timeout");
        let (script, pidfile, _popupfile) = companion_fixture(&dir);
        let short = TurnOptions {
            timeout: Duration::from_millis(150),
            cancel_ack: Duration::from_millis(100),
        };
        let generation = GENERATION.load(Ordering::SeqCst);
        let error = turn_with_options(
            &script,
            "opencode-go/demo",
            "hang",
            vec![],
            generation,
            short,
        )
        .unwrap_err();
        assert!(error.contains("timed out"));
        let first_pid = fs::read_to_string(&pidfile).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let ok = turn_with_options(
            &script,
            "opencode-go/demo",
            "plain",
            vec![],
            generation,
            short,
        )
        .unwrap();
        assert!(ok.starts_with("reply-"));
        assert_ne!(fs::read_to_string(&pidfile).unwrap(), first_pid);
        shutdown();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn outdated_companion_fails_handshake_without_fallback() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        shutdown();
        let dir = temporary("old");
        let script = fixture(&dir, "old", "#!/bin/sh\nexit 64\n");
        let generation = GENERATION.load(Ordering::SeqCst);
        let error = turn_with_options(
            &script,
            "opencode-go/demo",
            "plain",
            vec![],
            generation,
            TurnOptions::default(),
        )
        .unwrap_err();
        assert_eq!(error, "Update the PandaDive companion for Hex");
        assert!(SESSION.lock().unwrap().is_none());
        shutdown();
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
#[ignore = "Requires a configured local companion, Go account and dedicated Xiaozhi device"]
fn live_reader_roundtrip() {
    let key = std::env::var("HEX_TEST_GO_MODEL").unwrap();
    use crate::transcription::{Transcriber, WarmTranscriber, engine::TranscriptionEngine};
    let mut wav = hound::WavReader::open(std::env::var("HEX_TEST_QUESTION_WAV").unwrap()).unwrap();
    assert_eq!(wav.spec().sample_rate, 16000);
    assert_eq!(wav.spec().channels, 1);
    assert!((1600..=MAX_SAMPLES).contains(&(wav.duration() as usize)));
    let clip = wav
        .samples::<i16>()
        .map(|s| f32::from(s.unwrap()) / 32768.)
        .collect();
    let settings: Value =
        serde_json::from_slice(&fs::read(crate::app_settings::path().unwrap()).unwrap()).unwrap();
    let selection = serde_json::from_value(settings["transcription"].clone()).unwrap();
    let model = Transcriber::load_selection(&selection).unwrap();
    let engine = Arc::new(TranscriptionEngine::start(WarmTranscriber::serving(model)).unwrap());
    engine.share();
    let generation = GENERATION.load(Ordering::SeqCst);
    let reply = task(&key, clip, generation).unwrap();
    assert!(reply.contains("四十二") || reply.contains("42"));
    let ((mut ws, sid, mut decoder), clip) = reader::prepare(&reply).unwrap();
    let mut pending = VecDeque::new();
    let mut reader = reader::Reader::new(reply.clone());
    transmit(
        &mut ws,
        &sid,
        &clip,
        generation,
        &mut Liveness::new(),
        &mut pending,
    )
    .unwrap();
    set_read_timeout(&mut ws, Duration::from_secs(15)).unwrap();
    let mut subtitle = String::new();
    let mut samples = 0;
    let mut peak = 0f32;
    let mut example = std::env::var_os("HEX_TEST_ANSWER_WAV").map(|path| {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: decoder.1,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        hound::WavWriter::new(
            std::io::BufWriter::new(
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path)
                    .unwrap(),
            ),
            spec,
        )
        .unwrap()
    });
    loop {
        match pending.pop_front().unwrap_or_else(|| ws.read().unwrap()) {
            Message::Text(t) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "tts" && v["state"] == "sentence_start" && reader.served() {
                    subtitle.push_str(v["text"].as_str().unwrap_or_default());
                }
                reader.event(&mut ws, &sid, &v).unwrap();
                if v["type"] == "tts" && v["state"] == "stop" {
                    break;
                }
            }
            Message::Binary(b) if reader.served() => {
                let audio = decoder.decode(&b).unwrap();
                samples += audio.len();
                for sample in audio {
                    peak = peak.max(sample.abs());
                    if let Some(writer) = example.as_mut() {
                        writer.write_sample((sample * 32767.) as i16).unwrap();
                    }
                }
            }
            Message::Close(_) => panic!("early close"),
            _ => {}
        }
    }
    if let Some(writer) = example {
        writer.finalize().unwrap();
    }
    eprintln!(
        "decoded samples={samples}, peak={peak}, exact={}",
        subtitle == reply
    );
    assert!(reader.served() && samples > 2000 && peak > 0.001);
    assert!(subtitle == reply, "reader changed the answer");
}

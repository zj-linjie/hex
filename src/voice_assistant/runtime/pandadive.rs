//! One single-use task. Hex owns the registered OpenCode connection.
//! The companion owns PandaDive's tool loop and approvals.
use super::*;
use crate::dictation::processor::{Model, ModelCatalog, generate_text_with, load_model_catalog};
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::Stdio;

pub(super) static MODEL: Mutex<Option<String>> = Mutex::new(None);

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

fn task_input(model: &str, text: &str, mut recent: Vec<Value>) -> Result<Vec<u8>, String> {
    while !recent.is_empty()
        && serde_json::to_vec(&recent)
            .map_err(|_| "Invalid context")?
            .len()
            > 20000
    {
        recent.remove(0);
    }
    let input = serde_json::to_vec(&json!({"model":model,"text":text,"recent":recent}))
        .map_err(|_| "Invalid task")?;
    if input.len() > 65536 {
        return Err("Task too long".into());
    }
    Ok(input)
}

fn execute(model: &str, text: &str, generation: u64) -> Result<String, String> {
    let recent = context::HISTORY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .recent(Instant::now());
    let input = task_input(model, text, recent)?;
    let path = directory()?.join("PandaDive.app/Contents/MacOS/PandaDive");
    exchange(&path, input, model, generation)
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
fn exchange(path: &Path, input: Vec<u8>, key: &str, generation: u64) -> Result<String, String> {
    current(generation)?;
    let model = Model {
        provider: "opencode-go".into(),
        id: key
            .strip_prefix("opencode-go/")
            .ok_or("Invalid model")?
            .into(),
        variant: None,
    };
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = cancelled.clone();
    let request = serde_json::from_slice::<Value>(&input)
        .ok()
        .and_then(|v| v["text"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let mut child = crate::desktop::background_process::command(path)
        .arg("--hex-task")
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Install the PandaDive companion for Hex")?;
    let mut stdin = child.stdin.take().expect("piped input");
    let stdout = child.stdout.take().expect("piped output");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> std::io::Result<Vec<u8>> {
            stdin.write_all(&input)?;
            stdin.write_all(b"\n")?;
            let mut lines = BufReader::new(stdout);
            let mut prompts = 0u8;
            let mut actions = 0u8;
            loop {
                let mut data = Vec::new();
                (&mut lines).take(131073).read_until(b'\n', &mut data)?;
                if data.is_empty() || data.len() > 131072 {
                    break;
                }
                let frame: Value = serde_json::from_slice(&data)?;
                if let Some(command) = frame.get("netease") {
                    if actions >= 6 || stop.load(Ordering::SeqCst) || current(generation).is_err() {
                        break;
                    }
                    actions += 1;
                    let result = music::perform(command, generation);
                    writeln!(
                        stdin,
                        "{}",
                        json!({"ok":result.is_ok(),"result":result.as_deref().unwrap_or_else(|e|e)})
                    )?;
                    continue;
                }
                let Some(prompt) = frame["prompt"].as_str() else {
                    return Ok(data);
                };
                if prompts >= 7 || current(generation).is_err() || stop.load(Ordering::SeqCst) {
                    break;
                }
                prompts += 1;
                let generated = generate_text_with(prompt, &model, Duration::from_secs(60), &stop)
                    .map_err(|_| std::io::Error::other("OpenCode Go unavailable"))?;
                if generated.text.len() > 65536
                    || current(generation).is_err()
                    || stop.load(Ordering::SeqCst)
                {
                    break;
                }
                writeln!(stdin, "{}", json!({"text":generated.text}))?;
            }
            Err(std::io::Error::other("Invalid companion frame"))
        })();
        let _ = tx.send(result);
    });
    let start = Instant::now();
    let result = loop {
        if current(generation).is_err() || start.elapsed() >= Duration::from_secs(180) {
            break Err("PandaDive cancelled or timed out. Check the outcome before trying again.");
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err("PandaDive failed. Check OpenCode Go access and approvals.".into());
                }
                let data = rx
                    .recv_timeout(Duration::from_secs(1))
                    .ok()
                    .and_then(Result::ok)
                    .ok_or("No PandaDive response")?;
                let reply = parse_reply(&data)?;
                let frame: Value = serde_json::from_slice(&data).map_err(|_| "Invalid reply")?;
                let mut history = context::HISTORY.lock().unwrap_or_else(|e| e.into_inner());
                current(generation)?;
                remember_reply(&mut history, Instant::now(), &frame, &request, &reply);
                return Ok(reply);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => break Err("PandaDive state unknown"),
        }
    };
    cancelled.store(true, Ordering::SeqCst);
    // SAFETY: the unreaped child is the leader of the private group above.
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.wait();
    result.map_err(String::from)
}

fn parse_reply(data: &[u8]) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Reply {
        reply: String,
    }
    let response: Reply = serde_json::from_slice(data).map_err(|_| "Invalid PandaDive response")?;
    if data.len() > 65536 || response.reply.trim().is_empty() || response.reply.len() > MAX_TEXT {
        return Err("Empty or oversized PandaDive reply".into());
    }
    Ok(response.reply)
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
    #[test]
    fn companion_pipe_and_cancel_before_launch() {
        let generation = GENERATION.load(Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("hex-companion-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("fixture");
        let mut script = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&file)
            .unwrap();
        script
            .write_all(
                br#"#!/bin/sh
test "$1" = "--hex-task" || exit 2
read -r input
test "$input" = 'fixture' || exit 3
printf '%s' '{"reply":"exact output"}'
"#,
            )
            .unwrap();
        drop(script);
        assert_eq!(
            exchange(&file, b"fixture".to_vec(), "opencode-go/demo", generation).unwrap(),
            "exact output"
        );
        assert_eq!(
            exchange(
                &file,
                vec![],
                "opencode-go/demo",
                generation.wrapping_add(1)
            )
            .unwrap_err(),
            "Cancelled"
        );
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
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
    fn preserve_the_answer_without_substituting_diagnostics() {
        assert_eq!(parse_reply(br#"{"reply":"A 12.5%"}"#).unwrap(), "A 12.5%");
        for s in ["{}", r#"{"reply":" "}"#, "log"] {
            assert!(parse_reply(s.as_bytes()).is_err());
        }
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
    #[test]
    fn task_input_carries_bounded_recent_turns_only() {
        let recent = (0..5)
            .map(|i| json!({"user":format!("问题{i}"),"assistant":"答".repeat(384)}))
            .collect();
        let input = task_input("opencode-go/demo", "接下来", recent).unwrap();
        let value: Value = serde_json::from_slice(&input).unwrap();
        assert_eq!(value["model"], "opencode-go/demo");
        assert_eq!(value["text"], "接下来");
        assert_eq!(value["recent"].as_array().unwrap().len(), 5);
        assert!(value.get("tools").is_none());
        let oversized = vec![json!({"user":"长".repeat(30_000)})];
        let trimmed = task_input("opencode-go/demo", "x", oversized).unwrap();
        let value: Value = serde_json::from_slice(&trimmed).unwrap();
        assert!(value["recent"].as_array().unwrap().is_empty());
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

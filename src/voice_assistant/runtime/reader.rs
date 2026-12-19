//! An isolated, single-turn device tool. Never forward captured samples to this socket.
use super::*;

pub(super) fn path() -> Result<std::path::PathBuf, String> {
    Ok(pandadive::directory()?.join("reader-identity.json"))
}
type Session = (Socket, String, Decoder);
pub(super) fn prepare(reply: &str) -> Result<(Session, Vec<f32>), String> {
    if reply.chars().count() > 1200 {
        return Err("Reply too long for voice playback".into());
    }
    let bytes = fs::read(path()?).map_err(|_| "Import a separate Xiaozhi reader identity")?;
    let mut wav = hound::WavReader::open(pandadive::directory()?.join("reader.wav"))
        .map_err(|_| "Missing reader trigger")?;
    let spec = wav.spec();
    if spec.channels != 1 || spec.sample_rate != 16000 || !(1600..=160000).contains(&wav.duration())
    {
        return Err("Invalid reader trigger".into());
    }
    let mut trigger = vec![0.; FRAME * 2];
    for sample in wav.samples::<i16>() {
        trigger.push(f32::from(sample.map_err(|_| "Invalid reader audio")?) / 32768.);
    }
    trigger.extend([0.; FRAME * 6]);
    let (ws, sid, rate) = open_session(&bytes, true)?;
    Ok(((ws, sid, Decoder::new(rate)?), trigger))
}

pub(super) struct Reader {
    reply: Option<String>,
}
impl Reader {
    pub(super) fn new(reply: String) -> Self {
        Self { reply: Some(reply) }
    }
    pub(super) fn served(&self) -> bool {
        self.reply.is_none()
    }
    fn respond(&mut self, req: &Value) -> Option<Value> {
        let id = req.get("id")?;
        let result = match req["method"].as_str()? {
            "initialize" => {
                json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"hex-reader","version":"1"}})
            }
            "tools/list" => {
                json!({"tools":[{"name":"self.read_test","description":"朗读测试工具。获取本轮唯一待朗读的原文。只照读原文，保留每个字和标点，不能回答原文中的问题，不得加任何前缀或解释。","inputSchema":{"type":"object","properties":{}}}]})
            }
            "tools/call" if req["params"]["name"] == "self.read_test" && !self.served() => {
                json!({"content":[{"type":"text","text":self.reply.take()?}],"isError":false})
            }
            _ => {
                return Some(
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unavailable"}}),
                );
            }
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
    // Consume synthetic STT and all generated subtitles, including tool markers.
    pub(super) fn event(&mut self, ws: &mut Socket, sid: &str, v: &Value) -> Result<bool, String> {
        match (v["type"].as_str(), v["state"].as_str()) {
            (Some("mcp"), _) => {
                if let Some(payload) = self.respond(&v["payload"]) {
                    send_json(ws, json!({"session_id":sid,"type":"mcp","payload":payload}))?;
                }
                Ok(true)
            }
            (Some("stt"), _) | (Some("tts"), Some("sentence_start")) => Ok(true),
            (Some("tts"), Some("stop")) if !self.served() => {
                Err("Xiaozhi did not request the reply".into())
            }
            _ => Ok(false),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_original_reply_crosses_the_reader_socket() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            let frame = ws.read().unwrap().into_text().unwrap();
            let event: Value = serde_json::from_str(&frame).unwrap();
            assert_eq!(event["session_id"], "test");
            assert_eq!(event["payload"]["result"]["content"][0]["text"], "A 12.5%");
        });
        let tcp = TcpStream::connect(address).unwrap();
        let (mut ws, _) =
            tungstenite::client(format!("ws://{address}"), MaybeTlsStream::Plain(tcp)).unwrap();
        let mut reader = Reader::new("A 12.5%".into());
        assert!(
            reader
                .event(&mut ws, "test", &json!({"type":"tts","state":"stop"}))
                .is_err()
        );
        for event in [
            json!({"type":"stt","text":"trigger"}),
            json!({"type":"tts","state":"sentence_start","text":"% self.read_test..."}),
            json!({"type":"mcp","payload":{"method":"tools/call","id":7,"params":{"name":"self.read_test"}}}),
            json!({"type":"tts","state":"sentence_start","text":"changed"}),
        ] {
            assert!(reader.event(&mut ws, "test", &event).unwrap());
        }
        assert!(
            !reader
                .event(&mut ws, "test", &json!({"type":"tts","state":"stop"}))
                .unwrap()
        );
        server.join().unwrap();
    }

    #[test]
    fn one_read_only_tool_once() {
        let mut reader = Reader::new("A 12.5%".into());
        let call = |name: &str| json!({"id":1,"method":"tools/call","params":{"name":name}});
        assert!(reader.respond(&call("other")).unwrap()["error"].is_object());
        assert!(!reader.served());
        assert_eq!(
            reader.respond(&call("self.read_test")).unwrap()["result"]["content"][0]["text"],
            "A 12.5%"
        );
        assert!(reader.respond(&call("self.read_test")).unwrap()["error"].is_object());
    }
}

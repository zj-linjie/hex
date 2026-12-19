//! Bounded Xiaozhi handshake for a conversational device or a reader.
use super::*;

pub(super) fn open_session(bytes: &[u8], reader: bool) -> Result<(Socket, String, u32), String> {
    let id = parse_identity(bytes)?;
    let mut req = id
        .websocket
        .url
        .as_str()
        .into_client_request()
        .map_err(|_| "Invalid assistant server address")?;
    for (k, v) in [
        ("Authorization", format!("Bearer {}", id.websocket.token)),
        ("Protocol-Version", "1".to_string()),
        ("Device-Id", id.device_id),
        ("Client-Id", id.client_id),
    ] {
        req.headers_mut().insert(
            tungstenite::http::header::HeaderName::from_bytes(k.as_bytes())
                .map_err(|_| "Invalid identity")?,
            v.parse().map_err(|_| "Invalid identity")?,
        );
    }
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(64 * 1024))
        .max_frame_size(Some(64 * 1024));
    // Resolve on a separately bounded thread; at most one stuck system resolver
    // can exist, even if the operating system's resolver never returns.
    let url = url::Url::parse(&id.websocket.url).map_err(|_| "Invalid assistant server address")?;
    let host = url
        .host_str()
        .ok_or("Invalid assistant server address")?
        .to_string();
    let port = url
        .port_or_known_default()
        .ok_or("Invalid assistant server address")?;
    if DNS_BUSY.swap(true, Ordering::SeqCst) {
        return Err("Assistant name lookup is still pending".into());
    }
    let (dns_tx, dns_rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let addresses = (host.as_str(), port)
            .to_socket_addrs()
            .map(|iter| iter.take(16).collect::<Vec<_>>());
        DNS_BUSY.store(false, Ordering::SeqCst);
        let _ = dns_tx.try_send(addresses);
    });
    let addresses = dns_rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "Assistant name lookup timed out")?
        .map_err(|_| "Could not resolve assistant server")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut tcp = None;
    for addr in addresses {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        if let Ok(stream) = TcpStream::connect_timeout(&addr, remaining) {
            tcp = Some(stream);
            break;
        }
    }
    let tcp = tcp.ok_or("Could not connect to assistant server")?;
    tcp.set_read_timeout(Some(Duration::from_secs(15)))
        .map_err(|_| "Could not configure connection")?;
    tcp.set_write_timeout(Some(Duration::from_secs(15)))
        .map_err(|_| "Could not configure connection")?;
    // A peer can drip handshake bytes indefinitely despite per-read timeouts.
    // The watchdog closes this socket after the total handshake deadline.
    let watchdog_socket = tcp
        .try_clone()
        .map_err(|_| "Could not configure connection")?;
    let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
    std::thread::spawn(move || {
        if done_rx.recv_timeout(Duration::from_secs(10)).is_err() {
            let _ = watchdog_socket.shutdown(Shutdown::Both);
        }
    });
    let handshake = tungstenite::client_tls_with_config(req, tcp, Some(config), None);
    let _ = done_tx.try_send(());
    let (mut ws, _) = handshake.map_err(|_| "Could not connect to assistant server")?;
    let tcp = match ws.get_mut() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::NativeTls(s) => s.get_mut(),
        _ => return Err("Unsupported connection".into()),
    };
    tcp.set_read_timeout(Some(Duration::from_millis(100)))
        .map_err(|_| "Could not configure connection")?;
    tcp.set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|_| "Could not configure connection")?;
    let mut hello = json!({"type":"hello","version":1,"transport":"websocket","audio_params":{"format":"opus","sample_rate":16000,"channels":1,"frame_duration":60}});
    if reader {
        hello["features"] = json!({"mcp":true});
    }
    send_json(&mut ws, hello)?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if Instant::now() > deadline {
            return Err("Assistant hello timed out".into());
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                let v: Value = serde_json::from_str(&t).map_err(|_| "Invalid assistant hello")?;
                if v["type"] == "hello" {
                    let rate = v["audio_params"]["sample_rate"].as_u64().unwrap_or(24000) as u32;
                    let channels = v["audio_params"]["channels"].as_u64().unwrap_or(1);
                    let format = v["audio_params"]["format"].as_str().unwrap_or("opus");
                    let sid = v["session_id"].as_str().unwrap_or("");
                    if ![8000, 12000, 16000, 24000, 48000].contains(&rate)
                        || channels != 1
                        || format != "opus"
                        || sid.is_empty()
                        || sid.len() > 1024
                    {
                        return Err("Unsupported assistant audio format".into());
                    }
                    return Ok((ws, sid.to_string(), rate));
                }
            }
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            _ => return Err("Assistant connection closed during hello".into()),
        }
    }
}

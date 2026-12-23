//! The chat gateway: one EventSub session for the whole fleet (ADR-002).
//!
//! Twitch allows three subscriptions per type and condition. The fleet shares
//! one client id and one bot identity, so four chat consumers cannot each hold
//! `channel.chat.message`: the fourth is answered with HTTP 429 "maximum
//! subscriptions with type and condition exceeded" forever. This gateway holds
//! the single subscription and serves the messages over localhost, so every
//! bot reads the same feed inside one slot.
//!
//! Bots keep their direct EventSub path for standalone runs: the gateway is a
//! convenience, never a requirement.
//!
//! Two threads, no async, matching the rest of this crate:
//!   * the HTTP listener answers two GETs on 127.0.0.1;
//!   * the EventSub session owns the WebSocket, feeds the buffer and
//!     reconnects with a growing backoff.
//!
//! Known gap: a silently half-open socket is not detected. Twitch sends a
//! keepalive every 10 s, so a dead link usually surfaces as a read error, but
//! a connection that stalls without closing would hang the session.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tungstenite::Message;

use crate::config;

/// Port the bots probe. Every bot hardcodes it, so it is not configurable.
pub const PORT: u16 = 8320;

/// Events kept in the feed: a few minutes of a busy channel.
const MAX_EVENTS: usize = 2048;
/// First reconnect delay and the ceiling it grows to.
const BACKOFF_START_MS: u64 = 1_000;
const BACKOFF_MAX_MS: u64 = 300_000;
/// A session that lived this long counts as healthy and resets the backoff.
const HEALTHY_SESSION: Duration = Duration::from_secs(60);

const EVENTSUB_URL: &str = "wss://eventsub.wss.twitch.tv/ws";
const SUBSCRIPTIONS_URL: &str = "https://api.twitch.tv/helix/eventsub/subscriptions";

/// The feed plus the connection state the bots read from `/v1/info`.
pub struct Gateway {
    feed: Mutex<Feed>,
    cap: usize,
    seq: AtomicU64,
    connected: AtomicBool,
    last_event: Mutex<Option<Instant>>,
    booted: Instant,
}

#[derive(Default)]
struct Feed {
    events: VecDeque<(u64, Value)>,
}

impl Gateway {
    fn new(cap: usize) -> Arc<Self> {
        Arc::new(Self {
            feed: Mutex::new(Feed::default()),
            cap,
            seq: AtomicU64::new(0),
            connected: AtomicBool::new(false),
            last_event: Mutex::new(None),
            booted: Instant::now(),
        })
    }

    /// Store one chat event and hand out its sequence number.
    fn push(&self, event: Value) -> u64 {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let mut feed = self.feed.lock().expect("feed lock");
        feed.events.push_back((seq, event));
        while feed.events.len() > self.cap {
            feed.events.pop_front();
        }
        *self.last_event.lock().expect("last_event lock") = Some(Instant::now());
        seq
    }

    /// Everything after `cursor`, oldest first.
    ///
    /// `dropped` tells the caller its cursor fell off the front of the feed:
    /// it missed messages and should resync rather than trust the gap.
    fn chat(&self, cursor: u64) -> Value {
        let feed = self.feed.lock().expect("feed lock");
        let oldest = feed.events.front().map_or(0, |(seq, _)| *seq);
        let newest = feed.events.back().map_or(cursor, |(seq, _)| *seq);
        let dropped = cursor > 0 && oldest > cursor + 1;
        let events: Vec<Value> = feed
            .events
            .iter()
            .filter(|(seq, _)| *seq > cursor)
            .map(|(seq, event)| json!({ "seq": seq, "event": event }))
            .collect();
        json!({ "events": events, "cursor": newest, "dropped": dropped })
    }

    /// Liveness for the bots: is the gateway up, is the link up, is the feed
    /// still moving.
    fn info(&self) -> Value {
        let age = self
            .last_event
            .lock()
            .expect("last_event lock")
            .map(|at| at.elapsed().as_secs());
        json!({
            "chatGateway": true,
            "connected": self.connected.load(Ordering::SeqCst),
            "cursor": self.seq.load(Ordering::SeqCst),
            "buffered": self.feed.lock().expect("feed lock").events.len(),
            "lastEventAgeSecs": age,
            "uptimeSecs": self.booted.elapsed().as_secs(),
        })
    }
}

/// The one gateway instance, shared by the HTTP threads and the session.
fn gateway() -> Arc<Gateway> {
    static GATEWAY: OnceLock<Arc<Gateway>> = OnceLock::new();
    Arc::clone(GATEWAY.get_or_init(|| Gateway::new(MAX_EVENTS)))
}

/// Start the gateway. Returns the port actually bound (`port = 0` picks a
/// free one, which is what the tests use).
pub fn start(port: u16) -> std::io::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let bound = listener.local_addr()?.port();

    std::thread::Builder::new()
        .name("gateway-http".into())
        .spawn(move || serve(listener, gateway()))
        .map_err(std::io::Error::other)?;
    std::thread::Builder::new()
        .name("gateway-eventsub".into())
        .spawn(session_loop)
        .map_err(std::io::Error::other)?;

    log(&format!("[INFO] Chat gateway listening on 127.0.0.1:{bound}"));
    Ok(bound)
}

/// Accept loop: one short-lived thread per connection.
fn serve(listener: TcpListener, gateway: Arc<Gateway>) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let gateway = Arc::clone(&gateway);
        std::thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
            if let Ok(head) = read_head(&stream) {
                let (status, body) = route(&head, &gateway);
                write_response(&mut stream, status, &body);
            }
        });
    }
}

/// Read the request head: everything up to the blank line, capped so a client
/// that never finishes cannot hold a thread.
fn read_head(stream: &TcpStream) -> std::io::Result<String> {
    let mut reader = std::io::BufReader::with_capacity(1024, stream.try_clone()?);
    let mut head = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while head.len() < 8192 && reader.read(&mut byte)? == 1 {
        head.push(byte[0]);
        if head.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

fn route(head: &str, gateway: &Arc<Gateway>) -> (u16, Value) {
    let request_line = head.lines().next().unwrap_or_default();
    let mut words = request_line.split_whitespace();
    let method = words.next().unwrap_or_default();
    let target = words.next().unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    match (method, path) {
        ("GET", "/v1/info") => (200, gateway.info()),
        ("GET", "/v1/chat") => (200, gateway.chat(cursor_of(query))),
        _ => (404, json!({ "error": "not found" })),
    }
}

fn cursor_of(query: &str) -> u64 {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == "cursor")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0)
}

fn write_response(stream: &mut TcpStream, status: u16, body: &Value) {
    let body = serde_json::to_vec(body).unwrap_or_default();
    let reason = if status == 200 { "OK" } else { "Not Found" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
}

// ---------------------------------------------------------------- EventSub

/// Reconnect loop. The backoff only resets after a session that lived, so a
/// permanent failure (a full subscription cap, a revoked token) cannot turn
/// into a 1 Hz retry storm.
fn session_loop() {
    let gateway = gateway();
    let mut failures: u32 = 0;
    loop {
        let began = Instant::now();
        let outcome = session(&gateway);
        if began.elapsed() >= HEALTHY_SESSION {
            failures = 0;
        } else {
            failures = failures.saturating_add(1);
        }
        if let Err(reason) = outcome {
            log(&format!("[ERROR] EventSub session ended: {reason}"));
        }
        let wait = (BACKOFF_START_MS * 2u64.saturating_pow(failures.min(6))).min(BACKOFF_MAX_MS);
        log(&format!("[INFO] Reconnecting EventSub in {wait} ms"));
        std::thread::sleep(Duration::from_millis(wait));
    }
}

/// One WebSocket session: subscribe on welcome, forward chat events, end on
/// close or error.
fn session(gateway: &Arc<Gateway>) -> Result<(), String> {
    let account = twitch_auth::store::preferred_chat_account();
    let token = twitch_auth::valid_token(account).map_err(|e| e.to_string())?;
    let client_id =
        twitch_auth::store::client_id().map_err(|e| e.to_string())?;
    let chat_user = twitch_auth::store::load(account).ok_or("no chat token stored")?;
    let host = twitch_auth::store::load(twitch_auth::Account::Broadcaster)
        .ok_or("no broadcaster token stored")?;
    if chat_user.user_id.is_empty() || host.user_id.is_empty() {
        return Err("Twitch user ids missing".to_string());
    }

    // A previous run can leave its own subscription behind, and that slot
    // counts against the cap. Only the id this gateway wrote is deleted.
    free_own_subscription(&client_id, &token);

    let (mut socket, _response) =
        tungstenite::connect(EVENTSUB_URL).map_err(|e| e.to_string())?;
    gateway.connected.store(true, Ordering::SeqCst);
    log("[INFO] EventSub WebSocket connected");

    let condition = json!({
        "broadcaster_user_id": host.user_id,
        "user_id": chat_user.user_id,
    });

    while let Ok(message) = socket.read() {
        let Message::Text(text) = message else { continue };
        let Ok(frame) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let kind = frame
            .pointer("/metadata/message_type")
            .and_then(Value::as_str)
            .unwrap_or_default();

        match kind {
            "session_welcome" => {
                let Some(session_id) = frame
                    .pointer("/payload/session/id")
                    .and_then(Value::as_str)
                else {
                    continue;
                };
                match subscribe(&client_id, &token, &condition, session_id) {
                    Ok(Some(id)) => {
                        log("[INFO] Subscribed to channel.chat.message");
                        gateway.connected.store(true, Ordering::SeqCst);
                        // A re-subscribe mints a new id: free the superseded
                        // one, or every reconnect spends a slot.
                        let superseded = replace_own_id(&id);
                        for old in superseded {
                            delete_subscription(&client_id, &token, &old);
                        }
                    }
                    Ok(None) => {
                        gateway.connected.store(false, Ordering::SeqCst);
                        return Err("subscription refused by Twitch".to_string());
                    }
                    Err(reason) => {
                        gateway.connected.store(false, Ordering::SeqCst);
                        return Err(reason);
                    }
                }
            }
            "notification" => {
                if let Some(event) = frame.pointer("/payload/event") {
                    gateway.push(event.clone());
                }
            }
            "revocation" => return Err("authorization revoked".to_string()),
            _ => {}
        }
    }
    gateway.connected.store(false, Ordering::SeqCst);
    Ok(())
}

fn subscribe(
    client_id: &str,
    token: &str,
    condition: &Value,
    session_id: &str,
) -> Result<Option<String>, String> {
    let body = json!({
        "type": "channel.chat.message",
        "version": "1",
        "condition": condition,
        "transport": { "method": "websocket", "session_id": session_id },
    });
    let response = reqwest::blocking::Client::new()
        .post(SUBSCRIPTIONS_URL)
        .header("Authorization", format!("Bearer {token}"))
        .header("Client-Id", client_id)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .map_err(|e| e.to_string())?;
    let status = response.status();
    let text = response.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        // The body carries the reason, and for a full cap it is the only
        // place that says so.
        let detail: String = text.chars().take(200).collect();
        return Err(format!("HTTP {status}: {detail}"));
    }
    Ok(serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| {
            v.pointer("/data/0/id")
                .and_then(Value::as_str)
                .map(str::to_string)
        }))
}

fn delete_subscription(client_id: &str, token: &str, id: &str) {
    let url = format!("{SUBSCRIPTIONS_URL}?id={id}");
    match reqwest::blocking::Client::new()
        .delete(&url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Client-Id", client_id)
        .send()
    {
        // 404 means the subscription is already gone, which is the state we
        // wanted: not an error worth a warning line.
        Ok(response) if response.status().is_success() || response.status().as_u16() == 404 => {
            log(&format!("[INFO] Freed EventSub subscription {id}"));
        }
        Ok(response) => log(&format!(
            "[WARN] Could not free subscription {id}: HTTP {}",
            response.status()
        )),
        Err(error) => log(&format!("[WARN] Could not free subscription {id}: {error}")),
    }
}

fn free_own_subscription(client_id: &str, token: &str) {
    if let Some(id) = read_own_id() {
        delete_subscription(client_id, token, &id);
        clear_own_id();
    }
}

// ------------------------------------------------- own subscription record

fn own_id_path() -> PathBuf {
    config::state_dir().join("eventsub_gateway.json")
}

fn read_own_id() -> Option<String> {
    let raw = std::fs::read_to_string(own_id_path()).ok()?;
    serde_json::from_str::<Value>(&raw)
        .ok()
        .and_then(|v| v.get("id")?.as_str().map(str::to_string))
}

fn write_own_id(id: &str) {
    if let Some(parent) = own_id_path().parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(own_id_path(), json!({ "id": id }).to_string());
}

fn clear_own_id() {
    let _ = std::fs::remove_file(own_id_path());
}

/// Record `id` as ours and return the id it replaced.
fn replace_own_id(id: &str) -> Vec<String> {
    let previous = read_own_id();
    write_own_id(id);
    previous.into_iter().collect()
}

// ------------------------------------------------------------------- log

/// Append one line to the Argus log directory, where the GUI log viewer
/// already reads.
fn log(line: &str) {
    let path = config::captured_log_dir().join("gateway.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let line = format!("[{}] {line}", stamp());
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| writeln!(file, "{line}"))
    {
        Ok(()) => eprintln!("{line}"),
        // A log we cannot write is not worth a panic, but it must not be
        // silent either: the GUI log viewer reads this file.
        Err(error) => eprintln!("[ERROR] gateway log unavailable: {error}"),
    }
}

/// UTC `HH:MM:SS`, enough to line the gateway up with the bot logs.
fn stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600 % 24,
        secs / 60 % 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gateway(cap: usize) -> Arc<Gateway> {
        Gateway::new(cap)
    }

    #[test]
    fn a_fresh_client_gets_the_whole_feed() {
        let gw = gateway(10);
        for i in 0..3 {
            gw.push(json!({ "n": i }));
        }
        let reply = gw.chat(0);
        assert_eq!(reply["events"].as_array().unwrap().len(), 3);
        assert_eq!(reply["cursor"], 3);
        assert_eq!(reply["dropped"], false, "a new client lost nothing");
    }

    #[test]
    fn a_pull_returns_only_what_is_new() {
        let gw = gateway(10);
        for i in 0..3 {
            gw.push(json!({ "n": i }));
        }
        let reply = gw.chat(2);
        let events = reply["events"].as_array().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["seq"], 3);
        assert_eq!(reply["cursor"], 3);
    }

    #[test]
    fn eviction_at_the_cap_reports_a_gap() {
        let gw = gateway(3);
        for i in 0..5 {
            gw.push(json!({ "n": i }));
        }
        // Cursor 1 is gone: the feed starts at 3.
        let stale = gw.chat(1);
        assert_eq!(stale["dropped"], true);
        assert_eq!(stale["cursor"], 5);

        // A client that starts now has nothing to resync.
        assert_eq!(gw.chat(0)["dropped"], false);
        assert_eq!(gw.chat(5)["events"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn info_reports_the_link_and_the_feed() {
        let gw = gateway(3);
        gw.push(json!({ "message": { "text": "ciao" } }));
        let info = gw.info();
        assert_eq!(info["chatGateway"], true);
        assert_eq!(info["cursor"], 1);
        assert_eq!(info["buffered"], 1);
        assert!(info["lastEventAgeSecs"].as_u64().is_some());
    }

    #[test]
    fn cursor_is_read_from_the_query() {
        assert_eq!(cursor_of("cursor=42"), 42);
        assert_eq!(cursor_of("a=1&cursor=7"), 7);
        assert_eq!(cursor_of(""), 0);
        assert_eq!(cursor_of("cursor=abc"), 0);
    }

    #[test]
    fn the_router_answers_the_two_endpoints() {
        let gw = gateway(3);
        gw.push(json!({ "n": 1 }));
        assert_eq!(route("GET /v1/info HTTP/1.1\r\n", &gw).0, 200);
        assert_eq!(route("GET /v1/chat?cursor=0 HTTP/1.1\r\n", &gw).0, 200);
        assert_eq!(route("GET /nope HTTP/1.1\r\n", &gw).0, 404);
        assert_eq!(route("POST /v1/chat HTTP/1.1\r\n", &gw).0, 404);
    }

    /// The hand-rolled reader is the risky part: it must stop at the blank
    /// line and survive a request split across packets.
    #[test]
    fn read_head_stops_at_the_blank_line() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let request = b"GET /v1/info HTTP/1.1\r\nHost: x\r\n\r\nextra body".to_vec();

        // The client half: send the head in two packets, then keep the
        // connection open with a body that must never be read.
        let writer = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            let _ = stream.write_all(&request[..20]);
            std::thread::sleep(Duration::from_millis(50));
            let _ = stream.write_all(&request[20..]);
            std::thread::sleep(Duration::from_millis(300));
        });

        let (server, _) = listener.accept().unwrap();
        let head = read_head(&server).unwrap();
        writer.join().unwrap();

        assert!(head.starts_with("GET /v1/info"));
        assert!(head.ends_with("\r\n\r\n"), "head was {head:?}");
        assert!(!head.contains("extra body"));
    }

    /// Manual smoke test against the real Twitch API. It holds a subscription
    /// slot and needs stored credentials, so it never runs by accident:
    /// `cargo test -p argus_lib -- --ignored --nocapture`.
    #[test]
    #[ignore = "talks to Twitch and holds a subscription slot"]
    fn the_gateway_comes_up_for_real() {
        let port = start(0).expect("bind");
        std::thread::sleep(Duration::from_secs(20));

        let info = fetch(port, "/v1/info");
        println!("/v1/info -> {info}");
        assert_eq!(info["chatGateway"], true);
        assert_eq!(
            info["connected"], true,
            "the EventSub session did not come up, check gateway.log"
        );

        let chat = fetch(port, "/v1/chat?cursor=0");
        let events = chat["events"].as_array().map_or(0, Vec::len);
        println!("/v1/chat -> {events} event(s)");
        assert!(chat["cursor"].is_u64());
    }

    /// Minimal client for the smoke test: one request, read the whole reply.
    fn fetch(port: u16, path: &str) -> Value {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        let _ = stream.write_all(request.as_bytes());
        let mut raw = Vec::new();
        let _ = stream.read_to_end(&mut raw);
        let text = String::from_utf8_lossy(&raw);
        let body = text.split_once("\r\n\r\n").map_or("{}", |(_, body)| body);
        serde_json::from_str(body).unwrap_or_else(|e| panic!("bad JSON from {path}: {e}"))
    }
}
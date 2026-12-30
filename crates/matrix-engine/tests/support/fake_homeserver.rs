//! Scriptable fake homeserver for sync-flapping tests: speaks just enough Matrix (login, versions,
//! whoami, sliding sync) over loopback HTTP/1.1. Run it in the same current-thread runtime as the
//! client with `start_paused(true)`: every delay below is virtual, so the tests are instant and
//! deterministic. Only paths and statuses are logged, never tokens or bodies.
#![allow(dead_code)]
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Notify,
    time::{Instant, sleep},
};

/// What the sliding-sync endpoint does with requests that carry a `pos` (the long-polls).
#[derive(Clone, Copy, Debug)]
pub enum SyncMode {
    /// Hold for the client's `timeout`, then answer an empty delta.
    Normal,
    /// A proxy with an idle timeout: hold this long, then close the socket without answering.
    DropAfter(Duration),
    /// A real server error, answered at once.
    Status(u16),
}

struct State {
    sync: SyncMode,
    /// Network down: every new connection is closed unanswered, held long-polls are cut.
    outage: bool,
    /// Mute server: TCP stays open but sliding sync is never answered (held forever), including
    /// requests already in flight when it turns on.
    mute: bool,
    /// The encryption sync (the one with to-device) is refused with this 400 errcode; the room list is not.
    reject_encryption: Option<&'static str>,
    pos: u64,
    rate_limited_join: bool,
    /// Presence requests are never answered.
    presence_held: bool,
    /// Classic `/v3/sync` hands out a `s…` token; sliding sync refuses it as `to_device.since`
    /// with this message.
    bad_to_device: Option<&'static str>,
    /// Sliding sync lists this joined room.
    room: Option<&'static str>,
    /// `/members` answers after the delay with this status and this many joined users; None: never answered.
    members: Option<(u16, usize, Duration)>,
    log: Vec<(Duration, String)>,
}

#[derive(Clone)]
pub struct Fake {
    pub url: String,
    state: Arc<Mutex<State>>,
    cut: Arc<Notify>,
    t0: Instant,
}

impl Fake {
    pub async fn start() -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Fake {
            url: format!("http://{}", listener.local_addr().unwrap()),
            state: Arc::new(Mutex::new(State {
                sync: SyncMode::Normal,
                outage: false,
                mute: false,
                reject_encryption: None,
                pos: 0,
                rate_limited_join: false,
                presence_held: false,
                bad_to_device: None,
                room: None,
                members: None,
                log: Vec::new(),
            })),
            cut: Arc::new(Notify::new()),
            t0: Instant::now(),
        };
        let server = fake.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(server.clone().serve(socket));
            }
        });
        fake
    }

    pub fn rate_limit_join(&self) {
        self.state.lock().unwrap().rate_limited_join = true;
    }

    pub fn hold_presence(&self) {
        self.state.lock().unwrap().presence_held = true;
    }
    pub fn refuse_classic_token(&self, message: &'static str) {
        self.state.lock().unwrap().bad_to_device = Some(message);
    }

    /// One joined room in every sliding answer; its `/members` is never answered.
    pub fn join_room(&self, room: &'static str) {
        self.state.lock().unwrap().room = Some(room);
    }

    pub fn serve_members(&self, status: u16, joined: usize, after: Duration) {
        self.state.lock().unwrap().members = Some((status, joined, after));
    }

    pub fn set_sync(&self, mode: SyncMode) {
        // A 500 must also reach a long-poll already held, not only the next request.
        let cut = matches!(mode, SyncMode::Status(_));
        self.state.lock().unwrap().sync = mode;
        if cut {
            self.cut.notify_waiters();
        }
    }
    pub fn reject_encryption(&self, errcode: Option<&'static str>) {
        self.state.lock().unwrap().reject_encryption = errcode;
        // A long-poll already held must not delay the next refusal.
        if errcode.is_some() {
            self.cut.notify_waiters();
        }
    }
    /// Mute server from now on: accept, read, never answer sliding sync, never close.
    pub fn set_mute(&self, on: bool) {
        self.state.lock().unwrap().mute = on;
    }
    pub fn set_outage(&self, down: bool) {
        self.state.lock().unwrap().outage = down;
        if down {
            self.cut.notify_waiters();
        }
    }
    /// Requests seen so far as (virtual time since start, "METHOD kind -> outcome").
    pub fn log(&self) -> Vec<(Duration, String)> {
        self.state.lock().unwrap().log.clone()
    }
    pub fn count(&self, kind: &str) -> usize {
        self.log().iter().filter(|(_, l)| l.contains(kind)).count()
    }

    fn note(&self, line: String) {
        let at = self.t0.elapsed();
        self.state.lock().unwrap().log.push((at, line));
    }

    async fn serve(self, mut socket: TcpStream) {
        let Some((method, path, body)) = read_request(&mut socket).await else {
            return;
        };
        if self.state.lock().unwrap().outage {
            self.note(format!("{method} {} -> dropped (outage)", kind(&path)));
            return;
        }
        let bad_to_device = self.state.lock().unwrap().bad_to_device;
        let reply = match kind(&path) {
            "sliding" if bad_to_device.is_some() && path.contains("/v3/sync") => Some((200, r#"{"next_batch":"s72_1"}"#.to_owned())),
            "sliding" if bad_to_device.is_some() && body.contains(r#""since":"s72_1""#) => Some((
                400,
                serde_json::json!({"errcode": "M_INVALID_PARAM", "error": bad_to_device}).to_string(),
            )),
            "login" => Some((
                200,
                r#"{"user_id":"@a:fake.test","access_token":"t","device_id":"D"}"#.to_owned(),
            )),
            "redirect" => Some((307, String::new())),
            "versions" => Some((
                200,
                r#"{"versions":["v1.11"],"unstable_features":{}}"#.to_owned(),
            )),
            "whoami" => Some((
                200,
                r#"{"user_id":"@a:fake.test","device_id":"D"}"#.to_owned(),
            )),
            "sliding" if body.contains(r#""conn_id":"encryption""#) => {
                let reject = self.state.lock().unwrap().reject_encryption;
                match reject {
                    Some(errcode) => {
                        self.note(format!("{method} encryption rejected {errcode}"));
                        Some((400, format!(r#"{{"errcode":"{errcode}","error":"refused"}}"#)))
                    }
                    None => {
                        let reply = self.sliding(&path).await;
                        if reply.is_some() {
                            self.note(format!("{method} encryption accepted"));
                        }
                        reply
                    }
                }
            }
            "sliding" => self.sliding(&path).await,
            "members" => {
                self.note(format!("{method} members -> held"));
                let members = self.state.lock().unwrap().members;
                match members {
                    Some((status, joined, after)) => {
                        sleep(after).await;
                        Some((status, if status == 200 { members_body(joined) } else { r#"{"errcode":"M_UNKNOWN","error":"boom"}"#.to_owned() }))
                    }
                    None => {
                        sleep(Duration::from_secs(86400)).await;
                        None
                    }
                }
            }
            "presence" if self.state.lock().unwrap().presence_held => {
                self.note(format!("{method} presence -> held"));
                sleep(Duration::from_secs(86400)).await;
                None
            }
            "profile" => Some((200, r#"{"displayname":"Bob"}"#.to_owned())),
            "join" if self.state.lock().unwrap().rate_limited_join => Some((
                429,
                r#"{"errcode":"M_LIMIT_EXCEEDED","error":"Slow down","retry_after_ms":300000}"#.to_owned(),
            )),
            "join" => Some((
                502,
                r#"{"errcode":"M_UNKNOWN","error":"Several servers failed"}"#.to_owned(),
            )),
            _ => Some((
                404,
                r#"{"errcode":"M_UNRECOGNIZED","error":"x"}"#.to_owned(),
            )),
        };
        // None: socket dropped, the client sees a closed connection.
        if let Some((status, body)) = reply {
            let kind = kind(&path);
            let via = if kind == "join" {
                path.split_once('?').into_iter().flat_map(|(_, query)| query.split('&'))
                    .filter(|pair| pair.starts_with("via="))
                    .collect::<Vec<_>>().join("&")
            } else {
                String::new()
            };
            self.note(format!("{method} {kind} -> {status} {via}").trim_end().to_owned());
            let extra_header = match status {
                307 => "Location: /_matrix/client/versions\r\n",
                429 => "Retry-After: 300\r\n",
                _ => "",
            };
            let head = format!(
                "HTTP/1.1 {status} X\r\n{extra_header}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            // The client may have given up already (its own timeout): ignore.
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(body.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    }

    /// None = close the connection without answering.
    async fn sliding(&self, path: &str) -> Option<(u16, String)> {
        self.hold_if_mute().await;
        let mode = self.state.lock().unwrap().sync;
        let long_poll = path.contains("pos=");
        let timeout = param(path, "timeout").map_or(Duration::ZERO, Duration::from_millis);
        match mode {
            SyncMode::Status(code) => {
                let errcode = if code == 401 {
                    "M_UNKNOWN_TOKEN"
                } else {
                    "M_UNKNOWN"
                };
                return Some((
                    code,
                    format!(r#"{{"errcode":"{errcode}","error":"boom","soft_logout":false}}"#),
                ));
            }
            SyncMode::DropAfter(wait) if long_poll => {
                self.note(format!("sliding -> held {}s then closed", wait.as_secs()));
                tokio::select! { _ = sleep(wait) => {}, _ = self.cut.notified() => {} }
                return None;
            }
            _ => {}
        }
        if long_poll {
            tokio::select! { _ = sleep(timeout) => {}, _ = self.cut.notified() => return None }
            self.hold_if_mute().await;
        }
        let (pos, room, joined) = {
            let mut state = self.state.lock().unwrap();
            state.pos += 1;
            (state.pos, state.room, state.members.map_or(2, |m| m.1))
        };
        // Lazy loading: only two member events come with the sync, the rest with `/members`.
        let loaded = format!("{},{}", member_event(0), member_event(1));
        let rooms = room.map_or(String::new(), |id| {
            format!(
                r#""{id}":{{"joined_count":{joined},"required_state":[{loaded},{{"type":"m.room.create","state_key":"","sender":"@a:fake.test","event_id":"$c","origin_server_ts":1,"content":{{"room_version":"10","creator":"@a:fake.test"}}}},{{"type":"m.room.power_levels","state_key":"","sender":"@a:fake.test","event_id":"$p","origin_server_ts":1,"content":{{"users":{{"@a:fake.test":100}}}}}}]}}"#
            )
        });
        let count = usize::from(room.is_some());
        Some((
            200,
            format!(
                r#"{{"pos":"{pos}","lists":{{"all_rooms":{{"count":{count}}}}},"rooms":{{{rooms}}},"extensions":{{}}}}"#
            ),
        ))
    }
}

impl Fake {
    async fn hold_if_mute(&self) {
        if self.state.lock().unwrap().mute {
            self.note("sliding -> MUTED (held, no answer)".to_owned());
            sleep(Duration::from_secs(86400)).await;
        }
    }
}

fn member_event(i: usize) -> String {
    format!(
        r#"{{"type":"m.room.member","room_id":"!r:fake.test","state_key":"@u{i}:fake.test","sender":"@u{i}:fake.test","event_id":"$m{i}","origin_server_ts":1,"content":{{"membership":"join","displayname":"User {i}","avatar_url":"mxc://fake.test/{i}"}}}}"#
    )
}

fn members_body(joined: usize) -> String {
    format!(r#"{{"chunk":[{}]}}"#, (0..joined).map(member_event).collect::<Vec<_>>().join(","))
}

fn kind(path: &str) -> &'static str {
    if path == "/redirect" {
        "redirect"
    } else if path.contains("/login") {
        "login"
    } else if path.contains("/versions") {
        "versions"
    } else if path.contains("/account/whoami") {
        "whoami"
    } else if path.contains("/members") {
        "members"
    } else if path.contains("/presence/") {
        "presence"
    } else if path.contains("/profile/") {
        "profile"
    } else if path.contains("/join/") {
        "join"
    } else if path.contains("/sync") {
        "sliding"
    } else {
        "other"
    }
}

fn param(path: &str, key: &str) -> Option<u64> {
    let query = path.split_once('?')?.1;
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
}

/// Reads method, path and body; None when the peer closed first.
async fn read_request(socket: &mut TcpStream) -> Option<(String, String, String)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let length = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")?
                .trim()
                .parse()
                .ok()
        })
        .unwrap_or(0usize);
    while buf.len() < head_end + length {
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let mut line = head.lines().next()?.split(' ');
    let body = String::from_utf8_lossy(&buf[head_end..]).into_owned();
    Some((line.next()?.to_owned(), line.next()?.to_owned(), body))
}

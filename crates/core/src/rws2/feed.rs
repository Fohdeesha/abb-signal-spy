use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, TrySendError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use super::session::{wall_ms, Failure, Session};
use super::ws::{self, Message, WsConn};
use super::xhtml;

pub const PROTOCOL: &str = "rws_subscription";
pub const POLL_PATH: &str = "/poll";
pub const PING_EVERY: Duration = Duration::from_secs(5);
pub const SILENT_TOO_LONG: Duration = Duration::from_secs(16);
pub const OPEN_DEADLINE: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Subscribed {
    pub status: u16,
    pub group: Option<String>,
    pub location: Option<String>,
    pub path_used: String,
    pub upgrade_status: u16,
    pub upgrade_millis: f64,
    pub tries: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FeedEvent {
    Binary { wall_ms: u64, data: Vec<u8> },
    Text { wall_ms: u64, data: Vec<u8> },
    Ended { wall_ms: u64, why: String, by_us: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub enum SubscribeError {
    Request(Failure),
    Refused { status: u16, text: String },
    Feed(Vec<String>),
}

impl std::fmt::Display for SubscribeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SubscribeError::Request(e) => write!(f, "the subscription request failed ({e})"),
            SubscribeError::Refused { status, text } => write!(f, "the controller refused the subscription (HTTP {status}: {text})"),
            SubscribeError::Feed(tries) => write!(f, "the live feed did not open ({})", tries.join("; ")),
        }
    }
}

pub fn path_of(location: &str) -> Option<String> {
    let rest = location.split_once("://").map(|(_, r)| r).unwrap_or(location);
    let at = rest.find('/')?;
    Some(rest[at..].to_string())
}

pub fn subscribe(s: &mut Session, resource: &str, priority: u8) -> Result<(WsConn, Subscribed), SubscribeError> {
    let body = format!("resources=1&1={resource}&1-p={priority}");
    let r = s.post("/subscription", &body).map_err(SubscribeError::Request)?;
    if !(200..300).contains(&r.status) {
        let text = String::from_utf8_lossy(&r.body).into_owned();
        let msg = xhtml::parse(&text).status().map(|st| st.msg).unwrap_or_else(|| text.chars().take(200).collect());
        return Err(SubscribeError::Refused { status: r.status, text: msg });
    }
    let doc = xhtml::parse(&String::from_utf8_lossy(&r.body));
    let group = doc.link("group").and_then(|g| g.rsplit('/').next()).map(str::to_string);
    let location = r.header("location").map(str::to_string).or_else(|| doc.link("self").map(str::to_string));
    let mut paths = vec![POLL_PATH.to_string()];
    if let Some(p) = location.as_deref().and_then(path_of)
        && !paths.contains(&p)
    {
        paths.push(p);
    }
    let cookie = s.cookie_header();
    let auth = s.auth_header();
    let mut tries = Vec::new();
    for p in paths {
        let req = ws::Request { path: &p, protocol: PROTOCOL, cookie: &cookie, authorization: &auth };
        match ws::connect(s.target(), &req, OPEN_DEADLINE) {
            Ok((conn, up)) => {
                tries.push(format!("{p}: opened"));
                let sub = Subscribed { status: r.status, group, location, path_used: p, upgrade_status: up.status, upgrade_millis: up.millis, tries };
                return Ok((conn, sub));
            }
            Err(e) => tries.push(format!("{p}: {e}")),
        }
    }
    Err(SubscribeError::Feed(tries))
}

pub struct Feed {
    rx: Receiver<FeedEvent>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<WsStats>>,
    dropped: Arc<AtomicU64>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct WsStats {
    pub messages: u64,
    pub bytes: u64,
    pub pings_sent: u64,
    pub pings_answered: u64,
}

fn now_ms() -> u64 {
    wall_ms(SystemTime::now())
}

pub fn spawn(ws: WsConn, capacity: usize) -> Feed {
    spawn_with(ws, capacity, PING_EVERY, SILENT_TOO_LONG)
}

pub fn spawn_with(mut ws: WsConn, capacity: usize, ping_every: Duration, silent_too_long: Duration) -> Feed {
    let (tx, rx) = sync_channel(capacity.max(1));
    let stop = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicU64::new(0));
    let (stop2, dropped2) = (stop.clone(), dropped.clone());
    let join = std::thread::Builder::new()
        .name("rws2-feed".into())
        .spawn(move || {
            let mut stats = WsStats::default();
            let mut last_ping = Instant::now();
            let ended = |why: String, by_us: bool| FeedEvent::Ended { wall_ms: now_ms(), why, by_us };
            let send = |ev: FeedEvent, critical: bool| {
                if critical {
                    let _ = tx.send(ev);
                } else if let Err(TrySendError::Full(_)) = tx.try_send(ev) {
                    dropped2.fetch_add(1, Ordering::Relaxed);
                }
            };
            loop {
                if stop2.load(Ordering::Relaxed) {
                    ws.close(1000);
                    send(ended("closed by this program".into(), true), true);
                    break;
                }
                match ws.next(Duration::from_millis(250)) {
                    Ok(Some(Message::Binary(data))) => {
                        stats.messages += 1;
                        stats.bytes += data.len() as u64;
                        send(FeedEvent::Binary { wall_ms: now_ms(), data }, false);
                    }
                    Ok(Some(Message::Text(data))) => {
                        stats.messages += 1;
                        stats.bytes += data.len() as u64;
                        send(FeedEvent::Text { wall_ms: now_ms(), data }, false);
                    }
                    Ok(Some(Message::Close { code, reason })) => {
                        ws.close(1000);
                        send(ended(format!("the controller closed the live feed (code {}{}{})", code.map(|c| c.to_string()).unwrap_or_else(|| "none".into()), if reason.is_empty() { "" } else { ", " }, reason), false), true);
                        break;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        ws.close(1011);
                        send(ended(e.to_string(), false), true);
                        break;
                    }
                }
                if ws.silent_for() >= silent_too_long {
                    ws.close(1001);
                    send(ended("the controller went silent and answers no pings".into(), false), true);
                    break;
                }
                if last_ping.elapsed() >= ping_every {
                    last_ping = Instant::now();
                    if let Err(e) = ws.ping(b"spy") {
                        send(ended(format!("a keep-alive ping failed ({e})"), false), true);
                        break;
                    }
                    stats.pings_sent += 1;
                }
            }
            stats.pings_answered = ws.pings_answered;
            stats
        })
        .expect("the feed thread starts");
    Feed { rx, stop, join: Some(join), dropped }
}

impl Feed {
    pub fn recv_timeout(&self, d: Duration) -> Option<FeedEvent> {
        match self.rx.recv_timeout(d) {
            Ok(e) => Some(e),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => None,
        }
    }
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
    pub fn finish(mut self) -> (Vec<FeedEvent>, WsStats) {
        self.wind_down()
    }

    fn wind_down(&mut self) -> (Vec<FeedEvent>, WsStats) {
        self.stop.store(true, Ordering::Relaxed);
        let mut rest = Vec::new();
        let Some(join) = self.join.take() else { return (rest, WsStats::default()) };
        while !join.is_finished() {
            rest.extend(self.rx.recv_timeout(Duration::from_millis(5)));
        }
        rest.extend(self.rx.try_iter());
        (rest, join.join().unwrap_or_default())
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.wind_down();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_feed_path_is_taken_from_any_form_of_location() {
        assert_eq!(path_of("wss://127.0.0.1:91/poll/70").as_deref(), Some("/poll/70"));
        assert_eq!(path_of("ws://[fe80::1]:80/poll/3").as_deref(), Some("/poll/3"));
        assert_eq!(path_of("/poll/9").as_deref(), Some("/poll/9"));
        assert_eq!(path_of("wss://host-only"), None);
    }
}

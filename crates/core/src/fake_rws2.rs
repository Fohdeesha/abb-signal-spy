use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::rws2::{b64, ws};
use crate::sample::{encode_rad, Record, RecordValues, ValueKind};

#[derive(Debug, Clone, PartialEq)]
pub struct FakeSignal {
    pub kind: ValueKind,
    pub period_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Faults {
    pub answer_delay_ms: u64,
    pub idle_close_ms: Option<u64>,
    pub close_after_requests: Option<u32>,
    pub swallow_define_answer_every: Option<u32>,
    pub chunked: bool,
    pub refuse_bare_poll: bool,
    pub ws_close_after_frames: Option<u64>,
    pub ws_fragment: bool,
    pub ws_ping_every_ms: Option<u64>,
    pub ws_garbage_after_frames: Option<u64>,
    pub ws_dead_after_frames: Option<u64>,
    pub refuse_subscription: bool,
    pub stall_ms_on: Option<(String, u64)>,
    pub hang_up_all: bool,
    pub busy_every: Option<u32>,
    pub busy_always_after: Option<u32>,
    pub refuse_login_after: Option<u32>,
    pub garble_define_answer_at: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct Behaviour {
    pub user: String,
    pub password: String,
    pub signals: BTreeMap<u32, FakeSignal>,
    pub unavailable: Vec<u32>,
    pub axis_one_only: Vec<u32>,
    pub exclusive: Vec<(u32, u32)>,
    pub limited: Vec<(Vec<u32>, usize)>,
    pub units: Vec<(String, u8)>,
    pub slots: usize,
    pub pool_top: u32,
    pub held_streams: u32,
    pub held_slots: usize,
    pub rw_version: String,
    pub system_name: String,
    pub system_id: String,
    pub ctrl_type: String,
    pub options: Vec<String>,
    pub elog_capacity: usize,
    pub domain_capacity: usize,
    pub digest_login: bool,
    pub no_infostream: bool,
    pub system_failure: bool,
    pub program_running: bool,
    pub moving_axes: Vec<u8>,
    pub text_places: u32,
    pub faults: Faults,
}

impl Default for Behaviour {
    fn default() -> Behaviour {
        let mut signals = BTreeMap::new();
        for n in [4000u32, 4001, 4002, 4003, 9876] {
            signals.insert(n, FakeSignal { kind: ValueKind::Float, period_ms: if n == 9876 { 24 } else { 4 } });
        }
        signals.insert(221, FakeSignal { kind: ValueKind::String, period_ms: 4 });
        signals.insert(4100, FakeSignal { kind: ValueKind::Int, period_ms: 4 });
        Behaviour {
            user: crate::rws::DEFAULT_USER.into(),
            password: "robotics".into(),
            signals,
            unavailable: vec![970, 1246],
            axis_one_only: Vec::new(),
            exclusive: Vec::new(),
            limited: Vec::new(),
            units: vec![("ROB_1".into(), 6), ("ROB_2".into(), 6)],
            slots: 5,
            pool_top: 227,
            held_streams: 0,
            held_slots: 1,
            rw_version: "7.21.2+383".into(),
            system_name: "fake-omnicore".into(),
            system_id: "{00000000-FA4E-4C0E-8000-0000000000B7}".into(),
            ctrl_type: "VIRTUAL_CONTROLLER".into(),
            options: vec!["RobotControl Base".into(), "3114-1 Multitasking".into(), "Two robots".into()],
            elog_capacity: 1000,
            domain_capacity: 50,
            digest_login: false,
            no_infostream: false,
            system_failure: false,
            program_running: false,
            moving_axes: Vec::new(),
            text_places: 4,
            faults: Faults::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Owner {
    Held,
    Session(u64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FakeStream {
    pub owner: Owner,
    pub signal: u32,
    pub unit: String,
    pub axis: u8,
    pub sample_rate: u32,
    pub log_period: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ElogEntry {
    pub seq: u64,
    pub domain: u32,
    pub code: u32,
    pub kind: u8,
    pub title: String,
    pub desc: String,
}

#[derive(Debug, Default)]
struct Sess {
    id: u64,
    protocol_ascii: bool,
    started: bool,
    alive: bool,
    subscribed: bool,
}

#[derive(Debug, Default)]
pub struct Log {
    pub requests: Vec<(String, String, String)>,
    pub connections: u32,
    pub upgrades: Vec<String>,
    pub pongs: u32,
    pub peak_streams: usize,
}

#[derive(Debug, Default)]
struct State {
    b: Option<Behaviour>,
    sessions: HashMap<String, Sess>,
    next_session: u64,
    slots: Vec<Owner>,
    refused_connects: u32,
    streams: BTreeMap<u32, FakeStream>,
    elog: Vec<ElogEntry>,
    next_seq: u64,
    log: Log,
    defines_seen: u32,
    asked: u32,
    refused_logins: u32,
    logins_seen: u32,
    started_at: Option<Instant>,
}

impl State {
    fn b(&self) -> &Behaviour {
        self.b.as_ref().expect("behaviour set at start")
    }
    fn clock_ms(&self) -> u64 {
        86_400_000 + self.started_at.map(|t| t.elapsed().as_millis() as u64).unwrap_or(0)
    }
    fn push_elog(&mut self, domain: u32, code: u32, kind: u8, title: &str, desc: &str) {
        self.next_seq += 1;
        let seq = self.next_seq;
        self.elog.push(ElogEntry { seq, domain, code, kind, title: title.into(), desc: desc.into() });
        let cap = if domain == 0 { self.b().elog_capacity } else { self.b().domain_capacity };
        let in_domain = self.elog.iter().filter(|e| e.domain == domain).count();
        if in_domain > cap
            && let Some(i) = self.elog.iter().position(|e| e.domain == domain)
        {
            self.elog.remove(i);
        }
    }
}

pub struct FakeRws2 {
    port: u16,
    state: Arc<Mutex<State>>,
    running: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

struct Req {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Req {
    fn header(&self, n: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str())
    }
    fn cookie(&self, name: &str) -> Option<String> {
        self.header("cookie")?.split(';').filter_map(|c| c.trim().split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
    }
    fn form(&self, key: &str) -> Option<String> {
        self.body.split('&').filter_map(|kv| kv.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
    }
    fn query_value(&self, key: &str) -> Option<String> {
        self.query.split('&').filter_map(|kv| kv.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
    }
}

struct Answer {
    status: u16,
    reason: &'static str,
    headers: Vec<(String, String)>,
    body: String,
    hang_up: bool,
}

fn answer(status: u16, body: impl Into<String>) -> Answer {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    Answer { status, reason, headers: Vec::new(), body: body.into(), hang_up: false }
}

const HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><base href="https://fake/"/></head><body>"#;
const FOOT: &str = "</body></html>";

fn status_page(status: u16, where_: &str, icode: i64) -> Answer {
    answer(status, format!(r#"{HEAD}<div class="status"><span class="code">-1073414146</span><span class="msg">{where_} code:-1073414146 icode:{icode}</span></div>{FOOT}"#))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

impl FakeRws2 {
    pub fn start(b: Behaviour) -> std::io::Result<FakeRws2> {
        let l = TcpListener::bind("127.0.0.1:0")?;
        let port = l.local_addr()?.port();
        l.set_nonblocking(true)?;
        let mut st = State { started_at: Some(Instant::now()), ..State::default() };
        for _ in 0..b.held_slots.min(b.slots) {
            st.slots.push(Owner::Held);
        }
        for i in 0..b.held_streams {
            let id = b.pool_top - i;
            st.streams.insert(id, FakeStream { owner: Owner::Held, signal: 9876, unit: "ROB_1".into(), axis: (i % 6) as u8, sample_rate: 8, log_period: 1 });
        }
        st.b = Some(b);
        let state = Arc::new(Mutex::new(st));
        let running = Arc::new(AtomicBool::new(true));
        let (s2, r2) = (state.clone(), running.clone());
        let thread = std::thread::spawn(move || {
            while r2.load(Ordering::Relaxed) {
                match l.accept() {
                    Ok((sock, _)) => {
                        let (s3, r3) = (s2.clone(), r2.clone());
                        std::thread::spawn(move || serve(sock, s3, r3));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Ok(FakeRws2 { port, state, running, thread: Some(thread) })
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    fn st(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn with<R>(&self, f: impl FnOnce(&mut Behaviour) -> R) -> R {
        let mut st = self.st();
        f(st.b.as_mut().expect("set"))
    }
    pub fn requests(&self) -> Vec<(String, String, String)> {
        self.st().log.requests.clone()
    }
    pub fn connections(&self) -> u32 {
        self.st().log.connections
    }
    pub fn upgrades(&self) -> Vec<String> {
        self.st().log.upgrades.clone()
    }
    pub fn pongs(&self) -> u32 {
        self.st().log.pongs
    }
    pub fn peak_streams(&self) -> usize {
        self.st().log.peak_streams
    }
    pub fn streams(&self) -> BTreeMap<u32, FakeStream> {
        self.st().streams.clone()
    }
    pub fn slots(&self) -> Vec<Owner> {
        self.st().slots.clone()
    }
    pub fn release_held(&self, id: u32) {
        self.st().streams.remove(&id);
    }
    pub fn elog(&self) -> Vec<ElogEntry> {
        self.st().elog.clone()
    }
    pub fn log_event(&self, domain: u32, code: u32, kind: u8, title: &str, desc: &str) {
        self.st().push_elog(domain, code, kind, title, desc);
    }
    pub fn logins_seen(&self) -> u32 {
        self.st().logins_seen
    }
    pub fn refused_logins(&self) -> u32 {
        self.st().refused_logins
    }
    pub fn live_sessions(&self) -> usize {
        self.st().sessions.values().filter(|s| s.alive).count()
    }
    pub fn expire_sessions(&self) {
        for s in self.st().sessions.values_mut() {
            s.alive = false;
            s.started = false;
        }
    }
    pub fn restart(&self) {
        let mut st = self.st();
        st.sessions.clear();
        st.streams.clear();
        st.slots.clear();
        st.refused_connects = 0;
        let (held_slots, held_streams, top) = (st.b().held_slots.min(st.b().slots), st.b().held_streams, st.b().pool_top);
        for _ in 0..held_slots {
            st.slots.push(Owner::Held);
        }
        for i in 0..held_streams {
            st.streams.insert(top - i, FakeStream { owner: Owner::Held, signal: 9876, unit: "ROB_1".into(), axis: (i % 6) as u8, sample_rate: 8, log_period: 1 });
        }
    }
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for FakeRws2 {
    fn drop(&mut self) {
        self.stop();
    }
}

fn read_request(sock: &mut TcpStream, buf: &mut Vec<u8>, running: &AtomicBool, idle: Option<Duration>) -> Option<Req> {
    let started = Instant::now();
    let mut chunk = [0u8; 8192];
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
            let mut lines = head.split("\r\n");
            let first = lines.next()?.to_string();
            let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
            let len: usize = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
            while buf.len() < end + 4 + len {
                let n = sock.read(&mut chunk).ok()?;
                if n == 0 {
                    return None;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + len]).into_owned();
            buf.drain(..end + 4 + len);
            let mut parts = first.split(' ');
            let method = parts.next().unwrap_or("").to_string();
            let target = parts.next().unwrap_or("").to_string();
            let (path, query) = target.split_once('?').map(|(p, q)| (p.to_string(), q.to_string())).unwrap_or((target.clone(), String::new()));
            return Some(Req { method, path, query, headers, body });
        }
        if !running.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(i) = idle
            && buf.is_empty()
            && started.elapsed() > i
        {
            return None;
        }
        match sock.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return None,
        }
    }
}

fn write_answer(sock: &mut TcpStream, a: &Answer, chunked: bool) -> bool {
    let mut head = format!("HTTP/1.1 {} {}\r\nContent-Type: application/xhtml+xml;v=2.0\r\nKeep-Alive: timeout=300, max=2147483646\r\nConnection: Keep-Alive\r\n", a.status, a.reason);
    for (k, v) in &a.headers {
        head += &format!("{k}: {v}\r\n");
    }
    let no_body = a.status == 204;
    let mut out = Vec::new();
    if no_body {
        head += "\r\n";
        out.extend_from_slice(head.as_bytes());
    } else if chunked {
        head += "Transfer-Encoding: chunked\r\n\r\n";
        out.extend_from_slice(head.as_bytes());
        for piece in a.body.as_bytes().chunks(37) {
            out.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
            out.extend_from_slice(piece);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"0\r\n\r\n");
    } else {
        head += &format!("Content-Length: {}\r\n\r\n", a.body.len());
        out.extend_from_slice(head.as_bytes());
        out.extend_from_slice(a.body.as_bytes());
    }
    sock.write_all(&out).is_ok()
}

fn serve(mut sock: TcpStream, state: Arc<Mutex<State>>, running: Arc<AtomicBool>) {
    let _ = sock.set_nonblocking(false);
    let _ = sock.set_nodelay(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(50)));
    let lock = |s: &Arc<Mutex<State>>| s.lock().unwrap_or_else(|e| e.into_inner()).b().faults.clone();
    state.lock().unwrap_or_else(|e| e.into_inner()).log.connections += 1;
    if lock(&state).hang_up_all {
        let _ = sock.shutdown(std::net::Shutdown::Both);
        return;
    }
    let mut buf = Vec::new();
    let mut served = 0u32;
    loop {
        let idle_close = lock(&state).idle_close_ms.map(Duration::from_millis);
        let Some(req) = read_request(&mut sock, &mut buf, &running, idle_close) else { return };
        served += 1;
        let faults = lock(&state);
        if faults.hang_up_all {
            let _ = sock.shutdown(std::net::Shutdown::Both);
            return;
        }
        if req.header("upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket")) {
            websocket(sock, req, state, running);
            return;
        }
        if let Some((p, ms)) = &faults.stall_ms_on
            && req.path.contains(p.as_str())
        {
            std::thread::sleep(Duration::from_millis(*ms));
        }
        let a = route(&req, &state);
        if faults.answer_delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(faults.answer_delay_ms));
        }
        if a.hang_up {
            let _ = sock.shutdown(std::net::Shutdown::Both);
            return;
        }
        if !write_answer(&mut sock, &a, faults.chunked) {
            return;
        }
        if faults.close_after_requests.is_some_and(|n| served >= n) {
            let _ = sock.shutdown(std::net::Shutdown::Both);
            return;
        }
    }
}

fn session_of(req: &Req, st: &mut State) -> Result<(String, bool), Answer> {
    if let Some(c) = req.cookie("-http-session-")
        && st.sessions.get(&c).is_some_and(|s| s.alive)
        && st.b().faults.refuse_login_after.is_none_or(|n| st.asked <= n)
    {
        return Ok((c, false));
    }
    if st.b().faults.refuse_login_after.is_some_and(|n| st.asked > n) || st.b().digest_login {
        st.refused_logins += 1;
        let mut a = answer(401, "<html>401 Unauthorized</html>");
        let how = if st.b().digest_login { "Digest realm=\"validusers@robapi.abb\", nonce=\"1\", qop=\"auth\"" } else { "Basic realm=\"validusers@robapi.abb\"" };
        a.headers.push(("WWW-Authenticate".into(), how.into()));
        return Err(a);
    }
    let want = format!("Basic {}", b64::encode(format!("{}:{}", st.b().user, st.b().password).as_bytes()));
    if req.header("authorization") != Some(want.as_str()) {
        st.refused_logins += 1;
        let mut a = answer(401, "<html>401 Unauthorized</html>");
        a.headers.push(("WWW-Authenticate".into(), "Basic realm=\"validusers@robapi.abb\"".into()));
        return Err(a);
    }
    st.next_session += 1;
    let id = st.next_session;
    let token = format!("{}::http.session::{:032x}", 500 + id, id * 0x9E37_79B9);
    st.sessions.insert(token.clone(), Sess { id, alive: true, ..Sess::default() });
    Ok((token, true))
}

fn route(req: &Req, state: &Arc<Mutex<State>>) -> Answer {
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    st.log.requests.push((req.method.clone(), req.path.clone(), req.body.clone()));
    st.asked += 1;
    st.logins_seen += u32::from(req.header("authorization").is_some());
    let faults = st.b().faults.clone();
    if faults.busy_every.is_some_and(|n| n > 0 && st.asked.is_multiple_of(n)) || faults.busy_always_after.is_some_and(|n| st.asked > n) {
        return answer(503, "<html>503 Service Unavailable</html>");
    }
    let (token, fresh) = match session_of(req, &mut st) {
        Ok(t) => t,
        Err(a) => return a,
    };
    let mut a = handle(req, &mut st, &token);
    if fresh {
        a.headers.push(("Set-Cookie".into(), format!("-http-session-={token}; path=/; domain=127.0.0.1; secure; httponly; SameSite=None")));
        a.headers.push(("Set-Cookie".into(), "ABBCX=1508666894; path=/; domain=127.0.0.1; secure; httponly; SameSite=None".into()));
    }
    a
}

fn me(st: &State, token: &str) -> Owner {
    Owner::Session(st.sessions.get(token).map(|s| s.id).unwrap_or(0))
}

fn handle(req: &Req, st: &mut State, token: &str) -> Answer {
    let m = req.method.as_str();
    let p = req.path.trim_end_matches('/');
    match (m, p) {
        ("GET", "/logout") => {
            if let Some(s) = st.sessions.get_mut(token) {
                s.alive = false;
                s.started = false;
            }
            let mut a = answer(204, "");
            a.headers.push(("Set-Cookie".into(), "-http-session-=; path=/; domain=127.0.0.1; expires=Thu, 17 Dec 2026 11:10:01 GMT".into()));
            a.headers.push(("Set-Cookie".into(), "ABBCX=deleted; Expires=Thu, 01-Jan-1970 00:00:01 GMT; Path=/; Domain=127.0.0.1; HttpOnly".into()));
            a
        }
        ("GET", "/rw/system") => {
            let b = st.b();
            let mut parts = b.rw_version.split(['.', '+']);
            let (major, minor) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let opts: String = b.options.iter().enumerate().map(|(i, o)| format!(r#"<li class="sys-option" title="{i}"><span class="option">{}</span></li>"#, xml_escape(o))).collect();
            answer(200, format!(r#"{HEAD}<div class="state"><a href="" rel="self"></a><ul><li class="sys-system" title="system"><span class="major">{major}</span><span class="minor">{minor}</span><span class="name">{}</span><span class="rwversion">{}</span><span class="sysid">{}</span></li><li class="sys-options-li" title="options"><a href="options" rel="self"></a><ul>{opts}</ul></li></ul></div>{FOOT}"#, xml_escape(&b.system_name), xml_escape(&b.rw_version), xml_escape(&b.system_id)))
        }
        ("GET", "/ctrl/identity") => {
            let b = st.b();
            answer(200, format!(r#"{HEAD}<div class="state"><ul><li class="ctrl-identity-info" title="identity"><span class="ctrl-name">{}</span><span class="ctrl-type">{}</span></li></ul></div>{FOOT}"#, xml_escape(&b.system_name), xml_escape(&b.ctrl_type)))
        }
        ("GET", "/rw/rapid/execution") => answer(200, format!(r#"{HEAD}<div class="state"><ul><li class="rap-execution" title="execution"><span class="ctrlexecstate">{}</span><span class="cycle">forever</span></li></ul></div>{FOOT}"#, if st.b().program_running { "running" } else { "stopped" })),
        ("GET", "/rw/panel/ctrl-state") => answer(200, format!(r#"{HEAD}<div class="state"><ul><li class="pnl-ctrlstate" title="ctrl-state"><span class="ctrlstate">{}</span></li></ul></div>{FOOT}"#, if st.b().system_failure { "sysfail" } else { "motoroff" })),
        ("GET", "/rw/devices") => answer(200, format!(r#"{HEAD}<div class="state"><a href="" rel="self"/><ul><li class="dev-id-li" title="HW_DEVICES"><a href="HW_DEVICES" rel="self"/><span class="name">Hardware Devices</span></li></ul></div>{FOOT}"#).replace("https://fake/", "https://fake/rw/devices/")),
        ("GET", "/rw/devices/HW_DEVICES") => answer(200, format!(r#"{HEAD}<div class="state"><ul><li class="dev-id-li" title="DRIVE_LINK1"><a href="HW_DEVICES/DRIVE_LINK1" rel="self"/><span class="name">Drive</span></li><li class="dev-id-li" title="LAN_PORT1"><a href="HW_DEVICES/LAN_PORT1" rel="self"/></li></ul></div>{FOOT}"#).replace("https://fake/", "https://fake/rw/devices/")),
        ("GET", "/rw/devices/HW_DEVICES/DRIVE_LINK1") => answer(200, format!(r#"{HEAD}<div class="state"><ul><li class="dev-id-li" title="DRIVELINK1_POWER_UNIT_INFO"><a href="DRIVE_LINK1/DRIVELINK1_POWER_UNIT_INFO" rel="self"/></li><li class="dev-id-li" title="DRIVE_LINK1"><a href="DRIVE_LINK1" rel="self"/></li></ul></div>{FOOT}"#).replace("https://fake/", "https://fake/rw/devices/HW_DEVICES/")),
        ("GET", "/rw/devices/HW_DEVICES/DRIVE_LINK1/DRIVELINK1_POWER_UNIT_INFO") => answer(200, format!(r#"{HEAD}<div class="state"><ul><li class="dev-propint-li" title="PROPERTY_DRIVELINK1_POWER_UNIT_DC_LEVEL"><a href="DRIVELINK1_POWER_UNIT_INFO/PROPERTY_DRIVELINK1_POWER_UNIT_DC_LEVEL" rel="self"/><span class="name">DC level</span><span class="value">371</span><span class="unit">V</span></li><li class="dev-propint-li" title="PROPERTY_DRIVELINK1_POWER_UNIT_TEMP"><span class="name">Temperature</span><span class="value">31</span></li></ul></div>{FOOT}"#).replace("https://fake/", "https://fake/rw/devices/HW_DEVICES/DRIVE_LINK1/")),
        ("GET", p) if p.starts_with("/rw/cfg/moc/") && p.ends_with("/instances") => answer(200, format!(r#"{HEAD}<div class="state"><ul><li class="cfg-dt-instance-li" title="M1DM1"><ul><li class="cfg-ia-t" title="i_max"><span class="value">54</span></li></ul></li></ul></div>{FOOT}"#)),
        ("GET", p) if p.starts_with("/rw/motionsystem/mechunits/") && p.ends_with("/jointtarget") => {
            let t = st.clock_ms() as f64 / 1000.0;
            let joints: String = (1..=6u8).map(|a| format!(r#"<span class="rax_{a}">{}</span>"#, if st.b().moving_axes.contains(&a) { 20.0 * (t * 4.0 + f64::from(a)).sin() } else { f64::from(a) })).collect();
            answer(200, format!(r#"{HEAD}<div class="state"><ul><li class="ms-jointtarget" title="ROB_1">{joints}<span class="eax_a">0</span></li></ul></div>{FOOT}"#))
        }
        ("GET", "/rw/motionsystem/mechunits") => {
            let items: String = st.b().units.iter().enumerate().map(|(i, (u, _))| format!(r#"<li class="ms-mechunit-li" title="{u}"><a href="mechunits/{u}" rel="self"/><span class="mode">Activated</span><span class="drive-module">{i}</span></li>"#)).collect();
            answer(200, format!(r#"{HEAD}<div class="state"><ul>{items}</ul></div>{FOOT}"#))
        }
        ("GET", p) if p.starts_with("/rw/motionsystem/mechunits/") => {
            let name = &p["/rw/motionsystem/mechunits/".len()..];
            match st.b().units.iter().find(|(u, _)| u == name) {
                Some((u, axes)) => answer(200, format!(r#"{HEAD}<div class="state"><ul><li class="ms-mechunit" title="{u}"><span class="type">TCPRobot</span><span class="axes">{axes}</span></li></ul></div>{FOOT}"#)),
                None => status_page(404, "rws_resource_motionsystem.cpp[1] no such unit", -1),
            }
        }
        ("GET", p) if p.starts_with("/rw/elog/") => elog_page(req, st, &p["/rw/elog/".len()..]),
        ("GET", "/rw/_istream") => status_page(405, "rws_resource.cpp[460] HTTP method not supported by resource", -1),
        (_, p) if p.starts_with("/rw/_istream") && st.b().no_infostream => status_page(404, "rws_resource.cpp[1] resource not found", -1),
        ("POST", "/rw/_istream/streamconnect") => {
            let cap = st.b().slots;
            if st.slots.len() < cap {
                let owner = me(st, token);
                st.slots.push(owner);
                answer(201, "")
            } else {
                st.refused_connects += 1;
                if st.refused_connects == 1 {
                    status_page(403, "rws_resource_infostream.cpp[140] Client is already connected.", -301)
                } else {
                    status_page(500, "rws_resource_infostream.cpp[827] Failed to Connect to infostream", -1)
                }
            }
        }
        ("PUT", "/rw/_istream/protobuf") | ("PUT", "/rw/_istream/ascii") => {
            if let Some(s) = st.sessions.get_mut(token) {
                s.protocol_ascii = p.ends_with("ascii");
            }
            answer(204, "")
        }
        ("POST", "/rw/_istream/moc") => define(req, st, token),
        ("DELETE", p) if p.starts_with("/rw/_istream/moc/") => {
            let id: Option<u32> = p["/rw/_istream/moc/".len()..].parse().ok();
            let owner = me(st, token);
            if let Some(id) = id
                && st.streams.get(&id).is_some_and(|s| s.owner == owner)
            {
                st.streams.remove(&id);
            }
            answer(204, "")
        }
        ("POST", "/rw/_istream/startstream") | ("POST", "/rw/_istream/stopstream") => {
            if let Some(s) = st.sessions.get_mut(token) {
                s.started = p.ends_with("startstream");
            }
            answer(204, "")
        }
        ("POST", "/rw/_istream/streamdisconnect") => {
            st.streams.clear();
            if !st.slots.is_empty() {
                st.slots.remove(0);
            }
            st.refused_connects = 0;
            answer(204, "")
        }
        ("POST", "/rw/_istream/undefineall") => {
            st.streams.clear();
            answer(204, "")
        }
        ("POST", "/subscription") => {
            if st.b().faults.refuse_subscription {
                return status_page(400, "rws_subscription.cpp[1] refused", -1);
            }
            if !req.body.contains("/rw/_istream") {
                return status_page(400, "rws_subscription.cpp[2] unknown resource", -1);
            }
            let id = st.sessions.get(token).map(|s| s.id).unwrap_or(0);
            if let Some(s) = st.sessions.get_mut(token) {
                s.subscribed = true;
            }
            let mut a = answer(201, format!(r#"{HEAD}<div class="state"><a href="subscription/{id}" rel="group"></a><a href="wss://127.0.0.1/poll/{id}" rel="self"></a></div>{FOOT}"#));
            a.headers.push(("Location".into(), format!("wss://127.0.0.1/poll/{id}")));
            a
        }
        ("DELETE", p) if p.starts_with("/subscription/") => answer(204, ""),
        _ => status_page(404, "rws_resource.cpp[1] resource not found", -1),
    }
}

fn define(req: &Req, st: &mut State, token: &str) -> Answer {
    st.defines_seen += 1;
    let owner = me(st, token);
    if !st.slots.contains(&owner) {
        return status_page(400, "rws_resource_infostream.cpp[121] Failed to define stream", -304);
    }
    let number: Option<u32> = req.form("signal-number").and_then(|v| v.parse().ok());
    let unit = req.form("mech-unit").unwrap_or_default();
    let axis: Option<u8> = req.form("axis-number").and_then(|v| v.parse().ok());
    let rate: u32 = req.form("sample-rate").and_then(|v| v.parse().ok()).unwrap_or(8);
    let period: u32 = req.form("log-period").and_then(|v| v.parse().ok()).unwrap_or(1);
    let (Some(number), Some(axis)) = (number, axis) else { return status_page(400, "rws_resource_infostream.cpp[90] bad arguments", -1) };
    let both = |st: &mut State, code: u32, title: &str, desc: String| {
        st.push_elog(0, code, 2, title, &desc);
        st.push_elog(5, code, 2, title, &desc);
    };
    let Some((_, axes)) = st.b().units.iter().find(|(u, _)| *u == unit).cloned() else {
        both(st, 50229, "Unknown log signal unit", format!("Unknown mechanical unit {unit}."));
        return status_page(400, "rws_resource_infostream.cpp[121] Failed to define stream", -50229);
    };
    if axis >= axes {
        both(st, 50230, "Invalid log signal axis", format!("Invalid axis number {} for mechanical unit {unit}.", u32::from(axis) + 1));
        return status_page(400, "rws_resource_infostream.cpp[121] Failed to define stream", -303);
    }
    let crowded = st.b().limited.iter().any(|(group, most)| group.contains(&number) && st.streams.values().filter(|x| group.contains(&x.signal)).count() >= *most);
    let blocked = crowded || st.b().exclusive.iter().any(|&(a, b)| (number == b && st.streams.values().any(|x| x.signal == a)) || (number == a && st.streams.values().any(|x| x.signal == b)));
    if crowded {
        st.push_elog(10, 100_000, 3, "Internal error", "Implementation\\TestSignalManager.cpp 61 Max number of supported test signals in DriveServoControl has been reached.");
    }
    if blocked || st.b().unavailable.contains(&number) || (axis > 0 && st.b().axis_one_only.contains(&number)) {
        both(st, 50133, "No signals available", format!("Definition of signal {number} failed for {unit}, axis {}.", u32::from(axis) + 1));
        return status_page(400, "rws_resource_infostream.cpp[121] Failed to define stream", -50133);
    }
    if !st.b().signals.contains_key(&number) {
        both(st, 50228, "Unknown log signal number", format!("Unknown signal number {number}."));
        return status_page(400, "rws_resource_infostream.cpp[121] Failed to define stream", -50228);
    }
    let top = st.b().pool_top;
    let text = st.b().signals.get(&number).is_some_and(|s| s.kind == ValueKind::String);
    let places = st.b().text_places;
    let free = if text { (TEXT_BASE..TEXT_BASE + places).find(|i| !st.streams.contains_key(i)) } else { (0..=top).rev().find(|i| !st.streams.contains_key(i)) };
    let Some(id) = free else {
        st.push_elog(0, 50348, 2, "Log signal definition failed", "Definition of a signal failed.");
        return status_page(400, "rws_resource_infostream.cpp[121] Failed to define stream", -50348);
    };
    st.streams.insert(id, FakeStream { owner, signal: number, unit, axis, sample_rate: rate, log_period: period });
    st.log.peak_streams = st.log.peak_streams.max(st.streams.values().filter(|x| x.owner != Owner::Held).count());
    let mut a = answer(201, "");
    a.headers.push(("Location".into(), format!("/rw/_istream/moc/{id}")));
    if st.b().faults.swallow_define_answer_every.is_some_and(|n| n > 0 && st.defines_seen.is_multiple_of(n)) {
        a.hang_up = true;
    }
    if st.b().faults.garble_define_answer_at == Some(st.defines_seen) {
        a.headers.push(("Transfer-Encoding".into(), "chunked".into()));
        a.body = "zz\r\n".into();
    }
    a
}

pub const TEXT_BASE: u32 = 233;

fn elog_page(req: &Req, st: &State, rest: &str) -> Answer {
    let Ok(domain) = rest.parse::<u32>() else { return status_page(404, "rws_resource_elog.cpp[1] no such domain", -1) };
    let limit: usize = req.query_value("limit").and_then(|v| v.parse().ok()).unwrap_or(50).clamp(1, 200);
    let page: usize = req.query_value("start").and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
    let entries: Vec<&ElogEntry> = st.elog.iter().filter(|e| e.domain == domain).collect();
    if entries.is_empty() {
        return answer(204, "");
    }
    let pages = entries.len().div_ceil(limit);
    if page > pages {
        return status_page(400, "rws_resource_elog.cpp[2020] wrong uri due to invalid page num", 400);
    }
    let items: String = entries
        .iter()
        .skip((page - 1) * limit)
        .take(limit)
        .map(|e| format!(r#"<li class="elog-message-li" title="/rw/elog/{domain}/{}"><a href="{domain}/{}?lang=en" rel="self"></a><span class="msgtype">{}</span><span class="code">{}</span><span class="tstamp">2026-12-17 T 06:11:27</span><span class="title">{}</span><span class="desc">{}</span></li>"#, e.seq, e.seq, e.kind, e.code, xml_escape(&e.title), xml_escape(&e.desc)))
        .collect();
    let mut links = String::new();
    if page < pages {
        links += &format!(r#"<a href="{domain}?order=fifo&amp;lang=en&amp;start={}&amp;limit={limit}" rel="next"></a>"#, page + 1);
    }
    links += &format!(r#"<a href="{domain}?order=fifo&amp;lang=en&amp;start={pages}&amp;limit={limit}" rel="last"></a>"#);
    answer(200, format!(r#"{HEAD}<div class="state">{links}<ul>{items}</ul></div>{FOOT}"#))
}

const MOST_AT_ONCE: usize = 50;

fn values_of(kind: ValueKind, id: u32, stamps: &[u64]) -> RecordValues {
    match kind {
        ValueKind::Float => RecordValues::Float(stamps.iter().map(|&t| (t as f64 / 1000.0 + f64::from(id) * 0.1).sin() as f32).collect()),
        ValueKind::Int => RecordValues::Int(stamps.iter().map(|&t| (t / 100 % 7) as i64).collect()),
        ValueKind::String => RecordValues::String(stamps.iter().map(|_| format!("tool{}", id % 3)).collect()),
    }
}

fn websocket(mut sock: TcpStream, req: Req, state: Arc<Mutex<State>>, running: Arc<AtomicBool>) {
    let (faults, sess) = {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        st.log.upgrades.push(req.path.clone());
        let faults = st.b().faults.clone();
        let token = req.cookie("-http-session-").unwrap_or_default();
        let sess = st.sessions.get(&token).filter(|s| s.alive && s.subscribed).map(|s| (token.clone(), s.id));
        (faults, sess)
    };
    let refuse = |sock: &mut TcpStream, code: u16| {
        let _ = sock.write_all(format!("HTTP/1.1 {code} No\r\nContent-Length: 0\r\n\r\n").as_bytes());
    };
    let Some((token, sid)) = sess else { return refuse(&mut sock, 401) };
    if faults.refuse_bare_poll && req.path == "/poll" {
        return refuse(&mut sock, 404);
    }
    if !req.header("sec-websocket-protocol").is_some_and(|p| p.split(',').any(|x| x.trim() == "rws_subscription")) {
        return refuse(&mut sock, 400);
    }
    let Some(key) = req.header("sec-websocket-key") else { return refuse(&mut sock, 400) };
    let accept = ws::accept_for(key);
    let head = format!("HTTP/1.1 101 Switching Protocols\r\nSec-WebSocket-Protocol: rws_subscription\r\nX-Inactivity-Timeout: 300\r\nSec-WebSocket-Accept: {accept}\r\nConnection: Upgrade\r\nUpgrade: WebSocket\r\n\r\n");
    if sock.write_all(head.as_bytes()).is_err() {
        return;
    }
    let _ = sock.set_read_timeout(Some(Duration::from_millis(1)));
    let mut frames = 0u64;
    let mut last_ping = Instant::now();
    let mut last_stamp: HashMap<u32, u64> = HashMap::new();
    let mut inbuf = Vec::new();
    let mut chunk = [0u8; 4096];
    let owner = Owner::Session(sid);
    while running.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(4));
        match sock.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => inbuf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
        while let Ok(Some((f, used))) = ws::take_frame(&inbuf, 1 << 20) {
            inbuf.drain(..used);
            match f.opcode {
                9 => {
                    let _ = sock.write_all(&ws::encode_frame(10, &f.payload, None));
                }
                10 => state.lock().unwrap_or_else(|e| e.into_inner()).log.pongs += 1,
                8 => {
                    let _ = sock.write_all(&ws::encode_frame(8, &1000u16.to_be_bytes(), None));
                    return;
                }
                _ => {}
            }
        }
        if let Some(every) = faults.ws_ping_every_ms
            && last_ping.elapsed() >= Duration::from_millis(every)
        {
            last_ping = Instant::now();
            if sock.write_all(&ws::encode_frame(9, b"srv", None)).is_err() {
                return;
            }
        }
        let (records, ascii, alive) = {
            let st = state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(s) = st.sessions.get(&token) else { return };
            let now = st.clock_ms();
            let mut records = Vec::new();
            if s.started {
                for (&id, stream) in st.streams.iter().filter(|(_, x)| x.owner == owner) {
                    let Some(sig) = st.b().signals.get(&stream.signal) else { continue };
                    let step = sig.period_ms.max(u64::from(stream.sample_rate / 2).max(1));
                    let next = last_stamp.get(&id).map(|t| t + step).unwrap_or(now - now % step);
                    let stamps: Vec<u64> = (next..=now).step_by(step as usize).take(MOST_AT_ONCE).collect();
                    if !stamps.is_empty() {
                        records.push(Record { stream: id, kind: sig.kind, values: values_of(sig.kind, id, &stamps), stamps });
                    }
                }
            }
            (records, s.protocol_ascii, s.alive)
        };
        if !alive {
            let _ = sock.write_all(&ws::encode_frame(8, &1000u16.to_be_bytes(), None));
            return;
        }
        if records.is_empty() {
            continue;
        }
        for r in &records {
            last_stamp.extend(r.stamps.last().map(|t| (r.stream, *t)));
        }
        let out = if ascii {
            let spans: String = records
                .iter()
                .flat_map(|r| {
                    r.stamps.iter().enumerate().map(move |(i, t)| {
                        let v = match &r.values {
                            RecordValues::Float(v) => v[i].to_string(),
                            RecordValues::Int(v) => v[i].to_string(),
                            RecordValues::String(v) => v[i].clone(),
                        };
                        format!("[{t} {} {v}]", r.stream)
                    })
                })
                .collect();
            ws::encode_frame(1, format!(r#"{HEAD}<div class="state"><ul><li class="infostream-ev" title="infostream"><span class="stream">{spans}</span></li></ul></div>{FOOT}"#).as_bytes(), None)
        } else {
            let rad = encode_rad(0, 0, &records, None);
            let mut payload = rad[16..].to_vec();
            payload.push(0);
            if faults.ws_fragment && payload.len() > 4 {
                let (a, b) = payload.split_at(payload.len() / 2);
                let mut f1 = ws::encode_frame(2, a, None);
                f1[0] &= 0x7F;
                let mut f = f1;
                f.extend_from_slice(&ws::encode_frame(0, b, None));
                f
            } else {
                ws::encode_frame(2, &payload, None)
            }
        };
        if sock.write_all(&out).is_err() {
            return;
        }
        frames += 1;
        if faults.ws_dead_after_frames.is_some_and(|n| frames >= n) {
            while running.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
            }
            return;
        }
        if faults.ws_garbage_after_frames.is_some_and(|n| frames >= n) {
            let _ = sock.write_all(&[0xF2, 0x00]);
            return;
        }
        if faults.ws_close_after_frames.is_some_and(|n| frames >= n) {
            let _ = sock.write_all(&ws::encode_frame(8, &1001u16.to_be_bytes(), None));
            return;
        }
    }
}

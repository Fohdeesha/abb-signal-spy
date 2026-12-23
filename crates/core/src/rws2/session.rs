use std::time::{Duration, Instant, SystemTime};

use super::b64;
use super::http::{Conn, SendError};
use super::net::{NetError, Target};
use crate::rws::Response;

pub const ACCEPT: &str = "application/xhtml+xml;v=2.0";
pub const FORM: &str = "application/x-www-form-urlencoded;v=2.0";
pub const SESSION_COOKIE: &str = "-http-session-";
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(15);
pub const ACTION_IDLE: Duration = Duration::from_secs(5);
pub const BUSY_WAITS: [Duration; 5] = [Duration::from_millis(250), Duration::from_millis(500), Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4)];
pub const BUSY_PACE: Duration = Duration::from_millis(20);
pub const CALM_AFTER: u32 = 20;
pub const SLOWEST_PACE: Duration = Duration::from_millis(500);
pub const LONGEST_RETRY_AFTER: u64 = 10;
pub const LOGIN_TRIES: u32 = 3;

#[derive(Clone)]
pub struct Credentials {
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Credentials {{ user: {:?}, password: <{} characters> }}", self.user, self.password.chars().count())
    }
}

impl Credentials {
    pub fn default_user() -> Credentials {
        Credentials { user: crate::rws::DEFAULT_USER.into(), password: "robotics".into() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

impl Method {
    pub fn word(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
        }
    }
    pub fn repeats_safely(self) -> bool {
        !matches!(self, Method::Post)
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Exchange {
    pub at_ms: u64,
    pub method: Method,
    pub path: String,
    pub body: String,
    pub status: Option<u16>,
    pub headers: Vec<(String, String)>,
    pub answer: String,
    pub answer_bytes: usize,
    pub error: Option<String>,
    pub millis: f64,
    pub connection: u32,
    pub retried: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    Net { error: NetError, maybe_done: bool },
    Login,
    Format(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Net { error, maybe_done: true } => write!(f, "{error}; the controller may have acted on the request"),
            Failure::Net { error, .. } => error.fmt(f),
            Failure::Login => f.write_str("the controller refused the user name or password"),
            Failure::Format(e) => write!(f, "an answer that could not be read ({e})"),
        }
    }
}

pub type Observer = Box<dyn FnMut(&Exchange) + Send>;

pub fn is_busy(status: u16) -> bool {
    matches!(status, 429 | 503)
}

pub const KEPT_HEADERS: [&str; 6] = ["location", "content-type", "www-authenticate", "connection", "keep-alive", "x-inactivity-timeout"];

pub struct Session {
    conn: Conn,
    creds: Credentials,
    cookies: Vec<(String, String)>,
    observer: Option<Observer>,
    deadline: Duration,
    answer_kept: usize,
    renewals: u32,
    pace: Duration,
    usual_pace: Duration,
    calm: u32,
    last_asked: Option<Instant>,
    busy_answers: u32,
    refused_logins: u32,
    challenge: Option<String>,
    login_withheld: bool,
}

pub fn wall_ms(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Session {
    pub fn new(target: Target, creds: Credentials) -> Session {
        Session { conn: Conn::new(target), creds, cookies: Vec::new(), observer: None, deadline: REQUEST_DEADLINE, answer_kept: 64 * 1024, renewals: 0, pace: Duration::ZERO, usual_pace: Duration::ZERO, calm: 0, last_asked: None, busy_answers: 0, refused_logins: 0, challenge: None, login_withheld: false }
    }
    pub fn observe(&mut self, observer: Observer) {
        self.observer = Some(observer);
    }
    pub fn set_deadline(&mut self, d: Duration) {
        self.deadline = d;
    }
    pub fn set_pace(&mut self, d: Duration) {
        self.pace = d;
        self.usual_pace = d;
    }
    pub fn withhold_login(&mut self, on: bool) {
        self.login_withheld = on;
    }
    pub fn pace(&self) -> Duration {
        self.pace
    }
    pub fn busy_answers(&self) -> u32 {
        self.busy_answers
    }
    pub fn refused_logins(&self) -> u32 {
        self.refused_logins
    }
    pub fn challenge(&self) -> Option<&str> {
        self.challenge.as_deref()
    }
    pub fn keep_answers_up_to(&mut self, bytes: usize) {
        self.answer_kept = bytes;
    }
    pub fn target(&self) -> &Target {
        self.conn.target()
    }
    pub fn conn(&self) -> &Conn {
        &self.conn
    }
    pub fn credentials(&self) -> &Credentials {
        &self.creds
    }
    pub fn auth_header(&self) -> String {
        format!("Basic {}", b64::encode(format!("{}:{}", self.creds.user, self.creds.password).as_bytes()))
    }
    pub fn cookie_header(&self) -> String {
        self.cookies.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ")
    }
    pub fn cookie_names(&self) -> Vec<String> {
        self.cookies.iter().map(|(n, _)| n.clone()).collect()
    }
    pub fn has_session(&self) -> bool {
        self.cookies.iter().any(|(n, _)| n == SESSION_COOKIE)
    }
    pub fn renewals(&self) -> u32 {
        self.renewals
    }
    pub fn drop_connection(&mut self) {
        self.conn.close();
    }

    fn keep_cookies(&mut self, r: &Response) {
        for (n, v) in &r.headers {
            if n != "set-cookie" {
                continue;
            }
            let first = v.split(';').next().unwrap_or("");
            let Some((name, value)) = first.split_once('=') else { continue };
            let (name, value) = (name.trim().to_string(), value.trim().to_string());
            if name.is_empty() {
                continue;
            }
            let attrs = v.to_ascii_lowercase();
            let gone = value.is_empty() || value == "deleted" || attrs.contains("expires=thu, 01-jan-1970") || attrs.contains("max-age=0");
            if name == SESSION_COOKIE && !gone && self.cookies.iter().any(|(n, v)| *n == name && *v != value) {
                self.renewals += 1;
            }
            self.cookies.retain(|(n, _)| *n != name);
            if !gone {
                self.cookies.push((name, value));
            }
        }
    }

    fn request_bytes(&self, method: Method, path: &str, body: Option<&str>) -> Vec<u8> {
        let mut head = format!("{} {} HTTP/1.1\r\nHost: {}\r\nAccept: {ACCEPT}\r\nConnection: keep-alive\r\n", method.word(), path, self.target().host_header());
        if !self.login_withheld {
            head += &format!("Authorization: {}\r\n", self.auth_header());
        }
        if !self.cookies.is_empty() {
            head += &format!("Cookie: {}\r\n", self.cookie_header());
        }
        let body = body.unwrap_or("");
        if matches!(method, Method::Post | Method::Put) {
            head += &format!("Content-Type: {FORM}\r\nContent-Length: {}\r\n", body.len());
        }
        head += "\r\n";
        let mut out = head.into_bytes();
        out.extend_from_slice(body.as_bytes());
        out
    }

    fn speed_up_again(&mut self) {
        self.calm += 1;
        if self.calm >= CALM_AFTER && self.pace > self.usual_pace {
            self.calm = 0;
            self.pace = if self.pace <= BUSY_PACE { self.usual_pace } else { (self.pace / 2).max(self.usual_pace) };
        }
    }

    fn wait_for_turn(&mut self) {
        if let Some(t) = self.last_asked {
            let since = t.elapsed();
            if since < self.pace {
                std::thread::sleep(self.pace - since);
            }
        }
        self.last_asked = Some(Instant::now());
    }

    pub fn request(&mut self, method: Method, path: &str, body: Option<&str>) -> Result<Response, Failure> {
        for wait in BUSY_WAITS {
            let answer = self.once(method, path, body);
            let Ok(r) = &answer else { return answer };
            if !is_busy(r.status) {
                self.speed_up_again();
                return answer;
            }
            self.busy_answers += 1;
            self.calm = 0;
            self.pace = (self.pace * 2).clamp(BUSY_PACE, SLOWEST_PACE);
            let asked = r.header("retry-after").and_then(|v| v.trim().parse::<u64>().ok()).map(|s| Duration::from_secs(s.min(LONGEST_RETRY_AFTER)));
            std::thread::sleep(asked.unwrap_or(wait).max(wait));
        }
        self.once(method, path, body)
    }

    fn once(&mut self, method: Method, path: &str, body: Option<&str>) -> Result<Response, Failure> {
        if self.refused_logins >= LOGIN_TRIES {
            return Err(Failure::Login);
        }
        self.wait_for_turn();
        let started = SystemTime::now();
        let t0 = Instant::now();
        let mut retried = false;
        let bytes = self.request_bytes(method, path, body);
        let fresh = !method.repeats_safely() && self.conn.is_open() && self.conn.idle() > ACTION_IDLE;
        let mut outcome = self.conn.exchange(&bytes, self.deadline, fresh);
        if let Err(SendError::Net { sent, reused, answered, .. }) = &outcome {
            let never_reached = !*sent;
            let stale_reuse = *reused && !*answered;
            if never_reached || (stale_reuse && method.repeats_safely()) {
                retried = true;
                let bytes = self.request_bytes(method, path, body);
                outcome = self.conn.exchange(&bytes, self.deadline, true);
            }
        }
        let result = match &outcome {
            Ok(r) => {
                self.keep_cookies(r);
                if r.status == 401 {
                    self.refused_logins += u32::from(!self.login_withheld);
                    self.challenge = r.header("www-authenticate").map(str::to_string);
                    Err(Failure::Login)
                } else {
                    self.refused_logins = 0;
                    Ok(r.clone())
                }
            }
            Err(SendError::Net { error, sent, .. }) => Err(Failure::Net { error: error.clone(), maybe_done: *sent && !method.repeats_safely() }),
            Err(SendError::Format(m)) => Err(Failure::Format(m.clone())),
        };
        if let Some(obs) = self.observer.as_mut() {
            let (status, headers, answer, answer_bytes) = match &outcome {
                Ok(r) => {
                    let kept: Vec<(String, String)> = r
                        .headers
                        .iter()
                        .filter(|(n, _)| KEPT_HEADERS.contains(&n.as_str()) || n == "set-cookie")
                        .map(|(n, v)| if n == "set-cookie" { (n.clone(), v.split('=').next().unwrap_or("").to_string() + "=<value not kept>") } else { (n.clone(), v.clone()) })
                        .collect();
                    let text = String::from_utf8_lossy(&r.body[..r.body.len().min(self.answer_kept)]).into_owned();
                    (Some(r.status), kept, text, r.body.len())
                }
                Err(_) => (None, Vec::new(), String::new(), 0),
            };
            let e = Exchange {
                at_ms: wall_ms(started),
                method,
                path: path.to_string(),
                body: body.unwrap_or("").to_string(),
                status,
                headers,
                answer,
                answer_bytes,
                error: result.as_ref().err().map(|e| e.to_string()),
                millis: t0.elapsed().as_secs_f64() * 1000.0,
                connection: self.conn.opened(),
                retried,
            };
            obs(&e);
        }
        result
    }

    pub fn get(&mut self, path: &str) -> Result<Response, Failure> {
        self.request(Method::Get, path, None)
    }
    pub fn post(&mut self, path: &str, body: &str) -> Result<Response, Failure> {
        self.request(Method::Post, path, Some(body))
    }
    pub fn put(&mut self, path: &str, body: &str) -> Result<Response, Failure> {
        self.request(Method::Put, path, Some(body))
    }
    pub fn delete(&mut self, path: &str) -> Result<Response, Failure> {
        self.request(Method::Delete, path, None)
    }

    pub fn logout(&mut self) -> Result<(), Failure> {
        let r = if self.has_session() { self.get("/logout").map(|_| ()) } else { Ok(()) };
        self.cookies.clear();
        self.conn.close();
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::net::Scheme;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    fn target(port: u16) -> Target {
        Target { host: "127.0.0.1".into(), port, scheme: Scheme::Http }
    }

    fn scripted(answers: Vec<&'static str>) -> (u16, Arc<Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            let mut answers = answers.into_iter();
            while let Ok((mut s, _)) = l.accept() {
                loop {
                    let mut b = [0u8; 8192];
                    let n = s.read(&mut b).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    seen2.lock().unwrap().push(String::from_utf8_lossy(&b[..n]).into_owned());
                    match answers.next() {
                        Some("HANG UP") | None => break,
                        Some(a) => {
                            let _ = s.write_all(a.as_bytes());
                        }
                    }
                }
            }
        });
        (port, seen)
    }

    #[test]
    fn the_password_is_never_in_debug_text_or_the_exchange_record() {
        let c = Credentials { user: "Default User".into(), password: "robotics".into() };
        assert!(!format!("{c:?}").contains("robotics"));
        let (port, _) = scripted(vec!["HTTP/1.1 200 OK\r\nSet-Cookie: -http-session-=503::secret; path=/\r\nSet-Cookie: ABBCX=150866; path=/\r\nContent-Length: 2\r\n\r\nok"]);
        let mut s = Session::new(target(port), c);
        let log = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        s.observe(Box::new(move |e| log2.lock().unwrap().push(serde_json::to_string(e).unwrap())));
        s.get("/rw/system").unwrap();
        let text = log.lock().unwrap().join("\n");
        assert!(!text.contains("robotics") && !text.contains("cm9ib3RpY3M") && !text.contains("secret") && !text.contains("150866"), "{text}");
        assert!(text.contains("-http-session-=<value not kept>"), "{text}");
        assert!(s.has_session());
        assert_eq!(s.cookie_names(), ["-http-session-", "ABBCX"]);
    }

    #[test]
    fn cookies_go_back_and_a_deleted_cookie_is_forgotten() {
        let (port, seen) = scripted(vec![
            "HTTP/1.1 200 OK\r\nSet-Cookie: -http-session-=503::abc; path=/; secure\r\nSet-Cookie: ABBCX=1; path=/\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 204 No Content\r\nSet-Cookie: -http-session-=; path=/; expires=Thu, 17 Dec 2026 11:10:01 GMT\r\nSet-Cookie: ABBCX=deleted; Expires=Thu, 01-Jan-1970 00:00:01 GMT; Path=/\r\n\r\n",
        ]);
        let mut s = Session::new(target(port), Credentials::default_user());
        s.get("/rw/system").unwrap();
        assert_eq!(s.cookie_header(), "-http-session-=503::abc; ABBCX=1");
        assert_eq!(s.renewals(), 0);
        s.logout().unwrap();
        let seen = seen.lock().unwrap();
        assert!(seen[1].starts_with("GET /logout HTTP/1.1\r\n"));
        assert!(seen[1].contains("Cookie: -http-session-=503::abc; ABBCX=1\r\n"));
        assert!(seen[0].contains("Authorization: Basic RGVmYXVsdCBVc2VyOnJvYm90aWNz\r\n"));
        assert!(!s.has_session() && s.cookie_header().is_empty());
    }

    #[test]
    fn a_new_session_handed_out_midway_is_counted() {
        let (port, _) = scripted(vec![
            "HTTP/1.1 200 OK\r\nSet-Cookie: -http-session-=1::a; path=/\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nSet-Cookie: -http-session-=1::a; path=/\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nSet-Cookie: -http-session-=2::b; path=/\r\nContent-Length: 0\r\n\r\n",
        ]);
        let mut s = Session::new(target(port), Credentials::default_user());
        for _ in 0..3 {
            s.get("/rw/system").unwrap();
        }
        assert_eq!(s.renewals(), 1);
        assert_eq!(s.cookie_header(), "-http-session-=2::b");
    }

    #[test]
    fn a_post_carries_its_form_and_length_and_a_401_is_a_login_failure() {
        let (port, seen) = scripted(vec!["HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"validusers@robapi.abb\"\r\nContent-Length: 0\r\n\r\n"]);
        let mut s = Session::new(target(port), Credentials { user: "x".into(), password: "y".into() });
        assert_eq!(s.post("/rw/_istream/moc", "signal-number=1&mech-unit=ROB_1").unwrap_err(), Failure::Login);
        let seen = seen.lock().unwrap();
        assert!(seen[0].contains("Content-Type: application/x-www-form-urlencoded;v=2.0\r\nContent-Length: 31\r\n\r\nsignal-number=1&mech-unit=ROB_1"), "{}", seen[0]);
    }

    #[test]
    fn a_get_is_sent_again_on_a_fresh_connection_after_a_stale_one_but_a_post_never_is() {
        let ok = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
        let (port, seen) = scripted(vec![ok, "HANG UP", ok]);
        let mut s = Session::new(target(port), Credentials::default_user());
        s.get("/a").unwrap();
        assert_eq!(s.get("/b").unwrap().body, b"ok");
        assert_eq!(seen.lock().unwrap().len(), 3);
        assert_eq!(s.conn().opened(), 2);

        let (port, seen) = scripted(vec![ok, "HANG UP", ok]);
        let mut s = Session::new(target(port), Credentials::default_user());
        s.get("/a").unwrap();
        let e = s.post("/rw/_istream/moc", "signal-number=1").unwrap_err();
        assert!(matches!(e, Failure::Net { maybe_done: true, .. }), "{e:?}");
        assert_eq!(seen.lock().unwrap().len(), 2, "the define must not be sent twice");
    }

    #[test]
    fn a_busy_controller_is_asked_again_more_slowly_even_for_a_post() {
        let busy = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n";
        let (port, seen) = scripted(vec![busy, busy, "HTTP/1.1 201 Created\r\nLocation: /rw/_istream/moc/9\r\nContent-Length: 0\r\n\r\n"]);
        let mut s = Session::new(target(port), Credentials::default_user());
        let t0 = Instant::now();
        let r = s.post("/rw/_istream/moc", "signal-number=1").unwrap();
        assert_eq!((r.status, s.busy_answers()), (201, 2));
        assert_eq!(seen.lock().unwrap().len(), 3);
        assert!(t0.elapsed() >= BUSY_WAITS[0] + BUSY_WAITS[1], "{:?}", t0.elapsed());
        assert_eq!(s.pace(), BUSY_PACE * 2, "and stays slower for a while");
    }

    #[test]
    fn the_pace_comes_back_once_the_controller_is_calm_again() {
        let busy = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n";
        let ok = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        let (port, _) = scripted([vec![busy], vec![ok; 60]].concat());
        let mut s = Session::new(target(port), Credentials::default_user());
        s.set_pace(Duration::from_millis(2));
        s.get("/a").unwrap();
        assert_eq!(s.pace(), BUSY_PACE);
        for _ in 0..CALM_AFTER {
            s.get("/a").unwrap();
        }
        assert_eq!(s.pace(), Duration::from_millis(2));
    }

    #[test]
    fn a_login_held_back_is_never_on_the_wire() {
        let no = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"x\"\r\nContent-Length: 0\r\n\r\n";
        let (port, seen) = scripted(vec![no; 5]);
        let mut s = Session::new(target(port), Credentials::default_user());
        s.withhold_login(true);
        for _ in 0..5 {
            assert_eq!(s.get("/rw/system").unwrap_err(), Failure::Login);
        }
        assert_eq!((s.refused_logins(), seen.lock().unwrap().len()), (0, 5), "asking without a login never counts as a refused one");
        assert!(seen.lock().unwrap().iter().all(|r| !r.contains("Authorization")));
        assert!(s.challenge().unwrap().starts_with("Digest"));
    }

    #[test]
    fn requests_keep_their_distance() {
        let ok = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        let (port, _) = scripted(vec![ok; 6]);
        let mut s = Session::new(target(port), Credentials::default_user());
        s.set_pace(Duration::from_millis(40));
        let t0 = Instant::now();
        for _ in 0..6 {
            s.get("/a").unwrap();
        }
        assert!(t0.elapsed() >= Duration::from_millis(200), "{:?}", t0.elapsed());
    }

    #[test]
    fn a_refused_password_is_never_tried_more_than_three_times() {
        let no = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"validusers@robapi.abb\"\r\nContent-Length: 0\r\n\r\n";
        let (port, seen) = scripted(vec![no; 9]);
        let mut s = Session::new(target(port), Credentials { user: "x".into(), password: "y".into() });
        for _ in 0..9 {
            assert_eq!(s.get("/a").unwrap_err(), Failure::Login);
        }
        assert_eq!(seen.lock().unwrap().len(), LOGIN_TRIES as usize);
        assert!(s.challenge().unwrap().starts_with("Digest"));
    }

    #[test]
    fn a_post_that_never_left_is_tried_once_more() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let mut s = Session::new(target(port), Credentials::default_user());
        s.set_deadline(Duration::from_secs(3));
        let log = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        s.observe(Box::new(move |e| log2.lock().unwrap().push(e.clone())));
        let e = s.post("/x", "a=1").unwrap_err();
        assert!(matches!(e, Failure::Net { maybe_done: false, .. }), "{e:?}");
        assert!(log.lock().unwrap()[0].retried);
    }
}

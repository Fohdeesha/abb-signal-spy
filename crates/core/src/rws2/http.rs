use std::io::Read;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use super::net::{self, NetError, Target, Wire};
use crate::rws::{parse_message, Response, RwsError};

pub const MAX_ANSWER: usize = 8 << 20;
pub const REUSE_IDLE: Duration = Duration::from_secs(8);
const READ_SLICE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq)]
pub enum SendError {
    Net { error: NetError, sent: bool, reused: bool, answered: bool },
    Format(String),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SendError::Net { error, .. } => error.fmt(f),
            SendError::Format(e) => write!(f, "an answer that could not be read ({e})"),
        }
    }
}

pub struct Conn {
    target: Target,
    wire: Option<Wire>,
    last_used: Instant,
    opened: u32,
    certificate: Option<Vec<u8>>,
    address: Option<SocketAddr>,
    connect_millis: Option<f64>,
}

impl Conn {
    pub fn new(target: Target) -> Conn {
        Conn { target, wire: None, last_used: Instant::now(), opened: 0, certificate: None, address: None, connect_millis: None }
    }
    pub fn target(&self) -> &Target {
        &self.target
    }
    pub fn opened(&self) -> u32 {
        self.opened
    }
    pub fn certificate(&self) -> Option<&[u8]> {
        self.certificate.as_deref()
    }
    pub fn address(&self) -> Option<SocketAddr> {
        self.address
    }
    pub fn connect_millis(&self) -> Option<f64> {
        self.connect_millis
    }
    pub fn is_open(&self) -> bool {
        self.wire.is_some()
    }
    pub fn idle(&self) -> Duration {
        self.last_used.elapsed()
    }
    pub fn close(&mut self) {
        if let Some(mut w) = self.wire.take() {
            w.shutdown();
        }
    }

    fn looks_closed(&self) -> bool {
        let Some(w) = &self.wire else { return true };
        let tcp = w.tcp();
        if tcp.set_nonblocking(true).is_err() {
            return true;
        }
        let mut one = [0u8; 1];
        let closed = match tcp.peek(&mut one) {
            Ok(_) => true,
            Err(e) => e.kind() != std::io::ErrorKind::WouldBlock,
        };
        tcp.set_nonblocking(false).is_err() || closed
    }

    fn ensure(&mut self, until: Instant, fresh: bool) -> Result<bool, SendError> {
        if fresh || self.last_used.elapsed() > REUSE_IDLE || (self.wire.is_some() && self.looks_closed()) {
            self.close();
        }
        if self.wire.is_some() {
            return Ok(true);
        }
        let left = until.saturating_duration_since(Instant::now());
        let o = net::open(&self.target, left).map_err(|error| SendError::Net { error, sent: false, reused: false, answered: false })?;
        self.opened += 1;
        if o.certificate.is_some() {
            self.certificate = o.certificate;
        }
        self.address = Some(o.address);
        self.connect_millis = Some(o.millis);
        self.wire = Some(o.wire);
        Ok(false)
    }

    pub fn exchange(&mut self, request: &[u8], deadline: Duration, fresh: bool) -> Result<Response, SendError> {
        let until = Instant::now() + deadline;
        let reused = self.ensure(until, fresh)?;
        let wire = self.wire.as_mut().expect("opened above");
        if let Err(error) = net::write_all(wire, request, until) {
            self.close();
            return Err(SendError::Net { error, sent: false, reused, answered: false });
        }
        let result = read_answer(wire, until);
        self.last_used = Instant::now();
        match result {
            Ok((response, leftover)) => {
                let close = leftover || response.header("connection").is_some_and(|v| v.eq_ignore_ascii_case("close"));
                if close {
                    self.close();
                }
                Ok(response)
            }
            Err(e) => {
                self.close();
                Err(match e {
                    ReadFailure::Net(error, answered) => SendError::Net { error, sent: true, reused, answered },
                    ReadFailure::Format(m) => SendError::Format(m),
                })
            }
        }
    }
}

enum ReadFailure {
    Net(NetError, bool),
    Format(String),
}

fn read_answer(wire: &mut Wire, until: Instant) -> Result<(Response, bool), ReadFailure> {
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; 32 * 1024];
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ReadFailure::Net(NetError::Timeout("waiting for the answer".into()), !raw.is_empty()));
        }
        wire.set_read_timeout(left.min(READ_SLICE)).map_err(|e| ReadFailure::Net(e, !raw.is_empty()))?;
        match wire.read(&mut buf) {
            Ok(0) => {
                return match parse_message(&raw, true) {
                    Ok(Some((r, _))) if !raw.is_empty() => Ok((r, false)),
                    _ => Err(ReadFailure::Net(NetError::Closed, !raw.is_empty())),
                };
            }
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(e) => return Err(ReadFailure::Net(net::io_error(&e), !raw.is_empty())),
        }
        if raw.len() > MAX_ANSWER {
            return Err(ReadFailure::Format(format!("an answer over {} MB", MAX_ANSWER >> 20)));
        }
        match parse_message(&raw, false) {
            Ok(Some((r, used))) => return Ok((r, used < raw.len())),
            Ok(None) => {}
            Err(RwsError::Format(m)) => return Err(ReadFailure::Format(m)),
            Err(e) => return Err(ReadFailure::Format(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::net::Scheme;
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    fn plain(port: u16) -> Target {
        Target { host: "127.0.0.1".into(), port, scheme: Scheme::Http }
    }

    fn server(script: Vec<Vec<&'static [u8]>>, accepts: usize) -> (u16, Arc<Mutex<Vec<Vec<u8>>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            let mut script = script.into_iter();
            for _ in 0..accepts {
                let Ok((mut s, _)) = l.accept() else { return };
                loop {
                    let mut b = [0u8; 4096];
                    let n = s.read(&mut b).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    seen2.lock().unwrap().push(b[..n].to_vec());
                    let Some(answer) = script.next() else { break };
                    if answer.is_empty() {
                        break;
                    }
                    let hang_up = answer.last().is_some_and(|p| p.is_empty());
                    for part in answer {
                        let _ = s.write_all(part);
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    if hang_up {
                        break;
                    }
                }
            }
        });
        (port, seen)
    }

    #[test]
    fn one_connection_carries_several_answers_of_every_framing() {
        let (port, seen) = server(
            vec![
                vec![b"HTTP/1.1 204 No Content\r\nContent-Type: application/xhtml+xml;v=2.0\r\n\r\n"],
                vec![b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhel", b"lo"],
                vec![b"HTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\nLocation: /rw/_istream/moc/215\r\n\r\n3\r\nabc\r\n", b"0\r\n\r\n"],
            ],
            1,
        );
        let mut c = Conn::new(plain(port));
        let a = c.exchange(b"POST /a HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap();
        assert_eq!((a.status, a.body.len()), (204, 0));
        let b = c.exchange(b"GET /b HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap();
        assert_eq!(b.body, b"hello");
        let d = c.exchange(b"GET /c HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap();
        assert_eq!((d.status, d.body.as_slice(), d.header("location")), (201, &b"abc"[..], Some("/rw/_istream/moc/215")));
        assert_eq!(c.opened(), 1);
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[test]
    fn a_server_that_closes_after_answering_gets_a_new_connection_next_time() {
        let (port, _) = server(vec![vec![b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nConnection: close\r\n\r\nx"], vec![b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\ny"]], 2);
        let mut c = Conn::new(plain(port));
        assert_eq!(c.exchange(b"GET / HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap().body, b"x");
        assert!(!c.is_open());
        assert_eq!(c.exchange(b"GET / HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap().body, b"y");
        assert_eq!(c.opened(), 2);
    }

    #[test]
    fn a_connection_dropped_without_an_answer_says_the_request_went_out_on_a_reused_connection() {
        let (port, _) = server(vec![vec![b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nx"], vec![]], 1);
        let mut c = Conn::new(plain(port));
        c.exchange(b"GET / HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap();
        let e = c.exchange(b"POST /rw/_istream/moc HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap_err();
        assert!(matches!(e, SendError::Net { error: NetError::Closed, sent: true, reused: true, answered: false }), "{e:?}");
        assert!(!c.is_open());
    }

    #[test]
    fn an_answer_cut_midway_is_said_as_answered() {
        let (port, _) = server(vec![vec![b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nonly some", b""], vec![]], 1);
        let mut c = Conn::new(plain(port));
        let e = c.exchange(b"GET / HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap_err();
        assert!(matches!(e, SendError::Net { answered: true, .. } | SendError::Format(_)), "{e:?}");
    }

    #[test]
    fn a_silent_server_is_given_up_on_at_the_deadline() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            std::thread::sleep(Duration::from_secs(6));
            drop(s);
        });
        let mut c = Conn::new(plain(port));
        let t0 = Instant::now();
        let e = c.exchange(b"GET / HTTP/1.1\r\n\r\n", Duration::from_millis(1500), false).unwrap_err();
        assert!(matches!(e, SendError::Net { error: NetError::Timeout(_), sent: true, .. }), "{e:?}");
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(1400) && took < Duration::from_secs(4), "{took:?}");
    }

    #[test]
    fn an_endless_answer_is_cut_off_at_the_size_limit() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 1024];
            let _ = s.read(&mut b);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 999999999\r\n\r\n");
            let chunk = vec![b'x'; 1 << 16];
            while s.write_all(&chunk).is_ok() {}
        });
        let mut c = Conn::new(plain(port));
        let e = c.exchange(b"GET / HTTP/1.1\r\n\r\n", Duration::from_secs(30), false).unwrap_err();
        assert!(matches!(&e, SendError::Format(m) if m.contains("MB")), "{e:?}");
    }

    #[test]
    fn a_connection_the_server_closed_while_idle_is_replaced_before_sending() {
        let (port, seen) = server(vec![vec![b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nx", b""], vec![b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n"]], 2);
        let mut c = Conn::new(plain(port));
        c.exchange(b"GET / HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(c.exchange(b"POST /rw/_istream/moc HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap().status, 201);
        assert_eq!(c.opened(), 2);
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn bytes_after_an_answer_end_the_connection_rather_than_confuse_the_next() {
        let (port, _) = server(vec![vec![b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nxHTTP/1.1 200 OK\r\n"], vec![b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\ny"]], 2);
        let mut c = Conn::new(plain(port));
        assert_eq!(c.exchange(b"GET / HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap().body, b"x");
        assert!(!c.is_open());
        assert_eq!(c.exchange(b"GET / HTTP/1.1\r\n\r\n", Duration::from_secs(5), false).unwrap().body, b"y");
    }
}

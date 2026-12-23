use std::hash::{BuildHasher, Hasher};
use std::io::Read;
use std::time::{Duration, Instant};

use super::net::{self, NetError, Target, Wire};
use super::{b64, sha1};

pub const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
pub const MAX_MESSAGE: usize = 16 << 20;
const MAX_HEAD: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum WsError {
    Net(NetError),
    Refused { status: u16, head: String },
    Protocol(String),
    TooLarge(u64),
}

impl std::fmt::Display for WsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WsError::Net(e) => e.fmt(f),
            WsError::Refused { status, .. } => write!(f, "the controller refused the live feed (HTTP {status})"),
            WsError::Protocol(m) => write!(f, "the live feed broke its own rules ({m})"),
            WsError::TooLarge(n) => write!(f, "a live-feed message of {n} bytes, over the {} MB limit", MAX_MESSAGE >> 20),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Text(Vec<u8>),
    Binary(Vec<u8>),
    Close { code: Option<u16>, reason: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub fin: bool,
    pub opcode: u8,
    pub payload: Vec<u8>,
}

pub fn accept_for(key: &str) -> String {
    b64::encode(&sha1::digest(format!("{key}{GUID}").as_bytes()))
}

pub struct Noise(u64);

impl Noise {
    pub fn new() -> Noise {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        Noise(h.finish() | 1)
    }
    pub fn roll(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    pub fn bytes<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        for c in out.chunks_mut(8) {
            let v = self.roll().to_le_bytes();
            c.copy_from_slice(&v[..c.len()]);
        }
        out
    }
}

impl Default for Noise {
    fn default() -> Self {
        Noise::new()
    }
}

pub fn encode_frame(opcode: u8, payload: &[u8], mask: Option<[u8; 4]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | (opcode & 0x0F));
    let m = if mask.is_some() { 0x80 } else { 0 };
    let n = payload.len();
    if n < 126 {
        out.push(m | n as u8);
    } else if n <= 0xFFFF {
        out.push(m | 126);
        out.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        out.push(m | 127);
        out.extend_from_slice(&(n as u64).to_be_bytes());
    }
    match mask {
        Some(k) => {
            out.extend_from_slice(&k);
            out.extend(payload.iter().enumerate().map(|(i, b)| b ^ k[i % 4]));
        }
        None => out.extend_from_slice(payload),
    }
    out
}

pub fn take_frame(buf: &[u8], max: usize) -> Result<Option<(Frame, usize)>, WsError> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let (b0, b1) = (buf[0], buf[1]);
    if b0 & 0x70 != 0 {
        return Err(WsError::Protocol(format!("reserved bits set ({b0:#04x})")));
    }
    let opcode = b0 & 0x0F;
    if !matches!(opcode, 0 | 1 | 2 | 8 | 9 | 10) {
        return Err(WsError::Protocol(format!("unknown frame type {opcode}")));
    }
    let fin = b0 & 0x80 != 0;
    let masked = b1 & 0x80 != 0;
    let mut at = 2usize;
    let len = match b1 & 0x7F {
        126 => {
            let Some(b) = buf.get(2..4) else { return Ok(None) };
            at = 4;
            u64::from(u16::from_be_bytes([b[0], b[1]]))
        }
        127 => {
            let Some(b) = buf.get(2..10) else { return Ok(None) };
            at = 10;
            u64::from_be_bytes(b.try_into().unwrap())
        }
        n => u64::from(n),
    };
    if opcode >= 8 && (len > 125 || !fin) {
        return Err(WsError::Protocol("a control frame too long or split".into()));
    }
    if len > max as u64 {
        return Err(WsError::TooLarge(len));
    }
    let mask = if masked {
        let Some(k) = buf.get(at..at + 4) else { return Ok(None) };
        at += 4;
        Some([k[0], k[1], k[2], k[3]])
    } else {
        None
    };
    let len = len as usize;
    let Some(data) = buf.get(at..at + len) else { return Ok(None) };
    let payload = match mask {
        Some(k) => data.iter().enumerate().map(|(i, b)| b ^ k[i % 4]).collect(),
        None => data.to_vec(),
    };
    Ok(Some((Frame { fin, opcode, payload }, at + len)))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Upgrade {
    pub status: u16,
    pub head: String,
    pub millis: f64,
}

impl Upgrade {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.split("\r\n").skip(1).filter_map(|l| l.split_once(':')).find(|(n, _)| n.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
    }
}

pub struct WsConn {
    wire: Wire,
    buf: Vec<u8>,
    partial: Option<(u8, Vec<u8>)>,
    noise: Noise,
    max: usize,
    closed: bool,
    heard: Instant,
    pub pings_answered: u64,
    pub bytes_in: u64,
}

pub struct Request<'a> {
    pub path: &'a str,
    pub protocol: &'a str,
    pub cookie: &'a str,
    pub authorization: &'a str,
}

pub fn connect(target: &Target, req: &Request<'_>, deadline: Duration) -> Result<(WsConn, Upgrade), WsError> {
    let started = Instant::now();
    let until = started + deadline;
    let mut opened = net::open(target, deadline).map_err(WsError::Net)?;
    let mut noise = Noise::new();
    let key = b64::encode(&noise.bytes::<16>());
    let mut head = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: {}\r\n",
        req.path,
        target.host_header(),
        req.protocol
    );
    if !req.cookie.is_empty() {
        head += &format!("Cookie: {}\r\n", req.cookie);
    }
    if !req.authorization.is_empty() {
        head += &format!("Authorization: {}\r\n", req.authorization);
    }
    head += "\r\n";
    net::write_all(&mut opened.wire, head.as_bytes(), until).map_err(WsError::Net)?;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(p) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if raw.len() > MAX_HEAD {
            return Err(WsError::Protocol("an upgrade answer with no end".into()));
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(WsError::Net(NetError::Timeout("waiting for the live feed to open".into())));
        }
        opened.wire.set_read_timeout(left).map_err(WsError::Net)?;
        match opened.wire.read(&mut chunk) {
            Ok(0) => return Err(WsError::Net(NetError::Closed)),
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(WsError::Net(net::io_error(&e))),
        }
    };
    let head_text = String::from_utf8_lossy(&raw[..end]).into_owned();
    let status = head_text.split(' ').nth(1).and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    let upgrade = Upgrade { status, head: head_text, millis: started.elapsed().as_secs_f64() * 1000.0 };
    if status != 101 {
        return Err(WsError::Refused { status, head: upgrade.head });
    }
    let expected = accept_for(&key);
    match upgrade.header("sec-websocket-accept") {
        Some(a) if a == expected => {}
        Some(a) => return Err(WsError::Protocol(format!("a wrong handshake answer ({a})"))),
        None => return Err(WsError::Protocol("no handshake answer".into())),
    }
    let leftover = raw[end + 4..].to_vec();
    let conn = WsConn { wire: opened.wire, buf: leftover, partial: None, noise, max: MAX_MESSAGE, closed: false, heard: Instant::now(), pings_answered: 0, bytes_in: 0 };
    Ok((conn, upgrade))
}

impl WsConn {
    pub fn silent_for(&self) -> Duration {
        self.heard.elapsed()
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    fn send(&mut self, opcode: u8, payload: &[u8]) -> Result<(), WsError> {
        let mask = self.noise.bytes::<4>();
        let frame = encode_frame(opcode, payload, Some(mask));
        net::write_all(&mut self.wire, &frame, Instant::now() + Duration::from_secs(5)).map_err(WsError::Net)
    }

    pub fn ping(&mut self, payload: &[u8]) -> Result<(), WsError> {
        self.send(9, payload)
    }

    pub fn close(&mut self, code: u16) {
        if !self.closed {
            let _ = self.send(8, &code.to_be_bytes());
            self.closed = true;
        }
        self.wire.shutdown();
    }

    fn handle(&mut self, f: Frame) -> Result<Option<Message>, WsError> {
        match f.opcode {
            9 => {
                self.pings_answered += 1;
                self.send(10, &f.payload)?;
                Ok(None)
            }
            10 => Ok(None),
            8 => {
                self.closed = true;
                let code = (f.payload.len() >= 2).then(|| u16::from_be_bytes([f.payload[0], f.payload[1]]));
                let reason = String::from_utf8_lossy(f.payload.get(2..).unwrap_or(&[])).into_owned();
                Ok(Some(Message::Close { code, reason }))
            }
            0 => {
                let Some((op, mut data)) = self.partial.take() else { return Err(WsError::Protocol("a continuation with nothing to continue".into())) };
                if data.len() + f.payload.len() > self.max {
                    return Err(WsError::TooLarge((data.len() + f.payload.len()) as u64));
                }
                data.extend_from_slice(&f.payload);
                if f.fin {
                    Ok(Some(if op == 1 { Message::Text(data) } else { Message::Binary(data) }))
                } else {
                    self.partial = Some((op, data));
                    Ok(None)
                }
            }
            op => {
                if self.partial.is_some() {
                    return Err(WsError::Protocol("a new message inside a split one".into()));
                }
                if f.fin {
                    Ok(Some(if op == 1 { Message::Text(f.payload) } else { Message::Binary(f.payload) }))
                } else {
                    self.partial = Some((op, f.payload));
                    Ok(None)
                }
            }
        }
    }

    pub fn next(&mut self, wait: Duration) -> Result<Option<Message>, WsError> {
        let until = Instant::now() + wait;
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            while let Some((frame, used)) = take_frame(&self.buf, self.max)? {
                self.buf.drain(..used);
                if let Some(m) = self.handle(frame)? {
                    return Ok(Some(m));
                }
            }
            if self.closed {
                return Err(WsError::Net(NetError::Closed));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            self.wire.set_read_timeout(left).map_err(WsError::Net)?;
            match self.wire.read(&mut chunk) {
                Ok(0) => {
                    self.closed = true;
                    return Err(WsError::Net(NetError::Closed));
                }
                Ok(n) => {
                    self.bytes_in += n as u64;
                    self.heard = Instant::now();
                    self.buf.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Ok(None),
                Err(e) => {
                    self.closed = true;
                    return Err(WsError::Net(net::io_error(&e)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handshake_answer_matches_rfc_6455() {
        assert_eq!(accept_for("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn frames_of_every_length_class_round_trip_masked_or_not() {
        for n in [0usize, 1, 125, 126, 127, 65535, 65536, 70000] {
            let payload: Vec<u8> = (0..n).map(|i| (i * 7) as u8).collect();
            for mask in [None, Some([1, 2, 3, 4])] {
                let f = encode_frame(2, &payload, mask);
                let (frame, used) = take_frame(&f, MAX_MESSAGE).unwrap().unwrap();
                assert_eq!((frame.opcode, frame.fin, used), (2, true, f.len()));
                assert_eq!(frame.payload, payload);
                for cut in [0, 1, 2, used / 2, used - 1].into_iter().filter(|&c| c < used) {
                    assert!(take_frame(&f[..cut], MAX_MESSAGE).unwrap().is_none(), "n={n} cut={cut}");
                }
            }
        }
    }

    #[test]
    fn a_captured_rw7_frame_reads_as_two_float_records() {
        let hex = "82327072" .to_string() + "6f746f6275660000002501000f08d6011204e7d0b17a1a044b72ed3b01000f08d7011204e7d0b17a1a048bf19a3d6400";
        let raw: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let (frame, _) = take_frame(&raw, MAX_MESSAGE).unwrap().unwrap();
        assert_eq!(frame.opcode, 2);
        let mut records = Vec::new();
        let mut defects = Vec::new();
        crate::sample::decode(&frame.payload, &mut records, &mut defects).unwrap();
        assert!(defects.is_empty(), "{defects:?}");
        assert_eq!(records.len(), 2);
        assert_eq!((records[0].stream, records[1].stream), (214, 215));
        assert_eq!(records[0].stamps, [256_665_703]);
        match &records[1].values {
            crate::sample::RecordValues::Float(v) => assert!((v[0] - 0.075_656).abs() < 1e-5),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn rule_breaking_frames_are_refused_not_a_panic() {
        assert!(matches!(take_frame(&[0xC2, 0x00], MAX_MESSAGE), Err(WsError::Protocol(_))));
        assert!(matches!(take_frame(&[0x83, 0x00], MAX_MESSAGE), Err(WsError::Protocol(_))));
        assert!(matches!(take_frame(&[0x09, 0x00], MAX_MESSAGE), Err(WsError::Protocol(_))));
        assert!(matches!(take_frame(&[0x89, 126, 0, 200], MAX_MESSAGE), Err(WsError::Protocol(_))));
        let mut huge = vec![0x82, 127];
        huge.extend_from_slice(&u64::MAX.to_be_bytes());
        assert!(matches!(take_frame(&huge, MAX_MESSAGE), Err(WsError::TooLarge(_))));
        let mut x: u64 = 99;
        for _ in 0..20000 {
            let mut b = Vec::new();
            for _ in 0..(x % 24) {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                b.push(x as u8);
            }
            let _ = take_frame(&b, 1 << 20);
        }
    }

    fn one_upgrade(answer: &'static str) -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::Write;
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 2048];
            let _ = s.read(&mut b);
            let _ = s.write_all(answer.as_bytes());
            std::thread::sleep(Duration::from_millis(500));
        });
        port
    }

    #[test]
    fn a_handshake_answer_that_does_not_match_the_key_is_refused() {
        let target = |port| Target { host: "127.0.0.1".into(), port, scheme: super::super::net::Scheme::Http };
        let req = Request { path: "/poll", protocol: "rws_subscription", cookie: "", authorization: "" };
        let port = one_upgrade("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n");
        assert!(matches!(connect(&target(port), &req, Duration::from_secs(3)), Err(WsError::Protocol(m)) if m.contains("wrong handshake")));
        let port = one_upgrade("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n");
        assert!(matches!(connect(&target(port), &req, Duration::from_secs(3)), Err(WsError::Protocol(m)) if m.contains("no handshake")));
        let port = one_upgrade("HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
        assert!(matches!(connect(&target(port), &req, Duration::from_secs(3)), Err(WsError::Refused { status: 401, .. })));
    }

    #[test]
    fn noise_differs_between_connections() {
        let a = Noise::new().bytes::<16>();
        let b = Noise::new().bytes::<16>();
        assert_ne!(a, b);
    }
}

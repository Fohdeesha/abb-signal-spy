use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    Http,
    Https,
}

impl Scheme {
    pub fn word(self) -> &'static str {
        match self {
            Scheme::Http => "http",
            Scheme::Https => "https",
        }
    }
    pub fn ws_word(self) -> &'static str {
        match self {
            Scheme::Http => "ws",
            Scheme::Https => "wss",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub scheme: Scheme,
}

impl Target {
    pub fn bare_host(&self) -> &str {
        self.host.trim().trim_matches(['[', ']'])
    }
    pub fn host_header(&self) -> String {
        crate::rws::host_header(self.bare_host(), self.port)
    }
    pub fn url(&self) -> String {
        format!("{}://{}", self.scheme.word(), self.host_header())
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.url())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    Resolve(String),
    Connect(String),
    Tls(String),
    Timeout(String),
    Closed,
    Io(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Resolve(e) => write!(f, "the address could not be looked up ({e})"),
            NetError::Connect(e) => write!(f, "no connection ({e})"),
            NetError::Tls(e) => write!(f, "the secure (TLS) handshake failed ({e})"),
            NetError::Timeout(e) => write!(f, "no answer in time ({e})"),
            NetError::Closed => f.write_str("the controller closed the connection"),
            NetError::Io(e) => write!(f, "the connection failed ({e})"),
        }
    }
}

pub fn io_error(e: &std::io::Error) -> NetError {
    use std::io::ErrorKind::*;
    match e.kind() {
        WouldBlock | TimedOut => NetError::Timeout(e.to_string()),
        UnexpectedEof | ConnectionAborted | ConnectionReset | BrokenPipe => NetError::Closed,
        _ => NetError::Io(e.to_string()),
    }
}

pub enum Wire {
    Plain(TcpStream),
    Tls(Box<native_tls::TlsStream<TcpStream>>),
}

impl Wire {
    pub fn tcp(&self) -> &TcpStream {
        match self {
            Wire::Plain(s) => s,
            Wire::Tls(s) => s.get_ref(),
        }
    }
    pub fn set_read_timeout(&self, d: Duration) -> Result<(), NetError> {
        self.tcp().set_read_timeout(Some(d.max(Duration::from_millis(1)))).map_err(|e| io_error(&e))
    }
    pub fn set_write_timeout(&self, d: Duration) -> Result<(), NetError> {
        self.tcp().set_write_timeout(Some(d.max(Duration::from_millis(1)))).map_err(|e| io_error(&e))
    }
    pub fn shutdown(&mut self) {
        if let Wire::Tls(s) = self {
            let _ = s.shutdown();
        }
        let _ = self.tcp().shutdown(std::net::Shutdown::Both);
    }
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Wire::Plain(s) => s.read(buf),
            Wire::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Wire::Plain(s) => s.write(buf),
            Wire::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Wire::Plain(s) => s.flush(),
            Wire::Tls(s) => s.flush(),
        }
    }
}

pub struct Opened {
    pub wire: Wire,
    pub address: SocketAddr,
    pub certificate: Option<Vec<u8>>,
    pub millis: f64,
}

pub const CONNECT_EACH: Duration = Duration::from_secs(5);

pub fn resolve(target: &Target) -> Result<Vec<SocketAddr>, NetError> {
    let host = target.bare_host();
    if host.is_empty() {
        return Err(NetError::Resolve("no address given".into()));
    }
    let addrs: Vec<SocketAddr> = (host, target.port).to_socket_addrs().map_err(|e| NetError::Resolve(e.to_string()))?.collect();
    if addrs.is_empty() {
        return Err(NetError::Resolve(format!("{host} has no address")));
    }
    Ok(addrs)
}

fn connect_tcp(addrs: &[SocketAddr], until: Instant) -> Result<(TcpStream, SocketAddr), NetError> {
    let mut last = NetError::Connect("no address".into());
    for a in addrs {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(NetError::Timeout(format!("connecting to {a}")));
        }
        match TcpStream::connect_timeout(a, CONNECT_EACH.min(left)) {
            Ok(s) => return Ok((s, *a)),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => last = NetError::Timeout(format!("{a}: {e}")),
            Err(e) => last = NetError::Connect(format!("{a}: {e}")),
        }
    }
    Err(last)
}

pub fn open(target: &Target, deadline: Duration) -> Result<Opened, NetError> {
    let started = Instant::now();
    let until = started + deadline;
    let addrs = resolve(target)?;
    let (tcp, address) = connect_tcp(&addrs, until)?;
    let _ = tcp.set_nodelay(true);
    let left = until.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
    tcp.set_read_timeout(Some(left)).map_err(|e| io_error(&e))?;
    tcp.set_write_timeout(Some(left)).map_err(|e| io_error(&e))?;
    let (wire, certificate) = match target.scheme {
        Scheme::Http => (Wire::Plain(tcp), None),
        Scheme::Https => {
            let host = target.bare_host();
            let is_ip = host.parse::<IpAddr>().is_ok();
            let connector = native_tls::TlsConnector::builder()
                .danger_accept_invalid_certs(true)
                .danger_accept_invalid_hostnames(true)
                .use_sni(!is_ip)
                .build()
                .map_err(|e| NetError::Tls(e.to_string()))?;
            let stream = match connector.connect(host, tcp) {
                Ok(s) => s,
                Err(native_tls::HandshakeError::Failure(e)) => return Err(NetError::Tls(e.to_string())),
                Err(native_tls::HandshakeError::WouldBlock(_)) => return Err(NetError::Timeout("the secure handshake did not finish".into())),
            };
            let cert = stream.peer_certificate().ok().flatten().and_then(|c| c.to_der().ok());
            (Wire::Tls(Box::new(stream)), cert)
        }
    };
    Ok(Opened { wire, address, certificate, millis: started.elapsed().as_secs_f64() * 1000.0 })
}

pub fn write_all(wire: &mut Wire, data: &[u8], until: Instant) -> Result<(), NetError> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(NetError::Timeout("sending".into()));
    }
    wire.set_write_timeout(left)?;
    wire.write_all(data).map_err(|e| io_error(&e))?;
    wire.flush().map_err(|e| io_error(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_writes_its_url_with_ipv6_bracketed() {
        let t = Target { host: "192.168.125.1".into(), port: 443, scheme: Scheme::Https };
        assert_eq!(t.url(), "https://192.168.125.1:443");
        let t = Target { host: "[fe80::1]".into(), port: 80, scheme: Scheme::Http };
        assert_eq!(t.url(), "http://[fe80::1]:80");
        assert_eq!(t.bare_host(), "fe80::1");
    }

    #[test]
    fn an_empty_or_unknown_address_is_said_not_a_panic() {
        let t = Target { host: "  ".into(), port: 443, scheme: Scheme::Https };
        assert!(matches!(resolve(&t), Err(NetError::Resolve(_))));
        let t = Target { host: "no-such-host.invalid".into(), port: 443, scheme: Scheme::Https };
        assert!(matches!(open(&t, Duration::from_secs(5)), Err(NetError::Resolve(_))));
    }

    #[test]
    fn a_closed_port_is_a_connect_error() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let t = Target { host: "127.0.0.1".into(), port, scheme: Scheme::Http };
        assert!(matches!(open(&t, Duration::from_secs(5)), Err(NetError::Connect(_))));
    }

    #[test]
    fn a_server_that_never_speaks_tls_times_out_within_the_deadline() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let hold = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            std::thread::sleep(Duration::from_secs(3));
            drop(s);
        });
        let t = Target { host: "127.0.0.1".into(), port, scheme: Scheme::Https };
        let started = Instant::now();
        let r = open(&t, Duration::from_millis(800));
        assert!(matches!(r, Err(NetError::Timeout(_)) | Err(NetError::Tls(_))), "{:?}", r.err());
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        hold.join().unwrap();
    }

    #[test]
    fn a_server_that_answers_tls_with_plain_text_fails_the_handshake() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 512];
            let _ = s.read(&mut b);
            let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        });
        let t = Target { host: "127.0.0.1".into(), port, scheme: Scheme::Https };
        assert!(matches!(open(&t, Duration::from_secs(5)), Err(NetError::Tls(_)) | Err(NetError::Closed)));
        server.join().unwrap();
    }
}

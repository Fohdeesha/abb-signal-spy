use std::collections::BTreeMap;

use super::session::{is_busy, Failure, Session};
use super::xhtml;
use crate::request::MechUnit;
use crate::rws::Response;

pub const TOP_ID: u32 = 227;
pub const NATIVE_RATE: u32 = 8;
pub const BASE: &str = "/rw/_istream";
pub const GIVE_UP_AFTER: u32 = 3;
pub const ALONE_TEST: u32 = 24;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MocDefine {
    pub signal: u32,
    pub unit: MechUnit,
    pub axis: u8,
    pub sample_rate: u32,
    pub log_period: u32,
}

impl MocDefine {
    pub fn native(signal: u32, unit: MechUnit, axis: u8) -> MocDefine {
        MocDefine { signal, unit, axis, sample_rate: NATIVE_RATE, log_period: 1 }
    }
    pub fn body(&self) -> String {
        format!("signal-number={}&mech-unit={}&axis-number={}&sample-rate={}&log-period={}", self.signal, self.unit.as_str(), self.axis, self.sample_rate, self.log_period)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Refusal {
    pub status: Option<u16>,
    pub code: Option<i64>,
    pub icode: Option<i64>,
    pub text: String,
    pub network: bool,
}

pub mod icode {
    pub const ALREADY_CONNECTED: i64 = -301;
    pub const NO_JOINT: i64 = -303;
    pub const NOT_CONNECTED: i64 = -304;
    pub const UNAVAILABLE_SIGNAL: i64 = -50133;
    pub const UNKNOWN_SIGNAL: i64 = -50228;
    pub const UNKNOWN_UNIT: i64 = -50229;
    pub const NO_CHANNEL: i64 = -50348;
}

impl Refusal {
    pub fn from_failure(f: &Failure) -> Refusal {
        Refusal { status: matches!(f, Failure::Login).then_some(401), code: None, icode: None, text: f.to_string(), network: matches!(f, Failure::Net { .. }) }
    }
    pub fn from_response(r: &Response) -> Refusal {
        let text = String::from_utf8_lossy(&r.body).into_owned();
        match xhtml::parse(&text).status() {
            Some(s) => Refusal { status: Some(r.status), code: s.code, icode: s.icode(), text: s.msg, network: false },
            None => Refusal { status: Some(r.status), code: None, icode: None, text: text.chars().take(300).collect(), network: false },
        }
    }
    pub fn is(&self, code: i64) -> bool {
        self.icode == Some(code)
    }
    pub fn writes_an_event(&self) -> bool {
        matches!(self.icode, Some(icode::UNKNOWN_SIGNAL | icode::UNAVAILABLE_SIGNAL | icode::UNKNOWN_UNIT | icode::NO_JOINT | icode::NO_CHANNEL))
    }
    pub fn is_about_the_signal(&self) -> bool {
        self.icode.is_some() && !self.is(icode::NOT_CONNECTED)
    }
    pub fn is_login(&self) -> bool {
        self.status == Some(401)
    }
    pub fn is_busy(&self) -> bool {
        self.status.is_some_and(is_busy)
    }
    pub fn meaning(&self) -> String {
        match self.icode {
            Some(icode::UNKNOWN_SIGNAL) => "the controller does not know this signal number".into(),
            Some(icode::UNAVAILABLE_SIGNAL) => "the controller knows this signal number but has no such signal here".into(),
            Some(icode::UNKNOWN_UNIT) => "the controller does not know this mechanical unit".into(),
            Some(icode::NO_JOINT) => "no such axis on this mechanical unit".into(),
            Some(icode::NO_CHANNEL) => "every InfoStream stream is in use".into(),
            Some(icode::NOT_CONNECTED) => "this session has no InfoStream connection".into(),
            Some(icode::ALREADY_CONNECTED) => "every InfoStream client place is taken".into(),
            _ => match self.status {
                Some(401) => "the controller refused the user name or password".into(),
                Some(403) => format!("this user is not allowed to do that on this controller (HTTP 403: {})", self.text),
                Some(s) if is_busy(s) => format!("the controller says it is too busy (HTTP {s})"),
                Some(s) => format!("HTTP {s}: {}", self.text),
                None => self.text.clone(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Defined {
    Id(u32),
    Refused(Refusal),
    Unknown(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Protobuf,
    Ascii,
}

impl Protocol {
    pub fn word(self) -> &'static str {
        match self {
            Protocol::Protobuf => "protobuf",
            Protocol::Ascii => "ascii",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    KeepSlot,
    KeepSlotWhileRunning,
    FreeSlotWhenAlone,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Leaving {
    pub deleted: u32,
    pub still_defined: Vec<u32>,
    pub unknown_defines: u32,
    pub probe_id: Option<u32>,
    pub disconnected: bool,
    pub note: String,
}

#[derive(Debug, Default)]
pub struct Istream {
    mine: BTreeMap<u32, MocDefine>,
    connected: bool,
    started: bool,
    unknown_defines: u32,
    probe: Option<MocDefine>,
    first_id: Option<u32>,
}

fn path(tail: &str) -> String {
    format!("{BASE}/{tail}")
}

fn ok_or_refusal(r: Result<Response, Failure>, good: &[u16]) -> Result<Response, Refusal> {
    match r {
        Ok(resp) if good.contains(&resp.status) => Ok(resp),
        Ok(resp) => Err(Refusal::from_response(&resp)),
        Err(f) => Err(Refusal::from_failure(&f)),
    }
}

pub fn stream_id(location: &str) -> Option<u32> {
    let tail = location.trim_end_matches('/').rsplit('/').next()?;
    let digits = tail.split(['?', ';', '#']).next()?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn missing_below(top: u32, got: &[u32]) -> Vec<u32> {
    let Some(&lowest) = got.iter().min() else { return Vec::new() };
    (lowest..=top).filter(|id| !got.contains(id)).collect()
}

impl Istream {
    pub fn new() -> Istream {
        Istream::default()
    }
    pub fn connected(&self) -> bool {
        self.connected
    }
    pub fn first_id(&self) -> Option<u32> {
        self.first_id
    }
    pub fn mine(&self) -> &BTreeMap<u32, MocDefine> {
        &self.mine
    }
    pub fn unknown_defines(&self) -> u32 {
        self.unknown_defines
    }

    pub fn connect(&mut self, s: &mut Session) -> Result<(), Refusal> {
        if self.connected {
            return Ok(());
        }
        ok_or_refusal(s.post(&path("streamconnect"), ""), &[200, 201, 204])?;
        self.connected = true;
        Ok(())
    }

    pub fn protocol(&mut self, s: &mut Session, p: Protocol) -> Result<(), Refusal> {
        ok_or_refusal(s.put(&path(p.word()), ""), &[200, 201, 204]).map(|_| ())
    }

    pub fn define(&mut self, s: &mut Session, d: &MocDefine) -> Defined {
        match s.post(&path("moc"), &d.body()) {
            Ok(r) if r.status == 201 || r.status == 200 => match r.header("location").and_then(stream_id) {
                Some(id) => {
                    self.mine.insert(id, d.clone());
                    self.first_id.get_or_insert(id);
                    self.probe.get_or_insert_with(|| d.clone());
                    Defined::Id(id)
                }
                None => {
                    self.unknown_defines += 1;
                    Defined::Unknown(format!("defined (HTTP {}) without a stream number", r.status))
                }
            },
            Ok(r) => Defined::Refused(Refusal::from_response(&r)),
            Err(f @ (Failure::Net { maybe_done: true, .. } | Failure::Format(_))) => {
                self.unknown_defines += 1;
                Defined::Unknown(f.to_string())
            }
            Err(f) => Defined::Refused(Refusal::from_failure(&f)),
        }
    }

    pub fn start(&mut self, s: &mut Session) -> Result<(), Refusal> {
        ok_or_refusal(s.post(&path("startstream"), ""), &[200, 201, 204])?;
        self.started = true;
        Ok(())
    }

    pub fn stop(&mut self, s: &mut Session) -> Result<(), Refusal> {
        let r = ok_or_refusal(s.post(&path("stopstream"), ""), &[200, 201, 204]).map(|_| ());
        self.started = false;
        r
    }

    pub fn delete(&mut self, s: &mut Session, id: u32) -> Result<(), Refusal> {
        if !self.mine.contains_key(&id) {
            return Err(Refusal { status: None, code: None, icode: None, text: format!("stream {id} is not one of this program's"), network: false });
        }
        ok_or_refusal(s.delete(&path(&format!("moc/{id}"))), &[200, 202, 204])?;
        self.mine.remove(&id);
        Ok(())
    }

    pub fn delete_all(&mut self, s: &mut Session) -> (u32, Vec<u32>) {
        let ids: Vec<u32> = self.mine.keys().copied().collect();
        let mut deleted = 0;
        let mut failed = Vec::new();
        let mut unreachable = 0;
        for id in ids {
            if unreachable >= GIVE_UP_AFTER {
                failed.push(id);
                continue;
            }
            match self.delete(s, id) {
                Ok(()) => {
                    deleted += 1;
                    unreachable = 0;
                }
                Err(r) => {
                    unreachable = if r.network { unreachable + 1 } else { 0 };
                    failed.push(id);
                }
            }
        }
        (deleted, failed)
    }

    pub fn reclaim(&mut self, s: &mut Session) -> bool {
        if self.unknown_defines == 0 {
            return true;
        }
        let (Some(probe), Some(top)) = (self.probe.clone(), self.first_id) else { return false };
        let Ok(got) = self.fill(s, &probe) else { return false };
        let lost = missing_below(top, &got);
        if lost.len() as u32 > self.unknown_defines {
            return false;
        }
        for id in &lost {
            if ok_or_refusal(s.delete(&path(&format!("moc/{id}"))), &[200, 202, 204]).is_err() {
                return false;
            }
        }
        if !lost.is_empty() && !self.fill(s, &probe).is_ok_and(|again| missing_below(top, &again).is_empty()) {
            return false;
        }
        self.unknown_defines = 0;
        true
    }

    fn fill(&mut self, s: &mut Session, probe: &MocDefine) -> Result<Vec<u32>, String> {
        let mut got = Vec::new();
        let mut trouble = None;
        for _ in 0..ALONE_TEST {
            match self.define(s, probe) {
                Defined::Id(id) => got.push(id),
                Defined::Refused(r) => trouble = Some(format!("a test stream was refused ({})", r.meaning())),
                Defined::Unknown(e) => trouble = Some(format!("a test stream got no answer ({e})")),
            }
            if trouble.is_some() {
                break;
            }
        }
        for id in &got {
            if self.delete(s, *id).is_err() {
                trouble = Some("a test stream could not be removed".into());
            }
        }
        got.sort_unstable_by(|a, b| b.cmp(a));
        trouble.map_or(Ok(got), Err)
    }

    pub fn leave(&mut self, s: &mut Session, policy: Leave) -> Leaving {
        let mut out = Leaving::default();
        if self.started {
            let _ = self.stop(s);
        }
        let (deleted, failed) = self.delete_all(s);
        out.deleted = deleted;
        out.still_defined = failed;
        self.reclaim(s);
        out.unknown_defines = self.unknown_defines;
        if !self.connected {
            out.note = "never connected to InfoStream".into();
            return out;
        }
        match policy {
            Leave::KeepSlot => {
                out.note = "kept the InfoStream client place (no streamdisconnect)".into();
                return out;
            }
            Leave::KeepSlotWhileRunning => {
                out.note = "kept the client place: a program is running (or the controller would not say), and giving it back is only done while the robot stands still".into();
                return out;
            }
            Leave::FreeSlotWhenAlone => {}
        }
        if !out.still_defined.is_empty() || self.unknown_defines > 0 {
            out.note = "kept the client place: some of this program's streams may still be defined".into();
            return out;
        }
        let Some(probe) = self.probe.clone() else {
            out.note = "kept the client place: no stream was ever defined to test with".into();
            return out;
        };
        match self.fill(s, &probe) {
            Err(e) => {
                out.still_defined = self.mine.keys().copied().collect();
                out.unknown_defines = self.unknown_defines;
                out.note = format!("kept the client place: {e}");
            }
            Ok(got) if !missing_below(TOP_ID, &got).is_empty() || got.first().is_none_or(|id| *id > TOP_ID) => {
                out.probe_id = got.first().copied();
                out.note = format!("kept the client place: other programs (or a run that was cut off) hold {} stream(s)", missing_below(TOP_ID, &got).len());
            }
            Ok(got) => {
                out.probe_id = got.first().copied();
                match ok_or_refusal(s.post(&path("streamdisconnect"), ""), &[200, 201, 204]) {
                    Ok(_) => {
                        out.disconnected = true;
                        self.connected = false;
                        out.note = "no other program held a stream: disconnected from InfoStream to free the client place".into();
                    }
                    Err(r) => out.note = format!("streamdisconnect refused: {}", r.meaning()),
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_define_body_is_written_as_robotstudio_writes_it() {
        let d = MocDefine::native(9876, MechUnit::new("ROB_1").unwrap(), 0);
        assert_eq!(d.body(), "signal-number=9876&mech-unit=ROB_1&axis-number=0&sample-rate=8&log-period=1");
    }

    #[test]
    fn a_stream_number_is_read_only_from_a_clean_location() {
        assert_eq!(stream_id("/rw/_istream/moc/215"), Some(215));
        assert_eq!(stream_id("https://192.168.125.1/rw/_istream/moc/7/"), Some(7));
        assert_eq!(stream_id("/rw/_istream/moc/12?x=1"), Some(12));
        for bad in ["", "/", "/rw/_istream/moc/", "/rw/_istream/moc/-1", "/rw/_istream/moc/1a", "/rw/_istream/moc/99999999999"] {
            assert_eq!(stream_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn refusals_read_their_inner_code_and_say_what_it_means() {
        let body = br#"<html><body><div class="status"><span class="code">-1073414146</span><span class="msg">rws_resource_infostream.cpp[121] Failed to define stream code:-1073414146 icode:-50228</span></div></body></html>"#;
        let r = Refusal::from_response(&Response { status: 400, headers: vec![], body: body.to_vec() });
        assert_eq!((r.status, r.code, r.icode), (Some(400), Some(-1_073_414_146), Some(-50228)));
        assert!(r.writes_an_event());
        assert!(r.meaning().contains("does not know this signal"));
        let r = Refusal::from_response(&Response { status: 500, headers: vec![], body: b"not xhtml".to_vec() });
        assert_eq!(r.icode, None);
        assert!(r.meaning().contains("HTTP 500"));
    }
}

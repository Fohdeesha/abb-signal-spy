use std::collections::{BTreeMap, BTreeSet};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use spy_core::request::MechUnit;
use spy_core::rws2::feed::{self, Feed, FeedEvent};
use spy_core::rws2::istream::{icode, Defined, Istream, Leave, Leaving, MocDefine, Protocol, TOP_ID};
use spy_core::rws2::net::{Scheme, Target};
use spy_core::rws2::session::{wall_ms, Credentials, Failure, Session};
use spy_core::rws2::xhtml;

use crate::out::{self, Output};
use crate::sweep::{self, Candidate, Group, StreamStats};
use crate::system;

mod events;
mod pages;
mod record;
#[cfg(test)]
mod tests;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize)]
pub enum StepId {
    Reach,
    Login,
    Identity,
    RobApi,
    Stream,
    Sweep,
    Axes,
    Rates,
    Units,
    Motion,
    EventLog,
    Cleanup,
    Package,
}

impl StepId {
    pub const ALL: [StepId; 13] = [
        StepId::Reach,
        StepId::Login,
        StepId::Identity,
        StepId::RobApi,
        StepId::Stream,
        StepId::Sweep,
        StepId::Axes,
        StepId::Rates,
        StepId::Units,
        StepId::Motion,
        StepId::EventLog,
        StepId::Cleanup,
        StepId::Package,
    ];
    pub fn title(self) -> &'static str {
        match self {
            StepId::Reach => "reach the controller",
            StepId::Login => "log in",
            StepId::Identity => "read the controller's details",
            StepId::RobApi => "check the older RobAPI port",
            StepId::Stream => "stream one signal",
            StepId::Sweep => "try the signal numbers",
            StepId::Axes => "read each axis",
            StepId::Rates => "try faster sampling",
            StepId::Units => "read the other robots",
            StepId::Motion => "record while the robot moves",
            StepId::EventLog => "read what the event log gained",
            StepId::Cleanup => "clean up on the controller",
            StepId::Package => "pack the results",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum StepState {
    Waiting,
    Running,
    Done,
    Partial,
    Failed,
    Skipped,
}

impl StepState {
    pub fn word(self) -> &'static str {
        match self {
            StepState::Waiting => "waiting",
            StepState::Running => "running",
            StepState::Done => "done",
            StepState::Partial => "partly",
            StepState::Failed => "failed",
            StepState::Skipped => "skipped",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Finish {
    pub folder: PathBuf,
    pub zip: Option<PathBuf>,
    pub zip_bytes: u64,
    pub lines: Vec<String>,
    pub streamed: bool,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub title: String,
    pub text: String,
    pub go: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Step(StepId, StepState, String),
    Line(String),
    Progress(String),
    Ask(Question),
    Answered,
    MotionReady { seconds: u32 },
    Recording { left_s: u32, samples: u64, moved: Vec<bool> },
    Finished(Finish),
}

#[derive(Debug, Default)]
pub struct Control {
    pub stop: AtomicBool,
    pub go_on: AtomicBool,
    pub motion_start: AtomicBool,
    pub motion_skip: AtomicBool,
    pub motion_end: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    GoOn,
    Settled,
    TimedOut,
    Stopped,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub host: String,
    pub port: Option<u16>,
    pub scheme: Option<Scheme>,
    pub creds: Credentials,
    pub out_root: PathBuf,
    pub budget: u32,
    pub record_seconds: u32,
    pub interactive: bool,
    pub together: usize,
    pub listen_ms: u64,
    pub set_ms: u64,
    pub sweep_limit: Option<usize>,
    pub leave: Leave,
    pub robapi_port: u16,
    pub pace: Duration,
    pub ask_wait: Duration,
    pub sweep_time: Duration,
    pub axes_time: Duration,
    pub units_time: Duration,
    #[cfg(test)]
    pub crash_in: Option<&'static str>,
}

pub const DEFAULT_BUDGET: u32 = 100;
pub const DEFAULT_RECORD_S: u32 = 180;
pub const MAX_TOGETHER: usize = 24;
pub const FEWEST_TOGETHER: usize = 6;
pub const RESERVE: u32 = 20;
pub const MOTION_RESERVE: u32 = 5;
pub const MOTION_WAIT: Duration = Duration::from_secs(20 * 60);
pub const PLACE_WAIT: Duration = Duration::from_secs(120);
pub const KEEP_SESSION: Duration = Duration::from_secs(30);
pub const LOOK_AGAIN: Duration = Duration::from_secs(2);
pub const NEEDED_BYTES: u64 = 300 << 20;
const GONE_AFTER: u32 = 4;
const ODD_REFUSALS: u32 = 5;
const DEFECTS_LOGGED: u32 = 20;
const SILENT_BATCHES: u32 = 6;
const TEXT_SIGNALS: [u32; 6] = [221, 222, 225, 9872, 9873, 9875];
const FAST_RATE: u32 = 1;
const SYSTEM_FAILURE: &str = "the controller is in system failure, so it cannot read signals. Restart it, wait until the FlexPendant shows no failure, and run this again";
const FAST_SIGNALS: [u32; 12] = [4000, 4001, 4002, 6466, 1718, 8315, 5000, 5027, 5005, 970, 1246, 9876];
const FAST_TOGETHER: usize = 6;

impl Plan {
    pub fn new(host: &str, creds: Credentials, out_root: PathBuf) -> Plan {
        Plan {
            host: host.trim().to_string(),
            port: None,
            scheme: None,
            creds,
            out_root,
            budget: DEFAULT_BUDGET,
            record_seconds: DEFAULT_RECORD_S,
            interactive: true,
            together: MAX_TOGETHER,
            listen_ms: 1000,
            set_ms: 10_000,
            sweep_limit: None,
            leave: Leave::FreeSlotWhenAlone,
            robapi_port: spy_core::session::ROBAPI_PORT,
            pace: Duration::from_millis(10),
            ask_wait: Duration::from_secs(15 * 60),
            sweep_time: Duration::from_secs(10 * 60),
            axes_time: Duration::from_secs(8 * 60),
            units_time: Duration::from_secs(4 * 60),
            #[cfg(test)]
            crash_in: None,
        }
    }
    pub fn targets(&self) -> Vec<(Target, bool)> {
        let t = |scheme, port| Target { host: self.host.clone(), port, scheme };
        match (self.port, self.scheme) {
            (Some(p), Some(s)) => vec![(t(s, p), true)],
            (Some(p), None) => vec![(t(Scheme::Https, p), true), (t(Scheme::Http, p), false)],
            (None, Some(Scheme::Http)) => vec![(t(Scheme::Http, 80), true)],
            (None, Some(Scheme::Https)) => vec![(t(Scheme::Https, 443), true)],
            (None, None) => vec![(t(Scheme::Https, 443), true), (t(Scheme::Http, 80), false)],
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Key {
    pub number: u32,
    pub unit: String,
    pub axis: u8,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Row {
    pub key: Key,
    pub group: Option<Group>,
    pub name: String,
    pub outcome: &'static str,
    pub icode: Option<i64>,
    pub meaning: String,
    pub beside: usize,
    pub stream: Option<u32>,
    pub set: Option<usize>,
    pub stats: StreamStats,
}

const VALID: &str = "valid";
const REFUSED: &str = "refused";
const NO_ANSWER: &str = "no answer";
const NOT_TRIED: &str = "not tried";
const RECORDED: &str = "recorded";

fn clean(x: &str) -> String {
    x.replace(['\t', '\n', '\r'], " ")
}

fn shown<T: std::fmt::Display>(x: Option<T>) -> String {
    x.map(|v| v.to_string()).unwrap_or_default()
}

impl Row {
    fn new(key: Key, c: &Candidate) -> Row {
        Row { key, group: Some(c.group), name: c.name.clone(), outcome: "", icode: None, meaning: String::new(), beside: 0, stream: None, set: None, stats: StreamStats::default() }
    }
    fn tsv_head() -> &'static str {
        "number\tunit\taxis\tgroup\tcatalogue_name\toutcome\ticode\tmeaning\tbeside\tstream\tset\ttype\tsamples\tper_second\tstep_ms\tmin\tmax\tfirst\tlast\ttexts\n"
    }
    fn tsv(&self) -> String {
        let s = &self.stats;
        let cells = [
            self.key.number.to_string(),
            self.key.unit.clone(),
            (self.key.axis + 1).to_string(),
            self.group.map(|g| format!("{g:?}")).unwrap_or_default(),
            clean(&self.name),
            self.outcome.to_string(),
            shown(self.icode),
            clean(&self.meaning),
            self.beside.to_string(),
            shown(self.stream),
            shown(self.set),
            s.kind.unwrap_or("").to_string(),
            s.samples.to_string(),
            s.per_second().map(|r| format!("{r:.0}")).unwrap_or_default(),
            shown(s.usual_step()),
            shown(s.min),
            shown(s.max),
            clean(s.first.as_deref().unwrap_or("")),
            clean(s.last.as_deref().unwrap_or("")),
            clean(&s.distinct_texts.join(" | ")),
        ];
        cells.join("\t") + "\n"
    }
}

fn table(rows: impl IntoIterator<Item = Row>) -> String {
    rows.into_iter().fold(String::from(Row::tsv_head()), |t, r| t + &r.tsv())
}

#[derive(Debug, Default, serde::Serialize)]
struct Report {
    tool_version: String,
    started: String,
    finished: String,
    windows: String,
    target: Option<String>,
    tried_targets: Vec<(String, String)>,
    tls_certificate_bytes: Option<usize>,
    connections_opened: u32,
    busy_answers: u32,
    rw_version: Option<String>,
    system_name: Option<String>,
    controller_type: Option<String>,
    units: Vec<(String, u8)>,
    robapi: String,
    first_stream_id: Option<u32>,
    other_programs_streams: Option<u32>,
    stream_check: String,
    most_together: usize,
    budget: u32,
    budget_used: u32,
    refusals: BTreeMap<String, u32>,
    valid_numbers: BTreeMap<String, usize>,
    tried_numbers: usize,
    not_tried_numbers: usize,
    controller_errors_seen: Vec<String>,
    motion: String,
    motion_sets: usize,
    motion_left_out: Vec<u32>,
    axes_moved: Vec<bool>,
    events_added: BTreeMap<String, u32>,
    leaving: Option<Leaving>,
    steps: Vec<(StepId, StepState, String)>,
    feed_drops: u64,
    write_errors: u32,
}

struct LiveStream {
    key: Key,
    rate: u32,
    from_ms: u64,
}

struct Pass<'a> {
    phase: &'a str,
    unit: &'a MechUnit,
    axis: u8,
    keep: u32,
    until: Instant,
}

struct Run {
    plan: Plan,
    ctl: Arc<Control>,
    tx: Sender<Event>,
    out: Arc<Output>,
    session: Option<Session>,
    reached_without_login: bool,
    net_fail: Arc<AtomicU32>,
    halt: Option<String>,
    odd_refusals: u32,
    istream: Istream,
    feed: Option<Feed>,
    units: Vec<(String, u8)>,
    together: usize,
    budget_left: u32,
    plan_rows: Vec<Candidate>,
    sweep_rows: BTreeMap<u32, Row>,
    extra_rows: Vec<Row>,
    fast_rows: Vec<Row>,
    motion_rows: Vec<Row>,
    live: BTreeMap<u32, LiveStream>,
    stream_times: String,
    reference: record::Reference,
    log: events::LogWatch,
    asked_about: BTreeSet<String>,
    subscription_group: Option<String>,
    report: Report,
    streamed: bool,
    defects_logged: u32,
    silent_batches: u32,
}

pub fn run(plan: Plan, ctl: Arc<Control>, tx: Sender<Event>) {
    let _awake = system::StayAwake::new();
    let started = SystemTime::now();
    let nothing_done = |folder: PathBuf, why: String| {
        let _ = tx.send(Event::Line(why.clone()));
        let _ = tx.send(Event::Finished(Finish { folder, zip: None, zip_bytes: 0, lines: Vec::new(), streamed: false, problem: Some(why) }));
    };
    let mut tried = Vec::new();
    let mut made = None;
    for root in system::result_folders(&plan.out_root) {
        match std::fs::create_dir_all(&root).map_err(|e| e.to_string()).and_then(|_| Output::create(&root, started)) {
            Ok(o) => {
                made = Some((root, o));
                break;
            }
            Err(e) => tried.push(format!("{} ({e})", root.display())),
        }
    }
    let Some((root, out)) = made else {
        return nothing_done(plan.out_root.clone(), format!("the results folder could not be made: {}", tried.join("; ")));
    };
    if let Some(free) = system::free_bytes(&root)
        && free < NEEDED_BYTES
    {
        let dir = out.dir().to_path_buf();
        drop(out);
        let _ = std::fs::remove_dir_all(dir);
        return nothing_done(root.clone(), format!("the disk has only {} MB free, and this needs {} MB", free >> 20, NEEDED_BYTES >> 20));
    }
    let plan_rows = sweep::parse_plan(sweep::PLAN).unwrap_or_default();
    let mut r = Run {
        budget_left: plan.budget,
        together: plan.together.clamp(1, MAX_TOGETHER),
        plan,
        ctl,
        tx,
        out: Arc::new(out),
        session: None,
        reached_without_login: false,
        net_fail: Arc::new(AtomicU32::new(0)),
        halt: None,
        odd_refusals: 0,
        istream: Istream::new(),
        feed: None,
        units: Vec::new(),
        plan_rows,
        sweep_rows: BTreeMap::new(),
        extra_rows: Vec::new(),
        fast_rows: Vec::new(),
        motion_rows: Vec::new(),
        live: BTreeMap::new(),
        stream_times: String::from("phase\tstream\tnumber\tunit\taxis\trate\tfrom_ms\tto_ms\n"),
        reference: record::Reference::default(),
        log: events::LogWatch::default(),
        asked_about: BTreeSet::new(),
        subscription_group: None,
        report: Report { tool_version: VERSION.into(), started: spy_core::util::wall_iso(started), windows: system::windows_version(), ..Report::default() },
        streamed: false,
        defects_logged: 0,
        silent_batches: 0,
    };
    r.report.budget = r.plan.budget;
    let _ = r.tx.send(Event::Line(format!("results go to {}", r.out.dir().display())));
    r.line(&format!("OmniCore capture {VERSION} for ABB Signal Spy"));
    for id in StepId::ALL {
        let _ = r.tx.send(Event::Step(id, StepState::Waiting, String::new()));
    }
    r.go();
}

impl Run {
    fn line(&mut self, text: &str) {
        self.out.log(text);
        let _ = self.tx.send(Event::Line(text.to_string()));
    }

    fn progress(&self, text: String) {
        let _ = self.tx.send(Event::Progress(text));
    }

    fn step(&mut self, id: StepId, state: StepState, text: &str) {
        self.out.log(&format!("[{}] {}: {}", id.title(), state.word(), text));
        if !matches!(state, StepState::Running) {
            self.report.steps.push((id, state, text.to_string()));
        }
        let _ = self.tx.send(Event::Step(id, state, text.to_string()));
    }

    fn stopping(&self) -> bool {
        self.ctl.stop.load(Ordering::Relaxed)
    }

    fn gone(&self) -> bool {
        self.net_fail.load(Ordering::Relaxed) >= GONE_AFTER
    }

    fn halted(&self) -> Option<String> {
        if self.stopping() {
            Some("stopped by you".into())
        } else if self.gone() {
            Some("the controller stopped answering".into())
        } else {
            self.halt.clone()
        }
    }

    fn guarded(&mut self, id: StepId, f: impl FnOnce(&mut Run) -> (StepState, String)) -> StepState {
        if !matches!(id, StepId::EventLog | StepId::Cleanup | StepId::Package)
            && let Some(why) = self.halted()
        {
            self.step(id, StepState::Skipped, &why);
            return StepState::Skipped;
        }
        self.step(id, StepState::Running, "");
        let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| f(self)));
        let (state, text) = match outcome {
            Ok(x) => x,
            Err(p) => {
                let why = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "unknown".into());
                if let Ok(b) = std::fs::read(crate::crash_file(&self.plan.out_root)) {
                    self.out.bytes("crash.txt", &b);
                }
                let _ = std::panic::catch_unwind(AssertUnwindSafe(|| self.delete_all_mine("crash")));
                (StepState::Failed, format!("this step crashed ({why}); the run went on"))
            }
        };
        self.step(id, state, &text);
        state
    }

    fn go(&mut self) {
        let reached = self.guarded(StepId::Reach, |r| r.reach());
        let logged_in = reached == StepState::Done && self.guarded(StepId::Login, |r| r.login()) == StepState::Done;
        if !logged_in {
            let why = if reached == StepState::Done { "no login" } else { "the controller was not reached" };
            if reached != StepState::Done {
                self.step(StepId::Login, StepState::Skipped, why);
            }
            self.skip_rest_from(StepId::Identity, why);
            self.guarded(StepId::RobApi, |r| r.robapi());
            self.finish();
            return;
        }
        self.guarded(StepId::Identity, |r| r.identity());
        self.guarded(StepId::RobApi, |r| r.robapi());
        let streams = self.guarded(StepId::Stream, |r| r.stream_check());
        if matches!(streams, StepState::Done | StepState::Partial) {
            self.guarded(StepId::Sweep, |r| r.sweep());
            self.guarded(StepId::Axes, |r| r.axes());
            self.guarded(StepId::Rates, |r| r.rates());
            self.guarded(StepId::Units, |r| r.other_units());
            self.guarded(StepId::Motion, |r| r.motion());
        } else {
            for id in [StepId::Sweep, StepId::Axes, StepId::Rates, StepId::Units, StepId::Motion] {
                self.step(id, StepState::Skipped, "no signal stream could be set up");
            }
        }
        self.guarded(StepId::EventLog, |r| r.event_log());
        self.finish();
    }

    fn skip_rest_from(&mut self, from: StepId, why: &str) {
        for id in StepId::ALL.into_iter().filter(|i| *i >= from && !matches!(i, StepId::RobApi | StepId::Cleanup | StepId::Package)) {
            self.step(id, StepState::Skipped, why);
        }
    }

    fn finish(&mut self) {
        self.guarded(StepId::Cleanup, |r| r.cleanup());
        self.guarded(StepId::Package, |r| r.package());
    }

    fn ask(&mut self, q: Question, wait: Duration, settled: fn(&mut Run) -> bool) -> Answer {
        self.line(&format!("asked: {}", q.title));
        if !self.plan.interactive {
            return Answer::GoOn;
        }
        self.ctl.go_on.store(false, Ordering::Relaxed);
        let _ = self.tx.send(Event::Ask(q));
        let started = Instant::now();
        let mut looked = Instant::now();
        let answer = loop {
            if self.stopping() || self.gone() {
                break Answer::Stopped;
            }
            if self.ctl.go_on.swap(false, Ordering::Relaxed) {
                break Answer::GoOn;
            }
            if started.elapsed() >= wait {
                break Answer::TimedOut;
            }
            if looked.elapsed() >= LOOK_AGAIN {
                if settled(self) {
                    break Answer::Settled;
                }
                looked = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let _ = self.tx.send(Event::Answered);
        self.line(&format!("answer: {answer:?}"));
        answer
    }

    fn new_session(&self, target: Target) -> Session {
        let mut s = Session::new(target, self.plan.creds.clone());
        let out = self.out.clone();
        let fails = self.net_fail.clone();
        s.observe(Box::new(move |e| {
            if e.status.is_some() {
                fails.store(0, Ordering::Relaxed);
            } else {
                fails.fetch_add(1, Ordering::Relaxed);
            }
            let json = if e.path.starts_with("/rw/elog/") {
                let mut short = e.clone();
                short.answer.clear();
                serde_json::to_string(&short)
            } else {
                serde_json::to_string(e)
            };
            if let Ok(j) = json {
                out.exchange(&j);
            }
        }));
        s
    }

    fn reach(&mut self) -> (StepState, String) {
        if self.plan.host.is_empty() {
            return (StepState::Failed, "no controller address was given".into());
        }
        let mut notes = Vec::new();
        for (t, with_login) in self.plan.targets() {
            self.net_fail.store(0, Ordering::Relaxed);
            let mut s = self.new_session(t.clone());
            s.set_deadline(Duration::from_secs(10));
            s.withhold_login(!with_login);
            self.progress(format!("trying {t}"));
            let r = s.get("/rw/system");
            let what = match &r {
                Ok(resp) => format!("HTTP {}", resp.status),
                Err(e) => e.to_string(),
            };
            self.line(&format!("{t}: {what}"));
            self.report.tried_targets.push((t.to_string(), what.clone()));
            notes.push(format!("{t}: {what}"));
            if let Some(c) = s.conn().certificate() {
                self.out.bytes("certificate.der", c);
                self.report.tls_certificate_bytes = Some(c.len());
            }
            let status = match &r {
                Ok(resp) => resp.status,
                Err(Failure::Login) => 401,
                Err(_) => 0,
            };
            if matches!(status, 200 | 401 | 403) {
                self.report.target = Some(t.to_string());
                self.reached_without_login = !with_login;
                self.session = Some(s);
                return (StepState::Done, format!("{t} answered (HTTP {status})"));
            }
        }
        self.net_fail.store(0, Ordering::Relaxed);
        (StepState::Failed, format!("no answer: {}. Check the address and the cable. On the service port the address is 192.168.125.1. On any other port, Robot Web Services must be switched on for that network in the controller's Firewall Manager.", notes.join("; ")))
    }

    fn login(&mut self) -> (StepState, String) {
        let s = self.session.as_mut().expect("reached");
        if s.challenge().is_some_and(|c| c.to_ascii_lowercase().starts_with("digest")) {
            return (StepState::Failed, "this is an older controller (IRC5). ABB Signal Spy itself already reads those; this tool is for OmniCore only".into());
        }
        let refused = "the controller refused the user name or password. ABB's default is \"Default User\" with \"robotics\"; check them and run this again".to_string();
        if !self.reached_without_login && s.refused_logins() > 0 {
            return (StepState::Failed, refused);
        }
        s.withhold_login(false);
        match s.get("/rw/system") {
            Ok(r) if r.status == 200 => {
                self.out.bytes("controller/system.xml", &r.body);
                let doc = xhtml::parse(&String::from_utf8_lossy(&r.body));
                let sys = doc.of_class("sys-system").next().cloned().unwrap_or_default();
                let v = sys.span("rwversion").unwrap_or("").to_string();
                let name = sys.span("name").unwrap_or("").to_string();
                self.report.rw_version = (!v.is_empty()).then(|| v.clone());
                self.report.system_name = (!name.is_empty()).then(|| name.clone());
                s.set_pace(self.plan.pace);
                s.set_deadline(spy_core::rws2::session::REQUEST_DEADLINE);
                if v.starts_with('6') || v.starts_with('5') {
                    return (StepState::Failed, format!("this is RobotWare {v} (an IRC5). ABB Signal Spy itself already reads those; this tool is for OmniCore only"));
                }
                if self.system_failure() {
                    return (StepState::Failed, SYSTEM_FAILURE.into());
                }
                (StepState::Done, format!("logged in; RobotWare {}, system \"{}\"", if v.is_empty() { "?" } else { &v }, name))
            }
            Ok(r) if r.status == 403 => (StepState::Failed, "this user is not allowed to read the controller over the network (HTTP 403). Try another user".into()),
            Ok(r) if r.status == 404 || r.status == 406 => (StepState::Failed, format!("HTTP {}: this does not look like an OmniCore (Robot Web Services 2.0)", r.status)),
            Ok(r) => (StepState::Failed, format!("the controller answered HTTP {}", r.status)),
            Err(Failure::Login) => (StepState::Failed, refused),
            Err(e) => (StepState::Failed, e.to_string()),
        }
    }

    fn get_text(&mut self, path: &str) -> Option<String> {
        match self.session.as_mut()?.get(path) {
            Ok(r) if r.status == 200 => Some(String::from_utf8_lossy(&r.body).into_owned()),
            Ok(_) => None,
            Err(e) => {
                self.out.log(&format!("GET {path}: {e}"));
                None
            }
        }
    }

    fn system_failure(&mut self) -> bool {
        self.get_text("/rw/panel/ctrl-state").is_some_and(|t| xhtml::parse(&t).items.iter().any(|i| i.span("ctrlstate") == Some("sysfail")))
    }

    fn program_running(&mut self) -> Option<bool> {
        let text = self.get_text("/rw/rapid/execution")?;
        let doc = xhtml::parse(&text);
        doc.items.iter().find_map(|i| i.span("ctrlexecstate")).map(|s| s == "running")
    }

    fn robapi(&mut self) -> (StepState, String) {
        use std::net::ToSocketAddrs;
        let host = self.plan.host.trim_matches(['[', ']']).to_string();
        let port = self.plan.robapi_port;
        let Some(addr) = (host.as_str(), port).to_socket_addrs().ok().and_then(|mut a| a.next()) else {
            self.report.robapi = "address not found".into();
            return (StepState::Skipped, "the address could not be looked up".into());
        };
        match spy_core::discovery::hello(addr, Duration::from_secs(4)) {
            Ok(a) => {
                let text = format!("port {port} answers RobAPI: {a:?}");
                self.report.robapi = text.clone();
                self.out.text("robapi-hello.txt", &text);
                (StepState::Done, format!("port {port} answers RobAPI (a handshake only, nothing else sent)"))
            }
            Err(e) => {
                self.report.robapi = e;
                (StepState::Done, format!("port {port} is closed, as expected on an OmniCore"))
            }
        }
    }

    fn unit0(&self) -> (MechUnit, u8) {
        self.units.first().and_then(|(u, a)| MechUnit::new(u).ok().map(|m| (m, *a))).unwrap_or_else(|| (MechUnit::new("ROB_1").expect("a valid name"), 6))
    }

    fn ensure_feed(&mut self) -> Result<(), String> {
        if self.feed.is_some() {
            return Ok(());
        }
        self.drop_subscription();
        let s = self.session.as_mut().ok_or("no session")?;
        let (ws, sub) = feed::subscribe(s, "/rw/_istream", 1).map_err(|e| e.to_string())?;
        self.out.log(&format!("live feed opened: {sub:?}"));
        self.subscription_group = sub.group.clone();
        self.feed = Some(feed::spawn(ws, 20_000));
        Ok(())
    }

    fn close_feed(&mut self) {
        if let Some(f) = self.feed.take() {
            self.report.feed_drops += f.dropped();
        }
    }

    fn drop_subscription(&mut self) {
        if let Some(g) = self.subscription_group.take()
            && let Some(s) = self.session.as_mut()
        {
            let _ = s.delete(&format!("/subscription/{g}"));
        }
    }

    fn take_feed_event(&mut self, phase: &str, wait: Duration, keys: &BTreeMap<u32, Key>, stats: &mut BTreeMap<u32, StreamStats>) -> Result<u64, String> {
        let Some(f) = self.feed.as_ref() else { return Err("no live feed".into()) };
        match f.recv_timeout(wait) {
            Some(FeedEvent::Binary { wall_ms, data }) => {
                self.out.frame(phase, wall_ms, out::FRAME_BINARY, &data);
                let mut recs = Vec::new();
                let mut defects = Vec::new();
                spy_core::sample::decode(&data, &mut recs, &mut defects);
                if !defects.is_empty() && self.defects_logged < DEFECTS_LOGGED {
                    self.defects_logged += 1;
                    self.out.log(&format!("decode defects in a {phase} frame: {defects:?}"));
                }
                let mut n = 0;
                for r in recs {
                    if keys.contains_key(&r.stream) {
                        n += r.values.len() as u64;
                        stats.entry(r.stream).or_default().add(&r);
                    }
                }
                Ok(n)
            }
            Some(FeedEvent::Text { wall_ms, data }) => {
                self.out.frame(phase, wall_ms, out::FRAME_TEXT, &data);
                Ok(0)
            }
            Some(FeedEvent::Ended { why, .. }) => {
                self.close_feed();
                self.line(&format!("the live feed ended: {why}"));
                Err(why)
            }
            None => Ok(0),
        }
    }

    fn listen(&mut self, phase: &str, keys: &BTreeMap<u32, Key>, stats: &mut BTreeMap<u32, StreamStats>, how_long: Duration) -> Result<u64, String> {
        #[cfg(test)]
        assert!(self.plan.crash_in != Some(phase), "a crash on purpose");
        self.ensure_feed()?;
        let s = self.session.as_mut().ok_or("no session")?;
        self.istream.start(s).map_err(|r| r.meaning())?;
        let until = Instant::now() + how_long;
        let mut total = 0;
        let mut ended = None;
        while Instant::now() < until && !self.stopping() {
            match self.take_feed_event(phase, Duration::from_millis(50), keys, stats) {
                Ok(n) => total += n,
                Err(e) => {
                    ended = Some(e);
                    break;
                }
            }
        }
        total += self.stop_streams(phase, keys, stats);
        ended.map_or(Ok(total), Err)
    }

    fn stop_streams(&mut self, phase: &str, keys: &BTreeMap<u32, Key>, stats: &mut BTreeMap<u32, StreamStats>) -> u64 {
        if let Some(s) = self.session.as_mut() {
            let _ = self.istream.stop(s);
        }
        let quiet = Instant::now() + Duration::from_millis(200);
        let mut total = 0;
        while self.feed.is_some() && Instant::now() < quiet {
            total += self.take_feed_event(phase, Duration::from_millis(20), keys, stats).unwrap_or(0);
        }
        total
    }

    fn define(&mut self, d: &MocDefine) -> Defined {
        if self.istream.mine().len() >= MAX_TOGETHER {
            return Defined::Unknown(format!("{MAX_TOGETHER} streams are the most this program sets up at once"));
        }
        let Some(s) = self.session.as_mut() else { return Defined::Unknown("no session".into()) };
        let out = self.istream.define(s, d);
        match &out {
            Defined::Id(id) => {
                self.odd_refusals = 0;
                self.report.most_together = self.report.most_together.max(self.istream.mine().len());
                let key = Key { number: d.signal, unit: d.unit.as_str().into(), axis: d.axis };
                self.live.insert(*id, LiveStream { key, rate: d.sample_rate, from_ms: wall_ms(SystemTime::now()) });
            }
            Defined::Refused(r) => {
                *self.report.refusals.entry(r.icode.map(|c| c.to_string()).or_else(|| r.status.map(|s| format!("HTTP {s}"))).unwrap_or_else(|| "none".into())).or_default() += 1;
                if r.writes_an_event() {
                    self.budget_left = self.budget_left.saturating_sub(1);
                    self.report.budget_used += 1;
                }
                self.odd_refusals = if r.is_about_the_signal() { 0 } else { self.odd_refusals + 1 };
                if self.halt.is_none() && (r.is(icode::NOT_CONNECTED) || r.is_login() || r.is_busy() || self.odd_refusals >= ODD_REFUSALS) {
                    self.halt = Some(format!("stopped here: {}", r.meaning()));
                }
            }
            Defined::Unknown(_) => {}
        }
        out
    }

    fn delete_all_mine(&mut self, phase: &str) {
        let now = wall_ms(SystemTime::now());
        for (id, l) in std::mem::take(&mut self.live) {
            self.stream_times += &format!("{phase}\t{id}\t{}\t{}\t{}\t{}\t{}\t{now}\n", l.key.number, l.key.unit, l.key.axis + 1, l.rate, l.from_ms);
        }
        if self.gone() {
            return;
        }
        if let Some(s) = self.session.as_mut() {
            let (_, failed) = self.istream.delete_all(s);
            if !failed.is_empty() {
                self.out.log(&format!("could not delete streams {failed:?}"));
            }
            if failed.is_empty() && self.istream.unknown_defines() > 0 && self.istream.reclaim(s) {
                self.out.log("streams whose answers were lost were found and removed");
            }
        }
    }

    fn stream_check(&mut self) -> (StepState, String) {
        let s = self.session.as_mut().expect("logged in");
        if let Err(r) = self.istream.connect(s) {
            self.report.stream_check = format!("streamconnect refused: {}", r.meaning());
            let why = match r.status {
                Some(404 | 405) => "this RobotWare version does not offer its signals over the network this way".to_string(),
                _ if r.is(icode::ALREADY_CONNECTED) || r.status == Some(500) => format!("InfoStream refused the connection: {}. Restarting the controller frees them; ABB's own tools can leave them taken", r.meaning()),
                _ => format!("InfoStream refused the connection: {}", r.meaning()),
            };
            return (StepState::Failed, why);
        }
        if let Err(r) = self.istream.protocol(s, Protocol::Protobuf) {
            self.line(&format!("binary protocol refused: {}", r.meaning()));
        }
        let (unit, _) = self.unit0();
        let mut chosen = None;
        for n in [4001u32, 4000, 9876] {
            match self.define(&MocDefine::native(n, unit.clone(), 0)) {
                Defined::Id(id) => {
                    chosen = Some((n, id));
                    break;
                }
                Defined::Refused(r) => self.line(&format!("signal {n} refused: {}", r.meaning())),
                Defined::Unknown(e) => self.line(&format!("signal {n}: no answer ({e})")),
            }
            if self.halted().is_some() {
                break;
            }
        }
        let Some((n, id)) = chosen else {
            self.report.stream_check = "no test signal could be defined".into();
            return (StepState::Failed, self.halted().unwrap_or_else(|| "none of 4001, 4000, 9876 could be defined".into()));
        };
        self.report.first_stream_id = self.istream.first_id();
        self.report.other_programs_streams = Some(TOP_ID.saturating_sub(id));
        let keys: BTreeMap<u32, Key> = [(id, Key { number: n, unit: unit.as_str().into(), axis: 0 })].into();
        let mut stats = BTreeMap::new();
        let binary = self.listen_surely("check", &keys, &mut stats, Duration::from_secs(2));
        let st = stats.remove(&id).unwrap_or_default();
        self.streamed = st.samples > 0;
        let mut text = match &binary {
            Ok(_) => format!("signal {n}: {} samples in 2 s, every {} ms ({})", st.samples, st.usual_step().map(|x| x.to_string()).unwrap_or("?".into()), st.kind.unwrap_or("no type")),
            Err(e) => format!("signal {n}: the live feed failed ({e})"),
        };
        if !self.streamed && self.halted().is_none() {
            let s = self.session.as_mut().expect("logged in");
            if self.istream.protocol(s, Protocol::Ascii).is_ok() {
                let _ = self.listen("check-text", &keys, &mut BTreeMap::new(), Duration::from_secs(2));
                if let Some(s) = self.session.as_mut() {
                    let _ = self.istream.protocol(s, Protocol::Protobuf);
                }
                text += "; no samples arrived, so the text form was tried too";
            }
        }
        self.delete_all_mine("check");
        self.report.stream_check = text.clone();
        if TOP_ID > id {
            text += &format!("; another program, or a run that was cut off, holds {} stream(s)", TOP_ID - id);
        }
        (if self.streamed { StepState::Done } else { StepState::Partial }, text)
    }

    fn listen_surely(&mut self, phase: &str, keys: &BTreeMap<u32, Key>, stats: &mut BTreeMap<u32, StreamStats>, how_long: Duration) -> Result<u64, String> {
        let should_send = keys.values().any(|k| !TEXT_SIGNALS.contains(&k.number));
        let first = self.listen(phase, keys, stats, how_long);
        let why = match &first {
            Ok(0) if should_send && self.silent_batches < SILENT_BATCHES => {
                self.silent_batches += 1;
                "no samples came".to_string()
            }
            Ok(n) => {
                if *n > 0 {
                    self.silent_batches = 0;
                }
                return first;
            }
            Err(e) => e.clone(),
        };
        if self.halted().is_some() {
            return first;
        }
        self.line(&format!("{phase}: {why}; opening the live feed again"));
        self.close_feed();
        stats.clear();
        self.listen(phase, keys, stats, how_long)
    }

    fn run_batch(&mut self, phase: &str, batch: &mut BTreeMap<u32, Key>) -> BTreeMap<u32, StreamStats> {
        let mut stats = BTreeMap::new();
        if batch.is_empty() {
            return stats;
        }
        if let Err(e) = self.listen_surely(phase, batch, &mut stats, Duration::from_millis(self.plan.listen_ms)) {
            self.line(&format!("{phase}: this batch brought no samples ({e})"));
        }
        self.delete_all_mine(phase);
        batch.clear();
        self.look_for_trouble();
        stats
    }

    fn try_numbers(&mut self, pass: &Pass<'_>, list: Vec<Candidate>, rows: &mut Vec<Row>) -> (usize, usize) {
        let mut batch: BTreeMap<u32, Key> = BTreeMap::new();
        let mut pending: BTreeMap<u32, Row> = BTreeMap::new();
        let (phase, total) = (pass.phase, list.len());
        let (mut tried, mut untried) = (0, 0);
        let mut stopped_by: Option<String> = None;
        for (i, c) in list.into_iter().enumerate() {
            if stopped_by.is_none() {
                stopped_by = self.halted().or_else(|| {
                    if self.budget_left <= pass.keep {
                        Some(if pass.keep == 0 { "the event-log budget was used up".into() } else { format!("the event-log budget was used up ({} kept for the later steps)", pass.keep) })
                    } else if Instant::now() >= pass.until {
                        Some("the time for this step was up".into())
                    } else {
                        None
                    }
                });
            }
            let key = Key { number: c.number, unit: pass.unit.as_str().into(), axis: pass.axis };
            let mut row = Row::new(key.clone(), &c);
            if let Some(why) = &stopped_by {
                row.outcome = NOT_TRIED;
                row.meaning = why.clone();
                untried += 1;
                rows.push(row);
                continue;
            }
            if i % 20 == 0 {
                self.progress(format!("{phase}: {i} of {total} numbers, {} event-log entries left in the budget", self.budget_left));
            }
            tried += 1;
            if batch.len() >= self.together {
                let stats = self.run_batch(phase, &mut batch);
                Self::settle(&mut pending, stats, rows);
            }
            for attempt in 1.. {
                row.beside = batch.len();
                match self.define(&MocDefine::native(c.number, pass.unit.clone(), pass.axis)) {
                    Defined::Id(id) => {
                        row.outcome = VALID;
                        row.stream = Some(id);
                        batch.insert(id, key.clone());
                        pending.insert(id, row.clone());
                    }
                    Defined::Refused(r) if r.is(icode::NO_CHANNEL) && attempt == 1 && !batch.is_empty() => {
                        let stats = self.run_batch(phase, &mut batch);
                        Self::settle(&mut pending, stats, rows);
                        continue;
                    }
                    Defined::Refused(r) => {
                        row.outcome = if r.is_about_the_signal() { REFUSED } else { NO_ANSWER };
                        row.icode = r.icode;
                        row.meaning = r.meaning();
                        rows.push(row.clone());
                    }
                    Defined::Unknown(e) => {
                        row.outcome = NO_ANSWER;
                        row.meaning = e;
                        rows.push(row.clone());
                    }
                }
                break;
            }
        }
        let stats = self.run_batch(phase, &mut batch);
        Self::settle(&mut pending, stats, rows);
        if let Some(why) = stopped_by {
            self.line(&format!("{phase}: {untried} number(s) not tried: {why}"));
        }
        (tried, untried)
    }

    fn settle(pending: &mut BTreeMap<u32, Row>, mut stats: BTreeMap<u32, StreamStats>, rows: &mut Vec<Row>) {
        for (id, mut row) in std::mem::take(pending) {
            row.stats = stats.remove(&id).unwrap_or_default();
            rows.push(row);
        }
    }

    fn wait_for_standstill(&mut self) -> bool {
        if self.program_running() != Some(true) {
            return true;
        }
        let q = Question {
            title: "A program is running on the controller".into(),
            text: "The next part tries signal numbers this controller may not have. That is best done while the robot stands still. Stop the program, and this goes on by itself.".into(),
            go: "go on while it runs".into(),
        };
        matches!(self.ask(q, self.plan.ask_wait, |r| r.program_running() == Some(false)), Answer::GoOn | Answer::Settled)
    }

    fn sweep(&mut self) -> (StepState, String) {
        if self.plan_rows.is_empty() {
            return (StepState::Failed, "the built-in list of numbers could not be read".into());
        }
        if !self.wait_for_standstill() {
            return (StepState::Skipped, self.halted().unwrap_or_else(|| "a program kept running".into()));
        }
        let (unit, _) = self.unit0();
        let mut first = sweep::first_pass(&self.plan_rows);
        if let Some(n) = self.plan.sweep_limit {
            first.truncate(n);
        }
        let mut rows = Vec::new();
        let keep = RESERVE.min(self.plan.budget / 4).max(self.motion_keep());
        let pass = Pass { phase: "sweep", unit: &unit, axis: 0, keep, until: Instant::now() + self.plan.sweep_time };
        let (t1, u1) = self.try_numbers(&pass, first, &mut rows);
        let tried: BTreeSet<u32> = rows.iter().map(|r| r.key.number).collect();
        let valid: BTreeSet<u32> = rows.iter().filter(|r| r.outcome == VALID).map(|r| r.key.number).collect();
        let mut second = sweep::second_pass(&self.plan_rows, &tried, &valid);
        if let Some(n) = self.plan.sweep_limit {
            second.truncate(n / 4);
        }
        let (t2, u2) = self.try_numbers(&pass, second, &mut rows);
        for r in rows {
            self.sweep_rows.insert(r.key.number, r);
        }
        let mut by_group: BTreeMap<String, usize> = BTreeMap::new();
        for r in self.sweep_rows.values().filter(|r| r.outcome == VALID) {
            *by_group.entry(r.group.map(|g| format!("{g:?}")).unwrap_or_default()).or_default() += 1;
        }
        self.report.valid_numbers = by_group.clone();
        self.report.tried_numbers = t1 + t2;
        self.report.not_tried_numbers = u1 + u2;
        let refused = self.sweep_rows.values().filter(|r| r.outcome == REFUSED).count();
        let silent = self.sweep_rows.values().filter(|r| r.outcome == VALID && r.stats.samples == 0).count();
        let text = format!(
            "{} valid ({}), {silent} of them silent, {refused} refused, {} not tried; {} of the {} event-log entries budgeted were used",
            by_group.values().sum::<usize>(),
            by_group.iter().map(|(g, n)| format!("{g} {n}")).collect::<Vec<_>>().join(", "),
            u1 + u2,
            self.plan.budget - self.budget_left,
            self.plan.budget
        );
        (if self.halted().is_some() || u1 + u2 > 0 { StepState::Partial } else { StepState::Done }, text)
    }

    fn valid_numbers(&self) -> Vec<Candidate> {
        self.sweep_rows.values().filter(|r| r.outcome == VALID).filter_map(|r| self.plan_rows.iter().find(|c| c.number == r.key.number).cloned()).collect()
    }

    fn motion_keep(&self) -> u32 {
        MOTION_RESERVE.min(self.plan.budget / 10)
    }

    fn axes(&mut self) -> (StepState, String) {
        let per_axis: Vec<Candidate> = self.valid_numbers().into_iter().filter(Candidate::per_axis).collect();
        if per_axis.is_empty() {
            return (StepState::Skipped, "no valid per-axis number to read on the other axes".into());
        }
        let (unit, axes) = self.unit0();
        let mut rows = Vec::new();
        let mut untried = 0;
        let until = Instant::now() + self.plan.axes_time;
        let mut tiers: [Vec<Candidate>; 3] = Default::default();
        for c in per_axis {
            let tier = if c.select == "axis" { 0 } else if c.group != Group::D { 1 } else { 2 };
            tiers[tier].push(c);
        }
        for mut current in tiers {
            for axis in 1..axes {
                let mut here = Vec::new();
                let phase = format!("axis{}", axis + 1);
                let pass = Pass { phase: &phase, unit: &unit, axis, keep: self.motion_keep(), until };
                untried += self.try_numbers(&pass, current.clone(), &mut here).1;
                let refused: BTreeSet<u32> = here.iter().filter(|r| r.outcome == REFUSED).map(|r| r.key.number).collect();
                current.retain(|c| !refused.contains(&c.number));
                rows.extend(here);
            }
        }
        let ok = rows.iter().filter(|r| r.outcome == VALID).count();
        let refused = rows.iter().filter(|r| r.outcome == REFUSED).count();
        self.extra_rows.extend(rows);
        let mut text = format!("{ok} readings on axes 2-{axes} of {}", unit.as_str());
        if refused > 0 {
            text += &format!(", {refused} number(s) refused past axis 1");
        }
        if untried > 0 {
            text += &format!(", {untried} not tried");
        }
        (if untried > 0 { StepState::Partial } else { StepState::Done }, text)
    }

    fn rates(&mut self) -> (StepState, String) {
        let (unit, axes) = self.unit0();
        let valid = self.valid_numbers();
        let picked: Vec<Candidate> = FAST_SIGNALS.iter().filter_map(|n| valid.iter().find(|c| c.number == *n).cloned()).collect();
        if picked.is_empty() {
            return (StepState::Skipped, "none of the signals for this test is valid here".into());
        }
        let axis = u8::from(axes > 1);
        for chunk in picked.chunks(FAST_TOGETHER) {
            if self.halted().is_some() || self.budget_left <= self.motion_keep() {
                break;
            }
            let mut batch = BTreeMap::new();
            let mut pending = BTreeMap::new();
            for c in chunk {
                let key = Key { number: c.number, unit: unit.as_str().into(), axis };
                if let Defined::Id(id) = self.define(&MocDefine { signal: c.number, unit: unit.clone(), axis, sample_rate: FAST_RATE, log_period: 1 }) {
                    batch.insert(id, key.clone());
                    pending.insert(id, Row { outcome: VALID, stream: Some(id), ..Row::new(key, c) });
                }
            }
            let stats = self.run_batch("fast", &mut batch);
            let mut rows = Vec::new();
            Self::settle(&mut pending, stats, &mut rows);
            self.fast_rows.extend(rows);
        }
        let best = self.fast_rows.iter().filter_map(|r| r.stats.per_second().map(|p| (p, r.key.number))).max_by(|a, b| a.0.total_cmp(&b.0));
        match best {
            Some((p, n)) => (StepState::Done, format!("{} signals asked for their fastest rate; the best was signal {n} at {p:.0} samples a second", self.fast_rows.len())),
            None => (StepState::Partial, "no samples arrived at the faster rate".into()),
        }
    }

    fn other_units(&mut self) -> (StepState, String) {
        let others: Vec<(String, u8)> = self.units.iter().skip(1).cloned().collect();
        if others.is_empty() {
            return (StepState::Skipped, "only one mechanical unit".into());
        }
        let valid: Vec<Candidate> = self.valid_numbers().into_iter().filter(|c| !c.is_family()).collect();
        if valid.is_empty() {
            return (StepState::Skipped, "no valid number to read".into());
        }
        let mut rows = Vec::new();
        let mut untried = 0;
        let until = Instant::now() + self.plan.units_time;
        for (u, _) in &others {
            let Ok(unit) = MechUnit::new(u) else { continue };
            let pass = Pass { phase: &format!("unit-{}", out::safe_name(u)), unit: &unit, axis: 0, keep: self.motion_keep(), until };
            untried += self.try_numbers(&pass, valid.clone(), &mut rows).1;
        }
        let ok = rows.iter().filter(|r| r.outcome == VALID).count();
        let refused = rows.iter().filter(|r| r.outcome == REFUSED).count();
        self.extra_rows.extend(rows);
        let names = others.iter().map(|(u, _)| u.as_str()).collect::<Vec<_>>().join(", ");
        (if untried > 0 || refused > 0 { StepState::Partial } else { StepState::Done }, format!("{ok} readings on {names}, {refused} refused, {untried} not tried"))
    }

    fn leave_policy(&mut self) -> Leave {
        if self.plan.leave == Leave::KeepSlot || !self.istream.connected() {
            return self.plan.leave;
        }
        match self.program_running() {
            Some(false) => return Leave::FreeSlotWhenAlone,
            Some(true) => {}
            None => return Leave::KeepSlotWhileRunning,
        }
        if self.stopping() || self.report.other_programs_streams.unwrap_or(0) > 0 || !self.plan.interactive {
            return Leave::KeepSlotWhileRunning;
        }
        let q = Question {
            title: "Almost done: please stop the program if you can".into(),
            text: "The controller has only a few places for programs that read signals. This one gives its place back while the robot stands still. If the program has to keep running, that's fine: the place comes back at the controller's next restart.".into(),
            go: "it has to keep running".into(),
        };
        match self.ask(q, PLACE_WAIT, |r| r.program_running() == Some(false)) {
            Answer::Settled => Leave::FreeSlotWhenAlone,
            _ => Leave::KeepSlotWhileRunning,
        }
    }

    fn cleanup(&mut self) -> (StepState, String) {
        let Some(s) = self.session.as_mut() else { return (StepState::Skipped, "nothing to clean up".into()) };
        let renewed = s.renewals();
        if self.net_fail.load(Ordering::Relaxed) >= GONE_AFTER {
            s.set_deadline(Duration::from_secs(8));
            if !matches!(s.get("/rw/system"), Ok(r) if r.status == 200) {
                let left = self.istream.mine().len() as u32 + self.istream.unknown_defines();
                self.feed = None;
                self.session = None;
                if left == 0 && !self.istream.connected() {
                    return (StepState::Done, "the controller stopped answering; nothing of this program's was left on it".into());
                }
                return (StepState::Failed, format!("the controller stopped answering, so nothing could be cleaned up: {left} stream(s) and one InfoStream client place of this program stay taken until the controller restarts"));
            }
            s.set_deadline(spy_core::rws2::session::REQUEST_DEADLINE);
        }
        let policy = self.leave_policy();
        self.delete_all_mine("cleanup");
        let mut s = self.session.take().expect("checked above");
        let leaving = self.istream.leave(&mut s, policy);
        if let Some(f) = self.feed.take() {
            self.report.feed_drops += f.dropped();
            let (_, stats) = f.finish();
            self.out.log(&format!("live feed: {stats:?}"));
        }
        if let Some(g) = self.subscription_group.take() {
            let _ = s.delete(&format!("/subscription/{g}"));
        }
        let logout = s.logout();
        self.report.connections_opened = s.conn().opened();
        self.report.busy_answers = s.busy_answers();
        let left = leaving.still_defined.len() as u32 + leaving.unknown_defines;
        let mut state = StepState::Done;
        let mut text = if left == 0 { "every stream removed".to_string() } else { format!("{left} stream(s) may still be defined until the controller restarts") };
        text += &format!("; {}", leaving.note);
        if left > 0 {
            state = StepState::Partial;
        }
        if let Err(e) = logout {
            text += &format!("; logout failed ({e})");
        }
        if renewed > 0 {
            state = StepState::Partial;
            text += &format!("; the controller started a new session {renewed} time(s) during the run, so streams set up before that could not be removed and stay until it restarts");
        }
        self.report.leaving = Some(leaving);
        (state, text)
    }

    fn summary(&self) -> Vec<String> {
        let mut l = vec![format!("OmniCore capture {VERSION}, {}", spy_core::util::local_stamp(SystemTime::now()).replace('_', " "))];
        if let Some(t) = &self.report.target {
            l.push(format!("Controller: {t}, RobotWare {}, \"{}\"", self.report.rw_version.as_deref().unwrap_or("?"), self.report.system_name.as_deref().unwrap_or("?")));
        }
        for (id, st, text) in self.report.steps.iter().filter(|s| s.0 != StepId::Package) {
            l.push(format!("{} - {}: {}", id.title(), st.word(), text));
        }
        let valid: usize = self.report.valid_numbers.values().sum();
        if self.report.tried_numbers > 0 {
            l.push(format!("Signal numbers that work: {valid} of {} tried.", self.report.tried_numbers));
        }
        if self.report.write_errors > 0 {
            l.push(format!("{} write(s) to the disk failed: is it full?", self.report.write_errors));
        }
        l
    }

    fn package(&mut self) -> (StepState, String) {
        self.out.text("signals-tried.tsv", &table(self.sweep_rows.values().cloned()));
        self.out.text("signals-axes-and-units.tsv", &table(self.extra_rows.clone()));
        self.out.text("signals-fast.tsv", &table(self.fast_rows.clone()));
        self.out.text("recording-summary.tsv", &table(self.motion_rows.clone()));
        self.out.text("streams.tsv", &self.stream_times);
        self.out.text("reference.tsv", self.reference.table());
        self.out.text("README.txt", README);
        self.out.flush();
        self.report.finished = spy_core::util::wall_iso(SystemTime::now());
        self.report.write_errors = self.out.write_errors();
        let lines = self.summary();
        self.out.text("summary.txt", &(lines.join("\n") + "\n\nWhat the files are: README.txt\n"));
        if let Ok(j) = serde_json::to_string_pretty(&self.report) {
            self.out.text("run.json", &j);
        }
        self.out.flush();
        let problem = self.report.steps.iter().find(|s| matches!(s.0, StepId::Reach | StepId::Login) && s.1 == StepState::Failed).map(|s| s.2.clone());
        let dir = self.out.dir().to_path_buf();
        let zip = dir.with_extension("zip");
        let (state, text, zip, zip_bytes) = match out::zip_folder(&dir, &zip) {
            Ok(bytes) => (StepState::Done, format!("{} ({:.1} MB)", zip.display(), bytes as f64 / 1e6), Some(zip), bytes),
            Err(e) => (StepState::Failed, format!("the zip could not be made ({e}); send the folder {} instead", dir.display()), None, 0),
        };
        let _ = self.tx.send(Event::Finished(Finish { folder: dir, zip, zip_bytes, lines, streamed: self.streamed, problem }));
        (state, text)
    }
}

pub const README: &str = "OmniCore capture for ABB Signal Spy\n\
\n\
summary.txt                  what happened, step by step\n\
run.json                     the same, for a program to read\n\
log.txt                      everything the window showed, with times\n\
exchanges.jsonl              every request to the controller and its answer (no password, no cookie values)\n\
controller/*.xml             the controller's own pages: version, options, robot type, drives, motor setup, serial numbers\n\
certificate.der              the controller's TLS certificate\n\
robapi-hello.txt             the older RobAPI port's answer, when it answered\n\
signals-tried.tsv            every signal number tried on the first robot's first axis, with what came back\n\
signals-axes-and-units.tsv   the working numbers on the other axes and robots\n\
signals-fast.tsv             a few signals asked for their fastest rate\n\
recording-summary.tsv        the signals recorded while the robot moved\n\
reference.tsv                joint angles, drive voltage and temperature read during the recording\n\
streams.tsv                  which stream number carried which signal, and when\n\
event-log-new.tsv            the controller's event-log entries made during the run\n\
frames-*.bin                 the live feed exactly as it arrived: records of [u64 PC time ms][u8 1=binary 2=text][u32 length][bytes]\n\
crash.txt                    only when a step crashed\n\
\n\
Not in here: passwords, robot programs, I/O, files from the controller.\n\
The folder this zip was made from also has yours-to-keep, a copy of the event log from before the run. It is not in the zip.\n\
Nothing on the controller was changed: the program only reads, sets up its own signal streams and removes them again.\n";

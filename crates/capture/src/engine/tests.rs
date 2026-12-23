use super::*;
use spy_core::fake_rws2::{Behaviour, FakeRws2, FakeSignal, Owner};
use spy_core::sample::ValueKind;
use spy_core::testdir::TestDir;
use std::sync::mpsc::channel;

fn plan_rows() -> Vec<Candidate> {
    sweep::parse_plan(sweep::PLAN).unwrap()
}

fn vc_like() -> Behaviour {
    let mut b = Behaviour::default();
    for c in plan_rows().iter().filter(|c| c.group == Group::A) {
        let kind = if TEXT_SIGNALS.contains(&c.number) { ValueKind::String } else if c.number % 7 == 0 { ValueKind::Int } else { ValueKind::Float };
        b.signals.insert(c.number, FakeSignal { kind, period_ms: if c.number == 9876 { 24 } else { 4 } });
    }
    b.unavailable = plan_rows().iter().filter(|c| c.group == Group::B).map(|c| c.number).collect();
    b
}

fn closed_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn plan_for(fake: &FakeRws2, dir: &TestDir) -> Plan {
    let mut p = Plan::new("127.0.0.1", Credentials::default_user(), dir.path().to_path_buf());
    p.port = Some(fake.port());
    p.scheme = Some(Scheme::Http);
    p.listen_ms = 120;
    p.set_ms = 500;
    p.sweep_limit = Some(48);
    p.record_seconds = 1;
    p.interactive = false;
    p.robapi_port = closed_port();
    p.pace = Duration::ZERO;
    p
}

struct Seen {
    events: Vec<Event>,
    finish: Finish,
}

impl Seen {
    fn last(&self, id: StepId) -> Option<(StepState, String)> {
        self.events.iter().rev().find_map(|e| match e {
            Event::Step(i, s, t) if *i == id && *s != StepState::Running => Some((*s, t.clone())),
            _ => None,
        })
    }
    fn state(&self, id: StepId) -> StepState {
        self.last(id).map(|l| l.0).unwrap_or(StepState::Waiting)
    }
    fn text(&self, id: StepId) -> String {
        self.last(id).map(|l| l.1).unwrap_or_default()
    }
    fn asked(&self) -> Vec<&str> {
        self.events.iter().filter_map(|e| if let Event::Ask(q) = e { Some(q.title.as_str()) } else { None }).collect()
    }
}

fn go_with(plan: Plan, ctl: Arc<Control>, mut on: impl FnMut(&Event, &Control)) -> Seen {
    let (tx, rx) = channel();
    let c2 = ctl.clone();
    let t = std::thread::spawn(move || run(plan, c2, tx));
    let mut events = Vec::new();
    for e in rx {
        on(&e, &ctl);
        events.push(e);
    }
    t.join().unwrap();
    let finish = events.iter().find_map(|e| if let Event::Finished(f) = e { Some(f.clone()) } else { None }).expect("a finish");
    Seen { events, finish }
}

fn go(plan: Plan) -> Seen {
    go_with(plan, Arc::new(Control::default()), |_, _| {})
}

fn zipped(seen: &Seen) -> Vec<(String, Vec<u8>)> {
    crate::out::tests::unzip(&std::fs::read(seen.finish.zip.as_ref().expect("a zip")).unwrap())
}

fn file<'a>(files: &'a [(String, Vec<u8>)], tail: &str) -> &'a str {
    let (_, b) = files.iter().find(|(n, _)| n.ends_with(tail)).unwrap_or_else(|| panic!("{tail} not in the zip"));
    std::str::from_utf8(b).unwrap()
}

fn common(fake: &FakeRws2) -> usize {
    fake.elog().iter().filter(|e| e.domain == 0).count()
}

fn defines_of(fake: &FakeRws2, number: u32) -> Vec<String> {
    fake.requests().into_iter().filter(|(_, p, b)| p == "/rw/_istream/moc" && b.starts_with(&format!("signal-number={number}&"))).map(|r| r.2).collect()
}

#[test]
fn a_whole_run_reads_everything_cleans_up_and_packs_one_file() {
    let fake = FakeRws2::start(Behaviour { moving_axes: vec![1, 2, 4], held_slots: 0, ..vc_like() }).unwrap();
    let dir = TestDir::new("capture-run");
    let mut p = plan_for(&fake, &dir);
    p.record_seconds = 3;
    let seen = go(p);
    for id in StepId::ALL {
        assert!(matches!(seen.state(id), StepState::Done | StepState::Partial), "{id:?}: {:?} {}", seen.state(id), seen.text(id));
    }
    if !seen.finish.streamed {
        let log = std::fs::read_to_string(seen.finish.folder.join("log.txt")).unwrap();
        let ex: Vec<String> = std::fs::read_to_string(seen.finish.folder.join("exchanges.jsonl")).unwrap().lines().filter(|l| l.contains("_istream") || l.contains("/subscription")).take(12).map(|l| l.chars().take(330).collect()).collect();
        panic!("frames {:?}; upgrades {:?}\n{}\n{}", std::fs::metadata(seen.finish.folder.join("frames-check.bin")).map(|m| m.len()), fake.upgrades(), log.lines().take(24).collect::<Vec<_>>().join("\n"), ex.join("\n"));
    }
    assert!(fake.streams().is_empty(), "every stream removed");
    assert!(fake.peak_streams() <= MAX_TOGETHER, "peak {}", fake.peak_streams());
    assert_eq!(fake.live_sessions(), 0, "logged out");
    assert!(!fake.requests().iter().any(|(_, p, _)| p.contains("undefineall")));
    assert_eq!(fake.slots(), [], "alone, so the place was given back");
    let files = zipped(&seen);
    let tried = file(&files, "signals-tried.tsv");
    assert!(tried.lines().count() > 40, "{}", tried.lines().count());
    assert!(tried.lines().any(|l| l.starts_with("6466\tROB_1\t1\tA") && l.contains("\tvalid\t")), "{}", &tried[..tried.len().min(600)]);
    let axes = file(&files, "signals-axes-and-units.tsv");
    assert!(axes.lines().any(|l| l.contains("\tROB_2\t")) && axes.lines().any(|l| l.contains("\tROB_1\t2\t")));
    let select: BTreeMap<u32, Candidate> = plan_rows().into_iter().map(|c| (c.number, c)).collect();
    assert!(axes.lines().skip(1).filter(|l| l.contains("\tROB_1\t")).all(|l| select[&l.split('\t').next().unwrap().parse::<u32>().unwrap()].per_axis()), "per-robot numbers are never read per axis");
    assert!(file(&files, "controller/system.xml").contains("7.21.2+383"));
    assert!(file(&files, "controller/moc-MOTOR.xml").contains("i_max"));
    assert!(file(&files, "controller/device-DRIVELINK1_POWER_UNIT_INFO.xml").contains("371"));
    assert!(file(&files, "summary.txt").contains("RobotWare 7.21.2+383"));
    let exchanges = file(&files, "exchanges.jsonl");
    assert!(!exchanges.contains("robotics") && !exchanges.contains("cm9ib3RpY3M"));
    assert!(files.iter().any(|(n, b)| n.ends_with("frames-sweep.bin") && b.len() > 1000));
    assert!(!fake.requests().iter().any(|(_, p, _)| p.contains("LAN_PORT1")), "network pages are left alone");
    let folder = seen.finish.folder.to_string_lossy().into_owned();
    for (n, b) in &files {
        assert!(!String::from_utf8_lossy(b).contains(&folder), "{n} names a folder of this PC");
    }
}

#[test]
fn the_recording_brings_true_joint_angles_and_drive_voltage_and_says_which_axes_moved() {
    let fake = FakeRws2::start(Behaviour { moving_axes: vec![1, 2, 4], ..vc_like() }).unwrap();
    let dir = TestDir::new("capture-motion");
    let mut p = plan_for(&fake, &dir);
    p.record_seconds = 4;
    let seen = go(p);
    assert_eq!(seen.state(StepId::Motion), StepState::Done, "{}", seen.text(StepId::Motion));
    assert!(seen.text(StepId::Motion).contains("axis 3, 5, 6 did not move"), "{}", seen.text(StepId::Motion));
    assert!(seen.events.iter().any(|e| matches!(e, Event::Recording { moved, .. } if *moved == [true, true, false, true, false, false])));
    let files = zipped(&seen);
    let reference = file(&files, "reference.tsv");
    assert!(reference.lines().filter(|l| l.contains("\trax_1\t")).count() > 10, "{reference}");
    assert!(reference.lines().any(|l| l.contains("DC_LEVEL\t371")));
    let rec = file(&files, "recording-summary.tsv");
    let sets: BTreeSet<&str> = rec.lines().skip(1).map(|l| l.split('\t').nth(10).unwrap()).collect();
    assert!(sets.len() >= 3, "{sets:?}");
    let decoded = {
        let times = crate::decode::StreamTimes::read(file(&files, "streams.tsv"));
        crate::decode::decode_frames(&files.iter().find(|(n, _)| n.ends_with("frames-motion-02.bin")).unwrap().1, &times).unwrap()
    };
    assert!(decoded.rows > 100 && decoded.defects == 0, "{} {}", decoded.rows, decoded.defects);
    assert!(decoded.csv.lines().skip(1).all(|l| !l.contains(",,,")), "every sample knows its signal: {:?}", decoded.csv.lines().find(|l| l.contains(",,,")));
}

#[test]
fn signals_that_only_fit_24_at_a_time_are_all_found_and_never_crowded() {
    let numbers: Vec<u32> = plan_rows().iter().filter(|c| c.group == Group::A && c.number != 9876).map(|c| c.number).collect();
    let fake = FakeRws2::start(Behaviour { limited: vec![(numbers, 24)], held_streams: 12, text_places: 3, ..vc_like() }).unwrap();
    let dir = TestDir::new("capture-crowd");
    let mut p = plan_for(&fake, &dir);
    p.sweep_limit = Some(200);
    p.listen_ms = 40;
    let seen = go(p);
    assert!(seen.text(StepId::Sweep).starts_with("200 valid"), "{}", seen.text(StepId::Sweep));
    assert_eq!(fake.elog(), [], "not one refusal, not one internal error");
    assert_eq!(fake.peak_streams(), 24);
}

#[test]
fn a_wrong_password_is_tried_once_and_still_leaves_a_file_to_send() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let dir = TestDir::new("capture-login");
    let mut p = plan_for(&fake, &dir);
    p.creds.password = "wrong".into();
    let seen = go(p);
    assert_eq!(seen.state(StepId::Login), StepState::Failed);
    assert!(seen.text(StepId::Login).contains("user name or password"));
    assert_eq!(fake.refused_logins(), 1, "one try only, so no account gets locked");
    assert_eq!(seen.state(StepId::Sweep), StepState::Skipped);
    assert_eq!(seen.state(StepId::Package), StepState::Done);
    assert!(file(&zipped(&seen), "summary.txt").contains("log in - failed"));
    assert!(!seen.finish.streamed);
}

#[test]
fn an_older_controller_is_named_and_never_sent_the_password_unasked() {
    let fake = FakeRws2::start(Behaviour { digest_login: true, ..Behaviour::default() }).unwrap();
    let dir = TestDir::new("capture-irc5");
    let mut p = plan_for(&fake, &dir);
    p.scheme = None;
    let seen = go(p);
    assert!(seen.text(StepId::Login).contains("older controller (IRC5)"), "{}", seen.text(StepId::Login));
    assert_eq!(fake.logins_seen(), 0);
}

#[test]
fn a_plain_port_that_wants_the_new_login_gets_it() {
    let fake = FakeRws2::start(vc_like()).unwrap();
    let dir = TestDir::new("capture-plain");
    let mut p = plan_for(&fake, &dir);
    p.scheme = None;
    p.sweep_limit = Some(10);
    p.record_seconds = 0;
    let seen = go(p);
    assert_eq!(seen.state(StepId::Login), StepState::Done, "{}", seen.text(StepId::Login));
    assert!(seen.finish.streamed);
}

#[test]
fn an_address_nobody_answers_at_is_said_quickly() {
    let dir = TestDir::new("capture-nobody");
    let mut p = Plan::new("127.0.0.1", Credentials::default_user(), dir.path().to_path_buf());
    p.port = Some(closed_port());
    p.robapi_port = closed_port();
    let t0 = Instant::now();
    let seen = go(p);
    assert_eq!(seen.state(StepId::Reach), StepState::Failed);
    assert!(seen.text(StepId::Reach).contains("Firewall Manager") && seen.text(StepId::Reach).contains("192.168.125.1"));
    assert!(t0.elapsed() < Duration::from_secs(20), "{:?}", t0.elapsed());
    assert!(seen.finish.zip.is_some());
}

#[test]
fn a_controller_without_infostream_is_said_plainly() {
    let fake = FakeRws2::start(Behaviour { no_infostream: true, ..Behaviour::default() }).unwrap();
    let dir = TestDir::new("capture-old");
    let seen = go(plan_for(&fake, &dir));
    assert!(seen.text(StepId::Stream).contains("does not offer its signals"), "{}", seen.text(StepId::Stream));
    assert_eq!(seen.state(StepId::Motion), StepState::Skipped);
    assert!(seen.finish.zip.is_some());
}

#[test]
fn the_event_log_budget_is_never_overspent() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let dir = TestDir::new("capture-budget");
    let mut p = plan_for(&fake, &dir);
    p.budget = 5;
    p.sweep_limit = Some(400);
    p.record_seconds = 0;
    let seen = go(p);
    assert_eq!(common(&fake), 4, "four refusals in the sweep, one entry each in the common log, one kept back");
    assert!(seen.text(StepId::Sweep).contains("4 of the 5 event-log entries"), "{}", seen.text(StepId::Sweep));
    let files = zipped(&seen);
    assert!(file(&files, "signals-tried.tsv").lines().filter(|l| l.contains("not tried") && l.contains("budget was used up")).count() > 100);
    assert!(fake.streams().is_empty());
}

#[test]
fn numbers_already_proven_are_still_read_when_the_sweep_has_spent_its_budget() {
    let mut b = vc_like();
    let dropped: Vec<u32> = plan_rows().iter().filter(|c| c.group == Group::A).skip(60).take(30).map(|c| c.number).collect();
    b.signals.retain(|n, _| !dropped.contains(n));
    let fake = FakeRws2::start(b).unwrap();
    let dir = TestDir::new("capture-reserve");
    let mut p = plan_for(&fake, &dir);
    p.budget = 30;
    p.sweep_limit = Some(120);
    let seen = go(p);
    assert!(seen.text(StepId::Sweep).contains("23 of the 30"), "{}", seen.text(StepId::Sweep));
    assert!(seen.text(StepId::Axes).contains("readings on axes 2-6") && !seen.text(StepId::Axes).starts_with("0 readings"), "{}", seen.text(StepId::Axes));
    assert_eq!(seen.state(StepId::Motion), StepState::Done, "{}", seen.text(StepId::Motion));
    assert!(common(&fake) <= 30);
    assert!(fake.streams().is_empty());
}

#[test]
fn stop_pressed_mid_run_still_cleans_up_and_packs() {
    let fake = FakeRws2::start(vc_like()).unwrap();
    let dir = TestDir::new("capture-stop");
    let mut p = plan_for(&fake, &dir);
    p.sweep_limit = Some(2000);
    p.listen_ms = 600;
    let mut stopped = None;
    let seen = go_with(p, Arc::new(Control::default()), |e, ctl| {
        if matches!(e, Event::Progress(p) if p.starts_with("sweep: 40 ")) {
            ctl.stop.store(true, Ordering::Relaxed);
            stopped = Some(Instant::now());
        }
    });
    assert!(stopped.unwrap().elapsed() < Duration::from_secs(10));
    assert_eq!(seen.state(StepId::Motion), StepState::Skipped);
    assert_eq!(seen.state(StepId::Cleanup), StepState::Done, "{}", seen.text(StepId::Cleanup));
    assert!(fake.streams().is_empty());
    assert_eq!(fake.live_sessions(), 0);
    assert!(seen.finish.zip.is_some());
}

#[test]
fn a_controller_that_vanishes_mid_sweep_ends_the_run_in_time() {
    let mut fake = FakeRws2::start(vc_like()).unwrap();
    let dir = TestDir::new("capture-vanish");
    let mut p = plan_for(&fake, &dir);
    p.sweep_limit = Some(2000);
    p.listen_ms = 400;
    let ctl = Arc::new(Control::default());
    let watchdog = ctl.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        watchdog.stop.store(true, Ordering::Relaxed);
    });
    let t0 = Instant::now();
    let seen = go_with(p, ctl, |e, _| {
        if matches!(e, Event::Progress(p) if p.starts_with("sweep: 40 ")) {
            fake.stop();
        }
    });
    assert!(t0.elapsed() < Duration::from_secs(45), "{:?}", t0.elapsed());
    assert!(seen.text(StepId::Sweep).contains("not tried"), "{}", seen.text(StepId::Sweep));
    assert_eq!(seen.state(StepId::Cleanup), StepState::Failed);
    assert!(seen.text(StepId::Cleanup).contains("until the controller restarts"), "{}", seen.text(StepId::Cleanup));
    assert!(seen.finish.zip.is_some());
}

#[test]
fn a_session_that_expires_while_waiting_for_motion_is_said_at_the_end() {
    let fake = FakeRws2::start(vc_like()).unwrap();
    let dir = TestDir::new("capture-expire");
    let mut p = plan_for(&fake, &dir);
    p.interactive = true;
    let seen = go_with(p, Arc::new(Control::default()), |e, ctl| {
        if matches!(e, Event::MotionReady { .. }) {
            fake.expire_sessions();
            ctl.motion_start.store(true, Ordering::Relaxed);
        }
    });
    assert_eq!(seen.state(StepId::Cleanup), StepState::Partial, "{}", seen.text(StepId::Cleanup));
    assert!(seen.text(StepId::Cleanup).contains("started a new session"), "{}", seen.text(StepId::Cleanup));
    assert_eq!(seen.state(StepId::Motion), StepState::Failed, "{}", seen.text(StepId::Motion));
    assert!(fake.streams().is_empty(), "nothing was set up while waiting, so nothing leaked");
}

#[test]
fn a_number_on_axis_one_only_costs_one_refusal_and_the_recording_still_runs() {
    let fake = FakeRws2::start(Behaviour { axis_one_only: vec![6466, 1718], ..vc_like() }).unwrap();
    let dir = TestDir::new("capture-axis1");
    let seen = go(plan_for(&fake, &dir));
    assert!(seen.text(StepId::Axes).contains("2 number(s) refused past axis 1"), "{}", seen.text(StepId::Axes));
    for n in [6466, 1718] {
        let native: Vec<String> = defines_of(&fake, n).into_iter().filter(|b| b.contains("ROB_1") && b.contains("sample-rate=8&") && !b.contains("axis-number=0&")).collect();
        assert_eq!(native.len(), 1, "{n} tried on axis 2 once, never on 3-6: {native:?}");
    }
    assert_eq!(seen.state(StepId::Motion), StepState::Done, "{}", seen.text(StepId::Motion));
    let files = zipped(&seen);
    let rec = file(&files, "recording-summary.tsv");
    assert!(rec.lines().any(|l| l.starts_with("6466\tROB_1\t1\t")), "recorded on the axis it has");
    assert!(!rec.lines().any(|l| l.starts_with("6466\tROB_1\t2\t")), "never on an axis it lacks");
}

#[test]
fn signals_that_refuse_each_other_never_overspend_the_budget() {
    let first: Vec<u32> = plan_rows().iter().filter(|c| c.group == Group::A && c.per_axis()).take(30).map(|c| c.number).collect();
    let fake = FakeRws2::start(Behaviour { limited: vec![(first, 5)], ..vc_like() }).unwrap();
    let dir = TestDir::new("capture-overspend");
    let mut p = plan_for(&fake, &dir);
    p.sweep_limit = Some(80);
    p.budget = 8;
    let seen = go(p);
    let spent = fake.elog().iter().filter(|e| e.domain == 0).count();
    assert!(spent <= 8, "{spent} entries against a budget of 8");
    assert!(fake.streams().is_empty());
    assert!(seen.finish.zip.is_some());
}

#[test]
fn the_recording_keeps_its_share_when_the_axes_would_spend_the_rest() {
    let mut b = vc_like();
    b.axis_one_only = plan_rows().iter().filter(|c| c.group == Group::A && c.per_axis()).map(|c| c.number).collect();
    let fake = FakeRws2::start(b).unwrap();
    let dir = TestDir::new("capture-share");
    let mut p = plan_for(&fake, &dir);
    p.budget = 40;
    p.sweep_limit = Some(150);
    let seen = go(p);
    assert!(seen.text(StepId::Axes).contains("refused past axis 1"), "{}", seen.text(StepId::Axes));
    assert_eq!(seen.state(StepId::Motion), StepState::Done, "{}", seen.text(StepId::Motion));
    assert!(common(&fake) <= 36, "{} entries, and 4 kept for the recording", common(&fake));
}

#[test]
fn known_per_axis_numbers_are_read_on_every_axis_before_unknown_ones_spend_the_budget() {
    let mut b = vc_like();
    b.axis_one_only = plan_rows().iter().filter(|c| c.group == Group::A && c.select == "unknown").map(|c| c.number).collect();
    let fake = FakeRws2::start(b).unwrap();
    let dir = TestDir::new("capture-known-first");
    let mut p = plan_for(&fake, &dir);
    p.budget = 24;
    p.sweep_limit = Some(330);
    p.listen_ms = 40;
    p.record_seconds = 0;
    let seen = go(p);
    let files = zipped(&seen);
    let axes = file(&files, "signals-axes-and-units.tsv");
    assert!(axes.lines().any(|l| l.starts_with("6466\tROB_1\t6\t") && l.contains("\tvalid\t")), "{}", seen.text(StepId::Axes));
}

#[test]
fn a_live_feed_the_controller_drops_is_opened_again() {
    let mut b = vc_like();
    b.faults.ws_close_after_frames = Some(30);
    let fake = FakeRws2::start(b).unwrap();
    let dir = TestDir::new("capture-feed");
    let seen = go(plan_for(&fake, &dir));
    assert!(matches!(seen.state(StepId::Sweep), StepState::Done | StepState::Partial));
    assert!(fake.upgrades().len() >= 3, "{:?}", fake.upgrades());
    let files = zipped(&seen);
    assert!(file(&files, "signals-tried.tsv").lines().filter(|l| l.contains("\tvalid\t") && l.contains("\tfloat\t")).count() > 20);
    assert!(fake.streams().is_empty());
}

#[test]
fn full_client_places_skip_the_signal_steps_and_say_why() {
    let fake = FakeRws2::start(Behaviour { slots: 1, held_slots: 1, ..Behaviour::default() }).unwrap();
    let dir = TestDir::new("capture-slots");
    let seen = go(plan_for(&fake, &dir));
    assert_eq!(seen.state(StepId::Stream), StepState::Failed);
    assert!(seen.text(StepId::Stream).contains("client place is taken") && seen.text(StepId::Stream).contains("Restarting the controller"), "{}", seen.text(StepId::Stream));
    assert_eq!(seen.state(StepId::Sweep), StepState::Skipped);
    assert!(fake.elog().is_empty());
}

#[test]
fn another_programs_streams_are_left_alone_and_its_place_kept() {
    let fake = FakeRws2::start(Behaviour { held_streams: 12, ..vc_like() }).unwrap();
    let dir = TestDir::new("capture-others");
    let seen = go(plan_for(&fake, &dir));
    assert!(seen.text(StepId::Stream).contains("holds 12 stream(s)"), "{}", seen.text(StepId::Stream));
    assert!(seen.text(StepId::Cleanup).contains("hold 12 stream(s)"), "{}", seen.text(StepId::Cleanup));
    let left = fake.streams();
    assert!(left.len() == 12 && left.values().all(|s| s.owner == Owner::Held));
    assert!(!fake.requests().iter().any(|(_, p, _)| p.contains("streamdisconnect")));
}

#[test]
fn a_running_program_is_waited_for_before_any_unknown_number_is_tried() {
    let fake = FakeRws2::start(Behaviour { program_running: true, ..vc_like() }).unwrap();
    let dir = TestDir::new("capture-running");
    let mut p = plan_for(&fake, &dir);
    p.interactive = true;
    p.record_seconds = 0;
    let mut tried_while_running = 0;
    let seen = go_with(p, Arc::new(Control::default()), |e, _| {
        if matches!(e, Event::Ask(q) if q.title.contains("program is running")) {
            std::thread::sleep(Duration::from_millis(700));
            tried_while_running = fake.requests().iter().filter(|(_, p, _)| p == "/rw/_istream/moc").count();
            fake.with(|b| b.program_running = false);
        }
    });
    assert_eq!(seen.asked(), ["A program is running on the controller"]);
    assert_eq!(tried_while_running, 1, "only the one signal of the stream check");
    assert_eq!(seen.state(StepId::Sweep), StepState::Done, "{}", seen.text(StepId::Sweep));
    assert_eq!(seen.state(StepId::Cleanup), StepState::Done);
}

#[test]
fn a_program_that_keeps_running_stops_the_sweep_unless_the_user_says_go_on() {
    let fake = FakeRws2::start(Behaviour { program_running: true, ..vc_like() }).unwrap();
    let dir = TestDir::new("capture-keeps-running");
    let mut p = plan_for(&fake, &dir);
    p.interactive = true;
    p.record_seconds = 0;
    p.ask_wait = Duration::from_millis(400);
    let seen = go_with(p.clone(), Arc::new(Control::default()), |e, ctl| {
        if matches!(e, Event::Ask(q) if q.title.contains("Almost done")) {
            ctl.go_on.store(true, Ordering::Relaxed);
        }
    });
    assert_eq!((seen.state(StepId::Sweep), seen.text(StepId::Sweep).as_str()), (StepState::Skipped, "a program kept running"));
    assert!(seen.text(StepId::Cleanup).contains("a program is running"), "{}", seen.text(StepId::Cleanup));
    assert_eq!(seen.asked().len(), 2);
    assert!(!fake.requests().iter().any(|(_, p, _)| p.contains("streamdisconnect")));
    assert!(fake.streams().is_empty());

    fake.restart();
    let seen = go_with(p, Arc::new(Control::default()), |e, ctl| {
        if matches!(e, Event::Ask(_)) {
            ctl.go_on.store(true, Ordering::Relaxed);
        }
    });
    assert_eq!(seen.state(StepId::Sweep), StepState::Done, "{}", seen.text(StepId::Sweep));
}

#[test]
fn an_error_the_controller_logs_meanwhile_stops_the_run_unless_someone_says_go_on() {
    let fake = FakeRws2::start(vc_like()).unwrap();
    let dir = TestDir::new("capture-error");
    let mut p = plan_for(&fake, &dir);
    p.interactive = true;
    p.sweep_limit = Some(300);
    p.record_seconds = 0;
    p.ask_wait = Duration::from_millis(500);
    let seen = go_with(p.clone(), Arc::new(Control::default()), |e, _| {
        if matches!(e, Event::Progress(p) if p.starts_with("sweep: 40 ")) {
            fake.log_event(0, 39_520, 3, "Drive unit error", "x");
        }
    });
    assert_eq!(seen.asked(), ["The controller logged an error"]);
    assert_eq!(seen.state(StepId::Sweep), StepState::Partial);
    assert!(seen.text(StepId::Axes).contains("nobody said to go on"), "{}", seen.text(StepId::Axes));
    assert!(fake.streams().is_empty());
    assert!(file(&zipped(&seen), "run.json").contains("Drive unit error"));

    fake.restart();
    let mut logged = 0;
    let seen = go_with(p, Arc::new(Control::default()), |e, ctl| {
        if matches!(e, Event::Progress(p) if p.starts_with("sweep: ")) && logged < 3 {
            logged += 1;
            fake.log_event(0, 39_520, 3, "Drive unit error", "x");
        }
        if matches!(e, Event::Ask(_)) {
            ctl.go_on.store(true, Ordering::Relaxed);
        }
    });
    assert_eq!(seen.asked().len(), 1, "the same error is asked about once");
    assert_eq!(seen.state(StepId::Sweep), StepState::Done, "{}", seen.text(StepId::Sweep));
}

#[test]
fn a_crowding_error_makes_the_batches_smaller_without_asking() {
    let numbers: Vec<u32> = plan_rows().iter().filter(|c| c.group == Group::A).take(24).map(|c| c.number).collect();
    let fake = FakeRws2::start(Behaviour { limited: vec![(numbers, 10)], ..vc_like() }).unwrap();
    let dir = TestDir::new("capture-smaller");
    let mut p = plan_for(&fake, &dir);
    p.interactive = true;
    p.record_seconds = 0;
    let seen = go(p);
    assert!(seen.asked().is_empty(), "{:?}", seen.asked());
    assert!(seen.events.iter().any(|e| matches!(e, Event::Line(l) if l.starts_with("fewer signals at once from here: 12"))));
    assert_eq!(seen.state(StepId::Cleanup), StepState::Done);
}

#[test]
fn a_controller_too_busy_to_answer_costs_no_signal_and_one_that_stays_busy_ends_the_run() {
    let mut b = vc_like();
    b.faults.busy_every = Some(60);
    let fake = FakeRws2::start(b).unwrap();
    let dir = TestDir::new("capture-busy");
    let mut p = plan_for(&fake, &dir);
    p.sweep_limit = Some(24);
    p.record_seconds = 0;
    let seen = go(p.clone());
    assert!(seen.text(StepId::Sweep).starts_with("24 valid (A 24), 0 of them silent, 0 refused"), "{}", seen.text(StepId::Sweep));

    fake.with(|b| {
        b.faults.busy_every = None;
        b.faults.busy_always_after = Some(0);
    });
    let t0 = Instant::now();
    let seen = go(p);
    assert!(t0.elapsed() < Duration::from_secs(60), "{:?}", t0.elapsed());
    assert_eq!(seen.state(StepId::Reach), StepState::Failed);
    assert!(seen.finish.zip.is_some());
}

#[test]
fn a_login_the_controller_stops_taking_mid_run_is_not_hammered() {
    let mut b = vc_like();
    b.faults.refuse_login_after = Some(150);
    let fake = FakeRws2::start(b).unwrap();
    let dir = TestDir::new("capture-locked");
    let mut p = plan_for(&fake, &dir);
    p.sweep_limit = Some(300);
    let seen = go(p);
    assert!(fake.refused_logins() <= 3, "{} refused logins", fake.refused_logins());
    assert!(seen.events.iter().any(|e| matches!(e, Event::Step(_, _, t) if t.contains("refused the user name or password"))));
    assert!(seen.finish.zip.is_some());
}

#[test]
fn the_users_event_log_is_copied_first_and_stays_out_of_the_zip() {
    let fake = FakeRws2::start(vc_like()).unwrap();
    for i in 0..120 {
        fake.log_event(0, 10_002, 1, &format!("Program pointer reset {i}"), "secret-program-name");
    }
    fake.log_event(5, 50_024, 2, "Corner path failure", "secret-program-name");
    let dir = TestDir::new("capture-logcopy");
    let seen = go(plan_for(&fake, &dir));
    let copy = std::fs::read_to_string(seen.finish.folder.join(out::KEPT).join(events::KEPT_COPY)).unwrap();
    assert_eq!(copy.lines().count(), 122, "every entry of both logs, and the heading");
    assert!(copy.contains("Program pointer reset 0") && copy.contains("Corner path failure"));
    for (n, b) in zipped(&seen) {
        assert!(!String::from_utf8_lossy(&b).contains("secret-program-name"), "{n}");
    }
}

#[test]
fn a_step_that_crashes_leaves_no_stream_behind_and_the_run_goes_on() {
    let fake = FakeRws2::start(vc_like()).unwrap();
    let dir = TestDir::new("capture-crash");
    let mut p = plan_for(&fake, &dir);
    p.crash_in = Some("axis2");
    let mut after_crash = None;
    let seen = go_with(p, Arc::new(Control::default()), |e, _| {
        if matches!(e, Event::Step(StepId::Axes, StepState::Failed, _)) {
            after_crash = Some(fake.streams().values().filter(|s| s.axis == 1 && s.sample_rate == 8).count());
        }
    });
    assert!(seen.text(StepId::Axes).contains("a crash on purpose"), "{}", seen.text(StepId::Axes));
    assert_eq!(after_crash, Some(0));
    assert_eq!(seen.state(StepId::Motion), StepState::Done, "{}", seen.text(StepId::Motion));
    assert!(fake.streams().is_empty());
}

#[test]
fn a_step_whose_time_is_up_says_so_and_the_rest_goes_on() {
    let fake = FakeRws2::start(vc_like()).unwrap();
    let dir = TestDir::new("capture-time");
    let mut p = plan_for(&fake, &dir);
    p.axes_time = Duration::ZERO;
    p.units_time = Duration::ZERO;
    let seen = go(p);
    assert_eq!(seen.state(StepId::Axes), StepState::Partial);
    assert!(file(&zipped(&seen), "signals-axes-and-units.tsv").contains("the time for this step was up"));
    assert_eq!(seen.state(StepId::Motion), StepState::Done, "{}", seen.text(StepId::Motion));
}

#[test]
fn a_track_with_one_axis_beside_the_robot_is_read_without_a_refusal() {
    let fake = FakeRws2::start(Behaviour { units: vec![("ROB_1".into(), 6), ("TRACK_1".into(), 1)], ..vc_like() }).unwrap();
    let dir = TestDir::new("capture-track");
    let seen = go(plan_for(&fake, &dir));
    assert_eq!(seen.state(StepId::Units), StepState::Done, "{}", seen.text(StepId::Units));
    assert_eq!(fake.elog(), []);
}

#[test]
fn a_line_that_loses_answers_leaves_no_stream_behind() {
    let mut b = vc_like();
    b.faults.swallow_define_answer_every = Some(31);
    let fake = FakeRws2::start(b).unwrap();
    let dir = TestDir::new("capture-lossy");
    let mut p = plan_for(&fake, &dir);
    p.sweep_limit = Some(100);
    let seen = go(p);
    assert!(fake.streams().len() <= 1, "{} left: {}", fake.streams().len(), seen.text(StepId::Cleanup));
    assert!(fake.peak_streams() < 30, "{}", fake.peak_streams());
    if !fake.streams().is_empty() {
        assert!(seen.text(StepId::Cleanup).contains("may still be defined"), "{}", seen.text(StepId::Cleanup));
    }
}

#[test]
fn a_feed_that_dies_without_a_word_costs_no_samples_in_the_sweep_or_the_recording() {
    let mut b = vc_like();
    b.faults.ws_dead_after_frames = Some(60);
    let fake = FakeRws2::start(b).unwrap();
    let dir = TestDir::new("capture-dead-feed");
    let mut p = plan_for(&fake, &dir);
    p.record_seconds = 8;
    p.set_ms = 8000;
    let seen = go(p);
    assert!(seen.text(StepId::Sweep).starts_with("48 valid (A 48), 0 of them silent"), "{}", seen.text(StepId::Sweep));
    let files = zipped(&seen);
    let silent: Vec<&str> = file(&files, "recording-summary.tsv").lines().skip(1).filter(|l| l.split('\t').nth(12) == Some("0")).collect();
    assert!(silent.is_empty(), "{:?}; {}", silent.first(), seen.text(StepId::Motion));
    assert!(fake.upgrades().len() >= 4, "{:?}", fake.upgrades());
    assert!(seen.events.iter().any(|e| matches!(e, Event::Line(l) if l.contains("nothing arrives; opening the live feed again"))));
}

fn go_until_motion(mut p: Plan, change: impl Fn()) -> Seen {
    p.interactive = true;
    p.record_seconds = 4;
    go_with(p, Arc::new(Control::default()), move |e, ctl| {
        if matches!(e, Event::MotionReady { .. }) {
            change();
            ctl.motion_start.store(true, Ordering::Relaxed);
        }
    })
}

#[test]
fn a_signal_refused_in_the_recording_is_not_tried_again_on_its_other_axes() {
    let fake = FakeRws2::start(vc_like()).unwrap();
    let dir = TestDir::new("capture-refused-later");
    let before = AtomicU32::new(0);
    let seen = go_until_motion(plan_for(&fake, &dir), || {
        before.store(defines_of(&fake, 6466).len() as u32, Ordering::Relaxed);
        fake.with(|b| b.unavailable.push(6466));
    });
    assert_eq!(defines_of(&fake, 6466).len() as u32 - before.load(Ordering::Relaxed), 1, "{}", seen.text(StepId::Motion));
    assert_eq!(seen.state(StepId::Motion), StepState::Done, "{}", seen.text(StepId::Motion));
    assert!(seen.text(StepId::Motion).contains("1 signal(s) refused"), "{}", seen.text(StepId::Motion));
}

#[test]
fn a_recording_full_of_refusals_stops_at_the_budget() {
    let fake = FakeRws2::start(vc_like()).unwrap();
    let dir = TestDir::new("capture-late-budget");
    let mut p = plan_for(&fake, &dir);
    p.budget = 6;
    let seen = go_until_motion(p, || {
        let all: Vec<u32> = plan_rows().iter().filter(|c| c.group == Group::A && !matches!(c.number, 4000 | 4001)).map(|c| c.number).collect();
        fake.with(|b| b.unavailable = all);
    });
    assert!(common(&fake) <= 6, "{} entries against a budget of 6; {}", common(&fake), seen.text(StepId::Motion));
    assert!(fake.streams().is_empty());
}

#[test]
#[ignore]
fn a_full_run_on_a_controller_that_has_every_signal() {
    let mut b = Behaviour { moving_axes: vec![1, 2, 3, 4, 5, 6], held_slots: 0, unavailable: Vec::new(), ..vc_like() };
    for c in plan_rows() {
        b.signals.entry(c.number).or_insert(FakeSignal { kind: ValueKind::Float, period_ms: 4 });
    }
    b.faults.answer_delay_ms = 12;
    let fake = FakeRws2::start(b).unwrap();
    let dir = TestDir::new("capture-soak");
    let mut p = Plan::new("127.0.0.1", Credentials::default_user(), dir.path().to_path_buf());
    p.port = Some(fake.port());
    p.scheme = Some(Scheme::Http);
    p.interactive = false;
    p.robapi_port = closed_port();
    let (t0, mut at) = (Instant::now(), Instant::now());
    let seen = go_with(p, Arc::new(Control::default()), |e, _| {
        if let Event::Step(id, st, text) = e
            && !matches!(st, StepState::Waiting | StepState::Running)
        {
            println!("{:6.0} s  {} [{}] {text}", at.elapsed().as_secs_f64(), id.title(), st.word());
            at = Instant::now();
        }
    });
    let size = std::fs::metadata(seen.finish.zip.as_ref().unwrap()).unwrap().len();
    println!("{:.0} s in all, zip {:.1} MB, peak {} streams, {} connections, {} requests", t0.elapsed().as_secs_f64(), size as f64 / 1e6, fake.peak_streams(), fake.connections(), fake.requests().len());
    assert!(t0.elapsed() < Duration::from_secs(30 * 60));
    assert!(fake.peak_streams() <= MAX_TOGETHER && fake.streams().is_empty() && fake.slots().is_empty());
    assert_eq!(fake.elog(), []);
    assert!(seen.text(StepId::Motion).contains("every axis moved"), "{}", seen.text(StepId::Motion));
    let files = zipped(&seen);
    let silent = file(&files, "signals-tried.tsv").lines().skip(1).filter(|l| l.contains("\tvalid\t") && l.split('\t').nth(12) == Some("0")).count();
    assert_eq!(silent, 0, "every valid signal brought samples");
}

#[test]
fn a_controller_in_system_failure_is_left_alone_and_said_plainly() {
    let fake = FakeRws2::start(Behaviour { system_failure: true, ..vc_like() }).unwrap();
    let dir = TestDir::new("capture-sysfail");
    let seen = go(plan_for(&fake, &dir));
    assert!(seen.text(StepId::Login).contains("system failure"), "{}", seen.text(StepId::Login));
    assert!(seen.finish.problem.as_deref().is_some_and(|p| p.contains("Restart it")));
    assert!(!fake.requests().iter().any(|(_, p, _)| p.contains("_istream")), "not one signal asked for");
    assert_eq!(fake.live_sessions(), 0);
}

#[test]
fn a_controller_that_goes_into_system_failure_meanwhile_ends_the_run_at_once() {
    let fake = FakeRws2::start(vc_like()).unwrap();
    let dir = TestDir::new("capture-sysfail-later");
    let mut p = plan_for(&fake, &dir);
    p.interactive = true;
    p.sweep_limit = Some(300);
    p.record_seconds = 0;
    let seen = go_with(p, Arc::new(Control::default()), |e, _| {
        if matches!(e, Event::Progress(p) if p.starts_with("sweep: 40 ")) {
            fake.log_event(0, 10_014, 1, "System failure state", "");
        }
    });
    assert!(seen.asked().is_empty(), "nothing to ask about: {:?}", seen.asked());
    assert_eq!(seen.state(StepId::Sweep), StepState::Partial, "{}", seen.text(StepId::Sweep));
    assert!(seen.text(StepId::Axes).contains("went into system failure"), "{}", seen.text(StepId::Axes));
    assert_eq!(seen.state(StepId::Motion), StepState::Skipped);
    assert!(fake.streams().is_empty() && seen.finish.zip.is_some());
}

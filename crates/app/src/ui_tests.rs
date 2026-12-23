use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

use spy_core::discovery::VcFinder;
use spy_core::fake::{Behaviour, FakeController, SignalDef, SignalSource};
use spy_core::session::{AskPolicy, Options, Phase};
use spy_core::testdir::TestDir;

use crate::app::SpyApp;
use crate::view;

fn temp_dir(tag: &str) -> TestDir {
    TestDir::new(&format!("ui-{tag}"))
}

fn harness(dir: &Path, ask: AskPolicy) -> Harness<'static, SpyApp> {
    harness_with(dir, Options { ask, find_vc: VcFinder::none(), ..Options::default() })
}

fn harness_with(dir: &Path, opts: Options) -> Harness<'static, SpyApp> {
    harness_sized(dir, opts, (1400.0, 900.0))
}

fn harness_sized(dir: &Path, opts: Options, size: (f32, f32)) -> Harness<'static, SpyApp> {
    let dir = dir.to_path_buf();
    Harness::builder().with_size(size).with_max_steps(20).build_eframe(move |cc| {
        let mut app = SpyApp::with_options(cc, dir.clone(), crate::net::Windows::none(), opts.clone());
        app.settings.record_dir = Some(dir.join("recordings"));
        app.show_guide = false;
        app
    })
}

fn wait(h: &mut Harness<'static, SpyApp>, ms: u64, mut f: impl FnMut(&SpyApp) -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        let _ = h.run_ok();
        if f(h.state()) {
            let _ = h.run_ok();
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn phase(a: &SpyApp) -> Phase {
    a.session.status().phase.clone()
}

fn connect(h: &mut Harness<'static, SpyApp>, fake: &FakeController) {
    h.state_mut().host_input = "127.0.0.1".into();
    h.state_mut().port_input = fake.port().to_string();
    h.get_by_label("connect").click();
}

fn add_via_dialog(h: &mut Harness<'static, SpyApp>, signal: u32, button: &str) {
    h.state_mut().open_add(signal);
    let _ = h.run_ok();
    h.get_by_label(button).click();
    let _ = h.run_ok();
}

fn name_of(n: &egui_kittest::kittest::AccessKitNode<'_>) -> String {
    n.label().unwrap_or_default()
}

fn menu(h: &mut Harness<'static, SpyApp>, menu: &str, entry: &str) {
    h.get_all_by_label(menu).next().unwrap_or_else(|| panic!("no menu {menu}")).click();
    let _ = h.run_ok();
    h.get_by_label(entry).click();
    let _ = h.run_ok();
    if egui::Popup::is_any_open(&h.ctx) {
        h.key_press(egui::Key::Escape);
        let _ = h.run_ok();
    }
}

fn save_menu(h: &mut Harness<'static, SpyApp>, entry: &str) {
    h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "save").click();
    let _ = h.run_ok();
    h.get_by_label(entry).click();
    let _ = h.run_ok();
}

fn press(h: &mut Harness<'static, SpyApp>, label: &str) {
    h.get_by_label(label).scroll_to_me();
    let _ = h.run_ok();
    h.get_by_label(label).click();
}

fn stop_recording(h: &Harness<'static, SpyApp>) {
    h.get_by(|n| {
        let l = name_of(n);
        l.starts_with("stop ") && !l.contains("slow log")
    })
    .click();
}

fn rows<'a>(h: &'a Harness<'static, SpyApp>) -> Vec<egui_kittest::Node<'a>> {
    h.query_all_by(|n| name_of(n).starts_with("Options for ")).collect()
}

fn options(h: &mut Harness<'static, SpyApp>, row: usize, entry: &str) {
    rows(h).into_iter().nth(row).unwrap_or_else(|| panic!("no row {row}")).scroll_to_me();
    let _ = h.run_ok();
    rows(h).into_iter().nth(row).unwrap_or_else(|| panic!("no row {row}")).click();
    let _ = h.run_ok();
    h.get_by_label(entry).scroll_to_me();
    let _ = h.run_ok();
    h.get_by_label(entry).click();
    let _ = h.run_ok();
    if h.state().options_for.is_some() {
        h.get_by_label("all channels").click();
        let _ = h.run_ok();
    }
}

#[test]
fn connect_add_a_channel_and_read_it_live() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("connect");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming), "{:?}", phase(h.state()));

    add_via_dialog(&mut h, 4002, "add");
    assert_eq!(h.state().chans.len(), 1);
    assert!(h.state().add.is_none(), "the dialog closes after adding");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    assert!(h.query_by_label("live").is_some());
    assert!(h.query_by_label("101.0").is_some(), "the 150 ms mean is shown");

    add_via_dialog(&mut h, 4002, "add");
    assert_eq!(h.state().chans.len(), 1);

    h.state_mut().add = None;
    add_via_dialog(&mut h, 4000, "add all six axes");
    assert_eq!(h.state().chans.len(), 7);
    let lanes: std::collections::BTreeSet<u32> = h.state().chans[1..].iter().map(|c| c.lane).collect();
    assert_eq!(lanes.len(), 1, "the six share one chart");

    h.state_mut().add = None;
    h.state_mut().open_add(4003);
    let _ = h.run_ok();
    assert!(h.query_by_label_contains("5 of 12 channels free").is_some());
    h.get_by_label("add all six axes").click();
    let _ = h.run_ok();
    assert_eq!(h.state().chans.len(), 7, "six more would make 13");
    h.state_mut().add = None;
    let six: Vec<spy_core::store::ChannelKey> = (1..=6).map(|a| spy_core::store::ChannelKey { signal: 4003, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(a).unwrap() }).collect();
    assert!(!h.state_mut().add_channels(six, true));
    assert_eq!(h.state().chans.len(), 7);
    assert!(h.state().toasts.iter().any(|t| t.text.contains("At most 12 channels at once: 5 free")), "the refusal is said");
}

#[test]
fn a_starved_session_says_what_to_do_where_it_is_seen() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let mut other = std::net::TcpStream::connect(("127.0.0.1", fake.port())).unwrap();
    std::io::Write::write_all(&mut other, &spy_core::request::subscribe(1, "127.0.0.1")).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let dir = temp_dir("starved");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 8000, |a| a.session.status().advice.is_some()), "{:?}", phase(h.state()));
    let _ = h.run_ok();
    assert!(h.query_all_by_label_contains("Disconnect and Connect again").next().is_some(), "the advice is not on screen");
    drop(other);
}

#[test]
fn the_other_clients_question_is_asked_and_answered() {
    let b = Behaviour { extra_clients: vec!["192.0.2.27".into()], ..Behaviour::default() };
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("ask");
    let mut h = harness(&dir, AskPolicy::Always);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::AwaitingApproval));
    assert!(h.query_by_label("other programs are connected to this controller").is_some());
    assert!(h.query_all_by_label_contains("192.0.2.27").count() >= 2, "the other client is named");
    h.get_by_label("cancel").click();
    assert!(wait(&mut h, 3000, |a| matches!(phase(a), Phase::Stopped { .. })));
    assert!(fake.seen().is_empty(), "declining sends nothing");

    h.get_by_label("connect").click();
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::AwaitingApproval));
    h.key_press(egui::Key::Escape);
    assert!(wait(&mut h, 3000, |a| matches!(phase(a), Phase::Stopped { .. })), "Esc is the safe answer: {:?}", phase(h.state()));
    assert!(fake.seen().is_empty(), "Esc sent something");

    h.get_by_label("connect").click();
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::AwaitingApproval));
    h.get_by_label("take InfoStream").click();
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
}

#[test]
fn a_real_controllers_flexpendant_alone_asks_nothing() {
    let b = Behaviour { extra_clients: vec!["192.168.126.10".into()], ..Behaviour::default() };
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("pendant");
    let mut h = harness(&dir, AskPolicy::Always);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming), "{:?}", phase(h.state()));
    assert!(h.query_by_label("other programs are connected to this controller").is_none());
    let _ = h.run_ok();
    assert_eq!(h.query_all_by_label_contains("192.168.126.10").count(), 0, "the pendant is named");
    assert_eq!(h.query_all_by_label_contains("FlexPendant").count(), 0, "the pendant is mentioned");
    assert_eq!(h.query_all_by_label_contains("also connected").count(), 0, "nobody else is shown");
    h.get_by_label("Show the whole status").click();
    let _ = h.run_ok();
    assert!(h.query_by_label("none").is_some(), "other programs: none");
    h.state_mut().show_diag = true;
    let _ = h.run_ok();
    assert_eq!(h.query_all_by_label_contains("FlexPendant").count(), 0, "the pendant is mentioned in the details");
    assert_eq!(h.query_all_by_label("none").count(), 2, "other programs: none, in the strip and the details");
}

#[test]
fn record_save_last_and_slow_log_write_their_folders() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("rec");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 50)));

    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    std::thread::sleep(Duration::from_millis(800));
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));

    h.get_by_label("slow log").click();
    assert!(wait(&mut h, 2000, |a| a.slow.is_some()));
    std::thread::sleep(Duration::from_millis(1500));
    h.get_by_label_contains("stop log").click();
    assert!(wait(&mut h, 3000, |a| a.slow.is_none()));

    h.get_by_label_contains("save last").click();
    assert!(wait(&mut h, 5000, |a| a.snapshot_job.is_none() && a.last_folder.is_some()));

    let rec = dir.join("recordings");
    let mut kinds = Vec::new();
    for e in std::fs::read_dir(&rec).unwrap() {
        let loaded = spy_core::recording::read(&e.unwrap().path()).unwrap();
        assert!(loaded.meta.complete);
        assert!(loaded.data["4002/ROB_1/J1"].iter().all(|&(_, v)| v == 101.0));
        kinds.push(format!("{:?}", loaded.meta.kind));
    }
    kinds.sort();
    assert_eq!(kinds, vec!["Full", "Slow", "Snapshot"]);
}

fn hover_chart(h: &mut Harness<'static, SpyApp>, lane: usize, x: f64) {
    let tr = h.state().lane_transforms[lane];
    let y = (tr.bounds().min()[1] + tr.bounds().max()[1]) / 2.0;
    h.hover_at(tr.position_from_point(&egui_plot::PlotPoint::new(x, y)));
    let _ = h.run_ok();
}

fn legend(h: &Harness<'static, SpyApp>) -> Vec<String> {
    use egui_kittest::kittest::NodeT;
    h.query_all_by(|n| n.role() == egui::accesskit::Role::CheckBox).filter_map(|n| n.accesskit_node().label()).collect()
}

#[test]
fn pause_cursors_and_markers() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("pause");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4000, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 50)));

    h.key_press(egui::Key::Space);
    let _ = h.run_ok();
    assert!(h.state().paused_at.is_some(), "Space pauses");
    assert!(h.query_by_label("go live").is_some(), "the charts do not say they are paused");
    h.get_by_label("go live").click();
    let _ = h.run_ok();
    assert!(h.state().paused_at.is_none());

    h.key_press(egui::Key::M);
    let _ = h.run_ok();
    assert_eq!(h.state().markers.len(), 1, "M drops a marker");

    h.get_by_label("cursors").click();
    let _ = h.run_ok();
    h.state_mut().cursor_a = Some(0.1);
    h.state_mut().cursor_b = Some(0.3);
    let _ = h.run_ok();
    assert!(h.query_all_by_label("B − A").count() == 1, "the row reads the cursors");
    assert!(h.query_by_label_contains("A and B 0.200 s apart").is_some(), "how far apart they are");
    assert!(legend(&h).is_empty(), "{:?}", legend(&h));
    assert!(h.query_all_by_label_contains("4000 · Position").next().is_some(), "the chart's title");
    let j2 = spy_core::store::ChannelKey { signal: 4000, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(2).unwrap() };
    assert!(h.state_mut().add_channels(vec![j2], false));
    let lane = h.state().chans[0].lane;
    h.state_mut().chans[1].lane = lane;
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 2 && a.session.status().channels.iter().all(|c| c.samples > 20)));
    let _ = h.run_ok();
    let entries = legend(&h);
    assert_eq!(entries.iter().filter(|l| l.starts_with("4000 · ")).count(), 2, "{entries:?}");
    assert!(!entries.iter().any(|l| l.contains("marker") || l.contains("cursor")), "{entries:?}");
    h.key_press(egui::Key::Space);
    let _ = h.run_ok();
    let _ = h.run_ok();
    let tl = h.state().session.status().timeline.clone();
    let x = tl.seconds(h.state().markers[0].t_ms);
    hover_chart(&mut h, 0, x);
    let shown = h.state().hover_text.lock().unwrap().clone();
    assert!(shown.starts_with("marker M1\n"), "the marker's line not named on hover: {shown:?}");
}

#[test]
fn a_still_resolvers_dither_does_not_fill_its_chart_live_or_reviewed() {
    let mut b = Behaviour::default();
    let dither = 0.011_f32.to_radians();
    b.signals.insert(5138, SignalDef { source: SignalSource::float(move |(t, _, _)| 1.7779 + if t / 4 % 2 == 0 { dither } else { -dither }), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("resolver-span");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 5138, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 100)));
    let _ = h.run_ok();
    let span = |h: &Harness<'static, SpyApp>| {
        let b = h.state().lane_transforms[0].bounds();
        b.max()[1] - b.min()[1]
    };
    assert!(span(&h) >= 0.05, "live: a chart {} deg high for 0.022 deg of dither", span(&h));
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    std::thread::sleep(Duration::from_millis(600));
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
    let folder = std::fs::read_dir(dir.join("recordings")).unwrap().next().unwrap().unwrap().path();
    h.state_mut().open_recording(folder);
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert!(span(&h) >= 0.05, "reviewed: a chart {} deg high for 0.022 deg of dither", span(&h));
}

#[test]
fn the_xy_windows_save_png_with_nothing_plotted_says_so() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("xy-nothing");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4001, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 50)));
    h.get_by_label("xy plot").click();
    let _ = h.run_ok();
    assert!(h.query_all_by_label_contains("Chart at least two channels").next().is_some());
    h.get_all_by_label("save png").last().unwrap().click();
    let _ = h.run_ok();
    let said: Vec<&String> = h.state().toasts.iter().map(|t| &t.text).collect();
    assert!(said.iter().any(|t| t.contains("Nothing is plotted")) && !said.iter().any(|t| t.contains("not open")), "{said:?}");
}

#[test]
fn a_window_length_chosen_while_paused_is_shown() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("paused-window");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4000, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 50)));
    h.key_press(egui::Key::Space);
    let _ = h.run_ok();
    let _ = h.run_ok();
    let (a0, b0) = h.state().view_ms.unwrap();
    assert!((b0 - a0 - 10_000).abs() < 50, "paused on the 10 s window: {a0} to {b0}");
    h.get_by_label("10 s").click();
    let _ = h.run_ok();
    h.get_by_label("30 s").click();
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert_eq!(h.state().window_s, 30.0);
    let (a1, b1) = h.state().view_ms.unwrap();
    assert!((b1 - a1 - 30_000).abs() < 50 && (b1 - b0).abs() < 50, "still {a1} to {b1}, was {a0} to {b0}");
    assert!(h.state().paused_at.is_some(), "and still paused");
    let c = h.state().lane_transforms[0].frame().center();
    h.hover_at(c);
    h.drag_at(c);
    let _ = h.run_ok();
    h.hover_at(c + egui::vec2(120.0, 0.0));
    let _ = h.run_ok();
    h.drop_at(c + egui::vec2(120.0, 0.0));
    let _ = h.run_ok();
    let _ = h.run_ok();
    let (_, b2) = h.state().view_ms.unwrap();
    assert!(b2 < b1 - 2000, "the drag did not scroll back: {b2} against {b1}");
    h.get_by_label("30 s").click();
    let _ = h.run_ok();
    h.get_by_label("1 min").click();
    let _ = h.run_ok();
    let _ = h.run_ok();
    let (a3, b3) = h.state().view_ms.unwrap();
    assert!((b3 - a3 - 60_000).abs() < 50 && (b3 - b2).abs() < 50, "{a3} to {b3}, the scrolled view ended at {b2}");
}

#[test]
fn the_phone_view_serves_what_the_window_shows() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("phone");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().settings.phone_port = 0;
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 5027, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 50)));
    menu(&mut h, "view", "phone view");
    assert!(wait(&mut h, 2000, |a| a.phone.is_some()));
    let (port, at) = h.state().phone.as_ref().map(|p| (p.port(), p.path())).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let _ = h.run_ok();
    let fetch = |h: &mut Harness<'static, SpyApp>| {
        std::thread::sleep(Duration::from_millis(300));
        let _ = h.run_ok();
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(format!("GET {at}data HTTP/1.1\r\n\r\n").as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    };
    let body = fetch(&mut h);
    assert!(body.contains("DC-link voltage") && body.contains("\"356.7\"") && body.contains("\"stale\":false"), "{body}");
    assert!(body.contains("\"state\":\"streaming\"") && body.contains("\"streaming\":true"), "the window's own word: {body}");
    fake.with(|b| {
        b.mute.insert(5027);
    });
    assert!(wait(&mut h, 8000, |a| a.session.status().advice.is_some() && a.session.status().channels[0].stale), "{:?}", phase(h.state()));
    let body = fetch(&mut h);
    assert!(body.contains("\"stale\":true") && body.contains("\"state\":\"not receiving\"") && body.contains("\"streaming\":false"), "the phone said Streaming while the window said not receiving: {body}");
    fake.with(|b| b.mute.clear());
    menu(&mut h, "view", "phone view");
    assert!(wait(&mut h, 2000, |a| a.phone.is_none()));
}

#[test]
fn reset_infostream_asks_first() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("reset");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    h.get_all_by_label("controller").next().unwrap().click();
    let _ = h.run_ok();
    h.get_by_label("reset InfoStream...").click();
    let _ = h.run_ok();
    assert!(h.query_by_label("reset InfoStream?").is_some(), "it asks");
    assert!(!fake.seen_props().iter().any(|p| p == "StreamUndefineAll"), "nothing sent before the answer");
    h.get_by_label("reset InfoStream").click();
    let _ = h.run_ok();
    assert!(wait(&mut h, 2000, |_| fake.seen_props().iter().any(|p| p == "StreamUndefineAll")));
}

#[test]
fn connecting_to_another_controller_finishes_the_recording() {
    let first = FakeController::start(Behaviour::default()).unwrap();
    let second = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("elsewhere");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &first);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    h.key_press(egui::Key::M);
    let _ = h.run_ok();
    h.get_by_label("disconnect").click();
    assert!(wait(&mut h, 3000, |a| phase(a) == Phase::Idle));
    assert!(h.state().recorder.is_some(), "a disconnect alone does not end the recording");

    h.state_mut().port_input = second.port().to_string();
    h.get_by_label("connect").click();
    let _ = h.run_ok();
    assert!(h.state().recorder.is_none(), "another controller must not continue the same recording");
    assert!(h.state().markers.is_empty(), "markers on the old clock are dropped");
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    let rec = std::fs::read_dir(dir.join("recordings")).unwrap().next().unwrap().unwrap().path();
    let loaded = spy_core::recording::read(&rec).unwrap();
    assert!(loaded.meta.complete);
    assert_eq!(loaded.meta.controller, format!("127.0.0.1:{}", first.port()));
}

#[test]
fn a_restarted_virtual_controller_is_followed_and_the_recording_carries_on() {
    let mut old = FakeController::start(Behaviour::default()).unwrap();
    let ports = std::sync::Arc::new(std::sync::Mutex::new(vec![old.port()]));
    let found = ports.clone();
    let finder = VcFinder::new(move |timeout| {
        found.lock().unwrap().iter().filter_map(|&p| spy_core::discovery::hello(std::net::SocketAddr::from(([127, 0, 0, 1], p)), timeout).ok().map(|a| (p, a.system_id))).collect()
    });
    let dir = temp_dir("vcmoved");
    let mut h = harness_with(&dir, Options { find_vc: finder, ladder: vec![Duration::from_millis(100), Duration::from_millis(200)], ..Options::default() });
    connect(&mut h, &old);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    let old_port = old.port();
    h.state_mut().settings.controllers.push(crate::settings::SavedController { name: "RobotStudio".into(), host: "127.0.0.1".into(), port: old_port });
    old.stop();
    ports.lock().unwrap().clear();
    assert!(wait(&mut h, 3000, |a| phase(a) != Phase::Streaming));
    let before = h.state().session.status().channels[0].samples;
    let new = FakeController::start(Behaviour::default()).unwrap();
    ports.lock().unwrap().push(new.port());
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming && a.port_input == new.port().to_string()), "{:?} port {}", phase(h.state()), h.state().port_input);
    assert!(wait(&mut h, 5000, |a| a.session.status().channels[0].samples > before + 20));
    let a = h.state();
    assert!(a.recorder.is_some(), "the same controller: the recording carries on");
    assert_eq!(a.settings.last_target.as_ref().map(|t| t.port), Some(new.port()), "the next start goes to the new port");
    assert!(!a.settings.recent.iter().any(|t| t.port == old_port), "nothing listens on the old one any more");
    assert_eq!(a.settings.controllers[0].port, new.port(), "a saved entry for it follows too");
    assert_eq!(a.toasts.iter().filter(|t| t.text.contains(&format!("on port {}", new.port()))).count(), 1, "the person is told, once");

    h.get_by_label("disconnect").click();
    assert!(wait(&mut h, 3000, |a| phase(a) == Phase::Idle));
    h.get_by_label("connect").click();
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(h.state().recorder.is_some(), "the address followed, so Connect is not to another controller");
    let dir_rec = h.state_mut().recorder.take().unwrap().stop().dir;
    let loaded = spy_core::recording::read(&dir_rec).unwrap();
    assert!(loaded.meta.complete && !loaded.meta.notes.contains("Closed when"), "{:?}", loaded.meta.notes);
    assert!(loaded.meta.events.iter().any(|e| e.text.contains(&format!("connected to 127.0.0.1:{}", new.port()))), "{:?}", loaded.meta.events);
}

#[test]
fn a_virtual_controller_restarted_twice_is_followed_both_times() {
    let mut was = FakeController::start(Behaviour::default()).unwrap();
    let ports = std::sync::Arc::new(std::sync::Mutex::new(vec![was.port()]));
    let found = ports.clone();
    let finder = VcFinder::new(move |timeout| {
        found.lock().unwrap().iter().filter_map(|&p| spy_core::discovery::hello(std::net::SocketAddr::from(([127, 0, 0, 1], p)), timeout).ok().map(|a| (p, a.system_id))).collect()
    });
    let dir = temp_dir("vcmoved-twice");
    let mut h = harness_with(&dir, Options { find_vc: finder, ladder: vec![Duration::from_millis(100), Duration::from_millis(200)], ..Options::default() });
    connect(&mut h, &was);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    for restart in 1..=2 {
        assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
        was.stop();
        ports.lock().unwrap().clear();
        assert!(wait(&mut h, 3000, |a| phase(a) != Phase::Streaming));
        let now = FakeController::start(Behaviour::default()).unwrap();
        let port = now.port();
        ports.lock().unwrap().push(port);
        assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming && a.port_input == port.to_string()), "restart {restart}: {:?} port {}", phase(h.state()), h.state().port_input);
        let a = h.state();
        assert_eq!(a.settings.last_target.as_ref().map(|t| t.port), Some(port), "restart {restart}");
        assert_eq!(a.toasts.iter().filter(|t| t.text.contains(&format!("on port {port}"))).count(), 1, "restart {restart}: the person is told, once");
        was = now;
    }
}

#[test]
fn statistics_since_reset_start_afresh_on_another_controller() {
    let first = FakeController::start(Behaviour::default()).unwrap();
    first.set_clock_ms(900_000_000);
    let mut b = Behaviour::default();
    b.signals.insert(4002, SignalDef { source: SignalSource::float(|_| 555.0), sample_ms: 4.032 });
    let second = FakeController::start(b).unwrap();
    let dir = temp_dir("stats");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &first);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.chans[0].stats.n > 50));
    assert_eq!(h.state().chans[0].stats.max, 101.0);
    h.get_by_label("disconnect").click();
    assert!(wait(&mut h, 3000, |a| phase(a) == Phase::Idle));
    h.state_mut().port_input = second.port().to_string();
    h.get_by_label("connect").click();
    assert!(wait(&mut h, 5000, |a| a.chans[0].stats.n > 50 && a.chans[0].stats.max == 555.0), "stats: {:?}", h.state().chans[0].stats);
    assert_eq!(h.state().chans[0].stats.min, 555.0, "nothing of the first controller's left in them");
}

#[test]
fn a_recording_closes_itself_on_a_different_controller_behind_the_address() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("otherbox");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    h.get_by_label("disconnect").click();
    assert!(wait(&mut h, 3000, |a| phase(a) == Phase::Idle));
    fake.with(|b| b.system_id = "{0000000B-0000-4000-8000-00000000000B}".into());
    h.get_by_label("connect").click();
    assert!(wait(&mut h, 5000, |a| a.recorder.is_none()), "the recording carried on");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("Recording closed") && t.text.contains("different one")), "the person is told");
    let rec = std::fs::read_dir(dir.join("recordings")).unwrap().next().unwrap().unwrap().path();
    let loaded = spy_core::recording::read(&rec).unwrap();
    assert!(loaded.meta.complete && loaded.meta.notes.contains("0000000B"), "{:?}", loaded.meta.notes);
}

#[test]
fn connect_works_again_after_the_worker_hit_an_internal_error() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("respawn");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    h.state().session.crash_for_test();
    assert!(wait(&mut h, 5000, |a| matches!(phase(a), Phase::Stopped { .. })), "{:?}", phase(h.state()));
    h.get_by_label("connect").click();
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming && a.session.status().channels.first().is_some_and(|c| c.samples > 20)), "Connect did nothing after the internal error: {:?}", phase(h.state()));
}

#[test]
fn an_internal_error_last_time_is_said_once_at_the_next_start() {
    let dir = temp_dir("crash");
    std::fs::write(dir.join("crash.txt"), "ABB Signal Spy crashed at ...").unwrap();
    let h = harness(&dir, AskPolicy::Remote);
    assert!(h.state().toasts.iter().any(|t| t.text.contains("internal error last time")), "not said");
    assert!(!dir.join("crash.txt").exists(), "kept under its own name, so it is said once");
    assert!(std::fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("crash-")));
    drop(h);
    let h = harness(&dir, AskPolicy::Remote);
    assert!(!h.state().toasts.iter().any(|t| t.text.contains("internal error last time")), "said again");
}

#[test]
fn a_recording_opens_for_review_and_is_never_shown_as_live() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("review");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    std::thread::sleep(Duration::from_millis(800));
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));

    h.state_mut().show_recordings = true;
    let _ = h.run_ok();
    assert!(h.query_by_label("every sample").is_some(), "the recording is listed");
    h.get_all_by_label("open").next().expect("an open button per recording").click();
    assert!(wait(&mut h, 5000, |a| a.review.is_some()), "the recording did not open");
    let _ = h.run_ok();
    assert!(h.query_by_label("REVIEWING").is_some(), "the banner says what is shown");
    assert!(h.query_by_label("not live").is_some());
    assert!(h.query_by_label("live").is_none(), "no status word of the live cards while reviewing");
    let r = h.state().review.as_ref().unwrap().review.clone();
    assert!(r.wall_clock && r.channel("4002/ROB_1/J1").is_some_and(|c| c.v.len() > 100 && c.v.iter().all(|&v| v == 101.0)));
    assert!(h.query_all_by_label_contains("samples in view").next().is_some(), "statistics of the stretch in view");
    assert!(h.query_all_by_label("101.0").next().is_some() && h.query_all_by_label("101.000").next().is_none(), "the review's numbers to their unit's decimals");
    assert_eq!(phase(h.state()), Phase::Streaming, "the live session carries on underneath");

    h.get_by_label("close the recording").click();
    let _ = h.run_ok();
    assert!(h.state().review.is_none());
    assert!(wait(&mut h, 2000, |a| a.review.is_none()) && h.query_by_label("live").is_some(), "go live");
}

fn files_ending(dir: &std::path::Path, suffix: &str) -> Vec<PathBuf> {
    std::fs::read_dir(dir).map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(suffix)).collect()).unwrap_or_default()
}

fn padded_speed() -> Behaviour {
    let mut b = Behaviour::default();
    b.signals.insert(6010, SignalDef { source: SignalSource::float(|(t, _, _)| if [0, 1, 4, 5, 8].contains(&(t / 4 % 10)) { 0.5 } else { 0.0 }), sample_ms: 4.032 });
    b
}

fn saved_rows(text: &str, id: &str, units: &str) -> Vec<f64> {
    let rows: Vec<&str> = text.lines().skip(1).filter(|r| r.contains(&format!(",{id},"))).collect();
    let now = std::time::SystemTime::now();
    for r in &rows {
        assert!(r.contains(&format!(",\"{units}\",")), "{r}");
        let utc = spy_core::util::parse_iso(r.split(',').next().unwrap()).unwrap_or_else(|| panic!("no time in {r}"));
        let off = now.duration_since(utc).map(|d| d.as_secs_f64()).unwrap_or_else(|e| -e.duration().as_secs_f64());
        assert!((0.0..30.0).contains(&off), "{r} is {off} s from now");
    }
    rows.iter().map(|r| r.rsplit(',').next().unwrap().parse().unwrap()).collect()
}

fn assert_padded_speed(v: &[f64]) {
    assert!(v.len() > 50, "{} rows", v.len());
    assert!(v.iter().all(|&x| x == 0.0 || (x - 28.64788975654116).abs() < 1e-9), "{:?}", &v[..10]);
    assert!(v.iter().filter(|&&x| x == 0.0).count() > v.len() / 4, "the padding zeros are kept: {:?}", &v[..10]);
}

#[test]
fn what_is_in_view_saves_as_csv_and_png() {
    let fake = FakeController::start(padded_speed()).unwrap();
    let dir = temp_dir("export");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    add_via_dialog(&mut h, 6010, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 2 && a.session.status().channels.iter().all(|c| c.samples > 100) && a.view_ms.is_some()));
    save_menu(&mut h, "save csv");
    let _ = h.run_ok();
    assert!(wait(&mut h, 5000, |a| a.export_job.is_none()));
    let rec = dir.join("recordings");
    assert!(files_ending(&rec, ".part").is_empty());
    let csvs = files_ending(&rec, " view.csv");
    assert_eq!(csvs.len(), 1, "one CSV saved: {csvs:?}");
    let text = std::fs::read_to_string(&csvs[0]).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("time_utc,t_s,channel,name,units,value"));
    let rows: Vec<&str> = lines.collect();
    let torque = saved_rows(&text, "4002/ROB_1/J1", "Nm");
    assert!(torque.len() > 50 && torque.iter().all(|&v| v == 101.0), "{:?}", &torque[..2]);
    assert_padded_speed(&saved_rows(&text, "6010/ROB_1/J1", "deg/s"));
    assert_eq!(rows.len(), torque.len() + saved_rows(&text, "6010/ROB_1/J1", "deg/s").len());
    let t: Vec<f64> = rows.iter().map(|r| r.split(',').nth(1).unwrap().parse().unwrap()).collect();
    assert!(t.windows(2).all(|w| w[0] <= w[1]), "rows in time order");

    save_menu(&mut h, "save png");
    assert!(wait(&mut h, 10_000, |_| !files_ending(&rec, " charts.png").is_empty()), "no picture saved");
    assert_eq!(h.state().png_pending, None);
    let pngs = files_ending(&rec, " charts.png");
    assert_eq!(pngs.len(), 1, "{pngs:?}");
    let png = std::fs::read(&pngs[0]).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    let size = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as f32;
    let r = h.state().charts_rect.unwrap();
    assert!((size(16) - r.width()).abs() <= 2.0 && (size(20) - r.height()).abs() <= 2.0, "{} x {} for charts of {r:?}", size(16), size(20));
}

#[test]
fn a_reviewed_stretch_saves_as_csv() {
    let mut b = padded_speed();
    b.signals.insert(9872, SignalDef { source: SignalSource::text(|(t, _, _)| format!("wobj{}", t / 40 % 2)), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("review-export");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    add_via_dialog(&mut h, 6010, "add");
    add_via_dialog(&mut h, 9872, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 3 && a.session.status().channels.iter().all(|c| c.samples > 5)));
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    std::thread::sleep(Duration::from_millis(600));
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
    let folder = std::fs::read_dir(dir.join("recordings")).unwrap().next().unwrap().unwrap().path();
    h.state_mut().open_recording(folder);
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    let _ = h.run_ok();
    save_menu(&mut h, "save csv");
    let _ = h.run_ok();
    assert!(wait(&mut h, 5000, |a| a.export_job.is_none()));
    let csvs = files_ending(&dir.join("recordings"), " view.csv");
    assert_eq!(csvs.len(), 1, "{csvs:?}");
    let text = std::fs::read_to_string(&csvs[0]).unwrap();
    let torque = saved_rows(&text, "4002/ROB_1/J1", "Nm");
    assert!(torque.len() > 50 && torque.iter().all(|&v| v == 101.0), "{}", text.lines().take(3).collect::<Vec<_>>().join("\n"));
    assert_padded_speed(&saved_rows(&text, "6010/ROB_1/J1", "deg/s"));
    let words: Vec<&str> = text.lines().filter(|r| r.contains(",9872/ROB_1/J1,")).collect();
    assert!(words.len() > 5 && words.iter().all(|r| r.ends_with(",\"\",\"wobj0\"") || r.ends_with(",\"\",\"wobj1\"")), "{:?}", &words[..words.len().min(2)]);
    let t: Vec<f64> = text.lines().skip(1).map(|r| r.split(',').nth(1).unwrap().parse().unwrap()).collect();
    assert!(t.windows(2).all(|w| w[0] <= w[1]), "rows in time order");
    assert_eq!(t.len(), torque.len() + words.len() + saved_rows(&text, "6010/ROB_1/J1", "deg/s").len());
}

fn recording_on_disk(dir: &std::path::Path, name: &str, kind: &str, label: &str, csv: &str) -> PathBuf {
    let d = dir.join("recordings").join(name);
    std::fs::create_dir_all(&d).unwrap();
    let (file, interval) = if kind == "slow" { ("slow.csv", r#", "interval_ms": 1000"#) } else { ("data.csv", "") };
    let json = format!(
        r#"{{"format": "abb-signal-spy-recording", "version": 2, "kind": "{kind}", "app": "t", "label": "{label}", "started_utc": "2026-09-27T10:00:00.000Z",
            "complete": true, "controller": "t", "channels": [{{"id": "4002/ROB_1/J1", "signal": 4002, "unit": "ROB_1", "axis": 1, "name": "Torque", "units": "Nm", "sample_ms": 4.0}}],
            "anchors": [{{"controller_ms": 1000, "utc": "2026-09-27T10:00:00.000Z", "row": 0}}], "rows_written": 0, "samples_lost": 0 {interval}}}"#
    );
    std::fs::write(d.join("recording.json"), json).unwrap();
    std::fs::write(d.join(file), csv).unwrap();
    d
}

fn full_csv() -> String {
    let mut csv = String::from("controller_ms,channel,value\n");
    for t in (1000..2000).step_by(4) {
        csv += &format!("{t},4002/ROB_1/J1,1\n");
    }
    csv
}

#[test]
fn a_reviewed_slow_log_gives_its_intervals_extremes_and_saves_them() {
    let dir = temp_dir("review-slow");
    let mut h = harness(&dir, AskPolicy::Remote);
    let csv = "controller_ms,channel,count,mean,min,max\n1000,4002/ROB_1/J1,250,356.5,300,357.1\n2000,4002/ROB_1/J1,250,356.5,356,357\n3000,4002/ROB_1/J1,250,356.4,356,357\n";
    let folder = recording_on_disk(&dir, "slow", "slow", "", csv);
    h.state_mut().open_recording(folder);
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    let r = h.state().review.as_ref().unwrap().review.clone();
    let s = crate::review_view::review_stats(&h.state().catalogue, r.channel("4002/ROB_1/J1").unwrap(), r.start, r.end + 1);
    assert_eq!((s.min, s.max), (300.0, 357.1), "the dip the slow log caught, contradicted by its statistics");
    save_menu(&mut h, "save csv");
    let _ = h.run_ok();
    assert!(wait(&mut h, 5000, |a| a.export_job.is_none()));
    let text = std::fs::read_to_string(&files_ending(&dir.join("recordings"), " view.csv")[0]).unwrap();
    assert_eq!(text.lines().next(), Some("time_utc,t_s,channel,name,units,mean,min,max,count"));
    assert!(text.lines().any(|l| l.ends_with(",356.5,300,357.1,250")), "the interval's minimum lost from the file: {text}");
}

#[test]
fn a_reviewed_recordings_saves_carry_its_own_label() {
    let dir = temp_dir("review-label");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().rec_label = "robot three".into();
    let folder = recording_on_disk(&dir, "one", "full", "robot one", &full_csv());
    h.state_mut().open_recording(folder);
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    let _ = h.run_ok();
    save_menu(&mut h, "save csv");
    let _ = h.run_ok();
    assert!(wait(&mut h, 5000, |a| a.export_job.is_none()));
    let saved = files_ending(&dir.join("recordings"), " view.csv");
    let name = saved[0].file_name().unwrap().to_string_lossy().to_string();
    assert!(name.contains("robot one") && !name.contains("robot three"), "robot one's data saved as {name}");
}

#[test]
fn keys_while_reviewing_leave_the_live_session_alone() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("review-keys");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    start_recording(&mut h);
    let live = only_recording(&dir);
    let folder = recording_on_disk(&dir, "old", "full", "", &full_csv());
    h.state_mut().open_recording(folder);
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    h.key_press(egui::Key::M);
    h.key_press(egui::Key::Space);
    let _ = h.run_ok();
    assert!(h.state().paused_at.is_none(), "the hidden live charts paused");
    h.get_by_label("close the recording").click();
    let _ = h.run_ok();
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
    assert!(spy_core::recording::read_meta(&live).unwrap().markers.is_empty(), "a marker put into the live recording from the review");
}

#[test]
fn review_statistics_are_computed_once_for_a_stretch() {
    let dir = temp_dir("review-stats-once");
    let mut h = harness(&dir, AskPolicy::Remote);
    let folder = recording_on_disk(&dir, "one", "full", "", &full_csv());
    h.state_mut().open_recording(folder);
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    for _ in 0..6 {
        let _ = h.run_ok();
    }
    let n = h.state().review.as_ref().unwrap().stats_computed;
    assert_eq!(n, 1, "the statistics of the same stretch computed {n} times (each a pass over every sample in view)");
}

#[test]
fn a_set_partly_there_already_still_ends_in_one_chart() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("sets-partly");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    add_via_dialog(&mut h, 6000, "add");
    let keys: Vec<spy_core::store::ChannelKey> = (1..=6).map(|a| spy_core::store::ChannelKey { signal: 4002, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(a).unwrap() }).collect();
    assert!(h.state_mut().add_channels(vec![keys[1].clone()], false));
    assert!(h.state_mut().add_channels(keys, true), "the other four torques");
    let lanes: std::collections::BTreeSet<u32> = h.state().chans.iter().filter(|c| c.key.signal == 4002).map(|c| c.lane).collect();
    assert_eq!(lanes.len(), 1, "six torques \"in one chart\" split over {} charts", lanes.len());
    let other = h.state().chans.iter().find(|c| c.key.signal == 6000).unwrap().lane;
    assert!(!lanes.contains(&other), "the joint angle pulled into the torques' chart");
}

#[test]
fn the_same_channel_twice_in_one_request_is_added_once() {
    let dir = temp_dir("add-twice");
    let mut h = harness(&dir, AskPolicy::Remote);
    let k = spy_core::store::ChannelKey { signal: 5027, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(1).unwrap() };
    assert!(h.state_mut().add_channels(vec![k.clone(), k.clone()], true));
    assert_eq!(h.state().chans.len(), 1, "a settings file naming a unit twice added its DC link twice");
}

#[test]
fn streaming_with_nothing_arriving_does_not_read_as_streaming() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let mut other = std::net::TcpStream::connect(("127.0.0.1", fake.port())).unwrap();
    use std::io::Write;
    other.write_all(&spy_core::request::Command::StreamConnect.frame(1, "127.0.0.1")).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let dir = temp_dir("not-receiving");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 8000, |a| a.session.status().advice.is_some()), "no advice with nothing arriving");
    let _ = h.run_ok();
    assert!(h.query_by_label("not receiving").is_some(), "the status word");
    assert!(h.query_by_label("streaming").is_none(), "streaming shown while nothing arrives");
    drop(other);
}

#[test]
fn a_channel_set_adds_or_replaces_in_one_go() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("sets");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    let ids = |a: &SpyApp| a.chans.iter().map(|c| c.key.id()).collect::<Vec<_>>();

    h.get_by_label("add a set").click();
    let _ = h.run_ok();
    assert!(h.query_by_label_contains("no physical measurements").is_some(), "a virtual controller has no DC link, and the dialog says so");
    h.get_by_label("add").click();
    let _ = h.run_ok();
    assert!(h.state().sets.is_none(), "the dialog closes");
    assert_eq!(ids(h.state()), ["5027/ROB_1/J1", "5027/ROB_2/J1"]);
    assert_eq!(h.state().lanes(&[true; 2]).len(), 1);

    h.get_by_label("add a set").click();
    let _ = h.run_ok();
    h.get_by_label("torques").click();
    let _ = h.run_ok();
    h.state_mut().sets.as_mut().unwrap().unit = "ROB_2".into();
    let _ = h.run_ok();
    h.get_by_label("add").click();
    let _ = h.run_ok();
    assert_eq!(ids(h.state())[2..], ["4002/ROB_2/J1", "4002/ROB_2/J2", "4002/ROB_2/J3", "4002/ROB_2/J4", "4002/ROB_2/J5", "4002/ROB_2/J6"]);
    assert_eq!(h.state().lanes(&[true; 8]).len(), 2);
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().filter(|c| c.key.signal == 4002).all(|c| c.samples > 20)));
    assert!(h.query_by_label("203.0").is_some(), "ROB_2 J3's torque (the fake's 203) is read");

    h.get_by_label("add a set").click();
    let _ = h.run_ok();
    h.get_by_label("resolver angles").click();
    let _ = h.run_ok();
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&h.get_by_label("add")).is_disabled(), "greyed out, its hover saying why");
    h.get_by_label("add").click();
    let _ = h.run_ok();
    assert_eq!(h.state().chans.len(), 8, "a set that does not fit is not half added");
    assert!(h.state().sets.is_some());
    h.get_by_label("replace all 8 channels").click();
    let _ = h.run_ok();
    assert_eq!(h.state().chans.len(), 8, "replaced without asking");
    h.get_by_label("replace them").click();
    let _ = h.run_ok();
    assert_eq!(ids(h.state()), (1..=6).map(|a| format!("5138/ROB_1/J{a}")).collect::<Vec<_>>());
    assert_eq!(h.state().lanes(&[true; 6]).len(), 6, "a chart each");
    assert!(wait(&mut h, 5000, |a| { let s = a.session.status(); s.channels.len() == 6 && s.channels.iter().all(|c| c.key.signal == 5138) }), "the session follows");

    h.get_by_label("add a set").click();
    let _ = h.run_ok();
    h.get_by_label("resolver angles").click();
    let _ = h.run_ok();
    h.get_by_label("add").click();
    let _ = h.run_ok();
    assert_eq!(h.state().chans.len(), 6);
    h.get_by_label("cancel").click();
    let _ = h.run_ok();
    assert!(h.state().sets.is_none());

    assert!(!h.state_mut().replace_channels(Vec::new(), false));
    assert_eq!(h.state().chans.len(), 6);
}

fn derived_health(h: &Harness<'static, SpyApp>, i: usize) -> view::Health {
    let st = h.state().session.status().clone();
    h.state().derived_health(i, &st)
}

#[test]
fn a_resolver_turns_onto_its_target_and_a_stale_one_is_never_on_target() {
    let mut b = Behaviour::default();
    b.signals.insert(5138, SignalDef { source: SignalSource::float(|_| 1.0), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("turn");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 5138, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    options(&mut h, 0, "turn to a target...");
    assert_eq!(h.state().derived.len(), 1);
    assert_eq!(derived_health(&h, 0), view::Health::Waiting, "no target yet");
    assert!(h.query_by_label("ON TARGET").is_none());

    let set = |h: &mut Harness<'static, SpyApp>, t: &str| {
        h.state_mut().derived[0].target_text = t.into();
        let _ = h.run_ok();
        press(h, "set");
        let _ = h.run_ok();
    };
    set(&mut h, "57.3");
    assert!(wait(&mut h, 3000, |a| a.derived[0].live.lock().len() > 10));
    let _ = h.run_ok();
    assert!(h.query_by_label("ON TARGET").is_some(), "0.004 deg from the target");
    set(&mut h, "60");
    assert!(wait(&mut h, 3000, |_| true));
    assert!(h.query_by_label("+2.704").is_some(), "60 - 57.296: turn it forward 2.7 deg");
    set(&mut h, "-300");
    let _ = h.run_ok();
    assert!(h.query_by_label("+2.704").is_some(), "-300 deg is 60 deg: the short way round");
    set(&mut h, "50°");
    let _ = h.run_ok();
    assert!(h.query_by_label("-7.296").is_some(), "a target behind the angle: turn it back");
    set(&mut h, "-300");
    set(&mut h, "fifty");
    assert!(h.state().derived[0].live.def() == &spy_core::derived::Derived::Turn { angle: h.state().chans[0].key.clone(), target_deg: Some(-300.0) }, "a word is refused, the target kept");

    set(&mut h, "57.3");
    let _ = h.run_ok();
    assert!(h.query_by_label("ON TARGET").is_some());
    h.state_mut().settings.phone_port = 0;
    menu(&mut h, "view", "phone view");
    assert!(wait(&mut h, 2000, |a| a.phone.is_some()));
    let phone = |h: &mut Harness<'static, SpyApp>| {
        std::thread::sleep(Duration::from_millis(300));
        let _ = h.run_ok();
        let body = h.state().phone_snapshot.lock().unwrap().body.clone();
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        json["channels"].as_array().unwrap().iter().find(|c| c["name"] == "Turn to target  5138 ROB_1 J1").cloned().unwrap_or_else(|| panic!("no turn in {body}"))
    };
    let row = phone(&mut h);
    assert!(row["value"] == "ON TARGET" && row["stale"] == false, "{row}");
    fake.with(|b| b.freeze = true);
    assert!(wait(&mut h, 8000, |a| {
        let st = a.session.status().clone();
        a.derived_health(0, &st) != view::Health::Live
    }));
    let _ = h.run_ok();
    assert!(h.query_by_label("ON TARGET").is_none(), "a stale turn read ON TARGET");
    assert!(h.query_by_label("+0.004").is_some(), "the number is shown instead, dimmed");
    let row = phone(&mut h);
    assert!(row["value"] == "+0.004" && row["stale"] == true, "{row}");
    menu(&mut h, "view", "phone view");
}

#[test]
fn a_duty_sum_brings_its_legs_and_a_sag_needs_a_steady_plateau() {
    let mut b = Behaviour::default();
    for (n, v) in [(5020u32, 0.5f32), (5021, 0.6), (5022, 0.4)] {
        b.signals.insert(n, SignalDef { source: SignalSource::float(move |_| v), sample_ms: 4.032 });
    }
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("derived");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().plateau_trend_ms = 2000;
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 5020, "add");
    options(&mut h, 0, "PWM duty sum of this axis");
    let ids: Vec<String> = h.state().chans.iter().map(|c| c.key.id()).collect();
    assert_eq!(ids, ["5020/ROB_1/J1", "5021/ROB_1/J1", "5022/ROB_1/J1"], "the other two legs came with it");
    assert!(wait(&mut h, 5000, |a| a.derived[0].live.lock().len() > 20));
    let _ = h.run_ok();
    assert!(h.query_by_label("1.500").is_some(), "0.5 + 0.6 + 0.4");
    assert_eq!(derived_health(&h, 0), view::Health::Live);
    let d_lane = (h.state().derived[0].lane, String::new());
    assert!(h.state().lanes(&[true; 3]).contains(&d_lane), "the sum has a chart of its own");
    assert!(wait(&mut h, 2000, |a| a.view_ms.is_some()));
    save_menu(&mut h, "save csv");
    let _ = h.run_ok();
    assert!(wait(&mut h, 5000, |a| a.export_job.is_none()));
    let csv = std::fs::read_to_string(&files_ending(&dir.join("recordings"), " view.csv")[0]).unwrap();
    let sums: Vec<f64> = csv.lines().filter(|r| r.contains(",duty-sum:ROB_1/J1,\"PWM duty sum ROB_1 J1\",\"\",")).map(|r| r.rsplit(',').next().unwrap().parse().unwrap()).collect();
    assert!(sums.len() > 20 && sums.iter().all(|v| (v - 1.5).abs() < 1e-6), "{} sums", sums.len());
    for f in files_ending(&dir.join("recordings"), " view.csv") {
        std::fs::remove_file(f).unwrap();
    }

    add_via_dialog(&mut h, 5027, "add");
    options(&mut h, 3, "sag below a plateau");
    assert_eq!(h.state().derived.len(), 2);
    h.state_mut().plateau_trend_ms = 600_000;
    press(&mut h, "set the plateau");
    let _ = h.run_ok();
    assert!(!h.state().derived[1].live.def().is_set(), "set from a fraction of the time it needs");
    h.state_mut().plateau_trend_ms = 2000;
    fake.with(|b| b.signals.insert(5027, SignalDef { source: SignalSource::float(|(t, _, _)| if t / 4 % 2 == 0 { 350.0 } else { 360.0 }), sample_ms: 4.032 }));
    std::thread::sleep(Duration::from_millis(2300));
    let _ = h.run_ok();
    press(&mut h, "set the plateau");
    let _ = h.run_ok();
    assert!(!h.state().derived[1].live.def().is_set(), "set from a DC link swinging 10 V");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("not steady")), "and says why: {:?}", h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    fake.with(|b| b.signals.insert(5027, SignalDef { source: SignalSource::float(|_| 356.5), sample_ms: 4.032 }));
    std::thread::sleep(Duration::from_millis(2300));
    let _ = h.run_ok();
    press(&mut h, "set the plateau");
    let _ = h.run_ok();
    assert_eq!(h.state().derived[1].live.def(), &spy_core::derived::Derived::Sag { link: h.state().chans[3].key.clone(), plateau_v: Some(356.5) });

    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    fake.with(|b| b.signals.insert(5027, SignalDef { source: SignalSource::float(|_| 346.5), sample_ms: 4.032 }));
    assert!(wait(&mut h, 3000, |a| a.derived[1].live.lock().last().is_some_and(|(_, v)| v == 10.0)));
    let _ = h.run_ok();
    assert!(h.query_by_label("10.0").is_some() && h.query_by_label("2.81% below").is_some());
    fake.with(|b| b.signals.insert(5027, SignalDef { source: SignalSource::float(|_| 357.5), sample_ms: 4.032 }));
    assert!(wait(&mut h, 3000, |a| a.derived[1].live.lock().last().is_some_and(|(_, v)| v == -1.0)));
    std::thread::sleep(Duration::from_millis(200));
    let _ = h.run_ok();
    assert!(h.query_by_label("0.28% above").is_some(), "a link over its plateau not read as above it");
    std::thread::sleep(Duration::from_millis(300));
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
    let folder = std::fs::read_dir(dir.join("recordings")).unwrap().next().unwrap().unwrap().path();
    let meta = spy_core::recording::read_meta(&folder).unwrap();
    assert_eq!(meta.derived.len(), 2, "the definitions, not the values");
    let data = std::fs::read_to_string(folder.join("data.csv")).unwrap();
    assert!(!data.contains("sag") && !data.contains("duty"), "no derived values written as data");
    let review = spy_core::review::open(&folder, &[]).unwrap();
    let sag = review.channels.iter().find(|c| c.id == "sag:5027/ROB_1/J1").expect("the sag, computed again");
    assert!(sag.v.contains(&10.0), "{:?}", &sag.v[..sag.v.len().min(5)]);
    let sum = review.channels.iter().find(|c| c.id == "duty-sum:ROB_1/J1").unwrap();
    assert!(sum.v.len() > 50 && sum.v.iter().all(|v| (v - 1.5).abs() < 1e-6));

    options(&mut h, 1, "remove");
    assert_eq!(h.state().derived.len(), 1);
    assert_eq!(h.state().derived[0].live.def().kind_name(), "DC-link sag");
}

#[test]
fn derived_channels_come_back_without_their_plateau() {
    let dir = temp_dir("derived-persist");
    {
        let mut h = harness(&dir, AskPolicy::Remote);
        add_via_dialog(&mut h, 5138, "add");
        add_via_dialog(&mut h, 5027, "add");
        let k = h.state().chans[0].key.clone();
        let l = h.state().chans[1].key.clone();
        assert!(h.state_mut().add_derived(spy_core::derived::Derived::Turn { angle: k.clone(), target_deg: None }));
        assert!(h.state_mut().add_derived(spy_core::derived::Derived::Sag { link: l.clone(), plateau_v: None }));
        assert!(!h.state_mut().add_derived(spy_core::derived::Derived::Turn { angle: k.clone(), target_deg: Some(1.0) }), "the same one twice");
        h.state_mut().derived[0].live.set(spy_core::derived::Derived::Turn { angle: k, target_deg: Some(90.0) });
        h.state_mut().derived[1].live.set(spy_core::derived::Derived::Sag { link: l, plateau_v: Some(356.5) });
        h.state_mut().save_settings();
    }
    let file = std::fs::read_to_string(dir.join("settings.json")).unwrap();
    assert!(file.contains("\"target_deg\": 90.0") && !file.contains("356.5"), "no plateau in the file: {file}");
    let h = harness(&dir, AskPolicy::Remote);
    let defs: Vec<spy_core::derived::Derived> = h.state().derived.iter().map(|d| d.live.def().clone()).collect();
    assert_eq!(defs.len(), 2);
    assert!(matches!(defs[0], spy_core::derived::Derived::Turn { target_deg: Some(t), .. } if t == 90.0), "a target is the person's: kept");
    assert!(matches!(defs[1], spy_core::derived::Derived::Sag { plateau_v: None, .. }), "a plateau was the controller's of the moment: not kept");
    assert_eq!(h.state().derived[0].target_text, "90.0000");
}

#[test]
fn a_commutator_offset_target_is_the_controllers_it_came_from() {
    let mut b = Behaviour::default();
    b.signals.insert(5138, SignalDef { source: SignalSource::float(|_| 1.0), sample_ms: 4.032 });
    let dir = temp_dir("rws-target-owner");
    let (fake, rws, mut h) = with_rws(b, &dir);
    add_via_dialog(&mut h, 5138, "add");
    let k = h.state().chans.iter().find(|c| c.key.signal == 5138).unwrap().key.clone();
    assert!(h.state_mut().add_derived(spy_core::derived::Derived::Turn { angle: k, target_deg: None }));
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    press(&mut h, "commutator offset");
    assert!(wait(&mut h, 3000, |a| a.derived[0].live.def().is_set()));
    h.state_mut().save_settings();
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
    assert!(saved["derived"][0]["def"]["target_deg"].is_null(), "a controller's commutator offset saved as a target: {}", saved["derived"]);
    h.get_by_label("disconnect").click();
    assert!(wait(&mut h, 3000, |a| phase(a) == Phase::Idle));
    fake.with(|b| b.system_id = "{0000000B-0000-4000-8000-00000000000B}".into());
    h.get_by_label("connect").click();
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(wait(&mut h, 3000, |a| !a.derived[0].live.def().is_set()), "another controller's commutator offset kept as the target");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("commutator offset")), "not said");
    let said: Vec<String> = h.state().log.since(0).iter().filter(|e| e.text.contains("was cleared")).map(|e| format!("{:?} {}", e.level, e.text)).collect();
    assert!(said.len() == 1 && said[0].starts_with("Warn"), "said once, as a warning: {said:?}");
    rws.with(|r| r.system_id = "{0000000B-0000-4000-8000-00000000000B}".into());
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    press(&mut h, "commutator offset");
    assert!(wait(&mut h, 3000, |a| a.derived[0].live.def().is_set()));
    h.state_mut().derived[0].target_text = "12".into();
    h.state_mut().set_target(0);
    h.get_by_label("disconnect").click();
    assert!(wait(&mut h, 3000, |a| phase(a) == Phase::Idle));
    fake.with(|b| b.system_id = "{0000000C-0000-4000-8000-00000000000C}".into());
    h.get_by_label("connect").click();
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    let _ = h.run_ok();
    assert!(h.state().derived[0].live.def().is_set(), "a typed target dropped");
}

#[test]
fn a_plateau_of_no_voltage_is_refused() {
    let mut b = Behaviour::default();
    b.signals.insert(5027, SignalDef { source: SignalSource::float(|_| 0.0), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("plateau-zero");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 5027, "add");
    options(&mut h, 0, "sag below a plateau");
    std::thread::sleep(Duration::from_millis(2300));
    let _ = h.run_ok();
    press(&mut h, "set the plateau");
    let _ = h.run_ok();
    assert!(!h.state().derived[0].live.def().is_set(), "a plateau of 0 V: every sag after it is the whole link");
    let floor = |h: &Harness<'static, SpyApp>, reads: &str| h.state().toasts.iter().any(|t| t.text.contains("not an armed drive's") && t.text.contains(reads));
    assert!(floor(&h, "reads 0"), "not refused by the floor: {:?}", h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    fake.with(|b| b.signals.insert(5027, SignalDef { source: SignalSource::float(|_| 16.0), sample_ms: 4.032 }));
    std::thread::sleep(Duration::from_millis(2300));
    let _ = h.run_ok();
    press(&mut h, "set the plateau");
    let _ = h.run_ok();
    assert!(!h.state().derived[0].live.def().is_set(), "a motors-off plateau (16 V) taken: every sag after arming reads -360 V");
    assert!(floor(&h, "reads 16") && h.state().toasts.iter().any(|t| t.text.contains("reads 16") && t.text.contains("Arm the robot")), "not refused by the floor, or not told to arm the robot: {:?}", h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
}

fn ramp(from: f32, per_s: f32) -> SignalDef {
    use std::sync::atomic::{AtomicU64, Ordering};
    let start = std::sync::Arc::new(AtomicU64::new(u64::MAX));
    SignalDef {
        source: SignalSource::float(move |(t, _, _)| {
            let t0 = match start.compare_exchange(u64::MAX, t, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => t,
                Err(t0) => t0,
            };
            from + per_s * t.saturating_sub(t0) as f32 / 1000.0
        }),
        sample_ms: 4.032,
    }
}

#[test]
fn a_plateau_is_refused_while_the_link_drains_or_charges() {
    let mut b = Behaviour::default();
    b.signals.insert(5027, SignalDef { source: SignalSource::float(|(t, _, _)| if t / 4 % 2 == 0 { 379.0 } else { 381.0 }), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("plateau-trend");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 5027, "add");
    options(&mut h, 0, "sag below a plateau");
    let set = |h: &mut Harness<'static, SpyApp>| {
        let _ = h.run_ok();
        press(h, "set the plateau");
        let _ = h.run_ok();
        h.state().derived[0].live.def().is_set()
    };
    h.state_mut().plateau_trend_ms = 60_000;
    std::thread::sleep(Duration::from_millis(2300));
    assert!(!set(&mut h), "set with no history to compare its level with");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("No plateau yet") && t.text.contains("draining")), "not said why: {:?}", h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    h.state_mut().plateau_trend_ms = 3000;
    fake.with(|b| b.signals.insert(5027, ramp(380.0, -5.0)));
    std::thread::sleep(Duration::from_millis(5500));
    assert!(!set(&mut h), "a plateau taken from a draining link");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("fell from") && t.text.contains("motors")), "not said: {:?}", h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    fake.with(|b| b.signals.insert(5027, SignalDef { source: SignalSource::float(|_| 16.0), sample_ms: 4.032 }));
    std::thread::sleep(Duration::from_millis(2500));
    fake.with(|b| b.signals.insert(5027, SignalDef { source: SignalSource::float(|(t, _, _)| if t / 4 % 2 == 0 { 379.0 } else { 381.0 }), sample_ms: 4.032 }));
    std::thread::sleep(Duration::from_millis(2300));
    assert!(!set(&mut h), "a plateau taken while the link was still coming up");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("rose from")), "not said: {:?}", h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    std::thread::sleep(Duration::from_millis(3500));
    assert!(set(&mut h), "an armed, steady link refused: {:?}", h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    assert!(matches!(h.state().derived[0].live.def(), spy_core::derived::Derived::Sag { plateau_v: Some(p), .. } if (p - 380.0).abs() < 0.5));
    let logged = h.state().log.since(0).iter().filter(|e| e.text.contains("plateau set to")).count();
    assert_eq!(logged, 1, "the plateau logged {logged} times");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("plateau set to")), "and not shown");
}

#[test]
fn a_derived_setting_changed_while_recording_is_in_the_recording() {
    let mut b = Behaviour::default();
    b.signals.insert(5138, SignalDef { source: SignalSource::float(|_| 1.0), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("derived-setting");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 5138, "add");
    let k = h.state().chans[0].key.clone();
    assert!(h.state_mut().add_derived(spy_core::derived::Derived::Turn { angle: k, target_deg: None }));
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    h.state_mut().derived[0].target_text = "12".into();
    press(&mut h, "set");
    let _ = h.run_ok();
    std::thread::sleep(Duration::from_millis(300));
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
    let folder = std::fs::read_dir(dir.join("recordings")).unwrap().next().unwrap().unwrap().path();
    let meta = spy_core::recording::read_meta(&folder).unwrap();
    let settings: Vec<&str> = meta.events.iter().filter(|e| e.kind == "derived-setting").map(|e| e.text.as_str()).collect();
    assert!(settings.iter().any(|t| t.contains("target set to 12")), "the change is not in the recording: {:?}", meta.events);
}

#[test]
fn a_plateau_goes_when_another_controller_streams_and_is_said_once() {
    let mut b = Behaviour::default();
    b.signals.insert(5027, SignalDef { source: SignalSource::float(|(t, _, _)| if t / 4 % 2 == 0 { 379.0 } else { 381.0 }), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("plateau-other");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().plateau_trend_ms = 2000;
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 5027, "add");
    options(&mut h, 0, "sag below a plateau");
    std::thread::sleep(Duration::from_millis(4500));
    let _ = h.run_ok();
    press(&mut h, "set the plateau");
    assert!(wait(&mut h, 2000, |a| a.derived[0].live.def().is_set()), "{:?}", h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    h.get_by_label("disconnect").click();
    assert!(wait(&mut h, 3000, |a| phase(a) == Phase::Idle));
    fake.with(|b| b.system_id = "{0000000B-0000-4000-8000-00000000000B}".into());
    h.get_by_label("connect").click();
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(wait(&mut h, 3000, |a| !a.derived[0].live.def().is_set()), "the other controller's plateau kept");
    let said: Vec<String> = h.state().log.since(0).iter().filter(|e| e.text.contains("was cleared")).map(|e| format!("{:?} {}", e.level, e.text)).collect();
    assert!(said.len() == 1 && said[0].starts_with("Warn"), "said once, as a warning: {said:?}");
}

#[test]
fn the_deepest_sag_counts_from_its_plateau_on() {
    let mut b = Behaviour::default();
    b.signals.insert(5027, SignalDef { source: SignalSource::float(|_| 16.0), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("plateau-deepest");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().plateau_trend_ms = 2000;
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 5027, "add");
    options(&mut h, 0, "sag below a plateau");
    std::thread::sleep(Duration::from_millis(800));
    fake.with(|b| b.signals.insert(5027, SignalDef { source: SignalSource::float(|_| 356.0), sample_ms: 4.032 }));
    std::thread::sleep(Duration::from_millis(4300));
    let _ = h.run_ok();
    press(&mut h, "set the plateau");
    assert!(wait(&mut h, 2000, |a| a.derived[0].live.def().is_set() && a.derived[0].stats.n > 20));
    let deepest = h.state().derived[0].stats.max;
    assert!(deepest < 1.0, "deepest {deepest} V: the motors-off history before the plateau counted");
}

fn with_rws(b: Behaviour, dir: &Path) -> (FakeController, spy_core::fake_rws::FakeRws, Harness<'static, SpyApp>) {
    with_rws_as(b, spy_core::fake_rws::RwsBehaviour::default(), dir)
}

fn with_rws_as(b: Behaviour, rb: spy_core::fake_rws::RwsBehaviour, dir: &Path) -> (FakeController, spy_core::fake_rws::FakeRws, Harness<'static, SpyApp>) {
    let id = b.system_id.clone();
    let fake = FakeController::start(b).unwrap();
    let rws = spy_core::fake_rws::FakeRws::start(spy_core::fake_rws::RwsBehaviour { system_id: id, ..rb }).unwrap();
    let mut h = harness(dir, AskPolicy::Remote);
    h.state_mut().settings.rws_port = rws.port();
    h.state_mut().rws_poll = Duration::from_millis(150);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    (fake, rws, h)
}

fn log_in(h: &mut Harness<'static, SpyApp>, password: &str) {
    h.state_mut().show_rws = true;
    let _ = h.run_ok();
    h.state_mut().rws_form.password = password.into();
    h.get_by_label("log in").click();
    let _ = h.run_ok();
}

#[test]
fn rws_names_the_controller_and_puts_its_events_on_the_charts_and_in_recordings() {
    let mut b = Behaviour::default();
    b.signals.insert(5138, SignalDef { source: SignalSource::float(|_| 1.0), sample_ms: 4.032 });
    let dir = temp_dir("rws");
    let (_fake, rws, mut h) = with_rws(b, &dir);
    add_via_dialog(&mut h, 4002, "add");
    let j2 = spy_core::store::ChannelKey { signal: 4002, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(2).unwrap() };
    assert!(h.state_mut().add_channels(vec![j2], false));
    let lane = h.state().chans[0].lane;
    h.state_mut().chans[1].lane = lane;
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 2 && a.session.status().channels.iter().all(|c| c.samples > 20)));
    rws.push_event(10000, 1, "Before the recording");
    std::thread::sleep(Duration::from_millis(3300));
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready() && a.controller_events.iter().any(|e| e.code == 10000)), "not logged in");
    assert!(h.query_by_label_contains("-4 h 00 min from UTC (its local time").is_some(), "its clock, from UTC");
    h.state_mut().show_diag = true;
    let _ = h.run_ok();
    assert!(h.query_by_label("IRB2600 · RobotWare 6.16.2027").is_some(), "the connection's details name the controller");
    h.state_mut().show_diag = false;

    std::thread::sleep(Duration::from_millis(1100));
    rws.push_event(10010, 1, "Motors OFF state");
    rws.push_event(20205, 3, "Auto stop open");
    assert!(wait(&mut h, 5000, |a| a.controller_events.iter().any(|e| e.code == 20205)), "the events did not arrive");
    let newest = h.state().session.store().newest().unwrap();
    let tl = h.state().session.status().timeline.clone();
    let on = h.state().events_on_timeline(&tl);
    let (t, e) = on.iter().find(|(_, e)| e.code == 10010).unwrap();
    assert!((newest - t).abs() < 2500, "placed {} ms from now", newest - t);
    assert_eq!(e.color(&crate::theme::DARK), crate::theme::DARK.ink2);
    assert!(on.iter().any(|(_, e)| e.code == 20205 && e.color(&crate::theme::DARK) == crate::theme::DARK.red));
    let t_event = *t;
    assert!(wait(&mut h, 5000, |a| a.view_ms.is_some_and(|(from, to)| from <= t_event && t_event <= to)), "the event never came into view");
    let _ = h.run_ok();
    let entries = legend(&h);
    assert_eq!(entries.iter().filter(|l| l.starts_with("4002 · ")).count(), 2, "{entries:?}");
    assert!(!entries.iter().any(|l| l.contains("Motors OFF") || l.contains("Auto stop")), "{entries:?}");
    assert!(h.query_all_by_label_contains("4002 · Torque").next().is_some(), "the chart's title");
    std::thread::sleep(Duration::from_millis(1000));
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
    let folder = std::fs::read_dir(dir.join("recordings")).unwrap().next().unwrap().unwrap().path();
    let meta = spy_core::recording::read_meta(&folder).unwrap();
    let kept: Vec<&str> = meta.events.iter().filter(|e| e.kind == "controller-event").map(|e| e.text.as_str()).collect();
    assert_eq!(kept, ["10010 Motors OFF state (information)", "20205 Auto stop open (error)"], "only what happened while recording");
    h.state_mut().open_recording(folder.clone());
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    let _ = h.run_ok();
    let rs = h.state().review.as_ref().unwrap();
    let in_view = |m: &spy_core::review::ReviewMark| {
        let x = (m.t - rs.review.start) as f64 / 1000.0;
        rs.view.0 <= x && x <= rs.view.1
    };
    assert!(rs.review.marks.iter().any(|m| m.kind == "controller-event" && in_view(m)), "no event in the review's view: {:?}", rs.review.marks);
    let off = rs.review.marks.iter().find(|m| m.text.contains("Motors OFF")).map(|m| (m.t - rs.review.start) as f64 / 1000.0).unwrap();
    let entries = legend(&h);
    assert_eq!(entries.iter().filter(|l| l.starts_with("4002 · ")).count(), 2, "{entries:?}");
    assert!(!entries.iter().any(|l| l.contains("Motors OFF") || l.contains("Auto stop") || l.contains("controller-event")), "{entries:?}");
    if let Some(rs) = h.state_mut().review.as_mut() {
        rs.cursors_on = true;
        rs.cursor_a = Some(off + 0.5);
        rs.cursor_b = Some(off + 1.0);
    }
    let _ = h.run_ok();
    let entries = legend(&h);
    assert_eq!(entries.iter().filter(|l| l.starts_with("4002 · ")).count(), 2, "{entries:?}");
    assert!(!entries.iter().any(|l| l.contains("cursor")), "{entries:?}");
    h.state_mut().show_rws = false;
    let _ = h.run_ok();
    hover_chart(&mut h, 0, off);
    let shown = h.state().hover_text.lock().unwrap().clone();
    assert!(shown.contains("controller-event: 10010 Motors OFF state"), "the event's line not named on hover in a review: {shown:?}");
    h.get_by_label("close the recording").click();
    assert!(wait(&mut h, 3000, |a| a.review.is_none()));
    h.state_mut().show_rws = true;
    let _ = h.run_ok();

    h.get_by_label("event log on the charts and in recordings (a look every 5 s)").click();
    let _ = h.run_ok();
    assert!(!h.state().settings.rws_events);
    std::thread::sleep(Duration::from_millis(500));
    let events_asked = || rws.requests().iter().filter(|(_, p)| p.contains("/rw/elog")).count();
    let asked = events_asked();
    rws.push_event(10011, 1, "Motors ON state");
    std::thread::sleep(Duration::from_millis(600));
    let _ = h.run_ok();
    assert!(!h.state().controller_events.iter().any(|e| e.code == 10011));
    assert_eq!(events_asked(), asked, "nothing asked while off");

    add_via_dialog(&mut h, 5138, "add");
    let k = h.state().chans.iter().find(|c| c.key.signal == 5138).unwrap().key.clone();
    assert!(h.state_mut().add_derived(spy_core::derived::Derived::Turn { angle: k, target_deg: None }));
    let _ = h.run_ok();
    press(&mut h, "commutator offset");
    assert!(wait(&mut h, 3000, |a| a.derived[0].live.def().is_set()));
    let spy_core::derived::Derived::Turn { target_deg: Some(t), .. } = h.state().derived[0].live.def().clone() else { panic!() };
    assert!((t - 1.5707999f64.to_degrees()).abs() < 1e-3, "{t}");
    assert!(rws.requests().iter().any(|(_, p)| p.starts_with("/rw/cfg/MOC/MOTOR_CALIB/instances/rob1_1")), "ROB_1 J1's motor");

    assert!(rws.requests().iter().all(|(m, _)| m == "GET"), "read-only: {:?}", rws.requests());
    assert_eq!(rws.logins(), 1);
    h.state_mut().save_settings();
    let saved = std::fs::read_to_string(&h.state().settings_path).unwrap();
    assert!(!saved.contains("robotics") && !saved.contains("Default User"), "the login reached the settings file");
    assert!(saved.contains(&format!("\"rws_port\": {}", rws.port())));
    h.get_by_label("log out").click();
    let _ = h.run_ok();
    assert!(h.state().rws.is_none());
    assert!(h.state().rws_form.password.is_empty(), "the password is not kept past the session");
}

#[test]
fn rws_is_refused_for_another_controller_or_a_wrong_login_and_ends_with_the_connection() {
    let _dir = temp_dir("rws-refused");
    let (fake, rws, mut h) = with_rws(Behaviour::default(), &_dir);
    log_in(&mut h, "wrong");
    assert!(wait(&mut h, 5000, |a| a.rws.is_none()));
    assert!(h.state().toasts.iter().any(|t| t.text.contains("refused the login")), "said why");

    rws.with(|b| b.system_id = "{11111111-2222-3333-4444-555555555555}".into());
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws.is_none()));
    assert!(h.state().toasts.iter().any(|t| t.text.contains("different controller")), "a second VC's RWS on another port");

    rws.with(|b| b.system_id = fake.with(|f| f.system_id.clone()));
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    h.get_by_label("disconnect").click();
    assert!(wait(&mut h, 5000, |a| a.rws.is_none()), "RWS outlived the connection");
}

#[test]
fn rws_stops_when_another_controller_answers_after_a_new_login() {
    let _dir = temp_dir("rws-other");
    let (_fake, rws, mut h) = with_rws(Behaviour::default(), &_dir);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    rws.replace_controller("{22222222-2222-4222-8222-222222222222}");
    rws.push_event(20205, 3, "the other controller's");
    assert!(wait(&mut h, 5000, |a| a.rws.is_none()), "RWS carried on with another controller");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("different controller") && t.text.contains("{22222222")), "said why");
    assert!(!h.state().controller_events.iter().any(|e| e.code == 20205), "the other controller's event was shown");
}

#[test]
fn a_commutator_offset_from_another_controller_is_not_taken_and_rws_stops() {
    let mut b = Behaviour::default();
    b.signals.insert(5138, SignalDef { source: SignalSource::float(|_| 1.0), sample_ms: 4.032 });
    let _dir = temp_dir("rws-other-calib");
    let (_fake, rws, mut h) = with_rws(b, &_dir);
    add_via_dialog(&mut h, 5138, "add");
    let k = h.state().chans.iter().find(|c| c.key.signal == 5138).unwrap().key.clone();
    assert!(h.state_mut().add_derived(spy_core::derived::Derived::Turn { angle: k, target_deg: None }));
    h.state_mut().rws_poll = Duration::from_secs(3);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    h.get_by_label("event log on the charts and in recordings (a look every 5 s)").click();
    let _ = h.run_ok();
    rws.replace_controller("{22222222-2222-4222-8222-222222222222}");
    press(&mut h, "commutator offset");
    assert!(wait(&mut h, 5000, |a| a.rws.is_none()), "RWS carried on with another controller");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("different controller")), "said why");
    assert!(!h.state().derived[0].live.def().is_set(), "another controller's offset taken as the target");
}

#[test]
fn rws_stops_and_says_so_after_an_internal_error() {
    let _dir = temp_dir("rws-crash");
    let (_fake, _rws, mut h) = with_rws(Behaviour::default(), &_dir);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    h.state().crash_rws_for_test();
    assert!(wait(&mut h, 5000, |a| a.rws.is_none()), "a dead RWS thread still shown logged in");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("internal error")), "said why");
}

fn log_texts(h: &Harness<'static, SpyApp>) -> Vec<String> {
    h.state().log.since(0).into_iter().map(|e| e.text).collect()
}

fn kept_events(folder: &std::path::Path) -> Vec<String> {
    spy_core::recording::read_meta(folder).map(|m| m.events.into_iter().filter(|e| e.kind == "controller-event").map(|e| e.text).collect()).unwrap_or_default()
}

fn only_recording(dir: &std::path::Path) -> PathBuf {
    std::fs::read_dir(dir.join("recordings")).unwrap().next().unwrap().unwrap().path()
}

fn start_recording(h: &mut Harness<'static, SpyApp>) {
    add_via_dialog(h, 4002, "add");
    assert!(wait(h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    h.get_by_label("record").click();
    assert!(wait(h, 2000, |a| a.recorder.is_some()));
}

#[test]
fn a_login_again_during_a_recording_files_no_event_twice_and_reads_back_what_it_missed() {
    let dir = temp_dir("rws-again");
    let (_fake, rws, mut h) = with_rws(Behaviour::default(), &dir);
    start_recording(&mut h);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    rws.push_event(10010, 1, "first");
    assert!(wait(&mut h, 5000, |a| a.controller_events.iter().any(|e| e.code == 10010)));
    h.get_by_label("log out").click();
    let _ = h.run_ok();
    rws.push_event(20000, 1, "meanwhile");
    rws.push_event(20001, 1, "meanwhile");
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.controller_events.iter().any(|e| e.code == 20001)));
    h.get_by_label("log out").click();
    let _ = h.run_ok();
    for i in 0..12 {
        rws.push_event(30000 + i, 1, "meanwhile");
    }
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.controller_events.iter().any(|e| e.code == 30011)));
    std::thread::sleep(Duration::from_millis(400));
    let _ = h.run_ok();
    let codes: Vec<u32> = h.state().controller_events.iter().map(|e| e.code).collect();
    let want: Vec<u32> = [10010, 20000, 20001].into_iter().chain(30000..30012).collect();
    assert_eq!(codes, want, "each event once, none missed");
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
    let kept = kept_events(&only_recording(&dir));
    for code in &want {
        assert_eq!(kept.iter().filter(|t| t.starts_with(&format!("{code} "))).count(), 1, "{code} in the recording: {kept:?}");
    }
}

#[test]
fn an_unreadable_controller_event_is_said_and_the_rest_arrive() {
    let _dir = temp_dir("rws-unreadable");
    let (_fake, rws, mut h) = with_rws(Behaviour::default(), &_dir);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    rws.with(|b| {
        let id = b.events.last().map_or(1000, |e| e.id + 1);
        b.events.push(spy_core::fake_rws::FakeEvent { id, code: 66666, severity: 3, time: 1_200_000_000_000_000, title: "stamped in year 38 million".into() });
    });
    rws.push_event(10010, 1, "readable");
    assert!(wait(&mut h, 5000, |a| a.controller_events.iter().any(|e| e.code == 10010)));
    assert!(h.state().rws_ready());
    assert!(log_texts(&h).iter().any(|t| t.contains("could not be read")), "the unreadable entry is not said");
}

#[test]
fn the_clock_offset_follows_a_change_of_the_controllers_clock() {
    let _dir = temp_dir("rws-clock");
    let (_fake, rws, mut h) = with_rws(Behaviour::default(), &_dir);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    rws.with(|b| b.clock_offset_s += 3600);
    assert!(wait(&mut h, 3000, |a| a.rws.as_ref().is_some_and(|l| (l.offset_ms + 3 * 3_600_000).abs() < 2000)), "the offset did not follow the clock");
    assert!(wait(&mut h, 1000, |_| true) && h.query_by_label_contains("-3 h 00 min from UTC (its local time").is_some(), "the window still shows the old offset");
    rws.push_event(10010, 1, "after the change");
    assert!(wait(&mut h, 5000, |a| a.controller_events.iter().any(|e| e.code == 10010)));
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let e = h.state().controller_events.iter().find(|e| e.code == 10010).unwrap().clone();
    assert!((now_ms - e.utc_ms).abs() < 3000, "placed {} s from when it happened", (now_ms - e.utc_ms) / 1000);
}

#[test]
fn an_event_logged_as_the_clock_is_set_mid_look_is_placed_through_the_new_clock() {
    let _dir = temp_dir("rws-clock-mid-look");
    let (_fake, rws, mut h) = with_rws(Behaviour::default(), &_dir);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    rws.with(|b| b.clock_step_at_events = 3600);
    assert!(wait(&mut h, 5000, |a| a.controller_events.iter().any(|e| e.code == 99998)));
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let e = h.state().controller_events.iter().find(|e| e.code == 99998).unwrap().clone();
    assert!((now_ms - e.utc_ms).abs() < 3000, "placed {} s from when it happened", (now_ms - e.utc_ms) / 1000);
}

#[test]
fn with_the_event_log_off_a_refused_login_still_ends_rws() {
    let _dir = temp_dir("rws-off-refused");
    let (_fake, rws, mut h) = with_rws(Behaviour::default(), &_dir);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    h.get_by_label("event log on the charts and in recordings (a look every 5 s)").click();
    let _ = h.run_ok();
    rws.with(|b| b.password = "changed".into());
    rws.expire_sessions();
    assert!(wait(&mut h, 6000, |a| a.rws.is_none()), "shown logged in though the controller refuses the login");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("refused the login")));
}

#[test]
fn rws_log_lines_carry_no_login_and_say_when_an_event_happened() {
    let _dir = temp_dir("rws-log");
    let (_fake, rws, mut h) = with_rws(Behaviour::default(), &_dir);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    assert!(!log_texts(&h).iter().any(|t| t.contains("Default User")), "the user name reached the log file");
    rws.push_event(20205, 3, "Auto stop open");
    assert!(wait(&mut h, 5000, |a| a.controller_events.iter().any(|e| e.code == 20205)));
    let e = h.state().controller_events.iter().find(|e| e.code == 20205).unwrap().clone();
    let at = std::time::UNIX_EPOCH + Duration::from_millis(e.utc_ms as u64);
    let (_, _, _, hh, mm, ss, _) = spy_core::util::local_parts(at).unwrap();
    let line = log_texts(&h).into_iter().find(|t| t.contains("20205")).expect("an error event is logged");
    assert!(line.contains(&format!("{hh:02}:{mm:02}:{ss:02}")), "the log does not say when it happened: {line}");
}

#[test]
fn the_rws_window_shows_the_login_while_infostream_reconnects() {
    let _dir = temp_dir("rws-reconnecting");
    let (mut fake, _rws, mut h) = with_rws(Behaviour::default(), &_dir);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    fake.stop();
    assert!(wait(&mut h, 5000, |a| matches!(phase(a), Phase::Reconnecting { .. })));
    assert!(h.state().rws.is_some(), "kept while InfoStream reconnects to the same address");
    assert!(h.query_by_label("log out").is_some(), "the window hides a login still in use");
    assert!(h.query_by_label_contains("Connect to the controller first").is_none());
}

#[test]
fn rws_does_without_the_controllers_identity() {
    let rb = spy_core::fake_rws::RwsBehaviour { identity: false, ..Default::default() };
    let _dir = temp_dir("rws-no-identity");
    let (_fake, _rws, mut h) = with_rws_as(Behaviour::default(), rb, &_dir);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()), "a display name made RWS unusable");
    h.state_mut().show_diag = true;
    let _ = h.run_ok();
    assert!(h.query_by_label("IRB2600 · RobotWare 6.16.2027").is_some());
}

#[test]
fn the_rws_password_goes_when_the_connection_ends() {
    let _dir = temp_dir("rws-password");
    let (_fake, _rws, mut h) = with_rws(Behaviour::default(), &_dir);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    h.get_by_label("disconnect").click();
    assert!(wait(&mut h, 5000, |a| a.rws.is_none()));
    assert!(h.state().rws_form.password.is_empty(), "the password outlived the session");
}

#[test]
fn events_already_on_their_way_when_the_session_ends_are_kept() {
    let _dir = temp_dir("rws-drain");
    let (_fake, rws, mut h) = with_rws(Behaviour::default(), &_dir);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    rws.push_event(10010, 1, "on its way");
    std::thread::sleep(Duration::from_millis(600));
    h.state().session.crash_for_test();
    let end = Instant::now() + Duration::from_secs(5);
    while !matches!(h.state().session.status().phase, Phase::Stopped { .. }) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = h.run_ok();
    assert!(h.state().rws.is_none());
    assert!(h.state().controller_events.iter().any(|e| e.code == 10010), "an event already received was dropped with the link");
}

#[test]
fn controller_events_that_arrive_after_stop_reach_the_recording() {
    let dir = temp_dir("rws-late");
    let (_fake, rws, mut h) = with_rws(Behaviour::default(), &dir);
    start_recording(&mut h);
    h.state_mut().rws_poll = Duration::from_secs(4);
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    std::thread::sleep(Duration::from_millis(300));
    rws.push_event(50204, 3, "Motion supervision");
    std::thread::sleep(Duration::from_millis(200));
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
    let folder = only_recording(&dir);
    assert!(wait(&mut h, 1500, |_| kept_events(&folder).iter().any(|t| t.starts_with("50204 "))), "the trip's controller event missed its recording: {:?}", kept_events(&folder));
}

#[test]
fn save_last_keeps_the_controller_events_of_its_stretch() {
    let _dir = temp_dir("rws-save-last");
    let (_fake, rws, mut h) = with_rws(Behaviour::default(), &_dir);
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    rws.push_event(20205, 3, "Auto stop open");
    assert!(wait(&mut h, 5000, |a| a.controller_events.iter().any(|e| e.code == 20205)));
    h.get_by_label_contains("save last").click();
    assert!(wait(&mut h, 5000, |a| a.snapshot_job.is_none() && a.last_folder.is_some()));
    let folder = h.state().last_folder.clone().unwrap();
    assert!(wait(&mut h, 1500, |_| kept_events(&folder).iter().any(|t| t.starts_with("20205 "))), "{:?}", kept_events(&folder));
}

#[test]
fn the_browser_shows_named_signals_and_finds_any_number() {
    let dir = temp_dir("browse");
    let mut h = harness(&dir, AskPolicy::Remote);
    let get = |h: &Harness<'static, SpyApp>, n: u32| h.state().catalogue.get(n).unwrap().clone();
    let (open, inert, named, strong) = (get(&h, 8000), get(&h, 1101), get(&h, 4002), get(&h, 1717));
    assert!(h.state().visible(&named));
    assert!(!h.state().visible(&open));
    assert!(!h.state().visible(&inert));
    h.state_mut().search = "8000".into();
    assert!(h.state().visible(&open));
    h.state_mut().search.clear();
    h.state_mut().settings.show_open = true;
    assert!(h.state().visible(&open));
    h.state_mut().min_confidence = Some(spy_core::catalogue::Confidence::Confirmed);
    assert!(h.state().visible(&named));
    assert!(!h.state().visible(&strong));
    assert!(!h.state().visible(&open));
    let _ = h.run_ok();
}

#[test]
fn a_settings_file_without_lanes_gives_each_channel_its_own_chart() {
    let dir = temp_dir("lanes");
    std::fs::write(
        dir.join("settings.json"),
        r#"{"channels": [
            {"signal": 5027, "unit": "ROB_1", "axis": 1},
            {"signal": 6000, "unit": "ROB_1", "axis": 1},
            {"signal": 4002, "unit": "ROB_1", "axis": 2, "lane": 7}
        ]}"#,
    )
    .unwrap();
    let h = harness(&dir, AskPolicy::Remote);
    let lanes: Vec<u32> = h.state().chans.iter().map(|c| c.lane).collect();
    assert_eq!(lanes.len(), 3);
    assert_eq!(lanes[2], 7, "a saved lane is kept");
    assert!(lanes[0] != lanes[1] && !lanes[..2].contains(&7) && !lanes[..2].contains(&0), "{lanes:?}");
    assert!(h.state().next_lane > *lanes.iter().max().unwrap(), "{lanes:?}, next {}", h.state().next_lane);
}

#[test]
fn a_padded_speed_and_a_wrapping_angle_read_true_on_the_card_and_the_phone() {
    let mut b = Behaviour::default();
    b.signals.insert(6010, SignalDef { source: SignalSource::float(|(t, _, _)| if [0, 1, 4, 5, 8].contains(&(t / 4 % 10)) { 0.5 } else { 0.0 }), sample_ms: 4.032 });
    b.signals.insert(5138, SignalDef { source: SignalSource::float(|(t, _, _)| if t / 4 % 2 == 0 { std::f32::consts::TAU - 0.002 } else { 0.001 }), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("readings");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().settings.phone_port = 0;
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 6010, "add");
    add_via_dialog(&mut h, 5138, "add");
    assert_eq!(h.state().chans.len(), 2);
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 100)));
    assert!(h.query_by_label("28.6").is_some(), "the card does not show the speed the signal reports");
    menu(&mut h, "view", "phone view");
    assert!(wait(&mut h, 2000, |a| a.phone.is_some()));
    std::thread::sleep(Duration::from_millis(300));
    let _ = h.run_ok();
    let body = h.state().phone_snapshot.lock().unwrap().body.clone();
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    let value = |i: usize| json["channels"][i]["value"].as_str().unwrap().parse::<f64>().unwrap();
    assert!((value(0) - 28.6479).abs() < 0.05, "{body}");
    let angle = value(1);
    assert!(!(0.5..=359.5).contains(&angle), "the resolver angle read {angle} deg: averaged across the wrap");
    menu(&mut h, "view", "phone view");
}

#[test]
fn one_chart_never_mixes_two_units() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("units");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 6000, "add the block 6000-6005");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 10)));
    let all = vec![true; 6];
    assert_eq!(h.state().lanes(&all).len(), 1);
    rows(&h)[0].click();
    let _ = h.run_ok();
    h.get_by(|n| n.role() == egui::accesskit::Role::ComboBox && n.value().as_deref() == Some("degrees")).click();
    let _ = h.run_ok();
    h.get_by_label("radians").click();
    let _ = h.run_ok();
    h.get_by_label("all channels").click();
    let _ = h.run_ok();
    let toggled: Vec<bool> = h.state().chans.iter().map(|c| c.radians).collect();
    assert_eq!(toggled, vec![true, false, false, false, false, false], "the click switched J1 to radians");
    let lanes = h.state().lanes(&all);
    assert_eq!(lanes.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), vec!["rad", "deg"], "{lanes:?}");
    assert_eq!((h.query_all_by_label("rad").count(), h.query_all_by_label("deg").count()), (2, 6), "each chart names its own unit");
}

#[test]
fn a_settings_file_that_puts_two_units_in_one_lane_gets_two_charts() {
    let dir = temp_dir("mixed");
    std::fs::write(
        dir.join("settings.json"),
        r#"{"channels": [
            {"signal": 5027, "unit": "ROB_1", "axis": 1, "lane": 3},
            {"signal": 6000, "unit": "ROB_1", "axis": 1, "lane": 3}
        ]}"#,
    )
    .unwrap();
    let h = harness(&dir, AskPolicy::Remote);
    let lanes = h.state().lanes(&[true, true]);
    assert_eq!(lanes, vec![(3, "V".to_string()), (3, "deg".to_string())]);
}

fn look_minimised(h: &mut Harness<'static, SpyApp>) -> Vec<egui::ViewportCommand> {
    let ctx = h.ctx.clone();
    let mut frame = eframe::Frame::_new_kittest();
    let out = ctx.run_logic(&egui::RawInput::default(), |ctx| eframe::App::logic(h.state_mut(), ctx, &mut frame));
    out.viewport_commands.into_values().flatten().collect()
}

fn minimised_until(h: &mut Harness<'static, SpyApp>, ms: u64, titles: &mut Vec<String>, mut f: impl FnMut(&SpyApp) -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        for c in look_minimised(h) {
            if let egui::ViewportCommand::Title(t) = c {
                titles.push(t);
            }
        }
        if f(h.state()) {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn phone_snapshot(a: &SpyApp) -> (Duration, serde_json::Value) {
    let g = a.phone_snapshot.lock().unwrap();
    (g.built.map_or(Duration::MAX, |b| b.elapsed()), serde_json::from_str(&g.body).unwrap_or_default())
}

#[test]
fn a_minimised_window_keeps_the_phone_the_turn_and_the_title_current() {
    let turning = || {
        let mut b = Behaviour::default();
        b.signals.insert(5138, SignalDef { source: SignalSource::float(|_| 1.0), sample_ms: 4.032 });
        b
    };
    let mut old = FakeController::start(turning()).unwrap();
    let ports = std::sync::Arc::new(std::sync::Mutex::new(vec![old.port()]));
    let found = ports.clone();
    let finder = VcFinder::new(move |timeout| {
        found.lock().unwrap().iter().filter_map(|&p| spy_core::discovery::hello(std::net::SocketAddr::from(([127, 0, 0, 1], p)), timeout).ok().map(|a| (p, a.system_id))).collect()
    });
    let dir = temp_dir("minimised");
    let mut h = harness_with(&dir, Options { find_vc: finder, ladder: vec![Duration::from_millis(100), Duration::from_millis(200)], ..Options::default() });
    h.state_mut().settings.phone_port = 0;
    connect(&mut h, &old);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 5138, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    options(&mut h, 0, "turn to a target...");
    h.state_mut().derived[0].target_text = "57.3".into();
    let _ = h.run_ok();
    press(&mut h, "set");
    menu(&mut h, "view", "phone view");
    h.get_by_label("record").click();
    assert!(wait(&mut h, 3000, |a| a.phone.is_some() && a.recorder.is_some()));
    let turn = |a: &SpyApp| {
        let (age, json) = phone_snapshot(a);
        let row = json["channels"].as_array().and_then(|c| c.iter().find(|c| c["name"] == "Turn to target  5138 ROB_1 J1").cloned()).unwrap_or_default();
        (age, json["controller"].as_str().unwrap_or_default().to_string(), row)
    };

    let mut titles = Vec::new();
    let counted = h.state().chans[0].stats.n;
    minimised_until(&mut h, 1500, &mut titles, |_| false);
    let (age, _, row) = turn(h.state());
    assert!(age < Duration::from_millis(500), "the phone's snapshot is {age:?} old: the phone says NOT CURRENT");
    assert!(row["value"] == "ON TARGET" && row["stale"] == false, "{row}");
    assert!(h.state().chans[0].stats.n > counted + 100, "the statistics since reset stopped counting");

    old.stop();
    ports.lock().unwrap().clear();
    assert!(minimised_until(&mut h, 3000, &mut titles, |a| phase(a) != Phase::Streaming));
    let new = FakeController::start(turning()).unwrap();
    ports.lock().unwrap().push(new.port());
    let there = format!("127.0.0.1:{}", new.port());
    assert!(
        minimised_until(&mut h, 8000, &mut titles, |a| {
            let (age, controller, row) = turn(a);
            a.port_input == new.port().to_string() && age < Duration::from_millis(500) && controller == there && row["value"] == "ON TARGET" && row["stale"] == false
        }),
        "the address {}, the phone {:?}",
        h.state().port_input,
        turn(h.state())
    );
    assert!(titles.iter().any(|t| t.contains("RECONNECTING")), "{titles:?}");
    assert_eq!(titles.last().map(String::as_str), Some(format!("ABB Signal Spy · STREAMING {there} · REC").as_str()), "the taskbar's title");
    let path = h.state().settings_path.clone();
    let saved = |_: &SpyApp| std::fs::read_to_string(&path).is_ok_and(|s| s.contains(&format!("\"port\": {}", new.port())));
    assert!(minimised_until(&mut h, 4000, &mut titles, saved), "the settings were not saved while minimised");
    h.state_mut().phone = None;
}

#[test]
fn a_recording_that_closes_while_minimised_is_said_when_the_window_is_shown() {
    let dir = temp_dir("minimised-rec");
    let (fake, rws, mut h) = with_rws(Behaviour::default(), &dir);
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()));
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));

    let mut titles = Vec::new();
    rws.push_event(10010, 1, "Motors OFF state");
    let rec = std::fs::read_dir(dir.join("recordings")).unwrap().next().unwrap().unwrap().path();
    let filed = |_: &SpyApp| spy_core::recording::read_meta(&rec).is_ok_and(|m| m.events.iter().any(|e| e.text.starts_with("10010 ")));
    assert!(minimised_until(&mut h, 5000, &mut titles, filed), "a controller event was not recorded while minimised");

    fake.with(|b| b.system_id = "{0000000B-0000-4000-8000-00000000000B}".into());
    fake.drop_connections();
    assert!(minimised_until(&mut h, 8000, &mut titles, |a| a.recorder.is_none() && matches!(phase(a), Phase::Stopped { .. })), "{:?}", phase(h.state()));
    let title = titles.last().cloned().unwrap_or_default();
    assert!(title.contains("STOPPED") && !title.contains("REC"), "the taskbar still says it records: {titles:?}");
    assert!(h.state().rws.is_none() && h.state().rws_form.password.is_empty(), "RWS and its password outlived the session");

    let closed = h.state().log.since(0).into_iter().find(|e| e.text.starts_with("Recording closed")).expect("not said at all");
    let outlived = crate::app::toast_life(closed.level) + Duration::from_millis(500);
    minimised_until(&mut h, outlived.as_millis() as u64, &mut titles, |_| false);
    let _ = h.run_ok();
    let said = closed.text;
    assert!(h.state().toasts.iter().any(|t| t.text == said), "said while minimised, and its toast gone unseen (the footer's newest message is no stand-in for it)");
    assert!(h.query_by_label(&said).is_some(), "said while minimised, and gone unseen");

    look_minimised(&mut h);
    look_minimised(&mut h);
    assert!(h.ctx.has_requested_repaint(), "a minimised window's upkeep stops for good when nothing else wakes it");
}

#[test]
fn toasts_left_unseen_are_kept_to_the_newest_few() {
    let dir = temp_dir("toasts");
    let mut h = harness(&dir, AskPolicy::Remote);
    for i in 0..30 {
        h.state_mut().toast(spy_core::log::Level::Info, format!("said {i}"));
    }
    let _ = h.run_ok();
    assert!(h.query_by_label("said 29").is_some() && h.query_by_label("said 22").is_some());
    assert!(h.query_by_label("said 21").is_none(), "{} toasts on screen", h.state().toasts.len());
    assert!(h.state().log.since(0).iter().any(|e| e.text == "said 0"), "the older ones are in the log");
}

fn xy_signals() -> Behaviour {
    fn speed(t: u64) -> f32 {
        10.0 * (t as f32 / 300.0).sin()
    }
    let mut b = padded_speed();
    b.signals.insert(4001, SignalDef { source: SignalSource::float(|(t, _, _)| speed(t)), sample_ms: 4.032 });
    b.signals.insert(4002, SignalDef { source: SignalSource::float(|(t, _, _)| 2.0 * speed(t) + 3.0), sample_ms: 4.032 });
    b.signals.insert(318, SignalDef { source: SignalSource::float(|(t, _, _)| speed(t)), sample_ms: 24.192 });
    b.signals.insert(1298, SignalDef { source: SignalSource::float(|(t, _, _)| (t % 1000) as f32 * 0.001), sample_ms: 4.032 });
    b
}

fn xy_pairs(a: &SpyApp) -> Option<(&crate::xy::Key, &crate::xy::Pairs)> {
    a.xy.as_ref()?.cache.as_ref().map(|(k, p)| (k, p))
}

fn on_the_line(p: &crate::xy::Pairs) -> bool {
    p.points.iter().all(|&(_, x, y)| (y - (2.0 * x + 3.0)).abs() < 1e-4)
}

#[test]
fn the_xy_plot_pairs_two_channels_tick_by_tick_over_the_stretch_in_view() {
    let fake = FakeController::start(xy_signals()).unwrap();
    let dir = temp_dir("xy");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    for n in [4001, 4002, 318, 1298, 6010] {
        add_via_dialog(&mut h, n, "add");
    }
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 5 && a.session.status().channels.iter().all(|c| c.samples > 40)));
    h.get_by_label("xy plot").click();
    assert!(wait(&mut h, 3000, |a| xy_pairs(a).is_some_and(|(k, p)| k.y == "4002/ROB_1/J1" && p.points.len() > 200)));
    let (_, p) = xy_pairs(h.state()).unwrap();
    assert!(on_the_line(p), "a pair of two different ticks");
    let f = p.fit.unwrap();
    assert!((f.slope - 2.0).abs() < 1e-5 && (f.offset - 3.0).abs() < 1e-4 && f.r.unwrap() > 0.99999, "{f:?}");
    assert!(h.query_all_by_label_contains("r = 1.0000").next().is_some(), "the correlation is not shown");
    assert!(h.query_all_by_label_contains("line: Y = 2.00000 × X + 3.00000 Nm").next().is_some(), "the line is not shown");

    let zoomed = |h: &Harness<'static, SpyApp>| h.state().xy.as_ref().unwrap().zoomed;
    let drag = |h: &mut Harness<'static, SpyApp>| {
        let c = h.state().xy_rect.unwrap().center();
        h.hover_at(c);
        h.drag_at(c);
        let _ = h.run_ok();
        h.hover_at(c + egui::vec2(60.0, 30.0));
        let _ = h.run_ok();
        h.drop_at(c + egui::vec2(60.0, 30.0));
        let _ = h.run_ok();
        let _ = h.run_ok();
    };
    assert!(!zoomed(&h));
    let shown = |h: &Harness<'static, SpyApp>| h.state().xy.as_ref().unwrap().shown.unwrap();
    let whole = shown(&h);
    drag(&mut h);
    assert!(zoomed(&h), "a drag did not move the plot");
    let (moved, width) = (shown(&h), whole.0.1 - whole.0.0);
    assert!(whole.0.0 - moved.0.0 > 0.05 * width && moved.1.0 > whole.1.0, "the points are thinned for {whole:?}, not the view {moved:?}");
    assert!(h.query_by_label("Zoomed: double-click the plot for the whole stretch.").is_some());
    let c = h.state().xy_rect.unwrap().center();
    h.hover_at(c);
    h.step();
    let t0 = h.ctx.input(|i| i.time);
    for (k, pressed) in [true, false, true, false].into_iter().enumerate() {
        h.input_mut().time = Some(t0 + 0.05 * (k + 1) as f64);
        h.event(egui::Event::PointerButton { pos: c, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    let _ = h.run_ok();
    assert!(!zoomed(&h), "a double-click did not bring back the whole stretch");
    drag(&mut h);
    assert!(zoomed(&h));

    h.state_mut().xy.as_mut().unwrap().y = Some("318/ROB_1/J1".into());
    assert!(wait(&mut h, 3000, |a| xy_pairs(a).is_some_and(|(k, p)| k.y == "318/ROB_1/J1" && p.points.len() > 20)));
    assert!(!zoomed(&h), "other channels kept the last ones' view");
    let (_, p) = xy_pairs(h.state()).unwrap();
    assert!(p.points.iter().all(|&(_, x, y)| x == y), "paired with a neighbouring tick");
    assert!(p.points.len() + 1 >= p.counts.1 && p.points.len() * 5 < p.counts.0, "{} pairs of {:?} samples", p.points.len(), p.counts);

    h.state_mut().xy.as_mut().unwrap().x = Some("1298/ROB_1/J1".into());
    assert!(wait(&mut h, 3000, |a| xy_pairs(a).is_some_and(|(k, p)| k.x == "1298/ROB_1/J1" && !p.points.is_empty())));
    let (_, p) = xy_pairs(h.state()).unwrap();
    let most = p.points.iter().map(|q| q.1).fold(f64::MIN, f64::max);
    assert!(most > 50.0 && most < 57.3, "an angle of up to 1 rad reads {most} at most");
    h.state_mut().xy.as_mut().unwrap().x = Some("6010/ROB_1/J1".into());
    assert!(wait(&mut h, 3000, |a| xy_pairs(a).is_some_and(|(k, p)| k.x == "6010/ROB_1/J1" && p.points.len() > 100)));
    let (_, p) = xy_pairs(h.state()).unwrap();
    let zeros = p.points.iter().filter(|q| q.1 == 0.0).count();
    assert!(zeros <= 3 && p.points.iter().all(|q| q.1 == 0.0 || (q.1 - 28.64788975654116).abs() < 1e-9), "{zeros} padding zeros plotted as a stop");

    fake.with(|b| b.freeze = true);
    assert!(wait(&mut h, 5000, |a| a.chans.iter().all(|c| a.session.status().channels.iter().any(|s| s.key == c.key && s.stale))), "the channels did not go stale");
    let _ = h.run_ok();
    assert!(h.query_all_by_label_contains("the plot shows the last pairs received").next().is_some(), "a stale plot is not said to be");
}

#[test]
fn compare_ranks_the_other_channels_by_how_closely_it_follows_a_line_of_each() {
    let fake = FakeController::start(xy_signals()).unwrap();
    let dir = temp_dir("compare");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    for n in [4001, 4002, 318, 1298, 6010] {
        add_via_dialog(&mut h, n, "add");
    }
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 5 && a.session.status().channels.iter().all(|c| c.samples > 100)));
    options(&mut h, 1, "compare...");
    fn result(a: &SpyApp) -> Option<&crate::compare::Compared> {
        a.compare.as_ref().and_then(|c| c.result.as_ref())
    }
    assert!(wait(&mut h, 3000, |a| result(a).is_some()), "nothing compared");
    let res = result(h.state()).unwrap();
    assert_eq!(res.subject, "4002/ROB_1/J1");
    let ids: Vec<String> = res.rows.iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids.len(), 4, "{ids:?}");
    let top: std::collections::BTreeSet<&str> = ids[..2].iter().map(String::as_str).collect();
    assert_eq!(top, ["318/ROB_1/J1", "4001/ROB_1/J1"].into(), "the two it is a line of come first: {ids:?}");
    let row = |id: &str| res.rows.iter().find(|r| r.id == id).unwrap();
    let f = row("4001/ROB_1/J1").fit.unwrap();
    assert!((f.slope - 2.0).abs() < 1e-5 && (f.offset - 3.0).abs() < 1e-4 && row("4001/ROB_1/J1").r().unwrap() > 0.99999, "the compared channel as a line of the other: {f:?}");
    assert!(row("318/ROB_1/J1").r().unwrap() > 0.99999 && row("318/ROB_1/J1").pairs * 5 < row("4001/ROB_1/J1").pairs, "318 pairs only on its own ticks");
    assert!(h.query_all_by_label_contains("r = 1.0000").next().is_some(), "the correlation is not shown");
    let header = format!("{} =", res.subject_title);
    assert!(h.query_by_label(&header).is_some(), "the line's header does not name the channel compared ({header})");
    let numbered = |id: &str, title: &str| title.starts_with(&format!("{} · ", id.split('/').next().unwrap()));
    assert!(numbered(&res.subject, &res.subject_title), "{}", res.subject_title);
    for r in &res.rows {
        assert!(numbered(&r.id, &r.title), "a row without its number: {}", r.title);
    }
    assert!(h.query_all_by_label("2.00000 × this + 3.00000 Nm").count() == 2, "the line is not shown");
    h.get_all_by_label("show in xy plot").next().unwrap().click();
    let _ = h.run_ok();
    let first = ids[0].clone();
    let xy = h.state().xy.as_ref().expect("the XY plot did not open");
    assert_eq!((xy.x.as_deref(), xy.y.as_deref()), (Some(first.as_str()), Some("4002/ROB_1/J1")));
    assert!(wait(&mut h, 3000, |a| xy_pairs(a).is_some_and(|(k, p)| k.x == first && k.y == "4002/ROB_1/J1" && !p.points.is_empty())));

    h.state_mut().compare = None;
    h.state_mut().xy = None;
    h.state_mut().selected = Some(1298);
    let _ = h.run_ok();
    h.get_by_label("compare with the charted channels").click();
    let _ = h.run_ok();
    assert!(wait(&mut h, 3000, |a| result(a).is_some_and(|r| r.subject == "1298/ROB_1/J1" && r.rows.len() == 4)));
    let to = result(h.state()).unwrap().to;
    std::thread::sleep(Duration::from_millis(400));
    let _ = h.run_ok();
    assert_eq!(result(h.state()).unwrap().to, to, "compared again unasked");
    h.get_by_label("compare again").click();
    assert!(wait(&mut h, 3000, |a| result(a).is_some_and(|r| r.to > to)), "Compare again did not compare the stretch now in view");
    h.state_mut().selected = Some(4003);
    let _ = h.run_ok();
    assert!(h.query_by_label("compare with the charted channels").is_none());
    h.state_mut().compare = None;
    h.state_mut().chans.retain(|c| c.key.signal == 1298);
    h.state_mut().sync_channels();
    h.state_mut().selected = Some(1298);
    let _ = h.run_ok();
    assert!(h.query_by_label("compare with the charted channels").is_none(), "offered with nothing to compare with");
    rows(&h)[0].click();
    let _ = h.run_ok();
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&h.get_by_label("compare...")).is_disabled(), "offered with nothing to compare with");
}

#[test]
fn disconnect_pressed_through_accessibility_stays_disconnected() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("a11y-disconnect");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    let total = fake.connections_total();
    h.get_by_label("disconnect").click_accesskit();
    let _ = h.run_ok();
    assert!(wait(&mut h, 3000, |a| phase(a) == Phase::Idle), "{:?}", phase(h.state()));
    std::thread::sleep(Duration::from_millis(800));
    let _ = h.run_ok();
    assert_eq!(phase(h.state()), Phase::Idle, "connected again after Disconnect");
    assert_eq!(fake.connections_total(), total, "a connection was made after Disconnect");
    h.get_by_label("connect").click_accesskit();
    let _ = h.run_ok();
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming), "{:?}", phase(h.state()));
    std::thread::sleep(Duration::from_millis(800));
    let _ = h.run_ok();
    assert_eq!(phase(h.state()), Phase::Streaming, "disconnected again after Connect");
    fake.with(|b| {
        b.mute_all = true;
        b.unanswered = ["StopStream", "StreamUndefine", "StreamDisconnect"].iter().map(|s| s.to_string()).collect();
    });
    std::thread::sleep(Duration::from_millis(500));
    let total = fake.connections_total();
    h.get_by_label("disconnect").click_accesskit();
    let _ = h.run_ok();
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Idle), "{:?}", phase(h.state()));
    std::thread::sleep(Duration::from_millis(800));
    let _ = h.run_ok();
    assert_eq!(phase(h.state()), Phase::Idle, "connected again after a slow Disconnect");
    assert_eq!(fake.connections_total(), total, "a connection was made after a slow Disconnect");
}

fn set_value(h: &Harness<'static, SpyApp>, name: &str, value: &str) {
    use egui::accesskit::{Action, ActionData, ActionRequest, Role};
    use egui_kittest::kittest::NodeT;
    let (target_node, target_tree) = h.get_by_role_and_label(Role::TextInput, name).accesskit_node().locate();
    h.event(egui::Event::AccessKitActionRequest(ActionRequest { action: Action::SetValue, target_node, target_tree, data: Some(ActionData::Value(value.into())) }));
}

#[test]
fn an_address_filled_in_through_accessibility_is_connected_to() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("a11y-set-value");
    let mut h = harness(&dir, AskPolicy::Remote);
    let _ = h.run_ok();
    set_value(&h, "Controller address", "127.0.0.1");
    set_value(&h, "Controller port", &fake.port().to_string());
    set_value(&h, "Search the signals", "DC-link");
    let _ = h.run_ok();
    assert_eq!((h.state().host_input.as_str(), h.state().port_input.clone()), ("127.0.0.1", fake.port().to_string()));
    assert_eq!(h.state().search, "DC-link");
    h.get_by_label("connect").click_accesskit();
    let _ = h.run_ok();
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming), "{:?}", phase(h.state()));
    set_value(&h, "Controller address", "192.0.2.1");
    let _ = h.run_ok();
    assert_eq!(h.state().host_input, "127.0.0.1");
}

#[test]
fn every_channel_is_named_with_its_number_where_channels_are_told_apart() {
    let dir = temp_dir("numbered");
    let mut h = harness(&dir, AskPolicy::Remote);
    let key = |axis| spy_core::store::ChannelKey { signal: 4002, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(axis).unwrap() };
    assert!(h.state_mut().add_channels(vec![key(1), key(2)], false));
    let _ = h.run_ok();
    let (j1, j2) = (view::short_label(&h.state().catalogue, &key(1)), view::short_label(&h.state().catalogue, &key(2)));
    assert!(j1.starts_with("4002 · ") && j2.starts_with("4002 · "), "{j1} / {j2}");
    for name in [&j1, &j2] {
        let cards = h.query_all_by(|n| n.role() == egui::accesskit::Role::Label && n.value().as_deref() == Some(name.as_str())).count();
        assert!(cards >= 1, "no row named {name}");
    }
    rows(&h)[0].click();
    let _ = h.run_ok();
    h.get_by(|n| n.role() == egui::accesskit::Role::ComboBox && n.value().as_deref() == Some("its own chart")).click();
    let _ = h.run_ok();
    assert!(h.query_by_label(&format!("with {j2}")).is_some(), "the chart choice does not name {j2}");
}

fn type_into(h: &mut Harness<'static, SpyApp>, role: egui::accesskit::Role, label: &str, text: &str) {
    h.get_by_role_and_label(role, label).click();
    let _ = h.run_ok();
    h.get_by_role_and_label(role, label).type_text(text);
    let _ = h.run_ok();
}

#[test]
fn your_notes_on_a_signal_are_kept_shown_and_there_next_time() {
    use egui::accesskit::Role;
    let dir = temp_dir("notes");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().settings.show_open = true;
    h.state_mut().selected = Some(1403);
    let _ = h.run_ok();
    assert!(h.query_by_label("None yet.").is_some());
    h.get_by_label("add your notes...").click();
    let _ = h.run_ok();
    type_into(&mut h, Role::TextInput, "name", "wrist configuration vector");
    type_into(&mut h, Role::MultilineTextInput, "evidence", "follows joint 5 at rest");
    h.get_by_label("probable").click();
    let _ = h.run_ok();
    h.get_by_label("save notes").click();
    let _ = h.run_ok();
    assert!(h.state().note_edit.is_none(), "the editor stays open after saving");
    assert_eq!(log_texts(&h).iter().filter(|t| t.contains("Your notes on 1403 are saved")).count(), 1, "said once: {:?}", log_texts(&h));
    let file = dir.join(crate::notes::FILE);
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains("\"wrist configuration vector\"") && saved.contains("\"follows joint 5 at rest\"") && saved.contains("\"probable\""), "{saved}");
    let _ = h.run_ok();
    assert!(h.query_by_label("wrist configuration vector").is_some(), "the name is not shown");
    assert!(h.query_by_label("evidence: follows joint 5 at rest").is_some(), "the evidence is not shown");
    assert_eq!(h.query_all_by_label_contains("(notes)").count(), 0);
    h.state_mut().search = "1403".into();
    let _ = h.run_ok();
    assert_eq!(h.query_all_by_label_contains("(notes)").count(), 1, "the list does not mark it");

    drop(h);
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().settings.show_open = true;
    h.state_mut().selected = Some(1403);
    let _ = h.run_ok();
    assert!(h.query_by_label("wrist configuration vector").is_some(), "the notes did not come back");
    h.get_by_label("edit your notes...").click();
    let _ = h.run_ok();
    assert!(h.query_by_label("your notes on signal 1403").is_some(), "an unnamed signal's title");
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "name").value().as_deref(), Some("wrist configuration vector"));
    type_into(&mut h, Role::TextInput, "name", " (maybe)");
    assert!(h.state().note_edit.as_ref().is_some_and(|e| e.draft.name.contains("(maybe)")), "the typing did not reach the editor");
    h.get_by_label("cancel").click();
    let _ = h.run_ok();
    assert!(h.state().note_edit.is_none());
    assert_eq!(h.state().notes.get(1403).unwrap().name, "wrist configuration vector", "Cancel kept what was typed");
    assert!(!std::fs::read_to_string(&file).unwrap().contains("(maybe)"));
    h.get_by_label("edit your notes...").click();
    let _ = h.run_ok();
    h.get_by_label("delete these notes").click();
    let _ = h.run_ok();
    assert!(h.state().notes.get(1403).is_some(), "deleted without asking");
    h.get_by_label("delete them").click();
    let _ = h.run_ok();
    assert!(h.state().notes.get(1403).is_none());
    assert_eq!(log_texts(&h).iter().filter(|t| t.contains("Your notes on 1403 are deleted")).count(), 1, "said once: {:?}", log_texts(&h));
    assert!(!std::fs::read_to_string(&file).unwrap().contains("wrist"), "deleted from the file too");
    h.state_mut().selected = Some(99_999);
    let _ = h.run_ok();
    assert!(h.query_by_label("add your notes...").is_some());
}

#[test]
fn your_notes_export_in_the_catalogues_columns_and_never_with_an_address() {
    let dir = temp_dir("notes-export");
    let (_fake, _rws, mut h) = with_rws(Behaviour::default(), &dir);
    let export = |h: &mut Harness<'static, SpyApp>| menu(h, "catalogue", "export your notes...");
    let exported = |dir: &std::path::Path| -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir.join("recordings")).map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| { let n = p.to_string_lossy(); n.contains(" signal-notes") && n.ends_with(".tsv") }).collect()).unwrap_or_default();
        v.sort();
        v
    };
    let note = |name: &str, evidence: &str| crate::notes::Note { name: name.into(), evidence: evidence.into(), ..Default::default() };
    h.state_mut().notes.put(1403, note("a guess", "follows joint 5")).unwrap();
    h.state_mut().notes.put(6914, note("", "seen at the cell, 192.0.2.77, at rest")).unwrap();
    export(&mut h);
    assert!(exported(&dir).is_empty(), "exported with an address in it");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("6914 (evidence): \"192.0.2.77\"")), "{:?}", h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    let said = |h: &Harness<'static, SpyApp>, what: &str| log_texts(h).iter().filter(|t| t.contains(what)).count();
    assert_eq!(said(&h, "Not exported"), 1, "{:?}", log_texts(&h));
    h.state_mut().notes.put(6914, note("", "seen at the cell, at rest")).unwrap();
    export(&mut h);
    let files = exported(&dir);
    assert_eq!(files.len(), 1);
    assert_eq!(said(&h, "Exported your notes"), 1, "{:?}", log_texts(&h));
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.contains("# RobotWare: not known") && text.contains(&format!("by ABB Signal Spy {}.", env!("CARGO_PKG_VERSION"))), "{text}");
    assert!(text.contains("\n1403\ta guess\t") && text.contains("\n6914\t\t\t\t\t\t\topen\tseen at the cell, at rest\t"), "{text}");
    log_in(&mut h, "robotics");
    assert!(wait(&mut h, 5000, |a| a.rws_ready()), "not logged in");
    let before = exported(&dir);
    export(&mut h);
    let files: Vec<PathBuf> = exported(&dir).into_iter().filter(|p| !before.contains(p)).collect();
    assert_eq!((files.len(), before.len()), (1, 1), "{files:?}");
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.contains("# RobotWare 6.16.2027 (read from the controller's RWS)."), "{text}");
    let system_id = spy_core::fake::SYSTEM_ID.trim_matches(|c| c == '{' || c == '}');
    for private in ["127.0.0.1", system_id, "IRB2600"] {
        assert!(!text.contains(private), "the export names {private}: {text}");
    }
}

#[test]
fn the_xy_plot_takes_a_recording_under_review_and_its_stretch_in_view() {
    let fake = FakeController::start(xy_signals()).unwrap();
    let dir = temp_dir("xy-review");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4001, "add");
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 20)));
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    std::thread::sleep(Duration::from_millis(1500));
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
    let rec = std::fs::read_dir(dir.join("recordings")).unwrap().next().unwrap().unwrap().path();
    h.state_mut().open_recording(rec);
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));

    h.get_by_label("xy plot").click();
    let recorded = h.state().review.as_ref().unwrap().review.channel("4001/ROB_1/J1").unwrap().v.len();
    assert!(wait(&mut h, 3000, |a| xy_pairs(a).is_some_and(|(_, p)| p.points.len() + 2 >= recorded)), "the whole recording is in view: {recorded} samples");
    assert!(h.query_by_label("xy plot · reviewing, not live").is_some(), "the plot does not say it is not live");
    let (_, p) = xy_pairs(h.state()).unwrap();
    assert!(on_the_line(p) && p.points.len() <= recorded);
    let titles: Vec<String> = h.state().xy_sources().0.iter().map(|c| c.title.clone()).collect();
    assert!(titles.len() == 2 && titles.iter().all(|t| t.starts_with("4001 · ") || t.starts_with("4002 · ")), "{titles:?}");

    let all = p.points.len();
    {
        let rs = h.state_mut().review.as_mut().unwrap();
        rs.view.1 /= 2.0;
        rs.fresh = true;
    }
    assert!(wait(&mut h, 3000, |a| xy_pairs(a).is_some_and(|(_, p)| p.points.len() < all * 6 / 10 && p.points.len() > all * 4 / 10)), "the plot is not of the stretch in view");

    h.get_all_by_label("save png").last().unwrap().click();
    assert!(wait(&mut h, 10_000, |_| !files_ending(&dir.join("recordings"), " xy.png").is_empty()), "the plot's Save PNG saved no plot");
    assert!(files_ending(&dir.join("recordings"), " charts.png").is_empty(), "the plot's Save PNG saved the charts");
    let pngs = files_ending(&dir.join("recordings"), " xy.png");
    assert_eq!(pngs.len(), 1, "{pngs:?}");
    let png = std::fs::read(&pngs[0]).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    let size = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as f32;
    let (w, plot) = (h.state().xy_window_rect.unwrap(), h.state().xy_rect.unwrap());
    assert!((size(16) - w.width()).abs() <= 2.0 && (size(20) - w.height()).abs() <= 2.0, "{} x {} for a window of {w:?}", size(16), size(20));
    assert!(w.contains_rect(plot) && w.height() > plot.height() + 40.0, "the window {w:?} and its plot {plot:?}");
}

#[test]
fn channels_come_back_next_time() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("persist");
    {
        let mut h = harness(&dir, AskPolicy::Remote);
        add_via_dialog(&mut h, 6000, "add the block 6000-6005");
        assert_eq!(h.state().chans.len(), 6);
        h.state_mut().host_input = "127.0.0.1".into();
        h.state_mut().port_input = fake.port().to_string();
        h.state_mut().connect();
        let _ = h.run_ok();
        h.state_mut().shutdown();
    }
    let mut h = harness(&dir, AskPolicy::Remote);
    assert_eq!(h.state().chans.len(), 6, "the channel set is restored");
    assert_eq!(h.state().port_input, fake.port().to_string(), "the last controller is filled in");
    h.get_by_label("connect").click();
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 5)));
}

fn double_click(h: &mut Harness<'static, SpyApp>, pos: egui::Pos2) {
    h.hover_at(pos);
    let _ = h.run_ok();
    for pressed in [true, false, true, false] {
        h.input_mut().events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    }
    h.step();
    let _ = h.run_ok();
}

fn wheel(h: &mut Harness<'static, SpyApp>, notches: f32, modifiers: egui::Modifiers) {
    h.event(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, notches), phase: egui::TouchPhase::Move, modifiers });
    for _ in 0..30 {
        h.step();
    }
}

#[test]
fn smoothing_changes_the_screen_never_the_saved_samples() {
    let mut b = Behaviour::default();
    b.signals.insert(4002, SignalDef { source: SignalSource::float(|(t, _, _)| if t / 4 % 2 == 0 { 0.0 } else { 10.0 }), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("smoothing");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 400)));
    h.state_mut().window_s = 1.0;
    let _ = h.run_ok();
    let _ = h.run_ok();
    let lane = (h.state().chans[0].lane, "Nm".to_string());
    let span = |h: &Harness<'static, SpyApp>| h.state().lane_ranges.get(&lane).map_or(0.0, |(a, b)| b - a);
    assert!(span(&h) > 10.0, "raw, the chart spans the swing: {}", span(&h));
    rows(&h)[0].click();
    let _ = h.run_ok();
    h.get_by(|n| n.role() == egui::accesskit::Role::ComboBox && n.value().as_deref() == Some("off")).click();
    let _ = h.run_ok();
    h.get_by_label("100 ms").click();
    let _ = h.run_ok();
    assert_eq!(h.state().chans[0].smooth_ms, 100);
    h.get_by_label("all channels").click();
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert!(span(&h) < 3.0, "smoothed, the swing averages out: {}", span(&h));
    assert!(h.query_by_label("smoothed 100 ms").is_some(), "the chart says it is smoothed");
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    std::thread::sleep(Duration::from_millis(500));
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
    let folder = only_recording(&dir);
    let loaded = spy_core::recording::read(&folder).unwrap();
    let v = &loaded.data["4002/ROB_1/J1"];
    assert!(v.len() > 50 && v.iter().all(|&(_, x)| x == 0.0 || x == 10.0), "the recording is smoothed: {:?}", &v[..4]);
    save_menu(&mut h, "save csv");
    assert!(wait(&mut h, 5000, |a| a.export_job.is_none()));
    let csv = std::fs::read_to_string(&files_ending(&dir.join("recordings"), " view.csv")[0]).unwrap();
    let saved = saved_rows(&csv, "4002/ROB_1/J1", "Nm");
    assert!(saved.len() > 50 && saved.iter().all(|&x| x == 0.0 || x == 10.0), "the CSV is smoothed: {:?}", &saved[..4]);
    h.state_mut().save_settings();
    assert!(std::fs::read_to_string(&h.state().settings_path).unwrap().contains("\"smooth_ms\": 100"));
}

#[test]
fn a_scale_chosen_in_the_options_holds_the_chart() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("scale");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 50)));
    let bounds = |h: &Harness<'static, SpyApp>| {
        let b = h.state().lane_transforms[0].bounds();
        (b.min()[1], b.max()[1])
    };
    let (a, b) = bounds(&h);
    assert!(a < 101.0 && b > 101.0 && b - a < 12.0, "fit: around 101 ({a} to {b})");
    rows(&h)[0].click();
    let _ = h.run_ok();
    set_value(&h, "Half the scale in Nm", "500");
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert_eq!(h.state().chans[0].scale, crate::charts::Scale::Centred { half: 500.0 });
    assert_eq!(bounds(&h), (-500.0, 500.0), "the chart holds it");
    set_value(&h, "Bottom of the scale in Nm", "90");
    let _ = h.run_ok();
    set_value(&h, "Top of the scale in Nm", "120");
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert_eq!(h.state().chans[0].scale, crate::charts::Scale::Fixed { lo: 90.0, hi: 120.0 });
    assert_eq!(bounds(&h), (90.0, 120.0));
    set_value(&h, "Bottom of the scale in Nm", "130");
    let _ = h.run_ok();
    assert_eq!(h.state().chans[0].scale, crate::charts::Scale::Fixed { lo: 90.0, hi: 120.0 }, "an upside-down scale was taken");
    h.get_by_label("fit, at least").click();
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert_eq!(h.state().chans[0].scale, crate::charts::Scale::default());
    let (a, b) = bounds(&h);
    assert!(a < 101.0 && b > 101.0 && b - a < 12.0, "fit again: {a} to {b}");
}

#[test]
fn the_wheel_zooms_a_live_chart_and_ctrl_wheel_its_vertical_scale() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("live-zoom");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4000, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 50)));
    let _ = h.run_ok();
    let c = h.state().lane_transforms[0].frame().center();
    h.hover_at(c);
    let _ = h.run_ok();
    assert_eq!(h.state().window_s, 10.0);
    wheel(&mut h, 1.0, egui::Modifiers::NONE);
    assert_eq!(h.state().window_s, 5.0, "a notch away from you: a shorter window");
    wheel(&mut h, -2.0, egui::Modifiers::NONE);
    assert_eq!(h.state().window_s, 30.0, "two notches back: 10 s, then 30 s");
    assert!(h.state().paused_at.is_none(), "the wheel does not pause");
    let lane = (h.state().chans[0].lane, "deg".to_string());
    let before = h.state().lane_ranges[&lane];
    wheel(&mut h, 2.0, egui::Modifiers::CTRL);
    let zoomed = h.state().lane_zoom.get(&lane).copied().expect("Ctrl + wheel held no scale");
    assert!(zoomed.1 - zoomed.0 < before.1 - before.0, "zoomed in: {zoomed:?} from {before:?}");
    assert_eq!(h.state().window_s, 30.0, "Ctrl + wheel left the window alone");
    let _ = h.run_ok();
    assert!(h.query_by_label("reset scale").is_none(), "a second control for what the chip does");
    let chip = h.query_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "scale zoomed");
    chip.expect("the chip that says the scale is zoomed is not a button").click();
    let _ = h.run_ok();
    assert!(h.state().lane_zoom.is_empty(), "clicking the chip gives the chart its own scale back");
    assert!(h.query_by_label("scale zoomed").is_none());
    h.hover_at(c);
    let _ = h.run_ok();
    wheel(&mut h, 2.0, egui::Modifiers::CTRL);
    assert!(!h.state().lane_zoom.is_empty());
    double_click(&mut h, c);
    assert!(h.state().lane_zoom.is_empty(), "a double-click did not give the chart's scale back");
    h.drag_at(c);
    let _ = h.run_ok();
    h.hover_at(c + egui::vec2(150.0, 0.0));
    let _ = h.run_ok();
    h.drop_at(c + egui::vec2(150.0, 0.0));
    let _ = h.run_ok();
    assert!(h.state().paused_at.is_some(), "a drag on a live chart did not pause it");
}

#[test]
fn one_chart_fills_the_middle_and_all_come_back() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("expand");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    add_via_dialog(&mut h, 5027, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 50)));
    let _ = h.run_ok();
    assert_eq!(h.state().lane_transforms.len(), 2);
    let small = h.state().lane_transforms[1].frame().height();
    h.hover_at(egui::pos2(5.0, 5.0));
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert!(h.query_by_label("Fill the middle with this chart").is_none(), "the buttons show only under the pointer");
    h.hover_at(h.state().lane_transforms[1].frame().center());
    let _ = h.run_ok();
    let _ = h.run_ok();
    h.get_by_label("Fill the middle with this chart").click();
    let _ = h.run_ok();
    assert_eq!(h.state().expanded, Some((h.state().chans[1].lane, "V".to_string())));
    assert_eq!(h.state().lane_transforms.len(), 1, "one chart drawn");
    assert!(h.state().lane_transforms[0].frame().height() > small * 1.5, "it fills the middle");
    assert!(h.query_by_label("showing 1 of 2 charts").is_some());
    h.get_by_label("show all charts").click();
    let _ = h.run_ok();
    assert_eq!(h.state().expanded, None);
    assert_eq!(h.state().lane_transforms.len(), 2);
    h.state_mut().expanded = Some((h.state().chans[1].lane, "V".to_string()));
    h.state_mut().chans.truncate(1);
    h.state_mut().sync_channels();
    let _ = h.run_ok();
    assert_eq!(h.state().expanded, None);
}

#[test]
fn charts_that_fit_the_middle_leave_nothing_to_scroll() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("fit");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    for a in 1..=4 {
        let k = spy_core::store::ChannelKey { signal: 4002, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(a).unwrap() };
        assert!(h.state_mut().add_channels(vec![k], false));
    }
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 50)));
    let _ = h.run_ok();
    let lanes = h.state().lane_transforms.clone();
    assert_eq!(lanes.len(), 4);
    assert!(lanes[0].frame().height() > 90.0, "the four charts are stretched to fit: {}", lanes[0].frame().height());
    let top = lanes[0].frame().top();
    let last_title = egui::pos2(lanes[3].frame().center().x, lanes[3].frame().top() - 20.0);
    h.hover_at(last_title);
    let _ = h.run_ok();
    wheel(&mut h, -5.0, egui::Modifiers::NONE);
    assert_eq!(h.state().lane_transforms[0].frame().top(), top, "the charts scrolled: the last one was below the fold");
}

#[test]
fn the_dashboard_shows_big_numbers_and_never_a_stale_one_as_now() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("dashboard");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    add_via_dialog(&mut h, 5027, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 50)));
    h.get_by_label("live dashboard").click();
    let _ = h.run_ok();
    assert!(h.state().dashboard);
    assert!(h.query_by_label("live dashboard").is_some(), "its heading");
    assert!(h.query_by_label("101.0").is_some() && h.query_by_label("356.7").is_some(), "the numbers");
    fake.with(|b| {
        b.mute.insert(4002);
    });
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().any(|c| c.stale)));
    let _ = h.run_ok();
    assert!(h.query_all_by_label_contains("this is not the value now").next().is_some(), "a stale tile read as current");
    assert!(h.query_by_label("stale").is_some());
    h.get_by_label("back to the charts").click();
    let _ = h.run_ok();
    assert!(!h.state().dashboard);
}

#[test]
fn a_number_has_its_units_decimals_or_the_channels_choice() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("decimals");
    {
        let mut h = harness(&dir, AskPolicy::Remote);
        connect(&mut h, &fake);
        assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
        add_via_dialog(&mut h, 4002, "add");
        add_via_dialog(&mut h, 5027, "add");
        assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 50)));
        let _ = h.run_ok();
        assert!(h.query_by_label("101.0").is_some() && h.query_by_label("356.7").is_some(), "torque and volts to one decimal");
        let x = h.state().lane_transforms[0].bounds().max()[0] - 1.0;
        hover_chart(&mut h, 0, x);
        let shown = h.state().hover_text.lock().unwrap().clone();
        assert!(shown.contains("101.0 Nm"), "the chart's hover too: {shown}");
        h.state_mut().toggle_pause();
        h.state_mut().cursors_on = true;
        h.state_mut().cursor_a = Some(x);
        let _ = h.run_ok();
        let _ = h.run_ok();
        assert!(h.query_by_label("101.000").is_none() && h.query_all_by_label("101.0").count() >= 3, "and the cursor readings");
        h.state_mut().cursors_on = false;
        h.state_mut().cursor_a = None;
        h.state_mut().toggle_pause();
        h.hover_at(egui::pos2(5.0, 5.0));
        let _ = h.run_ok();
        rows(&h)[0].click();
        let _ = h.run_ok();
        h.get_by(|n| n.role() == egui::accesskit::Role::ComboBox && n.value().as_deref() == Some("auto (1 decimal)")).click();
        let _ = h.run_ok();
        h.get_by_label("3 decimals").click();
        let _ = h.run_ok();
        h.get_by_label("all channels").click();
        let _ = h.run_ok();
        assert!(h.query_by_label("101.000").is_some(), "the torque to the three chosen");
        assert!(h.query_by_label("356.7").is_some(), "the volts keep theirs");
        h.state_mut().dashboard = true;
        let _ = h.run_ok();
        assert!(h.query_by_label("101.000").is_some(), "on the dashboard too");
        h.state_mut().save_settings();
        h.state_mut().session.disconnect();
        let _ = h.run_ok();
    }
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 2 && a.session.status().channels.iter().all(|c| c.samples > 50)));
    let _ = h.run_ok();
    assert!(h.query_by_label("101.000").is_some(), "the choice is remembered");
}

struct DashboardTexts {
    numbers: Vec<egui::Rect>,
    ranges: Vec<egui::Rect>,
    headings: Vec<egui::Rect>,
}

fn six_numbers_on_the_dashboard(tag: &str, size: (f32, f32)) -> DashboardTexts {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir(tag);
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    let keys: Vec<spy_core::store::ChannelKey> = (1..=6).map(|a| spy_core::store::ChannelKey { signal: 4002, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(a).unwrap() }).collect();
    assert!(h.state_mut().add_channels(keys, false));
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 6 && a.session.status().channels.iter().all(|c| c.samples > 50)));
    h.state_mut().dashboard = true;
    let _ = h.run_ok();
    let _ = h.run_ok();
    let headings: Vec<egui::Rect> = h.query_all_by_label_contains("4002 · ").map(|n| n.rect()).collect();
    assert_eq!(headings.len(), 6, "a heading on each card");
    DashboardTexts {
        numbers: (101..=106).map(|v| h.get_by_label(&format!("{v}.0")).rect()).collect(),
        ranges: (101..=106).map(|v| h.get_by_label(&format!("{v}.0 to {v}.0")).rect()).collect(),
        headings,
    }
}

fn each_card_holds_its_own(d: &DashboardTexts, window: (f32, f32)) {
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(window.0, window.1));
    let texts: Vec<egui::Rect> = d.numbers.iter().chain(&d.ranges).copied().collect();
    for (i, a) in texts.iter().enumerate() {
        assert!(window.contains_rect(*a), "{a:?} is past the window");
        for b in &texts[i + 1..] {
            assert!(!a.intersects(*b), "{a:?} runs into {b:?}");
        }
    }
    let padding_gap_padding = 36.0;
    for r in &d.ranges {
        for below in d.headings.iter().filter(|hd| hd.top() > r.bottom() && hd.x_range().intersects(r.x_range())) {
            assert!(below.top() - r.bottom() >= padding_gap_padding, "the range line at {r:?} runs out of its card, toward {below:?}");
        }
    }
}

#[test]
fn a_dashboard_number_keeps_its_size_while_its_value_swings() {
    let mut b = Behaviour::default();
    b.signals.insert(4003, SignalDef { source: SignalSource::float(|(t, _, _)| if t / 1000 % 2 == 0 { 5.0 } else { -12.3456 }), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("dash-swing");
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, (1366.0, 700.0));
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    let key = |signal: u32, a: u8| spy_core::store::ChannelKey { signal, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(a).unwrap() };
    assert!(h.state_mut().add_channels(std::iter::once(key(4003, 1)).chain((1..=5).map(|a| key(4002, a))).collect(), false));
    h.state_mut().dashboard = true;
    assert!(wait(&mut h, 5000, |a| a.chans[0].stats.min < -12.0 && a.chans[0].stats.max > 4.0));
    let (mut short, mut long) = (None, None);
    let end = Instant::now() + Duration::from_millis(2500);
    while Instant::now() < end && (short.is_none() || long.is_none()) {
        let _ = h.run_ok();
        short = short.or_else(|| h.query_by_label("5.0").map(|n| n.rect().height()));
        long = long.or_else(|| h.query_by_label("-12.3").map(|n| n.rect().height()));
        std::thread::sleep(Duration::from_millis(20));
    }
    let (short, long) = (short.expect("the short reading shown"), long.expect("the long reading shown"));
    assert_eq!(short, long, "the number changed size with its value");
}

#[test]
fn the_dashboard_numbers_grow_into_the_room_they_have() {
    let short = six_numbers_on_the_dashboard("dash-short", (1366.0, 700.0));
    let tall = six_numbers_on_the_dashboard("dash-tall", (1366.0, 1024.0));
    assert!(tall.numbers[0].height() > short.numbers[0].height() * 1.15, "a taller window, bigger numbers: {} then {}", short.numbers[0].height(), tall.numbers[0].height());
    each_card_holds_its_own(&short, (1366.0, 700.0));
    each_card_holds_its_own(&tall, (1366.0, 1024.0));
}

#[test]
fn the_signal_list_folds_away_and_is_remembered() {
    let dir = temp_dir("fold");
    {
        let mut h = harness(&dir, AskPolicy::Remote);
        h.get_by_label("Fold the signal list").click();
        let _ = h.run_ok();
        assert!(h.state().settings.signals_folded);
        assert!(h.query_by_label("Search the signals").is_none(), "folded, the list is gone");
        assert!(h.query_by_label("add signals").is_some(), "and the way back is there");
        h.state_mut().save_settings();
    }
    let mut h = harness(&dir, AskPolicy::Remote);
    assert!(h.state().settings.signals_folded, "folded next time too");
    let _ = h.run_ok();
    h.get_by_label("add signals").click();
    let _ = h.run_ok();
    assert!(!h.state().settings.signals_folded);
    assert!(h.query_by_label("Search the signals").is_some());
}

#[test]
fn the_state_stays_in_view_with_the_list_folded_and_on_the_dashboard() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("status-places");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.get_by_label("Fold the signal list").click();
    let _ = h.run_ok();
    assert!(h.query_by_label("not connected").is_some(), "the rail says the state");
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    let k = spy_core::store::ChannelKey { signal: 4002, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(1).unwrap() };
    assert!(h.state_mut().add_channels(vec![k], false));
    h.state_mut().toggle_recording();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    let _ = h.run_ok();
    assert!(h.query_by_label("streaming").is_some());
    assert!(h.query_all_by_label_contains("rec 00:0").next().is_some(), "and that it records");
    h.state_mut().dashboard = true;
    let _ = h.run_ok();
    assert!(h.query_by_label("streaming").is_some(), "the dashboard's heading says the state");
    assert!(h.query_all_by_label_contains("recording 00:0").next().is_some(), "and the recording");
    h.state_mut().toggle_recording();
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
}

#[test]
fn a_warning_gets_its_own_line_only_while_it_holds() {
    let dir = temp_dir("warning-line");
    let mut h = harness(&dir, AskPolicy::Remote);
    let _ = h.run_ok();
    let warning = "Another ABB Signal Spy window is open";
    assert_eq!(h.query_all_by_label_contains(warning).count(), 0);
    let top = h.state().signals_rect.expect("the list is drawn").top();
    h.state_mut().others_open = 1;
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert!(h.query_all_by_label_contains(warning).next().is_some(), "the warning is on screen");
    assert!(h.state().signals_rect.unwrap().top() > top + 10.0, "on a line of its own above the sheets");
    h.state_mut().others_open = 0;
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert_eq!(h.query_all_by_label_contains(warning).count(), 0);
    assert_eq!(h.state().signals_rect.unwrap().top(), top, "and its room handed back");
}

#[test]
fn a_number_not_in_the_list_is_looked_up_from_the_short_row() {
    let dir = temp_dir("lookup");
    let mut h = harness(&dir, AskPolicy::Remote);
    let _ = h.run_ok();
    set_value(&h, "Raw signal number", "4321");
    let _ = h.run_ok();
    assert_eq!(h.state().raw_number, "4321", "typed into the short row's field");
    h.get_by_label("look it up").click();
    let _ = h.run_ok();
    assert_eq!(h.state().selected, Some(4321), "its details open");
    h.state_mut().selected = None;
    h.state_mut().raw_number = "four".into();
    let _ = h.run_ok();
    h.get_by_label("look it up").click();
    let _ = h.run_ok();
    assert_eq!(h.state().selected, None, "a word is not a number");
}

#[test]
fn a_folded_list_still_says_reviewing() {
    let dir = temp_dir("review-folded");
    let mut h = harness(&dir, AskPolicy::Remote);
    let folder = recording_on_disk(&dir, "one", "full", "", &full_csv());
    h.state_mut().settings.signals_folded = true;
    h.state_mut().open_recording(folder);
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    let _ = h.run_ok();
    assert!(h.query_by_label("REVIEWING").is_some(), "not live, even folded");
    assert!(h.query_by_label("not connected").is_none(), "the rail says the review, not the idle session");
    h.get_by_label("add signals").click();
    let _ = h.run_ok();
    assert!(h.query_by_label("REVIEWING").is_some());
    h.get_by_label("close the recording").click();
    let _ = h.run_ok();
    assert!(h.state().review.is_none());
    assert!(h.query_by_label("not connected").is_some(), "back to the live session's state");
}

#[test]
fn reviewing_says_step_by_step_how_to_place_the_cursors() {
    let dir = temp_dir("review-steps");
    let mut h = harness(&dir, AskPolicy::Remote);
    let folder = recording_on_disk(&dir, "one", "full", "", &full_csv());
    h.state_mut().open_recording(folder);
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    let _ = h.run_ok();
    let name = {
        let a = h.state();
        crate::review_view::short_of(&a.catalogue, &a.review.as_ref().unwrap().review.channels[0])
    };
    assert!(name.starts_with("4002 · "), "{name}");
    let named = h.query_all_by(|n| n.role() == egui::accesskit::Role::Label && n.value().as_deref() == Some(name.as_str())).count();
    assert_eq!(named, 2, "the title and the row, both named {name}");
    h.get_by_label("cursors").click();
    let _ = h.run_ok();
    assert!(h.query_by_label("click a chart to place A").is_some());
    assert!(h.query_all_by_label_contains("click a chart for cursor A, right-click for B").next().is_some(), "the footer says it too");
    let tr = h.state().lane_transforms[0];
    let at = |x: f64| tr.position_from_point(&egui_plot::PlotPoint::new(x, (tr.bounds().min()[1] + tr.bounds().max()[1]) / 2.0));
    h.hover_at(at(0.2));
    let _ = h.run_ok();
    h.event(egui::Event::PointerButton { pos: at(0.2), button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.event(egui::Event::PointerButton { pos: at(0.2), button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    let _ = h.run_ok();
    assert!(h.state().review.as_ref().unwrap().cursor_a.is_some_and(|a| (a - 0.2).abs() < 0.05), "a click placed A");
    assert!(h.query_by_label("now right-click a chart to place B").is_some(), "the next step");
    h.hover_at(at(0.6));
    let _ = h.run_ok();
    h.event(egui::Event::PointerButton { pos: at(0.6), button: egui::PointerButton::Secondary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.event(egui::Event::PointerButton { pos: at(0.6), button: egui::PointerButton::Secondary, pressed: false, modifiers: egui::Modifiers::NONE });
    let _ = h.run_ok();
    assert!(h.state().review.as_ref().unwrap().cursor_b.is_some_and(|b| (b - 0.6).abs() < 0.05), "a right-click placed B");
    assert!(h.query_all_by_label_contains("s after A").next().is_some(), "both placed: how far apart");
    assert!(h.query_by_label("between A and B").is_some());
}

#[test]
fn the_status_says_the_state_in_words_and_names_other_programs() {
    let b = Behaviour { extra_clients: vec!["192.0.2.27".into(), "192.168.126.10".into()], ..Behaviour::default() };
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("strip");
    let mut h = harness(&dir, AskPolicy::Remote);
    let _ = h.run_ok();
    assert!(h.query_by_label("not connected").is_some());
    assert!(h.query_by_label("off").is_none(), "a calm status keeps to the state and the controller");
    h.get_by_label("Show the whole status").click();
    let _ = h.run_ok();
    assert!(h.state().settings.status_open, "opening it is remembered");
    assert!(h.query_by_label("off").is_some(), "recording: off");
    assert!(h.query_by_label("none").is_some(), "other programs: none");
    let _ = h.run_ok();
    let list = h.state().signals_rect.expect("the signal list is drawn");
    assert!(list.height() > 300.0, "the open status leaves the list its room: {list:?}");
    h.get_by_label("Show less of the status").click();
    let _ = h.run_ok();
    assert!(!h.state().settings.status_open);
    assert!(h.query_by_label("off").is_none());
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming), "{:?}", phase(h.state()));
    let _ = h.run_ok();
    assert!(h.query_by_label("streaming").is_some());
    assert!(h.query_by_label(&format!("VC 127.0.0.1 : {}", fake.port())).is_some(), "the controller, a virtual one on this PC");
    assert!(h.query_by_label("also connected: 192.0.2.27").is_some(), "the other program is named without opening the status");
    assert_eq!(h.query_all_by_label_contains("192.168.126.10").count(), 0, "the pendant is not");
    add_via_dialog(&mut h, 4002, "add");
    h.get_by_label("record").click();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    let _ = h.run_ok();
    assert!(h.query_all_by_label_contains(" KB").next().is_some() || h.query_all_by_label_contains(" MB").next().is_some(), "recording: its time and size");
    stop_recording(&h);
    assert!(wait(&mut h, 3000, |a| a.recorder.is_none()));
}

#[test]
fn escape_closes_a_signals_details() {
    let dir = temp_dir("escape");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().selected = Some(4002);
    let _ = h.run_ok();
    assert!(h.query_by_label("Close (Esc)").is_some(), "the details are open");
    h.key_press(egui::Key::Escape);
    let _ = h.run_ok();
    assert_eq!(h.state().selected, None);
    assert!(h.query_by_label("Close (Esc)").is_none());
    h.state_mut().selected = Some(4002);
    h.state_mut().open_add(4002);
    let _ = h.run_ok();
    assert_eq!(h.state().selected, None, "the details stay open beside the add dialog");
    h.key_press(egui::Key::Escape);
    let _ = h.run_ok();
    assert!(h.state().add.is_none(), "Esc left the add dialog open");
}

#[test]
fn the_light_theme_is_a_click_away_and_recolours_the_channels() {
    let dir = temp_dir("theme");
    let mut h = harness(&dir, AskPolicy::Remote);
    let key = |axis| spy_core::store::ChannelKey { signal: 4002, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(axis).unwrap() };
    assert!(h.state_mut().add_channels(vec![key(1), key(2)], false));
    let _ = h.run_ok();
    assert!(h.state().settings.dark, "dark by default (G48)");
    assert_eq!(h.state().chans[1].color, crate::theme::channel_color(1, true));
    menu(&mut h, "view", "dark");
    assert!(!h.state().settings.dark);
    assert_eq!(h.ctx.theme(), egui::Theme::Light, "the window is not light");
    assert_eq!(h.state().chans[1].color, crate::theme::channel_color(1, false), "a channel kept its dark colour on the light chart");
    menu(&mut h, "view", "dark");
    assert!(h.state().settings.dark && h.ctx.theme() == egui::Theme::Dark);
    assert_eq!(h.state().chans[1].color, crate::theme::channel_color(1, true));
}

fn chan(signal: u32, axis: u8) -> spy_core::store::ChannelKey {
    spy_core::store::ChannelKey { signal, unit: spy_core::request::MechUnit::new("ROB_1").unwrap(), axis: spy_core::request::Axis::new(axis).unwrap() }
}

fn quick_loss() -> Options {
    Options {
        ask: AskPolicy::Remote,
        find_vc: VcFinder::none(),
        vc_pause_patience: Duration::ZERO,
        stall_after: Duration::from_secs(1),
        probe_after: Duration::from_millis(300),
        handshake_timeout: Duration::from_secs(1),
        connect_timeout: Duration::from_secs(1),
        ladder: vec![Duration::from_millis(500), Duration::from_secs(1)],
        held_wait: Duration::from_secs(3),
        held_poll: Duration::from_millis(300),
        recovery_retry: Duration::from_millis(300),
        recovery_handshake: Duration::from_millis(500),
        recovery_for: Duration::from_secs(4),
        ..Options::default()
    }
}

#[test]
fn an_old_number_is_struck_and_said_old_while_reconnecting_and_once_stopped() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("old-number");
    let mut h = harness_with(&dir, quick_loss());
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 5027, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 50)));
    h.state_mut().dashboard = true;
    let _ = h.run_ok();
    assert!(h.query_by_label("356.7").is_some());
    assert_eq!(h.query_all_by_label_contains("not the value now").count(), 0, "a live number called old");
    fake.cut_network(Duration::from_secs(10), Duration::from_secs(10));
    assert!(wait(&mut h, 8000, |a| matches!(phase(a), Phase::Reconnecting { .. })), "{:?}", phase(h.state()));
    let _ = h.run_ok();
    assert!(h.query_by_label("356.7").is_some(), "the last value is still shown");
    assert!(h.query_all_by_label_contains("not the value now").next().is_some(), "reconnecting, the old number read as now");
    fake.with(|b| b.system_id = "{11111111-2222-4333-8444-555555555555}".into());
    assert!(wait(&mut h, 20000, |a| matches!(phase(a), Phase::Stopped { .. })), "{:?}", phase(h.state()));
    let _ = h.run_ok();
    assert!(h.query_by_label("356.7").is_some());
    assert!(h.query_all_by_label_contains("Offline: last value").next().is_some(), "stopped, the old number read as now");
    h.state_mut().dashboard = false;
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert!(h.query_all_by_label_contains(" old").next().is_some(), "the channel's row does not say its number is old");
}

#[test]
fn a_save_last_still_writing_when_the_window_closes_is_finished() {
    let dir = temp_dir("save-at-close");
    let mut h = harness(&dir, AskPolicy::Remote);
    let keys: Vec<spy_core::store::ChannelKey> = (1..=4).map(|a| chan(4002, a)).collect();
    assert!(h.state_mut().add_channels(keys.clone(), false));
    let store = h.state().session.store().clone();
    for k in &keys {
        let ch = store.channel(k, 4.0);
        let mut r = ch.lock();
        for i in 0..140_000i64 {
            r.push(1_000 + 4 * i, i as f64);
        }
    }
    h.state_mut().settings.snapshot_s = 600.0;
    h.state_mut().save_last();
    assert!(h.state().snapshot_job.is_some());
    h.state_mut().shutdown();
    let listed = spy_core::recording::list(&dir.join("recordings"));
    assert_eq!(listed.len(), 1, "the save was cut off by closing the window");
    assert!(listed[0].1.complete && listed[0].1.rows_written == 560_000, "{} rows, complete {}", listed[0].1.rows_written, listed[0].1.complete);
}

#[test]
fn a_scale_set_on_one_units_chart_leaves_the_other_units_chart_alone() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("scale-units");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(h.state_mut().add_channels((0..6).map(|n| chan(6000 + n, 1)).collect(), true));
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 20)));
    h.state_mut().chans[1].radians = true;
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert_eq!(h.state().lanes(&[true; 6]).len(), 2, "degrees and radians, two charts");
    rows(&h)[1].click();
    let _ = h.run_ok();
    h.get_by_label("fixed").click();
    let _ = h.run_ok();
    let a = h.state();
    assert!(matches!(a.chans[1].scale, crate::charts::Scale::Fixed { .. }), "{:?}", a.chans[1].scale);
    for (i, c) in a.chans.iter().enumerate().filter(|(i, _)| *i != 1) {
        assert_eq!(c.scale, crate::charts::Scale::default(), "the radians chart's scale went to the degrees chart's J{}", i + 1);
    }
}

#[test]
fn the_xy_plot_keeps_up_behind_the_dashboard() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("xy-dashboard");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(h.state_mut().add_channels(vec![chan(4000, 1), chan(6000, 1)], false));
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 50)));
    h.state_mut().toggle_xy();
    assert!(wait(&mut h, 3000, |a| xy_pairs(a).is_some()));
    h.state_mut().dashboard = true;
    let _ = h.run_ok();
    let before = h.state().view_ms.expect("a stretch in view").1;
    let end = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < end {
        let _ = h.run_ok();
        std::thread::sleep(Duration::from_millis(50));
    }
    let after = h.state().view_ms.unwrap().1;
    assert!(after - before >= 1000, "the XY plot and Compare froze at the switch: {} ms on", after - before);
}

#[test]
fn crowded_cards_at_the_smallest_window_hold_their_own() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("crowded");
    let size = (900.0, 560.0);
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    let keys: Vec<spy_core::store::ChannelKey> = (1..=6).map(|a| chan(4002, a)).chain((1..=6).map(|a| chan(4000, a))).collect();
    assert!(h.state_mut().add_channels(keys, false));
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 12 && a.session.status().channels.iter().all(|c| c.samples > 50)));
    h.state_mut().dashboard = true;
    fake.with(|b| {
        b.mute.insert(4002);
    });
    assert!(wait(&mut h, 8000, |a| a.session.status().channels.iter().filter(|c| c.stale).count() == 6));
    let _ = h.run_ok();
    let _ = h.run_ok();
    let notes: Vec<egui::Rect> = h.query_all_by_label_contains("not the value now").map(|n| n.rect()).collect();
    assert_eq!(notes.len(), 6, "a stale card says so");
    let heads: Vec<egui::Rect> = h.query_all_by_label_contains("4002 · ").chain(h.query_all_by_label_contains("4000 · ")).map(|n| n.rect()).collect();
    assert_eq!(heads.len(), 12);
    for n in &notes {
        assert!(n.right() <= size.0, "{n:?} runs past the window");
        for hd in heads.iter().filter(|hd| hd.top() > n.top() && hd.x_range().intersects(n.x_range())) {
            assert!(hd.top() - n.bottom() >= 36.0, "the stale line at {n:?} spills out of its card toward {hd:?}");
        }
    }
    let words: Vec<egui::Rect> = h.query_all_by_label("stale").chain(h.query_all_by_label("live")).map(|n| n.rect()).collect();
    assert_eq!(words.len(), 12, "each card's state word");
    let bar = h.ctx.global_style().spacing.scroll.allocated_width();
    let inside = size.0 - 8.0 - 10.0 - bar - 16.0;
    let right = words.iter().map(|r| r.right()).fold(0.0, f32::max);
    assert!(right <= inside + 0.5, "the right column runs under the scroll bar: its state word ends at {right}, the cards' room at {inside}");
    for w in &words {
        let head = heads.iter().filter(|hd| hd.left() < w.left() && (hd.top() - w.top()).abs() < 40.0).min_by(|a, b| (w.left() - a.left()).total_cmp(&(w.left() - b.left()))).expect("a state word with no heading beside it");
        assert!((w.center().y - head.center().y).abs() <= 2.0, "a card's state word at {w:?} is not level with its heading at {head:?}");
    }
}

#[test]
fn stopping_a_recording_never_holds_the_window() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("stop-later");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    h.state_mut().toggle_recording();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    std::thread::sleep(Duration::from_millis(400));
    let rec = h.state().recorder.as_ref().unwrap().status().dir;
    #[cfg(windows)]
    let lock = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(1).open(rec.join("recording.json")).unwrap()
    };
    let t0 = Instant::now();
    h.state_mut().toggle_recording();
    assert!(t0.elapsed() < Duration::from_millis(500), "the window waited {:?} on the disk", t0.elapsed());
    assert!(h.state().recorder.is_none() && h.state().stopping.len() == 1);
    #[cfg(windows)]
    drop(lock);
    assert!(wait(&mut h, 8000, |a| a.stopping.is_empty()));
    assert!(h.state().toasts.iter().any(|t| t.text.starts_with("Recorded ")), "{:?}", h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    assert!(spy_core::recording::read_meta(&rec).unwrap().complete);
}

#[test]
fn the_recordings_folder_is_chosen_in_the_window() {
    let dir = temp_dir("rec-folder");
    let mut h = harness(&dir, AskPolicy::Remote);
    menu(&mut h, "file", "recordings folder...");
    assert!(h.state().show_record_dir);
    let target = dir.join("elsewhere");
    set_value(&h, "Recordings folder path", target.to_str().unwrap());
    let _ = h.run_ok();
    h.get_by_label("use this folder").click();
    let _ = h.run_ok();
    assert_eq!(h.state().settings.record_dir.as_deref(), Some(target.as_path()));
    assert!(target.is_dir());
    assert!(!h.state().show_record_dir, "the window stays open once its folder is taken");
    menu(&mut h, "file", "recordings folder...");
    std::fs::write(dir.join("a file"), b"x").unwrap();
    set_value(&h, "Recordings folder path", dir.join("a file").to_str().unwrap());
    let _ = h.run_ok();
    h.get_by_label("use this folder").click();
    let _ = h.run_ok();
    assert_eq!(h.state().settings.record_dir.as_deref(), Some(target.as_path()), "a file taken for a folder");
    assert!(h.state().show_record_dir, "a refused folder closed the window");
    h.get_by_label("back to Documents\\TestSignals").click();
    let _ = h.run_ok();
    assert_eq!(h.state().settings.record_dir, None);
}

#[test]
fn keys_never_act_behind_a_dialog() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("keys-dialog");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    h.state_mut().open_add(4000);
    let _ = h.run_ok();
    h.key_press(egui::Key::Space);
    let _ = h.run_ok();
    h.key_press(egui::Key::M);
    let _ = h.run_ok();
    assert!(h.state().paused_at.is_none(), "Space paused the charts behind the add dialog");
    assert!(h.state().markers.is_empty(), "M put a marker down behind the add dialog");
    h.state_mut().add = None;
    let _ = h.run_ok();
    h.key_press(egui::Key::Space);
    let _ = h.run_ok();
    assert!(h.state().paused_at.is_some(), "with the dialog gone Space pauses");
}

#[test]
fn the_channel_count_keeps_derived_values_apart() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("count");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(h.state_mut().add_derived(spy_core::derived::Derived::Sag { link: chan(5027, 1), plateau_v: None }));
    let _ = h.run_ok();
    assert!(h.query_by_label("1 of 12 · 1 derived").is_some(), "a derived value counted as a channel");
    assert_eq!(crate::channels::count_text(12, 0), "12 of 12");
}

#[test]
fn all_six_axes_need_room_only_for_those_missing() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("six-missing");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    let keys: Vec<spy_core::store::ChannelKey> = (1..=4).map(|a| chan(4002, a)).chain((1..=4).map(|a| chan(4000, a))).collect();
    assert!(h.state_mut().add_channels(keys, false));
    h.state_mut().open_add(4002);
    let _ = h.run_ok();
    assert!(h.query_by_label_contains("4 of 12 channels free").is_some());
    h.get_by_label("add all six axes").click();
    let _ = h.run_ok();
    assert_eq!(h.state().chans.len(), 10, "two were missing and four free, yet the button was off");
}

#[test]
fn remove_all_asks_first() {
    let dir = temp_dir("remove-all");
    let mut h = harness(&dir, AskPolicy::Remote);
    assert!(h.state_mut().add_channels(vec![chan(4002, 1), chan(4002, 2)], false));
    let _ = h.run_ok();
    h.get_by_label("remove all").click();
    let _ = h.run_ok();
    assert_eq!(h.state().chans.len(), 2, "removed without asking");
    assert!(h.query_by_label("Remove all 2 channels?").is_some());
    h.get_by_label("cancel").click();
    let _ = h.run_ok();
    assert_eq!(h.state().chans.len(), 2);
    assert!(!h.state().confirm_remove_all);
    h.get_by_label("remove all").click();
    let _ = h.run_ok();
    h.get_by_label("remove them all").click();
    let _ = h.run_ok();
    assert!(h.state().chans.is_empty());
}

#[test]
fn a_recording_being_made_is_not_called_cut_short() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("still-recording");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    h.state_mut().toggle_recording();
    assert!(wait(&mut h, 2000, |a| a.recorder.is_some()));
    std::thread::sleep(Duration::from_millis(500));
    h.state_mut().show_recordings = true;
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert!(h.query_by_label("still recording").is_some(), "the recording running now is not said to be running");
    assert!(h.query_by_label("cut short").is_none(), "a recording being made called cut short");
    h.state_mut().toggle_recording();
}

#[test]
fn a_review_reads_its_numbers_to_the_same_decimals_as_live() {
    let dir = temp_dir("review-decimals");
    let d = dir.join("recordings").join("duty");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("recording.json"),
        r#"{"format": "abb-signal-spy-recording", "version": 2, "kind": "full", "app": "t", "started_utc": "2026-09-27T10:00:00.000Z", "complete": true, "controller": "t",
            "channels": [{"id": "5020/ROB_1/J2", "signal": 5020, "unit": "ROB_1", "axis": 2, "name": "a", "units": "0..1", "sample_ms": 4.0},
                         {"id": "5021/ROB_1/J2", "signal": 5021, "unit": "ROB_1", "axis": 2, "name": "b", "units": "0..1", "sample_ms": 4.0},
                         {"id": "5022/ROB_1/J2", "signal": 5022, "unit": "ROB_1", "axis": 2, "name": "c", "units": "0..1", "sample_ms": 4.0},
                         {"id": "4002/ROB_1/J1", "signal": 4002, "unit": "ROB_1", "axis": 1, "name": "Torque", "units": "Nm", "sample_ms": 4.0}],
            "anchors": [{"controller_ms": 1000, "utc": "2026-09-27T10:00:00.000Z", "row": 0}], "rows_written": 0, "samples_lost": 0,
            "derived": [{"kind": "duty_sum", "legs": [{"signal": 5020, "unit": "ROB_1", "axis": 2}, {"signal": 5021, "unit": "ROB_1", "axis": 2}, {"signal": 5022, "unit": "ROB_1", "axis": 2}]}]}"#,
    )
    .unwrap();
    let mut csv = String::from("controller_ms,channel,value\n");
    for t in (1000..1400).step_by(4) {
        for leg in ["5020", "5021", "5022"] {
            csv += &format!("{t},{leg}/ROB_1/J2,0.5\n");
        }
        csv += &format!("{t},4002/ROB_1/J1,101\n");
    }
    std::fs::write(d.join("data.csv"), csv).unwrap();
    let mut h = harness(&dir, AskPolicy::Remote);
    assert!(h.state_mut().add_channels(vec![chan(4002, 1)], false));
    h.state_mut().chans[0].decimals = Some(3);
    h.state_mut().open_recording(d.clone());
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    let _ = h.run_ok();
    assert!(h.query_all_by_label("1.500").next().is_some(), "the duty sum's mean read to six digits, live reads 1.500");
    assert!(h.query_all_by_label("1.50000").next().is_none());
    assert!(h.query_all_by_label("101.000").next().is_some(), "the channel's own three decimals left out of the review");
}

#[test]
fn a_double_click_on_a_chart_leaves_cursor_a_where_it_was() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("double-cursor");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    add_via_dialog(&mut h, 4002, "add");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 100)));
    h.state_mut().toggle_pause();
    h.state_mut().cursors_on = true;
    let _ = h.run_ok();
    let tr = h.state().lane_transforms[0];
    let x0 = tr.bounds().min()[0] + (tr.bounds().max()[0] - tr.bounds().min()[0]) * 0.25;
    h.state_mut().cursor_a = Some(x0);
    let pos = tr.position_from_point(&egui_plot::PlotPoint::new(tr.bounds().min()[0] + (tr.bounds().max()[0] - tr.bounds().min()[0]) * 0.75, (tr.bounds().min()[1] + tr.bounds().max()[1]) / 2.0));
    double_click(&mut h, pos);
    assert_eq!(h.state().cursor_a, Some(x0), "the double-click that goes back moved cursor A");
}

#[test]
fn the_stale_shading_is_no_entry_in_a_charts_legend() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("stale-legend");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(h.state_mut().add_channels(vec![chan(6000, 1), chan(6001, 1)], true));
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 50)));
    fake.with(|b| {
        b.mute.insert(6001);
    });
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().any(|c| c.stale)));
    let _ = h.run_ok();
    let _ = h.run_ok();
    let entries = legend(&h);
    assert_eq!(entries.len(), 2, "{entries:?}");
}

#[test]
fn a_target_pasted_by_mistake_is_not_echoed_whole() {
    let dir = temp_dir("target-paste");
    let mut h = harness(&dir, AskPolicy::Remote);
    assert!(h.state_mut().add_derived(spy_core::derived::Derived::Turn { angle: chan(5138, 1), target_deg: None }));
    h.state_mut().derived[0].target_text = "clipboard ".repeat(1000);
    h.state_mut().set_target(0);
    let said = h.state().toasts.last().map(|t| t.text.clone()).unwrap_or_default();
    assert!(said.contains("is not an angle") && said.chars().count() < 120, "{} characters said", said.chars().count());
}

#[test]
fn a_typed_robot_joins_the_list_once_the_controller_takes_it() {
    let mut b = Behaviour::default();
    b.units.insert("STN_1".into(), 2);
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("units-learned");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    let units0 = h.state().settings.units.clone();
    for (typed, signal) in [("rob_2", 4002), ("ROB_9", 4000), ("STN_1", 4003)] {
        h.state_mut().open_add(signal);
        let _ = h.run_ok();
        h.state_mut().add.as_mut().unwrap().unit = typed.into();
        let _ = h.run_ok();
        h.get_by_label("add").click();
        let _ = h.run_ok();
    }
    assert!(h.state().chans.iter().any(|c| c.key.unit.as_str() == "ROB_2"), "rob_2 is ROB_2, the list's own spelling");
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| !matches!(c.state, spy_core::session::ChannelState::Waiting | spy_core::session::ChannelState::Defining))));
    let _ = h.run_ok();
    let units = h.state().settings.units.clone();
    assert!(!units.iter().any(|u| u == "rob_2" || u == "ROB_9"), "a typo or a refused unit kept for good: {units:?}");
    assert!(units.iter().any(|u| u == "STN_1"), "a unit the controller took is not offered next time: {units:?}");
    assert_eq!(units.len(), units0.len() + 1);
}

#[test]
fn a_memory_refusal_last_time_is_said_as_that() {
    let dir = temp_dir("oom-said");
    let mut t = crate::oom::Text::new();
    crate::oom::crash_note(&mut t, 4096, &crate::oom::Utc { year: 2026, month: 10, day: 6, hour: 1, minute: 2, second: 3, ms: 4 });
    std::fs::write(dir.join("crash.txt"), t.bytes()).unwrap();
    let h = harness(&dir, AskPolicy::Remote);
    let said: Vec<&String> = h.state().toasts.iter().map(|t| &t.text).collect();
    assert!(said.iter().any(|t| t.contains("refused it memory")), "{said:?}");
    assert!(!said.iter().any(|t| t.contains("internal error")), "a memory refusal called an internal error: {said:?}");
}

#[test]
fn the_about_window_credits_the_face_on_the_screen() {
    let dir = temp_dir("about");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().show_about = true;
    let _ = h.run_ok();
    assert!(h.query_all_by_label_contains("IBM Plex Sans").next().is_some());
    assert!(h.query_all_by_label_contains("Copyright © 2017 IBM Corp. with Reserved Font Name \"Plex\"").next().is_some());
    assert!(h.query_all_by_label_contains("Atkinson").next().is_none(), "a face the program no longer has is credited");
    assert!(h.query_all_by_label_contains("Ubuntu Light").next().is_some());
}

#[test]
fn the_controller_bar_fits_the_smallest_window() {
    let dir = temp_dir("bar-narrow");
    let size = (900.0, 560.0);
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
    assert!(h.state_mut().add_channels(vec![chan(4002, 1)], false));
    let _ = h.run_ok();
    let _ = h.run_ok();
    let slow = h.get_by_label("slow log").rect();
    let dash = h.get_by_label("live dashboard").rect();
    let save = h.get_by(|n| name_of(n).starts_with("save last")).rect();
    for (what, r) in [("slow log", slow), ("live dashboard", dash), ("save last", save)] {
        assert!(r.right() <= size.0 && r.left() >= 0.0, "{what} at {r:?} is cut off");
    }
    assert!(!dash.intersects(slow) && !dash.intersects(save), "the dashboard button lies over the recording buttons");
}

#[test]
fn the_signal_list_opens_wide_where_there_is_room_and_leaves_the_charts_theirs() {
    for (size, list_at_least, list_at_most) in [((1366.0, 768.0), 388.0, 400.0), ((900.0, 560.0), 262.0, 278.0)] {
        let dir = temp_dir("list-width");
        let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
        let _ = h.run_ok();
        let charts = h.state().charts_rect.expect("the charts are drawn");
        let list = charts.left();
        assert!(list >= list_at_least && list <= list_at_most, "at {size:?} the signal list opens {list} px wide, not {list_at_least}-{list_at_most}");
    }
}

#[test]
fn the_charts_tools_stay_inside_the_charts_paused_full_height_with_cursors() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    for size in [(1366.0, 700.0), (900.0, 560.0)] {
        let dir = temp_dir("tools-fit");
        let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
        connect(&mut h, &fake);
        assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
        assert!(h.state_mut().add_channels(vec![chan(4002, 1), chan(4000, 1)], false));
        assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 2 && a.session.status().channels.iter().all(|c| c.samples > 30)));
        let lane = (h.state().chans[0].lane, "Nm".to_string());
        h.state_mut().expanded = Some(lane);
        h.state_mut().toggle_pause();
        h.state_mut().cursors_on = true;
        let _ = h.run_ok();
        let x = h.state().lane_transforms.first().map(|t| t.bounds().max()[0]).unwrap_or(0.0);
        h.state_mut().cursor_a = Some(x - 6.0);
        h.state_mut().cursor_b = Some(x - 2.5);
        let _ = h.run_ok();
        let _ = h.run_ok();
        let charts = h.state().charts_rect.expect("the charts are drawn");
        let channels_left = h.get_by_label("reset all min/max").rect().left() - 10.0;
        for name in ["go live", "cursors", "clear cursors", "marker", "save", "xy plot", "show all charts", "Zoom in the vertical scale", "Zoom out the vertical scale", "Back to all the charts"] {
            let r = h.get_by(|n| name_of(n) == name && n.role() == egui::accesskit::Role::Button).rect();
            assert!(r.left() >= charts.left() - 0.5 && r.right() <= channels_left, "at {size:?}, {name} at {r:?} runs under the channels panel, which starts at {channels_left}");
        }
        h.state_mut().session.disconnect();
    }
}

#[test]
fn the_channels_panel_keeps_its_width_and_its_header_reads_clean_whatever_the_rows_say() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    for size in [(1366.0, 768.0), (900.0, 560.0)] {
        let dir = temp_dir("channels-width");
        let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
        connect(&mut h, &fake);
        assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
        assert!(h.state_mut().add_channels(vec![chan(4002, 1), chan(4001, 2), chan(4000, 3)], false));
        assert!(h.state_mut().add_derived(spy_core::derived::Derived::Turn { angle: chan(4000, 3), target_deg: Some(90.0) }));
        assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 30)));
        let _ = h.run_ok();
        let left_live = h.get_by_label("reset all min/max").rect().left();
        let count = h.query_all_by_label_contains("3 of 12").next().expect("the channel count").rect();
        if let Some(hint) = h.query_by_label("click for options") {
            assert!(!hint.rect().intersects(count), "at {size:?} the count {count:?} and 'click for options' {:?} overlap", hint.rect());
        }
        h.state_mut().session.disconnect();
        assert!(wait(&mut h, 3000, |a| phase(a) == Phase::Idle));
        let _ = h.run_ok();
        let _ = h.run_ok();
        let left_down = h.get_by_label("reset all min/max").rect().left();
        assert!((left_down - left_live).abs() < 2.0, "at {size:?} the channels panel grew from {left_live} to {left_down} once the rows went old");
        let mut csv = String::from("controller_ms,channel,value
");
        for t in (1000..2000).step_by(4) {
            csv += &format!("{t},5005/ROB_1/J2,1
{t},4002/ROB_1/J1,2
");
        }
        let rec = recording_on_disk(&dir, "with a long controller name", "full", "a label long enough to need more room than a narrow panel has", &csv);
        h.state_mut().open_recording(rec);
        assert!(wait(&mut h, 5000, |a| a.review.is_some()));
        if let Some(rs) = &mut h.state_mut().review {
            rs.cursors_on = true;
            rs.cursor_a = Some(0.2);
        }
        let _ = h.run_ok();
        let _ = h.run_ok();
        h.state_mut().review = None;
        let _ = h.run_ok();
        let _ = h.run_ok();
        let left_after = h.get_by_label("reset all min/max").rect().left();
        assert!((left_after - left_live).abs() < 2.0, "at {size:?} a review left the channels panel at {left_after}, from {left_live}");
        let charts = h.state().charts_rect.expect("the charts are drawn");
        assert!(charts.width() >= size.0 * 0.33, "at {size:?} the charts keep only {} px", charts.width());
    }
}

#[test]
fn a_long_message_in_the_footer_leaves_its_buttons_whole() {
    for size in [(1366.0, 768.0), (900.0, 560.0)] {
        let dir = temp_dir("footer");
        let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
        let folder = dir.join("recordings").join("a recording folder with a long name, 2026-10-06_09-19-43");
        h.state_mut().last_folder = Some(folder.clone());
        h.state_mut().log.info(format!("Saved 120000 samples in view to {}", folder.join("view.csv").display()));
        let _ = h.run_ok();
        let _ = h.run_ok();
        let open = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "open the folder").rect();
        let messages = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n).starts_with("messages")).rect();
        let text = h.query_all_by_label_contains("Saved 120000 samples").next().expect("the message shows").rect();
        for (what, r) in [("open the folder", open), ("messages", messages)] {
            assert!(r.left() >= 0.0 && r.right() <= size.0, "at {size:?} {what} at {r:?} is off the window");
            assert!(!r.intersects(text.shrink(0.5)), "at {size:?} the message {text:?} runs under {what} {r:?}");
        }
        assert!(!open.intersects(messages), "at {size:?} the footer's buttons overlap");
    }
}

#[test]
fn a_charts_header_never_draws_its_tags_under_its_buttons() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    for size in [(1366.0, 768.0), (900.0, 560.0)] {
        let dir = temp_dir("lane-head");
        let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
        connect(&mut h, &fake);
        assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
        assert!(h.state_mut().add_channels(vec![chan(4002, 2)], false));
        assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 30)));
        h.state_mut().chans[0].smooth_ms = 100;
        let lane = (h.state().chans[0].lane, "Nm".to_string());
        h.state_mut().lane_zoom.insert(lane, (-50.0, 50.0));
        let newest = h.state().session.store().newest().unwrap_or(0);
        h.state_mut().markers.push(crate::app::Marker { t_ms: newest, label: "a very long label someone typed for the newest marker in view".into() });
        let _ = h.run_ok();
        let _ = h.run_ok();
        let buttons: Vec<egui::Rect> = ["Zoom in the vertical scale", "Zoom out the vertical scale", "Fill the middle with this chart"].iter().map(|b| h.get_by_label(b).rect()).collect();
        let mut parts: Vec<(String, egui::Rect)> = h.query_all_by_label_contains("4002 \u{b7} Torque").map(|n| ("title".to_string(), n.rect())).filter(|(_, r)| r.top() > 150.0 && r.bottom() < buttons[0].bottom() + 10.0).collect();
        for tag in ["scale zoomed", "smoothed 100 ms"] {
            parts.extend(h.query_all_by_label(tag).map(|n| (tag.to_string(), n.rect())));
        }
        parts.extend(h.query_all_by_label_contains("a very long label").map(|n| ("marker".to_string(), n.rect())));
        let charts = h.state().charts_rect.expect("the charts are drawn");
        let left = h.state().signals_rect.map_or(charts.left(), |l| l.right().max(charts.left()));
        assert!(parts.iter().any(|(w, _)| w == "scale zoomed"), "at {size:?} the zoomed chart lost its way back");
        for (i, (what, r)) in parts.iter().enumerate() {
            assert!(r.left() >= left, "at {size:?} the {what} {r:?} is pushed off the charts' left edge {left}");
            for b in &buttons {
                assert!(!r.intersects(b.shrink(0.5)), "at {size:?} the {what} {r:?} lies under a button {b:?}");
            }
            for (other, o) in parts.iter().skip(i + 1) {
                assert!(!r.shrink(0.5).intersects(o.shrink(0.5)), "at {size:?} the {what} {r:?} and the {other} {o:?} overlap");
            }
        }
        h.state_mut().session.disconnect();
    }
}

#[test]
fn a_reviewed_charts_header_keeps_its_chip_in_view() {
    for size in [(1366.0, 768.0), (900.0, 560.0)] {
        let dir = temp_dir("review-head");
        let mut csv = String::from("controller_ms,channel,value
");
        for t in (1000..2000).step_by(4) {
            csv += &format!("{t},5005/ROB_1/J2,1
{t},4002/ROB_1/J1,2
");
        }
        let rec = recording_on_disk(&dir, "r", "full", "", &csv);
        let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
        h.state_mut().open_recording(rec);
        assert!(wait(&mut h, 5000, |a| a.review.is_some()));
        let _ = h.run_ok();
        let lane = h.state().review.as_ref().and_then(|r| r.review.channels.iter().find(|c| !c.v.is_empty() && c.key.as_ref().is_some_and(|k| k.signal == 5005)).map(|c| (c.key.as_ref().map_or(0, |k| k.signal), crate::review_view::display_of(c).0))).expect("a channel");
        h.state_mut().review.as_mut().unwrap().zoom.insert(lane, (-1.0, 1.0));
        let _ = h.run_ok();
        let _ = h.run_ok();
        let chip = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "scale zoomed").rect();
        let right = h.get_by_label("close the recording").rect().right().max(0.0);
        let channels_left = size.0 - crate::app::channels_opening(size.0);
        assert!(chip.left() > right && chip.right() <= channels_left, "at {size:?} the chip {chip:?} is off the charts (between {right} and {channels_left})");
    }
}

#[test]
fn every_dialog_fits_the_smallest_window_with_its_buttons_reachable() {
    let size = (900.0, 560.0);
    let dir = temp_dir("dialogs-fit");
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
    let inside = |r: egui::Rect| r.top() >= -0.5 && r.bottom() <= size.1 + 0.5 && r.left() >= -0.5 && r.right() <= size.0 + 0.5;
    h.state_mut().note_edit = Some(crate::notes::Edit { signal: 4002, draft: Default::default() });
    let _ = h.run_ok();
    let _ = h.run_ok();
    for b in ["save notes", "cancel"] {
        let r = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == b).rect();
        assert!(inside(r), "the notes editor's {b} at {r:?} is off the window");
    }
    let head = h.query_all_by_label_contains("notes on").next().expect("the editor's heading").rect();
    assert!(inside(head), "the notes editor's heading at {head:?} is off the window");
    h.state_mut().note_edit = None;
    let _ = h.run_ok();
    for (open, title) in [(0, "quick guide"), (1, "about ABB Signal Spy"), (2, "connection details")] {
        match open {
            0 => h.state_mut().show_guide = true,
            1 => h.state_mut().show_about = true,
            _ => h.state_mut().show_diag = true,
        }
        let _ = h.run_ok();
        let _ = h.run_ok();
        let t = h.query_all_by_label(title).next().unwrap_or_else(|| panic!("the {title} window")).rect();
        assert!(inside(t), "the {title} window's title at {t:?} is off the window");
        let all: Vec<egui::Rect> = h.query_all_by(|n| n.role() == egui::accesskit::Role::Window).map(|n| n.rect()).collect();
        for w in all {
            assert!(w.bottom() <= size.1 + 0.5, "the {title} window runs to {} on a {} px window", w.bottom(), size.1);
        }
        h.state_mut().show_guide = false;
        h.state_mut().show_about = false;
        h.state_mut().show_diag = false;
        let _ = h.run_ok();
    }
}

#[test]
fn enter_in_the_address_or_port_connects() {
    use egui::accesskit::Role;
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("enter-connects");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().host_input = "127.0.0.1".into();
    h.state_mut().port_input = String::new();
    let _ = h.run_ok();
    type_into(&mut h, Role::TextInput, "Controller port", &fake.port().to_string());
    h.key_press(egui::Key::Enter);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming), "Enter in the port field did not connect: {:?}", phase(h.state()));
}

#[test]
fn esc_closes_the_newest_window_first_then_the_options_then_a_full_height_chart() {
    let dir = temp_dir("esc-stack");
    let mut h = harness(&dir, AskPolicy::Remote);
    assert!(h.state_mut().add_channels(vec![chan(4002, 1)], false));
    h.state_mut().options_for = Some(chan(4002, 1).id());
    h.state_mut().expanded = Some((h.state().chans[0].lane, "Nm".to_string()));
    h.state_mut().show_about = true;
    let _ = h.run_ok();
    h.state_mut().show_diag = true;
    let _ = h.run_ok();
    let esc = |h: &mut Harness<'static, SpyApp>| {
        h.key_press(egui::Key::Escape);
        let _ = h.run_ok();
    };
    h.get_all_by_label("view").next().expect("the view menu").click();
    let _ = h.run_ok();
    assert!(egui::Popup::is_any_open(&h.ctx), "the view menu opens");
    esc(&mut h);
    assert!(!egui::Popup::is_any_open(&h.ctx), "Esc closes the menu");
    assert!(h.state().show_diag && h.state().show_about, "the Esc that closed a menu also closed a window");
    esc(&mut h);
    assert!(!h.state().show_diag && h.state().show_about, "the newest window goes first");
    esc(&mut h);
    assert!(!h.state().show_about);
    assert!(h.state().options_for.is_some());
    esc(&mut h);
    assert!(h.state().options_for.is_none(), "then the channel's options");
    assert!(h.state().expanded.is_some());
    esc(&mut h);
    assert!(h.state().expanded.is_none(), "then the chart filling the middle");
}

#[test]
fn esc_cancels_the_reset_question() {
    let dir = temp_dir("esc-reset");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().confirm_reset = true;
    let _ = h.run_ok();
    assert!(h.query_by_label("reset InfoStream?").is_some());
    h.key_press(egui::Key::Escape);
    let _ = h.run_ok();
    assert!(!h.state().confirm_reset, "Esc left the reset question open");
}

#[test]
fn a_typed_folder_is_taken_with_enter_and_its_window_closes() {
    use egui::accesskit::Role;
    let dir = temp_dir("enter-folder");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().show_record_dir = true;
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert!(h.get_by_role_and_label(Role::TextInput, "Recordings folder path").is_focused(), "the cursor is not in the folder field");
    let target = dir.join("elsewhere");
    h.get_by_role_and_label(Role::TextInput, "Recordings folder path").type_text(&target.display().to_string());
    let _ = h.run_ok();
    h.key_press(egui::Key::Enter);
    let _ = h.run_ok();
    assert_eq!(h.state().settings.record_dir.as_deref(), Some(target.as_path()));
    assert!(!h.state().show_record_dir, "the window stays open after its folder is taken");
}

#[test]
fn loading_a_catalogue_file_starts_in_its_path_field() {
    use egui::accesskit::Role;
    let dir = temp_dir("catalogue-focus");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.get_by_label("catalogue").click();
    let _ = h.run_ok();
    h.get_by_label("load a catalogue file...").click();
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert!(h.get_by_role_and_label(Role::TextInput, "Catalogue file").is_focused(), "the cursor is not in the path field");
}

#[test]
fn a_toast_lasts_by_its_weight_holds_under_the_pointer_and_closes_with_a_click() {
    let dir = temp_dir("toasts-life");
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, (1366.0, 768.0));
    h.state_mut().toast(spy_core::log::Level::Error, "an error worth reading");
    h.state_mut().toast(spy_core::log::Level::Info, "a passing note");
    let _ = h.run_ok();
    let read = Instant::now() - Duration::from_secs(5);
    for t in &mut h.state_mut().toasts {
        t.shown = Some(read);
    }
    let _ = h.run_ok();
    assert_eq!(h.state().toasts.len(), 2, "a note went before 5 s, too soon to read it");
    let aged = Instant::now() - Duration::from_secs(7);
    for t in &mut h.state_mut().toasts {
        t.shown = Some(aged);
    }
    let _ = h.run_ok();
    let texts: Vec<String> = h.state().toasts.iter().map(|t| t.text.clone()).collect();
    assert_eq!(texts, ["an error worth reading"], "after 7 s an error stays and a note goes");
    let at = h.get_by_label("an error worth reading").rect().center();
    h.hover_at(at);
    let _ = h.run_ok();
    for t in &mut h.state_mut().toasts {
        t.shown = Some(Instant::now() - Duration::from_secs(60));
    }
    let _ = h.run_ok();
    assert_eq!(h.state().toasts.len(), 1, "a toast under the pointer went away");
    let bottom_buttons = h.query_by_label("remove all").map(|n| n.rect());
    let toast = h.get_by_label("an error worth reading").rect();
    if let Some(b) = bottom_buttons {
        assert!(!toast.intersects(b), "the toast {toast:?} covers the channels' buttons {b:?}");
    }
    click_at(&mut h, at);
    assert!(h.state().toasts.is_empty(), "a click did not close the toast");
}

#[test]
fn a_kind_picked_inside_the_filters_leaves_the_filters_open() {
    let dir = temp_dir("filters-nested");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.get_by_label("filters").click();
    let _ = h.run_ok();
    assert!(h.query_by_label("favourites only").is_some(), "the filters open");
    let kind = h.get_by_label("drive / inverter").rect();
    click_at(&mut h, kind.center());
    assert_eq!(h.state().category.as_deref(), Some("drive / inverter"), "the kind was not taken");
    assert!(h.query_by_label("favourites only").is_some(), "picking a kind closed the filters");
}

#[test]
fn a_robot_picked_from_its_list_leaves_the_add_dialog_open() {
    let dir = temp_dir("add-unit-list");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().settings.units = vec!["ROB_1".into(), "ROB_2".into()];
    h.state_mut().open_add(4002);
    let _ = h.run_ok();
    h.get_by_label("Mechanical unit: the known ones").click();
    let _ = h.run_ok();
    let item = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "ROB_2").rect();
    click_at(&mut h, item.center());
    assert!(h.state().add.is_some(), "picking a robot closed the add dialog");
    assert_eq!(h.state().add.as_ref().map(|d| d.unit.as_str()), Some("ROB_2"));
}

#[test]
fn a_signal_looked_up_by_number_is_scrolled_into_view() {
    use egui::accesskit::Role;
    let dir = temp_dir("lookup-scroll");
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, (1366.0, 768.0));
    let _ = h.run_ok();
    type_into(&mut h, Role::TextInput, "Raw signal number", "7578");
    h.key_press(egui::Key::Enter);
    let _ = h.run_ok();
    let _ = h.run_ok();
    assert_eq!(h.state().selected, Some(7578));
    let list = h.state().signals_rect.expect("the list is drawn");
    let row = h.query_all_by(|n| name_of(n).starts_with("7578 ")).map(|n| n.rect()).find(|r| r.left() < list.right()).expect("the looked-up signal is not in view");
    assert!(list.contains_rect(row), "the row {row:?} is outside the list {list:?}");
}

#[test]
fn a_reviews_saved_picture_has_its_charts_in_it() {
    let dir = temp_dir("review-png");
    let rec = recording_on_disk(&dir, "r", "full", "", &full_csv());
    let mut h = Harness::builder().with_size((1366.0, 768.0)).with_max_steps(20).wgpu().build_eframe({
        let dir = dir.to_path_buf();
        move |cc| {
            let mut app = SpyApp::with_options(cc, dir.clone(), crate::net::Windows::none(), Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() });
            app.settings.record_dir = Some(dir.join("recordings"));
            app.show_guide = false;
            app
        }
    });
    h.state_mut().open_recording(rec.clone());
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    let _ = h.run_ok();
    save_menu(&mut h, "save png");
    let folder = dir.join("recordings");
    assert!(wait(&mut h, 10_000, |_| !files_ending(&folder, " charts.png").is_empty()), "no picture saved");
    let file = files_ending(&folder, " charts.png").remove(0);
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&file).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let px = info.color_type.samples();
    let colours: std::collections::HashSet<&[u8]> = buf[..info.buffer_size()].chunks(px).collect();
    assert!(colours.len() > 20, "the saved picture is blank: {} colours", colours.len());
}

#[test]
fn a_login_that_hangs_can_be_cancelled() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("rws-cancel");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().settings.rws_port = silent.local_addr().unwrap().port();
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    log_in(&mut h, "robotics");
    assert!(h.query_all_by_label_contains("Logging in to").next().is_some(), "the login is waiting");
    h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "cancel").click();
    let _ = h.run_ok();
    assert!(h.state().rws.is_none(), "the hanging login could not be cancelled");
    assert!(h.query_by_label("log in").is_some(), "the login form is back");
}

#[test]
fn compare_forgets_what_is_no_longer_charted() {
    let fake = FakeController::start(xy_signals()).unwrap();
    let dir = temp_dir("compare-removed");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    for n in [4001, 4002, 318] {
        add_via_dialog(&mut h, n, "add");
    }
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 3 && a.session.status().channels.iter().all(|c| c.samples > 100)));
    options(&mut h, 1, "compare...");
    assert!(wait(&mut h, 3000, |a| a.compare.as_ref().is_some_and(|c| c.result.as_ref().is_some_and(|r| r.rows.len() == 2))));
    h.state_mut().options_for = None;
    h.state_mut().chans.retain(|c| c.key.signal != 318);
    let _ = h.run_ok();
    let rows: Vec<String> = h.state().compare.as_ref().and_then(|c| c.result.as_ref()).map(|r| r.rows.iter().map(|x| x.id.clone()).collect()).unwrap_or_default();
    assert_eq!(rows, ["4001/ROB_1/J1"], "a removed channel stays in the results");
    h.state_mut().chans.retain(|c| c.key.signal != 4002);
    let _ = h.run_ok();
    assert!(h.state().compare.as_ref().is_some_and(|c| c.result.is_none()), "the results of a removed channel stay up");
    assert!(h.query_all_by_label_contains("no longer charted").next().is_some(), "and it is not said why");
}

#[test]
fn a_button_inside_a_derived_row_does_only_its_own_job() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("derived-row-buttons");
    let mut h = harness(&dir, AskPolicy::Remote);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(h.state_mut().add_channels(vec![chan(4000, 1)], false));
    assert!(h.state_mut().add_derived(spy_core::derived::Derived::Turn { angle: chan(4000, 1), target_deg: None }));
    let _ = h.run_ok();
    let _ = h.run_ok();
    let set = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "set").rect();
    click_at(&mut h, set.center());
    assert_eq!(h.state().options_for, None, "pressing set inside the row also opened its options");
}

#[test]
fn a_five_digit_port_fits_its_field() {
    let dir = temp_dir("port-width");
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().port_input = "65535".into();
    let _ = h.run_ok();
    let field = h.get_by_label("Controller port").rect();
    let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
    let digits = h.ctx.fonts_mut(|f| f.layout_no_wrap("65535".into(), font, egui::Color32::WHITE).size().x);
    assert!(field.width() >= digits + 20.0 + 2.0, "a virtual controller's port is cut off: the field is {} px for {digits} px of digits and 20 px of margin", field.width());
}

#[test]
fn a_manual_connect_after_following_a_restart_goes_where_it_was_told() {
    let mut old = FakeController::start(Behaviour::default()).unwrap();
    let ports = std::sync::Arc::new(std::sync::Mutex::new(vec![old.port()]));
    let found = ports.clone();
    let finder = VcFinder::new(move |timeout| {
        found.lock().unwrap().iter().filter_map(|&p| spy_core::discovery::hello(std::net::SocketAddr::from(([127, 0, 0, 1], p)), timeout).ok().map(|a| (p, a.system_id))).collect()
    });
    let dir = temp_dir("vcmoved-manual");
    let mut h = harness_with(&dir, Options { find_vc: finder, ladder: vec![Duration::from_millis(100), Duration::from_millis(200)], ..Options::default() });
    connect(&mut h, &old);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    let old_port = old.port();
    old.stop();
    ports.lock().unwrap().clear();
    assert!(wait(&mut h, 3000, |a| phase(a) != Phase::Streaming));
    let new = FakeController::start(Behaviour::default()).unwrap();
    ports.lock().unwrap().push(new.port());
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming && a.port_input == new.port().to_string()));
    h.get_by_label("disconnect").click();
    assert!(wait(&mut h, 3000, |a| phase(a) == Phase::Idle));
    h.state_mut().port_input = old_port.to_string();
    h.state_mut().toasts.clear();
    h.get_by_label("connect").click();
    for _ in 0..10 {
        let _ = h.run_ok();
        std::thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(h.state().port_input, old_port.to_string(), "an old restart rewrote the port typed for this connect");
    assert_eq!(h.state().toasts.iter().filter(|t| t.text.contains("The virtual controller restarted")).count(), 0, "the old restart said again");
}

#[test]
fn the_question_about_other_programs_asks_for_attention() {
    let b = Behaviour { extra_clients: vec!["192.0.2.27".into()], ..Behaviour::default() };
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("attention");
    let mut h = harness(&dir, AskPolicy::Always);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::AwaitingApproval));
    h.state_mut().attention_asked = false;
    h.state_mut().title.clear();
    let said = look_minimised(&mut h);
    assert!(said.iter().any(|c| matches!(c, egui::ViewportCommand::RequestUserAttention(_))), "{said:?}");
    assert!(said.iter().any(|c| matches!(c, egui::ViewportCommand::Title(t) if t.contains("WAITING FOR YOUR ANSWER"))), "{said:?}");
    assert!(!look_minimised(&mut h).iter().any(|c| matches!(c, egui::ViewportCommand::RequestUserAttention(_))), "asked again at every frame");
}

#[test]
fn a_turns_card_keeps_its_size_as_it_crosses_its_target() {
    let mut b = Behaviour::default();
    b.signals.insert(5138, SignalDef { source: SignalSource::float(|_| 1.0), sample_ms: 4.032 });
    let fake = FakeController::start(b).unwrap();
    let dir = temp_dir("turn-card");
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, (1366.0, 700.0));
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(h.state_mut().add_derived(spy_core::derived::Derived::Turn { angle: chan(5138, 1), target_deg: None }));
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.first().is_some_and(|c| c.samples > 20)));
    let height = |h: &mut Harness<'static, SpyApp>, target: &str, shown: &str| {
        h.state_mut().derived[0].target_text = target.into();
        h.state_mut().set_target(0);
        assert!(wait(h, 3000, |a| a.derived[0].live.lock().len() > 10));
        h.state_mut().dashboard = true;
        let _ = h.run_ok();
        let _ = h.run_ok();
        h.get_by_label(shown).rect().height()
    };
    let on = height(&mut h, "57.3", "ON TARGET");
    let off = height(&mut h, "60", "+2.704");
    assert_eq!(on, off, "the card's number changed size as the turn reached its target");
}

#[test]
fn a_double_click_on_a_reviewed_chart_leaves_cursor_a_where_it_was() {
    let dir = temp_dir("double-review");
    let rec = recording_on_disk(&dir, "r", "full", "", &full_csv());
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().open_recording(rec);
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    if let Some(rs) = &mut h.state_mut().review {
        rs.cursors_on = true;
        rs.cursor_a = Some(0.25);
    }
    let _ = h.run_ok();
    let tr = h.state().lane_transforms[0];
    let pos = tr.position_from_point(&egui_plot::PlotPoint::new(tr.bounds().min()[0] + (tr.bounds().max()[0] - tr.bounds().min()[0]) * 0.75, (tr.bounds().min()[1] + tr.bounds().max()[1]) / 2.0));
    double_click(&mut h, pos);
    assert_eq!(h.state().review.as_ref().and_then(|r| r.cursor_a), Some(0.25), "the double-click that shows the whole recording moved cursor A");
}

fn details_open(h: &mut Harness<'static, SpyApp>, n: u32) {
    h.state_mut().selected = Some(n);
    let _ = h.run_ok();
    let _ = h.run_ok();
}

fn click_at(h: &mut Harness<'static, SpyApp>, pos: egui::Pos2) {
    h.hover_at(pos);
    let _ = h.run_ok();
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    }
    h.step();
    let _ = h.run_ok();
}

#[test]
fn a_signals_long_name_stops_short_of_the_buttons_beside_it() {
    let dir = temp_dir("details-head");
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, (1366.0, 768.0));
    details_open(&mut h, 520);
    let list = h.state().signals_rect.expect("the list is drawn");
    let name = h.query_all_by_label_contains("TCP pose, path level (world frame)").map(|n| n.rect()).find(|r| r.left() > list.right()).expect("the details show the name");
    let fav = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n).contains("favourite")).rect();
    let close = h.get_by_label("Close (Esc)").rect();
    assert!(name.right() <= fav.left() + 0.5, "the name {name:?} runs under the favourite button {fav:?}");
    assert!(fav.right() <= close.left() + 0.5);
}

#[test]
fn a_signals_details_go_once_its_channel_is_being_added_or_the_person_clicks_elsewhere() {
    let dir = temp_dir("details-close");
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, (1366.0, 768.0));
    details_open(&mut h, 4002);
    h.get_by_label("add as a channel...").click();
    let _ = h.run_ok();
    assert!(h.state().add.is_some(), "the add dialog opens");
    assert_eq!(h.state().selected, None, "the details stay open beside the add dialog");
    h.state_mut().add = None;

    details_open(&mut h, 4002);
    let charts = h.state().charts_rect.expect("the charts are drawn");
    click_at(&mut h, charts.right_center() - egui::vec2(40.0, 0.0));
    assert_eq!(h.state().selected, None, "a click on the charts left the details open");

    details_open(&mut h, 4002);
    let search = h.get_by_label("Search the signals").rect().center();
    click_at(&mut h, search);
    assert_eq!(h.state().selected, Some(4002), "a click in the list's own sheet closed them");

    let list = h.state().signals_rect.expect("the list is drawn");
    let other = h.query_all_by(|n| name_of(n).starts_with("103 ")).map(|n| n.rect()).find(|r| list.contains_rect(*r)).expect("103 is listed near the top");
    click_at(&mut h, other.center());
    assert_eq!(h.state().selected, Some(103), "a click on another signal shows that one");

    double_click(&mut h, other.center());
    assert!(h.state().add.is_some(), "a double-click adds it");
    assert_eq!(h.state().selected, None, "the details stay open beside the add dialog");
}

#[test]
fn a_reviewed_charts_zoomed_scale_goes_back_with_a_click_on_its_chip() {
    let dir = temp_dir("review-zoom");
    let rec = recording_on_disk(&dir, "r", "full", "", &full_csv());
    let mut h = harness(&dir, AskPolicy::Remote);
    h.state_mut().open_recording(rec);
    assert!(wait(&mut h, 5000, |a| a.review.is_some()));
    let _ = h.run_ok();
    h.hover_at(h.state().lane_transforms[0].frame().center());
    let _ = h.run_ok();
    wheel(&mut h, 2.0, egui::Modifiers::CTRL);
    assert!(h.state().review.as_ref().is_some_and(|r| !r.zoom.is_empty()), "Ctrl + wheel held no scale");
    let _ = h.run_ok();
    let chip = h.query_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "scale zoomed");
    chip.expect("the chip that says the scale is zoomed is not a button").click();
    let _ = h.run_ok();
    assert!(h.state().review.as_ref().is_some_and(|r| r.zoom.is_empty()), "clicking the chip gives the chart its own scale back");
}

#[cfg(windows)]
#[test]
fn settings_that_could_not_be_read_at_the_start_are_never_saved_over() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = temp_dir("settings-held");
    let p = dir.join("settings.json");
    let kept = r#"{"dark": true, "controllers": [{"name": "cell", "host": "192.0.2.77", "port": 5515}], "phone_port": 8090, "slow_interval_ms": 1000, "snapshot_s": 30, "rws_port": 80}"#;
    std::fs::write(&p, kept).unwrap();
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
    let mut h = harness(&dir, AskPolicy::Remote);
    assert!(h.state().settings_locked.is_some());
    assert!(h.state().toasts.iter().any(|t| t.text.contains("nothing will be saved over it")));
    drop(held);
    h.state_mut().settings.dark = false;
    h.state_mut().save_settings();
    assert_eq!(std::fs::read_to_string(&p).unwrap(), kept, "the defaults read in place of a held file were saved over it");
}

fn drawn(dir: &Path, dark: bool, size: (f32, f32)) -> Harness<'static, SpyApp> {
    let dir = dir.to_path_buf();
    Harness::builder().with_size(size).with_max_steps(20).with_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light }).wgpu().build_eframe(move |cc| {
        let mut app = SpyApp::with_options(cc, dir.clone(), crate::net::Windows::none(), Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() });
        app.settings.record_dir = Some(dir.join("recordings"));
        app.settings.dark = dark;
        crate::theme::apply(&app.ctx, dark, 1.0);
        app.recolor();
        app.show_guide = false;
        app
    })
}

fn contrast_of(a: [u8; 4], b: [u8; 4]) -> f64 {
    let lum = |c: [u8; 4]| {
        let f = |u: u8| {
            let c = f64::from(u) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[test]
fn an_unticked_box_in_a_menu_shows_its_box() {
    let size = (1366.0, 768.0);
    for dark in [true, false] {
        let dir = temp_dir("menu-box");
        let mut h = drawn(&dir, dark, size);
        let _ = h.run_ok();
        h.get_all_by_label("view").next().expect("the view menu").click();
        let _ = h.run_ok();
        let _ = h.run_ok();
        let r = h.get_by(|n| n.role() == egui::accesskit::Role::CheckBox && name_of(n) == "live dashboard").rect();
        let img = h.render().expect("the window renders");
        let scale = img.width() as f32 / size.0;
        let at = |x: f32, y: f32| img.get_pixel((x * scale) as u32, (y * scale) as u32).0;
        let ground = at(r.left() - 3.0, r.center().y);
        let side = r.height().min(24.0);
        let mut best = 1.0f64;
        let mut y = r.top();
        while y < r.bottom() {
            let mut x = r.left();
            while x < r.left() + side {
                best = best.max(contrast_of(at(x, y), ground));
                x += 0.5;
            }
            y += 0.5;
        }
        assert!(best >= 3.0, "{}: the unticked box in the view menu stands out from the menu at only {best:.2}:1", if dark { "dark" } else { "light" });
    }
}

fn open_window(h: &mut Harness<'static, SpyApp>, title: &str) {
    let app = h.state_mut();
    match title {
        "about ABB Signal Spy" => app.show_about = true,
        "quick guide" => app.show_guide = true,
        "catalogue" => app.show_catalogue_info = true,
        "recordings folder" => app.show_record_dir = true,
        "connection details" => app.show_diag = true,
        "recordings" => app.show_recordings = true,
        "controller details (RWS)" => app.show_rws = true,
        "compare" => app.compare = Some(crate::compare::CompareState::new(String::new())),
        _ => app.xy = Some(crate::xy::XyState::default()),
    }
}

fn close_windows(h: &mut Harness<'static, SpyApp>) {
    let app = h.state_mut();
    (app.show_about, app.show_guide, app.show_catalogue_info, app.show_record_dir, app.show_diag, app.show_recordings, app.show_rws) = (false, false, false, false, false, false, false);
    app.compare = None;
    app.xy = None;
}

#[test]
fn every_window_opens_whole_and_clear_of_the_menu_bar() {
    for size in [(1366.0, 768.0), (900.0, 560.0)] {
        let dir = temp_dir("windows-placed");
        let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
        let _ = h.run_ok();
        let menu_bottom = h.get_all_by_label("file").next().expect("the file menu").rect().bottom();
        for title in ["about ABB Signal Spy", "quick guide", "catalogue", "recordings folder", "connection details", "recordings", "controller details (RWS)", "compare", "xy plot"] {
            open_window(&mut h, title);
            for _ in 0..3 {
                let _ = h.run_ok();
            }
            let w = h.get_by(|n| n.role() == egui::accesskit::Role::Window && name_of(n) == title).rect();
            assert!(w.top() >= menu_bottom - 0.5, "at {size:?} the {title} window at {w:?} covers the menu bar, which ends at {menu_bottom}");
            assert!(w.left() >= -0.5 && w.right() <= size.0 + 0.5 && w.bottom() <= size.1 + 0.5, "at {size:?} the {title} window at {w:?} runs off the window");
            close_windows(&mut h);
            let _ = h.run_ok();
        }
    }
}

#[test]
fn a_split_button_keeps_its_arrow_beside_it_at_every_width() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("split-whole");
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, (1400.0, 700.0));
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(h.state_mut().add_channels(vec![chan(4002, 1), chan(4000, 1)], false));
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 30)));
    for paused in [false, true] {
        if paused {
            h.state_mut().toggle_pause();
            h.state_mut().cursors_on = true;
            let _ = h.run_ok();
            let x = h.state().lane_transforms.first().map(|t| t.bounds().max()[0]).unwrap_or(0.0);
            h.state_mut().cursor_a = Some(x - 6.0);
            h.state_mut().cursor_b = Some(x - 2.5);
        }
        let mut w = 1400.0;
        while w >= 900.0 {
            h.set_size(egui::vec2(w, 700.0));
            let _ = h.run_ok();
            let _ = h.run_ok();
            let marker = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "marker").rect();
            let arrow = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "Marker label").rect();
            assert!((marker.center().y - arrow.center().y).abs() < 1.0 && (arrow.left() - marker.right()).abs() < 1.5, "at {w} px wide (paused: {paused}) the marker button {marker:?} and its arrow {arrow:?} come apart");
            w -= 8.0;
        }
        h.set_size(egui::vec2(1400.0, 700.0));
    }
    h.state_mut().session.disconnect();
}

#[test]
fn the_side_panels_never_squeeze_the_charts() {
    use crate::app::CHARTS_LEAST;
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("panels-capped");
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, (1366.0, 768.0));
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(h.state_mut().add_channels(vec![chan(4002, 1)], false));
    let _ = h.run_ok();
    let _ = h.run_ok();
    let drag = |h: &mut Harness<'static, SpyApp>, from: egui::Pos2, to: egui::Pos2| {
        h.hover_at(from);
        let _ = h.run_ok();
        h.drag_at(from);
        let _ = h.run_ok();
        for k in 1..=8 {
            h.hover_at(from + (to - from) * (k as f32 / 8.0));
            let _ = h.run_ok();
        }
        h.drop_at(to);
        let _ = h.run_ok();
        let _ = h.run_ok();
    };
    let charts = h.state().charts_rect.expect("the charts are drawn");
    let mid = charts.center().y;
    drag(&mut h, egui::pos2(charts.right(), mid), egui::pos2(60.0, mid));
    let wide = h.state().charts_rect.expect("the charts are drawn");
    assert!(wide.right() < charts.right() - 40.0, "the channels panel did not take the drag: {charts:?} to {wide:?}");
    assert!(wide.width() >= CHARTS_LEAST - 1.0, "the channels panel pulled wide leaves the charts {} px", wide.width());
    drag(&mut h, egui::pos2(wide.left(), mid), egui::pos2(1300.0, mid));
    let both = h.state().charts_rect.expect("the charts are drawn");
    assert!(both.left() > wide.left() + 40.0, "the signal list did not take the drag: {wide:?} to {both:?}");
    assert!(both.width() >= CHARTS_LEAST - 1.0, "both panels pulled wide leave the charts {} px", both.width());
    h.set_size(egui::vec2(900.0, 560.0));
    for _ in 0..3 {
        let _ = h.run_ok();
    }
    let small = h.state().charts_rect.expect("the charts are drawn");
    assert!(small.width() >= CHARTS_LEAST - 1.0, "made smaller, the window leaves the charts {} px", small.width());
    h.state_mut().session.disconnect();
}

#[test]
fn a_channels_options_fit_its_panel() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    for size in [(1366.0, 768.0), (900.0, 560.0)] {
        let dir = temp_dir("options-fit");
        let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
        connect(&mut h, &fake);
        assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
        assert!(h.state_mut().add_channels(vec![chan(4002, 1), chan(4002, 2), chan(4000, 3)], false));
        assert!(h.state_mut().add_derived(spy_core::derived::Derived::Turn { angle: chan(4000, 3), target_deg: Some(90.0) }));
        h.state_mut().chans[1].lane = h.state().chans[0].lane;
        assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 30)));
        let _ = h.run_ok();
        let edge = h.state().charts_rect.expect("the charts are drawn").right();
        for name in ["reset all min/max", "remove all"] {
            let r = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == name).rect();
            assert!(r.left() >= edge && r.right() <= size.0 - 8.0 + 0.5, "at {size:?} {name} at {r:?} runs out of the channels sheet ({edge} to {})", size.0 - 8.0);
        }
        let mut ids: Vec<String> = h.state().chans.iter().map(|c| c.key.id()).collect();
        ids.push(h.state().derived[0].live.def().id());
        for id in ids {
            h.state_mut().options_for = Some(id.clone());
            for _ in 0..3 {
                let _ = h.run_ok();
            }
            let now = h.state().charts_rect.expect("the charts are drawn").right();
            assert!((now - edge).abs() < 1.0, "at {size:?} the options of {id} pushed the channels panel from {edge} to {now}");
            let footer = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n).starts_with("messages")).rect().top();
            let reset = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "reset min/max").rect();
            assert!(reset.bottom() <= footer - 8.0 + 0.5, "at {size:?} the options of {id} put reset min/max at {reset:?}, under the sheet's foot ({})", footer - 8.0);
            let bar = h.query_all_by(|n| n.role() == egui::accesskit::Role::ScrollBar).map(|n| n.rect()).filter(|r| r.left() > edge).map(|r| r.left()).fold(reset.right(), f32::min);
            let chips: Vec<egui::Rect> = h.query_all_by(|n| ["fit, at least", "fixed", "around zero, ±"].contains(&name_of(n).as_str())).map(|n| n.rect()).collect();
            for field in h.query_all_by(|n| n.role() == egui::accesskit::Role::TextInput && (name_of(n).contains("of the scale") || name_of(n).contains("span in") || name_of(n).contains("the scale in"))).map(|n| n.rect()).collect::<Vec<_>>() {
                assert!(field.width() >= 63.0, "at {size:?} a scale field of {id} is squeezed to {field:?}");
                assert!(field.left() >= edge && field.right() <= bar + 1.5, "at {size:?} a scale field of {id} at {field:?} runs past the options' visible width ({edge} to {bar})");
                assert!(chips.iter().all(|c| !c.intersects(field.shrink(0.5))), "at {size:?} a scale field of {id} at {field:?} lies over a scale's chip");
            }
            let back = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "all channels").rect();
            let gone = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "remove").rect();
            assert!(!back.intersects(gone) && back.left() >= edge && gone.right() <= size.0 - 8.0 + 0.5, "at {size:?} the options' header buttons {back:?} and {gone:?} overlap or leave the sheet");
            if size.0 >= 1366.0
                && let Some(top) = h.query_by(|n| n.role() == egui::accesskit::Role::TextInput && name_of(n) == "Top of the scale in Nm")
            {
                let fixed = h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "fixed").rect();
                assert!((top.rect().center().y - fixed.center().y).abs() < 1.0, "at {size:?} the fixed scale's numbers sit under its chip though they fit beside it");
            }
            h.state_mut().options_for = None;
            let _ = h.run_ok();
        }
        h.state_mut().session.disconnect();
    }
}

#[test]
fn the_signal_list_shows_two_rows_and_its_last_line_whole_scrolled_if_it_must() {
    let mut filters_w = Vec::new();
    for size in [(1366.0, 700.0), (crate::SMALLEST[0], crate::SMALLEST[1]), (900.0, 520.0)] {
        let dir = temp_dir("list-rows");
        let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
        let _ = h.run_ok();
        let _ = h.run_ok();
        if size.1 >= crate::SMALLEST[1] {
            h.state_mut().show_log = true;
            let _ = h.run_ok();
            let _ = h.run_ok();
            h.state_mut().show_log = false;
            let _ = h.run_ok();
            let _ = h.run_ok();
            let sheet = h.state().signals_rect.expect("the list is drawn");
            let whole_rows = h.query_all_by(|n| ["102 ", "103 ", "215 ", "221 "].iter().any(|s| name_of(n).starts_with(s))).map(|n| n.rect()).filter(|r| sheet.contains_rect(*r)).count();
            let look = h.get_by_label("look it up").rect();
            assert!(whole_rows >= 2 && sheet.contains_rect(look), "at {size:?}, as small as the window goes, the list shows {whole_rows} whole rows and its lookup at {look:?} in {sheet:?} without scrolling");
            assert!(sheet.bottom() - look.bottom() < 12.0, "at {size:?} the list stops short and leaves {} px empty under its lookup", sheet.bottom() - look.bottom());
            let chips: Vec<egui::Rect> = ["identified", "not yet", "filters"].iter().map(|c| h.get_by(|n| name_of(n) == *c && n.role() != egui::accesskit::Role::Label).rect()).collect();
            assert!(chips.iter().all(|r| (r.center().y - chips[0].center().y).abs() < 1.0), "at {size:?} the filter chips take two lines: {chips:?}");
        }
        let sheet = h.state().signals_rect.expect("the list is drawn");
        let chips: Vec<egui::Rect> = ["identified", "not yet", "filters"].iter().map(|c| h.get_by(|n| name_of(n) == *c && n.role() != egui::accesskit::Role::Label).rect()).collect();
        assert!(chips.iter().all(|r| r.left() >= sheet.left() - 0.5 && r.right() <= sheet.right() + 0.5), "at {size:?} a filter chip runs out of the sheet {sheet:?}: {chips:?}");
        filters_w.push((size, h.get_by(|n| n.role() == egui::accesskit::Role::Button && name_of(n) == "filters").rect().width()));
        h.hover_at(h.get_by_label("add a set").rect().center());
        let _ = h.run_ok();
        wheel(&mut h, -20.0, egui::Modifiers::NONE);
        let _ = h.run_ok();
        let sheet = h.state().signals_rect.expect("the list is drawn");
        let whole_rows = h.query_all_by(|n| ["102 ", "103 ", "215 ", "221 "].iter().any(|s| name_of(n).starts_with(s))).map(|n| n.rect()).filter(|r| sheet.contains_rect(*r)).count();
        assert!(whole_rows >= 2, "at {size:?} the list shows {whole_rows} whole rows");
        for name in ["look it up", "Raw signal number"] {
            let r = h.get_by(|n| name_of(n) == name).rect();
            assert!(sheet.contains_rect(r), "at {size:?} {name} at {r:?} is cut off by the sheet {sheet:?}");
        }
        h.state_mut().category = Some("torque".into());
        h.state_mut().settings.show_inert = true;
        let _ = h.run_ok();
        let _ = h.run_ok();
        let filters = h.get_by(|n| name_of(n).starts_with("filters (") && n.role() != egui::accesskit::Role::Label).rect();
        assert!(filters.left() >= sheet.left() - 0.5 && filters.right() <= sheet.right() + 0.5, "at {size:?} the filters button, two of them on, runs out of the sheet {sheet:?}: {filters:?}");
        if size == (crate::SMALLEST[0], crate::SMALLEST[1]) {
            h.state_mut().show_log = true;
            let _ = h.run_ok();
            let _ = h.run_ok();
            let sheet = h.state().signals_rect.expect("the list is drawn");
            let bar = h.query_all_by(|n| n.role() == egui::accesskit::Role::ScrollBar).map(|n| n.rect()).find(|r| r.left() >= sheet.right() - 24.0 && r.right() <= sheet.right() + 0.5 && r.height() >= sheet.height() * 0.5);
            let edge = bar.map_or(sheet.right(), |b| b.left());
            let filters = h.get_by(|n| name_of(n).starts_with("filters (") && n.role() != egui::accesskit::Role::Label).rect();
            assert!(bar.is_some(), "at {size:?} with the messages open the sheet does not scroll, so this case is not reached");
            assert!(filters.left() >= sheet.left() - 0.5 && filters.right() <= edge + 0.5, "at {size:?} with the messages open, the filters button, two of them on, runs under the sheet's scroll bar at {edge}: {filters:?}");
            assert!((filters.height() - crate::theme::SMALL_H).abs() < 1.0, "at {size:?} with the messages open, the filters button, two of them on, breaks over lines: {filters:?}");
            h.state_mut().show_log = false;
        }
    }
    let tighter = 2.0 * (crate::theme::BUTTON_PAD - crate::theme::CHIP_FITS[crate::theme::CHIP_FITS.len() - 1].button_pad);
    for &(size, w) in &filters_w[1..] {
        assert!(w >= filters_w[0].1 - tighter - 0.5, "at {size:?} the filters button is {w} px wide, from {} at {:?}: its word broke over two lines", filters_w[0].1, filters_w[0].0);
    }
}

#[test]
fn the_dashboard_titles_read_and_its_ranges_line_up() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    for size in [(1366.0, 768.0), (900.0, 560.0)] {
        let dir = temp_dir("dashboard-lines");
        let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
        connect(&mut h, &fake);
        assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
        assert!(h.state_mut().add_channels(vec![chan(5027, 1), chan(4002, 1), chan(4001, 2), chan(4003, 1), chan(6040, 1)], false));
        assert!(wait(&mut h, 5000, |a| a.session.status().channels.len() == 5 && a.session.status().channels.iter().all(|c| c.samples > 30)));
        h.state_mut().dashboard = true;
        assert!(wait(&mut h, 3000, |a| a.chans.iter().all(|c| c.stats.n > 0)));
        let _ = h.run_ok();
        let _ = h.run_ok();
        let board = h.state().charts_rect.expect("the dashboard is drawn");
        let titles: Vec<egui::Rect> = h.query_all_by_label_contains(" · ").map(|n| n.rect()).filter(|r| board.contains_rect(*r)).collect();
        assert_eq!(titles.len(), 5, "at {size:?}");
        for t in &titles {
            assert!(t.width() >= crate::dashboard::TITLE_LEAST - 1.0, "at {size:?} a card's title has {} px", t.width());
        }
        let mut tops: Vec<f32> = h.query_all_by_label_contains(" to ").map(|n| n.rect()).filter(|r| board.contains_rect(*r)).map(|r| r.top()).collect();
        assert_eq!(tops.len(), 5, "at {size:?} every card shows its range");
        tops.sort_by(f32::total_cmp);
        for pair in tops.windows(2) {
            assert!(pair[1] - pair[0] < 0.5 || pair[1] - pair[0] > 60.0, "at {size:?} the ranges of one row sit at {} and {}", pair[0], pair[1]);
        }
        h.state_mut().session.disconnect();
    }
}

#[test]
fn the_not_streaming_line_wraps_inside_the_charts() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let dir = temp_dir("not-streaming-wraps");
    let size = (900.0, 560.0);
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(h.state_mut().add_channels(vec![chan(4002, 1)], false));
    assert!(wait(&mut h, 5000, |a| a.session.status().channels.iter().all(|c| c.samples > 30)));
    h.state_mut().session.disconnect();
    assert!(wait(&mut h, 3000, |a| phase(a) == Phase::Idle));
    let _ = h.run_ok();
    let channels = h.get_by_label("reset all min/max").rect().left() - 10.0;
    let line = h.query_all_by_label_contains("Not streaming").next().expect("the line is shown").rect();
    assert!(line.right() <= channels + 0.5, "the line at {line:?} runs under the channels panel, which starts at {channels}");
}

fn edge_breaks(h: &mut Harness<'static, SpyApp>, size: (f32, f32), r: egui::Rect) -> usize {
    let img = h.render().expect("the window renders");
    let scale = img.width() as f32 / size.0;
    let y = ((r.top() + 0.5) * scale) as u32;
    let lum: Vec<f64> = ((r.left() + 2.0) as u32..(r.right() - 2.0) as u32)
        .map(|x| {
            let c = img.get_pixel((x as f32 * scale) as u32, y).0;
            0.2126 * f64::from(c[0]) + 0.7152 * f64::from(c[1]) + 0.0722 * f64::from(c[2])
        })
        .collect();
    let (lo, hi) = lum.iter().fold((f64::MAX, f64::MIN), |(a, b), &v| (a.min(v), b.max(v)));
    if hi - lo < 20.0 {
        return 0;
    }
    let mid = (lo + hi) / 2.0;
    lum.windows(2).filter(|w| (w[0] > mid) != (w[1] > mid)).count()
}

#[test]
fn a_locked_button_wears_the_dashed_edge_of_a_locked_field() {
    use egui::accesskit::Role;
    let size = (1366.0, 768.0);
    for dark in [true, false] {
        let dir = temp_dir("locked-look");
        let mut h = drawn(&dir, dark, size);
        let _ = h.run_ok();
        let _ = h.run_ok();
        let record = h.get_by(|n| n.role() == Role::Button && name_of(n) == "record").rect();
        let save_last = h.get_by(|n| n.role() == Role::Button && name_of(n).starts_with("save last")).rect();
        assert!(edge_breaks(&mut h, size, save_last) >= 6, "dark {dark}: save last, locked until connected, has a solid edge");
        let go = h.get_by(|n| n.role() == Role::Button && name_of(n) == "connect").rect();
        assert!(edge_breaks(&mut h, size, record) >= 6, "dark {dark}: record, locked until connected, has a solid edge");
        assert!(edge_breaks(&mut h, size, go) <= 2, "dark {dark}: connect, which works, has a broken edge");
        let fake = FakeController::start(Behaviour::default()).unwrap();
        connect(&mut h, &fake);
        assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
        let _ = h.run_ok();
        let list = h.get_by(|n| n.role() == Role::Button && name_of(n) == "list").rect();
        assert!(edge_breaks(&mut h, size, list) >= 6, "dark {dark}: the controller list, locked while connected, has a solid edge");
        h.state_mut().session.disconnect();
    }
}

#[test]
fn the_messages_pane_at_its_largest_leaves_the_channels_buttons_whole() {
    let fake = FakeController::start(Behaviour::default()).unwrap();
    let size = (crate::SMALLEST[0], crate::SMALLEST[1]);
    let dir = temp_dir("messages-largest");
    let mut h = harness_sized(&dir, Options { ask: AskPolicy::Remote, find_vc: VcFinder::none(), ..Options::default() }, size);
    connect(&mut h, &fake);
    assert!(wait(&mut h, 5000, |a| phase(a) == Phase::Streaming));
    assert!(h.state_mut().add_channels(vec![chan(4002, 1), chan(4001, 2), chan(4000, 3)], false));
    h.state_mut().show_log = true;
    let _ = h.run_ok();
    let _ = h.run_ok();
    let top = h.get_by(|n| name_of(n) == "warnings only").rect().top() - 14.0;
    let from = egui::pos2(size.0 / 2.0, top);
    let to = egui::pos2(size.0 / 2.0, 20.0);
    h.hover_at(from);
    let _ = h.run_ok();
    h.drag_at(from);
    let _ = h.run_ok();
    for k in 1..=8 {
        h.hover_at(from + (to - from) * (k as f32 / 8.0));
        let _ = h.run_ok();
    }
    h.drop_at(to);
    let _ = h.run_ok();
    let _ = h.run_ok();
    let pane_top = h.get_by(|n| name_of(n) == "warnings only").rect().top();
    assert!(pane_top < top, "the messages pane did not take the drag");
    let floor = h.get_by_label("Close the messages").rect().top() - 10.0;
    for view in ["table", "options"] {
        if view == "options" {
            h.state_mut().options_for = Some(chan(4002, 1).id());
            let _ = h.run_ok();
            let _ = h.run_ok();
        }
        for b in h.query_all_by(|n| n.role() == egui::accesskit::Role::Button && ["reset all min/max", "remove all", "compare...", "reset min/max"].contains(&name_of(n).as_str())).map(|n| n.rect()).collect::<Vec<_>>() {
            assert!(b.bottom() <= floor + 0.5, "in the {view} view a button at {b:?} runs under the messages pane, which starts at {floor}");
        }
    }
    h.state_mut().session.disconnect();
}

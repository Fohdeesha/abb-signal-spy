#![cfg(feature = "rws2")]

use std::time::{Duration, Instant};

use spy_core::fake_rws2::{Behaviour, FakeRws2, Owner};
use spy_core::request::MechUnit;
use spy_core::rws2::feed::{self, FeedEvent};
use spy_core::rws2::istream::{icode, Defined, Istream, Leave, MocDefine, Protocol, ALONE_TEST, TOP_ID};
use spy_core::rws2::net::{Scheme, Target};
use spy_core::rws2::session::{Credentials, Failure, Session};
use spy_core::sample::{decode, RecordValues};

fn session(fake: &FakeRws2) -> Session {
    let mut s = Session::new(Target { host: "127.0.0.1".into(), port: fake.port(), scheme: Scheme::Http }, Credentials::default_user());
    s.set_deadline(Duration::from_secs(5));
    s
}

fn rob(n: u8) -> MechUnit {
    MechUnit::new(&format!("ROB_{n}")).unwrap()
}

fn collect(f: &feed::Feed, for_: Duration) -> (Vec<(u32, u64)>, Vec<String>, Vec<String>) {
    let until = Instant::now() + for_;
    let mut samples = Vec::new();
    let mut texts = Vec::new();
    let mut ended = Vec::new();
    while Instant::now() < until {
        match f.recv_timeout(Duration::from_millis(50)) {
            Some(FeedEvent::Binary { data, .. }) => {
                let mut recs = Vec::new();
                let mut defects = Vec::new();
                decode(&data, &mut recs, &mut defects).expect("a protobuf marker");
                assert!(defects.is_empty(), "{defects:?}");
                for r in recs {
                    for s in &r.stamps {
                        samples.push((r.stream, *s));
                    }
                }
            }
            Some(FeedEvent::Text { data, .. }) => texts.push(String::from_utf8_lossy(&data).into_owned()),
            Some(FeedEvent::Ended { why, .. }) => {
                ended.push(why);
                break;
            }
            None => {}
        }
    }
    (samples, texts, ended)
}

#[test]
fn a_whole_run_streams_its_own_signals_and_leaves_nothing_behind_when_alone() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let mut s = session(&fake);
    s.get("/rw/system").unwrap();
    assert!(s.has_session());
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    is.protocol(&mut s, Protocol::Protobuf).unwrap();
    let a = is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
    let b = is.define(&mut s, &MocDefine::native(9876, rob(1), 1));
    assert_eq!((a, b), (Defined::Id(TOP_ID), Defined::Id(TOP_ID - 1)));
    let (ws, sub) = feed::subscribe(&mut s, "/rw/_istream", 1).unwrap();
    assert_eq!(sub.path_used, "/poll");
    let f = feed::spawn(ws, 10_000);
    is.start(&mut s).unwrap();
    let (samples, _, ended) = collect(&f, Duration::from_millis(600));
    assert!(ended.is_empty(), "{ended:?}");
    let fast: Vec<u64> = samples.iter().filter(|(id, _)| *id == TOP_ID).map(|(_, t)| *t).collect();
    let slow: Vec<u64> = samples.iter().filter(|(id, _)| *id == TOP_ID - 1).map(|(_, t)| *t).collect();
    assert!(fast.len() > 60, "{}", fast.len());
    assert!(fast.windows(2).all(|w| w[1] - w[0] == 4), "4 ms steps");
    assert!(slow.windows(2).all(|w| w[1] - w[0] == 24), "24 ms steps");
    let leaving = is.leave(&mut s, Leave::FreeSlotWhenAlone);
    assert_eq!(leaving.deleted, 2);
    assert_eq!(leaving.probe_id, Some(TOP_ID));
    assert!(leaving.disconnected, "{}", leaving.note);
    f.finish();
    s.logout().unwrap();
    assert!(fake.streams().is_empty());
    assert_eq!(fake.slots(), [Owner::Session(1)], "the oldest place goes, here the idle holder's, as measured on the RW7 VC");
    assert_eq!(fake.live_sessions(), 0);
    let reqs = fake.requests();
    assert_eq!(reqs.iter().filter(|(_, p, _)| p == "/rw/_istream/streamdisconnect").count(), 1);
    assert!(!reqs.iter().any(|(_, p, _)| p == "/rw/_istream/undefineall"));
}

#[test]
fn alone_on_the_controller_this_programs_own_place_is_given_back() {
    let fake = FakeRws2::start(Behaviour { held_slots: 0, ..Behaviour::default() }).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
    assert_eq!(fake.slots().len(), 1);
    assert!(is.leave(&mut s, Leave::FreeSlotWhenAlone).disconnected);
    s.logout().unwrap();
    assert!(fake.slots().is_empty() && fake.streams().is_empty());
}

#[test]
fn another_programs_streams_keep_the_slot_and_are_never_touched() {
    let fake = FakeRws2::start(Behaviour { held_streams: 12, ..Behaviour::default() }).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    assert_eq!(is.define(&mut s, &MocDefine::native(4002, rob(2), 3)), Defined::Id(TOP_ID - 12));
    let leaving = is.leave(&mut s, Leave::FreeSlotWhenAlone);
    assert!(!leaving.disconnected);
    assert_eq!(leaving.probe_id, Some(TOP_ID - 12));
    assert!(leaving.note.contains("12 stream(s)"), "{}", leaving.note);
    s.logout().unwrap();
    let left = fake.streams();
    assert_eq!(left.len(), 12);
    assert!(left.values().all(|x| x.owner == Owner::Held));
    assert!(!fake.requests().iter().any(|(_, p, _)| p.contains("streamdisconnect") || p.contains("undefineall")));
}

#[test]
fn keep_slot_never_disconnects_even_when_alone() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
    let leaving = is.leave(&mut s, Leave::KeepSlot);
    assert!(!leaving.disconnected && leaving.probe_id.is_none());
    s.logout().unwrap();
    assert!(fake.streams().is_empty());
    assert_eq!(fake.slots().len(), 2, "this program's place stays taken, as measured on the RW7 VC");
}

#[test]
fn every_refusal_says_what_it_means_and_costs_one_entry_in_each_of_two_event_logs() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    match is.define(&mut s, &MocDefine::native(1, rob(1), 0)) {
        Defined::Refused(r) => {
            assert!(r.is(icode::UNKNOWN_SIGNAL) && r.writes_an_event(), "{r:?}");
            assert!(r.meaning().contains("does not know this signal"));
        }
        other => panic!("{other:?}"),
    }
    match is.define(&mut s, &MocDefine::native(4001, rob(1), 6)) {
        Defined::Refused(r) => assert!(r.is(icode::NO_JOINT) && r.writes_an_event(), "{r:?}"),
        other => panic!("{other:?}"),
    }
    match is.define(&mut s, &MocDefine::native(4001, MechUnit::new("STN_1").unwrap(), 0)) {
        Defined::Refused(r) => assert!(r.is(icode::UNKNOWN_UNIT) && r.writes_an_event(), "{r:?}"),
        other => panic!("{other:?}"),
    }
    match is.define(&mut s, &MocDefine::native(970, rob(1), 0)) {
        Defined::Refused(r) => {
            assert!(r.is(icode::UNAVAILABLE_SIGNAL) && r.writes_an_event(), "{r:?}");
            assert!(r.meaning().contains("has no such signal here"));
        }
        other => panic!("{other:?}"),
    }
    let elog = fake.elog();
    let codes: Vec<(u32, u32)> = elog.iter().map(|e| (e.code, e.domain)).collect();
    assert_eq!(codes, [(50228, 0), (50228, 5), (50230, 0), (50230, 5), (50229, 0), (50229, 5), (50133, 0), (50133, 5)], "every refusal costs one entry in the common and one in the motion log, as on the RW7 VC");
    is.leave(&mut s, Leave::FreeSlotWhenAlone);
    s.logout().unwrap();
}

#[test]
fn full_client_places_are_said_as_such_and_a_define_without_one_too() {
    let fake = FakeRws2::start(Behaviour { slots: 2, held_slots: 2, ..Behaviour::default() }).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    let r = is.connect(&mut s).unwrap_err();
    assert!(r.is(icode::ALREADY_CONNECTED), "{r:?}");
    assert!(r.meaning().contains("client place is taken"));
    assert!(!is.connected());
    match is.define(&mut s, &MocDefine::native(4001, rob(1), 0)) {
        Defined::Refused(r) => assert!(r.is(icode::NOT_CONNECTED), "{r:?}"),
        other => panic!("{other:?}"),
    }
    let mut s2 = session(&fake);
    let r2 = Istream::new().connect(&mut s2).unwrap_err();
    assert_eq!((r2.status, r2.icode), (Some(500), Some(-1)), "the second refusal is the RW7 VC's 500");
    let leaving = is.leave(&mut s, Leave::FreeSlotWhenAlone);
    assert!(!leaving.disconnected);
    assert!(leaving.note.contains("never connected"));
}

#[test]
fn a_full_stream_pool_is_said_as_such() {
    let fake = FakeRws2::start(Behaviour { pool_top: 2, ..Behaviour::default() }).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    for ax in 0..3 {
        assert!(matches!(is.define(&mut s, &MocDefine::native(4001, rob(1), ax)), Defined::Id(_)));
    }
    match is.define(&mut s, &MocDefine::native(4001, rob(1), 3)) {
        Defined::Refused(r) => assert!(r.is(icode::NO_CHANNEL), "{r:?}"),
        other => panic!("{other:?}"),
    }
    let leaving = is.leave(&mut s, Leave::FreeSlotWhenAlone);
    assert_eq!(leaving.deleted, 3);
    assert!(fake.streams().is_empty());
}

#[test]
fn a_define_whose_answer_never_came_is_counted_and_keeps_the_slot() {
    let mut b = Behaviour::default();
    b.faults.swallow_define_answer_every = Some(2);
    let fake = FakeRws2::start(b).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    assert!(matches!(is.define(&mut s, &MocDefine::native(4001, rob(1), 0)), Defined::Id(_)));
    assert!(matches!(is.define(&mut s, &MocDefine::native(4001, rob(1), 1)), Defined::Unknown(_)));
    assert!(matches!(is.define(&mut s, &MocDefine::native(4001, rob(1), 2)), Defined::Id(_)));
    assert_eq!(is.unknown_defines(), 1);
    let defines = fake.requests().iter().filter(|(_, p, _)| p == "/rw/_istream/moc").count();
    assert_eq!(defines, 3, "the lost define was never sent twice");
    let leaving = is.leave(&mut s, Leave::FreeSlotWhenAlone);
    assert_eq!((leaving.deleted, leaving.disconnected), (2, false));
    assert_eq!(leaving.unknown_defines as usize, fake.streams().len(), "every stream that may be left is counted: {leaving:?}");
    s.logout().unwrap();
}

#[test]
fn connections_the_controller_closes_while_idle_are_reopened_and_no_action_is_lost() {
    let mut b = Behaviour::default();
    b.faults.idle_close_ms = Some(150);
    let fake = FakeRws2::start(b).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    s.get("/rw/system").unwrap();
    for ax in 0..4 {
        std::thread::sleep(Duration::from_millis(300));
        assert!(matches!(is.define(&mut s, &MocDefine::native(4000, rob(1), ax)), Defined::Refused(_) | Defined::Id(_)));
        if ax == 0 {
            is.connect(&mut s).unwrap();
        }
        std::thread::sleep(Duration::from_millis(300));
        s.get("/ctrl/identity").unwrap();
    }
    assert_eq!(is.unknown_defines(), 0);
    assert!(fake.connections() >= 5, "{}", fake.connections());
    is.leave(&mut s, Leave::FreeSlotWhenAlone);
    s.logout().unwrap();
    assert!(fake.streams().is_empty());
}

#[test]
fn every_framing_and_a_slow_controller_still_read_right() {
    let mut b = Behaviour::default();
    b.faults.chunked = true;
    b.faults.answer_delay_ms = 30;
    let fake = FakeRws2::start(b).unwrap();
    let mut s = session(&fake);
    let sys = s.get("/rw/system").unwrap();
    let doc = spy_core::rws2::xhtml::parse(&String::from_utf8_lossy(&sys.body));
    assert_eq!(doc.of_class("sys-system").next().unwrap().span("rwversion"), Some("7.21.2+383"));
    assert_eq!(doc.of_class("sys-option").count(), 3);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    for ax in 0..4 {
        assert!(matches!(is.define(&mut s, &MocDefine::native(4001, rob(1), ax)), Defined::Id(_)));
    }
    is.leave(&mut s, Leave::FreeSlotWhenAlone);
    s.logout().unwrap();
    assert!(fake.connections() <= 2, "chunked answers keep one connection: {}", fake.connections());
}

#[test]
fn deleting_against_a_controller_that_hangs_up_gives_up_after_three() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    for ax in 0..6 {
        is.define(&mut s, &MocDefine::native(4001, rob(1), ax));
        is.define(&mut s, &MocDefine::native(4002, rob(1), ax));
    }
    fake.with(|b| b.faults.hang_up_all = true);
    let before = fake.connections();
    let (deleted, failed) = is.delete_all(&mut s);
    assert_eq!((deleted, failed.len()), (0, 12));
    let tries = fake.connections() - before;
    assert!(tries <= 6, "three deletes, each sent at most twice: {tries} connections");
}

#[test]
fn a_controller_that_stalls_past_the_deadline_is_given_up_on_in_time() {
    let mut b = Behaviour::default();
    b.faults.stall_ms_on = Some(("/ctrl/identity".into(), 3000));
    let fake = FakeRws2::start(b).unwrap();
    let mut s = session(&fake);
    s.set_deadline(Duration::from_millis(800));
    s.get("/rw/system").unwrap();
    let t0 = Instant::now();
    let e = s.get("/ctrl/identity").unwrap_err();
    assert!(matches!(e, Failure::Net { .. }), "{e:?}");
    assert!(t0.elapsed() < Duration::from_millis(2500), "{:?}", t0.elapsed());
    s.set_deadline(Duration::from_secs(5));
    std::thread::sleep(Duration::from_millis(2500));
    s.get("/rw/system").unwrap();
}

#[test]
fn a_feed_refused_on_the_bare_path_opens_on_the_one_the_controller_named() {
    let mut b = Behaviour::default();
    b.faults.refuse_bare_poll = true;
    let fake = FakeRws2::start(b).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
    let (ws, sub) = feed::subscribe(&mut s, "/rw/_istream", 1).unwrap();
    assert!(sub.path_used.starts_with("/poll/"), "{sub:?}");
    assert_eq!(sub.tries.len(), 2);
    let f = feed::spawn(ws, 1000);
    is.start(&mut s).unwrap();
    let (samples, _, _) = collect(&f, Duration::from_millis(200));
    assert!(!samples.is_empty());
    is.leave(&mut s, Leave::FreeSlotWhenAlone);
    drop(f);
    s.logout().unwrap();
}

#[test]
fn split_messages_server_pings_and_text_samples_all_arrive() {
    let mut b = Behaviour::default();
    b.faults.ws_fragment = true;
    b.faults.ws_ping_every_ms = Some(40);
    let fake = FakeRws2::start(b).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
    let (ws, _) = feed::subscribe(&mut s, "/rw/_istream", 1).unwrap();
    let f = feed::spawn(ws, 10_000);
    is.start(&mut s).unwrap();
    let (samples, _, ended) = collect(&f, Duration::from_millis(400));
    assert!(ended.is_empty(), "{ended:?}");
    assert!(samples.len() > 40, "{}", samples.len());
    is.protocol(&mut s, Protocol::Ascii).unwrap();
    let (_, texts, _) = collect(&f, Duration::from_millis(300));
    assert!(texts.iter().any(|t| t.contains("infostream-ev") && t.contains(&format!(" {TOP_ID} "))), "{:?}", texts.first());
    let (_, stats) = f.finish();
    assert!(stats.pings_answered >= 3, "{stats:?}");
    assert!(fake.pongs() >= 3, "every ping got its pong: {}", fake.pongs());
    is.leave(&mut s, Leave::FreeSlotWhenAlone);
    s.logout().unwrap();
}

#[test]
fn a_feed_the_controller_ends_or_garbles_says_so_once() {
    for garble in [false, true] {
        let mut b = Behaviour::default();
        if garble {
            b.faults.ws_garbage_after_frames = Some(10);
        } else {
            b.faults.ws_close_after_frames = Some(10);
        }
        let fake = FakeRws2::start(b).unwrap();
        let mut s = session(&fake);
        let mut is = Istream::new();
        is.connect(&mut s).unwrap();
        is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
        let (ws, _) = feed::subscribe(&mut s, "/rw/_istream", 1).unwrap();
        let f = feed::spawn(ws, 1000);
        is.start(&mut s).unwrap();
        let (samples, _, ended) = collect(&f, Duration::from_secs(2));
        assert!((10..=500).contains(&samples.len()), "ten frames' worth: {}", samples.len());
        assert_eq!(ended.len(), 1);
        if garble {
            assert!(ended[0].contains("broke its own rules"), "{}", ended[0]);
        } else {
            assert!(ended[0].contains("code 1001"), "{}", ended[0]);
        }
        is.leave(&mut s, Leave::FreeSlotWhenAlone);
        s.logout().unwrap();
        assert!(fake.streams().is_empty());
    }
}

#[test]
fn a_wrong_password_is_a_login_failure_and_makes_no_session() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let mut s = Session::new(Target { host: "127.0.0.1".into(), port: fake.port(), scheme: Scheme::Http }, Credentials { user: "Default User".into(), password: "nope".into() });
    assert_eq!(s.get("/rw/system").unwrap_err(), Failure::Login);
    assert!(!s.has_session());
    assert_eq!(fake.live_sessions(), 0);
}

#[test]
fn floats_ints_and_strings_decode_from_the_feed() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    for n in [4001, 4100, 221] {
        assert!(matches!(is.define(&mut s, &MocDefine::native(n, rob(1), 0)), Defined::Id(_)));
    }
    let (ws, _) = feed::subscribe(&mut s, "/rw/_istream", 1).unwrap();
    let f = feed::spawn(ws, 10_000);
    is.start(&mut s).unwrap();
    let until = Instant::now() + Duration::from_millis(300);
    let mut kinds = std::collections::BTreeSet::new();
    while Instant::now() < until {
        if let Some(FeedEvent::Binary { data, .. }) = f.recv_timeout(Duration::from_millis(50)) {
            let mut recs = Vec::new();
            decode(&data, &mut recs, &mut Vec::new());
            for r in recs {
                kinds.insert(match r.values {
                    RecordValues::Float(_) => "float",
                    RecordValues::Int(_) => "int",
                    RecordValues::String(_) => "string",
                });
            }
        }
    }
    assert_eq!(kinds.into_iter().collect::<Vec<_>>(), ["float", "int", "string"]);
    is.leave(&mut s, Leave::FreeSlotWhenAlone);
    drop(f);
    s.logout().unwrap();
}

#[test]
#[ignore]
fn a_real_controller_streams_over_tls() {
    let Ok(spec) = std::env::var("SPY_RWS2_TARGET") else { return };
    let (host, port) = spec.rsplit_once(':').map(|(h, p)| (h.to_string(), p.parse().unwrap())).unwrap();
    let mut s = Session::new(Target { host, port, scheme: Scheme::Https }, Credentials::default_user());
    let sys = s.get("/rw/system").unwrap();
    assert_eq!(sys.status, 200);
    assert!(s.conn().certificate().is_some_and(|c| c.len() > 100));
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    is.protocol(&mut s, Protocol::Protobuf).unwrap();
    let a = is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
    let b = is.define(&mut s, &MocDefine::native(9876, rob(1), 0));
    let (Defined::Id(fast), Defined::Id(slow)) = (a.clone(), b.clone()) else { panic!("{a:?} {b:?}") };
    let (ws, sub) = feed::subscribe(&mut s, "/rw/_istream", 1).unwrap();
    eprintln!("subscribed {sub:?}; streams {fast} {slow}; certificate {} bytes", s.conn().certificate().unwrap().len());
    let f = feed::spawn(ws, 10_000);
    is.start(&mut s).unwrap();
    let (samples, _, ended) = collect(&f, Duration::from_secs(2));
    assert!(ended.is_empty(), "{ended:?}");
    let n_fast = samples.iter().filter(|(id, _)| *id == fast).count();
    let n_slow = samples.iter().filter(|(id, _)| *id == slow).count();
    eprintln!("samples: {n_fast} at 4 ms, {n_slow} at 24 ms");
    assert!(n_fast > 300 && n_slow > 50, "{n_fast} {n_slow}");
    let leaving = is.leave(&mut s, Leave::FreeSlotWhenAlone);
    eprintln!("leaving: {leaving:?}");
    assert_eq!(leaving.deleted, 2);
    let (_, stats) = f.finish();
    eprintln!("feed: {stats:?}");
    s.logout().unwrap();
}

#[test]
fn a_stream_another_program_holds_below_the_top_is_still_seen_before_leaving() {
    let fake = FakeRws2::start(Behaviour { held_streams: 3, ..Behaviour::default() }).unwrap();
    fake.release_held(TOP_ID);
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    assert_eq!(is.define(&mut s, &MocDefine::native(4001, rob(1), 0)), Defined::Id(TOP_ID));
    let left = is.leave(&mut s, Leave::FreeSlotWhenAlone);
    assert!(!left.disconnected, "{left:?}");
    assert!(left.note.contains("hold 2 stream(s)"), "{}", left.note);
    assert_eq!(fake.streams().values().filter(|x| x.owner == Owner::Held).count(), 2);
    assert_eq!(fake.streams().len(), 2, "the test streams are gone again");
    assert!(fake.peak_streams() <= ALONE_TEST as usize);
}

#[test]
fn streams_whose_answers_were_lost_are_found_and_removed() {
    let mut b = Behaviour { held_streams: 12, ..Behaviour::default() };
    b.faults.swallow_define_answer_every = Some(4);
    let fake = FakeRws2::start(b).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    for i in 0..10u8 {
        let _ = is.define(&mut s, &MocDefine::native(4001, rob(1), i % 6));
    }
    assert_eq!(is.unknown_defines(), 2);
    assert_eq!(fake.streams().len(), 12 + 10);
    fake.with(|b| b.faults.swallow_define_answer_every = None);
    let left = is.leave(&mut s, Leave::FreeSlotWhenAlone);
    assert_eq!((left.unknown_defines, left.still_defined.len()), (0, 0), "{left:?}");
    assert_eq!(fake.streams().len(), 12, "only the other program's are left");
}

#[test]
fn a_lost_request_that_never_made_a_stream_is_not_counted_against_leaving() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
    fake.with(|b| b.faults.stall_ms_on = Some(("/rw/_istream/moc".into(), 900)));
    s.set_deadline(Duration::from_millis(300));
    assert!(matches!(is.define(&mut s, &MocDefine::native(4002, rob(1), 0)), Defined::Unknown(_)));
    fake.with(|b| b.faults.stall_ms_on = None);
    std::thread::sleep(Duration::from_millis(900));
    s.set_deadline(Duration::from_secs(5));
    let left = is.leave(&mut s, Leave::FreeSlotWhenAlone);
    assert_eq!(left.unknown_defines, 0, "{left:?}");
    assert!(left.disconnected, "{left:?}");
    assert!(fake.streams().is_empty());
}

#[test]
fn a_garbled_define_answer_counts_as_a_stream_that_may_exist() {
    let mut b = Behaviour::default();
    b.faults.garble_define_answer_at = Some(2);
    let fake = FakeRws2::start(b).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
    let d = is.define(&mut s, &MocDefine::native(4002, rob(1), 0));
    assert!(matches!(d, Defined::Unknown(_)), "{d:?}");
    assert_eq!(is.unknown_defines(), 1);
    is.leave(&mut s, Leave::FreeSlotWhenAlone);
    assert!(fake.streams().is_empty(), "{:?}", fake.streams());
}

#[test]
fn a_busy_controller_never_costs_a_signal() {
    let mut b = Behaviour::default();
    b.faults.busy_every = Some(5);
    let fake = FakeRws2::start(b).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    for i in 0..6u8 {
        let d = is.define(&mut s, &MocDefine::native(4001, rob(1), i));
        assert!(matches!(d, Defined::Id(_)), "{d:?}");
    }
    assert!(s.busy_answers() >= 1);
}

#[test]
fn a_program_running_keeps_the_place_and_sends_no_disconnect() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
    let left = is.leave(&mut s, Leave::KeepSlotWhileRunning);
    assert!(!left.disconnected && left.note.contains("a program is running"), "{left:?}");
    assert!(fake.streams().is_empty());
    assert!(!fake.requests().iter().any(|(_, p, _)| p.contains("streamdisconnect")));
}

#[test]
fn a_feed_nobody_reads_any_more_still_shuts_down() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
    let (ws, _) = feed::subscribe(&mut s, "/rw/_istream", 1).unwrap();
    let f = feed::spawn(ws, 3);
    is.start(&mut s).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    assert!(f.dropped() > 0, "the queue is full");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(f);
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(5)).expect("the feed closed");
}

#[test]
fn a_feed_whose_other_end_is_dead_ends_instead_of_staying_silent() {
    let mut b = Behaviour::default();
    b.faults.ws_dead_after_frames = Some(5);
    let fake = FakeRws2::start(b).unwrap();
    let mut s = session(&fake);
    let mut is = Istream::new();
    is.connect(&mut s).unwrap();
    is.define(&mut s, &MocDefine::native(4001, rob(1), 0));
    let (ws, _) = feed::subscribe(&mut s, "/rw/_istream", 1).unwrap();
    let f = feed::spawn_with(ws, 1000, Duration::from_millis(300), Duration::from_millis(1200));
    is.start(&mut s).unwrap();
    let (samples, _, ended) = collect(&f, Duration::from_secs(4));
    assert!(!samples.is_empty());
    assert_eq!(ended.len(), 1);
    assert!(ended[0].contains("went silent"), "{ended:?}");
}

#[test]
fn a_quiet_but_living_feed_is_kept() {
    let fake = FakeRws2::start(Behaviour::default()).unwrap();
    let mut s = session(&fake);
    let (ws, _) = feed::subscribe(&mut s, "/rw/_istream", 1).unwrap();
    let f = feed::spawn_with(ws, 1000, Duration::from_millis(300), Duration::from_millis(1200));
    let (samples, _, ended) = collect(&f, Duration::from_secs(3));
    assert!(samples.is_empty() && ended.is_empty(), "{ended:?}");
}

#[test]
fn a_newcomers_streams_are_never_taken_for_lost_ones() {
    let mut b = Behaviour::default();
    b.faults.swallow_define_answer_every = Some(2);
    let fake = FakeRws2::start(b).unwrap();
    let (mut a, mut other) = (session(&fake), session(&fake));
    let (mut mine, mut theirs) = (Istream::new(), Istream::new());
    mine.connect(&mut a).unwrap();
    theirs.connect(&mut other).unwrap();
    mine.define(&mut a, &MocDefine::native(4001, rob(1), 0));
    mine.define(&mut a, &MocDefine::native(4001, rob(1), 1));
    fake.with(|b| b.faults.swallow_define_answer_every = None);
    for i in 0..3 {
        assert!(matches!(theirs.define(&mut other, &MocDefine::native(4002, rob(1), i)), Defined::Id(_)));
    }
    let ids: Vec<u32> = theirs.mine().keys().copied().collect();
    let left = mine.leave(&mut a, Leave::FreeSlotWhenAlone);
    assert!(!left.disconnected && left.unknown_defines == 1, "{left:?}");
    let deleted: Vec<String> = fake.requests().into_iter().filter(|(m, _, _)| m == "DELETE").map(|r| r.1).collect();
    assert!(ids.iter().all(|i| !deleted.contains(&format!("/rw/_istream/moc/{i}"))), "{ids:?} {deleted:?}");
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below.max(1) as u64) as usize
    }
    fn hurt(&mut self, good: &[u8]) -> Vec<u8> {
        let mut b = good.to_vec();
        for _ in 0..=self.roll(6) {
            if b.is_empty() {
                break;
            }
            let at = self.roll(b.len());
            match self.roll(5) {
                0 => b[at] = self.roll(256) as u8,
                1 => b.truncate(at),
                2 => {
                    b.remove(at);
                }
                3 => b.insert(at, b"<>&;\"'=/ \r\n\0"[self.roll(12)]),
                _ => {
                    let end = (at + self.roll(40)).min(b.len());
                    let piece = b[at..end].to_vec();
                    b.splice(at..at, piece);
                }
            }
        }
        b
    }
}

#[test]
fn no_damaged_answer_ever_crashes_a_reader() {
    use spy_core::rws2::{ws, xhtml};
    let page = r#"<?xml version="1.0"?><html><head><base href="https://x/"/></head><body><!-- c --><div class="state"><a href="1?a=1&amp;b=2" rel="last"/><ul><li class="ms-jointtarget" title="ROB_1"><span class="rax_1">18.0&#176;&#xB0;</span><span class="msg">x code:-1 icode:-50133</span><ul><li class="deep"><span class='q'>é</span></li></ul></li></ul></div></body></html>"#;
    let http = b"HTTP/1.1 201 Created\r\nLocation: /rw/_istream/moc/9\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
    let frames = [ws::encode_frame(2, &[7u8; 200], None), ws::encode_frame(9, b"spy", Some([1, 2, 3, 4])), ws::encode_frame(1, &[b'a'; 70_000], None)].concat();
    let recs = [spy_core::sample::Record { stream: 215, kind: spy_core::sample::ValueKind::Float, stamps: vec![100, 104], values: RecordValues::Float(vec![0.5, -1.25]) }];
    let live = spy_core::sample::encode_rad(0, 0, &recs, None)[16..].to_vec();
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    let until = Instant::now() + Duration::from_secs(8);
    for round in 0..60_000 {
        if Instant::now() > until {
            assert!(round > 2_000, "only {round} rounds");
            break;
        }
        let doc = xhtml::parse(&String::from_utf8_lossy(&dice.hurt(page.as_bytes())));
        let _ = (doc.status().and_then(|s| s.icode()), doc.link("last"));
        let _ = spy_core::rws::parse_response(&dice.hurt(http));
        let mut rest = dice.hurt(&frames);
        while let Ok(Some((_, used))) = ws::take_frame(&rest, 1 << 20) {
            assert!(used > 0);
            rest.drain(..used);
        }
        let (mut out, mut defects) = (Vec::new(), Vec::new());
        let _ = decode(&dice.hurt(&live), &mut out, &mut defects);
        for r in &out {
            assert_eq!(r.stamps.len(), r.values.len(), "a stamp for every value");
        }
    }
}

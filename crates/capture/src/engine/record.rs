use super::*;

const JOINTS_EVERY: Duration = Duration::from_millis(100);
const DRIVES_EVERY: Duration = Duration::from_secs(1);
const REPORT_EVERY: Duration = Duration::from_millis(500);
const POLL_DEADLINE: Duration = Duration::from_secs(3);
const SHORTEST: Duration = Duration::from_secs(60);
const SILENCE: Duration = Duration::from_millis(2500);
const REOPENED_AT_MOST: u32 = 3;
const MOVED_DEGREES: f64 = 2.0;
const POSITION: u32 = 4000;
const GRAVITY_AXIS: u8 = 1;

#[derive(Debug)]
pub(super) struct Reference {
    rows: String,
    live_pages: Vec<String>,
    ranges: BTreeMap<u8, (f64, f64)>,
}

impl Default for Reference {
    fn default() -> Reference {
        Reference { rows: "pc_ms\tround_trip_ms\tname\tvalue\n".into(), live_pages: Vec::new(), ranges: BTreeMap::new() }
    }
}

impl Reference {
    pub fn table(&self) -> &str {
        &self.rows
    }
    pub fn watch(&mut self, path: &str) {
        self.live_pages.push(path.into());
    }
    fn add(&mut self, at_ms: u64, took: Duration, name: &str, value: &str) {
        self.rows += &format!("{at_ms}\t{:.1}\t{}\t{}\n", took.as_secs_f64() * 1000.0, clean(name), clean(value));
    }
    fn joint(&mut self, axis: u8, degrees: f64) {
        let r = self.ranges.entry(axis).or_insert((degrees, degrees));
        *r = (r.0.min(degrees), r.1.max(degrees));
    }
    fn moved(&self, axes: u8) -> Vec<bool> {
        (0..axes).map(|a| self.ranges.get(&a).is_some_and(|(lo, hi)| hi - lo >= MOVED_DEGREES)).collect()
    }
}

pub(super) fn axes_words(moved: &[bool], want: bool) -> String {
    moved.iter().enumerate().filter(|(_, m)| **m == want).map(|(i, _)| (i + 1).to_string()).collect::<Vec<_>>().join(", ")
}

impl Run {
    pub(super) fn recording_sets(&self) -> Vec<Vec<(u32, u8)>> {
        let unit = self.unit0().0;
        let mut proven: BTreeMap<u32, BTreeSet<u8>> = BTreeMap::new();
        for r in self.sweep_rows.values().chain(&self.extra_rows).filter(|r| r.outcome == VALID && r.key.unit == unit.as_str()) {
            proven.entry(r.key.number).or_default().insert(r.key.axis);
        }
        let core: Vec<(u32, u8)> = proven.get(&POSITION).into_iter().flatten().map(|a| (POSITION, *a)).collect();
        let mut ranked = Vec::new();
        for c in &self.plan_rows {
            let Some(axes) = proven.get(&c.number).filter(|_| c.number != POSITION) else { continue };
            for (nth, a) in std::iter::once(&GRAVITY_AXIS).filter(|a| axes.contains(a)).chain(axes.iter().filter(|a| **a != GRAVITY_AXIS)).enumerate() {
                let tier = match (nth, c.physical, c.select == "unknown", c.group) {
                    (0, true, ..) => 0,
                    (0, _, true, Group::D) => 3,
                    (0, _, true, _) => 1,
                    (1, true, ..) => 2,
                    (0, ..) => 4,
                    (_, true, ..) => 5,
                    _ => 6,
                };
                ranked.push((tier, nth, ranked.len(), (c.number, *a)));
            }
        }
        ranked.sort_unstable();
        let room = self.together.saturating_sub(core.len()).max(1);
        ranked.chunks(room).map(|c| core.iter().copied().chain(c.iter().map(|r| r.3)).collect()).collect()
    }

    fn wait_for_the_start(&mut self) -> Result<(), String> {
        if !self.plan.interactive {
            return Ok(());
        }
        let _ = self.tx.send(Event::MotionReady { seconds: self.plan.record_seconds });
        let asked = Instant::now();
        let mut touched = Instant::now();
        loop {
            if let Some(why) = self.halted() {
                return Err(why);
            }
            if self.ctl.motion_skip.load(Ordering::Relaxed) {
                return Err("you skipped the recording".into());
            }
            if self.ctl.motion_start.load(Ordering::Relaxed) {
                return Ok(());
            }
            if asked.elapsed() > MOTION_WAIT {
                return Err("nobody started the recording within 20 minutes".into());
            }
            if self.feed.is_some() {
                let _ = self.take_feed_event("waiting", Duration::from_millis(100), &BTreeMap::new(), &mut BTreeMap::new());
            } else {
                std::thread::sleep(Duration::from_millis(100));
            }
            if touched.elapsed() >= KEEP_SESSION {
                touched = Instant::now();
                let _ = self.get_text("/rw/panel/ctrl-state");
            }
        }
    }

    pub(super) fn motion(&mut self) -> (StepState, String) {
        if self.plan.record_seconds == 0 {
            return (StepState::Skipped, "recording was switched off".into());
        }
        let sets = self.recording_sets();
        if sets.is_empty() {
            return (StepState::Skipped, "no valid signal to record".into());
        }
        if let Err(why) = self.wait_for_the_start() {
            self.report.motion = why.clone();
            return (StepState::Skipped, why);
        }
        let unit = self.unit0();
        let started = Instant::now();
        let until = started + Duration::from_secs(u64::from(self.plan.record_seconds));
        let mut left_out: BTreeSet<u32> = BTreeSet::new();
        let mut samples = 0;
        let mut done = 0;
        let mut broke = None;
        if let Some(s) = self.session.as_mut() {
            s.set_deadline(POLL_DEADLINE);
        }
        while Instant::now() < until && self.halted().is_none() && !self.ctl.motion_end.load(Ordering::Relaxed) && self.budget_left > 0 && (done < sets.len() || started.elapsed() < SHORTEST) {
            let set = &sets[done % sets.len()];
            done += 1;
            match self.record_set(done, set, &unit, until, &mut left_out, &mut samples) {
                Ok(()) => broke = None,
                Err(e) => {
                    self.line(&format!("recording, set {done}: {e}"));
                    if broke.is_some() {
                        break;
                    }
                    broke = Some(e);
                }
            }
            for e in self.new_errors() {
                self.note_error(&e);
            }
        }
        if let Some(s) = self.session.as_mut() {
            s.set_deadline(spy_core::rws2::session::REQUEST_DEADLINE);
        }
        self.finish_motion(started.elapsed(), done, samples, &left_out, unit.1, broke)
    }

    fn finish_motion(&mut self, took: Duration, sets: usize, samples: u64, left_out: &BTreeSet<u32>, axes: u8, broke: Option<String>) -> (StepState, String) {
        if !left_out.is_empty() {
            let list: Vec<String> = left_out.iter().map(|n| n.to_string()).collect();
            self.line(&format!("not recorded, refused this time: {}", list.join(", ")));
        }
        let moved = self.reference.moved(axes);
        let still = axes_words(&moved, false);
        self.report.motion_sets = sets;
        self.report.motion_left_out = left_out.iter().copied().collect();
        self.report.axes_moved = moved.clone();
        let mut text = format!("{} signals in {sets} set(s) over {:.0} s, {samples} samples", self.motion_rows.len(), took.as_secs_f64());
        if self.reference.ranges.is_empty() {
            text += "; the joint angles could not be read";
        } else if still.is_empty() {
            text += "; every axis moved";
        } else {
            text += &format!("; axis {still} did not move");
        }
        if !left_out.is_empty() {
            text += &format!("; {} signal(s) refused", left_out.len());
        }
        self.report.motion = text.clone();
        if samples == 0 {
            return (StepState::Failed, text);
        }
        match broke {
            Some(e) => (StepState::Partial, format!("{text}; it broke off ({e})")),
            None => (StepState::Done, text),
        }
    }

    fn record_set(&mut self, nth: usize, set: &[(u32, u8)], unit: &(MechUnit, u8), until: Instant, left_out: &mut BTreeSet<u32>, samples: &mut u64) -> Result<(), String> {
        let phase = format!("motion-{nth:02}");
        let mut keys = BTreeMap::new();
        for (n, a) in set {
            if self.halted().is_some() || self.budget_left == 0 {
                break;
            }
            if left_out.contains(n) {
                continue;
            }
            match self.define(&MocDefine::native(*n, unit.0.clone(), *a)) {
                Defined::Id(id) => {
                    keys.insert(id, Key { number: *n, unit: unit.0.as_str().into(), axis: *a });
                }
                Defined::Refused(r) if r.is_about_the_signal() => {
                    left_out.insert(*n);
                }
                Defined::Refused(_) | Defined::Unknown(_) => {}
            }
        }
        if keys.is_empty() {
            return Err("none of its signals could be set up".into());
        }
        let result = self.record_streams(&phase, &keys, unit, until, samples);
        self.delete_all_mine(&phase);
        let stats = result?;
        for (id, k) in keys {
            let mut row = Row { outcome: RECORDED, stream: Some(id), set: Some(nth), ..Row::new(k.clone(), &self.candidate(k.number)) };
            row.stats = stats.get(&id).cloned().unwrap_or_default();
            self.motion_rows.push(row);
        }
        Ok(())
    }

    fn candidate(&self, number: u32) -> Candidate {
        self.plan_rows.iter().find(|c| c.number == number).cloned().unwrap_or_else(|| Candidate::unknown(number))
    }

    fn record_streams(&mut self, phase: &str, keys: &BTreeMap<u32, Key>, unit: &(MechUnit, u8), until: Instant, samples: &mut u64) -> Result<BTreeMap<u32, StreamStats>, String> {
        self.ensure_feed()?;
        let s = self.session.as_mut().ok_or("no session")?;
        self.istream.start(s).map_err(|r| r.meaning())?;
        let set_end = until.min(Instant::now() + Duration::from_millis(self.plan.set_ms));
        let mut stats = BTreeMap::new();
        let (mut heard, mut reopened) = (Instant::now(), 0);
        let (mut joints, mut drives, mut told) = (None::<Instant>, None::<Instant>, None::<Instant>);
        let due = |last: Option<Instant>, every: Duration| last.is_none_or(|t| t.elapsed() >= every);
        while Instant::now() < set_end && !self.gone() && !self.stopping() && !self.ctl.motion_end.load(Ordering::Relaxed) {
            let dead = match self.take_feed_event(phase, Duration::from_millis(20), keys, &mut stats) {
                Ok(0) => heard.elapsed() > SILENCE,
                Ok(n) => {
                    *samples += n;
                    heard = Instant::now();
                    false
                }
                Err(_) => true,
            };
            if dead {
                reopened += 1;
                if reopened > REOPENED_AT_MOST {
                    return Err("the live feed stays silent".into());
                }
                self.line(&format!("{phase}: nothing arrives; opening the live feed again"));
                self.close_feed();
                self.ensure_feed()?;
                let s = self.session.as_mut().ok_or("no session")?;
                self.istream.start(s).map_err(|r| r.meaning())?;
                heard = Instant::now();
            }
            if due(joints, JOINTS_EVERY) {
                joints = Some(Instant::now());
                self.read_joints(&unit.0);
            }
            if due(drives, DRIVES_EVERY) {
                drives = Some(Instant::now());
                self.read_drives();
            }
            if due(told, REPORT_EVERY) {
                told = Some(Instant::now());
                let left_s = until.saturating_duration_since(Instant::now()).as_secs() as u32;
                let _ = self.tx.send(Event::Recording { left_s, samples: *samples, moved: self.reference.moved(unit.1) });
            }
        }
        *samples += self.stop_streams(phase, keys, &mut stats);
        Ok(stats)
    }

    fn timed_page(&mut self, path: &str) -> Option<(xhtml::Doc, u64, Duration)> {
        let (t0, asked) = (Instant::now(), wall_ms(SystemTime::now()));
        let text = self.get_text(path)?;
        let took = t0.elapsed();
        Some((xhtml::parse(&text), asked + took.as_millis() as u64 / 2, took))
    }

    fn read_joints(&mut self, unit: &MechUnit) {
        let Some((doc, at, took)) = self.timed_page(&format!("/rw/motionsystem/mechunits/{}/jointtarget", unit.as_str())) else { return };
        for (name, value) in doc.items.iter().flat_map(|i| &i.spans) {
            let Some(axis) = name.strip_prefix("rax_").and_then(|a| a.parse::<u8>().ok()).filter(|a| (1..=6).contains(a)) else { continue };
            self.reference.add(at, took, name, value);
            if let Ok(v) = value.trim().parse::<f64>()
                && v.is_finite()
            {
                self.reference.joint(axis - 1, v);
            }
        }
    }

    fn read_drives(&mut self) {
        for path in self.reference.live_pages.clone() {
            let Some((doc, at, took)) = self.timed_page(&path) else { continue };
            for i in doc.items.iter().filter(|i| i.class.starts_with("dev-prop") && pages::is_live(&i.title)) {
                self.reference.add(at, took, &i.title, i.span("value").unwrap_or(""));
            }
        }
    }
}

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::thread::JoinHandle;

use eframe::egui::{self, RichText, vec2};
use spy_core::rws2::session::Credentials;

use crate::engine::{self, Control, Event, Finish, Plan, Question, StepId, StepState};
use crate::theme::{self, b};

pub const TITLE: &str = "OmniCore capture for ABB Signal Spy";
const KEEP_LINES: usize = 400;

enum Motion {
    Hidden,
    Ready { seconds: u32 },
    Recording { left_s: u32, samples: u64, moved: Vec<bool> },
}

const MAILABLE: u64 = 20_000_000;
const STILL: &str = "The robot stands still and isn't in production. TuneMaster and RobotStudio are closed on every PC connected to this controller.";

pub fn not_moved_yet(moved: &[bool]) -> Option<String> {
    let still: Vec<String> = moved.iter().enumerate().filter(|(_, m)| !**m).map(|(i, _)| (i + 1).to_string()).collect();
    if moved.is_empty() || still.is_empty() { None } else { Some(format!("not moved yet: axis {}", still.join(", "))) }
}

struct Running {
    ctl: Arc<Control>,
    rx: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

pub struct CaptureApp {
    pub host: String,
    pub user: String,
    pub password: String,
    show_password: bool,
    tools_closed: bool,
    notes_ok: bool,
    out_root: PathBuf,
    running: Option<Running>,
    steps: Vec<(StepId, StepState, String)>,
    lines: VecDeque<String>,
    progress: String,
    motion: Motion,
    question: Option<Question>,
    finished: Option<Finish>,
    closing: bool,
    copied: bool,
    #[cfg(test)]
    tweak: Option<fn(&mut Plan)>,
}

fn waiting_steps() -> Vec<(StepId, StepState, String)> {
    StepId::ALL.iter().map(|id| (*id, StepState::Waiting, String::new())).collect()
}

pub fn default_out_root() -> PathBuf {
    crate::paths::documents().join("OmniCore capture")
}

impl CaptureApp {
    pub fn new(cc: &eframe::CreationContext<'_>, out_root: PathBuf) -> CaptureApp {
        theme::install(&cc.egui_ctx);
        CaptureApp {
            host: "192.168.125.1".into(),
            user: spy_core::rws::DEFAULT_USER.into(),
            password: "robotics".into(),
            show_password: false,
            tools_closed: false,
            notes_ok: false,
            out_root,
            running: None,
            steps: waiting_steps(),
            lines: VecDeque::new(),
            progress: String::new(),
            motion: Motion::Hidden,
            question: None,
            finished: None,
            closing: false,
            copied: false,
            #[cfg(test)]
            tweak: None,
        }
    }

    pub fn filled_in(mut self, host: Option<String>, user: Option<String>) -> CaptureApp {
        self.host = host.unwrap_or(self.host);
        self.user = user.unwrap_or(self.user);
        self
    }

    fn start_over(&mut self) {
        self.running = None;
        self.finished = None;
        self.steps = waiting_steps();
        self.lines.clear();
        self.progress.clear();
        self.motion = Motion::Hidden;
        self.question = None;
        self.copied = false;
    }

    pub fn can_start(&self) -> bool {
        self.running.is_none() && self.finished.is_none() && !self.host.trim().is_empty() && !self.user.trim().is_empty() && self.tools_closed && self.notes_ok
    }

    pub fn start(&mut self) {
        let creds = Credentials { user: self.user.trim().to_string(), password: self.password.clone() };
        let (host, port, scheme) = crate::parse_address(&self.host);
        let mut plan = Plan::new(&host, creds, self.out_root.clone());
        plan.port = port;
        plan.scheme = scheme;
        #[cfg(test)]
        if let Some(t) = self.tweak {
            t(&mut plan);
        }
        let ctl = Arc::new(Control::default());
        let (tx, rx) = channel();
        let c2 = ctl.clone();
        let thread = std::thread::Builder::new().name("capture".into()).spawn(move || engine::run(plan, c2, tx)).ok();
        if thread.is_none() {
            self.finished = Some(Finish { folder: self.out_root.clone(), zip: None, zip_bytes: 0, lines: vec![], streamed: false, problem: Some("Windows would not start the run. Close some programs and try again.".into()) });
        }
        self.running = Some(Running { ctl, rx, thread });
    }

    fn take_events(&mut self) {
        let Some(r) = &self.running else { return };
        let events: Vec<Event> = r.rx.try_iter().collect();
        for e in events {
            match e {
                Event::Step(id, st, text) => {
                    if id == StepId::Motion && st != StepState::Running {
                        self.motion = Motion::Hidden;
                    }
                    if let Some(s) = self.steps.iter_mut().find(|s| s.0 == id) {
                        s.1 = st;
                        s.2 = text;
                    }
                }
                Event::Line(l) => {
                    self.lines.push_back(l);
                    while self.lines.len() > KEEP_LINES {
                        self.lines.pop_front();
                    }
                }
                Event::Progress(p) => self.progress = p,
                Event::Ask(q) => self.question = Some(q),
                Event::Answered => self.question = None,
                Event::MotionReady { seconds } => self.motion = Motion::Ready { seconds },
                Event::Recording { left_s, samples, moved } => self.motion = Motion::Recording { left_s, samples, moved },
                Event::Finished(f) => {
                    self.motion = Motion::Hidden;
                    self.question = None;
                    self.progress.clear();
                    self.finished = Some(f);
                }
            }
        }
        if let Some(r) = self.running.as_mut()
            && r.thread.as_ref().is_some_and(|t| t.is_finished())
        {
            if let Some(t) = r.thread.take() {
                let _ = t.join();
            }
            if self.finished.is_none() {
                self.finished = Some(Finish { folder: self.out_root.clone(), zip: None, zip_bytes: 0, lines: vec![], streamed: false, problem: Some("The run ended unexpectedly. The folder may still hold what was gathered.".into()) });
            }
        }
    }

    fn engine_done(&self) -> bool {
        self.running.as_ref().is_none_or(|r| r.thread.is_none())
    }

    fn form(&mut self, ui: &mut egui::Ui) {
        ui.label("This reads information and test signals from an ABB OmniCore controller and saves them in one file for the ABB Signal Spy developer. It only reads: nothing on the controller is changed. It takes 10 to 20 minutes. Near the end it asks you to move the robot for up to three minutes; until then the robot should stand still.");
        ui.add_space(10.0);
        let label_w = 180.0;
        let field = |ui: &mut egui::Ui, name: &str, add: &mut dyn FnMut(&mut egui::Ui) -> egui::Response| {
            ui.horizontal(|ui| {
                let label = ui.label(b(name));
                ui.add_space((label_w - label.rect.width()).max(0.0));
                add(ui).labelled_by(label.id);
            });
        };
        field(ui, "controller address", &mut |ui| {
            ui.add_sized([360.0, theme::CONTROL_H], egui::TextEdit::singleline(&mut self.host).hint_text("192.168.125.1").vertical_align(egui::Align::Center))
        });
        ui.horizontal(|ui| {
            ui.add_space(label_w + ui.spacing().item_spacing.x);
            ui.add(egui::Label::new(RichText::new("192.168.125.1 with the cable in the service port (marked MGMT), where it is switched on by default. Another network port works only if Robot Web Services is switched on for it.").color(theme::INK2)).wrap());
        });
        field(ui, "user", &mut |ui| {
            ui.add_sized([360.0, theme::CONTROL_H], egui::TextEdit::singleline(&mut self.user).vertical_align(egui::Align::Center))
        });
        field(ui, "password", &mut |ui| {
            let typed = ui.add_sized([360.0, theme::CONTROL_H], egui::TextEdit::singleline(&mut self.password).password(!self.show_password).vertical_align(egui::Align::Center));
            ui.checkbox(&mut self.show_password, "show");
            typed
        });
        ui.add_space(12.0);
        tick(ui, &mut self.tools_closed, STILL);
        ui.add_space(4.0);
        tick(ui, &mut self.notes_ok, &format!("I understand it adds up to {} short notes to the controller's event log (\"No signals available\"). They are harmless, but the log is small, so older entries drop out. A copy of the whole log is saved for you first.", engine::DEFAULT_BUDGET));
        ui.add_space(16.0);
        let ok = self.can_start();
        if ui.horizontal(|ui| theme::primary(ui, "start", ok)).inner.clicked() && ok {
            self.start();
        }
        if !ok {
            ui.label(RichText::new(if self.host.trim().is_empty() { "Type the controller's address first." } else { "Tick both boxes to start." }).color(theme::AMBER));
        }
        ui.add_space(6.0);
        ui.label(RichText::new(format!("The result goes to {}. Nothing is sent anywhere: you send the file yourself.", self.out_root.display())).color(theme::INK2));
        egui::CollapsingHeader::new(b("what is in the file")).default_open(false).show(ui, |ui| {
            ui.label("The controller's name, serial numbers, RobotWare version, options, robot type, drive and motor setup; what each signal number answered; the recording; and the event-log entries made during the run. No password, no robot programs, no I/O.");
        });
    }

    fn steps_view(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("steps").num_columns(3).spacing(vec2(14.0, 6.0)).show(ui, |ui| {
            for (id, st, text) in &self.steps {
                let word = st.word();
                ui.label(b(word).color(theme::state_color(word)));
                ui.label(b(id.title()));
                ui.add(egui::Label::new(RichText::new(text.as_str()).color(theme::INK2)).wrap());
                ui.end_row();
            }
        });
        if !self.progress.is_empty() && self.finished.is_none() {
            ui.add_space(6.0);
            ui.label(RichText::new(&self.progress).color(theme::AMBER));
        }
    }

    fn motion_view(&mut self, ui: &mut egui::Ui) {
        let Some(r) = &self.running else { return };
        let ctl = r.ctl.clone();
        let frame = egui::Frame::new().fill(theme::SHEET).stroke(egui::Stroke::new(2.0, theme::AMBER)).inner_margin(16.0);
        match self.motion {
            Motion::Hidden => {}
            Motion::Ready { seconds } => {
                frame.show(ui, |ui| {
                    ui.heading(RichText::new("Move the robot now").color(theme::AMBER));
                    ui.label(format!("Start a program, or jog the robot so that every axis moves, then press start recording. The recording takes up to {seconds} seconds. Keep the robot moving until it ends; big moves of all axes are best."));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if theme::primary(ui, "start recording", true).clicked() {
                            ctl.motion_start.store(true, Ordering::Relaxed);
                        }
                        if theme::plain(ui, "I can't move it: skip this part").clicked() {
                            ctl.motion_skip.store(true, Ordering::Relaxed);
                        }
                    });
                });
            }
            Motion::Recording { left_s, samples, ref moved } => {
                frame.show(ui, |ui| {
                    ui.heading(RichText::new(format!("Recording: {left_s} s left")).color(theme::AMBER));
                    ui.label(format!("{samples} samples so far. Keep the robot moving."));
                    match not_moved_yet(moved) {
                        Some(t) => ui.label(b(t).color(theme::AMBER)),
                        None => ui.label(b("every axis has moved").color(theme::GREEN)),
                    };
                    if theme::plain(ui, "the robot has stopped: end the recording now").clicked() {
                        ctl.motion_end.store(true, Ordering::Relaxed);
                    }
                });
            }
        }
    }

    fn stop_view(&mut self, ui: &mut egui::Ui) {
        let Some(r) = self.running.as_ref().filter(|_| self.finished.is_none() && !self.closing) else { return };
        if r.ctl.stop.load(Ordering::Relaxed) {
            ui.label(b("Stopping: cleaning up on the controller and packing what was gathered.").color(theme::AMBER));
        } else if theme::plain(ui, "stop and clean up").clicked() {
            r.ctl.stop.store(true, Ordering::Relaxed);
        }
        ui.add_space(6.0);
    }

    fn question_view(&mut self, ui: &mut egui::Ui) {
        let (Some(q), Some(r)) = (&self.question, &self.running) else { return };
        let ctl = r.ctl.clone();
        egui::Frame::new().fill(theme::SHEET).stroke(egui::Stroke::new(2.0, theme::AMBER)).inner_margin(16.0).show(ui, |ui| {
            ui.heading(RichText::new(&q.title).color(theme::AMBER));
            ui.label(&q.text);
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if theme::plain(ui, &q.go).clicked() {
                    ctl.go_on.store(true, Ordering::Relaxed);
                }
                if theme::plain(ui, "stop and finish").clicked() {
                    ctl.stop.store(true, Ordering::Relaxed);
                }
            });
        });
    }

    fn finished_view(&mut self, ui: &mut egui::Ui) {
        let Some(f) = self.finished.clone() else { return };
        let edge = if f.problem.is_some() || f.zip.is_none() { theme::AMBER } else { theme::GREEN };
        let mut again = false;
        egui::Frame::new().fill(theme::SHEET).stroke(egui::Stroke::new(2.0, edge)).inner_margin(16.0).show(ui, |ui| {
            if let Some(p) = &f.problem {
                ui.heading(RichText::new("That didn't work").color(edge));
                ui.add(egui::Label::new(p).wrap());
                again = ui.horizontal(|ui| theme::primary(ui, "try again", !self.closing)).inner.clicked();
                ui.add_space(8.0);
            }
            match &f.zip {
                Some(z) => {
                    if f.problem.is_some() {
                        ui.label("If it keeps failing, please send this file:");
                    } else {
                        ui.heading(RichText::new("Finished. Please send this file:").color(edge));
                    }
                    ui.add(egui::Label::new(b(z.display().to_string()).size(19.0)).wrap());
                    if f.zip_bytes > MAILABLE {
                        ui.label(format!("It is {:.0} MB, too big for most e-mail: use a file-sharing site such as WeTransfer or Google Drive.", f.zip_bytes as f64 / 1e6));
                    }
                    ui.horizontal_wrapped(|ui| {
                        let show = if f.problem.is_some() { theme::plain(ui, "show the file") } else { theme::primary(ui, "show the file", true) };
                        if show.clicked() {
                            show_in_folder(z);
                        }
                        if theme::plain(ui, if self.copied { "copied" } else { "copy where it is" }).clicked() {
                            ui.ctx().copy_text(z.display().to_string());
                            self.copied = true;
                        }
                    });
                }
                None if f.problem.is_none() => {
                    ui.heading(RichText::new("Finished, but no zip file was made").color(edge));
                    ui.label(format!("Please send the folder {} instead (right-click it, Send to, Compressed folder).", f.folder.display()));
                    if theme::plain(ui, "open the folder").clicked() {
                        show_in_folder(&f.folder);
                    }
                }
                None => {}
            }
            ui.add_space(8.0);
            for l in &f.lines {
                ui.add(egui::Label::new(RichText::new(l).color(theme::INK2)).wrap());
            }
        });
        if again && self.engine_done() {
            self.start_over();
        }
    }
}

fn tick(ui: &mut egui::Ui, on: &mut bool, text: &str) {
    ui.horizontal_top(|ui| {
        let mark = ui.add(egui::Checkbox::without_text(on));
        let words = ui.add(egui::Label::new(text).wrap().sense(egui::Sense::click()));
        if words.clicked() {
            *on = !*on;
        }
        let ticked = *on;
        mark.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, ticked, text));
    });
}

pub fn show_in_folder(p: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = p;
    }
}

impl eframe::App for CaptureApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.take_events();
        let close = ctx.input(|i| i.viewport().close_requested());
        if close && !self.engine_done() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if let Some(r) = &self.running {
                r.ctl.stop.store(true, Ordering::Relaxed);
            }
            self.closing = true;
        }
        if self.closing && self.engine_done() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.running.is_some() && !self.engine_done() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(1000.0));
                ui.heading(TITLE);
                ui.add_space(6.0);
                if self.running.is_none() {
                    self.form(ui);
                    return;
                }
                if self.closing {
                    ui.label(b("Stopping and cleaning up on the controller; the window closes by itself when that is done.").color(theme::AMBER));
                }
                self.stop_view(ui);
                self.finished_view(ui);
                self.question_view(ui);
                self.motion_view(ui);
                ui.add_space(8.0);
                self.steps_view(ui);
                ui.add_space(12.0);
                egui::CollapsingHeader::new(b("details")).default_open(false).show(ui, |ui| {
                    for l in &self.lines {
                        ui.add(egui::Label::new(RichText::new(l).monospace().color(theme::INK2)).wrap());
                    }
                });
            });
        });
    }
}

#[cfg(test)]
mod shots {
    use super::*;
    use egui_kittest::kittest::Queryable;
    use egui_kittest::Harness;
    use std::sync::mpsc::Sender;

    const LAPTOP: (f32, f32) = (1366.0, 768.0);
    const SMALLEST: (f32, f32) = (720.0, 560.0);

    fn out_dir() -> PathBuf {
        let dir = PathBuf::from(std::env::var_os("SPY_CAPTURE_SHOTS").expect("set SPY_CAPTURE_SHOTS to the folder the pictures go in"));
        std::fs::create_dir_all(&dir).expect("the pictures' folder");
        dir
    }

    fn window(size: (f32, f32)) -> Harness<'static, CaptureApp> {
        Harness::builder().with_size(size).with_max_steps(8).wgpu().build_eframe(|cc| CaptureApp::new(cc, PathBuf::from(r"C:\Users\someone\Documents\OmniCore capture")))
    }

    fn save(h: &mut Harness<'static, CaptureApp>, name: &str) {
        let img = h.render().expect("the window renders");
        let f = std::fs::File::create(out_dir().join(format!("{name}.png"))).expect("the picture's file");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), img.width(), img.height());
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().and_then(|mut w| w.write_image_data(img.as_raw())).expect("the picture is written");
    }

    fn running(h: &mut Harness<'static, CaptureApp>) -> Sender<Event> {
        let (tx, rx) = channel();
        h.state_mut().running = Some(Running { ctl: Arc::new(Control::default()), rx, thread: None });
        tx
    }

    fn some_steps(tx: &Sender<Event>, upto: usize) {
        let texts = [
            "https://192.168.125.1:443 answered (HTTP 200)",
            "logged in; RobotWare 7.21.2+383, system \"cell-4\"",
            "read 10 of 10 pages; units ROB_1 (6 axes), ROB_2 (6 axes)",
            "port 5515: cannot connect: No connection could be made because the target machine actively refused it. (os error 10061)",
            "signal 4001: 753 samples in 3 s, every 4 ms (float); the text form was captured too",
            "512 valid (A 397, B 115), 108 refused, 0 not tried; 108 of the 150 event-log entries budgeted were used",
            "1270 readings on axes 2-6 of ROB_1, 16 number(s) refused past axis 1",
            "9 signals asked for their fastest rate; the best was signal 5000 at 2000 samples a second",
        ];
        for (i, id) in StepId::ALL.iter().enumerate() {
            let (st, text) = match i.cmp(&upto) {
                std::cmp::Ordering::Less => (if i == 5 { StepState::Partial } else { StepState::Done }, texts.get(i).copied().unwrap_or("done")),
                std::cmp::Ordering::Equal => (StepState::Running, ""),
                std::cmp::Ordering::Greater => (StepState::Waiting, ""),
            };
            tx.send(Event::Step(*id, st, text.to_string())).unwrap();
        }
        for n in 0..30 {
            tx.send(Event::Line(format!("https://192.168.125.1:443: line {n} of the details, as the run writes them"))).unwrap();
        }
    }

    fn draw(size: (f32, f32), tag: &str) {
        let mut h = window(size);
        h.run();
        save(&mut h, &format!("{tag}-01-form"));
        h.state_mut().tools_closed = true;
        h.state_mut().notes_ok = true;
        h.run();
        save(&mut h, &format!("{tag}-02-form-ready"));
        h.state_mut().host.clear();
        h.run();
        save(&mut h, &format!("{tag}-03-form-no-address"));

        let mut h = window(size);
        let tx = running(&mut h);
        some_steps(&tx, 6);
        tx.send(Event::Progress("axis2: 140 of 512 numbers, 42 event-log entries left in the budget".into())).unwrap();
        h.run();
        save(&mut h, &format!("{tag}-04-running"));
        h.get_by_label("details").click();
        h.run();
        save(&mut h, &format!("{tag}-05-running-details"));

        let mut h = window(size);
        let tx = running(&mut h);
        some_steps(&tx, 9);
        tx.send(Event::MotionReady { seconds: 120 }).unwrap();
        h.run();
        save(&mut h, &format!("{tag}-06-move-now"));
        tx.send(Event::Recording { left_s: 87, samples: 1_234_567, moved: vec![true, true, false, true, false, false] }).unwrap();
        h.run();
        save(&mut h, &format!("{tag}-07-recording"));

        let mut h = window(size);
        let tx = running(&mut h);
        some_steps(&tx, 5);
        tx.send(Event::Ask(Question { title: "A program is running on the controller".into(), text: "The next part tries signal numbers this controller may not have. That is best done while the robot stands still. Stop the program, and this goes on by itself.".into(), go: "go on while it runs".into() })).unwrap();
        h.run();
        save(&mut h, &format!("{tag}-11-question"));

        let mut h = window(size);
        let tx = running(&mut h);
        some_steps(&tx, 13);
        let lines = vec![
            "OmniCore capture 0.6.0, 2026-12-17 07-18-00".to_string(),
            "Controller: https://192.168.125.1:443, RobotWare 7.21.2+383, \"cell-4\"".into(),
            "try the signal numbers - partly: 512 valid (A 397, B 115), 108 refused".into(),
            "Signal numbers that work: 512 of 620 tried.".into(),
        ];
        tx.send(Event::Finished(Finish { folder: PathBuf::from(r"C:\Users\someone\Documents\OmniCore capture\omnicore-capture-2026-12-17_07-17-43"), zip: Some(PathBuf::from(r"C:\Users\someone\Documents\OmniCore capture\omnicore-capture-2026-12-17_07-17-43.zip")), zip_bytes: 34_000_000, lines: lines.clone(), streamed: true, problem: None })).unwrap();
        h.run();
        save(&mut h, &format!("{tag}-08-finished"));

        let mut h = window(size);
        let tx = running(&mut h);
        some_steps(&tx, 13);
        tx.send(Event::Finished(Finish { folder: PathBuf::from(r"C:\Users\someone\Documents\OmniCore capture\omnicore-capture-2026-12-17_07-17-43"), zip: None, zip_bytes: 0, lines, streamed: false, problem: None })).unwrap();
        h.run();
        save(&mut h, &format!("{tag}-09-finished-no-zip"));

        let mut h = window(size);
        let tx = running(&mut h);
        some_steps(&tx, 2);
        tx.send(Event::Finished(Finish { folder: PathBuf::from(r"C:\Users\someone\Documents\OmniCore capture\omnicore-capture-2026-12-17_07-17-43"), zip: Some(PathBuf::from(r"C:\Users\someone\Documents\OmniCore capture\omnicore-capture-2026-12-17_07-17-43.zip")), zip_bytes: 20_000, lines: vec![], streamed: false, problem: Some("the controller refused the user name or password. ABB's default is \"Default User\" with \"robotics\"; check them and run this again".into()) })).unwrap();
        h.run();
        save(&mut h, &format!("{tag}-12-problem"));

        let mut h = window(size);
        let tx = running(&mut h);
        some_steps(&tx, 5);
        h.state_mut().closing = true;
        h.state_mut().running.as_mut().unwrap().thread = Some(std::thread::spawn(|| std::thread::sleep(std::time::Duration::from_secs(5))));
        h.run_steps(3);
        save(&mut h, &format!("{tag}-10-closing"));
    }

    #[test]
    #[ignore]
    fn shots() {
        draw(LAPTOP, "1366");
        draw(SMALLEST, "720");
    }
}

#[cfg(test)]
mod flow {
    use super::*;
    use egui_kittest::kittest::Queryable;
    use egui_kittest::Harness;
    use spy_core::fake_rws2::{Behaviour, FakeRws2, FakeSignal};
    use spy_core::sample::ValueKind;
    use std::time::{Duration, Instant};

    fn omnicore() -> Behaviour {
        let mut b = Behaviour::default();
        for c in crate::sweep::parse_plan(crate::sweep::PLAN).unwrap().iter().take(24) {
            b.signals.insert(c.number, FakeSignal { kind: ValueKind::Float, period_ms: 4 });
        }
        b
    }

    fn quick(p: &mut Plan) {
        p.listen_ms = 100;
        p.set_ms = 400;
        p.sweep_limit = Some(24);
        p.record_seconds = 1;
        p.pace = Duration::ZERO;
        p.robapi_port = 9;
    }

    fn window(dir: &Path) -> Harness<'static, CaptureApp> {
        let dir = dir.to_path_buf();
        Harness::builder().with_size((1100.0, 1600.0)).with_max_steps(8).build_eframe(move |cc| {
            let mut a = CaptureApp::new(cc, dir);
            a.tweak = Some(quick);
            a
        })
    }

    fn until(h: &mut Harness<'static, CaptureApp>, what: &str, seconds: u64, mut ready: impl FnMut(&mut Harness<'static, CaptureApp>) -> bool) {
        let t0 = Instant::now();
        while !ready(h) {
            assert!(t0.elapsed() < Duration::from_secs(seconds), "waited {seconds} s for: {what}; steps {:?}", h.state().steps);
            std::thread::sleep(Duration::from_millis(50));
            h.run_steps(1);
        }
    }

    fn filled(h: &mut Harness<'static, CaptureApp>, fake: &FakeRws2) {
        h.state_mut().host = format!("http://127.0.0.1:{}", fake.port());
        h.state_mut().tools_closed = true;
        h.state_mut().notes_ok = true;
        h.run_steps(2);
    }

    #[test]
    fn start_stays_locked_until_the_address_and_both_ticks_are_there() {
        let dir = spy_core::testdir::TestDir::new("capture-ui-lock");
        let mut h = window(dir.path());
        h.run_steps(2);
        h.get_by_label("start").click();
        h.run_steps(2);
        assert!(h.state().running.is_none(), "nothing ticked");
        assert!(h.query_by_role_and_label(egui::accesskit::Role::TextInput, "controller address").is_some(), "a screen reader hears what each field is");
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, STILL).click();
        h.run_steps(2);
        h.get_by_label("start").click();
        h.run_steps(2);
        assert!(h.state().running.is_none(), "one tick only");
        h.state_mut().notes_ok = true;
        h.state_mut().host = "   ".into();
        h.run_steps(2);
        h.get_by_label("start").click();
        h.run_steps(2);
        assert!(h.state().running.is_none(), "no address");
        assert!(h.query_by_label("Type the controller's address first.").is_some());
    }

    #[test]
    fn a_person_can_click_through_a_whole_run() {
        let fake = FakeRws2::start(Behaviour { program_running: true, moving_axes: vec![1], ..omnicore() }).unwrap();
        let dir = spy_core::testdir::TestDir::new("capture-ui-run");
        let mut h = window(dir.path());
        filled(&mut h, &fake);
        h.get_by_label("start").click();
        until(&mut h, "the question about the program", 30, |h| h.query_by_label("go on while it runs").is_some());
        h.get_by_label("go on while it runs").click();
        until(&mut h, "the recording's button", 60, |h| h.query_by_label("start recording").is_some());
        h.get_by_label("start recording").click();
        until(&mut h, "the question about the place", 60, |h| h.query_by_label("it has to keep running").is_some());
        assert!(h.query_by_label("stop and clean up").is_some(), "the way out is always there");
        h.get_by_label("it has to keep running").click();
        until(&mut h, "the end", 60, |h| h.state().finished.is_some() && h.state().engine_done());
        h.run_steps(2);
        assert!(h.query_by_label("Finished. Please send this file:").is_some());
        assert!(h.query_by_label("try again").is_none() && h.query_by_label("start recording").is_none());
        assert!(h.state().finished.as_ref().unwrap().zip.as_ref().unwrap().exists());
        assert!(fake.streams().is_empty());
    }

    #[test]
    fn a_mistyped_password_can_be_put_right_without_restarting() {
        let fake = FakeRws2::start(omnicore()).unwrap();
        let dir = spy_core::testdir::TestDir::new("capture-ui-retry");
        let mut h = window(dir.path());
        filled(&mut h, &fake);
        h.state_mut().password = "robotic".into();
        h.run_steps(2);
        h.get_by_label("start").click();
        until(&mut h, "the refusal", 30, |h| h.query_by_label("try again").is_some() && h.state().engine_done());
        assert!(h.query_by_label("That didn't work").is_some() && h.query_by_label("Finished. Please send this file:").is_none());
        h.get_by_label("try again").click();
        h.run_steps(3);
        assert!(h.query_by_label("start").is_some(), "back at the form");
        assert_eq!(h.state().host, format!("http://127.0.0.1:{}", fake.port()), "what was typed is still there");
        h.state_mut().password = "robotics".into();
        h.run_steps(2);
        h.get_by_label("start").click();
        until(&mut h, "the recording's button", 60, |h| h.query_by_label("start recording").is_some());
        h.get_by_label("I can't move it: skip this part").click();
        until(&mut h, "the end", 60, |h| h.state().finished.is_some() && h.state().engine_done());
        h.run_steps(2);
        assert!(h.query_by_label("Finished. Please send this file:").is_some());
    }

    #[test]
    fn closing_the_window_mid_run_cleans_up_on_the_controller_first() {
        let fake = FakeRws2::start(omnicore()).unwrap();
        let dir = spy_core::testdir::TestDir::new("capture-ui-close");
        let mut h = window(dir.path());
        filled(&mut h, &fake);
        h.get_by_label("start").click();
        until(&mut h, "the recording's button", 60, |h| h.query_by_label("start recording").is_some());
        h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        h.run_steps(2);
        assert!(h.state().closing);
        until(&mut h, "the clean-up", 30, |h| h.state().engine_done());
        assert!(fake.streams().is_empty());
        assert_eq!(fake.live_sessions(), 0, "logged out");
    }
}

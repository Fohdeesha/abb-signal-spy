use std::io::{BufRead, Write};
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;
use std::sync::Arc;

use crate::engine::{self, Control, Event, Plan, StepState};

pub fn attach() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{AllocConsole, AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        if (h.is_null() || h == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE) && AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            AllocConsole();
        }
    }
}

fn ask(prompt: &str, default: &str) -> String {
    print!("{prompt} [{default}]: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() {
        return default.to_string();
    }
    let t = line.trim();
    if t.is_empty() { default.to_string() } else { t.to_string() }
}

pub fn interactive(out_root: std::path::PathBuf) -> i32 {
    attach();
    println!("{}\n", crate::ui::TITLE);
    println!("The window could not open on this PC, so this runs in text instead.");
    println!("It reads information and test signals from an ABB OmniCore controller and saves them in one file. Nothing on the controller is changed.\n");
    let host = ask("controller address", "192.168.125.1");
    let user = ask("user", spy_core::rws::DEFAULT_USER);
    let password = ask("password", "robotics");
    println!("\nBefore starting: close TuneMaster and RobotStudio, and let the robot stand still.");
    println!("The run adds up to {} short notes to the controller's event log. A copy of the log is saved for you first.", engine::DEFAULT_BUDGET);
    if !ask("type yes to start", "no").eq_ignore_ascii_case("yes") {
        println!("Not started.");
        return 2;
    }
    let (h, port, scheme) = crate::parse_address(&host);
    let mut plan = Plan::new(&h, spy_core::rws2::session::Credentials { user, password }, out_root);
    plan.port = port;
    plan.scheme = scheme;
    drive(plan, true)
}

pub fn drive(plan: Plan, interactive: bool) -> i32 {
    let ctl = Arc::new(Control::default());
    let (tx, rx) = channel();
    let c2 = ctl.clone();
    let mut plan = plan;
    plan.interactive = interactive;
    let worker = std::thread::spawn(move || engine::run(plan, c2, tx));
    let mut code = 1;
    let mut countdown = Countdown::default();
    for e in rx {
        match e {
            Event::Step(id, st, text) if st != StepState::Waiting => println!("[{}] {}{}{}", st.word(), id.title(), if text.is_empty() { "" } else { ": " }, text),
            Event::Step(..) => {}
            Event::Line(l) => println!("    {l}"),
            Event::Progress(p) => println!("    ... {p}"),
            Event::Ask(q) => {
                println!("\n{}\n{}", q.title, q.text);
                let ctl = ctl.clone();
                std::thread::spawn(move || {
                    if ask(&format!("type stop to stop and clean up, or press Enter to {}", q.go), "").eq_ignore_ascii_case("stop") {
                        ctl.stop.store(true, Ordering::Relaxed);
                    } else {
                        ctl.go_on.store(true, Ordering::Relaxed);
                    }
                });
            }
            Event::Answered => println!(),
            Event::MotionReady { seconds } => {
                println!("\nMove the robot now: start a program or jog every axis. The recording takes up to {seconds} s.");
                let a = ask("press Enter to start recording, or type skip", "start");
                if a.eq_ignore_ascii_case("skip") {
                    ctl.motion_skip.store(true, Ordering::Relaxed);
                } else {
                    ctl.motion_start.store(true, Ordering::Relaxed);
                }
            }
            Event::Recording { left_s, samples, moved } => {
                if let Some(l) = countdown.line(left_s, samples) {
                    println!("{l}{}", crate::ui::not_moved_yet(&moved).map(|t| format!(", {t}")).unwrap_or_default());
                }
            }
            Event::Finished(f) => {
                println!();
                for l in &f.lines {
                    println!("{l}");
                }
                if let Some(p) = &f.problem {
                    println!("\nThat didn't work: {p}");
                }
                match &f.zip {
                    Some(z) => println!("\nPlease send this file: {}", z.display()),
                    None => println!("\nNo zip was made; please send the folder {}", f.folder.display()),
                }
                code = if f.streamed { 0 } else { 1 };
            }
        }
    }
    let _ = worker.join();
    code
}

#[derive(Default)]
struct Countdown {
    shown: Option<u32>,
}

impl Countdown {
    fn line(&mut self, left_s: u32, samples: u64) -> Option<String> {
        let due = match self.shown {
            None => true,
            Some(s) => left_s != s && left_s.is_multiple_of(10),
        };
        if !due {
            return None;
        }
        self.shown = Some(left_s);
        Some(format!("    recording: {left_s} s left, {samples} samples"))
    }
}

#[cfg(test)]
mod tests {
    use super::Countdown;

    fn shown(lefts: &[u32]) -> Vec<u32> {
        let mut c = Countdown::default();
        lefts.iter().filter(|&&l| c.line(l, 7).is_some()).copied().collect()
    }

    #[test]
    fn the_countdown_says_each_ten_seconds_once_and_starts_at_once() {
        assert_eq!(shown(&[9, 9, 8, 8, 7, 7, 6, 6, 5, 5, 4, 4, 3, 3, 2, 2, 1, 1, 0, 0]), [9, 0]);
        let long: Vec<u32> = (0..=119).rev().flat_map(|l| [l, l]).collect();
        assert_eq!(shown(&long), [119, 110, 100, 90, 80, 70, 60, 50, 40, 30, 20, 10, 0]);
        assert_eq!(Countdown::default().line(42, 1_234).unwrap(), "    recording: 42 s left, 1234 samples");
    }
}

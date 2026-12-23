#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod console;
mod decode;
mod engine;
mod out;
mod paths;
mod sweep;
mod system;
mod theme;
mod ui;

use std::path::PathBuf;

use eframe::egui;
use spy_core::rws2::istream::Leave;
use spy_core::rws2::net::Scheme;
use spy_core::rws2::session::Credentials;

const ICON: &[u8] = include_bytes!("../../app/assets/icon-64.png");

pub fn parse_address(text: &str) -> (String, Option<u16>, Option<Scheme>) {
    let mut t = text.trim();
    let mut scheme = None;
    for (prefix, s) in [("https://", Scheme::Https), ("http://", Scheme::Http)] {
        if t.len() >= prefix.len() && t[..prefix.len()].eq_ignore_ascii_case(prefix) {
            t = &t[prefix.len()..];
            scheme = Some(s);
        }
    }
    let t = t.split('/').next().unwrap_or("");
    if let Some(rest) = t.strip_prefix('[')
        && let Some((host, after)) = rest.split_once(']')
    {
        let port = after.strip_prefix(':').and_then(|p| p.parse().ok());
        return (host.to_string(), port, scheme);
    }
    match t.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => match p.parse() {
            Ok(port) => (h.to_string(), Some(port), scheme),
            Err(_) => (t.to_string(), None, scheme),
        },
        _ => (t.to_string(), None, scheme),
    }
}

const HELP: &str = "signal-spy-capture: OmniCore capture for ABB Signal Spy

With no arguments it opens its window (--host, --user and --out fill in the form). For scripted runs:
  --headless --host ADDRESS [--port N] [--http|--https] [--user U] [--password P]
             [--out FOLDER] [--budget N] [--record SECONDS] [--limit N] [--keep-slot] [--wait]
  --console      ask the questions in text instead of opening the window
  --decode FOLDER  turn a capture's frames-*.bin into .csv files beside them, signal numbers included
";

#[derive(Debug)]
struct Args {
    headless: bool,
    console: bool,
    help: bool,
    plan_host: Option<String>,
    port: Option<u16>,
    scheme: Option<Scheme>,
    user: Option<String>,
    password: Option<String>,
    out: Option<PathBuf>,
    budget: Option<u32>,
    record: Option<u32>,
    limit: Option<usize>,
    keep_slot: bool,
    wait: bool,
    decode: Option<PathBuf>,
}

fn parse_args(a: &[String]) -> Result<Args, String> {
    let mut r = Args { headless: false, console: false, help: false, plan_host: None, port: None, scheme: None, user: None, password: None, out: None, budget: None, record: None, limit: None, keep_slot: false, wait: false, decode: None };
    let mut i = 0;
    let value = |i: &mut usize, name: &str| -> Result<String, String> {
        *i += 1;
        a.get(*i).cloned().ok_or(format!("{name} needs a value"))
    };
    while i < a.len() {
        match a[i].as_str() {
            "--headless" => r.headless = true,
            "--console" => r.console = true,
            "--help" | "-h" | "/?" => r.help = true,
            "--http" => r.scheme = Some(Scheme::Http),
            "--https" => r.scheme = Some(Scheme::Https),
            "--keep-slot" => r.keep_slot = true,
            "--wait" => r.wait = true,
            "--host" => r.plan_host = Some(value(&mut i, "--host")?),
            "--decode" => r.decode = Some(PathBuf::from(value(&mut i, "--decode")?)),
            "--user" => r.user = Some(value(&mut i, "--user")?),
            "--password" => r.password = Some(value(&mut i, "--password")?),
            "--out" => r.out = Some(PathBuf::from(value(&mut i, "--out")?)),
            "--port" => r.port = Some(value(&mut i, "--port")?.parse().map_err(|_| "--port needs a number from 1 to 65535")?),
            "--budget" => r.budget = Some(value(&mut i, "--budget")?.parse().map_err(|_| "--budget needs a number")?),
            "--record" => r.record = Some(value(&mut i, "--record")?.parse().map_err(|_| "--record needs a number of seconds")?),
            "--limit" => r.limit = Some(value(&mut i, "--limit")?.parse().map_err(|_| "--limit needs a number")?),
            other => return Err(format!("unknown argument {other}")),
        }
        i += 1;
    }
    if r.headless && r.plan_host.is_none() {
        return Err("--headless needs --host".into());
    }
    Ok(r)
}

pub fn crash_file(dir: &std::path::Path) -> PathBuf {
    dir.join("capture-crash.txt")
}

fn install_crash_file(dir: PathBuf) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let text = format!("OmniCore capture {} crashed at {}\n{info}\n\n{}\n", engine::VERSION, spy_core::util::wall_iso(std::time::SystemTime::now()), std::backtrace::Backtrace::force_capture());
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(crash_file(&dir), text);
        default(info);
    }));
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_args(&argv) {
        Ok(a) => a,
        Err(e) => {
            console::attach();
            eprintln!("{e}\n\n{HELP}");
            std::process::exit(2);
        }
    };
    if args.help {
        console::attach();
        println!("{HELP}");
        return;
    }
    if let Some(dir) = &args.decode {
        console::attach();
        match decode::decode_folder(dir) {
            Ok(notes) => notes.iter().for_each(|n| println!("{n}")),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let out_root = args.out.clone().unwrap_or_else(ui::default_out_root);
    install_crash_file(out_root.clone());
    if args.headless {
        console::attach();
        let (host, p, s) = parse_address(args.plan_host.as_deref().unwrap_or(""));
        let creds = Credentials { user: args.user.unwrap_or_else(|| spy_core::rws::DEFAULT_USER.into()), password: args.password.unwrap_or_else(|| "robotics".into()) };
        let mut plan = engine::Plan::new(&host, creds, out_root);
        plan.port = args.port.or(p);
        plan.scheme = args.scheme.or(s);
        if let Some(b) = args.budget {
            plan.budget = b;
        }
        if let Some(r) = args.record {
            plan.record_seconds = r;
        }
        plan.sweep_limit = args.limit;
        if args.keep_slot {
            plan.leave = Leave::KeepSlot;
        }
        std::process::exit(console::drive(plan, args.wait));
    }
    if !system::only_one_running("signal-spy-capture") {
        system::say(ui::TITLE, "This program is already running. Two at once would get in each other's way.");
        std::process::exit(3);
    }
    if args.console {
        std::process::exit(console::interactive(out_root));
    }
    let mut errors = Vec::new();
    for renderer in [eframe::Renderer::Wgpu, eframe::Renderer::Glow] {
        let (root, host, user) = (out_root.clone(), args.plan_host.clone(), args.user.clone());
        let mut viewport = egui::ViewportBuilder::default().with_title(ui::TITLE).with_inner_size([1100.0, 820.0]).with_min_inner_size([720.0, 560.0]);
        if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON) {
            viewport = viewport.with_icon(std::sync::Arc::new(icon));
        }
        let options = eframe::NativeOptions { renderer, viewport, ..Default::default() };
        match eframe::run_native(ui::TITLE, options, Box::new(move |cc| Ok(Box::new(ui::CaptureApp::new(cc, root).filled_in(host, user))))) {
            Ok(()) => return,
            Err(e) => errors.push(format!("{renderer:?}: {e}")),
        }
    }
    let _ = std::fs::create_dir_all(&out_root);
    let _ = std::fs::write(out_root.join("window-error.txt"), errors.join("\n"));
    std::process::exit(console::interactive(out_root));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_may_carry_a_scheme_and_a_port() {
        assert_eq!(parse_address(" 192.168.125.1 "), ("192.168.125.1".into(), None, None));
        assert_eq!(parse_address("192.168.125.1:8443"), ("192.168.125.1".into(), Some(8443), None));
        assert_eq!(parse_address("https://10.0.0.5"), ("10.0.0.5".into(), None, Some(Scheme::Https)));
        assert_eq!(parse_address("HTTP://robot.local:80/rw/system"), ("robot.local".into(), Some(80), Some(Scheme::Http)));
        assert_eq!(parse_address("[fe80::1]:443"), ("fe80::1".into(), Some(443), None));
        assert_eq!(parse_address("fe80::1"), ("fe80::1".into(), None, None));
        assert_eq!(parse_address("host:notaport"), ("host:notaport".into(), None, None));
    }

    #[test]
    fn the_command_line_is_read_or_refused_plainly() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let a = parse_args(&s(&["--headless", "--host", "1.2.3.4", "--port", "91", "--budget", "10", "--record", "0", "--keep-slot"])).unwrap();
        assert!(a.headless && a.keep_slot);
        assert_eq!((a.port, a.budget, a.record), (Some(91), Some(10), Some(0)));
        assert!(parse_args(&s(&["--headless"])).unwrap_err().contains("--host"));
        assert!(parse_args(&s(&["--port", "99999"])).is_err());
        assert!(parse_args(&s(&["--host"])).unwrap_err().contains("needs a value"));
        assert!(parse_args(&s(&["--bogus"])).unwrap_err().contains("--bogus"));
    }
}

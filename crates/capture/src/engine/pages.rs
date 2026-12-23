use super::*;

const FIXED: [(&str, &str); 17] = [
    ("identity", "/ctrl/identity"),
    ("clock", "/ctrl/clock"),
    ("features", "/ctrl/features"),
    ("ctrl-state", "/rw/panel/ctrl-state"),
    ("opmode", "/rw/panel/opmode"),
    ("speedratio", "/rw/panel/speedratio"),
    ("coldetstate", "/rw/panel/coldetstate"),
    ("execution", "/rw/rapid/execution"),
    ("tasks", "/rw/rapid/tasks"),
    ("products", "/rw/system/products"),
    ("robottype", "/rw/system/robottype"),
    ("energy", "/rw/system/energy"),
    ("motionsystem", "/rw/motionsystem"),
    ("errorstate", "/rw/motionsystem/errorstate"),
    ("devices", "/rw/devices"),
    ("grants", "/uas/grants"),
    ("elog-domains", "/rw/elog"),
];

const UNIT_PAGES: [&str; 5] = ["axes", "jointtarget", "baseframe", "motorcalib", "smbdata"];

const MOTOR_SETUP: [&str; 24] = [
    "MOTION_SYSTEM",
    "MECHANICAL_UNIT",
    "ROBOT",
    "ARM",
    "ARM_CALIB",
    "JOINT",
    "JOINT_CALIB",
    "TRANSMISSION",
    "GEAR_BOX",
    "MOTOR",
    "MOTOR_TYPE",
    "MOTOR_CALIB",
    "DRIVE_MODULE",
    "DRIVE_SYSTEM",
    "DRIVE_UNIT",
    "DRIVE_UNIT_TYPE",
    "DRIVE_INVERTER",
    "CURRENT_CONTROLLER",
    "MAINS",
    "TRAFO",
    "DC_LINK",
    "DC_BLEEDER",
    "MEASUREMENT_CHANNEL",
    "CABLE",
];

const HARDWARE: &str = "/rw/devices/HW_DEVICES";
const MOST_DEVICE_PAGES: usize = 160;
const DEEPEST_DEVICE: usize = 5;
const NETWORK_WORDS: [&str; 5] = ["NETWORK", "ETHERNET", "LAN", "WAN", "WIFI"];
const LIVE_WORDS: [&str; 5] = ["DC_LEVEL", "TEMP", "BRAKE_CURRENT", "VOLTAGE", "RUNTIME"];

fn plain_title(t: &str) -> bool {
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)) && t != "." && t != ".."
}

fn is_about_the_network(t: &str) -> bool {
    let t = t.to_ascii_uppercase();
    t.split(['_', '-', '.']).any(|w| NETWORK_WORDS.contains(&w.trim_end_matches(|c: char| c.is_ascii_digit())))
}

pub(super) fn is_live(t: &str) -> bool {
    let t = t.to_ascii_uppercase();
    LIVE_WORDS.iter().any(|w| t.contains(w))
}

impl Run {
    fn save_page(&mut self, name: &str, path: &str) -> Option<String> {
        if self.halted().is_some() {
            return None;
        }
        let text = self.get_text(path)?;
        self.out.text(&format!("controller/{}.xml", out::safe_name(name)), &text);
        Some(text)
    }

    pub(super) fn identity(&mut self) -> (StepState, String) {
        let mut read = 0;
        let mut asked = 0;
        for (name, path) in FIXED {
            asked += 1;
            let Some(text) = self.save_page(name, path) else { continue };
            read += 1;
            if name == "identity" {
                self.report.controller_type = xhtml::parse(&text).of_class("ctrl-identity-info").next().and_then(|i| i.span("ctrl-type")).map(str::to_string);
            }
        }
        let listed = self.save_page("mechunits", "/rw/motionsystem/mechunits").map(|t| xhtml::parse(&t)).unwrap_or_default();
        for it in listed.of_class("ms-mechunit-li").filter(|i| plain_title(&i.title) && MechUnit::new(&i.title).is_ok()) {
            let u = &it.title;
            let base = format!("/rw/motionsystem/mechunits/{u}");
            let detail = self.save_page(&format!("mechunit-{u}"), &base).map(|t| xhtml::parse(&t)).unwrap_or_default();
            let axes = detail.of_class("ms-mechunit").next().and_then(|i| i.span("axes")).and_then(|a| a.trim().parse::<u8>().ok()).unwrap_or(6).clamp(1, 6);
            self.units.push((u.clone(), axes));
            for page in UNIT_PAGES {
                asked += 1;
                read += usize::from(self.save_page(&format!("{page}-{u}"), &format!("{base}/{page}")).is_some());
            }
        }
        self.report.units = self.units.clone();
        for t in MOTOR_SETUP {
            asked += 1;
            read += usize::from(self.save_page(&format!("moc-{t}"), &format!("/rw/cfg/moc/{t}/instances")).is_some());
        }
        let devices = self.devices();
        self.progress("saving a copy of the event log".into());
        let kept = self.save_event_log();
        let names: Vec<String> = self.units.iter().map(|(u, a)| format!("{u} ({a} axes)")).collect();
        let text = format!("read {} of {} pages; {kept} event-log entries saved for you", read + devices, asked + devices);
        if self.units.is_empty() {
            return (StepState::Partial, format!("{text}; no mechanical unit listed, so the signal steps use ROB_1 with 6 axes"));
        }
        (StepState::Done, format!("{text}; units {}", names.join(", ")))
    }

    fn devices(&mut self) -> usize {
        let mut queue = std::collections::VecDeque::from([(HARDWARE.to_string(), 0)]);
        let mut seen = BTreeSet::new();
        let mut read = 0;
        while let Some((path, depth)) = queue.pop_front() {
            if read >= MOST_DEVICE_PAGES || !seen.insert(path.clone()) {
                continue;
            }
            let title = path.rsplit('/').next().unwrap_or("").to_string();
            let Some(text) = self.save_page(&format!("device-{title}"), &path) else { continue };
            read += 1;
            let doc = xhtml::parse(&text);
            if doc.items.iter().any(|i| i.class.starts_with("dev-prop") && is_live(&i.title)) {
                self.reference.watch(&path);
            }
            for i in doc.of_class("dev-id-li").filter(|i| plain_title(&i.title) && !is_about_the_network(&i.title)) {
                if depth < DEEPEST_DEVICE {
                    queue.push_back((format!("{path}/{}", i.title), depth + 1));
                }
            }
        }
        read
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names_are_followed_and_network_pages_never() {
        assert!(plain_title("DRIVELINK1_POWER_UNIT_INFO"));
        for bad in ["", "..", ".", "a/b", "a?b", "a b", "%2e%2e"] {
            assert!(!plain_title(bad), "{bad}");
        }
        for net in ["LAN1", "MAIN_COMPUTER_NETWORK", "WAN", "ETHERNET-2"] {
            assert!(is_about_the_network(net), "{net}");
        }
        assert!(!is_about_the_network("PLANT") && !is_about_the_network("DRIVE_LINK1"));
        assert!(is_live("PROPERTY_DRIVELINK1_POWER_UNIT_DC_LEVEL") && !is_live("PROPERTY_DRIVELINK1_SERIAL_NUMBER"));
    }
}

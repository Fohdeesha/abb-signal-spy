use super::*;

pub(super) const COMMON: u32 = 0;
const INTERNAL: u32 = 10;
const ERROR: &str = "3";
const SYSTEM_FAILURE_CODE: &str = "10014";
const LAST_DOMAIN: u32 = 17;
const PAGE: u32 = 50;
const GLANCE: u32 = 10;
const MOST_PAGES: u32 = 40;
const GLANCE_PAGES: u32 = 6;
const OUR_CODES: [&str; 5] = ["50228", "50133", "50229", "50230", "50348"];
const HEAD: &str = "domain\tsequence\tcode\ttype\ttime\ttitle\tdescription\targuments\n";
pub(super) const KEPT_COPY: &str = "event-log-before.tsv";

#[derive(Debug, Clone, PartialEq)]
pub(super) struct LogEntry {
    pub domain: u32,
    pub seq: u64,
    pub code: String,
    pub kind: String,
    pub time: String,
    pub title: String,
    pub desc: String,
    pub args: String,
}

#[derive(Debug, Default)]
pub(super) struct LogWatch {
    at_start: BTreeMap<u32, u64>,
    seen: BTreeMap<u32, u64>,
    glance_page: BTreeMap<u32, u32>,
}

impl LogEntry {
    fn read(domain: u32, it: &xhtml::Item) -> Option<LogEntry> {
        let text = |c: &str| it.span(c).unwrap_or("").to_string();
        let args: Vec<&str> = it.spans.iter().filter(|(c, _)| c.starts_with("arg") && c != "argc").map(|(_, v)| v.as_str()).collect();
        Some(LogEntry { domain, seq: it.title.rsplit('/').next()?.parse().ok()?, code: text("code"), kind: text("msgtype"), time: text("tstamp"), title: text("title"), desc: text("desc"), args: args.join(" | ") })
    }
    fn tsv(&self) -> String {
        [self.domain.to_string(), self.seq.to_string(), self.code.clone(), self.kind.clone(), clean(&self.time), clean(&self.title), clean(&self.desc), clean(&self.args)].join("\t") + "\n"
    }
    fn about_test_signals(&self) -> bool {
        [&self.title, &self.desc, &self.args].iter().any(|t| {
            let t = t.to_ascii_lowercase();
            t.contains("test signal") || t.contains("testsignal")
        })
    }
    fn is_error(&self) -> bool {
        self.kind == ERROR || self.is_system_failure()
    }
    fn is_system_failure(&self) -> bool {
        self.code == SYSTEM_FAILURE_CODE
    }
}

fn as_table(entries: &[LogEntry]) -> String {
    entries.iter().fold(HEAD.to_string(), |t, e| t + &e.tsv())
}

impl Run {
    fn log_page(&mut self, domain: u32, page: u32, limit: u32) -> Option<(Vec<LogEntry>, u32)> {
        let r = self.session.as_mut()?.get(&format!("/rw/elog/{domain}?lang=en&start={page}&limit={limit}")).ok()?;
        if r.status == 204 {
            return Some((Vec::new(), 1));
        }
        if r.status != 200 {
            return None;
        }
        let doc = xhtml::parse(&String::from_utf8_lossy(&r.body));
        let last = doc.link("last").and_then(|l| l.split("start=").nth(1)).and_then(|t| t.split(['&', ';']).next()).and_then(|n| n.parse().ok()).unwrap_or(page);
        Some((doc.of_class("elog-message-li").filter_map(|i| LogEntry::read(domain, i)).collect(), last))
    }

    fn entries_after(&mut self, domain: u32, mark: u64, from_page: u32, limit: u32, most_pages: u32) -> Option<(Vec<LogEntry>, u32)> {
        let (first, last) = self.log_page(domain, from_page, limit)?;
        let mut page = last.max(1);
        let mut items = if page == from_page { first } else { self.log_page(domain, page, limit)?.0 };
        let mut found: BTreeMap<u64, LogEntry> = BTreeMap::new();
        for _ in 0..most_pages {
            let reached_known = items.iter().any(|e| e.seq <= mark);
            found.extend(items.into_iter().filter(|e| e.seq > mark).map(|e| (e.seq, e)));
            if reached_known || page <= 1 {
                break;
            }
            page -= 1;
            items = self.log_page(domain, page, limit).map(|p| p.0).unwrap_or_default();
        }
        Some((found.into_values().collect(), last))
    }

    pub(super) fn save_event_log(&mut self) -> usize {
        let mut all = Vec::new();
        for d in 0..=LAST_DOMAIN {
            let Some((entries, _)) = self.entries_after(d, 0, 1, PAGE, MOST_PAGES) else { continue };
            let newest = entries.iter().map(|e| e.seq).max().unwrap_or(0);
            self.log.at_start.insert(d, newest);
            self.log.seen.insert(d, newest);
            all.extend(entries);
        }
        self.out.keep(KEPT_COPY, &as_table(&all));
        all.len()
    }

    fn new_entries(&mut self, domain: u32) -> Vec<LogEntry> {
        let Some(&mark) = self.log.seen.get(&domain) else { return Vec::new() };
        let from = self.log.glance_page.get(&domain).copied().unwrap_or(1);
        let Some((found, last)) = self.entries_after(domain, mark, from, GLANCE, GLANCE_PAGES) else {
            self.log.glance_page.remove(&domain);
            return Vec::new();
        };
        self.log.glance_page.insert(domain, last);
        if let Some(e) = found.last() {
            self.log.seen.insert(domain, e.seq);
        }
        found
    }

    pub(super) fn new_errors(&mut self) -> Vec<LogEntry> {
        [COMMON, INTERNAL].into_iter().flat_map(|d| self.new_entries(d)).filter(|e| e.is_error() || (e.about_test_signals() && !OUR_CODES.contains(&e.code.as_str()))).collect()
    }

    pub(super) fn look_for_trouble(&mut self) {
        if self.halted().is_some() {
            return;
        }
        for e in self.new_errors() {
            self.note_error(&e);
            if e.is_system_failure() {
                return;
            }
            if e.about_test_signals() {
                self.together = (self.together / 2).max(FEWEST_TOGETHER);
                self.line(&format!("fewer signals at once from here: {}", self.together));
            } else if e.domain == COMMON && self.asked_about.insert(e.code.clone()) {
                let q = Question {
                    title: "The controller logged an error".into(),
                    text: format!("While signals were being read, the controller logged {}: \"{}\". If you know what that is, go on. If not, stop: everything is cleaned up, and what was gathered is kept.", e.code, e.title),
                    go: "go on".into(),
                };
                if self.ask(q, self.plan.ask_wait, |_| false) == Answer::TimedOut {
                    self.halt = Some(format!("the controller logged {} \"{}\" and nobody said to go on", e.code, e.title));
                }
                if self.halted().is_some() {
                    return;
                }
            }
        }
    }

    pub(super) fn note_error(&mut self, e: &LogEntry) {
        let text = format!("the controller logged {} \"{}\" {}", e.code, e.title, e.args).trim_end().to_string();
        self.line(&text);
        self.report.controller_errors_seen.push(format!("{} {}", e.time, text));
        if e.is_system_failure() {
            self.halt = Some("stopped here: the controller went into system failure".into());
        }
    }

    pub(super) fn event_log(&mut self) -> (StepState, String) {
        if self.session.is_none() {
            return (StepState::Skipped, "no session".into());
        }
        if self.gone() {
            return (StepState::Skipped, "the controller stopped answering".into());
        }
        let mut fresh = Vec::new();
        for (d, mark) in self.log.at_start.clone() {
            fresh.extend(self.entries_after(d, mark, 1, PAGE, MOST_PAGES).map(|f| f.0).unwrap_or_default());
        }
        self.out.text("event-log-new.tsv", &as_table(&fresh));
        let mut added: BTreeMap<String, u32> = BTreeMap::new();
        for e in fresh.iter().filter(|e| e.domain == COMMON) {
            *added.entry(e.code.clone()).or_default() += 1;
        }
        let ours: u32 = OUR_CODES.iter().filter_map(|c| added.get(*c)).sum();
        self.report.events_added = added;
        (StepState::Done, format!("{} new entries across all domains; {ours} in the common log came from refused signal numbers", fresh.len()))
    }
}

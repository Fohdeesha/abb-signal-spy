use std::collections::{BTreeMap, BTreeSet};

use spy_core::sample::{Record, RecordValues, ValueKind};

pub const PLAN: &str = include_str!("../data/sweep.tsv");

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
pub enum Group {
    A,
    B,
    D,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Candidate {
    pub number: u32,
    pub group: Group,
    pub select: String,
    pub name: String,
    pub physical: bool,
    pub confidence: String,
}

impl Candidate {
    pub fn unknown(number: u32) -> Candidate {
        Candidate { number, group: Group::D, select: "unknown".into(), name: String::new(), physical: false, confidence: String::new() }
    }
    pub fn per_axis(&self) -> bool {
        matches!(self.select.as_str(), "axis" | "unknown")
    }
    pub fn is_family(&self) -> bool {
        self.select == "family"
    }
}

pub fn parse_plan(text: &str) -> Result<Vec<Candidate>, String> {
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().ok_or("an empty plan")?.split('\t').collect();
    let col = |name: &str| head.iter().position(|h| *h == name).ok_or(format!("the plan has no {name} column"));
    let (n, g, sel, nm, ph, cf) = (col("number")?, col("group")?, col("select")?, col("name")?, col("physical")?, col("confidence")?);
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, line) in lines.enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let get = |c: usize| f.get(c).copied().unwrap_or("");
        let number: u32 = get(n).parse().map_err(|_| format!("plan line {}: no number", i + 2))?;
        let group = match get(g) {
            "A" => Group::A,
            "B" => Group::B,
            "D" => Group::D,
            other => return Err(format!("plan line {}: group {other:?}", i + 2)),
        };
        if !seen.insert(number) {
            return Err(format!("plan line {}: {number} twice", i + 2));
        }
        out.push(Candidate { number, group, select: get(sel).into(), name: get(nm).into(), physical: get(ph) == "yes", confidence: get(cf).into() });
    }
    Ok(out)
}

pub fn first_pass(plan: &[Candidate]) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = plan.iter().filter(|c| matches!(c.group, Group::A | Group::B)).cloned().collect();
    let mut blocks = BTreeSet::new();
    for c in plan.iter().filter(|c| c.group == Group::D) {
        if blocks.insert(c.number / 100) {
            out.push(c.clone());
        }
    }
    out
}

pub fn second_pass(plan: &[Candidate], tried: &BTreeSet<u32>, valid: &BTreeSet<u32>) -> Vec<Candidate> {
    let hit_blocks: BTreeSet<u32> = plan.iter().filter(|c| c.group == Group::D && valid.contains(&c.number)).map(|c| c.number / 100).collect();
    plan.iter().filter(|c| c.group == Group::D && hit_blocks.contains(&(c.number / 100)) && !tried.contains(&c.number)).cloned().collect()
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct StreamStats {
    pub kind: Option<&'static str>,
    pub samples: u64,
    pub first_stamp: Option<u64>,
    pub last_stamp: Option<u64>,
    pub steps: BTreeMap<u64, u64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub first: Option<String>,
    pub last: Option<String>,
    pub distinct_texts: Vec<String>,
    pub non_finite: u64,
}

impl StreamStats {
    pub fn add(&mut self, r: &Record) {
        self.kind = Some(match r.kind {
            ValueKind::Float => "float",
            ValueKind::Int => "int",
            ValueKind::String => "string",
        });
        for &t in &r.stamps {
            if let Some(prev) = self.last_stamp
                && t > prev
            {
                *self.steps.entry(t - prev).or_default() += 1;
            }
            self.first_stamp.get_or_insert(t);
            self.last_stamp = Some(t);
        }
        let texts: Vec<String> = match &r.values {
            RecordValues::Float(v) => {
                for &x in v {
                    let x = f64::from(x);
                    if x.is_finite() {
                        self.min = Some(self.min.map_or(x, |m| m.min(x)));
                        self.max = Some(self.max.map_or(x, |m| m.max(x)));
                    } else {
                        self.non_finite += 1;
                    }
                }
                v.iter().map(|x| format!("{x}")).collect()
            }
            RecordValues::Int(v) => {
                for &x in v {
                    let x = x as f64;
                    self.min = Some(self.min.map_or(x, |m| m.min(x)));
                    self.max = Some(self.max.map_or(x, |m| m.max(x)));
                }
                v.iter().map(|x| x.to_string()).collect()
            }
            RecordValues::String(v) => {
                for s in v {
                    if self.distinct_texts.len() < 8 && !self.distinct_texts.contains(s) {
                        self.distinct_texts.push(s.clone());
                    }
                }
                v.clone()
            }
        };
        self.samples += texts.len() as u64;
        if self.first.is_none() {
            self.first = texts.first().cloned();
        }
        if let Some(l) = texts.last() {
            self.last = Some(l.clone());
        }
    }

    pub fn per_second(&self) -> Option<f64> {
        let span = self.last_stamp?.checked_sub(self.first_stamp?).filter(|s| *s > 0)?;
        (self.samples > 1).then(|| (self.samples - 1) as f64 * 1000.0 / span as f64)
    }

    pub fn usual_step(&self) -> Option<u64> {
        self.steps.iter().max_by_key(|(step, count)| (**count, std::cmp::Reverse(**step))).map(|(s, _)| *s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Vec<Candidate> {
        parse_plan("number\tgroup\tselect\tname\trw7_vc\tirc5_cell\tphysical\tconfidence\n4001\tA\taxis\tSpeed\tvalid\tyes\tyes\tconfirmed\n970\tB\taxis\tMotor torque\tunavailable\tyes\tyes\tstrong\n10000\tD\tunknown\t\tunavailable\t\t\t\n10001\tD\tunknown\t\tunavailable\t\t\t\n10099\tD\tunknown\t\tunavailable\t\t\t\n10100\tD\tunknown\t\tunavailable\t\t\t\n10150\tD\tunknown\t\tunavailable\t\t\t\n").unwrap()
    }

    #[test]
    fn the_embedded_plan_reads_whole_and_in_its_order() {
        let p = parse_plan(PLAN).unwrap();
        assert!(p.len() > 2600, "{}", p.len());
        let groups: Vec<Group> = p.iter().map(|c| c.group).collect();
        let first_b = groups.iter().position(|g| *g == Group::B).unwrap();
        let first_d = groups.iter().position(|g| *g == Group::D).unwrap();
        assert!(groups[..first_b].iter().all(|g| *g == Group::A));
        assert!(first_b < first_d);
        assert!(p.iter().filter(|c| c.group == Group::A && c.number > 12_000).count() == 495);
        assert_eq!(p.iter().filter(|c| c.is_family()).count(), 464);
        assert!(p.iter().filter(|c| c.is_family()).all(|c| !c.per_axis()));
        assert!(p.iter().any(|c| c.number == 4001 && c.group == Group::A));
        assert!(p.iter().any(|c| c.number == 970 && c.group == Group::B && c.physical));
    }

    #[test]
    fn group_d_is_probed_once_a_block_first_and_filled_only_where_a_probe_hit() {
        let p = plan();
        let first: Vec<u32> = first_pass(&p).iter().map(|c| c.number).collect();
        assert_eq!(first, [4001, 970, 10000, 10100]);
        let tried: BTreeSet<u32> = first.iter().copied().collect();
        let valid: BTreeSet<u32> = [4001, 10100].into();
        let second: Vec<u32> = second_pass(&p, &tried, &valid).iter().map(|c| c.number).collect();
        assert_eq!(second, [10150], "the block that answered is filled, the silent one is not");
    }

    #[test]
    fn a_broken_plan_is_refused_with_the_line() {
        assert!(parse_plan("").is_err());
        assert!(parse_plan("number\tgroup\n1\tA\n").unwrap_err().contains("select"));
        let h = "number\tgroup\tselect\tname\tphysical\tconfidence\n";
        assert!(parse_plan(&format!("{h}1\tZ\tx\tx\t\t\n")).unwrap_err().contains("line 2"));
        assert!(parse_plan(&format!("{h}1\tA\tx\tx\t\t\n1\tA\tx\tx\t\t\n")).unwrap_err().contains("twice"));
    }

    #[test]
    fn statistics_keep_type_steps_range_and_texts() {
        let mut s = StreamStats::default();
        s.add(&Record { stream: 1, kind: ValueKind::Float, stamps: vec![100, 104, 108], values: RecordValues::Float(vec![1.0, -2.5, f32::NAN]) });
        s.add(&Record { stream: 1, kind: ValueKind::Float, stamps: vec![112, 120], values: RecordValues::Float(vec![3.0, 0.0]) });
        assert_eq!((s.kind, s.samples, s.min, s.max, s.non_finite), (Some("float"), 5, Some(-2.5), Some(3.0), 1));
        assert_eq!(s.usual_step(), Some(4));
        assert_eq!((s.first.as_deref(), s.last.as_deref()), (Some("1"), Some("0")));
        assert_eq!(s.per_second(), Some(200.0));
        assert_eq!(StreamStats::default().per_second(), None);
        let mut t = StreamStats::default();
        for name in ["tool0", "tool0", "tGun"] {
            t.add(&Record { stream: 2, kind: ValueKind::String, stamps: vec![1], values: RecordValues::String(vec![name.into()]) });
        }
        assert_eq!(t.distinct_texts, ["tool0", "tGun"]);
        assert_eq!(t.usual_step(), None);
    }
}

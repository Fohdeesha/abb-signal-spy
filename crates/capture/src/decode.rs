use std::fmt::Write as _;
use std::path::Path;

use spy_core::rws2::xhtml;
use spy_core::sample::{self, RecordValues};

use crate::out::{read_frames, FRAME_BINARY, FRAME_TEXT};

#[derive(Debug, Default, PartialEq)]
pub struct StreamTimes(Vec<(u32, u64, u64, String)>);

impl StreamTimes {
    pub fn read(text: &str) -> StreamTimes {
        let rows = text.lines().skip(1).filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let [_, stream, number, unit, axis, _, from, to] = f[..] else { return None };
            Some((stream.parse().ok()?, from.parse().ok()?, to.parse().ok()?, format!("{number},{unit},{axis}")))
        });
        StreamTimes(rows.collect())
    }
    fn signal(&self, stream: u32, ms: u64) -> &str {
        self.0.iter().rev().find(|(s, from, to, _)| *s == stream && (*from..=*to).contains(&ms)).map(|r| r.3.as_str()).unwrap_or(",,")
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Decoded {
    pub csv: String,
    pub rows: u64,
    pub frames: u64,
    pub defects: u64,
}

pub fn text_samples(xml: &str) -> Vec<(u64, u32, String)> {
    let mut out = Vec::new();
    for it in xhtml::parse(xml).of_class("infostream-ev") {
        let Some(s) = it.span("stream") else { continue };
        for part in s.split('[').skip(1) {
            let inner = part.split(']').next().unwrap_or("");
            let mut f = inner.splitn(3, ' ');
            let (Some(t), Some(c), Some(v)) = (f.next(), f.next(), f.next()) else { continue };
            if let (Ok(t), Ok(c)) = (t.parse(), c.parse()) {
                out.push((t, c, v.to_string()));
            }
        }
    }
    out
}

fn csv_text(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

pub fn decode_frames(bytes: &[u8], times: &StreamTimes) -> Result<Decoded, String> {
    let mut d = Decoded { csv: "pc_ms,stream,number,unit,axis,controller_ms,type,value\n".into(), ..Decoded::default() };
    for (ms, kind, data) in read_frames(bytes)? {
        d.frames += 1;
        match kind {
            FRAME_BINARY => {
                let mut recs = Vec::new();
                let mut defects = Vec::new();
                sample::decode(data, &mut recs, &mut defects);
                d.defects += defects.len() as u64;
                for r in recs {
                    let signal = times.signal(r.stream, ms);
                    for (i, t) in r.stamps.iter().enumerate() {
                        let (ty, v) = match &r.values {
                            RecordValues::Float(v) => ("float", v.get(i).map(|x| format!("{x}")).unwrap_or_default()),
                            RecordValues::Int(v) => ("int", v.get(i).map(|x| x.to_string()).unwrap_or_default()),
                            RecordValues::String(v) => ("string", v.get(i).map(|x| csv_text(x)).unwrap_or_default()),
                        };
                        let _ = writeln!(d.csv, "{ms},{},{signal},{t},{ty},{v}", r.stream);
                        d.rows += 1;
                    }
                }
            }
            FRAME_TEXT => {
                for (t, c, v) in text_samples(&String::from_utf8_lossy(data)) {
                    let _ = writeln!(d.csv, "{ms},{c},{},{t},text,{}", times.signal(c, ms), csv_text(&v));
                    d.rows += 1;
                }
            }
            _ => d.defects += 1,
        }
    }
    Ok(d)
}

pub fn decode_folder(dir: &Path) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    entries.sort();
    let times = StreamTimes::read(&std::fs::read_to_string(dir.join("streams.tsv")).unwrap_or_default());
    for p in entries {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !(name.starts_with("frames-") && name.ends_with(".bin")) {
            continue;
        }
        let bytes = std::fs::read(&p).map_err(|e| format!("cannot read {name}: {e}"))?;
        let d = decode_frames(&bytes, &times).map_err(|e| format!("{name}: {e}"))?;
        let csv = p.with_extension("csv");
        std::fs::write(&csv, d.csv.as_bytes()).map_err(|e| format!("cannot write {}: {e}", csv.display()))?;
        notes.push(format!("{name}: {} frames, {} samples, {} defects -> {}", d.frames, d.rows, d.defects, csv.display()));
    }
    if notes.is_empty() {
        return Err(format!("no frames-*.bin in {}", dir.display()));
    }
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spy_core::sample::{encode_rad, Record, ValueKind};

    fn record(ms: u64, kind: u8, data: &[u8]) -> Vec<u8> {
        let mut b = ms.to_le_bytes().to_vec();
        b.push(kind);
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(data);
        b
    }

    #[test]
    fn binary_and_text_frames_become_one_table() {
        let recs = [
            Record { stream: 215, kind: ValueKind::Float, stamps: vec![100, 104], values: RecordValues::Float(vec![0.5, -1.25]) },
            Record { stream: 214, kind: ValueKind::String, stamps: vec![100], values: RecordValues::String(vec!["tool,0".into()]) },
        ];
        let mut payload = encode_rad(0, 0, &recs, None)[16..].to_vec();
        payload.push(0);
        let text = r#"<html><body><div class="state"><ul><li class="infostream-ev" title="infostream"><span class="stream">[57741 215 0.0756555572][57745 215 0]</span></li></ul></div></body></html>"#;
        let mut file = record(1000, FRAME_BINARY, &payload);
        file.extend(record(1001, FRAME_TEXT, text.as_bytes()));
        let times = StreamTimes::read("phase\tstream\tnumber\tunit\taxis\trate\tfrom_ms\tto_ms\nsweep\t215\t970\tROB_1\t2\t8\t100\t900\nsweep\t215\t4001\tROB_1\t1\t8\t950\t1000\nmotion\t215\t5000\tROB_1\t3\t8\t2000\t3000\n");
        let d = decode_frames(&file, &times).unwrap();
        assert_eq!((d.frames, d.rows, d.defects), (2, 5, 0));
        let lines: Vec<&str> = d.csv.lines().collect();
        assert_eq!(lines[1], "1000,215,4001,ROB_1,1,100,float,0.5");
        assert_eq!(lines[2], "1000,215,4001,ROB_1,1,104,float,-1.25");
        assert_eq!(lines[3], "1000,214,,,,100,string,\"tool,0\"");
        assert_eq!(lines[4], "1001,215,,,,57741,text,0.0756555572");
    }

    #[test]
    fn the_rw7_text_event_reads_as_robotstudio_reads_it() {
        let ev = r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"> <head><base href="https://127.0.0.1:91/"/> </head> <body>  <div class="state"><a href="subscription/1" rel="group"></a> <ul> <li class="infostream-ev" title="infostream"> <span class="stream">[60369 215 0.0756555572]</span></li>  </ul> </div> </body></html>"#;
        assert_eq!(text_samples(ev), [(60369, 215, "0.0756555572".to_string())]);
        assert!(text_samples("<li class=\"infostream-ev\"><span class=\"stream\">[x y z][1 2]</span></li>").is_empty());
    }
}

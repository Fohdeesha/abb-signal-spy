use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

pub const FRAME_BINARY: u8 = 1;
pub const FRAME_TEXT: u8 = 2;
pub const KEPT: &str = "yours-to-keep";

pub struct Output {
    dir: PathBuf,
    log: Mutex<BufWriter<File>>,
    exchanges: Mutex<BufWriter<File>>,
    frames: Mutex<Option<(String, BufWriter<File>)>>,
    write_errors: AtomicU32,
}

pub fn safe_name(name: &str) -> String {
    let kept: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).take(80).collect();
    if kept.is_empty() { "_".into() } else { kept }
}

pub fn folder_name(t: SystemTime) -> String {
    format!("omnicore-capture-{}", spy_core::util::local_stamp(t))
}

impl Output {
    pub fn create(root: &Path, t: SystemTime) -> Result<Output, String> {
        let mut dir = root.join(folder_name(t));
        let mut n = 2;
        while dir.exists() {
            dir = root.join(format!("{}-{n}", folder_name(t)));
            n += 1;
        }
        std::fs::create_dir_all(dir.join("controller")).map_err(|e| format!("cannot make the folder {}: {e}", dir.display()))?;
        let open = |name: &str| File::create(dir.join(name)).map(BufWriter::new).map_err(|e| format!("cannot write {name} in {}: {e}", dir.display()));
        Ok(Output { log: Mutex::new(open("log.txt")?), exchanges: Mutex::new(open("exchanges.jsonl")?), frames: Mutex::new(None), write_errors: AtomicU32::new(0), dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn write_errors(&self) -> u32 {
        self.write_errors.load(Ordering::Relaxed)
    }

    fn noted<T>(&self, r: std::io::Result<T>) {
        if r.is_err() {
            self.write_errors.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn log(&self, line: &str) {
        if let Ok(mut f) = self.log.lock() {
            self.noted(writeln!(f, "{} {line}", spy_core::util::wall_iso(SystemTime::now())).and_then(|_| f.flush()));
        }
    }

    pub fn exchange(&self, json: &str) {
        if let Ok(mut f) = self.exchanges.lock() {
            self.noted(writeln!(f, "{json}"));
        }
    }

    pub fn text(&self, name: &str, content: &str) {
        self.bytes(name, content.as_bytes());
    }

    pub fn keep(&self, name: &str, content: &str) {
        self.noted(std::fs::create_dir_all(self.dir.join(KEPT)));
        self.text(&format!("{KEPT}/{name}"), content);
    }

    pub fn bytes(&self, name: &str, content: &[u8]) {
        if let Err(e) = std::fs::write(self.dir.join(name), content) {
            self.write_errors.fetch_add(1, Ordering::Relaxed);
            self.log(&format!("could not write {name}: {e}"));
        }
    }

    pub fn frame(&self, phase: &str, wall_ms: u64, kind: u8, data: &[u8]) {
        let Ok(mut slot) = self.frames.lock() else { return };
        if slot.as_ref().is_none_or(|(p, _)| p != phase) {
            if let Some((_, mut w)) = slot.take() {
                self.noted(w.flush());
            }
            let name = format!("frames-{phase}.bin");
            match std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join(&name)) {
                Ok(f) => *slot = Some((phase.to_string(), BufWriter::with_capacity(1 << 16, f))),
                Err(e) => {
                    drop(slot);
                    self.write_errors.fetch_add(1, Ordering::Relaxed);
                    self.log(&format!("could not write {name}: {e}"));
                    return;
                }
            }
        }
        if let Some((_, w)) = slot.as_mut() {
            self.noted(w.write_all(&wall_ms.to_le_bytes()).and_then(|_| w.write_all(&[kind])).and_then(|_| w.write_all(&(data.len() as u32).to_le_bytes())).and_then(|_| w.write_all(data)));
        }
    }

    pub fn flush(&self) {
        if let Ok(mut f) = self.exchanges.lock() {
            self.noted(f.flush());
        }
        if let Ok(mut slot) = self.frames.lock()
            && let Some((_, w)) = slot.as_mut()
        {
            self.noted(w.flush());
        }
        if let Ok(mut f) = self.log.lock() {
            self.noted(f.flush());
        }
    }
}

pub type FrameRow<'a> = (u64, u8, &'a [u8]);

pub fn read_frames(bytes: &[u8]) -> Result<Vec<FrameRow<'_>>, String> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < bytes.len() {
        let head = bytes.get(at..at + 13).ok_or(format!("a record cut short at byte {at}"))?;
        let ms = u64::from_le_bytes(head[..8].try_into().unwrap());
        let kind = head[8];
        let len = u32::from_le_bytes(head[9..13].try_into().unwrap()) as usize;
        let data = bytes.get(at + 13..at + 13 + len).ok_or(format!("a record cut short at byte {at}"))?;
        out.push((ms, kind, data));
        at += 13 + len;
    }
    Ok(out)
}

pub fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *slot = c;
        }
        t
    });
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = t[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

fn dos_time(t: SystemTime) -> (u16, u16) {
    match spy_core::util::local_parts(t) {
        Some((y, mo, d, h, mi, s, _)) if y >= 1980 => (((h << 11) | (mi << 5) | (s / 2)), (((y - 1980) << 9) | (mo << 5) | d)),
        _ => (0, (1 << 5) | 1),
    }
}

fn files_under(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        if e.file_type()?.is_dir() {
            files_under(&p, base, out)?;
        } else {
            let rel = p.strip_prefix(base).unwrap_or(&p).components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
            out.push((rel, p));
        }
    }
    Ok(())
}

pub fn zip_folder(dir: &Path, zip: &Path) -> Result<u64, String> {
    let top = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "capture".into());
    let mut files = Vec::new();
    files_under(dir, dir, &mut files).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    files.retain(|(rel, _)| !rel.starts_with(&format!("{KEPT}/")));
    let tmp = zip.with_extension("zip.part");
    let mut w = BufWriter::new(File::create(&tmp).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?);
    let mut central = Vec::new();
    let mut offset: u64 = 0;
    let (time, date) = dos_time(SystemTime::now());
    for (rel, path) in &files {
        let data = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let packed = miniz_oxide::deflate::compress_to_vec(&data, 6);
        let (method, body): (u16, &[u8]) = if packed.len() < data.len() { (8, &packed) } else { (0, &data) };
        let name = format!("{top}/{rel}");
        if data.len() as u64 > u64::from(u32::MAX) || offset > u64::from(u32::MAX) {
            return Err(format!("{name} is too big for this zip writer"));
        }
        let crc = crc32(&data);
        let mut local = Vec::with_capacity(30 + name.len());
        local.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes());
        local.extend_from_slice(&0x0800u16.to_le_bytes());
        local.extend_from_slice(&method.to_le_bytes());
        local.extend_from_slice(&time.to_le_bytes());
        local.extend_from_slice(&date.to_le_bytes());
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&(body.len() as u32).to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(name.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(name.as_bytes());
        w.write_all(&local).and_then(|_| w.write_all(body)).map_err(|e| format!("cannot write the zip: {e}"))?;
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&time.to_le_bytes());
        central.extend_from_slice(&date.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(body.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0u8; 12]);
        central.extend_from_slice(&(offset as u32).to_le_bytes());
        central.extend_from_slice(name.as_bytes());
        offset += (local.len() + body.len()) as u64;
    }
    let count = files.len() as u16;
    let mut end = Vec::new();
    end.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    end.extend_from_slice(&[0u8; 4]);
    end.extend_from_slice(&count.to_le_bytes());
    end.extend_from_slice(&count.to_le_bytes());
    end.extend_from_slice(&(central.len() as u32).to_le_bytes());
    end.extend_from_slice(&(offset as u32).to_le_bytes());
    end.extend_from_slice(&0u16.to_le_bytes());
    w.write_all(&central).and_then(|_| w.write_all(&end)).and_then(|_| w.flush()).map_err(|e| format!("cannot write the zip: {e}"))?;
    w.into_inner().map_err(|e| format!("cannot write the zip: {e}"))?.sync_all().map_err(|e| format!("cannot write the zip: {e}"))?;
    check_zip(&tmp, files.len())?;
    std::fs::rename(&tmp, zip).map_err(|e| format!("cannot finish {}: {e}", zip.display()))?;
    Ok(offset + central.len() as u64 + end.len() as u64)
}

pub fn check_zip(path: &Path, expected: usize) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read the zip back: {e}"))?;
    let files = read_zip(&bytes)?;
    if files.len() == expected { Ok(()) } else { Err(format!("the zip holds {} files where {expected} were packed", files.len())) }
}

pub fn read_zip(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let bad = |what: &str| format!("the zip reads back wrong ({what})");
    let part = |at: usize, n: usize| at.checked_add(n).and_then(|end| bytes.get(at..end)).ok_or_else(|| bad("cut short"));
    let u16_at = |at: usize| part(at, 2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])));
    let u32_at = |at: usize| part(at, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let end = bytes.len().checked_sub(22).ok_or_else(|| bad("too short"))?;
    if u32_at(end)? != 0x0605_4b50 {
        return Err(bad("no end record"));
    }
    let mut at = u32_at(end + 16)? as usize;
    let mut out = Vec::new();
    for _ in 0..u16_at(end + 10)? {
        if u32_at(at)? != 0x0201_4b50 {
            return Err(bad("no directory entry"));
        }
        let (method, crc, packed, size, name_len, local) = (u16_at(at + 10)?, u32_at(at + 16)?, u32_at(at + 20)? as usize, u32_at(at + 24)? as usize, u16_at(at + 28)?, u32_at(at + 42)? as usize);
        let name = String::from_utf8(part(at + 46, name_len)?.to_vec()).map_err(|_| bad("a name"))?;
        let body = part(local + 30 + u16_at(local + 26)?, packed)?;
        let data = if method == 8 { miniz_oxide::inflate::decompress_to_vec(body).map_err(|_| bad(&name))? } else { body.to_vec() };
        if data.len() != size || crc32(&data) != crc {
            return Err(bad(&name));
        }
        out.push((name, data));
        at += 46 + name_len;
    }
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn unzip(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        read_zip(bytes).expect("a zip that reads back")
    }

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn a_folder_zips_whole_and_reads_back_byte_for_byte() {
        let td = spy_core::testdir::TestDir::new("capture-zip");
        let root = td.path().to_path_buf();
        let dir = root.join("omnicore-capture-x");
        std::fs::create_dir_all(dir.join("controller")).unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let noise: Vec<u8> = (0..5000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        std::fs::write(dir.join("summary.txt"), "hello").unwrap();
        std::fs::write(dir.join("controller").join("system.xml"), &big).unwrap();
        std::fs::write(dir.join("cert.der"), &noise).unwrap();
        std::fs::write(dir.join("empty.txt"), "").unwrap();
        let zip = root.join("out.zip");
        zip_folder(&dir, &zip).unwrap();
        let files = unzip(&std::fs::read(&zip).unwrap());
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["omnicore-capture-x/cert.der", "omnicore-capture-x/controller/system.xml", "omnicore-capture-x/empty.txt", "omnicore-capture-x/summary.txt"]);
        assert_eq!(files[1].1, big);
        assert_eq!(files[0].1, noise);
        assert!(std::fs::metadata(&zip).unwrap().len() < 100_000);
        assert!(!root.join("out.zip.part").exists());
        check_zip(&zip, 4).unwrap();
        assert!(check_zip(&zip, 5).unwrap_err().contains("4 files"));
        let mut hurt = std::fs::read(&zip).unwrap();
        hurt[60] ^= 0x55;
        std::fs::write(&zip, &hurt).unwrap();
        assert!(check_zip(&zip, 4).is_err(), "a damaged zip is never passed on");
    }

    #[test]
    fn what_is_the_users_own_stays_out_of_the_zip() {
        let td = spy_core::testdir::TestDir::new("capture-kept");
        let out = Output::create(td.path(), SystemTime::now()).unwrap();
        out.keep("event-log-before.tsv", "private");
        out.text("summary.txt", "hello");
        out.flush();
        let zip = out.dir().with_extension("zip");
        zip_folder(out.dir(), &zip).unwrap();
        let names: Vec<String> = unzip(&std::fs::read(&zip).unwrap()).into_iter().map(|f| f.0).collect();
        assert!(names.iter().any(|n| n.ends_with("summary.txt")) && !names.iter().any(|n| n.contains(KEPT)), "{names:?}");
        assert_eq!(std::fs::read_to_string(out.dir().join(KEPT).join("event-log-before.tsv")).unwrap(), "private");
        assert_eq!(out.write_errors(), 0);
        out.text("no-such-folder/x.txt", "x");
        assert_eq!(out.write_errors(), 1);
    }

    #[test]
    fn a_damaged_zip_or_frame_file_is_an_error_never_a_crash() {
        let td = spy_core::testdir::TestDir::new("capture-hurt");
        let out = Output::create(td.path(), SystemTime::now()).unwrap();
        out.text("a.txt", &"hello ".repeat(400));
        out.frame("sweep", 1, FRAME_BINARY, b"protobuf....");
        out.flush();
        let zip = out.dir().with_extension("zip");
        zip_folder(out.dir(), &zip).unwrap();
        let good = std::fs::read(&zip).unwrap();
        let frames = std::fs::read(out.dir().join("frames-sweep.bin")).unwrap();
        for i in 0..good.len() {
            let mut b = good.clone();
            b[i] = !b[i];
            let _ = read_zip(&b);
            let _ = read_zip(&good[..i]);
        }
        for i in 0..frames.len() {
            let mut b = frames.clone();
            b[i] = !b[i];
            let _ = read_frames(&b);
            let _ = read_frames(&frames[..i]);
        }
    }

    #[test]
    fn a_name_from_the_controller_can_never_leave_the_folder() {
        assert_eq!(safe_name("..\\..\\evil/ü:x"), "______evil___x");
        assert_eq!(safe_name(""), "_");
        assert_eq!(safe_name(&"a".repeat(500)).len(), 80);
    }

    #[test]
    fn frames_written_in_phases_read_back_in_order() {
        let td = spy_core::testdir::TestDir::new("capture-frames");
        let root = td.path().to_path_buf();
        let out = Output::create(&root, SystemTime::now()).unwrap();
        out.frame("sweep", 1, FRAME_BINARY, b"protobuf....");
        out.frame("sweep", 2, FRAME_TEXT, b"<html/>");
        out.frame("motion", 3, FRAME_BINARY, b"");
        out.frame("sweep", 4, FRAME_BINARY, b"x");
        out.flush();
        let sweep = std::fs::read(out.dir().join("frames-sweep.bin")).unwrap();
        let rows = read_frames(&sweep).unwrap();
        assert_eq!(rows.iter().map(|r| (r.0, r.1, r.2.len())).collect::<Vec<_>>(), [(1, 1, 12), (2, 2, 7), (4, 1, 1)]);
        assert_eq!(read_frames(&std::fs::read(out.dir().join("frames-motion.bin")).unwrap()).unwrap().len(), 1);
        assert!(read_frames(&sweep[..sweep.len() - 1]).is_err());
        let again = Output::create(&root, SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1)).unwrap();
        let twice = Output::create(&root, SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1)).unwrap();
        assert_ne!(again.dir(), twice.dir());
    }
}

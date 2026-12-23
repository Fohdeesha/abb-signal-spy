use std::path::{Path, PathBuf};

pub struct StayAwake;

#[cfg(windows)]
mod win {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    pub fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn awake(on: bool) {
        use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
        unsafe {
            SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS });
        }
    }

    pub fn free(path: &Path) -> Option<u64> {
        let p = wide(path.as_os_str());
        let mut n = 0u64;
        let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(p.as_ptr(), &mut n, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(n)
    }

    pub fn first_of_its_name(name: &str) -> bool {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        let n = wide(std::ffi::OsStr::new(name));
        unsafe {
            let h = windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, n.as_ptr());
            h.is_null() || GetLastError() != ERROR_ALREADY_EXISTS
        }
    }

    pub fn say(title: &str, text: &str) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
        let (t, x) = (wide(std::ffi::OsStr::new(title)), wide(std::ffi::OsStr::new(text)));
        unsafe {
            MessageBoxW(std::ptr::null_mut(), x.as_ptr(), t.as_ptr(), MB_OK | MB_ICONINFORMATION);
        }
    }

    pub fn version() -> String {
        use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
        let mut v: OSVERSIONINFOW = unsafe { std::mem::zeroed() };
        v.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
        let ok = unsafe { windows_sys::Wdk::System::SystemServices::RtlGetVersion(&mut v) };
        if ok == 0 { format!("Windows {}.{}.{}", v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber) } else { "Windows".into() }
    }
}

#[cfg(not(windows))]
mod win {
    pub fn awake(_: bool) {}
    pub fn free(_: &std::path::Path) -> Option<u64> {
        None
    }
    pub fn first_of_its_name(_: &str) -> bool {
        true
    }
    pub fn say(title: &str, text: &str) {
        eprintln!("{title}: {text}");
    }
    pub fn version() -> String {
        std::env::consts::OS.into()
    }
}

impl StayAwake {
    pub fn new() -> StayAwake {
        win::awake(true);
        StayAwake
    }
}

impl Drop for StayAwake {
    fn drop(&mut self) {
        win::awake(false);
    }
}

pub fn free_bytes(path: &Path) -> Option<u64> {
    win::free(path)
}

pub fn only_one_running(name: &str) -> bool {
    win::first_of_its_name(name)
}

pub fn say(title: &str, text: &str) {
    win::say(title, text);
}

pub fn windows_version() -> String {
    win::version()
}

pub fn result_folders(wanted: &Path) -> Vec<PathBuf> {
    let name = wanted.file_name().map(|n| n.to_os_string()).unwrap_or_else(|| "OmniCore capture".into());
    let mut out = vec![wanted.to_path_buf()];
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    for other in beside.into_iter().chain(local).map(|d| d.join(&name)) {
        if !out.contains(&other) {
            out.push(other);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_results_have_somewhere_else_to_go_when_documents_is_locked() {
        let f = result_folders(Path::new("Z:\\nowhere\\OmniCore capture"));
        assert!(f.len() >= 2, "{f:?}");
        assert!(f.iter().all(|p| p.ends_with("OmniCore capture")), "{f:?}");
    }

    #[cfg(windows)]
    #[test]
    fn windows_answers_the_small_questions() {
        assert!(free_bytes(Path::new("C:\\")).unwrap() > 0);
        assert!(free_bytes(Path::new("Q:\\no\\such\\place")).is_none());
        assert!(windows_version().starts_with("Windows 1"), "{}", windows_version());
        let name = format!("signal-spy-capture-test-{}", std::process::id());
        assert!(only_one_running(&name));
        assert!(!only_one_running(&name));
        drop(StayAwake::new());
    }
}

use std::path::{Path, PathBuf};

#[cfg(windows)]
pub fn documents() -> PathBuf {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath};
    unsafe {
        let mut p: windows_sys::core::PWSTR = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_Documents, 0, std::ptr::null_mut(), &mut p);
        if hr >= 0 && !p.is_null() {
            let mut len = 0;
            while *p.add(len) != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
            CoTaskMemFree(p.cast_const().cast());
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        } else if !p.is_null() {
            CoTaskMemFree(p.cast_const().cast());
        }
    }
    fallback()
}

#[cfg(not(windows))]
pub fn documents() -> PathBuf {
    fallback()
}

fn fallback() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|h| Path::new(&h).join("Documents")).unwrap_or_else(std::env::temp_dir)
}

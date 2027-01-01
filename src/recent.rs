//! Files used lately: Windows' own list (a folder of shortcuts, which programs
//! and their "Open" windows fill, without Explorer too), shown by the file
//! manager as a place of its own.

use crate::fsops::Entry;
use std::path::{Path, PathBuf};

/// Where the file manager goes for it. (No folder can be called like this.)
pub const ROOT: &str = "delfin:recent";

const MOST: usize = 200;

pub fn is_root(p: &Path) -> bool {
    p.as_os_str() == ROOT
}

fn folder() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("Microsoft").join("Windows").join("Recent"))
}

/// The shortcuts, the newest first.
fn shortcuts() -> Vec<(PathBuf, std::time::SystemTime)> {
    let mut all: Vec<_> = folder()
        .and_then(|f| std::fs::read_dir(f).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
        .filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?)))
        .collect();
    all.sort_by(|a, b| b.1.cmp(&a.1));
    all
}

/// The files, the last used first. (Takes a while: call it on another thread.)
pub fn list() -> Vec<Entry> {
    unsafe { windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2) };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (lnk, used) in shortcuts() {
        let Some(p) = crate::shell::startmenu::shortcut_target(&lnk) else { continue };
        let Ok(m) = std::fs::metadata(&p) else { continue };
        if !m.is_file() || !seen.insert(p.to_string_lossy().to_lowercase()) {
            continue;
        }
        out.push(Entry {
            name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            ext: p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default(),
            note: p.parent().map(|d| d.file_name().map_or_else(|| d.display().to_string(), |n| n.to_string_lossy().into_owned())).unwrap_or_default(),
            path: p,
            is_dir: false,
            size: m.len(),
            modified: Some(used),
            hidden: false,
        });
        if out.len() == MOST {
            break;
        }
    }
    out
}

/// A file was opened in Delfin.
pub fn add(p: &Path) {
    let p = p.to_path_buf();
    std::thread::spawn(move || unsafe {
        windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2);
        let w = crate::shell::win::wide(p.as_os_str());
        windows_sys::Win32::UI::Shell::SHAddToRecentDocs(3 /* SHARD_PATHW */, w.as_ptr() as *const _);
    });
}

/// Take these off the list; the files stay.
pub fn forget(files: &[PathBuf]) {
    unsafe { windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2) };
    for (lnk, _) in shortcuts() {
        if crate::shell::startmenu::shortcut_target(&lnk).is_some_and(|t| files.contains(&t)) {
            let _ = std::fs::remove_file(lnk);
        }
    }
}

pub fn forget_all() {
    unsafe { windows_sys::Win32::UI::Shell::SHAddToRecentDocs(0, std::ptr::null()) };
    for (lnk, _) in shortcuts() {
        let _ = std::fs::remove_file(lnk);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn comes_back() {
        let f = std::env::temp_dir().join(format!("delfin-recent-{}.txt", std::process::id()));
        std::fs::write(&f, "x").unwrap();
        if crate::shell::win::wine() {
            // (Wine writes only the first letter of the path: the shortcut is made here.)
            use windows::core::{Interface, HSTRING};
            use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
            use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                l.SetPath(&HSTRING::from(f.as_path())).unwrap();
                let to = super::folder().unwrap().join(format!("{}.lnk", f.file_name().unwrap().to_string_lossy()));
                l.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(to.as_path()), true).unwrap();
            }
        } else {
            super::add(&f);
        }
        let there = || super::list().iter().any(|e| e.path.file_name() == f.file_name());
        let found = (0..40).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            there()
        });
        let links: Vec<_> = super::shortcuts().into_iter().map(|s| (crate::shell::startmenu::shortcut_target(&s.0), s.0)).collect();
        super::forget(&super::list().into_iter().filter(|e| e.path.file_name() == f.file_name()).map(|e| e.path).collect::<Vec<_>>());
        let gone = !there();
        let _ = std::fs::remove_file(&f);
        assert!(found, "{links:?}");
        assert!(gone);
    }
}

//! The programs that live inside delfin.exe. To Windows they are all the same
//! file; on the dock each has its own icon and its own place.

use crate::i18n::tr;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetPropW, PostMessageW, RegisterWindowMessageW, SetPropW};

pub struct Own {
    /// The option delfin.exe is started with.
    option: &'static str,
    /// How the library and the pins start it; empty: not on its own.
    pub cmd: &'static str,
    /// What its windows have for a program (no real file is called that).
    pub exe: &'static str,
    name: &'static str,
    icon: &'static [u8],
}

macro_rules! own {
    ($option:literal, $cmd:literal, $exe:literal, $name:literal, $icon:literal) => {
        Own { option: $option, cmd: $cmd, exe: $exe, name: $name, icon: include_bytes!(concat!("../../assets/", $icon, ".png")) }
    };
}

pub const TERMINAL: &str = "\\delfin-terminal.exe";

static ALL: [Own; 8] = [
    own!("--term", "wt.exe", "\\delfin-terminal.exe", "Terminal", "terminal"),
    own!("--settings", "ms-settings:", "\\delfin-settings.exe", "Settings", "settings"),
    // (Windows' task manager is under the same icon.)
    own!("--taskmgr", "taskmgr.exe", "\\taskmgr.exe", "Task Manager", "tasks"),
    own!("--devmgr", "devmgmt.msc", "\\delfin-devmgr.exe", "Device Manager", "devices"),
    own!("--calc", "delfin --calc", "\\delfin-calc.exe", "Calculator", "calc"),
    own!("--edit", "delfin --edit", "\\delfin-edit.exe", "Notepad", "edit"),
    own!("--recyclebin", "shell:RecycleBinFolder", "\\delfin-bin.exe", "Recycle Bin", "bin"),
    own!("--view", "", "\\delfin-view.exe", "Image viewer", "view"),
];

const MARK: windows_sys::core::PCWSTR = windows_sys::w!("DelfinProgram");

/// Which of them this process is, counted from 1.
fn here() -> usize {
    static HERE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *HERE.get_or_init(|| {
        let first = std::env::args().nth(1).unwrap_or_default();
        let first = if first == "--display" { "--settings" } else { &first };
        ALL.iter().position(|o| o.option == first).map_or(0, |i| i + 1)
    })
}

/// The mark of a window of the file manager.
const FILES: usize = 1000;

/// Let the dock know what this window of ours is.
pub fn mark(h: isize) {
    unsafe {
        SetPropW(h as _, MARK, if here() > 0 { here() } else { FILES } as _);
        let tray = FindWindowW(windows_sys::w!("Shell_TrayWnd"), std::ptr::null());
        if !tray.is_null() {
            PostMessageW(tray, marked(), 0, 0);
        }
    }
}

/// The message that says: a window has its mark now.
pub fn marked() -> u32 {
    static M: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(windows_sys::w!("DelfinProgramMarked")) })
}

/// A new window of delfin.exe that hasn't said yet what it is. (It does within
/// a moment; one that never does is the file manager's.)
pub fn is_pending(h: isize) -> bool {
    static SEEN: std::sync::Mutex<Vec<(isize, Instant)>> = std::sync::Mutex::new(Vec::new());
    if !unsafe { GetPropW(h as _, MARK) }.is_null() {
        return false;
    }
    let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(x) = seen.iter().find(|x| x.0 == h) {
        return x.1.elapsed() < Duration::from_millis(1200);
    }
    seen.retain(|x| super::win::is_window(x.0));
    seen.push((h, Instant::now()));
    true
}

/// What a window of delfin.exe is, if not the file manager.
pub fn of_window(h: isize) -> Option<&'static Own> {
    ALL.get((unsafe { GetPropW(h as _, MARK) } as usize).checked_sub(1)?)
}

pub fn of_exe(exe: &str) -> Option<&'static Own> {
    ALL.iter().find(|o| o.exe == exe)
}

pub fn of_cmd(cmd: &str) -> Option<&'static Own> {
    ALL.iter().find(|o| o.cmd.eq_ignore_ascii_case(cmd))
}

impl Own {
    pub fn name(&self) -> &'static str {
        tr(self.name)
    }

    pub fn icon(&self) -> Option<(usize, usize, Vec<u8>)> {
        let i = image::load_from_memory(self.icon).ok()?.to_rgba8();
        Some((i.width() as usize, i.height() as usize, i.into_raw()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_has_its_own() {
        for o in &ALL {
            assert!(o.icon().is_some_and(|i| i.0 == 128), "{}", o.name);
            assert_eq!(of_exe(o.exe).map(|x| x.option), Some(o.option));
            assert!(o.cmd.is_empty() || of_cmd(o.cmd).map(|x| x.option) == Some(o.option));
        }
        assert!(of_exe("c:\\windows\\system32\\taskmgr.exe").is_none());
    }
}

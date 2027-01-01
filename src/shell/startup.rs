//! Explorer normally starts "startup apps" at sign-in. Without Explorer we do it.
//! Respects entries disabled in Task Manager → Startup apps.

use super::win;
use std::path::{Path, PathBuf};
use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use winreg::RegKey;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

/// Task Manager stores a binary flag; an odd first byte means "disabled".
fn disabled(list: &str, name: &str) -> bool {
    let path = format!(r"{APPROVED}\{list}");
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].iter().any(|&root| {
        RegKey::predef(root)
            .open_subkey(&path)
            .and_then(|k| k.get_raw_value(name))
            .map(|v| v.bytes.first().is_some_and(|b| b & 1 == 1))
            .unwrap_or(false)
    })
}

/// `%ProgramFiles%` and the like.
fn expand(s: &str) -> String {
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    let from = win::wide(s);
    let mut buf = vec![0u16; 8192];
    let n = unsafe { ExpandEnvironmentStringsW(from.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n > buf.len() {
        return s.to_string();
    }
    String::from_utf16_lossy(&buf[..n - 1])
}

/// The program and its arguments. Many programs register themselves without
/// quotes (`D:\Riot Games\Riot Client\x.exe --quiet`): then, as Windows does
/// it, the path goes on over the spaces until there is such a file.
/// None when the program isn't there (any more).
fn split(cmd: &str, is_file: impl Fn(&str) -> bool) -> Option<(String, String)> {
    let cmd = cmd.trim();
    if let Some(rest) = cmd.strip_prefix('"') {
        let (file, args) = rest.split_once('"')?;
        return (!file.contains('\\') || is_file(file)).then(|| (file.to_string(), args.trim().to_string()));
    }
    let ends = cmd.match_indices(' ').map(|(i, _)| i).chain([cmd.len()]);
    for i in ends {
        let file = &cmd[..i];
        for f in [file.to_string(), format!("{file}.exe")] {
            if file.contains('\\') && is_file(&f) {
                return Some((f, cmd[i..].trim().to_string()));
            }
        }
    }
    // A name alone (`rundll32.exe …`): Windows knows where it is.
    let (file, args) = cmd.split_once(' ').unwrap_or((cmd, ""));
    (!file.is_empty() && !file.contains('\\')).then(|| (file.to_string(), args.trim().to_string()))
}

/// Start it. What can't be started is only noted in shell.log: Explorer keeps
/// quiet about it too.
fn start(name: &str, cmd: &str) {
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW};
    let cmd = expand(cmd);
    if cmd.trim().is_empty() {
        return;
    }
    let Some((file, args)) = split(&cmd, |f| Path::new(f).is_file()) else {
        return super::shell_log(&format!("start-up: {name}: no such program: {cmd}"));
    };
    let (f, a) = (win::wide(&file), win::wide(&args));
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_FLAG_NO_UI | 0x100 /* SEE_MASK_NOASYNC */;
        info.lpFile = f.as_ptr();
        info.lpParameters = a.as_ptr();
        info.nShow = 1; // SW_SHOWNORMAL
        if ShellExecuteExW(&mut info) == 0 {
            super::shell_log(&format!("start-up: {name}: couldn't start {file}"));
        }
    }
}

fn run_key(root: &RegKey, path: &str, approved_list: &str) {
    let Ok(k) = root.open_subkey(path) else {
        return;
    };
    let names: Vec<String> = k
        .enum_values()
        .filter_map(|v| v.ok())
        .map(|(n, _)| n)
        .collect();
    for name in names {
        if disabled(approved_list, &name) {
            continue;
        }
        if let Ok(cmd) = k.get_value::<String, _>(&name) {
            start(&name, &cmd);
        }
    }
}

fn run_folder(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case("desktop.ini") || disabled("StartupFolder", &name) {
            continue;
        }
        super::win::shell_open(e.path());
    }
}

pub fn run_startup_items() {
    unsafe {
        windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2 | 0x4);
    }
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    run_key(&hkcu, RUN, "Run");
    run_key(&hklm, RUN, "Run");
    run_key(&hklm, RUN32, "Run32");

    if let Some(roaming) = dirs::config_dir() {
        run_folder(&roaming.join(r"Microsoft\Windows\Start Menu\Programs\Startup"));
    }
    if let Ok(pd) = std::env::var("ProgramData") {
        run_folder(&PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs\StartUp"));
    }
    // (What they need may still be starting itself.)
    std::thread::sleep(std::time::Duration::from_secs(6));
    super::storetasks::start_all();
}

#[cfg(test)]
mod tests {
    use super::split;

    fn ours(f: &str) -> bool {
        [r"D:\Riot Games\Riot Client\RiotClientServices.exe", r"C:\A\b.exe"].contains(&f)
    }

    #[test]
    fn commands() {
        let s = |c: &str| split(c, ours);
        let pair = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        // Without quotes, over the spaces.
        assert_eq!(
            s(r"D:\Riot Games\Riot Client\RiotClientServices.exe --launch-background-mode"),
            pair(r"D:\Riot Games\Riot Client\RiotClientServices.exe", "--launch-background-mode")
        );
        assert_eq!(s("\"C:\\A\\b.exe\" -silent \"x y\""), pair(r"C:\A\b.exe", "-silent \"x y\""));
        assert_eq!(s(r"C:\A\b /tray"), pair(r"C:\A\b.exe", "/tray"));
        assert_eq!(s("rundll32.exe shell32.dll,x"), pair("rundll32.exe", "shell32.dll,x"));
        // Not installed any more.
        assert_eq!(s(r"D:\Gone Games\x.exe --quiet"), None);
        assert_eq!(s("\"D:\\Gone\\x.exe\""), None);
    }
}

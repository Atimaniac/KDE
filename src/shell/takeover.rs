//! What Explorer did for other programs besides its windows.
//!
//! **Store apps.** Settings, the Store, Calculator and other apps of that kind
//! only open when somebody runs Windows' "immersive shell". Explorer does; in
//! Windows 11 `ShellAppRuntime.exe` does it on its own. It brings a desktop
//! window (`Progman`) and ends at once unless that one becomes the shell's
//! window, so it goes first and Delfin's desktop waits for it (`ready`) and
//! lies above it. Windows 10 has no such program: there nothing changes.
//!
//! **Programs at sign-in.** That program would start the ones of the *Run*
//! keys, also those switched off in the Task Manager. A mark that Explorer
//! leaves in the registry for the session says it is done already; Delfin
//! starts them itself (`startup`).
//!
//! **What comes along.** Windows' Start menu, search and notifications are
//! programs too, and come back with it. Delfin has its own: theirs are hidden.

use super::win;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HWND};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

const HOST: &str = "ShellAppRuntime.exe";
/// Programs of Windows whose windows Delfin shows instead.
const THEIRS: [&str; 4] = ["StartMenuExperienceHost.exe", "SearchHost.exe", "SearchApp.exe", "ShellExperienceHost.exe"];

/// 0: not asked for yet, 1: on its way, 2: there, or it won't come.
static STATE: AtomicU8 = AtomicU8::new(0);
/// Delfin hears notifications (see `notify`): Windows' own need not show.
pub static HEARD: AtomicBool = AtomicBool::new(false);

fn host_file() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32").join(HOST);
    p.is_file().then_some(p)
}

fn session(pid: u32) -> Option<u32> {
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    let mut s = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut s) } != 0).then_some(s)
}

/// The processes of these names, of this sign-in.
pub fn processes(names: &[&str]) -> Vec<(u32, String)> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut list = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap as isize == -1 {
            return list;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut e);
        while more != 0 {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..n]);
            if names.iter().any(|x| x.eq_ignore_ascii_case(&name)) {
                list.push((e.th32ProcessID, name));
            }
            more = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    let ours = session(std::process::id());
    list.retain(|(p, _)| session(*p) == ours);
    list
}

/// End a process, and wait for it for a moment.
pub fn end(pid: u32) {
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_TERMINATE};
    unsafe {
        let p = OpenProcess(PROCESS_TERMINATE | 0x0010_0000 /* SYNCHRONIZE */, 0, pid);
        if !p.is_null() {
            // (1: how taskkill ends one. Windows doesn't start an Explorer ended so again.)
            TerminateProcess(p, 1);
            WaitForSingleObject(p, 2000);
            CloseHandle(p);
        }
    }
}

/// The process the shell's window belongs to. 0: there is none.
fn owner() -> u32 {
    unsafe {
        let h = GetShellWindow();
        let mut pid = 0;
        if !h.is_null() {
            GetWindowThreadProcessId(h, &mut pid);
        }
        pid
    }
}

fn host_owns() -> bool {
    let o = owner();
    o != 0 && processes(&[HOST]).iter().any(|p| p.0 == o)
}

/// Store apps open although Explorer doesn't run.
pub fn store_apps() -> bool {
    STATE.load(Ordering::Relaxed) == 2 && host_owns()
}

/// May Delfin's desktop start? The first time this is asked (Explorer isn't
/// running then) the program for the Store apps is started.
pub fn ready() -> bool {
    if STATE.compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        let file = host_file().filter(|_| super::panelcfg::PanelCfg::load().store_apps);
        let Some(file) = file else {
            STATE.store(2, Ordering::Relaxed);
            return true;
        };
        let started = std::thread::Builder::new().name("delfin-store-apps".into()).spawn(move || keep(file));
        if started.is_err() {
            STATE.store(2, Ordering::Relaxed);
        }
    }
    STATE.load(Ordering::Relaxed) == 2
}

fn keep(file: PathBuf) {
    bring(&file);
    STATE.store(2, Ordering::Relaxed);
    std::thread::Builder::new().name("delfin-hush".into()).spawn(hush).ok();
    let (mut tries, mut ended) = (0, [0u8; 2]);
    let since = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(10));
        if win::explorer_running() {
            continue;
        }
        // It went away: again, but not for ever.
        if owner() == 0 && tries < 5 {
            tries += 1;
            bring(&file);
        }
        // Start and search: nobody opens them. Each at most twice (something may want them back).
        if since.elapsed() > Duration::from_secs(20) {
            for (pid, name) in processes(&THEIRS[..3]) {
                let i = (name != THEIRS[0]) as usize;
                if ended[i] < 2 {
                    ended[i] += 1;
                    end(pid);
                }
            }
        }
    }
}

fn wait_for(time: Duration, mut done: impl FnMut() -> bool) -> bool {
    let from = Instant::now();
    while from.elapsed() < time {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    done()
}

fn bring(file: &std::path::Path) {
    use std::process::{Command, Stdio};
    let there = processes(&[HOST]);
    if !there.is_empty() {
        // Left over from Explorer: it may be taking the place right now.
        if wait_for(Duration::from_millis(1500), host_owns) {
            return super::shell_log("Store apps: their host runs already");
        }
        there.iter().for_each(|p| end(p.0));
    }
    if owner() != 0 {
        return super::shell_log("Store apps: another program has the shell's window");
    }
    mark_started(false);
    match Command::new(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(mut child) => {
            let up = wait_for(Duration::from_secs(5), || host_owns() || !matches!(child.try_wait(), Ok(None)));
            let ended = child.try_wait().ok().flatten();
            super::shell_log(&format!("Store apps: host started, has the shell's window: {}, ended: {ended:?}", up && ended.is_none()));
        }
        Err(e) => super::shell_log(&format!("Store apps: {e}")),
    }
}

/// Before Explorer becomes the shell again it has to go.
pub fn end_host() {
    processes(&[HOST]).iter().for_each(|p| end(p.0));
}

/// Leave Explorer's marks (gone with the session) that the programs of this
/// sign-in were started: those of the Run keys, with `all` those of the Startup folder too.
pub fn mark_started(all: bool) {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegCreateKeyExW, HKEY_CURRENT_USER};
    let Some(s) = session(std::process::id()) else { return };
    for name in ["RunStuffHasBeenRun", "StartupHasBeenRun"].iter().take(1 + all as usize) {
        let path = win::wide(format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\SessionInfo\{s}\{name}"));
        unsafe {
            let mut k = std::ptr::null_mut();
            if RegCreateKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, std::ptr::null(), 1 /* VOLATILE */, 0x20019, std::ptr::null(), &mut k, std::ptr::null_mut()) == 0 {
                RegCloseKey(k);
            }
        }
    }
}

/// Explorer as the shell for the rest of this sign-in. (It only becomes that
/// when Windows' settings name it: Delfin's name is away for that moment. If
/// something goes wrong meanwhile, Explorer stays: the safe way round.)
pub fn explorer_for_now() {
    use winreg::{enums::*, RegKey};
    end_host();
    mark_started(true);
    let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(super::install::WINLOGON, KEY_READ | KEY_SET_VALUE).ok();
    let old = key.as_ref().and_then(|k| k.get_raw_value("Shell").ok());
    if let (Some(k), Some(_)) = (&key, &old) {
        let _ = k.delete_value("Shell");
    }
    std::thread::sleep(Duration::from_millis(300));
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let _ = std::process::Command::new(format!(r"{root}\explorer.exe")).spawn();
    wait_for(Duration::from_secs(8), win::explorer_running);
    if let (Some(k), Some(v)) = (key, old) {
        let _ = k.set_raw_value("Shell", &v);
    }
}

// ------------------------------------------------------------------ their windows

unsafe extern "system" fn shown(_: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK, _: u32, h: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object == 0 && !h.is_null() {
        hide(h);
    }
}

unsafe fn hide(h: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, IsWindowVisible, ShowWindowAsync};
    if win::EXPLORER_PRESENT.load(Ordering::Relaxed) || IsWindowVisible(h) == 0 {
        return;
    }
    let mut c = [0u16; 64];
    let n = GetClassNameW(h, c.as_mut_ptr(), 64).max(0) as usize;
    if String::from_utf16_lossy(&c[..n]) != "Windows.UI.Core.CoreWindow" {
        return;
    }
    // Notifications stay when Delfin may not read them.
    let toasts = win::window_exe(h as isize).and_then(|p| Some(p.file_name()?.eq_ignore_ascii_case(THEIRS[3]))).unwrap_or(false);
    if !toasts || HEARD.load(Ordering::Relaxed) {
        ShowWindowAsync(h, 0);
    }
}

/// Listens to those programs alone: nothing else in Windows is slowed down.
fn hush() {
    use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent};
    use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, SetTimer, MSG};
    let mut heard: Vec<(u32, [isize; 2])> = Vec::new();
    unsafe {
        SetTimer(std::ptr::null_mut(), 0, 3000, None);
        let mut msg: MSG = std::mem::zeroed();
        loop {
            let now = processes(&THEIRS);
            heard.retain(|(p, hooks)| {
                let stays = now.iter().any(|n| n.0 == *p);
                if !stays {
                    hooks.iter().for_each(|h| { UnhookWinEvent(*h as _); });
                }
                stays
            });
            for (pid, _) in now {
                if !heard.iter().any(|h| h.0 == pid) {
                    // EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED
                    heard.push((pid, [0x8002, 0x8018].map(|e| SetWinEventHook(e, e, std::ptr::null_mut(), Some(shown), pid, 0, 0) as isize)));
                }
            }
            loop {
                if GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) <= 0 {
                    return;
                }
                if msg.message == 0x0113 {
                    break;
                }
                DispatchMessageW(&msg);
            }
        }
    }
}

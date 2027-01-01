//! "Show in folder" from other programs, without Explorer.
//!
//! Programs reveal a file with `explorer.exe /select,<file>` or
//! `SHOpenFolderAndSelectItems`; both open an Explorer window even when
//! Delfin is the shell. While Delfin is the shell, this watches for Explorer
//! folder windows (class CabinetWClass), asks the shell which folder they show
//! and what is selected, closes them and opens the same place in Delfin.
//!
//! Folders that are not on disk (Control Panel, Network, "This PC") are left
//! in Explorer: Delfin can't show them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::core::{Interface, BSTR};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{Folder2, FolderItems, IShellFolderViewDual, IShellWindows, IWebBrowserApp, ShellWindows};

static STARTED: AtomicBool = AtomicBool::new(false);

/// What an Explorer window shows: its folder and the first selected item.
fn location_of(hwnd: isize) -> Option<(String, Option<String>)> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        let count = windows.Count().ok()?;
        for i in 0..count {
            let Ok(disp) = windows.Item(&VARIANT::from(i)) else { continue };
            let Ok(browser) = disp.cast::<IWebBrowserApp>() else { continue };
            if browser.HWND().ok().map(|h| h.0 as isize) != Some(hwnd) {
                continue;
            }
            let view: IShellFolderViewDual = browser.Document().ok()?.cast().ok()?;
            let folder: Folder2 = view.Folder().ok()?.cast().ok()?;
            let path: BSTR = folder.Self_().ok()?.Path().ok()?;
            let selected = view.SelectedItems().ok().and_then(|items: FolderItems| {
                (items.Count().ok()? > 0).then(|| items.Item(&VARIANT::from(0)).ok()?.Path().ok().map(|p| p.to_string()))?
            });
            return Some((path.to_string(), selected));
        }
        None
    }
}

/// Is this a plain folder (or file) on disk Delfin can show?
fn on_disk(p: &str) -> bool {
    !p.is_empty() && !p.starts_with("::") && std::path::Path::new(p).exists()
}

/// Explorer folder windows open right now.
fn explorer_windows() -> Vec<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, IsWindowVisible};
    // By the class: Windows goes through them itself, far cheaper than asking each.
    let class = super::win::wide("CabinetWClass");
    let mut list: Vec<isize> = Vec::new();
    let mut h = std::ptr::null_mut();
    unsafe {
        loop {
            h = FindWindowExW(std::ptr::null_mut(), h, class.as_ptr(), std::ptr::null());
            if h.is_null() || list.len() > 200 {
                return list;
            }
            if IsWindowVisible(h) != 0 {
                list.push(h as isize);
            }
        }
    }
}

/// Delfin owns the taskbar (it is the shell), so stray Explorer windows are
/// programs asking to show a folder.
fn we_are_shell() -> bool {
    !super::win::explorer_running() && super::win::find_class("Shell_TrayWnd").is_some_and(|h| super::win::pid_of(h) == std::process::id())
}

static WATCHER: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();
static WINDOW_MADE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Windows told the shell that a window was made: look now.
pub fn window_made() {
    WINDOW_MADE.store(true, Ordering::Relaxed);
    if let Some(t) = WATCHER.get() {
        t.unpark();
    }
}

/// Start watching (once per process; it does nothing while Explorer is the shell).
pub fn start() {
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::Builder::new()
        .name("delfin-explorer-catch".into())
        .spawn(|| {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            // Windows that were already there when we started are the user's own.
            let mut known: Vec<isize> = explorer_windows();
            // New windows wait a moment: Explorer navigates and selects after it shows.
            let mut pending: Vec<(isize, Instant)> = Vec::new();
            let _ = WATCHER.set(std::thread::current());
            let mut busy = Instant::now();
            loop {
                // Four looks a second for a while after a window was made
                // (Windows tells the shell, see `tray`), or while one waits;
                // else asleep, with a look now and then should a message be lost.
                if pending.is_empty() && busy.elapsed() > Duration::from_secs(3) {
                    std::thread::park_timeout(Duration::from_secs(5));
                    if WINDOW_MADE.swap(false, Ordering::Relaxed) {
                        busy = Instant::now();
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(250));
                }
                let now = explorer_windows();
                known.retain(|h| now.contains(h));
                if pending.is_empty() && now.iter().all(|h| known.contains(h)) {
                    continue; // nothing new: nothing to ask the registry about
                }
                // Only while Delfin is the shell and opens folders (Delfin settings).
                if !we_are_shell() || !super::install::folder_handler_set() {
                    known = now;
                    pending.clear();
                    continue;
                }
                for h in &now {
                    if !known.contains(h) && !pending.iter().any(|(p, _)| p == h) {
                        pending.push((*h, Instant::now()));
                    }
                }
                let mut keep = Vec::new();
                for (h, since) in pending.drain(..) {
                    if !now.contains(&h) {
                        continue;
                    }
                    if since.elapsed() < Duration::from_millis(400) {
                        keep.push((h, since));
                        continue;
                    }
                    known.push(h);
                    let Some((folder, selected)) = location_of(h) else { continue };
                    let target = match selected {
                        Some(s) if on_disk(&s) => s,
                        _ if on_disk(&folder) => folder,
                        _ => continue, // Control Panel and friends stay in Explorer
                    };
                    unsafe {
                        windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(h as _, 0x0010 /* WM_CLOSE */, 0, 0);
                    }
                    super::win::spawn_self(Some(std::path::Path::new(&target)));
                }
                pending = keep;
            }
        })
        .ok();
}

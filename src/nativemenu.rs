//! Explorer's own right-click menu (IContextMenu) for files and folders, with
//! everything other programs add to it: Git, 7-Zip, cloud drives, antivirus,
//! "Send to", "Open with", "Share", …
//!
//! Delfin keeps its own menu; this one is behind "Show more options" and
//! Shift + right-click, like on Windows 11.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCSTR, PCWSTR, PSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    IContextMenu, IContextMenu2, IContextMenu3, CMF_CANRENAME, CMF_EXPLORE, CMF_EXTENDEDVERBS, CMF_NORMAL, CMIC_MASK_CONTROL_DOWN,
    CMIC_MASK_PTINVOKE, CMIC_MASK_SHIFT_DOWN, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, GCS_VERBW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, PostMessageW, RegisterClassW, SetForegroundWindow,
    TrackPopupMenuEx, HMENU, SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WM_DRAWITEM, WM_INITMENUPOPUP,
    WM_MEASUREITEM, WM_MENUCHAR, WM_NULL, WNDCLASSW, WS_POPUP,
};

/// Not in the `windows` crate: the same bit as SEE_MASK_UNICODE (shobjidl_core.h).
const CMIC_MASK_UNICODE: u32 = 0x4000;

/// What the menu asked Delfin to do itself.
pub enum Outcome {
    /// Nothing picked, or the shell did it.
    Done,
    /// "Rename": Delfin's rename box.
    Rename,
    /// "Open" on a folder: show it in Delfin rather than Explorer.
    Open(PathBuf),
}

const FIRST: u32 = 1;
const LAST: u32 = 0x7FFF;

thread_local! {
    /// The menu being shown, for the owner-drawn submenus ("Send to", "Open with", "New").
    static ACTIVE: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        let cm = ACTIVE.with(|a| a.borrow().clone());
        if let Some(cm) = cm {
            if let Ok(cm3) = cm.cast::<IContextMenu3>() {
                let mut result = LRESULT(0);
                if cm3.HandleMenuMsg2(msg, wparam, lparam, Some(&mut result)).is_ok() {
                    return result;
                }
            } else if let Ok(cm2) = cm.cast::<IContextMenu2>() {
                if cm2.HandleMenuMsg(msg, wparam, lparam).is_ok() {
                    return LRESULT(0);
                }
            }
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// A hidden window that owns the menu and passes its messages to the shell.
fn host_window() -> Option<HWND> {
    unsafe {
        let class = windows::core::w!("DelfinMenuHost");
        let wc = WNDCLASSW { lpfnWndProc: Some(host_proc), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc); // fails harmlessly when already registered
        CreateWindowExW(WINDOW_EX_STYLE(0), class, PCWSTR::null(), WS_POPUP, 0, 0, 0, 0, None, None, None, None).ok()
    }
}

fn key_down(vk: i32) -> bool {
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(vk) < 0 }
}

/// Show the menu of these items (all from one folder) at a screen point.
pub fn show_items(owner: isize, paths: &[PathBuf], at: (i32, i32)) -> Outcome {
    let owner = HWND(owner as _);
    let Some(cm) = crate::shellobj::ui_object::<IContextMenu>(owner, paths) else { return Outcome::Done };
    let dir = paths.first().and_then(|p| p.parent()).map(Path::to_path_buf);
    track(owner, cm, at, dir.as_deref(), paths)
}

/// Show the menu of a folder's empty space (New, Paste, …).
pub fn show_background(owner: isize, dir: &Path, at: (i32, i32)) -> Outcome {
    let owner = HWND(owner as _);
    let Some(cm) = crate::shellobj::folder_view_object::<IContextMenu>(owner, dir) else { return Outcome::Done };
    track(owner, cm, at, Some(dir), &[])
}

fn track(owner: HWND, cm: IContextMenu, at: (i32, i32), dir: Option<&Path>, paths: &[PathBuf]) -> Outcome {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return Outcome::Done };
        let mut flags = CMF_NORMAL | CMF_EXPLORE | CMF_CANRENAME;
        if key_down(0x10 /* VK_SHIFT */) {
            flags |= CMF_EXTENDEDVERBS;
        }
        if cm.QueryContextMenu(menu, 0, FIRST, LAST, flags).is_err() {
            let _ = DestroyMenu(menu);
            return Outcome::Done;
        }
        let Some(host) = host_window() else {
            let _ = DestroyMenu(menu);
            return Outcome::Done;
        };
        ACTIVE.with(|a| *a.borrow_mut() = Some(cm.clone()));
        let _ = SetForegroundWindow(host);
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, at.0, at.1, host, None).0 as u32;
        let _ = PostMessageW(Some(host), WM_NULL, WPARAM(0), LPARAM(0));
        ACTIVE.with(|a| *a.borrow_mut() = None);

        let outcome = if cmd >= FIRST {
            run(owner, &cm, cmd - FIRST, at, dir, paths)
        } else {
            Outcome::Done
        };
        let _ = DestroyMenu(menu);
        let _ = DestroyWindow(host);
        outcome
    }
}

unsafe fn verb_of(cm: &IContextMenu, id: u32) -> String {
    let mut buf = [0u16; 128];
    let ok = cm.GetCommandString(id as usize, GCS_VERBW, None, PSTR(buf.as_mut_ptr() as *mut u8), buf.len() as u32).is_ok();
    if !ok {
        return String::new();
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n]).to_lowercase()
}

unsafe fn run(owner: HWND, cm: &IContextMenu, id: u32, at: (i32, i32), dir: Option<&Path>, paths: &[PathBuf]) -> Outcome {
    let verb = verb_of(cm, id);
    match verb.as_str() {
        "rename" if !paths.is_empty() => return Outcome::Rename,
        "open" | "explore" | "opennewwindow" if paths.len() == 1 && paths[0].is_dir() => return Outcome::Open(paths[0].clone()),
        _ => {}
    }
    let dir_w: Option<Vec<u16>> = dir.map(|d| d.as_os_str().encode_wide_z());
    let mut mask = CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE;
    if key_down(0x11 /* VK_CONTROL */) {
        mask |= CMIC_MASK_CONTROL_DOWN;
    }
    if key_down(0x10) {
        mask |= CMIC_MASK_SHIFT_DOWN;
    }
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: mask,
        hwnd: owner,
        // MAKEINTRESOURCE: the command's offset, not a string.
        lpVerb: PCSTR(id as usize as *const u8),
        lpVerbW: PCWSTR(id as usize as *const u16),
        lpDirectoryW: dir_w.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: POINT { x: at.0, y: at.1 },
        ..Default::default()
    };
    let _ = cm.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO);
    Outcome::Done
}

trait WideZ {
    fn encode_wide_z(&self) -> Vec<u16>;
}

impl WideZ for std::ffi::OsStr {
    fn encode_wide_z(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().chain(Some(0)).collect()
    }
}

#[allow(dead_code)]
fn _assert_menu_type(_: HMENU) {}

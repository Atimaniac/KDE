//! Notification area (system tray) host.
//!
//! Programs add tray icons with `Shell_NotifyIcon`, which finds the window of
//! class `Shell_TrayWnd` and sends it a WM_COPYDATA message. Explorer normally
//! owns that window; in shell mode we create it ourselves, decode the messages
//! the same way Explorer does, and send mouse clicks back to the program.
//!
//! Beside Explorer there are two such windows. Programs find the one that is
//! higher up: ours is kept there, and hands everything on to Explorer's, so
//! both show the same icons.

use super::win::{icon_rgba, pid_of, wide};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW,
    DispatchMessageW, GetMessageW, PostMessageW, RegisterClassW, RegisterWindowMessageW,
    SendNotifyMessageW, TranslateMessage, MSG, WNDCLASSW,
};

// Shell_NotifyIcon messages
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETFOCUS: u32 = 3;
const NIM_SETVERSION: u32 = 4;
// NOTIFYICONDATA flags
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;
const NIF_INFO: u32 = 0x10;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x01;
// Callback notifications
const NIN_SELECT: u32 = 0x0400;
pub const NIN_BALLOONTIMEOUT: u32 = 0x0404;
pub const NIN_BALLOONUSERCLICK: u32 = 0x0405;
const WM_CONTEXTMENU: u32 = 0x007B;
const NIN_POPUPOPEN: u32 = 0x0406;
const NIN_POPUPCLOSE: u32 = 0x0407;
const NIF_SHOWTIP: u32 = 0x80;

/// A property of our `Shell_TrayWnd`: tells it from Explorer's.
pub const OURS: &str = "DelfinTray";
/// Where the panel's icons are (screen pixels), and the edge it is on (as Windows numbers them).
pub static PLACE: Mutex<([i32; 4], u32)> = Mutex::new(([0; 4], 3));

/// NOTIFYICONDATAW as it travels inside WM_COPYDATA: handles are always
/// 32-bit, whatever the bitness of the sending program.
#[repr(C)]
#[derive(Clone, Copy)]
struct NotifyIconData32 {
    cb_size: u32,
    hwnd: u32,
    uid: u32,
    flags: u32,
    callback: u32,
    hicon: u32,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    timeout_or_version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: [u8; 16],
    balloon_icon: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TrayData {
    signature: u32,
    message: u32,
    nid: NotifyIconData32,
}

#[repr(C)]
struct CopyData {
    dw_data: usize,
    cb_data: u32,
    lp_data: *const c_void,
}

#[derive(Clone)]
pub struct TrayIcon {
    pub hwnd: isize,
    pub uid: u32,
    guid: Option<[u8; 16]>,
    pub callback: u32,
    pub version: u32,
    pub tip: String,
    pub hidden: bool,
    pub icon: Option<(usize, usize, Arc<Vec<u8>>)>,
    pub icon_gen: u64,
    /// It shows something of its own when the pointer is on it.
    pub own_tip: bool,
}

#[derive(Clone)]
pub struct Balloon {
    pub hwnd: isize,
    pub uid: u32,
    pub callback: u32,
    pub version: u32,
    pub title: String,
    pub text: String,
}

#[derive(Default)]
pub struct TrayState {
    pub icons: Vec<TrayIcon>,
    pub balloons: Vec<Balloon>,
    gen: u64,
}

pub type Shared = Arc<Mutex<TrayState>>;

static STATE: OnceLock<Shared> = OnceLock::new();
/// Called (from the tray thread) whenever the icons change.
static WAKER: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

fn wstr(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

/// 32-bit handles are sign-extended to 64-bit.
fn handle(v: u32) -> isize {
    v as i32 as isize
}

fn apply(ic: &mut TrayIcon, nid: &NotifyIconData32, gen: &mut u64) {
    if nid.flags & NIF_MESSAGE != 0 {
        ic.callback = nid.callback;
    }
    if nid.flags & NIF_ICON != 0 {
        // Copy the pixels now: the program may destroy the icon right after.
        *gen += 1;
        // (Without a readable picture: that of the program, so its menu stays within reach.)
        ic.icon = icon_rgba(handle(nid.hicon))
            .or_else(|| {
                let exe = (nid.hicon != 0).then(|| super::win::window_exe(ic.hwnd))??;
                super::win::file_icon_rgba(&exe, false)
            })
            .map(|(w, h, px)| (w, h, Arc::new(px)));
        ic.icon_gen = *gen;
    }
    if nid.flags & NIF_TIP != 0 {
        ic.tip = wstr(&nid.tip);
        ic.own_tip = nid.flags & NIF_SHOWTIP == 0;
    }
    if nid.flags & NIF_STATE != 0 && nid.state_mask & NIS_HIDDEN != 0 {
        ic.hidden = nid.state & NIS_HIDDEN != 0;
    }
}

unsafe fn handle_notify(cds: &CopyData) -> bool {
    let mut td: TrayData = std::mem::zeroed();
    let n = (cds.cb_data as usize).min(std::mem::size_of::<TrayData>());
    std::ptr::copy_nonoverlapping(
        cds.lp_data as *const u8,
        &mut td as *mut TrayData as *mut u8,
        n,
    );
    if td.signature != 0x3475_3423 {
        return false;
    }
    let nid = td.nid;
    let hwnd = handle(nid.hwnd);
    let guid = (nid.flags & NIF_GUID != 0).then_some(nid.guid);

    let Some(shared) = STATE.get() else {
        return false;
    };
    let mut guard = match shared.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    let st = &mut *guard;
    let pos = st.icons.iter().position(|i| match (guid, i.guid) {
        (Some(a), Some(b)) => a == b,
        _ => i.hwnd == hwnd && i.uid == nid.uid,
    });

    let ok = match td.message {
        NIM_ADD => {
            match pos {
                Some(p) => {
                    // (An icon with a name of its own, from a program that was started again.)
                    (st.icons[p].hwnd, st.icons[p].uid) = (hwnd, nid.uid);
                    apply(&mut st.icons[p], &nid, &mut st.gen)
                }
                None => {
                    let mut ic = TrayIcon {
                        hwnd,
                        uid: nid.uid,
                        guid,
                        callback: 0,
                        version: 0,
                        tip: String::new(),
                        hidden: false,
                        icon: None,
                        icon_gen: 0,
                        own_tip: false,
                    };
                    apply(&mut ic, &nid, &mut st.gen);
                    st.icons.push(ic);
                }
            }
            true
        }
        NIM_MODIFY => match pos {
            Some(p) => {
                apply(&mut st.icons[p], &nid, &mut st.gen);
                true
            }
            None => false, // tells the program to NIM_ADD again
        },
        NIM_DELETE => match pos {
            Some(p) => {
                st.icons.remove(p);
                true
            }
            None => false,
        },
        NIM_SETFOCUS => true,
        NIM_SETVERSION => match pos {
            Some(p) => {
                st.icons[p].version = nid.timeout_or_version;
                true
            }
            None => false,
        },
        _ => false,
    };

    // Balloon / notification text.
    if ok && (td.message == NIM_ADD || td.message == NIM_MODIFY) && nid.flags & NIF_INFO != 0 {
        let text = wstr(&nid.info);
        if !text.is_empty() {
            let (callback, version) = pos
                .and_then(|p| st.icons.get(p))
                .or_else(|| st.icons.last())
                .map(|i| (i.callback, i.version))
                .unwrap_or((nid.callback, 0));
            st.balloons.push(Balloon {
                hwnd,
                uid: nid.uid,
                callback,
                version,
                title: wstr(&nid.info_title),
                text,
            });
        }
    }
    drop(guard);
    if let Some(wake) = WAKER.get() {
        wake();
    }
    ok
}

/// Screen rectangles of the icons as last drawn on the panel, in pixels.
static ICON_RECTS: Mutex<Vec<((isize, u32), [i32; 4])>> = Mutex::new(Vec::new());

/// Called by the panel while drawing: where an icon is on screen (pixels).
pub fn set_icon_rect(hwnd: isize, uid: u32, rect: [i32; 4]) {
    let mut v = ICON_RECTS.lock().unwrap_or_else(|p| p.into_inner());
    match v.iter_mut().find(|(k, _)| *k == (hwnd, uid)) {
        Some(e) => e.1 = rect,
        None => v.push(((hwnd, uid), rect)),
    }
}

/// Shell_NotifyIconGetRect: a program asks where its icon is. Many programs
/// (everything built on the `tray-icon` crate, Electron apps, …) do this on
/// every click and ignore the click if the answer is "nowhere".
///
/// The request is NOTIFYICONIDENTIFIER with a 32-bit header:
/// { magic, message (1 = top-left, 2 = width and height), cbSize, 0, hWnd, uID, guid }
/// and the answer is the point packed as MAKELONG(x, y).
unsafe fn icon_rect_query(cds: &CopyData) -> LRESULT {
    let mut buf = [0u8; 48];
    let n = (cds.cb_data as usize).min(buf.len());
    std::ptr::copy_nonoverlapping(cds.lp_data as *const u8, buf.as_mut_ptr(), n);
    let u = |o: usize| u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
    if u(0) != 0x3475_3423 {
        return 0;
    }
    let which = u(4);
    let guid_at = |o: usize| {
        let mut g = [0u8; 16];
        g.copy_from_slice(&buf[o..o + 16]);
        g
    };
    // As seen on Windows 11: { magic, message, cbSize (32), 0, hWnd, uID, guid }.
    // The second layout (no zero field) is what some documentation shows.
    let layouts = [(handle(u(16)), u(20), guid_at(24)), (handle(u(12)), u(16), guid_at(20))];

    // Is it one of our icons? (Match by GUID when the program uses one.)
    let found = STATE.get().and_then(|s| {
        let st = s.lock().unwrap_or_else(|p| p.into_inner());
        layouts.iter().find_map(|&(hwnd, uid, guid)| {
            st.icons
                .iter()
                .find(|i| (hwnd != 0 && i.hwnd == hwnd && i.uid == uid) || (guid != [0; 16] && i.guid == Some(guid)))
                .map(|i| (i.hwnd, i.uid))
        })
    });
    let Some((hwnd, uid)) = found else {
        return 0;
    };
    let rect = ICON_RECTS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .find(|(k, _)| *k == (hwnd, uid))
        .map(|(_, r)| *r)
        .unwrap_or_else(|| {
            // Not drawn yet (e.g. behind the ^ overflow): use the mouse position.
            let mut pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
            windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
            [pt.x - 12, pt.y - 12, pt.x + 12, pt.y + 12]
        });
    let pack = |x: i32, y: i32| ((x as u16 as u32) | ((y as u16 as u32) << 16)) as i32 as LRESULT;
    match which {
        1 => pack(rect[0], rect[1]),
        2 => pack(rect[2] - rect[0], rect[3] - rect[1]), // Windows adds this to the top-left
        _ => 0,
    }
}

/// `SHAppBarMessage` as it travels: APPBARDATA with 32-bit handles and a
/// 64-bit lParam, the message, and where the answer goes.
#[repr(C, packed(4))] // (that memory isn't at a multiple of eight)
#[derive(Clone, Copy)]
struct BarData {
    size: u32,
    hwnd: u32,
    callback: u32,
    edge: u32,
    rc: [i32; 4],
    lparam: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BarMessage {
    data: BarData,
    message: u32,
    _pad: u32,
    shared: i64,
    pid: u32,
    _pad2: u32,
}

/// Programs ask where the taskbar is, to put their windows beside it.
unsafe fn bar_message(cds: &CopyData, other: isize) -> LRESULT {
    // (By name: which library they are in differs from one Windows to the next.)
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let f = |name: &[u8]| {
        ["shlwapi.dll", "shell32.dll"].iter().find_map(|d| {
            let dll = LoadLibraryW(wide(d).as_ptr());
            if dll.is_null() { None } else { GetProcAddress(dll, name.as_ptr()) }
        })
    };
    let (Some(a), Some(b), Some(c), Some(d)) = (f(b"SHAllocShared\0"), f(b"SHFreeShared\0"), f(b"SHLockShared\0"), f(b"SHUnlockShared\0")) else { return 0 };
    #[allow(non_snake_case)]
    let SHAllocShared: unsafe extern "system" fn(*const c_void, u32, u32) -> *mut c_void = std::mem::transmute(a);
    #[allow(non_snake_case)]
    let SHFreeShared: unsafe extern "system" fn(*mut c_void, u32) -> i32 = std::mem::transmute(b);
    #[allow(non_snake_case)]
    let SHLockShared: unsafe extern "system" fn(*mut c_void, u32) -> *mut c_void = std::mem::transmute(c);
    #[allow(non_snake_case)]
    let SHUnlockShared: unsafe extern "system" fn(*mut c_void) -> i32 = std::mem::transmute(d);
    let mut m = std::ptr::read_unaligned(cds.lp_data as *const BarMessage);
    let shared = m.shared as isize as *mut c_void;
    match m.message {
        // ABM_GETSTATE: always on top, doesn't hide
        4 if other == 0 => 2,
        // ABM_GETTASKBARPOS
        5 => {
            let p = SHLockShared(shared, m.pid) as *mut BarData;
            if p.is_null() {
                return 0;
            }
            let (rc, edge) = *PLACE.lock().unwrap_or_else(|p| p.into_inner());
            (*p).rc = rc;
            (*p).edge = edge;
            (*p).hwnd = super::win::find_class("Shell_TrayWnd").unwrap_or(0) as u32;
            SHUnlockShared(p as _);
            1
        }
        // ABM_QUERYPOS, ABM_SETPOS: the answer lies in memory that only its
        // receiver may open. Explorer gets a copy of its own.
        2 | 3 if other != 0 => {
            let p = SHLockShared(shared, m.pid) as *mut BarData;
            if p.is_null() {
                return 0;
            }
            let pid = pid_of(other);
            let copy = SHAllocShared(p as _, std::mem::size_of::<BarData>() as u32, pid);
            m.shared = copy as isize as i64;
            m.pid = pid;
            let out = CopyData { dw_data: 0, cb_data: std::mem::size_of::<BarMessage>() as u32, lp_data: &m as *const _ as *const c_void };
            let r = hand_on(other, 0x004A, 0, &out as *const _ as isize);
            let q = SHLockShared(copy, pid) as *const BarData;
            if !q.is_null() {
                *p = *q;
                SHUnlockShared(q as _);
            }
            SHFreeShared(copy, pid);
            SHUnlockShared(p as _);
            r
        }
        _ if other != 0 => hand_on(other, 0x004A, 0, cds as *const _ as isize),
        // ABM_NEW, REMOVE, QUERYPOS, SETPOS, ACTIVATE, WINDOWPOSCHANGED
        0..=3 | 6 | 9 => 1,
        _ => 0,
    }
}

/// To Explorer's window; not longer than it takes a program that hangs to be noticed.
unsafe fn hand_on(other: isize, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageTimeoutW;
    let mut r = 0usize;
    SendMessageTimeoutW(other as HWND, msg, wparam, lparam, 2 /* SMTO_ABORTIFHUNG */, 1500, &mut r);
    r as LRESULT
}

/// Explorer's buttons show progress as well.
unsafe fn tell_explorer(msg: u32, wparam: WPARAM, lparam: LPARAM) {
    let other = super::win::explorer_tray();
    if other != 0 {
        let band = windows_sys::Win32::UI::WindowsAndMessaging::GetPropW(other as HWND, wide("TaskbandHWND").as_ptr());
        if !band.is_null() {
            SendNotifyMessageW(band as HWND, msg, wparam, lparam);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Shell hook: keyboards whose volume / media keys send WM_APPCOMMAND
    // (instead of a key) reach the shell this way once the focused window
    // doesn't handle them. Explorer reacts to them; without it, Delfin does.
    static SHELLHOOK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let shellhook = *SHELLHOOK.get_or_init(|| RegisterWindowMessageW(wide("SHELLHOOK").as_ptr()));
    if msg == shellhook && wparam == 5 && super::win::explorer_running() {
        return 0; // Explorer answers
    }
    if msg == shellhook && wparam == 5 {
        // HSHELL_GETMINRECT: Windows is about to draw a window going down
        // to the taskbar or coming up from it, and asks where its button is.
        // lParam points at the window and a rectangle of four 16-bit numbers
        // (not a RECT) to fill in. Without an answer the window flies to a
        // corner of the screen, or far off it.
        #[repr(C)]
        struct MinRect {
            hwnd: HWND,
            rc: [i16; 4],
        }
        let info = lparam as *mut MinRect;
        if writable(info as *const c_void, std::mem::size_of::<MinRect>()) {
            let h = (*info).hwnd as isize;
            let rect = super::win::MIN_RECTS.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|(w, _)| *w == h).map(|(_, r)| *r);
            if let Some(r) = rect {
                (*info).rc = [r[0] as i16, r[1] as i16, r[2] as i16, r[3] as i16];
                return 1;
            }
        }
        return 0;
    }
    if msg == super::own::marked() {
        super::win::WINDOWS_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
        super::win::pulse();
        return 0;
    }
    if msg == shellhook && wparam != 12 {
        super::win::WINDOWS_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
        // HSHELL_REDRAW (6), HSHELL_FLASH (0x8006): the title or the icon of
        // the window in lParam changed.
        if matches!(wparam, 6 | 0x8006) {
            let mut list = super::win::REDRAWN.lock().unwrap_or_else(|p| p.into_inner());
            if !list.contains(&lparam) && list.len() < 256 {
                list.push(lparam);
            }
        }
        if wparam == 0x8006 {
            crate::slint_shell::dockmove::calls(lparam);
        }
        // A window was made (1), is gone (2), came to the front (4, 0x8004: a
        // full-screen one): the panels show it, and make way, at once.
        if wparam == 1 {
            super::explorer_catch::window_made();
        }
        if matches!(wparam, 1 | 2 | 4 | 0x8004) {
            if let Some(f) = super::win::FOREGROUND_CHANGED.get() {
                f();
            }
        }
    }
    if msg == shellhook && wparam == 12 && !super::win::explorer_running() {
        // HSHELL_APPCOMMAND: the command is in the high word of lParam.
        let cmd = ((lparam as u32 >> 16) & 0x0FFF) as u16;
        if super::win::app_command(cmd) {
            return 1;
        }
    }
    if msg == 0x004A {
        // WM_COPYDATA: 0 = app bar, 1 = notify icon, 3 = icon position query
        let cds = &*(lparam as *const CopyData);
        let other = super::win::explorer_tray();
        if cds.dw_data == 0 && !cds.lp_data.is_null() && cds.cb_data as usize == std::mem::size_of::<BarMessage>() {
            return bar_message(cds, other);
        }
        if cds.dw_data == 1 && !cds.lp_data.is_null() && cds.cb_data >= 32 {
            let ok = handle_notify(cds);
            // (To Explorer it is new or known as it pleases: our answer counts.)
            return (ok | (other != 0 && hand_on(other, msg, wparam, lparam) != 0)) as LRESULT;
        }
        if cds.dw_data == 3 && !cds.lp_data.is_null() && cds.cb_data >= 20 {
            let r = icon_rect_query(cds);
            return if r == 0 && other != 0 { hand_on(other, msg, wparam, lparam) } else { r };
        }
        return if other != 0 { hand_on(other, msg, wparam, lparam) } else { 0 };
    }
    // What programs say about their buttons.
    if (0x0400..0x0400 + 100).contains(&msg) {
        if super::taskbar::message(msg, wparam as isize, lparam) {
            tell_explorer(msg, wparam, lparam);
        }
        return 0;
    }
    match msg {
        // WM_DEVICECHANGE: something was plugged in or pulled out.
        0x0219 => {
            super::usb::CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
            return 1;
        }
        // WM_TIMER: programs must find ours first.
        0x0113 => {
            stay_on_top(hwnd);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[link(name = "user32")]
extern "system" {
    fn RegisterShellHookWindow(hwnd: HWND) -> i32;
}

/// Is this memory ours to write (a pointer handed to us in a message)?
unsafe fn writable(p: *const c_void, len: usize) -> bool {
    #[repr(C)]
    struct MemoryInfo {
        base: *mut c_void,
        allocation_base: *mut c_void,
        allocation_protect: u32,
        partition: u16,
        region_size: usize,
        state: u32,
        protect: u32,
        kind: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn VirtualQuery(address: *const c_void, info: *mut MemoryInfo, len: usize) -> usize;
    }
    if p.is_null() {
        return false;
    }
    let mut mi: MemoryInfo = std::mem::zeroed();
    if VirtualQuery(p, &mut mi, std::mem::size_of::<MemoryInfo>()) == 0 {
        return false;
    }
    // MEM_COMMIT; PAGE_READWRITE, PAGE_WRITECOPY or their EXECUTE kinds; no PAGE_GUARD.
    let end = (mi.base as usize).saturating_add(mi.region_size);
    mi.state == 0x1000 && mi.protect & (0x04 | 0x08 | 0x40 | 0x80) != 0 && mi.protect & 0x100 == 0 && (p as usize).saturating_add(len) <= end
}

/// SetTaskmanWindow is exported by user32 but missing from the SDK import
/// library, so look it up at run time. Explorer calls it at start-up.
unsafe fn set_taskman_window(hwnd: HWND) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
    if user32.is_null() {
        return;
    }
    if let Some(f) = GetProcAddress(user32, b"SetTaskmanWindow\0".as_ptr()) {
        let f: unsafe extern "system" fn(HWND) -> i32 = std::mem::transmute(f);
        f(hwnd);
    }
}

unsafe fn stay_on_top(hwnd: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SetWindowPos, HWND_TOPMOST};
    if FindWindowW(wide("Shell_TrayWnd").as_ptr(), null()) != hwnd {
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, 0x1 | 0x2 | 0x10); // NOSIZE | NOMOVE | NOACTIVATE
    }
}

/// Explorer is gone: what only its one successor may be.
pub fn take_over() {
    if let Some(h) = super::win::find_class("Shell_TrayWnd") {
        unsafe { set_taskman_window(h as HWND) };
        super::win::hide_parked_minimized();
    }
}

/// Create the hidden `Shell_TrayWnd` window on its own thread. `wake` runs
/// there after every change.
pub fn start(wake: Box<dyn Fn() + Send + Sync>) -> Shared {
    let shared: Shared = Arc::new(Mutex::new(TrayState::default()));
    let _ = STATE.set(shared.clone());
    let _ = WAKER.set(wake);

    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || unsafe {
        let class = wide("Shell_TrayWnd");
        let hinst = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0x0000_0080 | 0x0000_0008, // WS_EX_TOOLWINDOW | WS_EX_TOPMOST
            class.as_ptr(),
            null(),
            0x8000_0000, // WS_POPUP (never shown)
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetPropW, SetTimer};
        SetPropW(hwnd, wide(OURS).as_ptr(), 1 as _);
        // `ITaskbarList` sends to the window this names.
        SetPropW(hwnd, wide("TaskbandHWND").as_ptr(), hwnd as _);
        // (Some programs look for the notification area in it.)
        let inner = wide("TrayNotifyWnd");
        let notify = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: hinst, lpszClassName: inner.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&notify);
        CreateWindowExW(0, inner.as_ptr(), null(), 0x4000_0000 /* WS_CHILD */, 0, 0, 0, 0, hwnd, null_mut(), hinst, null());
        stay_on_top(hwnd);
        SetTimer(hwnd, 1, 1000, None);
        let beside = super::win::explorer_running();
        // Let sandboxed / low-integrity programs reach us.
        // Like Explorer: register as the "task manager" window. Only then does
        // Windows honour ARW_HIDE and keep minimised windows off-screen instead
        // of parking them as little title bars above the panel.
        if !beside {
            set_taskman_window(hwnd);
        }
        RegisterShellHookWindow(hwnd);
        if !beside {
            crate::shell::win::hide_parked_minimized();
        }
        let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        ChangeWindowMessageFilterEx(hwnd, 0x004A, 1, null_mut());
        ChangeWindowMessageFilterEx(hwnd, taskbar_created, 1, null_mut());
        for m in [super::taskbar::PROGRESS_VALUE, super::taskbar::PROGRESS_STATE, super::taskbar::OVERLAY] {
            ChangeWindowMessageFilterEx(hwnd, m, 1, null_mut());
        }
        let _ = tx.send(());
        // Ask programs that are already running to add their icons again.
        SendNotifyMessageW(
            0xffffusize as HWND, /* HWND_BROADCAST */
            taskbar_created,
            0,
            0,
        );

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    let _ = rx.recv_timeout(Duration::from_secs(2));
    shared
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Click {
    Left,
    Double,
    Right,
    Middle,
    Hover,
    /// The pointer left it.
    Leave,
}

fn makelong(lo: i32, hi: i32) -> u32 {
    ((hi as u32 & 0xffff) << 16) | (lo as u32 & 0xffff)
}

/// Post one callback message to the program, in the format it asked for.
/// Tell a program that its balloon was clicked, or that it went away.
pub fn balloon_done(b: &Balloon, clicked: bool) {
    if clicked {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(super::win::pid_of(b.hwnd));
        }
    }
    post(b.hwnd, b.uid, b.callback, b.version, if clicked { NIN_BALLOONUSERCLICK } else { NIN_BALLOONTIMEOUT }, (0, 0));
}

pub fn post(hwnd: isize, uid: u32, callback: u32, version: u32, m: u32, anchor: (i32, i32)) {
    if callback == 0 {
        return;
    }
    let (w, l) = if version >= 4 {
        (
            makelong(anchor.0, anchor.1) as usize,
            makelong(m as i32, uid as i32) as isize,
        )
    } else {
        (uid as usize, m as isize)
    };
    unsafe {
        PostMessageW(hwnd as HWND, callback, w, l);
    }
}

/// Send a click on a tray icon, the way Explorer does.
pub fn click(ic: &TrayIcon, kind: Click, anchor: (i32, i32)) {
    if !matches!(kind, Click::Hover | Click::Leave) {
        // Allow the program to bring its window / menu to the front.
        unsafe {
            AllowSetForegroundWindow(pid_of(ic.hwnd));
        }
    }
    let p = |m: u32| post(ic.hwnd, ic.uid, ic.callback, ic.version, m, anchor);
    match kind {
        Click::Left => {
            p(0x0201); // WM_LBUTTONDOWN
            p(0x0202); // WM_LBUTTONUP
            if ic.version >= 3 {
                p(NIN_SELECT);
            }
        }
        Click::Double => {
            p(0x0203); // WM_LBUTTONDBLCLK
            p(0x0202);
        }
        Click::Right => {
            p(0x0204); // WM_RBUTTONDOWN
            p(0x0205); // WM_RBUTTONUP
            if ic.version >= 3 {
                p(WM_CONTEXTMENU);
            }
        }
        Click::Middle => {
            p(0x0207);
            p(0x0208);
        }
        Click::Hover => {
            p(0x0200); // WM_MOUSEMOVE
            if ic.version >= 4 {
                p(NIN_POPUPOPEN);
            }
        }
        Click::Leave => {
            if ic.version >= 4 {
                p(NIN_POPUPCLOSE);
            }
        }
    }
}

//! Thin Win32 helpers used by the shell.
//!
//! Window handles are stored as `isize` so they can live in plain Rust structs.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::mpsc::Sender;

use windows_sys::Win32::Foundation::{GetLastError, BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
};
use windows_sys::Win32::System::Registry::{RegCloseKey, RegCreateKeyExW, HKEY, HKEY_CURRENT_USER};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey;
use windows_sys::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EnumWindows, FindWindowW, GetClassLongPtrW, GetForegroundWindow, GetIconInfo,
    GetMessageW, GetSystemMetrics, GetWindow, GetWindowLongPtrW, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    SendMessageTimeoutW, SetForegroundWindow, ShowWindow, SystemParametersInfoW, HICON, ICONINFO,
    MSG,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[link(name = "user32")]
extern "system" {
    // Exported by user32 but not in the SDK headers. Registers our desktop as
    // "the shell window" so a manually started explorer.exe only opens a folder
    // window instead of taking over the taskbar.
    fn SetShellWindow(hwnd: HWND) -> BOOL;
}

pub fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

// ----------------------------------------------------------------- windows

#[derive(Clone)]
pub struct TaskWindow {
    pub hwnd: isize,
    pub title: String,
    pub minimized: bool,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam as *mut Vec<isize>);
    list.push(hwnd as isize);
    1
}

/// What the dock takes for the program of such a window.
pub const OWN_TERMINAL: &str = "\\delfin-terminal.exe";

const TERMINAL: windows_sys::core::PCWSTR = windows_sys::w!("DelfinTerminal");

/// This window of ours is a terminal: the dock finds it under that pin.
pub fn mark_terminal(h: isize) {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetPropW(h as _, TERMINAL, 1 as _) };
}

pub fn is_terminal(h: isize) -> bool {
    unsafe { !windows_sys::Win32::UI::WindowsAndMessaging::GetPropW(h as _, TERMINAL).is_null() }
}

/// Every top-level window, front to back.
pub fn all_windows() -> Vec<isize> {
    let mut all: Vec<isize> = Vec::new();
    unsafe { EnumWindows(Some(enum_cb), &mut all as *mut Vec<isize> as LPARAM) };
    all
}

/// Windows that belong on a taskbar (same rules Explorer uses, roughly).
pub fn task_windows(own_pid: u32) -> Vec<TaskWindow> {
    let mut all: Vec<isize> = Vec::new();
    unsafe {
        EnumWindows(Some(enum_cb), &mut all as *mut Vec<isize> as LPARAM);
    }
    let mut out = Vec::new();
    for h in all {
        let hwnd = h as HWND;
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                continue;
            }
            let ex = GetWindowLongPtrW(hwnd, -20 /* GWL_EXSTYLE */) as u32;
            let app_window = ex & 0x0004_0000 != 0; // WS_EX_APPWINDOW
            let tool_window = ex & 0x0000_0080 != 0; // WS_EX_TOOLWINDOW
            let no_activate = ex & 0x0800_0000 != 0; // WS_EX_NOACTIVATE
            let owner = GetWindow(hwnd, 4 /* GW_OWNER */);
            if !app_window && (tool_window || no_activate || !owner.is_null()) {
                continue;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == own_pid {
                continue;
            }
            // Hidden UWP / virtual-desktop windows are "cloaked".
            let mut cloaked: u32 = 0;
            DwmGetWindowAttribute(
                hwnd,
                14, /* DWMWA_CLOAKED */
                &mut cloaked as *mut u32 as *mut c_void,
                4,
            );
            if cloaked != 0 {
                continue;
            }
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                continue;
            }
            let mut buf = vec![0u16; len as usize + 1];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            out.push(TaskWindow {
                hwnd: h,
                title,
                minimized: IsIconic(hwnd) != 0,
            });
        }
    }
    out
}

/// Windows on other workspaces (hidden meanwhile), and the one of them to go to:
/// whoever keeps the workspaces looks here.
pub static ELSEWHERE: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());
pub static WANTED: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// The windows on other workspaces, the one used last first.
pub fn windows_elsewhere() -> Vec<TaskWindow> {
    let list = ELSEWHERE.lock().unwrap_or_else(|p| p.into_inner()).clone();
    if list.is_empty() {
        return Vec::new();
    }
    let all = all_windows();
    all.into_iter()
        .filter(|h| list.contains(h))
        .map(|h| TaskWindow { hwnd: h, title: window_title(h), minimized: unsafe { IsIconic(h as HWND) } != 0 })
        .filter(|w| !w.title.is_empty())
        .collect()
}

pub fn foreground() -> isize {
    unsafe { GetForegroundWindow() as isize }
}

pub fn window_title(h: isize) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(h as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn pid_of(h: isize) -> u32 {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(h as HWND, &mut pid);
    }
    pid
}

/// Restore a minimised window, or minimise one. Windows refuses that for a
/// window of a program that runs as administrator (the shell doesn't): such a
/// window stayed down however often its button was clicked. It is asked to
/// do it itself then, as its own title bar would ask it.
unsafe fn show_state(hwnd: HWND, minimised: bool) {
    ShowWindow(hwnd, if minimised { 6 /* SW_MINIMIZE */ } else { 9 /* SW_RESTORE */ });
    if (IsIconic(hwnd) != 0) != minimised {
        // WM_SYSCOMMAND: SC_MINIMIZE, SC_RESTORE
        PostMessageW(hwnd, 0x0112, if minimised { 0xF020 } else { 0xF120 }, 0);
    }
}

/// The window a dialog or another owned window belongs to (itself, if none).
pub fn root_owner(h: isize) -> isize {
    let owner = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetAncestor(h as HWND, 3 /* GA_ROOTOWNER */) };
    if owner.is_null() { h } else { owner as isize }
}

pub fn activate(h: isize) {
    let hwnd = h as HWND;
    unsafe {
        if IsIconic(hwnd) != 0 {
            show_state(hwnd, false);
        }
        SetForegroundWindow(hwnd);
    }
}

pub fn minimize(h: isize) {
    fn now(h: isize) {
        unsafe { show_state(h as HWND, true) };
    }
    if !super::anim::minimise(h, now) && !super::anim::is_flying(h) {
        now(h);
    }
}

pub fn restore(h: isize) {
    unsafe {
        show_state(h as HWND, false);
    }
}

/// Fill the screen, or go back.
pub fn toggle_maximized(h: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsZoomed, ShowWindowAsync};
    unsafe {
        ShowWindowAsync(h as HWND, if IsZoomed(h as HWND) != 0 { 9 } else { 3 });
    }
}

pub fn close(h: isize) {
    unsafe {
        PostMessageW(h as HWND, 0x0010 /* WM_CLOSE */, 0, 0);
    }
}

/// Hide a window completely (used for minimize-to-tray).
pub fn hide(h: isize) {
    unsafe {
        ShowWindow(h as HWND, 0 /* SW_HIDE */);
    }
}

/// Above all other windows, or no longer.
pub fn set_topmost(h: isize, on: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST};
    unsafe { SetWindowPos(h as HWND, if on { HWND_TOPMOST } else { HWND_NOTOPMOST }, 0, 0, 0, 0, 0x1 | 0x2 | 0x10) }; // NOSIZE | NOMOVE | NOACTIVATE
}

/// The whole monitor for a window without a frame, or back to what it was.
pub fn toggle_full_screen(h: isize) {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, IsZoomed, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, WINDOWPLACEMENT};
    static BEFORE: std::sync::Mutex<Vec<(isize, isize, WINDOWPLACEMENT, Option<[i32; 4]>)>> = std::sync::Mutex::new(Vec::new());
    const FRAME: isize = 0x00C0_0000 | 0x0004_0000; // WS_CAPTION, WS_THICKFRAME
    let mut before = BEFORE.lock().unwrap_or_else(|p| p.into_inner());
    before.retain(|b| is_window(b.0));
    unsafe {
        let style = GetWindowLongPtrW(h as HWND, -16);
        if let Some(i) = before.iter().position(|b| b.0 == h) {
            let (_, old, place, rect) = before.remove(i);
            SetWindowLongPtrW(h as HWND, -16, style | old & FRAME);
            match rect {
                Some(r) => SetWindowPos(h as HWND, null_mut(), r[0], r[1], r[2] - r[0], r[3] - r[1], 0x4 | 0x20), // NOZORDER | FRAMECHANGED
                None => {
                    SetWindowPlacement(h as HWND, &place);
                    SetWindowPos(h as HWND, null_mut(), 0, 0, 0, 0, 0x1 | 0x2 | 0x4 | 0x20) // NOSIZE | NOMOVE too
                }
            };
            return;
        }
        if style & FRAME == 0 {
            return; // has no frame already: a game, a video
        }
        let mut place: WINDOWPLACEMENT = std::mem::zeroed();
        place.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        GetWindowPlacement(h as HWND, &mut place);
        before.push((h, style, place, if IsZoomed(h as HWND) != 0 { None } else { rect_of(h) }));
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(h as HWND, 2), &mut mi);
        let m = mi.rcMonitor;
        SetWindowLongPtrW(h as HWND, -16, style & !FRAME);
        SetWindowPos(h as HWND, null_mut(), m.left, m.top, m.right - m.left, m.bottom - m.top, 0x4 | 0x20);
    }
}

/// Bring back a window hidden with `hide`.
pub fn unhide(h: isize) {
    let hwnd = h as HWND;
    unsafe {
        ShowWindow(hwnd, 5 /* SW_SHOW */);
        ShowWindow(hwnd, 9 /* SW_RESTORE */);
        SetForegroundWindow(hwnd);
    }
}

pub fn is_window(h: isize) -> bool {
    unsafe { IsWindow(h as HWND) != 0 }
}

pub fn find_class(class: &str) -> Option<isize> {
    let w = wide(class);
    let h = unsafe { FindWindowW(w.as_ptr(), null()) };
    (!h.is_null()).then_some(h as isize)
}

pub fn find_window(title: &str) -> Option<isize> {
    let w = wide(title);
    let h = unsafe { FindWindowW(null(), w.as_ptr()) };
    (!h.is_null()).then_some(h as isize)
}

pub fn set_shell_window(h: isize) {
    unsafe {
        SetShellWindow(h as HWND);
    }
}

// ----------------------------------------------------------------- screen

/// Let a full-screen window cover the panel: drop "always on top" and go just
/// below it.
pub fn panel_below(panel: isize, fullscreen: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos;
    const FLAGS: u32 = 0x0001 | 0x0002 | 0x0010; // NOSIZE | NOMOVE | NOACTIVATE
    unsafe {
        SetWindowPos(panel as HWND, -2isize as HWND /* HWND_NOTOPMOST */, 0, 0, 0, 0, FLAGS);
        SetWindowPos(panel as HWND, fullscreen as HWND, 0, 0, 0, 0, FLAGS);
    }
}

/// Ask Windows to run this process slowly and on the efficient cores (EcoQoS),
/// or as usual again.
pub fn eco(on: bool) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    };
    let s = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
    };
    unsafe {
        SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &s as *const _ as *const _, std::mem::size_of_val(&s) as u32);
    }
}

pub fn panel_on_top(panel: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos;
    unsafe {
        SetWindowPos(panel as HWND, -1isize as HWND /* HWND_TOPMOST */, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);
    }
}

/// Without Explorer, Windows parks minimised windows as little title bars in
/// the bottom-left corner. Hide them instead, like Explorer does (this sign-in
/// only; nothing is saved).
pub fn hide_minimized_windows() {
    #[repr(C)]
    struct MinimizedMetrics {
        cb_size: u32,
        width: i32,
        horz_gap: i32,
        vert_gap: i32,
        arrange: i32,
    }
    let mut mm = MinimizedMetrics { cb_size: 20, width: 0, horz_gap: 0, vert_gap: 0, arrange: 0 };
    unsafe {
        SystemParametersInfoW(0x002B /* SPI_GETMINIMIZEDMETRICS */, 20, &mut mm as *mut MinimizedMetrics as *mut c_void, 0);
        if mm.arrange & 8 == 0 {
            mm.arrange |= 8; // ARW_HIDE
            SystemParametersInfoW(0x002C /* SPI_SETMINIMIZEDMETRICS */, 20, &mut mm as *mut MinimizedMetrics as *mut c_void, 0);
        }
    }
}

/// Move windows that were already minimised (and parked as title bars above
/// the panel) off the screen, where Explorer keeps them.
pub fn hide_parked_minimized() {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos;
    unsafe extern "system" fn cb(h: HWND, _: LPARAM) -> BOOL {
        if IsWindowVisible(h) != 0 && IsIconic(h) != 0 {
            SetWindowPos(h, null_mut(), -32000, -32000, 0, 0, 0x0001 | 0x0004 | 0x0010); // NOSIZE | NOZORDER | NOACTIVATE
        }
        1
    }
    unsafe {
        EnumWindows(Some(cb), 0);
    }
}

pub fn screen_px() -> (i32, i32) {
    unsafe {
        (
            GetSystemMetrics(0 /* SM_CXSCREEN */),
            GetSystemMetrics(1 /* SM_CYSCREEN */),
        )
    }
}


// ----------------------------------------------------------------- icons

/// Icon handle of a window (not owned, don't destroy).
pub fn window_icon(h: isize) -> isize {
    let hwnd = h as HWND;
    unsafe {
        for kind in [
            2usize, /* ICON_SMALL2 */
            0,      /* ICON_SMALL */
            1,      /* ICON_BIG */
        ] {
            let mut r: usize = 0;
            let ok = SendMessageTimeoutW(
                hwnd, 0x007F, /* WM_GETICON */
                kind, 0, 0x0002, /* SMTO_ABORTIFHUNG */
                50, &mut r,
            );
            if ok != 0 && r != 0 {
                return r as isize;
            }
        }
        let c = GetClassLongPtrW(hwnd, -34 /* GCLP_HICONSM */);
        if c != 0 {
            return c as isize;
        }
        GetClassLongPtrW(hwnd, -14 /* GCLP_HICON */) as isize
    }
}

unsafe fn bitmap_rgba(hbm: *mut c_void) -> Option<(usize, usize, Vec<u8>)> {
    let mut bm: BITMAP = std::mem::zeroed();
    if GetObjectW(
        hbm,
        std::mem::size_of::<BITMAP>() as i32,
        &mut bm as *mut BITMAP as *mut c_void,
    ) == 0
    {
        return None;
    }
    let (w, h) = (bm.bmWidth, bm.bmHeight);
    if w <= 0 || h <= 0 || w > 256 || h > 256 {
        return None;
    }
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w;
    bi.bmiHeader.biHeight = -h; // top-down
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = 0; // BI_RGB
    let mut px = vec![0u8; (w * h * 4) as usize];
    let dc = GetDC(null_mut());
    let lines = GetDIBits(
        dc,
        hbm,
        0,
        h as u32,
        px.as_mut_ptr() as *mut c_void,
        &mut bi,
        0,
    );
    ReleaseDC(null_mut(), dc);
    if lines == 0 {
        return None;
    }
    let has_alpha = px.chunks(4).any(|p| p[3] != 0);
    for p in px.chunks_mut(4) {
        p.swap(0, 2); // BGRA -> RGBA
        if !has_alpha {
            p[3] = 255;
        }
    }
    Some((w as usize, h as usize, px))
}

/// Convert an HICON to RGBA pixels.
pub fn icon_rgba(hicon: isize) -> Option<(usize, usize, Vec<u8>)> {
    if hicon == 0 {
        return None;
    }
    unsafe {
        let mut ii: ICONINFO = std::mem::zeroed();
        if GetIconInfo(hicon as HICON, &mut ii) == 0 {
            return None;
        }
        let result = if ii.hbmColor.is_null() {
            None
        } else {
            bitmap_rgba(ii.hbmColor)
        };
        if !ii.hbmColor.is_null() {
            DeleteObject(ii.hbmColor);
        }
        if !ii.hbmMask.is_null() {
            DeleteObject(ii.hbmMask);
        }
        result
    }
}

/// A program's icon for the dock-like panel: from the 256-pixel icons where
/// there is one, without empty margins, 96 pixels wide.
pub fn dock_icon_rgba(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    let raw = if path.to_string_lossy().starts_with("shell:") {
        file_icon_rgba(path, true)
    } else {
        system_icon(path, 4 /* SHIL_JUMBO */)
            // Without a large picture the list holds a small one in its corner.
            .filter(|(w, _, px)| content(px, *w).is_some_and(|c| c.2 - c.0 > 64 || c.3 - c.1 > 64))
            .or_else(|| system_icon(path, 2 /* SHIL_EXTRALARGE */))
            .or_else(|| file_icon_rgba(path, true))
    };
    let (w, h, px) = raw?;
    Some(fit_icon(w, h, px))
}

fn system_icon(path: &Path, which: i32) -> Option<(usize, usize, Vec<u8>)> {
    use windows_sys::Win32::UI::Controls::ImageList_GetIcon;
    use windows_sys::Win32::UI::Shell::SHGetImageList;
    const IID_IIMAGELIST: windows_sys::core::GUID = windows_sys::core::GUID::from_u128(0x46eb5926_582e_4017_9fdf_e8998daa0950);
    let w = wide(path.as_os_str());
    unsafe {
        let mut info: SHFILEINFOW = std::mem::zeroed();
        if SHGetFileInfoW(w.as_ptr(), 0, &mut info, std::mem::size_of::<SHFILEINFOW>() as u32, 0x4000 /* SHGFI_SYSICONINDEX */) == 0 {
            return None;
        }
        let mut list: *mut c_void = null_mut();
        if SHGetImageList(which, &IID_IIMAGELIST, &mut list) < 0 || list.is_null() {
            return None;
        }
        let icon = ImageList_GetIcon(list as isize, info.iIcon, 0x1 /* ILD_TRANSPARENT */);
        if icon.is_null() {
            return None;
        }
        let px = icon_rgba(icon as isize);
        DestroyIcon(icon);
        px
    }
}

/// Where a picture has something: left, top, right, bottom.
fn content(px: &[u8], w: usize) -> Option<(usize, usize, usize, usize)> {
    let mut b: Option<(usize, usize, usize, usize)> = None;
    for (i, p) in px.as_chunks::<4>().0.iter().enumerate() {
        if p[3] > 24 {
            let (x, y) = (i % w, i / w);
            b = Some(match b {
                None => (x, y, x + 1, y + 1),
                Some(c) => (c.0.min(x), c.1.min(y), c.2.max(x + 1), c.3.max(y + 1)),
            });
        }
    }
    b
}

/// Cut the empty margins off (keeping it square) and bring it to 96 pixels, so
/// all icons look equally large.
fn fit_icon(w: usize, h: usize, px: Vec<u8>) -> (usize, usize, Vec<u8>) {
    const SIZE: u32 = 96;
    let Some((l, t, r, b)) = content(&px, w) else { return (w, h, px) };
    let side = (r - l).max(b - t) as u32;
    // Blend with premultiplied colours, or see-through edges turn dark.
    let mut sq = image::Rgba32FImage::new(side, side);
    let (ox, oy) = ((side as usize - (r - l)) / 2, (side as usize - (b - t)) / 2);
    for y in t..b {
        for x in l..r {
            let p = &px[(y * w + x) * 4..][..4];
            let a = p[3] as f32 / 255.0;
            let c = |k: usize| p[k] as f32 / 255.0 * a;
            sq.put_pixel((x - l + ox) as u32, (y - t + oy) as u32, image::Rgba([c(0), c(1), c(2), a]));
        }
    }
    let out = image::imageops::resize(&sq, SIZE, SIZE, image::imageops::FilterType::CatmullRom);
    let mut v = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for p in out.pixels() {
        let a = p[3].clamp(0.0, 1.0);
        for k in 0..3 {
            v.push(if a > 0.0 { (p[k] / a * 255.0).round().clamp(0.0, 255.0) as u8 } else { 0 });
        }
        v.push((a * 255.0).round() as u8);
    }
    (SIZE as usize, SIZE as usize, v)
}

/// The icon Windows shows for a file (works for .lnk, .exe, documents, folders).
pub fn file_icon_rgba(path: &Path, large: bool) -> Option<(usize, usize, Vec<u8>)> {
    let w = wide(path.as_os_str());
    unsafe {
        let mut info: SHFILEINFOW = std::mem::zeroed();
        let flags: u32 = 0x100 /* SHGFI_ICON */ | (if large { 0 } else { 1 /* SHGFI_SMALLICON */ });
        // Shell locations such as `shell:AppsFolder\<app id>` (Store apps)
        // aren't files: resolve them to an item ID list first.
        let r = if path.to_string_lossy().starts_with("shell:") {
            use windows_sys::Win32::System::Com::CoTaskMemFree;
            use windows_sys::Win32::UI::Shell::SHParseDisplayName;
            let mut pidl = null_mut();
            if SHParseDisplayName(w.as_ptr(), null_mut(), &mut pidl, 0, null_mut()) < 0 || pidl.is_null() {
                return None;
            }
            let r = SHGetFileInfoW(
                pidl as *const u16,
                0,
                &mut info,
                std::mem::size_of::<SHFILEINFOW>() as u32,
                flags | 0x8, /* SHGFI_PIDL */
            );
            CoTaskMemFree(pidl as *const c_void);
            r
        } else {
            SHGetFileInfoW(
                w.as_ptr(),
                0,
                &mut info,
                std::mem::size_of::<SHFILEINFOW>() as u32,
                flags,
            )
        };
        if r == 0 || info.hIcon.is_null() {
            return None;
        }
        let px = icon_rgba(info.hIcon as isize);
        DestroyIcon(info.hIcon);
        px
    }
}

// ----------------------------------------------------------------- process

/// One copy of the shell per session.
/// True when this is the only running shell. The mutex must be *owned*, not
/// just exist: a shell that was killed (or is still going away) can leave
/// the name behind for a moment, and two shells starting at once (ours and
/// the one Windows restarts) must not both give up. So wait up to 4 s to own
/// it; a live shell keeps it, a dead one's is abandoned and passes to us.
pub fn single_instance(name: &str) -> bool {
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let w = wide(name);
    unsafe {
        let h = CreateMutexW(null(), 1, w.as_ptr());
        if h.is_null() {
            return false;
        }
        if GetLastError() != 183 /* ERROR_ALREADY_EXISTS */ {
            return true; // created it, so it is ours
        }
        // WAIT_OBJECT_0 or WAIT_ABANDONED: now ours. Timeout: a shell runs.
        let r = WaitForSingleObject(h, 4000);
        r == 0 || r == 0x80
    }
}

/// True only the first time the shell starts after sign-in. Uses a volatile
/// registry key, which Windows deletes automatically at sign-out.
pub fn first_shell_start_this_session() -> bool {
    let sub = wide(r"Software\Delfin\Session");
    let mut hk: HKEY = null_mut();
    let mut disposition: u32 = 0;
    unsafe {
        let r = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub.as_ptr(),
            0,
            null(),
            1,       /* REG_OPTION_VOLATILE */
            0x20019, /* KEY_READ */
            null(),
            &mut hk,
            &mut disposition,
        );
        if r != 0 {
            return false;
        }
        RegCloseKey(hk);
    }
    disposition == 1 /* REG_CREATED_NEW_KEY */
}

/// Start another Delfin window (file manager), optionally in a folder.
/// Show a file in its folder.
pub fn reveal(file: &Path) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).arg(format!("/select,{}", file.display())).spawn();
    }
}

pub fn spawn_self(arg: Option<&Path>) {
    if let Ok(exe) = std::env::current_exe() {
        let mut c = Command::new(exe);
        if let Some(a) = arg {
            c.arg(a);
        }
        let _ = c.spawn();
    }
}

/// Open a file, folder, shortcut, URL or `ms-settings:` page like a double-click.
/// Runs on its own thread: ShellExecute can take a moment (or wait on a slow
/// handler), and the panel must never freeze while it does. Unlike the `open`
/// crate it never starts PowerShell or falls back to explorer.exe.
pub fn shell_open(target: impl AsRef<std::ffi::OsStr>) {
    let t = target.as_ref().to_string_lossy().to_string();
    // Settings: Delfin's own window for every page it has.
    if t.starts_with("ms-settings:") && crate::settings::page_for(&t).is_some() {
        if let Ok(me) = std::env::current_exe() {
            let _ = Command::new(me).args(["--settings", &t]).spawn();
            return;
        }
    }
    if t.starts_with("ms-settings:") && !explorer_running() && !super::takeover::store_apps() {
        if let Some((exe, args)) = classic_settings(&t) {
            let _ = Command::new(exe).args(args).spawn();
            return;
        }
    }
    let w = wide(target.as_ref());
    std::thread::spawn(move || unsafe {
        use windows_sys::Win32::System::Com::CoInitializeEx;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        // Apartment-threaded, no OLE1 DDE: what ShellExecute expects.
        CoInitializeEx(null(), 0x2 | 0x4);
        // Store / MSIX apps (Claude, Paint, …): "shell:AppsFolder\…" needs
        // Explorer ("Class not registered" without it), so start them the way
        // Windows does underneath.
        if let Some(aumid) = packaged_app_id(&t) {
            if activate_packaged(&aumid) {
                return;
            }
        }
        let verb = wide("open");
        ShellExecuteW(null_mut(), verb.as_ptr(), w.as_ptr(), null(), null(), 1 /* SW_SHOWNORMAL */);
    });
}

/// Is Windows Explorer running as a shell (owning the taskbar)?
pub fn explorer_running() -> bool {
    explorer_tray() != 0
}

/// The taskbar's window that isn't Delfin's (see `tray`; there can be both). 0: none.
pub fn explorer_tray() -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetPropW};
    // (For tests where Explorer can't be closed.)
    #[cfg(debug_assertions)]
    if std::env::var_os("DELFIN_ALONE").is_some() {
        return 0;
    }
    let (class, ours) = (wide("Shell_TrayWnd"), wide(super::tray::OURS));
    let mut h = null_mut();
    for _ in 0..16 {
        h = unsafe { FindWindowExW(null_mut(), h, class.as_ptr(), null()) };
        if h.is_null() {
            break;
        }
        if unsafe { GetPropW(h, ours.as_ptr()) }.is_null() && !of_store_apps(h as isize) {
            return h as isize;
        }
    }
    0
}

/// The program that stands in for Explorer with the Store apps (`takeover`)
/// is no Explorer, should it have such a window too. (Asked often: once a window.)
fn of_store_apps(h: isize) -> bool {
    static LAST: std::sync::Mutex<(isize, u32, bool)> = std::sync::Mutex::new((0, 0, false));
    let pid = pid_of(h);
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if (last.0, last.1) != (h, pid) {
        let is = window_exe(h).and_then(|p| Some(p.file_name()?.eq_ignore_ascii_case("ShellAppRuntime.exe"))).unwrap_or(false);
        *last = (h, pid, is);
    }
    last.2
}

/// Windows' Settings app can't start without Explorer. Pages Delfin's own
/// Settings window doesn't have may still have a classic counterpart.
pub fn classic_settings(uri: &str) -> Option<(String, Vec<String>)> {
    let page = uri.trim_start_matches("ms-settings:").to_lowercase();
    let cpl = |name: &str| Some(("rundll32.exe".to_string(), vec!["shell32.dll,Control_RunDLL".to_string(), name.to_string()]));
    match page.as_str() {
        p if p.starts_with("sound") => cpl("mmsys.cpl"),
        "apps-volume" => Some(("sndvol.exe".to_string(), Vec::new())),
        p if p.starts_with("network") => cpl("ncpa.cpl"),
        p if p.starts_with("dateandtime") => cpl("timedate.cpl"),
        p if p.starts_with("bluetooth") => cpl("bthprops.cpl"),
        p if p.starts_with("powersleep") || p.starts_with("batterysaver") => cpl("powercfg.cpl"),
        p if p.starts_with("mousetouchpad") => cpl("main.cpl"),
        p if p.starts_with("regionformatting") || p.starts_with("regionlanguage") => cpl("intl.cpl"),
        p if p.starts_with("appsfeatures") => cpl("appwiz.cpl"),
        _ => None,
    }
}

/// Run a command line the way the Run dialog does (`start "" <cmd>`).
pub fn run_cmdline(cmd: &str) -> std::io::Result<()> {
    Command::new("cmd.exe")
        .raw_arg(format!("/C start \"\" {cmd}"))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
}

/// Run a command with no console window (for `shutdown`, `rundll32`, …).
pub fn run_hidden(cmd: &str) {
    let _ = Command::new("cmd.exe")
        .raw_arg(format!("/C {cmd}"))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

// ----------------------------------------------------------------- hotkeys

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hotkey {
    FileManager,
    Launcher,
    ShowDesktop,
    /// Alt+Tab and the keys used while the window switcher is open.
    Switch(SwitchKey),
    /// Ctrl+Shift+Esc.
    TaskManager,
    /// Win+Pause: this PC's specification.
    SystemInfo,
    /// Win+arrows: snap the window in front.
    Snap(super::snap::Dir),
    /// Win+I
    Settings,
    /// Win+A
    QuickSettings,
    /// Win+N
    Notifications,
    /// Win+X
    PowerMenu,
    /// Win+1 … Win+9 (0-based)
    Pin(usize),
    /// Win+V: what was copied.
    Clipboard,
    /// Win+. and Win+;
    Emoji,
    /// Win+Shift+S; with `true` the whole screen (Win+Print Screen).
    Screenshot(bool),
    /// Win+P: which screens show the picture.
    Screens,
    /// Win+Tab: all windows, until one is chosen.
    Overview,
    /// Win+M
    MinimizeAll,
    /// Win+Shift+M
    RestoreAll,
    /// Win+Home: all but the window in front.
    MinimizeOthers,
    /// Win+Shift+Left / Right
    ToMonitor(super::snap::Dir),
    /// Win+Space
    NextLayout,
    /// Win++ (the magnifier) and Win+Ctrl+O (the keyboard on the screen).
    Run(&'static str),
    /// The next workspace (or the one before), with the window in front.
    Workspace(bool, bool),
    /// What COSMIC does with the key.
    Cosmic(crate::slint_shell::CosmicKey),
    /// Win+Q: closes the window.
    LauncherOrClose,
    /// Win+R: resizes the window.
    LauncherOrResize,
    /// To the front with it: it is being moved with the mouse.
    Raise(isize),
    /// The menu of a window: of the one in front (0), or of the one under the pointer.
    WindowMenu(isize),
    /// The screen larger or smaller.
    Zoom(i32),
    EmojiOrZoom,
    /// The Windows key was let go.
    WinUp,
    /// Win+Tab: the switcher.
    OverviewOrSwitch,
    /// Win+S: stacks windows.
    LauncherOrStack,
    /// Keyboard media keys: next, previous, play / pause, stop.
    Media(MediaKey),
    /// Keyboard volume keys (also volume knobs and sliders): +1 up, -1 down, 0 mute.
    Volume(i8),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SwitchKey {
    Next,
    Prev,
    Up,
    Down,
    Confirm,
    Cancel,
    /// Alt+` and Alt+Shift+`: the windows of the program in front.
    NextSame,
    PrevSame,
    /// Win+Tab and Win+Shift+Tab.
    NextByWin,
    PrevByWin,
}

/// The window switcher is on screen: the keyboard hook then also takes the
/// arrows, Enter and Esc (the switcher never takes the keyboard focus).
pub static SWITCHER_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static MEDIA_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A Windows key is held down, and no other key was pressed since.
static WIN_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WIN_ALONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The Windows key was used for something: letting go of it opens nothing.
pub fn win_key_used() {
    WIN_ALONE.store(false, std::sync::atomic::Ordering::Relaxed);
}

pub fn win_key_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { GetAsyncKeyState(0x5B) < 0 || GetAsyncKeyState(0x5C) < 0 }
}

/// To the thread of the hooks: the mouse needn't be watched any more.
pub const UNHOOK_MOUSE: u32 = 0x8000 + 77;
/// The switcher was opened with Win+Tab: letting go of the Windows key chooses.
pub static SWITCHER_BY_WIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// An Alt key is held down, as the keyboard hook saw it.
pub static ALT_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Explorer is running: it handles the media and volume keys itself.
pub static EXPLORER_PRESENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MediaKey {
    Next,
    Prev,
    PlayPause,
    Stop,
}

/// From the keyboard hook. Only queues the key: the hook must answer within
/// ~1 s or Windows silently removes it, so it never waits for the UI thread.
pub(super) fn hook_send(h: Hotkey) {
    if let Some(tx) = HOOK_OUT.get() {
        if let Ok(t) = tx.try_lock() {
            let _ = t.send(h);
        }
    }
}
static HOOK_OUT: std::sync::OnceLock<std::sync::Mutex<Sender<Hotkey>>> = std::sync::OnceLock::new();

/// Low-level keyboard hook: Alt+Tab opens Delfin's switcher instead of the
/// Windows one, then Tab / arrows move, Enter switches, Esc cancels.
unsafe extern "system" fn switch_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallNextHookEx, KBDLLHOOKSTRUCT};
    if code == 0 {
        let k = &*(lp as *const KBDLLHOOKSTRUCT);
        let msg = wp as u32;
        let down = msg == 0x0100 || msg == 0x0104; // WM_KEYDOWN, WM_SYSKEYDOWN
        let up = msg == 0x0101 || msg == 0x0105;
        // LLKHF_ALTDOWN, or Alt held as the system sees it (the flag is not
        // always set on the first Tab after Alt went down).
        let alt = k.flags & 0x20 != 0 || GetAsyncKeyState(0x12) < 0;
        let open = SWITCHER_OPEN.load(Ordering::Relaxed);
        let shift = GetAsyncKeyState(0x10) < 0;
        if matches!(k.vkCode, 0x12 | 0xA4 | 0xA5) && (down || up) {
            ALT_HELD.store(down, Ordering::Relaxed);
        }
        if matches!(k.vkCode, 0x5B | 0x5C) && (down || up) {
            super::winmouse::key(down);
            if up {
                hook_send(if open && SWITCHER_BY_WIN.load(Ordering::Relaxed) { Hotkey::Switch(SwitchKey::Confirm) } else { Hotkey::WinUp });
            }
        }
        // The Windows key pressed and let go on its own opens the launcher,
        // as it opens Start in Windows (without Explorer nothing else would).
        // Another key in between makes it a shortcut, which stays as it is.
        if !EXPLORER_PRESENT.load(Ordering::Relaxed) {
            if matches!(k.vkCode, 0x5B | 0x5C) {
                if down {
                    if !WIN_DOWN.swap(true, Ordering::Relaxed) {
                        WIN_ALONE.store(true, Ordering::Relaxed);
                    }
                } else if up {
                    WIN_DOWN.store(false, Ordering::Relaxed);
                    if WIN_ALONE.swap(false, Ordering::Relaxed) {
                        if let Some(h) = super::keymap::alone() {
                            hook_send(h);
                        }
                    }
                }
            } else if down && k.vkCode != 0xE8 {
                // (0xE8 is the key we send ourselves to keep Alt from opening menus.)
                WIN_ALONE.store(false, Ordering::Relaxed);
            }
        }
        // The user's own shortcuts.
        if !open && (down || up) {
            match super::keymap::take(k.vkCode, down, k.flags & 0x10 == 0) {
                super::keymap::Fate::Usual => {}
                super::keymap::Fate::Taken => return 1,
                super::keymap::Fate::Theirs => return CallNextHookEx(null_mut(), code, wp, lp),
            }
        }
        // Letting go of Alt switches to the highlighted window, like Windows.
        // The key itself must pass through, or Windows would think Alt is
        // still held down.
        if open && up && matches!(k.vkCode, 0x12 | 0xA4 | 0xA5)  {
            hook_send(Hotkey::Switch(SwitchKey::Confirm));
            return CallNextHookEx(null_mut(), code, wp, lp);
        }
        // Media and volume keys. Without Explorer nobody else reacts to them.
        if !EXPLORER_PRESENT.load(Ordering::Relaxed) {
            let action = match k.vkCode {
                0xB0 => Some(Hotkey::Media(MediaKey::Next)),
                0xB1 => Some(Hotkey::Media(MediaKey::Prev)),
                0xB2 => Some(Hotkey::Media(MediaKey::Stop)),
                0xB3 => Some(Hotkey::Media(MediaKey::PlayPause)),
                0xAF => Some(Hotkey::Volume(1)),
                0xAE => Some(Hotkey::Volume(-1)),
                0xAD => Some(Hotkey::Volume(0)),
                _ => None,
            };
            if let Some(a) = action {
                // Volume repeats while held; media keys only on the first press.
                let media = matches!(a, Hotkey::Media(_));
                let repeat = k.flags & 0x80 == 0 && MEDIA_DOWN.swap(down, Ordering::Relaxed) && down;
                if down && !(media && repeat) {
                    hook_send(a);
                }
                if !down {
                    MEDIA_DOWN.store(false, Ordering::Relaxed);
                }
                return 1;
            }
        }
        // Ctrl+Shift+Esc: Delfin's task manager.
        if down && !open && k.vkCode == 0x1B && GetAsyncKeyState(0x11) < 0 && shift {
            hook_send(Hotkey::TaskManager);
            return 1;
        }
        // Alt+Space: COSMIC's menu of the window instead of Windows'.
        if alt && !open && k.vkCode == 0x20 && GetAsyncKeyState(0x11) >= 0 {
            if down {
                mask_alt_menu();
                hook_send(Hotkey::WindowMenu(0));
            }
            return 1;
        }
        // Print Screen alone: COSMIC's screenshots. (With Alt or Ctrl it stays Windows'.)
        if !alt && !shift && k.vkCode == 0x2C && GetAsyncKeyState(0x11) >= 0 && !win_key_down() {
            static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !HELD.swap(down, Ordering::Relaxed) && down {
                hook_send(Hotkey::Screenshot(false));
            }
            return 1;
        }
        let key = match k.vkCode {
            0xC0 if alt || open => Some(if shift { SwitchKey::PrevSame } else { SwitchKey::NextSame }),
            0x09 if alt || open => Some(if shift { SwitchKey::Prev } else { SwitchKey::Next }),
            0x25 if open => Some(SwitchKey::Prev),  // Left
            0x27 if open => Some(SwitchKey::Next),  // Right
            0x26 if open => Some(SwitchKey::Up),
            0x28 if open => Some(SwitchKey::Down),
            0x0D if open => Some(SwitchKey::Confirm), // Enter
            0x1B if open => Some(SwitchKey::Cancel),  // Esc
            _ => None,
        };
        if let Some(key) = key {
            if down {
                hook_send(Hotkey::Switch(key));
            }
            if down || up {
                return 1; // swallow: Windows' own switcher never sees it
            }
        }
    }
    CallNextHookEx(null_mut(), code, wp, lp)
}

const CTRL: u32 = 0x2;
const SHIFT: u32 = 0x4;
const ALT: u32 = 0x1;

/// Shortcuts of the Windows key that only Explorer would answer otherwise:
/// taken while it isn't running, given back when it is.
/// (id, modifiers besides the Windows key, key, what it does)
const WIN_KEYS: &[(i32, u32, u32, Hotkey)] = &[
    (40, 0, b'V' as u32, Hotkey::Clipboard),
    (41, 0, 0xBE /* . */, Hotkey::EmojiOrZoom),
    (42, 0, 0xBA /* ; */, Hotkey::Emoji),
    (43, SHIFT, b'S' as u32, Hotkey::Screenshot(false)),
    (44, 0, 0x2C /* Print Screen */, Hotkey::Screenshot(true)),
    (45, 0, b'P' as u32, Hotkey::Screens),
    (46, 0, 0x09 /* Tab */, Hotkey::OverviewOrSwitch),
    (47, 0, b'M' as u32, Hotkey::MinimizeAll),
    (48, SHIFT, b'M' as u32, Hotkey::RestoreAll),
    (49, 0, 0x24 /* Home */, Hotkey::MinimizeOthers),
    (50, 0, b'S' as u32, Hotkey::LauncherOrStack),
    (51, 0, b'Q' as u32, Hotkey::LauncherOrClose),
    (52, SHIFT, 0x25, Hotkey::ToMonitor(super::snap::Dir::Left)),
    (53, SHIFT, 0x27, Hotkey::ToMonitor(super::snap::Dir::Right)),
    (54, 0, 0x20 /* Space */, Hotkey::NextLayout),
    (55, 0, 0xBB /* + */, Hotkey::Run("magnify.exe")),
    (56, 0, 0x6B /* + of the number pad */, Hotkey::Run("magnify.exe")),
    (57, CTRL, b'O' as u32, Hotkey::Run("osk.exe")),
];

/// The shortcuts of COSMIC that aren't Windows' too (those are given another
/// meaning in `slint_shell::keys`). Win+L stays with Windows: it always locks.
const COSMIC_KEYS: &[(i32, u32, u32, Hotkey)] = {
    use crate::shell::tiling::Dir;
    use crate::slint_shell::CosmicKey as K;
    use Hotkey::Cosmic as C;
    &[
        (70, 0, b'H' as u32, C(K::Focus(Dir::Left))),
        (71, 0, b'J' as u32, C(K::Focus(Dir::Down))),
        (72, 0, b'K' as u32, C(K::Focus(Dir::Up))),
        (73, SHIFT, b'H' as u32, C(K::Move(Dir::Left))),
        (74, SHIFT, b'J' as u32, C(K::Move(Dir::Down))),
        (75, SHIFT, b'K' as u32, C(K::Move(Dir::Up))),
        (76, SHIFT, b'L' as u32, C(K::Move(Dir::Right))),
        (77, SHIFT, 0x26 /* Up */, C(K::Move(Dir::Up))),
        (78, SHIFT, 0x28 /* Down */, C(K::Move(Dir::Down))),
        (79, 0, b'Y' as u32, C(K::Tiling)),
        (80, 0, b'G' as u32, C(K::Float)),
        (81, 0, b'O' as u32, C(K::Turn)),
        (82, 0, b'W' as u32, Hotkey::Overview),
        (83, 0, b'T' as u32, C(K::Terminal)),
        (84, 0, b'B' as u32, C(K::Browser)),
        (85, 0, b'F' as u32, Hotkey::FileManager),
        (86, 0, 0xBF /* / */, Hotkey::Launcher),
        (87, SHIFT, b'1' as u32, C(K::TakeTo(0))),
        (88, SHIFT, b'2' as u32, C(K::TakeTo(1))),
        (89, SHIFT, b'3' as u32, C(K::TakeTo(2))),
        (90, SHIFT, b'4' as u32, C(K::TakeTo(3))),
        (91, SHIFT, b'5' as u32, C(K::TakeTo(4))),
        (92, SHIFT, b'6' as u32, C(K::TakeTo(5))),
        (93, SHIFT, b'7' as u32, C(K::TakeTo(6))),
        (94, SHIFT, b'8' as u32, C(K::TakeTo(7))),
        (95, SHIFT, b'9' as u32, C(K::TakeTo(8))),
        (96, 0, b'0' as u32, C(K::LastDesk)),
        (97, SHIFT, b'0' as u32, C(K::TakeToLast)),
        (98, 0, 0x7A /* F11 */, C(K::FullScreen)),
        (99, SHIFT, b'R' as u32, C(K::Resize(false))),
        (100, 0, 0x1B /* Esc */, C(K::Lock)),
        (101, SHIFT, 0x1B, C(K::LogOut)),
        (102, ALT, 0x25, C(K::ToScreen(Dir::Left))),
        (103, ALT, 0x27, C(K::ToScreen(Dir::Right))),
        (104, ALT, 0x26, C(K::ToScreen(Dir::Left))),
        (105, ALT, 0x28, C(K::ToScreen(Dir::Right))),
        (106, ALT | SHIFT, 0x25, C(K::TakeToScreen(Dir::Left))),
        (107, ALT | SHIFT, 0x27, C(K::TakeToScreen(Dir::Right))),
        (108, ALT | SHIFT, 0x26, C(K::TakeToScreen(Dir::Left))),
        (109, ALT | SHIFT, 0x28, C(K::TakeToScreen(Dir::Right))),
        (110, SHIFT, 0x09, Hotkey::Switch(SwitchKey::PrevByWin)),
        (111, 0, 0xBD /* - */, Hotkey::Zoom(-1)),
        (112, 0, 0x6D /* - of the number pad */, Hotkey::Zoom(-1)),
        (113, 0, 0xBC /* , */, Hotkey::Zoom(-1)),
        (114, ALT, b'S' as u32, Hotkey::Run("narrator.exe")),
        (115, ALT, b'H' as u32, C(K::ToScreen(Dir::Left))),
        (116, ALT, b'L' as u32, C(K::ToScreen(Dir::Right))),
        (117, ALT, b'K' as u32, C(K::ToScreen(Dir::Left))),
        (118, ALT, b'J' as u32, C(K::ToScreen(Dir::Right))),
        (119, ALT | SHIFT, b'H' as u32, C(K::TakeToScreen(Dir::Left))),
        (120, ALT | SHIFT, b'L' as u32, C(K::TakeToScreen(Dir::Right))),
        (121, ALT | SHIFT, b'K' as u32, C(K::TakeToScreen(Dir::Left))),
        (122, ALT | SHIFT, b'J' as u32, C(K::TakeToScreen(Dir::Right))),
    ]
};

/// Take or give back the keys above. Says once which ones another program has.
unsafe fn win_keys(taken: &mut Vec<i32>, said: &mut bool) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;
    let active = !explorer_running();
    let mut missing = Vec::new();
    for &(id, m, vk, _) in WIN_KEYS.iter().chain(COSMIC_KEYS) {
        let have = taken.contains(&id);
        if active && !have {
            if RegisterHotKey(null_mut(), id, 0x8 | 0x4000 | m, vk) != 0 {
                taken.push(id);
            } else {
                missing.push(id);
            }
        } else if !active && have {
            UnregisterHotKey(null_mut(), id);
            taken.retain(|t| *t != id);
        }
    }
    if active && !*said {
        *said = true;
        super::shell_log(&format!("Windows key shortcuts: {} taken, not free: {missing:?}", taken.len()));
    }
}

/// Global shortcuts. They are free once explorer.exe isn't running.
pub fn spawn_hotkeys(tx: Sender<Hotkey>) {
    std::thread::spawn(move || unsafe {
        const MOD_ALT: u32 = 0x1;
        const MOD_WIN: u32 = 0x8;
        const NOREPEAT: u32 = 0x4000;
        let keys: [(i32, u32, u32); 13] = [
            (1, MOD_WIN | NOREPEAT, b'E' as u32), // Win+E  → file manager
            (2, MOD_ALT | NOREPEAT, 0x70),        // Alt+F1 → launcher (as on Linux)
            (3, MOD_WIN | NOREPEAT, b'D' as u32), // Win+D  → show desktop
            (4, MOD_WIN | NOREPEAT, b'R' as u32), // Win+R  → launcher (run)
            (5, MOD_WIN | NOREPEAT, 0x13),        // Win+Pause → system specification
            (6, MOD_WIN, 0x25),                   // Win+Left  → snap
            (7, MOD_WIN, 0x27),                   // Win+Right → snap
            (8, MOD_WIN, 0x26),                   // Win+Up    → snap / maximize
            (9, MOD_WIN, 0x28),                   // Win+Down  → snap / restore / minimize
            (10, MOD_WIN | NOREPEAT, b'I' as u32), // Win+I → Settings
            (11, MOD_WIN | NOREPEAT, b'A' as u32), // Win+A → quick settings
            (12, MOD_WIN | NOREPEAT, b'N' as u32), // Win+N → notifications
            (13, MOD_WIN | NOREPEAT, b'X' as u32), // Win+X → system menu
        ];
        for (id, m, vk) in keys {
            RegisterHotKey(null_mut(), id, m, vk);
        }
        // Volume and media keys as system hotkeys too: when the keyboard hook
        // misses one (an elevated window in front, or Windows dropped the hook
        // for a moment) it must still change the master volume, not reach the
        // app in front (players turn their own volume down then). Volume keys
        // repeat while held.
        for (id, vk, repeat) in [(30, 0xAFu32, true), (31, 0xAE, true), (32, 0xAD, false), (33, 0xB0, false), (34, 0xB1, false), (35, 0xB2, false), (36, 0xB3, false)] {
            RegisterHotKey(null_mut(), id, if repeat { 0 } else { NOREPEAT }, vk);
        }
        // Win+1 … Win+9: the pinned apps, in order.
        for k in 0..9u32 {
            RegisterHotKey(null_mut(), 14 + k as i32, MOD_WIN | NOREPEAT, b'1' as u32 + k);
        }
        let (mut taken, mut said) = (Vec::new(), false);
        win_keys(&mut taken, &mut said);
        // Keys from the hook go through a forwarding thread, which wakes the UI.
        let (fwd_tx, fwd_rx) = std::sync::mpsc::channel::<Hotkey>();
        let _ = HOOK_OUT.set(std::sync::Mutex::new(fwd_tx));
        {
            let tx = tx.clone();
            std::thread::spawn(move || {
                while let Ok(k) = fwd_rx.recv() {
                    let _ = tx.send(k);
                }
            });
        }
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{SetTimer, SetWindowsHookExW, UnhookWindowsHookEx};
        let install = || SetWindowsHookExW(13 /* WH_KEYBOARD_LL */, Some(switch_hook), GetModuleHandleW(null()), 0);
        // Every key pressed anywhere waits for this thread to answer: it goes
        // ahead of everything else, so a busy processor doesn't delay typing.
        windows_sys::Win32::System::Threading::SetThreadPriority(windows_sys::Win32::System::Threading::GetCurrentThread(), 15 /* THREAD_PRIORITY_TIME_CRITICAL */);
        let mut hook = install();
        // Windows removes a low-level hook without telling anyone if it was ever
        // too slow; put it back every 5 s to be safe.
        SetTimer(null_mut(), 0, 5_000, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == UNHOOK_MOUSE {
                super::winmouse::key(false);
                continue;
            }
            if msg.message == 0x0113 {
                // WM_TIMER
                if !hook.is_null() {
                    UnhookWindowsHookEx(hook);
                }
                hook = install();
                win_keys(&mut taken, &mut said);
                continue;
            }
            if msg.message == 0x0312 {
                let k = match msg.wParam {
                    1 => Hotkey::FileManager,
                    2 => Hotkey::Launcher,
                    4 => Hotkey::LauncherOrResize,
                    3 => Hotkey::ShowDesktop,
                    5 => Hotkey::SystemInfo,
                    6 => Hotkey::Snap(super::snap::Dir::Left),
                    7 => Hotkey::Snap(super::snap::Dir::Right),
                    8 => Hotkey::Snap(super::snap::Dir::Up),
                    9 => Hotkey::Snap(super::snap::Dir::Down),
                    10 => Hotkey::Settings,
                    11 => Hotkey::QuickSettings,
                    12 => Hotkey::Notifications,
                    13 => Hotkey::PowerMenu,
                    n @ 14..=22 => Hotkey::Pin(n - 14),
                    30 => Hotkey::Volume(1),
                    31 => Hotkey::Volume(-1),
                    32 => Hotkey::Volume(0),
                    33 => Hotkey::Media(MediaKey::Next),
                    34 => Hotkey::Media(MediaKey::Prev),
                    35 => Hotkey::Media(MediaKey::Stop),
                    36 => Hotkey::Media(MediaKey::PlayPause),
                    n => match WIN_KEYS.iter().chain(COSMIC_KEYS).find(|k| k.0 as usize == n) {
                        Some(k) => k.3,
                        None => continue,
                    },
                };
                let _ = tx.send(k);
            }
        }
    });
}

// ----------------------------------------------------------------- window events

/// A window came, went, came to the front or changed its title since the panel
/// last listed them. Windows tells the shell (`tray` has the window that hears it).
pub static WINDOWS_DIRTY: Signal = Signal::new(true);

/// What the shell does when something happened (set once).
pub static PULSE: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Something happened: the shell looks at once, not at its next round.
pub fn pulse() {
    if let Some(f) = PULSE.get() {
        f();
    }
}

/// A flag that wakes the shell when it is raised.
pub struct Signal(std::sync::atomic::AtomicBool);

impl Signal {
    pub const fn new(on: bool) -> Self {
        Signal(std::sync::atomic::AtomicBool::new(on))
    }

    pub fn store(&self, on: bool, order: std::sync::atomic::Ordering) {
        self.0.store(on, order);
        if on {
            pulse();
        }
    }

    pub fn swap(&self, on: bool, order: std::sync::atomic::Ordering) -> bool {
        self.0.swap(on, order)
    }
}

/// Windows that changed their title or icon, or flash, since the panel last
/// looked (Windows tells the shell): only these are asked for their icon again.
pub static REDRAWN: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

/// Where the button of each window is on the panels (screen pixels: left,
/// top, right, bottom). Windows asks for it when a window is minimised or
/// restored (`tray` has the window that hears it), to draw the window
/// shrinking into its button or growing out of it.
pub static MIN_RECTS: std::sync::Mutex<Vec<(isize, [i32; 4])>> = std::sync::Mutex::new(Vec::new());

/// Run when Windows tells the shell that another window came to the front
/// (the panels set it; called on the thread of `tray`'s window).
pub static FOREGROUND_CHANGED: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Windows tells when a window starts and stops being dragged or resized:
/// snapping to the edges of the screen (see `snap`).
pub fn spawn_window_events() {
    std::thread::Builder::new()
        .name("delfin-winevents".into())
        .spawn(|| unsafe {
            use windows_sys::Win32::UI::Accessibility::SetWinEventHook;
            const OUTOFCONTEXT: u32 = 0;
            const SKIPOWNPROCESS: u32 = 2;
            // EVENT_SYSTEM_MOVESIZESTART / END
            SetWinEventHook(0x000A, 0x000B, null_mut(), Some(win_event), 0, 0, OUTOFCONTEXT | SKIPOWNPROCESS);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                // Dispatched: the snapping timer and preview window live on this thread.
                windows_sys::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg);
                windows_sys::Win32::UI::WindowsAndMessaging::DispatchMessageW(&msg);
            }
        })
        .ok();
}

unsafe extern "system" fn win_event(
    _hook: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object == 0 {
        super::snap::move_size(event, hwnd);
    }
}

// ----------------------------------------------------------------- window switcher

/// While Alt is held, tap an unused key (0xE8): then releasing Alt doesn't
/// open the menu bar of whatever window has the focus.
pub fn mask_alt_menu() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{keybd_event, GetAsyncKeyState, KEYEVENTF_KEYUP};
    unsafe {
        if GetAsyncKeyState(0x12) < 0 {
            keybd_event(0xE8, 0, 0, 0);
            keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
        }
    }
}

/// Bring a window to the front from the Alt+Tab switcher.
pub fn switch_to(h: isize) {
    // A minimised one flies out of the dock first.
    if unsafe { IsIconic(h as HWND) } != 0 && !ELSEWHERE.lock().unwrap_or_else(|p| p.into_inner()).contains(&h) && (super::anim::bring_back(h, switch_now) || super::anim::is_flying(h)) {
        return;
    }
    switch_now(h);
}

fn switch_now(h: isize) {
    if ELSEWHERE.lock().unwrap_or_else(|p| p.into_inner()).contains(&h) {
        WANTED.store(h, std::sync::atomic::Ordering::Relaxed);
        return;
    }
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SwitchToThisWindow};
    let hwnd = h as HWND;
    unsafe {
        mask_alt_menu();
        if IsIconic(hwnd) != 0 {
            show_state(hwnd, false);
        }
        SetForegroundWindow(hwnd);
        if GetForegroundWindow() != hwnd {
            SwitchToThisWindow(hwnd, 1);
        }
        if GetForegroundWindow() != hwnd {
            // Windows refuses when we weren't the last to get input (a key
            // caught by the hook doesn't count). Sharing the input queue of
            // the thread in front for a moment lifts that.
            use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
            use windows_sys::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GetWindowThreadProcessId};
            let front = GetWindowThreadProcessId(GetForegroundWindow(), null_mut());
            let me = GetCurrentThreadId();
            if front != 0 && front != me && AttachThreadInput(me, front, 1) != 0 {
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
                AttachThreadInput(me, front, 0);
            }
        }
    }
}

/// Where a window is on the screen: left, top, right, bottom.
pub fn rect_of(h: isize) -> Option<[i32; 4]> {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    (h != 0 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(h as HWND, &mut r) } != 0).then_some([r.left, r.top, r.right, r.bottom])
}

/// Live preview of `src` drawn by DWM into our window `dest` (no copying).
pub fn thumb_register(dest: isize, src: isize) -> Option<isize> {
    use windows_sys::Win32::Graphics::Dwm::DwmRegisterThumbnail;
    let mut id = 0isize;
    let hr = unsafe { DwmRegisterThumbnail(dest as HWND, src as HWND, &mut id) };
    (hr >= 0 && id != 0).then_some(id)
}

/// Size of the window behind a thumbnail, in pixels.
pub fn thumb_source_size(id: isize) -> (i32, i32) {
    use windows_sys::Win32::Foundation::SIZE;
    use windows_sys::Win32::Graphics::Dwm::DwmQueryThumbnailSourceSize;
    let mut s = SIZE { cx: 0, cy: 0 };
    unsafe { DwmQueryThumbnailSourceSize(id, &mut s) };
    (s.cx, s.cy)
}

/// Place a thumbnail at `rect` (client pixels of the destination window).
pub fn thumb_update(id: isize, rect: [i32; 4], opacity: u8, visible: bool) {
    use windows_sys::Win32::Graphics::Dwm::{DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES};
    let p = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: 0x1 | 0x4 | 0x8 | 0x10, // RECTDESTINATION | OPACITY | VISIBLE | SOURCECLIENTAREAONLY
        rcDestination: RECT { left: rect[0], top: rect[1], right: rect[2], bottom: rect[3] },
        rcSource: RECT { left: 0, top: 0, right: 0, bottom: 0 },
        opacity,
        fVisible: visible as BOOL,
        fSourceClientAreaOnly: 0,
    };
    unsafe { DwmUpdateThumbnailProperties(id, &p) };
}

/// Show the window `target` alone on the desktop, the others as outlines
/// ("peek"), without bringing it to the front; `None` ends it. `caller` is the
/// window that stays in view above it. (What Explorer's taskbar does; the
/// function has no name in dwmapi.dll, only the number 113.)
pub fn peek(target: Option<isize>, caller: isize) {
    type Peek = unsafe extern "system" fn(BOOL, HWND, HWND, u32, isize) -> i32;
    static PEEK: std::sync::OnceLock<Option<Peek>> = std::sync::OnceLock::new();
    let f = PEEK.get_or_init(|| unsafe {
        let lib = windows_sys::Win32::System::LibraryLoader::LoadLibraryW(wide("dwmapi.dll").as_ptr());
        if lib.is_null() {
            return None;
        }
        windows_sys::Win32::System::LibraryLoader::GetProcAddress(lib, 113 as *const u8).map(|f| std::mem::transmute::<_, Peek>(f))
    });
    if let Some(f) = f {
        unsafe {
            f(target.is_some() as BOOL, target.unwrap_or(0) as HWND, caller as HWND, 1, 0);
        }
    }
}

pub fn thumb_unregister(id: isize) {
    unsafe { windows_sys::Win32::Graphics::Dwm::DwmUnregisterThumbnail(id) };
}

/// Windows 11 rounded corners (and the matching shadow) for a pop-up.
pub fn round_corners(h: isize) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    let pref: i32 = 2; // DWMWCP_ROUND
    unsafe { DwmSetWindowAttribute(h as HWND, 33, &pref as *const i32 as *const c_void, 4) };
}

/// A WM_APPCOMMAND that reached the shell (see the tray window): volume and
/// media commands. Returns true when Delfin handled it.
pub fn app_command(cmd: u16) -> bool {
    use std::sync::atomic::Ordering;
    if EXPLORER_PRESENT.load(Ordering::Relaxed) {
        return false;
    }
    let h = match cmd {
        8 => Hotkey::Volume(0),                       // APPCOMMAND_VOLUME_MUTE
        9 => Hotkey::Volume(-1),                      // APPCOMMAND_VOLUME_DOWN
        10 => Hotkey::Volume(1),                      // APPCOMMAND_VOLUME_UP
        11 => Hotkey::Media(MediaKey::Next),          // APPCOMMAND_MEDIA_NEXTTRACK
        12 => Hotkey::Media(MediaKey::Prev),          // APPCOMMAND_MEDIA_PREVIOUSTRACK
        13 => Hotkey::Media(MediaKey::Stop),          // APPCOMMAND_MEDIA_STOP
        14 | 46 | 47 => Hotkey::Media(MediaKey::PlayPause), // PLAY_PAUSE, PLAY, PAUSE
        _ => return false,
    };
    hook_send(h);
    true
}

/// The program (.exe) that owns a window.
pub fn window_exe(h: isize) -> Option<PathBuf> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h as HWND, &mut pid);
        if pid == 0 {
            return None;
        }
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(p);
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

/// The terminal's own picture.
pub fn terminal_icon() -> Option<(usize, usize, Vec<u8>)> {
    let i = image::load_from_memory(include_bytes!("../../assets/terminal.png")).ok()?.to_rgba8();
    Some((i.width() as usize, i.height() as usize, i.into_raw()))
}

/// "Claude_pzs8sxrjxfjjc!Claude" from "shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude".
pub fn packaged_app_id(target: &str) -> Option<String> {
    let lower = target.to_lowercase();
    let rest = lower.strip_prefix("shell:appsfolder\\").map(|_| &target["shell:AppsFolder\\".len()..])?;
    rest.contains('!').then(|| rest.trim().to_string())
}

/// Start a packaged (Store / MSIX) app by its AppUserModelID through
/// IApplicationActivationManager; works without Explorer. Needs COM.
pub fn activate_packaged(aumid: &str) -> bool {
    activate_packaged_with(aumid, "")
}

pub fn activate_packaged_with(aumid: &str, args: &str) -> bool {
    use windows_sys::core::GUID;
    use windows_sys::Win32::System::Com::CoCreateInstance;
    const CLSID_AAM: GUID = GUID::from_u128(0x45ba127d_10a8_46ea_8ab7_56ea9078943c);
    const IID_IAAM: GUID = GUID::from_u128(0x2e941141_7f97_4756_ba1d_9decde894a3d);
    unsafe {
        let mut obj: *mut c_void = null_mut();
        if CoCreateInstance(&CLSID_AAM, null_mut(), 0x17 /* CLSCTX_ALL */, &IID_IAAM, &mut obj) < 0 || obj.is_null() {
            return false;
        }
        let vtbl = *(obj as *const *const usize);
        let activate: unsafe extern "system" fn(*mut c_void, *const u16, *const u16, u32, *mut u32) -> i32 =
            std::mem::transmute(*vtbl.add(3));
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vtbl.add(2));
        let (id, args) = (wide(aumid), wide(args));
        let mut pid = 0u32;
        let hr = activate(obj, id.as_ptr(), args.as_ptr(), 0, &mut pid);
        release(obj);
        hr >= 0
    }
}

/// "claude|pzs8sxrjxfjjc" for a program inside C:\Program Files\WindowsApps
/// (package name and publisher id), to match its windows to a pinned app.
pub fn package_key_of_exe(exe: &str) -> Option<String> {
    let l = exe.to_lowercase();
    let marker = "\\windowsapps\\";
    let i = l.find(marker)? + marker.len();
    let folder = l[i..].split('\\').next()?;
    let (head, publisher) = folder.split_once("__")?;
    let name = head.split('_').next()?;
    Some(format!("{name}|{publisher}"))
}

/// The same key from an AppUserModelID ("Claude_pzs8sxrjxfjjc!Claude").
pub fn package_key_of_aumid(aumid: &str) -> Option<String> {
    let family = aumid.split('!').next()?.to_lowercase();
    let (name, publisher) = family.rsplit_once('_')?;
    Some(format!("{name}|{publisher}"))
}

/// Under Wine, which lacks some of what Windows has.
pub fn wine() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    unsafe { GetProcAddress(GetModuleHandleW(wide("ntdll.dll").as_ptr()), c"wine_get_version".as_ptr() as *const u8) }.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_lose_their_margins() {
        // A 20x10 red block at (5, 8) in an empty 64x64 picture.
        let mut px = vec![0u8; 64 * 64 * 4];
        for y in 8..18 {
            for x in 5..25 {
                px[(y * 64 + x) * 4..][..4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        assert_eq!(content(&px, 64), Some((5, 8, 25, 18)));
        let (w, h, out) = fit_icon(64, 64, px);
        assert_eq!((w, h), (96, 96));
        let at = |x: usize, y: usize| &out[(y * 96 + x) * 4..][..4];
        // As wide as the picture, centred vertically, colour kept.
        assert_eq!(at(48, 48), &[255, 0, 0, 255]);
        assert!(at(1, 48)[3] > 200 && at(94, 48)[3] > 200);
        assert_eq!(at(48, 5)[3], 0);
        // Nothing in it: left alone.
        assert_eq!(fit_icon(8, 8, vec![0; 256]).0, 8);
    }
}

#[cfg(test)]
mod eco_tests {
    #[test]
    fn eco_switches() {
        if super::wine() {
            return; // has no efficiency mode
        }
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessInformation, ProcessPowerThrottling, PROCESS_POWER_THROTTLING_STATE};
        let read = || unsafe {
            let mut s = PROCESS_POWER_THROTTLING_STATE { Version: 1, ControlMask: 0, StateMask: 0 };
            GetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &mut s as *mut _ as *mut _, std::mem::size_of_val(&s) as u32);
            s.StateMask
        };
        super::eco(true);
        assert_eq!(read(), 1);
        super::eco(false);
        assert_eq!(read(), 0);
    }
}

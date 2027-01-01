//! COSMIC's "active hint": a line of 3 pixels in the accent colour around the
//! window in front.
//!
//! One see-through window that lies around the other, clicks go through it.
//! It is drawn again only when the size changes; while a window moves it is
//! only moved. Not shown around maximised or full-screen windows (as in
//! COSMIC), so a game never has anything above it.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub static THICK: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(3);

static ON: AtomicBool = AtomicBool::new(false);
/// 0xRRGGBB
static COLOUR: AtomicU32 = AtomicU32::new(0x63d0df);
static THREAD: AtomicU32 = AtomicU32::new(0);
/// The corners windows are given (f32 bits); 0: those of Windows.
pub static ROUND: AtomicU32 = AtomicU32::new(0);

/// No line: only the tabs of stacks are looked after.
pub const NONE: u32 = u32::MAX;

/// Show it in this colour, or not at all.
pub fn set(on: bool, colour: u32) {
    COLOUR.store(colour, Ordering::Relaxed);
    let was = ON.swap(on, Ordering::Relaxed);
    // (MAX: it is on its way.)
    if on && !was && THREAD.compare_exchange(0, u32::MAX, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
        let _ = std::thread::Builder::new().name("delfin-hint".into()).spawn(|| unsafe { run() });
    } else {
        unsafe {
            PostThreadMessageW(THREAD.load(Ordering::Relaxed), WM_APP, 1, 0);
        }
    }
}

/// The window in front may be another one, or elsewhere: look. (Windows says
/// so itself, but not always in time; looking costs next to nothing.)
pub fn nudge() {
    let t = THREAD.load(Ordering::Relaxed);
    if t != 0 && ON.load(Ordering::Relaxed) {
        unsafe {
            PostThreadMessageW(t, WM_APP, 0, 0);
        }
    }
}

/// Stacked windows: the one that shows, all of them, and the window with their tabs.
struct Stacked {
    front: isize,
    all: Vec<isize>,
    tabs: isize,
}

static STACKS: std::sync::Mutex<Vec<Stacked>> = std::sync::Mutex::new(Vec::new());

fn stacks() -> std::sync::MutexGuard<'static, Vec<Stacked>> {
    STACKS.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn any_stacks() -> bool {
    !stacks().is_empty()
}

pub fn set_stacks(list: Vec<(isize, Vec<isize>)>) {
    let mut s = stacks();
    if s.len() == list.len() && s.iter().zip(&list).all(|(a, b)| a.front == b.0 && a.all == b.1) {
        return;
    }
    let tabs: Vec<isize> = s.iter().map(|x| x.tabs).collect();
    *s = list.into_iter().enumerate().map(|(i, (front, all))| Stacked { front, all, tabs: tabs.get(i).copied().unwrap_or(0) }).collect();
    drop(s);
    nudge();
}

/// The windows with the tabs, in the order of the stacks.
pub fn set_tabs(list: &[isize]) {
    for (s, t) in stacks().iter_mut().zip(list) {
        s.tabs = *t;
    }
}

/// How far the tabs reach below the top of their window: its round corners
/// show them and not what is behind. (Logical pixels.)
pub const TABS_BELOW: f32 = 8.0;

/// The pieces that lie over windows: the line, header bars, corners. They may
/// be between a window and each other.
static OURS: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

pub fn ours(h: isize, there: bool) {
    let mut o = OURS.lock().unwrap_or_else(|p| p.into_inner());
    o.retain(|x| *x != h);
    if there {
        o.push(h);
    }
}

pub fn is_ours(h: isize) -> bool {
    OURS.lock().unwrap_or_else(|p| p.into_inner()).contains(&h)
}

/// The window of a stack that shows, and those that don't.
pub fn stack_front(h: isize) -> bool {
    stacks().iter().any(|s| s.front == h)
}

pub fn behind_in_stack(h: isize) -> bool {
    stacks().iter().any(|s| s.front != h && s.all.contains(&h))
}

/// Put one of our pieces just above this window, not above everything: the
/// panel, and what else is always on top, stays above it.
pub unsafe fn put_over(piece: HWND, h: HWND, x: i32, y: i32, flags: u32) {
    let on_top = |w: HWND| !w.is_null() && GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
    let above = GetWindow(h, GW_HWNDPREV);
    let after = if on_top(h) {
        if above.is_null() { HWND_TOPMOST } else { above }
    } else if above.is_null() || on_top(above) {
        if on_top(piece) {
            SetWindowPos(piece, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE);
        }
        HWND_TOP // (of those that aren't always on top: HWND_NOTOPMOST moves nothing that is one of them already)
    } else {
        above
    };
    SetWindowPos(piece, after, x, y, 0, 0, flags);
}

pub unsafe fn scale_at(h: HWND) -> f32 {
    let mon = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) } as isize;
    super::tiling::SCALES.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|s| s.0 == mon).map_or(1.0, |s| s.1)
}

/// The tabs, and the windows behind the one that shows, go where it goes.
unsafe fn follow_stacks() {
    for s in stacks().iter() {
        let f = s.front as HWND;
        let t = s.tabs as HWND;
        let shows = IsWindowVisible(f) != 0 && IsIconic(f) == 0 && IsZoomed(f) == 0;
        if !shows {
            if !t.is_null() && IsWindowVisible(t) != 0 {
                ShowWindowAsync(t, SW_HIDE);
            }
            continue;
        }
        let r = super::tiling::visible(s.front);
        let px = |v: f32| (v * scale_at(f)).round() as i32;
        if !t.is_null() {
            let to = [r[0], r[1] - px(super::tiling::TAB), r[2] - r[0], px(super::tiling::TAB + TABS_BELOW)];
            let mut now: RECT = std::mem::zeroed();
            GetWindowRect(t, &mut now);
            let same = [now.left, now.top, now.right - now.left, now.bottom - now.top] == to;
            // Just behind it: what lies over the window lies over its tabs.
            if !same || GetWindow(f, GW_HWNDNEXT) != t || IsWindowVisible(t) == 0 {
                SetWindowPos(t, f, to[0], to[1], to[2], to[3], SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS);
            }
        }
        for h in s.all.iter().filter(|h| **h != s.front) {
            let w = *h as HWND;
            let v = super::tiling::visible(*h);
            if v == r || IsWindowVisible(w) == 0 || IsIconic(w) != 0 {
                continue;
            }
            if IsZoomed(w) != 0 {
                ShowWindowAsync(w, SW_SHOWNOACTIVATE);
                continue;
            }
            let mut o: RECT = std::mem::zeroed();
            GetWindowRect(w, &mut o);
            let (x, y) = (r[0] - (v[0] - o.left), r[1] - (v[1] - o.top));
            let (right, bottom) = (r[2] + (o.right - v[2]), r[3] + (o.bottom - v[3]));
            SetWindowPos(w, null_mut(), x, y, right - x, bottom - y, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        }
    }
}

/// How much of a pixel the ring covers (0..1). `x`, `y`: the pixel in a
/// window of `w` x `h` whose corners have the radius `r`.
fn cover(x: i32, y: i32, w: i32, h: i32, thick: f32, r: f32) -> f32 {
    // The distance to a rounded rectangle's edge (negative inside).
    let edge = |inset: f32, r: f32| {
        let (hw, hh) = (w as f32 / 2.0 - inset, h as f32 / 2.0 - inset);
        let (px, py) = ((x as f32 + 0.5 - w as f32 / 2.0).abs(), (y as f32 + 0.5 - h as f32 / 2.0).abs());
        let (dx, dy) = (px - hw + r, py - hh + r);
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
    };
    let inside = |d: f32| (0.5 - d).clamp(0.0, 1.0);
    let outer = if r > 0.0 { r + thick } else { 0.0 };
    inside(edge(0.0, outer)) * (1.0 - inside(edge(thick, r)))
}

/// Windows 11 rounds the corners of windows, Windows 10 doesn't.
pub fn corner() -> f32 {
    static ROUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let round = *ROUND.get_or_init(|| {
        winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
            .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
            .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber"))
            .ok()
            .and_then(|b| b.parse::<u32>().ok())
            .is_some_and(|b| b >= 22000)
    });
    if round { 8.0 } else { 0.0 }
}

/// The ring, and what it was last drawn for.
struct Ring {
    hwnd: HWND,
    drawn: (i32, i32, u32, f32),
    /// Around which window it lies, and where.
    around: (HWND, i32, i32),
}

thread_local! {
    static RING: std::cell::RefCell<Option<Ring>> = const { std::cell::RefCell::new(None) };
}

/// The window in front, if it gets a ring: where it is.
unsafe fn wanted() -> Option<(HWND, RECT)> {
    if !ON.load(Ordering::Relaxed) || COLOUR.load(Ordering::Relaxed) == NONE {
        return None;
    }
    let h = GetForegroundWindow();
    // (Delfin's own pop-ups don't; its programs are processes of their own.)
    if h.is_null() || super::win::pid_of(h as isize) == std::process::id() || IsWindowVisible(h) == 0 || IsIconic(h) != 0 || IsZoomed(h) != 0 {
        return None;
    }
    let style = GetWindowLongW(h, GWL_STYLE) as u32;
    let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
    if style & WS_CAPTION != WS_CAPTION && style & WS_THICKFRAME == 0 || ex & WS_EX_TOOLWINDOW != 0 {
        return None; // pop-ups, the desktop, games without a frame
    }
    let mut r: RECT = std::mem::zeroed();
    if DwmGetWindowAttribute(h, 9 /* EXTENDED_FRAME_BOUNDS */, &mut r as *mut _ as *mut c_void, std::mem::size_of::<RECT>() as u32) != 0 {
        GetWindowRect(h, &mut r);
    }
    // Filling its monitor.
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
    let m = mi.rcMonitor;
    if r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom {
        return None;
    }
    // Around its tabs as well.
    if stacks().iter().any(|s| s.front == h as isize) {
        r.top -= (super::tiling::TAB * scale_at(h)).round() as i32;
    }
    Some((h, r))
}

unsafe fn draw(ring: HWND, w: i32, h: i32, thick: f32, radius: f32, colour: u32) {
    let screen = GetDC(null_mut());
    let dc = CreateCompatibleDC(screen);
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w;
    bi.bmiHeader.biHeight = -h;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    let mut bits: *mut c_void = null_mut();
    let bmp = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if !bmp.is_null() && !bits.is_null() {
        let old = SelectObject(dc, bmp);
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
        let rim = (thick + radius).ceil() as i32 + 1;
        let (r, g, b) = ((colour >> 16 & 255) as f32, (colour >> 8 & 255) as f32, (colour & 255) as f32);
        for y in 0..h {
            // The middle stays empty: only the rim is looked at.
            let whole = y < rim || y >= h - rim;
            let mut x = 0;
            while x < w {
                if !whole && x == rim && w > 2 * rim {
                    x = w - rim;
                }
                let a = cover(x, y, w, h, thick, radius);
                if a > 0.0 {
                    let c = |v: f32| (v * a).round() as u32;
                    px[(y * w + x) as usize] = ((a * 255.0).round() as u32) << 24 | c(r) << 16 | c(g) << 8 | c(b);
                }
                x += 1;
            }
        }
        let (size, src) = (SIZE { cx: w, cy: h }, POINT { x: 0, y: 0 });
        let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: 1 };
        UpdateLayeredWindow(ring, null_mut(), null(), &size, dc, &src, 0, &blend, ULW_ALPHA);
        SelectObject(dc, old);
        DeleteObject(bmp);
    }
    DeleteDC(dc);
    ReleaseDC(null_mut(), screen);
}

unsafe fn follow() {
    RING.with(|ring| {
        let Ok(mut ring) = ring.try_borrow_mut() else { return };
        let Some(ring) = ring.as_mut() else { return };
        let Some((h, r)) = wanted() else {
            if !ring.around.0.is_null() {
                ring.around.0 = null_mut();
                ShowWindow(ring.hwnd, SW_HIDE);
            }
            return;
        };
        let scale = scale_at(h);
        let t = (THICK.load(Ordering::Relaxed) as f32 * scale).round();
        let (x, y, w, hh) = (r.left - t as i32, r.top - t as i32, r.right - r.left + 2 * t as i32, r.bottom - r.top + 2 * t as i32);
        if w <= 0 || hh <= 0 {
            return;
        }
        let colour = COLOUR.load(Ordering::Relaxed);
        // (As round as the window looks: see `deco`.)
        let round = match f32::from_bits(ROUND.load(Ordering::Relaxed)) {
            r if r > 0.0 => r,
            _ => corner(),
        };
        if ring.drawn != (w, hh, colour, round) {
            ring.drawn = (w, hh, colour, round);
            draw(ring.hwnd, w, hh, t, round * scale, colour);
        }
        // Above its header bar and corners, too.
        let (mut under, mut above) = (h, GetWindow(h, GW_HWNDPREV));
        while !above.is_null() && is_ours(above as isize) {
            (under, above) = (above, GetWindow(above, GW_HWNDPREV));
        }
        let right = under == ring.hwnd;
        if right && ring.around == (h, x, y) {
            return; // as it is
        }
        ring.around = (h, x, y);
        let flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        if right {
            SetWindowPos(ring.hwnd, null_mut(), x, y, 0, 0, flags | SWP_NOZORDER);
        } else {
            put_over(ring.hwnd, under, x, y, flags);
        }
    });
}

unsafe extern "system" fn event(_: HWINEVENTHOOK, e: u32, h: HWND, object: i32, _: i32, _: u32, _: u32) {
    // (Every program's caret and pointer say where they are, too.)
    if object == 0 && !h.is_null() {
        let ours = |h: isize| stacks().iter().any(|s| s.front == h);
        if any_stacks() && (e != EVENT_OBJECT_LOCATIONCHANGE || ours(h as isize)) {
            follow_stacks();
        }
    }
    if object == 0 && !h.is_null() && e != EVENT_OBJECT_LOCATIONCHANGE && !is_ours(h as isize) && GetAncestor(h, GA_ROOT) == h {
        super::win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
    }
    if object == 0 && !h.is_null() && (e != EVENT_OBJECT_LOCATIONCHANGE || h == GetForegroundWindow()) {
        follow();
    }
}

unsafe fn run() {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    THREAD.store(windows_sys::Win32::System::Threading::GetCurrentThreadId(), Ordering::Relaxed);
    let class = super::win::wide("DelfinActiveHint");
    let wc = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: GetModuleHandleW(null()), lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
    RegisterClassW(&wc);
    let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let hwnd = CreateWindowExW(ex, class.as_ptr(), null(), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), GetModuleHandleW(null()), null());
    if hwnd.is_null() {
        return;
    }
    ours(hwnd as isize, true);
    RING.with(|r| *r.borrow_mut() = Some(Ring { hwnd, drawn: (0, 0, 0, 0.0), around: (null_mut(), 0, 0) }));
    const QUIET: u32 = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNTHREAD;
    for (from, to) in [(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND), (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE), (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE)] {
        SetWinEventHook(from, to, null_mut(), Some(event), 0, 0, QUIET);
    }
    follow();
    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        if msg.message == WM_APP {
            follow_stacks();
            follow();
        }
        DispatchMessageW(&msg);
    }
}

#[cfg(test)]
mod tests {
    use super::cover;

    #[test]
    fn three_pixels_all_around() {
        let row: Vec<f32> = (0..100).map(|x| cover(x, 50, 100, 100, 3.0, 8.0)).collect();
        assert_eq!(&row[..5], &[1.0, 1.0, 1.0, 0.0, 0.0]);
        assert_eq!(&row[95..], &[0.0, 0.0, 1.0, 1.0, 1.0]);
        assert_eq!(cover(0, 0, 100, 100, 3.0, 8.0), 0.0, "round outside");
        assert_eq!(cover(0, 0, 100, 100, 3.0, 0.0), 1.0, "square on Windows 10");
        assert_eq!(cover(50, 50, 100, 100, 3.0, 8.0), 0.0);
    }
}

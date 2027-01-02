//! COSMIC's way of minimising: a picture of the window shrinks into its place in
//! the dock, in a light window of its own, and comes back out of it.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// ------------------------------------------------------------------ a picture of a window

pub(super) struct Shot {
    pub(super) dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    pub(super) bits: *const u32,
    pub(super) w: i32,
    pub(super) h: i32,
}

impl Drop for Shot {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

/// Room for a picture.
pub(super) unsafe fn empty(w: i32, hh: i32) -> Option<Shot> {
    if w <= 0 || hh <= 0 {
        return None;
    }
    let screen = GetDC(null_mut());
    let dc = CreateCompatibleDC(screen);
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w;
    bi.bmiHeader.biHeight = -hh;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    let mut bits: *mut c_void = null_mut();
    let bmp = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    ReleaseDC(null_mut(), screen);
    if bmp.is_null() || bits.is_null() {
        DeleteDC(dc);
        return None;
    }
    let old = SelectObject(dc, bmp);
    Some(Shot { dc, bmp, old, bits: bits as *const u32, w, h: hh })
}

// ------------------------------------------------------------------ the animation

pub(super) unsafe fn ghost_window(r: RECT) -> HWND {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    static REGISTER: std::sync::Once = std::sync::Once::new();
    let class: Vec<u16> = "DelfinFx".encode_utf16().chain(Some(0)).collect();
    REGISTER.call_once(|| {
        let wc = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: GetModuleHandleW(null()), lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&wc);
    });
    CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
        class.as_ptr(),
        null(),
        WS_POPUP,
        r.left,
        r.top,
        r.right - r.left,
        r.bottom - r.top,
        null_mut(),
        null_mut(),
        GetModuleHandleW(null()),
        null(),
    )
}

/// What draws the frames of one effect into the ghost window.
///
/// A picture that keeps its size (fade, slide, glide) is handed to Windows
/// once; every further frame only says where it is and how see-through, which
/// costs next to nothing. (It used to be copied and smoothed afresh for every
/// frame: on a full-screen menu that is two million pixels a frame, and the
/// effect showed a handful of frames instead of sixty a second.) A picture
/// that is scaled (grow, spring) is scaled into one bitmap made at the start.
pub(super) struct Painter {
    ghost: HWND,
    /// The picture is in the ghost window at its own size.
    placed: bool,
    /// For scaled frames: a bitmap as large as the largest frame.
    scratch: Option<Scratch>,
}

struct Scratch {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Drop for Painter {
    fn drop(&mut self) {
        if let Some(sc) = self.scratch.take() {
            unsafe {
                SelectObject(sc.dc, sc.old);
                DeleteObject(sc.bmp);
                DeleteDC(sc.dc);
            }
        }
    }
}

impl Painter {
    pub(super) fn new(ghost: HWND) -> Self {
        Painter { ghost, placed: false, scratch: None }
    }

    /// Draw the picture at `dst` with `alpha`.
    pub(super) unsafe fn present(&mut self, s: &Shot, dst: RECT, alpha: u8) {
        let (w, h) = ((dst.right - dst.left).max(1), (dst.bottom - dst.top).max(1));
        let pos = POINT { x: dst.left, y: dst.top };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: 1 /* AC_SRC_ALPHA */ };
        if w == s.w && h == s.h {
            // (Wine forgets how see-through it is without the picture.)
            static WINE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if self.placed && !*WINE.get_or_init(super::win::wine) {
                // Only where and how see-through: the picture is there already.
                UpdateLayeredWindow(self.ghost, null_mut(), &pos, null(), null_mut(), null(), 0, &blend, ULW_ALPHA);
            } else {
                let size = SIZE { cx: w, cy: h };
                UpdateLayeredWindow(self.ghost, null_mut(), &pos, &size, s.dc, &src, 0, &blend, ULW_ALPHA);
                self.placed = true;
            }
            return;
        }
        // Scaled: into the scratch bitmap (made once, a little larger than the
        // picture: "spring" overshoots).
        self.placed = false;
        if self.scratch.as_ref().is_none_or(|sc| sc.w < w || sc.h < h) {
            self.scratch = None;
            let (sw, sh) = ((s.w * 11 / 10).max(w), (s.h * 11 / 10).max(h));
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = sw;
            bi.bmiHeader.biHeight = -sh;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut bits: *mut c_void = null_mut();
            let bmp = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            ReleaseDC(null_mut(), screen);
            if bmp.is_null() || bits.is_null() {
                DeleteDC(dc);
                return;
            }
            let old = SelectObject(dc, bmp);
            // Fast scaling: each frame is on screen for a sixtieth of a second.
            SetStretchBltMode(dc, COLORONCOLOR);
            self.scratch = Some(Scratch { dc, bmp, old, bits: bits as *mut u32, w: sw, h: sh });
        }
        let Some(sc) = &self.scratch else { return };
        StretchBlt(sc.dc, 0, 0, w, h, s.dc, 0, 0, s.w, s.h, SRCCOPY);
        // Opaque (UpdateLayeredWindow wants premultiplied alpha): the part drawn.
        for y in 0..h {
            let row = std::slice::from_raw_parts_mut(sc.bits.add((y * sc.w) as usize), w as usize);
            for p in row.iter_mut() {
                *p |= 0xff00_0000;
            }
        }
        let size = SIZE { cx: w, cy: h };
        UpdateLayeredWindow(self.ghost, null_mut(), &pos, &size, sc.dc, &src, 0, &blend, ULW_ALPHA);
    }
}

// ------------------------------------------------------------------ into the dock and back

/// COSMIC's way of minimising: the window shrinks into its place in the dock.
pub static FLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const FLIGHT: Duration = Duration::from_millis(320);

/// The pictures of minimised windows, for their way back, and where they were.
static KEPT: std::sync::Mutex<Vec<(isize, SendShot, [i32; 4])>> = std::sync::Mutex::new(Vec::new());
/// Windows on their way.
static FLYING: std::sync::Mutex<Vec<(isize, Instant)>> = std::sync::Mutex::new(Vec::new());
/// The pictures kept may take so much, in pixels: six windows of a 1080p screen.
const KEEP: i64 = 6 * 1920 * 1080;

fn in_out(t: f32) -> f32 {
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (2.0 - 2.0 * t).powi(3) / 2.0 }
}

/// Where the window is at progress `t` on its way, and how see-through:
/// it fades in the second half of the way down and the first half of the way up.
fn flight(t: f32, from: [i32; 4], to: [i32; 4], down: bool) -> ([i32; 4], u8) {
    let e = in_out(t.clamp(0.0, 1.0));
    let r = std::array::from_fn(|i| (from[i] as f32 + (to[i] - from[i]) as f32 * e).round() as i32);
    let a = if down { 1.0 - (e - 0.5).max(0.0) * 2.0 } else { (e * 2.0).min(1.0) };
    (r, (a * 255.0).round() as u8)
}

/// So large a picture, so large a place: the same shape within it.
fn fitted(to: [i32; 4], w: i32, h: i32) -> [i32; 4] {
    let (tw, th) = ((to[2] - to[0]) as f32, (to[3] - to[1]) as f32);
    let k = (tw / w.max(1) as f32).min(th / h.max(1) as f32);
    let (nw, nh) = ((w as f32 * k).max(1.0) as i32, (h as f32 * k).max(1.0) as i32);
    let (x, y) = ((to[0] + to[2] - nw) / 2, (to[1] + to[3] - nh) / 2);
    [x, y, x + nw, y + nh]
}

/// The place in the dock; without one, near the bottom, as COSMIC does.
fn place_of(h: isize, r: [i32; 4]) -> [i32; 4] {
    let known = super::win::MIN_RECTS.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|(w, _)| *w == h).map(|x| x.1);
    let to = known.filter(|t| t[2] - t[0] > 2 && t[3] - t[1] > 2).unwrap_or_else(|| {
        let m = crate::frost::monitor((r[0] + r[2]) / 2, (r[1] + r[3]) / 2);
        let (x, y) = ((m.left + m.right) / 2, m.bottom - (m.bottom - m.top) / 3);
        [x - 100, y - 50, x + 100, y + 50]
    });
    fitted(to, r[2] - r[0], r[3] - r[1])
}

/// The window as one sees it, without the unseen edges around it.
unsafe fn whole(h: HWND) -> Option<(Shot, [i32; 4])> {
    let mut o: RECT = std::mem::zeroed();
    GetWindowRect(h, &mut o);
    let v = super::tiling::visible(h as isize);
    let m = crate::frost::monitor((v[0] + v[2]) / 2, (v[1] + v[3]) / 2);
    let v = [v[0].max(m.left), v[1].max(m.top), v[2].min(m.right), v[3].min(m.bottom)];
    let (w, hh) = (v[2] - v[0], v[3] - v[1]);
    if w <= 8 || hh <= 8 {
        return None;
    }
    let all = empty(o.right - o.left, o.bottom - o.top)?;
    let drawn = windows_sys::Win32::Storage::Xps::PrintWindow(h, all.dc, 2) != 0 && {
        let n = (all.w * all.h) as usize;
        std::slice::from_raw_parts(all.bits, n).iter().step_by((n / 500).max(1)).any(|p| p & 0xff_ffff != 0)
    };
    let s = empty(w, hh)?;
    if drawn {
        BitBlt(s.dc, 0, 0, w, hh, all.dc, v[0] - o.left, v[1] - o.top, SRCCOPY);
    } else {
        // It doesn't draw for others: as the screen shows it.
        let from = GetDC(null_mut());
        BitBlt(s.dc, 0, 0, w, hh, from, v[0], v[1], SRCCOPY);
        ReleaseDC(null_mut(), from);
    }
    // Its header bar is a window of Delfin's.
    if let Some(head) = super::deco::header(h as isize) {
        let from = GetDC(null_mut());
        BitBlt(s.dc, 0, 0, w, head, from, v[0], v[1], SRCCOPY);
        ReleaseDC(null_mut(), from);
    }
    GdiFlush();
    for p in std::slice::from_raw_parts_mut(s.bits as *mut u32, (w * hh) as usize) {
        *p |= 0xff00_0000;
    }
    Some((s, v))
}

/// Windows' own animations of this window, off or on again.
unsafe fn windows_own(h: HWND, on: bool) {
    let off: i32 = !on as i32;
    windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(h, 3 /* TRANSITIONS_FORCEDISABLED */, &off as *const i32 as *const c_void, 4);
}

unsafe fn fly(ghost: HWND, s: &Shot, from: [i32; 4], to: [i32; 4], down: bool) {
    let rect = |r: [i32; 4]| RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] };
    let mut painter = Painter::new(ghost);
    let start = Instant::now();
    loop {
        let t = (start.elapsed().as_secs_f32() / FLIGHT.as_secs_f32()).min(1.0);
        let (r, a) = flight(t, from, to, down);
        painter.present(s, rect(r), a);
        if t == 1.0 {
            return;
        }
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            DispatchMessageW(&msg);
        }
        let waited = Instant::now();
        if windows_sys::Win32::Graphics::Dwm::DwmFlush() != 0 || waited.elapsed() < Duration::from_millis(1) {
            std::thread::sleep(Duration::from_millis(7));
        }
    }
}

/// On its way from now on. False: it is already, or too many are.
fn takes_off(h: isize) -> bool {
    let mut f = FLYING.lock().unwrap_or_else(|p| p.into_inner());
    // (A program that doesn't answer may hold one up for ever.)
    f.retain(|x| x.1.elapsed() < Duration::from_secs(3));
    if f.len() >= 4 || f.iter().any(|x| x.0 == h) {
        return false;
    }
    f.push((h, Instant::now()));
    true
}

fn lands(h: isize) {
    FLYING.lock().unwrap_or_else(|p| p.into_inner()).retain(|x| x.0 != h);
}

pub fn is_flying(h: isize) -> bool {
    FLYING.lock().unwrap_or_else(|p| p.into_inner()).iter().any(|x| x.0 == h && x.1.elapsed() < Duration::from_secs(3))
}

/// Pictures of windows that are no longer minimised, or gone, aren't needed. (Once a second.)
pub fn tidy() {
    if let Ok(mut k) = KEPT.try_lock() {
        k.retain(|x| unsafe { IsIconic(x.0 as HWND) } != 0);
    }
}

/// Minimise a window this way; `then` is what minimises it. False: not now.
pub fn minimise(h: isize, then: fn(isize)) -> bool {
    let hw = h as HWND;
    unsafe {
        if !FLY.load(Ordering::Relaxed) || IsWindowVisible(hw) == 0 || IsIconic(hw) != 0 || IsHungAppWindow(hw) != 0 || !takes_off(h) {
            return false;
        }
    }
    std::thread::spawn(move || unsafe {
        let hw = h as HWND;
        if let Some((s, r)) = whole(hw) {
            let to = place_of(h, r);
            let ghost = ghost_window(RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] });
            windows_own(hw, false);
            if !ghost.is_null() {
                Painter::new(ghost).present(&s, RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] }, 255);
                ShowWindow(ghost, SW_SHOWNOACTIVATE);
            }
            then(h);
            if !ghost.is_null() {
                fly(ghost, &s, r, to, true);
                DestroyWindow(ghost);
            }
            windows_own(hw, true);
            let mut k = KEPT.lock().unwrap_or_else(|p| p.into_inner());
            k.retain(|x| x.0 != h && IsIconic(x.0 as HWND) != 0);
            if IsIconic(hw) != 0 {
                k.push((h, SendShot(s), r));
            }
            let size = |s: &Shot| s.w as i64 * s.h as i64;
            while k.len() > 1 && k.iter().map(|x| size(&x.1 .0)).sum::<i64>() > KEEP {
                k.remove(0);
            }
        } else {
            then(h);
        }
        lands(h);
    });
    true
}

/// A minimised window comes back this way; `then` brings it. False: not now.
pub fn bring_back(h: isize, then: fn(isize)) -> bool {
    if !FLY.load(Ordering::Relaxed) || is_flying(h) {
        return false;
    }
    let kept = {
        let mut k = KEPT.lock().unwrap_or_else(|p| p.into_inner());
        k.iter().position(|x| x.0 == h).map(|i| k.remove(i))
    };
    let Some((_, s, r)) = kept.filter(|_| takes_off(h)) else { return false };
    std::thread::spawn(move || unsafe {
        let s = s;
        let hw = h as HWND;
        let from = place_of(h, r);
        let ghost = ghost_window(RECT { left: from[0], top: from[1], right: from[2], bottom: from[3] });
        windows_own(hw, false);
        if !ghost.is_null() {
            ShowWindow(ghost, SW_SHOWNOACTIVATE);
            fly(ghost, &s.0, from, r, false);
        }
        then(h);
        // Until the window itself has drawn something.
        std::thread::sleep(Duration::from_millis(50));
        if !ghost.is_null() {
            DestroyWindow(ghost);
        }
        windows_own(hw, true);
        lands(h);
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn into_the_dock() {
        let (from, to) = ([0, 0, 1000, 800], [500, 1000, 548, 1040]);
        assert_eq!(flight(0.0, from, to, true), (from, 255));
        assert_eq!(flight(1.0, from, to, true), (to, 0));
        assert_eq!(flight(0.5, from, to, true).1, 255, "fades only in the second half");
        assert_eq!(flight(0.5, from, to, false).1, 255);
        assert_eq!(flight(0.0, from, to, false).1, 0);
        assert_eq!(in_out(0.5), 0.5);
        assert_eq!(fitted([0, 0, 72, 72], 200, 100), [0, 18, 72, 54]);
    }
}

struct SendShot(Shot);
unsafe impl Send for SendShot {}

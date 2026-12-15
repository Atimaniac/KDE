//! Opening and closing effects for Delfin's pop-ups (start menu, quick
//! settings, calendar, notifications, menus…), chosen in Settings next to
//! Aero.
//!
//! Opening: effects that keep the window's size (fade, slide, glide) move
//! and fade the window itself, from a thread of their own, so what is in it
//! shows from the first frame and nothing waits for a picture of it. Effects
//! that scale (grow, spring) can't resize a window sixty times a second:
//! they animate a picture of it in a light layered window while the real one
//! waits invisible (alpha 0).
//!
//! Closing: the window goes at once; its last picture fades / slides /
//! shrinks away in the layered window.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    None,
    Fade,
    Slide,
    Glide,
    Zoom,
    Spring,
}

pub const EFFECTS: [Effect; 6] = [Effect::None, Effect::Fade, Effect::Slide, Effect::Glide, Effect::Zoom, Effect::Spring];

impl Effect {
    pub fn from_u8(v: u8) -> Self {
        EFFECTS.get(v as usize).copied().unwrap_or(Effect::Glide)
    }
    pub fn index(self) -> u8 {
        EFFECTS.iter().position(|&e| e == self).unwrap_or(0) as u8
    }
    /// English name (translated where shown).
    pub fn name(self) -> &'static str {
        match self {
            Effect::None => "None",
            Effect::Fade => "Fade",
            Effect::Slide => "Slide",
            Effect::Glide => "Glide",
            Effect::Zoom => "Grow",
            Effect::Spring => "Spring",
        }
    }
}

static EFFECT: AtomicU8 = AtomicU8::new(3);
static SPEED: AtomicU8 = AtomicU8::new(1);

/// Set by the shell from the settings.
pub fn configure(effect: u8, speed: u8) {
    EFFECT.store(effect, Ordering::Relaxed);
    SPEED.store(speed, Ordering::Relaxed);
}

fn effect() -> Effect {
    Effect::from_u8(EFFECT.load(Ordering::Relaxed))
}

fn duration() -> Duration {
    Duration::from_millis(match SPEED.load(Ordering::Relaxed) {
        0 => 120,
        2 => 320,
        _ => 200,
    })
}

// ------------------------------------------------------------------ a picture of a window

struct Shot {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *const u32,
    w: i32,
    h: i32,
}

impl Shot {
    /// Nothing drawn yet: every sampled pixel has the same colour.
    fn blank(&self) -> bool {
        let px = unsafe { std::slice::from_raw_parts(self.bits, (self.w * self.h) as usize) };
        let first = px[0];
        let (sx, sy) = ((self.w / 7).max(1) as usize, (self.h / 7).max(1) as usize);
        (0..self.h as usize).step_by(sy).all(|y| (0..self.w as usize).step_by(sx).all(|x| px[y * self.w as usize + x] == first))
    }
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

/// The window's current picture (also works for OpenGL windows).
unsafe fn shot(h: HWND) -> Option<Shot> {
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(h, &mut r);
    let (w, hh) = (r.right - r.left, r.bottom - r.top);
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
    let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * hh) as usize);
    let s = Shot { dc, bmp, old, bits: bits as *const u32, w, h: hh };
    // Our windows draw with GDI, so their picture can be copied straight from
    // them: a millisecond or two. Asking Windows to draw the window into the
    // bitmap (PW_RENDERFULLCONTENT) takes ten times that; it is what is left
    // when the copy shows nothing.
    let from = GetWindowDC(h);
    let copied = !from.is_null() && BitBlt(dc, 0, 0, w, hh, from, 0, 0, SRCCOPY) != 0;
    if !from.is_null() {
        ReleaseDC(h, from);
    }
    for p in px.iter_mut() {
        *p |= 0xff00_0000;
    }
    if !copied || s.blank() {
        windows_sys::Win32::Storage::Xps::PrintWindow(h, dc, 2);
        // Opaque everywhere (UpdateLayeredWindow wants premultiplied alpha).
        for p in px.iter_mut() {
            *p |= 0xff00_0000;
        }
    }
    Some(s)
}

// ------------------------------------------------------------------ the animation

/// Position, size and opacity at progress `t` (0 → 1 opening; closing runs it backwards).
fn frame(e: Effect, t: f32, r: RECT) -> (RECT, u8) {
    let (w, h) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
    let ease = 1.0 - (1.0 - t).powi(3);
    let back = {
        // ease-out-back: overshoots a little and settles
        let c1 = 1.70158;
        let c3 = c1 + 1.0;
        1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
    };
    let alpha = |a: f32| (a.clamp(0.0, 1.0) * 255.0) as u8;
    let shift = |dy: f32| RECT { left: r.left, top: r.top + dy as i32, right: r.right, bottom: r.bottom + dy as i32 };
    let scale = |s: f32| {
        let (dw, dh) = (w * (1.0 - s) / 2.0, h * (1.0 - s) / 2.0);
        RECT { left: r.left + dw as i32, top: r.top + dh as i32, right: r.right - dw as i32, bottom: r.bottom - dh as i32 }
    };
    match e {
        Effect::None => (r, 255),
        Effect::Fade => (r, alpha(ease)),
        Effect::Slide => (shift((1.0 - ease) * 40.0), 255),
        Effect::Glide => (shift((1.0 - ease) * 24.0), alpha(ease)),
        Effect::Zoom => (scale(0.86 + 0.14 * ease), alpha(ease)),
        Effect::Spring => (scale(0.80 + 0.20 * back), alpha(ease * 1.6)),
    }
}

unsafe fn ghost_window(r: RECT) -> HWND {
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
struct Painter {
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
    fn new(ghost: HWND) -> Self {
        Painter { ghost, placed: false, scratch: None }
    }

    /// Draw the picture at `dst` with `alpha`.
    unsafe fn present(&mut self, s: &Shot, dst: RECT, alpha: u8) {
        let (w, h) = ((dst.right - dst.left).max(1), (dst.bottom - dst.top).max(1));
        let pos = POINT { x: dst.left, y: dst.top };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: 1 /* AC_SRC_ALPHA */ };
        if w == s.w && h == s.h {
            if self.placed {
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

/// Run the effect with the picture; `opening` plays it forward.
unsafe fn play(s: &Shot, r: RECT, e: Effect, opening: bool) {
    let ghost = ghost_window(r);
    if ghost.is_null() {
        return;
    }
    let mut painter = Painter::new(ghost);
    let d = duration();
    let start = Instant::now();
    loop {
        let k = (start.elapsed().as_secs_f32() / d.as_secs_f32()).min(1.0);
        let t = if opening { k } else { 1.0 - k };
        let (dst, a) = frame(e, t, r);
        painter.present(s, dst, a);
        if k == 1.0 {
            break;
        }
        // Keep the ghost's own messages flowing.
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            DispatchMessageW(&msg);
        }
        // One picture for every frame Windows puts on the screen: wait for
        // its compositor rather than a fixed time, which skipped frames on
        // some screens and drew ones nobody saw on others. (Should it fail
        // or return at once, e.g. with composition off, the fixed wait is
        // back. On a desktop that isn't shown it waits as usual: measured,
        // about 16 ms at 60 Hz.)
        let waited = Instant::now();
        if windows_sys::Win32::Graphics::Dwm::DwmFlush() != 0 || waited.elapsed() < Duration::from_millis(1) {
            std::thread::sleep(Duration::from_millis(7));
        }
    }
    DestroyWindow(ghost);
}

/// Which opening of a window is the current one: a pop-up closed or opened
/// again while its opening still plays must not be moved by the old one.
static TURNS: std::sync::Mutex<Vec<(isize, u64)>> = std::sync::Mutex::new(Vec::new());

/// A new opening or closing of the window begins; its number.
fn next_turn(h: HWND) -> u64 {
    let mut t = TURNS.lock().unwrap_or_else(|p| p.into_inner());
    t.retain(|(w, _)| unsafe { IsWindow(*w as HWND) != 0 });
    match t.iter_mut().find(|(w, _)| *w == h as isize) {
        Some((_, n)) => {
            *n += 1;
            *n
        }
        None => {
            t.push((h as isize, 1));
            1
        }
    }
}

fn turn_is(h: HWND, turn: u64) -> bool {
    TURNS.lock().unwrap_or_else(|p| p.into_inner()).iter().any(|(w, n)| *w == h as isize && *n == turn)
}

/// The effect on the window itself: where it is and how see-through, frame by
/// frame. For effects that keep its size. False: overtaken, it stopped.
unsafe fn play_live(h: HWND, r: RECT, e: Effect, turn: u64) -> bool {
    let d = duration();
    let start = Instant::now();
    loop {
        if IsWindow(h) == 0 || !turn_is(h, turn) {
            return false;
        }
        let k = (start.elapsed().as_secs_f32() / d.as_secs_f32()).min(1.0);
        let (dst, a) = frame(e, k, r);
        SetLayeredWindowAttributes(h, 0, a, LWA_ALPHA);
        // (Asked of the window's own thread without waiting for it: it may be
        // busy drawing the window for the first time.)
        SetWindowPos(h, null_mut(), dst.left, dst.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        if k == 1.0 {
            break;
        }
        let waited = Instant::now();
        if windows_sys::Win32::Graphics::Dwm::DwmFlush() != 0 || waited.elapsed() < Duration::from_millis(1) {
            std::thread::sleep(Duration::from_millis(7));
        }
    }
    true
}

/// The opening is over: the window is an ordinary, opaque one again.
unsafe fn settle(h: HWND) {
    if IsWindow(h) != 0 {
        SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex & !(WS_EX_LAYERED as isize));
        RedrawWindow(h, null(), null_mut(), RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN);
    }
}

/// A pop-up is about to be shown: start it invisible and play the opening.
/// Called by `win::reveal_popup` just before ShowWindow.
pub fn prepare_open(h: HWND) {
    let e = effect();
    if e == Effect::None {
        return;
    }
    let mut r: RECT = unsafe { std::mem::zeroed() };
    unsafe {
        // Where it is to end up (before anything moves it).
        GetWindowRect(h, &mut r);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_LAYERED as isize);
        SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA);
    }
    let hw = h as isize;
    let turn = next_turn(h);
    if matches!(e, Effect::Fade | Effect::Slide | Effect::Glide) {
        std::thread::spawn(move || unsafe {
            let h = hw as HWND;
            // (Opened again meanwhile: that opening has the window now.)
            if !play_live(h, r, e, turn) && IsWindow(h) != 0 && IsWindowVisible(h) != 0 {
                return;
            }
            if IsWindow(h) != 0 {
                // Exactly where it belongs, whatever the last frame said.
                SetWindowPos(h, null_mut(), r.left, r.top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
            }
            settle(h);
        });
        return;
    }
    std::thread::spawn(move || unsafe {
        let h = hw as HWND;
        // Take its picture as soon as it has drawn something.
        let mut pic = None;
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_millis(50) {
            // (The window draws itself when its thread is next free: soon.)
            std::thread::sleep(Duration::from_millis(3));
            pic = shot(h);
            if pic.as_ref().is_some_and(|s| !s.blank()) {
                break;
            }
        }
        if let Some(s) = pic {
            play(&s, r, e, true);
        }
        settle(h);
    });
}

/// A pop-up is closing (its window still exists, about to go): play the
/// closing effect with its last picture.
pub fn play_close(title: &str) {
    let e = effect();
    if e == Effect::None {
        return;
    }
    let Some(h) = super::win::find_window(title) else { return };
    let h = h as HWND;
    unsafe {
        if IsWindowVisible(h) == 0 {
            return;
        }
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(h, &mut r);
        let Some(s) = shot(h) else { return };
        // The real window disappears at once; the picture plays the effect.
        // (An opening still playing stops.)
        next_turn(h);
        ShowWindow(h, SW_HIDE);
        let s = SendShot(s);
        std::thread::spawn(move || {
            let s = s;
            play(&s.0, r, e, false);
        });
    }
}

struct SendShot(Shot);
unsafe impl Send for SendShot {}

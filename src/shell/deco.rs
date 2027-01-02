//! What COSMIC draws on the windows of every program, drawn by Delfin:
//!
//! * the **header bar** of a window whose title bar Windows would draw: the
//!   title in the middle, COSMIC's buttons on the right. It lies over the
//!   title bar of Windows, is as high as that, and hands on what is done to it
//!   (moving, resizing at the top, minimise, maximise, close);
//! * **rounder corners** than the 8 pixels of Windows 11 (none on Windows 10):
//!   in the corners lies the picture of the desktop behind them. Where another
//!   window is behind, the corner stays as Windows draws it;
//! * **glass**: the window lets through what is behind it, blurred.
//!
//! Nothing is put into other programs. The pieces are small windows of
//! Delfin's own that follow theirs; when the shell ends they are gone. Only
//! the glass changes something on the other window (how see-through it is):
//! that is marked on the window and taken back, also by the next Delfin.

use super::{hint, tiling, win};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use crate::palette::{mix, Palette};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub header: bool,
    /// The corners (logical pixels); 0: as Windows has them.
    pub radius: f32,
    pub colours: Palette,
    /// Another font is another number (see `set_font`).
    pub font: u32,
    /// How see-through the windows are, in percent; 0: not at all.
    pub glass: u8,
}

#[derive(Default)]
struct Wanted {
    look: Option<Look>,
    windows: Vec<isize>,
}

static WANTED: Mutex<Wanted> = Mutex::new(Wanted { look: None, windows: Vec::new() });
static THREAD: AtomicU32 = AtomicU32::new(0);
/// The header bars, and whose they are.
static PIECES: Mutex<Vec<(isize, isize)>> = Mutex::new(Vec::new());
static HEADED: Mutex<Vec<isize>> = Mutex::new(Vec::new());
const MARK: &str = "DelfinGlass";

/// Whether the window has a header bar of Delfin's (its own title needn't show).
pub fn heads(h: isize) -> bool {
    HEADED.lock().unwrap_or_else(|p| p.into_inner()).contains(&h)
}

/// How high it is, if there is one.
pub fn header(h: isize) -> Option<i32> {
    heads(h).then(|| unsafe { measure(h as HWND) }).flatten().map(|a| a.bar)
}

/// The windows there are, and how they should look.
pub fn set(windows: &[isize], look: Option<Look>) {
    let look = look.filter(|l| l.header || l.radius > 0.0 || l.glass > 0);
    {
        let mut w = WANTED.lock().unwrap_or_else(|p| p.into_inner());
        w.look = look;
        // (Dialogs are only named while they are in front: what had a header bar keeps it.)
        let kept: Vec<isize> = w.windows.iter().copied().filter(|h| !windows.contains(h) && unsafe { IsWindowVisible(*h as HWND) } != 0).collect();
        w.windows = windows.to_vec();
        w.windows.extend(kept);
    }
    let t = THREAD.load(Ordering::Relaxed);
    if t != 0 {
        unsafe { PostThreadMessageW(t, WM_APP, 0, 0) };
    } else if look.is_some() {
        THREAD.store(u32::MAX, Ordering::Relaxed); // on its way
        let _ = std::thread::Builder::new().name("delfin-deco".into()).spawn(|| unsafe { run() });
    } else {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(undo_glass); // of an earlier Delfin
    }
}

/// Windows that an earlier Delfin left see-through are as they were again.
pub fn undo_glass() {
    unsafe extern "system" fn each(h: HWND, _: LPARAM) -> i32 {
        opaque(h);
        1
    }
    unsafe { EnumWindows(Some(each), 0) };
}

unsafe fn opaque(h: HWND) {
    let mark = win::wide(MARK);
    if GetPropW(h, mark.as_ptr()).is_null() {
        return;
    }
    RemovePropW(h, mark.as_ptr());
    SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA);
    SetWindowLongPtrW(h, GWL_EXSTYLE, GetWindowLongPtrW(h, GWL_EXSTYLE) & !(WS_EX_LAYERED as isize));
    RedrawWindow(h, null(), null_mut(), RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN);
}

// ------------------------------------------------------------------ measures

/// What a header bar holds, from the right edge: which buttons, and where each
/// begins. 32 pixels wide, 8 between them and at the edge, as in COSMIC.
fn buttons(w: i32, scale: f32, kinds: &[Button]) -> Vec<(Button, i32, i32)> {
    let px = |v: f32| (v * scale).round() as i32;
    let n = kinds.len() as i32;
    kinds.iter().enumerate().map(|(i, k)| {
        let right = w - px(8.0) - (n - 1 - i as i32) * px(40.0);
        (*k, right - px(32.0), right)
    }).filter(|b| b.1 > 0).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Button {
    Minimise,
    Maximise,
    Restore,
    Close,
}

/// The shapes of COSMIC's symbolic icons in their box of 16: corner points.
fn outlines(b: Button) -> Vec<Vec<(f32, f32)>> {
    match b {
        Button::Minimise => vec![vec![(4.0, 10.0), (12.0, 10.0), (12.0, 12.0), (4.0, 12.0)]],
        Button::Maximise => {
            let a = vec![(4.0, 12.0), (8.0, 12.0), (6.5, 10.5), (7.8, 9.15), (8.0, 8.7), (7.8, 8.2), (7.3, 8.0), (6.85, 8.2), (5.5, 9.5), (4.0, 8.0)];
            let b = a.iter().map(|p| (16.0 - p.0, 16.0 - p.1)).collect();
            vec![a, b]
        }
        Button::Restore => {
            let a = vec![(8.0, 8.0), (4.0, 8.0), (5.5, 9.5), (4.2, 10.85), (4.0, 11.3), (4.2, 11.8), (4.7, 12.0), (5.15, 11.8), (6.5, 10.5), (8.0, 12.0)];
            let b = a.iter().map(|p| (16.0 - p.0, 16.0 - p.1)).collect();
            vec![a, b]
        }
        Button::Close => {
            let a = vec![(4.0, 5.0), (4.3, 4.3), (5.0, 4.0), (5.7, 4.3), (11.7, 10.3), (12.0, 11.0), (11.7, 11.7), (11.0, 12.0), (10.3, 11.7), (4.3, 5.7)];
            let b = a.iter().map(|p| (16.0 - p.0, p.1)).collect();
            vec![a, b]
        }
    }
}

fn within(p: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut inside = false;
    let mut j = p.len() - 1;
    for i in 0..p.len() {
        let (a, b) = (p[i], p[j]);
        if (a.1 > y) != (b.1 > y) && x < (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// How much of a pixel lies within a rounded rectangle of `w` x `h` (0..1).
fn cover(x: i32, y: i32, w: i32, h: i32, inset: f32, r: f32) -> f32 {
    let (hw, hh) = (w as f32 / 2.0 - inset, h as f32 / 2.0 - inset);
    let (px, py) = ((x as f32 + 0.5 - w as f32 / 2.0).abs(), (y as f32 + 0.5 - h as f32 / 2.0).abs());
    let (dx, dy) = (px - hw + r, py - hh + r);
    let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
    (0.5 - d).clamp(0.0, 1.0)
}

/// Premultiplied, as layered windows want it.
fn see(c: u32, a: f32) -> u32 {
    let k = |s: u32| ((c >> s & 255) as f32 * a).round() as u32;
    ((a * 255.0).round() as u32) << 24 | k(16) << 16 | k(8) << 8 | k(0)
}

/// (title bar, its edge, text, text of a window that isn't in front, under the pointer, pressed)
fn colours(c: &Palette) -> [u32; 6] {
    [c.bg, c.line, c.text, c.dim, mix(c.bg, c.text, if c.dark { 0.15 } else { 0.12 }), mix(c.bg, c.text, if c.dark { 0.23 } else { 0.21 })]
}

/// A pixel of a round corner. `c`: how much of it the window covers; `line`:
/// how much the window without its edge does; `paper`: what is behind.
/// None: nothing is drawn there, the window shows.
fn corner_pixel(c: f32, line: f32, edge: u32, body: Option<u32>, paper: u32) -> Option<u32> {
    if c >= 1.0 && line >= 1.0 {
        return body.map(|b| 0xff00_0000 | b);
    }
    match body {
        Some(b) => Some(0xff00_0000 | mix(paper, mix(edge, b, line), c)),
        // Over the program's own picture: the edge, and the desktop outside.
        None => {
            let rim = (c - line).max(0.0);
            let a = (1.0 - c) + rim;
            (a > 0.0).then(|| see(mix(paper, edge, rim / a), a))
        }
    }
}

// ------------------------------------------------------------------ pictures

struct Pic {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Pic {
    unsafe fn new(w: i32, h: i32) -> Option<Pic> {
        let dc = CreateCompatibleDC(null_mut());
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut bits: *mut c_void = null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        Some(Pic { dc, bmp, old: SelectObject(dc, bmp), bits: bits as *mut u32, w, h })
    }

    fn px(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    unsafe fn show(&self, on: HWND) {
        let (size, src) = (SIZE { cx: self.w, cy: self.h }, POINT { x: 0, y: 0 });
        let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: 1 };
        UpdateLayeredWindow(on, null_mut(), null(), &size, self.dc, &src, 0, &blend, ULW_ALPHA);
    }
}

impl Drop for Pic {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

/// The font of the headings; a number for `Look`.
static FONT: Mutex<(u32, String)> = Mutex::new((0, String::new()));

pub fn set_font(name: &str) -> u32 {
    let mut f = FONT.lock().unwrap_or_else(|p| p.into_inner());
    if f.1 != name {
        *f = (f.0 + 1, name.to_string());
    }
    f.0
}

/// COSMIC's heading: Open Sans (or what was chosen), half bold, 14 pixels. (Made once for each size.)
unsafe fn font(px: i32, which: u32) -> HFONT {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let f: &[u8] = include_bytes!("../../assets/fonts/OpenSans-Semibold.ttf");
        let mut n = 0u32;
        AddFontMemResourceEx(f.as_ptr() as *const c_void, f.len() as u32, null(), &mut n as *mut u32); // (written to)
    });
    thread_local!(static FONTS: RefCell<HashMap<(i32, u32), isize>> = RefCell::new(HashMap::new()));
    if let Some(f) = FONTS.with(|f| f.borrow().get(&(px, which)).copied()) {
        return f as HFONT;
    }
    let chosen = FONT.lock().unwrap_or_else(|p| p.into_inner()).1.clone();
    let usual = chosen.is_empty() || chosen == crate::config::FONT;
    let name = win::wide(if usual { "Open Sans Semibold" } else { &chosen });
    let f = CreateFontW(-px, 0, 0, 0, if usual { 0 } else { 600 }, 0, 0, 0, 1, 0, 0, ANTIALIASED_QUALITY as u32, 0, name.as_ptr());
    FONTS.with(|k| k.borrow_mut().insert((px, which), f as isize));
    f
}

// ------------------------------------------------------------------ what is there

/// Where the window is, and its title bar.
#[derive(Clone, Copy, PartialEq, Debug)]
struct At {
    r: [i32; 4],
    /// Height of the title bar Windows draws; 0: the program draws its own.
    bar: i32,
    zoomed: bool,
    scale: f32,
}

unsafe fn cloaked(h: HWND) -> bool {
    let mut c = 0u32;
    DwmGetWindowAttribute(h, 14, &mut c as *mut u32 as *mut c_void, 4) == 0 && c != 0
}

unsafe fn measure(h: HWND) -> Option<At> {
    if IsWindowVisible(h) == 0 || IsIconic(h) != 0 || cloaked(h) {
        return None;
    }
    // A tab of a stack that isn't the one in front.
    if hint::behind_in_stack(h as isize) {
        return None;
    }
    let mut r = tiling::visible(h as isize);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
    let (m, work) = (mi.rcMonitor, mi.rcWork);
    if r[0] <= m.left && r[1] <= m.top && r[2] >= m.right && r[3] >= m.bottom && IsZoomed(h) == 0 {
        return None; // full screen
    }
    let zoomed = IsZoomed(h) != 0;
    if zoomed {
        r = [r[0].max(work.left), r[1].max(work.top), r[2].min(work.right), r[3].min(work.bottom)];
    }
    if r[2] - r[0] < 60 || r[3] - r[1] < 40 {
        return None;
    }
    let (style, ex) = (GetWindowLongW(h, GWL_STYLE) as u32, GetWindowLongW(h, GWL_EXSTYLE) as u32);
    let scale = hint::scale_at(h);
    let mut bar = 0;
    if style & WS_CAPTION == WS_CAPTION && ex & (WS_EX_TOOLWINDOW | WS_EX_CONTEXTHELP) == 0 {
        let mut c: RECT = std::mem::zeroed();
        GetClientRect(h, &mut c);
        let mut p = POINT { x: 0, y: 0 };
        ClientToScreen(h, &mut p);
        // (A menu belongs to neither: it is under the title bar.)
        let mut mb: MENUBARINFO = std::mem::zeroed();
        mb.cbSize = std::mem::size_of::<MENUBARINFO>() as u32;
        if style & WS_CHILD == 0 && !GetMenu(h).is_null() {
            let known = GetMenuBarInfo(h, OBJID_MENU, 0, &mut mb) != 0 && mb.rcBar.bottom > mb.rcBar.top && mb.rcBar.top > r[1];
            p.y = p.y.min(if known { mb.rcBar.top } else { p.y - (20.0 * scale) as i32 });
        }
        let high = p.y - r[1];
        if high >= (16.0 * scale) as i32 && high <= (60.0 * scale) as i32 {
            bar = high;
        }
    }
    Some(At { r, bar, zoomed, scale })
}

/// What the desktop shows at these places, if nothing lies between it and the
/// window. (The corners of the window, each a square of `n` pixels.)
unsafe fn papers(h: HWND, r: [i32; 4], n: i32) -> [Option<Vec<u32>>; 4] {
    // (Looked for now and then only: next to Explorer there is none.)
    thread_local!(static DESK: RefCell<(HWND, Option<std::time::Instant>)> = const { RefCell::new((null_mut(), None)) });
    let desk = DESK.with(|d| {
        let mut d = d.borrow_mut();
        if IsWindow(d.0) == 0 && d.1.is_none_or(|t| t.elapsed().as_secs() >= 3) {
            *d = (win::find_window(super::desktop::TITLE).unwrap_or(0) as HWND, Some(std::time::Instant::now()));
        }
        d.0
    });
    let mut out = [None, None, None, None];
    if desk.is_null() || IsWindowVisible(desk) == 0 {
        return out;
    }
    // (Each monitor but the main one has a window of its own for its wallpaper.)
    let desk = super::desktop::at((r[0] + r[2]) / 2, (r[1] + r[3]) / 2).map_or(desk, |h| h as HWND);
    let squares = [(r[0], r[1]), (r[2] - n, r[1]), (r[0], r[3] - n), (r[2] - n, r[3] - n)];
    let mut free = [true; 4];
    let mut w = GetWindow(h, GW_HWNDNEXT);
    for _ in 0..2000 {
        if w.is_null() || w == desk {
            break;
        }
        let ex = GetWindowLongW(w, GWL_EXSTYLE) as u32;
        let through = ex & WS_EX_TRANSPARENT != 0 && ex & WS_EX_LAYERED != 0;
        if IsWindowVisible(w) != 0 && IsIconic(w) == 0 && !through && !hint::is_ours(w as isize) && !cloaked(w) {
            let v = tiling::visible(w as isize);
            for (k, s) in squares.iter().enumerate() {
                if v[0] < s.0 + n && v[2] > s.0 && v[1] < s.1 + n && v[3] > s.1 {
                    free[k] = false;
                }
            }
        }
        w = GetWindow(w, GW_HWNDNEXT);
    }
    let mut d: RECT = std::mem::zeroed();
    GetWindowRect(desk, &mut d);
    let from = GetDC(desk);
    if let Some(mut pic) = Pic::new(n, n).filter(|_| !from.is_null()) {
        for (k, s) in squares.iter().enumerate() {
            if free[k] && s.0 >= d.left && s.1 >= d.top && s.0 + n <= d.right && s.1 + n <= d.bottom {
                BitBlt(pic.dc, 0, 0, n, n, from, s.0 - d.left, s.1 - d.top, SRCCOPY);
                GdiFlush();
                out[k] = Some(pic.px().iter().map(|p| p & 0xff_ffff).collect());
            }
        }
    }
    if !from.is_null() {
        ReleaseDC(desk, from);
    }
    out
}

// ------------------------------------------------------------------ the pieces

/// What a piece was last drawn from.
#[derive(PartialEq)]
struct Drawn {
    size: (i32, i32),
    bar: i32,
    title: String,
    active: bool,
    look: Look,
    papers: Vec<Option<Vec<u32>>>,
    kinds: Vec<Button>,
    hot: i32,
    down: bool,
}

impl Drawn {
    /// Only what is behind the corners may be different.
    fn same_but_for_papers(&self, o: &Drawn) -> bool {
        (self.size, self.bar, self.active, self.look, self.hot, self.down) == (o.size, o.bar, o.active, o.look, o.hot, o.down)
            && self.title == o.title
            && self.kinds == o.kinds
            && self.papers.len() == o.papers.len()
    }
}

#[derive(Default)]
struct Deco {
    pictures: [Option<Kept>; 2],
    head: HWND_,
    foot: HWND_,
    pane: HWND_,
    drawn: Option<Drawn>,
    feet: Option<Drawn>,
    at: Option<At>,
    /// The button under the pointer (-1: none), and whether it is pressed.
    hot: i32,
    down: bool,
    glass: u8,
    /// Its size when it wasn't maximised.
    normal: (i32, i32),
}

/// (So that `Deco` has a default.)
type HWND_ = isize;

thread_local! {
    static DECOS: RefCell<HashMap<isize, Deco>> = RefCell::new(HashMap::new());
}

unsafe fn piece(class: &str, ex: u32) -> HWND_ {
    let class = win::wide(class);
    let h = CreateWindowExW(ex | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), null(), WS_POPUP, 0, 0, 1, 1, null_mut(), null_mut(), GetModuleHandleW(null()), null());
    hint::ours(h as isize, true);
    h as HWND_
}

unsafe fn drop_piece(h: &mut HWND_) {
    if *h != 0 {
        hint::ours(*h, false);
        DestroyWindow(*h as HWND);
        *h = 0;
    }
}

unsafe fn hide(h: HWND_) {
    if h != 0 && IsWindowVisible(h as HWND) != 0 {
        ShowWindow(h as HWND, SW_HIDE);
    }
}

fn kinds(h: HWND, zoomed: bool) -> Vec<Button> {
    let style = unsafe { GetWindowLongW(h, GWL_STYLE) } as u32;
    let mut k = Vec::new();
    if style & WS_MINIMIZEBOX != 0 {
        k.push(Button::Minimise);
    }
    if style & WS_MAXIMIZEBOX != 0 {
        k.push(if zoomed { Button::Restore } else { Button::Maximise });
    }
    k.push(Button::Close);
    k
}

/// A picture that is shown, and what its corners were before anything was
/// drawn there: while the window moves only they are drawn again.
struct Kept {
    pic: Pic,
    corners: Vec<Vec<u32>>,
}

/// Corner `k` of a picture, `n` pixels wide and high: where each pixel is in it.
fn square(w: i32, h: i32, k: usize, n: i32) -> impl Iterator<Item = Option<usize>> {
    let (left, top) = (k.is_multiple_of(2), k < 2);
    (0..n * n).map(move |i| {
        let (x, y) = (i % n, i / n);
        let (x, y) = (if left { x } else { w - n + x }, if top { y } else { h - n + y });
        (x >= 0 && y >= 0 && x < w && y < h).then(|| (y * w + x) as usize)
    })
}

/// Draw it: all of it, or only the corners when nothing else is different.
unsafe fn draw(on: HWND, kept: &mut Option<Kept>, was: Option<&Drawn>, d: &Drawn, scale: f32, n: i32) {
    let same = was.is_some_and(|w| w.same_but_for_papers(d));
    if !same || kept.is_none() {
        *kept = body(d, scale, n);
    }
    let Some(k) = kept else { return };
    let (w, h) = d.size;
    let edge = colours(&d.look.colours)[1];
    for (i, (paper, before)) in d.papers.iter().zip(&k.corners).enumerate() {
        let px = k.pic.px();
        square(w, h, i, n).zip(before).for_each(|(at, v)| {
            if let Some(at) = at {
                px[at] = *v;
            }
        });
        corner(px, w, h, i, n, d.look.radius * scale, edge, d.bar > 0, paper.as_deref());
    }
    k.pic.show(on);
}

/// The header bar without its corners; of a program with its own: nothing.
unsafe fn body(d: &Drawn, scale: f32, n: i32) -> Option<Kept> {
    let (w, h) = d.size;
    let mut pic = Pic::new(w, h)?;
    let [bar, edge, text, dim, hover, pressed] = colours(&d.look.colours);
    // (The buttons of the window in front are in the accent colour, as COSMIC's.)
    let (ink, sign) = if d.active { (text, d.look.colours.accent) } else { (dim, dim) };
    if d.bar > 0 {
        pic.px().fill(bar);
        // ---- the title, between the buttons, in the middle of the window
        let b = buttons(w, scale, &d.kinds);
        let side = b.first().map_or(0, |b| w - b.1) + (8.0 * scale) as i32;
        let (from, to) = if w - 2 * side > (80.0 * scale) as i32 { (side, w - side) } else { ((12.0 * scale) as i32, w - side) };
        if to > from && !d.title.is_empty() {
            let f = font((14.0 * scale).round() as i32, d.look.font);
            let old = SelectObject(pic.dc, f);
            SetBkMode(pic.dc, TRANSPARENT as _);
            SetTextColor(pic.dc, (ink & 255) << 16 | ink & 0xff00 | ink >> 16);
            let t: Vec<u16> = d.title.encode_utf16().take(400).collect();
            let mut r = RECT { left: from, top: 0, right: to, bottom: h };
            DrawTextW(pic.dc, t.as_ptr(), t.len() as i32, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
            GdiFlush();
            SelectObject(pic.dc, old);
        }
        // ---- the buttons
        let px = pic.px();
        for (i, (kind, x0, x1)) in b.iter().enumerate() {
            let side = x1 - x0;
            let y0 = (h - side) / 2;
            if d.hot == i as i32 {
                let c = if d.down { pressed } else { hover };
                for y in y0.max(0)..(y0 + side).min(h) {
                    for x in *x0..*x1 {
                        let a = cover(x - x0, y - y0, side, side, 0.0, if d.look.radius < 4.0 { 2.0 } else { side as f32 / 2.0 });
                        let p = &mut px[(y * w + x) as usize];
                        *p = mix(*p, c, a);
                    }
                }
            }
            let size = (16.0 * scale).round() as i32;
            let (ix, iy) = (x0 + (side - size) / 2, (h - size) / 2);
            let shapes = outlines(*kind);
            for y in 0..size {
                for x in 0..size {
                    let mut n = 0;
                    for k in 0..16 {
                        let at = |v: i32, k: i32| (v as f32 + (k as f32 + 0.5) / 4.0) * 16.0 / size as f32;
                        let (u, v) = (at(x, k % 4), at(y, k / 4));
                        n += shapes.iter().any(|s| within(s, u, v)) as i32;
                    }
                    if n > 0 && iy + y >= 0 && iy + y < h {
                        let p = &mut px[((iy + y) * w + ix + x) as usize];
                        *p = mix(*p, sign, n as f32 / 16.0);
                    }
                }
            }
        }
        for p in px.iter_mut() {
            *p |= 0xff00_0000;
        }
    } else {
        pic.px().fill(0);
    }
    let px = pic.px();
    if n > 0 && d.bar > 0 {
        px[n as usize..(w - n).max(n) as usize].fill(0xff00_0000 | edge);
        for y in n..h {
            px[(y * w) as usize] = 0xff00_0000 | edge;
            px[(y * w + w - 1) as usize] = 0xff00_0000 | edge;
        }
    }
    let corners = (0..d.papers.len()).map(|k| square(w, h, k, n).map(|at| at.map_or(0, |at| px[at])).collect()).collect();
    Some(Kept { pic, corners })
}

/// Corner `k` (0 and 1 above, 2 and 3 below) into a picture as wide as the window.
#[allow(clippy::too_many_arguments)]
fn corner(px: &mut [u32], w: i32, h: i32, k: usize, n: i32, r: f32, edge: u32, bar: bool, paper: Option<&[u32]>) {
    let (left, top) = (k.is_multiple_of(2), k < 2);
    // Without a picture of what is behind: as round as Windows cuts it.
    let round = if paper.is_some() { r } else { hint::corner() * r / 12.0 };
    for y in 0..n {
        for x in 0..n {
            let (vx, vy) = (if left { x } else { w - n + x }, if top { y } else { h - n + y });
            if vx < 0 || vy < 0 || vx >= w || vy >= h {
                continue;
            }
            // In a window so large that the other corners are far away.
            let (bx, by) = (if left { x } else { 4 * n - n + x }, if top { y } else { 4 * n - n + y });
            let c = cover(bx, by, 4 * n, 4 * n, 0.0, round);
            let line = cover(bx, by, 4 * n, 4 * n, 1.0, (round - 1.0).max(0.0));
            let p = &mut px[(vy * w + vx) as usize];
            match paper {
                // (Of a header bar what is there already: a button may be lit.)
                Some(paper) => *p = corner_pixel(c, line, edge, bar.then_some(*p & 0xff_ffff), paper[(y * n + x) as usize]).unwrap_or(0),
                None if bar => *p = see(mix(edge, *p & 0xff_ffff, line), c),
                None => {}
            }
        }
    }
}

/// Over its window, whatever else of Delfin's is there too.
unsafe fn put_above(piece: HWND, h: HWND, x: i32, y: i32) {
    let mut above = GetWindow(h, GW_HWNDPREV);
    let mut there = false;
    while !above.is_null() && hint::is_ours(above as isize) {
        there |= above == piece;
        above = GetWindow(above, GW_HWNDPREV);
    }
    let mut now: RECT = std::mem::zeroed();
    GetWindowRect(piece, &mut now);
    let shown = IsWindowVisible(piece) != 0;
    if there && shown && (now.left, now.top) == (x, y) {
        return;
    }
    let flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
    if there && shown {
        SetWindowPos(piece, null_mut(), x, y, 0, 0, flags | SWP_NOZORDER);
    } else {
        hint::put_over(piece, h, x, y, flags);
    }
}

/// One window: make, draw, move or hide what belongs to it.
unsafe fn look_after(h: isize, look: &Look, front: isize) {
    let hw = h as HWND;
    let at = measure(hw);
    DECOS.with(|all| {
        let mut all = all.borrow_mut();
        let d = all.entry(h).or_insert_with(|| Deco { hot: -1, ..Default::default() });
        glass(d, hw, look, at);
        d.at = at;
        if at.is_some_and(|a| !a.zoomed) {
            d.normal = win::rect_of(h).map_or((0, 0), |r| (r[2] - r[0], r[3] - r[1]));
        }
        let Some(at) = at else {
            [d.head, d.foot].into_iter().for_each(|p| hide(p));
            (d.drawn, d.feet, d.pictures) = (None, None, [None, None]);
            (d.hot, d.down) = (-1, false);
            return;
        };
        let (w, high) = (at.r[2] - at.r[0], at.r[3] - at.r[1]);
        let round = look.radius > 0.0 && !at.zoomed;
        let n = if round { ((look.radius * at.scale).ceil() as i32 + 1).min(w / 2).min(high / 4) } else { 0 };
        let bar = if look.header { at.bar } else { 0 };
        let stacked = hint::stack_front(h);
        let mut behind = if n > 0 { papers(hw, at.r, n) } else { [None, None, None, None] };
        // ---- above
        let size = (w, if bar > 0 { bar } else { n });
        if bar > 0 || n > 0 && !stacked {
            if d.head == 0 {
                d.head = piece("DelfinHeader", WS_EX_LAYERED);
                PIECES.lock().unwrap_or_else(|p| p.into_inner()).push((d.head, h));
                d.drawn = None;
            }
            let ex = GetWindowLongPtrW(d.head as HWND, GWL_EXSTYLE);
            let through = if bar > 0 { ex & !(WS_EX_TRANSPARENT as isize) } else { ex | WS_EX_TRANSPARENT as isize };
            if through != ex {
                SetWindowLongPtrW(d.head as HWND, GWL_EXSTYLE, through);
            }
            let papers = if stacked { Vec::new() } else { vec![behind[0].take(), behind[1].take()] };
            let new = Drawn {
                size,
                bar,
                title: if bar > 0 { win::window_title(h) } else { String::new() },
                active: front == h,
                look: *look,
                papers,
                kinds: kinds(hw, at.zoomed),
                hot: d.hot,
                down: d.down,
            };
            if d.drawn.as_ref() != Some(&new) {
                draw(d.head as HWND, &mut d.pictures[0], d.drawn.as_ref(), &new, at.scale, n);
                d.drawn = Some(new);
            }
            put_above(d.head as HWND, hw, at.r[0], at.r[1]);
        } else {
            hide(d.head);
        }
        // ---- below
        if n > 0 && (behind[2].is_some() || behind[3].is_some()) {
            if d.foot == 0 {
                d.foot = piece("DelfinHeader", WS_EX_LAYERED | WS_EX_TRANSPARENT);
                d.feet = None;
            }
            let new = Drawn { size: (w, n), bar: 0, title: String::new(), active: false, look: *look, papers: vec![None, None, behind[2].take(), behind[3].take()], kinds: Vec::new(), hot: -1, down: false };
            if d.feet.as_ref() != Some(&new) {
                draw(d.foot as HWND, &mut d.pictures[1], d.feet.as_ref(), &new, at.scale, n);
                d.feet = Some(new);
            }
            put_above(d.foot as HWND, hw, at.r[0], at.r[3] - n);
        } else {
            hide(d.foot);
        }
        let mut headed = HEADED.lock().unwrap_or_else(|p| p.into_inner());
        headed.retain(|x| *x != h);
        if bar > 0 {
            headed.push(h);
        }
    });
}

// ------------------------------------------------------------------ glass

/// How much of the window itself is left (0..255) at so many percent.
fn alpha(percent: u8) -> u8 {
    255 - (percent.min(60) as u32 * 255 / 100) as u8
}

unsafe fn glass(d: &mut Deco, h: HWND, look: &Look, at: Option<At>) {
    if look.glass == 0 && d.glass == 0 {
        return;
    }
    let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
    let mark = win::wide(MARK);
    let marked = !GetPropW(h, mark.as_ptr()).is_null();
    // Not: full-screen and maximised ones, and those that are see-through by themselves.
    let wants = look.glass > 0 && at.is_some_and(|a| !a.zoomed) && (marked || ex & WS_EX_LAYERED as isize == 0) && !hint::stack_front(h as isize);
    if !wants {
        // (A minimised one stays as it is.)
        if at.is_some() || look.glass == 0 {
            opaque(h);
            d.glass = 0;
        }
        return hide(d.pane);
    }
    let Some(at) = at else { return };
    if d.pane == 0 {
        d.pane = piece("DelfinPane", WS_EX_TRANSPARENT);
        frosted(d.pane as HWND, look.colours.bg);
    }
    let r = at.r;
    let pane = d.pane as HWND;
    let mut now: RECT = std::mem::zeroed();
    GetWindowRect(pane, &mut now);
    if [now.left, now.top, now.right, now.bottom] != r || GetWindow(h, GW_HWNDNEXT) != pane || IsWindowVisible(pane) == 0 {
        SetWindowPos(pane, h, r[0], r[1], r[2] - r[0], r[3] - r[1], SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    if d.glass != look.glass || !marked {
        // (Only once the pane is there: nothing sharp shines through.)
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_LAYERED as isize);
        if SetLayeredWindowAttributes(h, 0, alpha(look.glass), LWA_ALPHA) != 0 {
            SetPropW(h, mark.as_ptr(), 1 as _);
            d.glass = look.glass;
        }
    }
}

#[repr(C)]
struct Accent {
    state: u32,
    flags: u32,
    colour: u32,
    animation: u32,
}

#[repr(C)]
struct Composition {
    what: u32,
    data: *mut c_void,
    size: usize,
}

static BLURS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Windows blurs what is behind this window of ours. Where it can't, the
/// window shows the blurred wallpaper.
unsafe fn frosted(pane: HWND, bg: u32) {
    let corners = if hint::corner() > 0.0 { 2u32 } else { 1 };
    DwmSetWindowAttribute(pane, 33, &corners as *const u32 as *const c_void, 4);
    let lib = GetModuleHandleW(win::wide("user32.dll").as_ptr());
    let Some(f) = GetProcAddress(lib, c"SetWindowCompositionAttribute".as_ptr() as *const u8) else { return };
    let f: unsafe extern "system" fn(HWND, *mut Composition) -> i32 = std::mem::transmute(f);
    let mut a = Accent { state: 4 /* acrylic */, flags: 0, colour: 0x8000_0000 | (bg & 255) << 16 | bg & 0xff00 | bg >> 16, animation: 0 };
    let mut c = Composition { what: 19, data: &mut a as *mut Accent as *mut c_void, size: std::mem::size_of::<Accent>() };
    BLURS.store(f(pane, &mut c) != 0, Ordering::Relaxed);
}

unsafe extern "system" fn pane_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_ERASEBKGND {
        return 1;
    }
    if m == WM_PAINT {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(h, &mut ps);
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(h, &mut r);
        let (w, hh) = (r.right - r.left, r.bottom - r.top);
        if BLURS.load(Ordering::Relaxed) {
            PatBlt(dc, 0, 0, w, hh, BLACKNESS); // (black is nothing to the compositor)
        } else {
            // (Looked at again every three seconds: another wallpaper.)
            type Paper = (crate::frost::Source, std::time::Instant, i32, i32, Vec<u32>);
            thread_local!(static PAPER: RefCell<HashMap<(i32, i32), Paper>> = RefCell::new(HashMap::new()));
            PAPER.with(|p| {
                let mut p = p.borrow_mut();
                let (x, y) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
                let m = crate::frost::monitor(x, y);
                let key = (m.left, m.top);
                if p.get(&key).is_none_or(|k| k.1.elapsed().as_secs() >= 3) {
                    let now = crate::frost::source_at(x, y);
                    match p.get_mut(&key).filter(|k| k.0 == now) {
                        Some(k) => k.1 = std::time::Instant::now(),
                        None => {
                            let i = crate::frost::make(&now);
                            let px = i.pixels().map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect();
                            p.insert(key, (now, std::time::Instant::now(), i.width() as i32, i.height() as i32, px));
                        }
                    }
                }
                let Some((_, _, pw, ph, px)) = p.get(&key) else { return };
                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                bi.bmiHeader.biWidth = *pw;
                bi.bmiHeader.biHeight = -*ph;
                bi.bmiHeader.biPlanes = 1;
                bi.bmiHeader.biBitCount = 32;
                SetStretchBltMode(dc, HALFTONE);
                StretchDIBits(dc, m.left - r.left, m.top - r.top, m.right - m.left, m.bottom - m.top, 0, 0, *pw, *ph, px.as_ptr() as *const c_void, &bi, DIB_RGB_COLORS, SRCCOPY);
            });
        }
        EndPaint(h, &ps);
        return 0;
    }
    if m == WM_WINDOWPOSCHANGED {
        InvalidateRect(h, null(), 0);
    }
    DefWindowProcW(h, m, w, l)
}

// ------------------------------------------------------------------ the mouse on a header bar

fn owner_of(head: HWND) -> Option<isize> {
    DECOS.with(|d| d.try_borrow().ok()?.iter().find(|(_, d)| d.head == head as isize).map(|(h, _)| *h))
}

/// What is at that place: a button, an edge to resize at (Windows' number), or the bar.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Button(usize, Button),
    Edge(u32),
    Bar,
}

fn part(w: i32, scale: f32, kinds: &[Button], sizes: bool, x: i32, y: i32) -> Part {
    if sizes && y < (4.0 * scale) as i32 {
        let side = (12.0 * scale) as i32;
        return Part::Edge(if x < side { 4 } else if x >= w - side { 5 } else { 3 });
    }
    match buttons(w, scale, kinds).iter().enumerate().find(|(_, b)| x >= b.1 && x < b.2) {
        Some((i, b)) => Part::Button(i, b.0),
        None => Part::Bar,
    }
}

/// A window that is being moved, or resized at its upper edge. Delfin does it
/// itself: the loop Windows has for that wants the button to have been pressed
/// on a window of the program's own.
struct Drag {
    h: HWND,
    from: POINT,
    rect: RECT,
    /// 0: moved; else Windows' number of the edge.
    edge: u32,
    moved: bool,
}

thread_local! {
    static DRAG: RefCell<Option<Drag>> = const { RefCell::new(None) };
}

unsafe fn grab(h: HWND, edge: u32) {
    let mut from = POINT { x: 0, y: 0 };
    GetCursorPos(&mut from);
    let mut rect: RECT = std::mem::zeroed();
    GetWindowRect(h, &mut rect);
    DRAG.with(|d| *d.borrow_mut() = Some(Drag { h, from, rect, edge, moved: false }));
}

/// A maximised window of this size, pulled down: where it is under the pointer
/// then (as far along its title bar as before).
fn pulled_down(big: [i32; 4], size: (i32, i32), p: (i32, i32)) -> [i32; 4] {
    let along = (p.0 - big[0]) as f32 / (big[2] - big[0]).max(1) as f32;
    let x = p.0 - (size.0 as f32 * along).round() as i32;
    let y = big[1];
    [x, y, x + size.0, y + size.1]
}

/// The pointer moved. False: nothing is being dragged.
unsafe fn drag() -> bool {
    DRAG.with(|d| {
        let Ok(mut d) = d.try_borrow_mut() else { return true };
        let Some(d) = d.as_mut() else { return false };
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        if !d.moved {
            if (p.x - d.from.x).abs() + (p.y - d.from.y).abs() <= 4 {
                return true;
            }
            d.moved = true;
            if IsZoomed(d.h) != 0 {
                let mut w: WINDOWPLACEMENT = std::mem::zeroed();
                w.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                GetWindowPlacement(d.h, &mut w);
                let n = w.rcNormalPosition;
                let big = [d.rect.left, d.rect.top, d.rect.right, d.rect.bottom];
                let mut size = (n.right - n.left, n.bottom - n.top);
                if size.0 >= big[2] - big[0] || size.0 <= 0 {
                    // (Not known to Windows: as it was last seen.)
                    size = DECOS.with(|x| x.borrow().get(&(d.h as isize)).map(|x| x.normal)).filter(|n| n.0 > 0).unwrap_or(((big[2] - big[0]) * 2 / 3, (big[3] - big[1]) * 2 / 3));
                }
                let r = pulled_down(big, size, (d.from.x, d.from.y));
                d.rect = RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] };
                ShowWindowAsync(d.h, SW_RESTORE);
            }
            super::snap::move_size(0x000A, d.h);
        }
        let (dx, dy) = (p.x - d.from.x, p.y - d.from.y);
        let mut r = d.rect;
        match d.edge {
            0 => {
                // (Its title bar never goes under the panel: nobody could pull it out again.)
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut mi);
                let dy = dy.max(mi.rcWork.top - r.top);
                (r.left, r.top, r.right, r.bottom) = (r.left + dx, r.top + dy, r.right + dx, r.bottom + dy);
            }
            e => {
                r.top = (r.top + dy).min(r.bottom - 60);
                if e == 4 {
                    r.left = (r.left + dx).min(r.right - 120);
                }
                if e == 5 {
                    r.right = (r.right + dx).max(r.left + 120);
                }
            }
        }
        SetWindowPos(d.h, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        true
    })
}

unsafe fn let_go() {
    if let Some(d) = DRAG.with(|d| d.borrow_mut().take()).filter(|d| d.moved) {
        super::snap::move_size(0x000B, d.h);
        // (Its last step may still be on its way.)
        let me = THREAD.load(Ordering::Relaxed);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(80));
            PostThreadMessageW(me, WM_APP, 0, 0);
        });
    }
}

/// The window whose header bar this is (or the window itself).
pub fn belongs_to(h: isize) -> isize {
    PIECES.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|x| x.0 == h).map_or(h, |x| x.1)
}

unsafe extern "system" fn head_proc(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
    const LEAVE: u32 = 0x02A3;
    if m == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE as LRESULT;
    }
    let mouse = matches!(m, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONUP | WM_MBUTTONUP | LEAVE | WM_SETCURSOR | 0x0215);
    let Some(h) = owner_of(w).filter(|_| mouse) else { return DefWindowProcW(w, m, wp, lp) };
    let hw = h as HWND;
    let (x, y) = if m == WM_SETCURSOR {
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        ScreenToClient(w, &mut p);
        (p.x, p.y)
    } else {
        ((lp & 0xffff) as i16 as i32, (lp >> 16 & 0xffff) as i16 as i32)
    };
    let sizes = GetWindowLongW(hw, GWL_STYLE) as u32 & WS_THICKFRAME != 0;
    let Some((p, was)) = DECOS.with(|d| {
        let d = d.try_borrow().ok()?;
        let d = d.get(&h)?;
        let at = d.at?;
        Some((part(at.r[2] - at.r[0], at.scale, &d.drawn.as_ref()?.kinds, sizes && !at.zoomed, x, y), (d.hot, d.down)))
    }) else {
        return DefWindowProcW(w, m, wp, lp);
    };
    let over = if let Part::Button(i, _) = p { i as i32 } else { -1 };
    let light = |hot: i32, down: bool| {
        if was != (hot, down) {
            DECOS.with(|d| {
                if let Some(d) = d.borrow_mut().get_mut(&h) {
                    (d.hot, d.down) = (hot, down);
                }
            });
            refresh(h);
        }
    };
    let ask = |what: usize| PostMessageW(hw, WM_SYSCOMMAND, what, 0);
    match m {
        WM_SETCURSOR => {
            let c = match p {
                Part::Edge(4) => IDC_SIZENWSE,
                Part::Edge(5) => IDC_SIZENESW,
                Part::Edge(_) => IDC_SIZENS,
                _ => IDC_ARROW,
            };
            SetCursor(LoadCursorW(null_mut(), c));
            return 1;
        }
        WM_MOUSEMOVE if drag() => {}
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: w, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
            light(over, was.1 && over == was.0);
        }
        LEAVE => light(-1, false),
        WM_LBUTTONDOWN => match p {
            Part::Button(i, _) => light(i as i32, true),
            _ => {
                if GetForegroundWindow() != hw {
                    win::switch_to(h);
                }
                grab(hw, if let Part::Edge(e) = p { e } else { 0 });
                SetCapture(w);
            }
        },
        0x0215 /* WM_CAPTURECHANGED */ => let_go(),
        WM_LBUTTONUP if DRAG.with(|d| d.borrow().is_some()) => drop(ReleaseCapture()),
        WM_LBUTTONUP => {
            light(over, false);
            if let (Part::Button(i, b), true) = (p, was.1) {
                if was.0 == i as i32 {
                    match b {
                        Button::Minimise => win::minimize(h),
                        Button::Maximise => drop(ask(0xF030)),
                        Button::Restore => drop(ask(0xF120)),
                        Button::Close => drop(ask(0xF060)),
                    }
                }
            }
        }
        WM_LBUTTONDBLCLK => match p {
            Part::Bar => {
                let k = kinds(hw, IsZoomed(hw) != 0);
                if k.contains(&Button::Maximise) {
                    ask(0xF030);
                } else if k.contains(&Button::Restore) {
                    ask(0xF120);
                }
            }
            Part::Button(i, _) => light(i as i32, true),
            _ => {}
        },
        WM_RBUTTONUP => win::hook_send(win::Hotkey::WindowMenu(h)),
        _ => {}
    }
    0
}

// ------------------------------------------------------------------ the thread

fn wanted() -> (Option<Look>, Vec<isize>) {
    let w = WANTED.lock().unwrap_or_else(|p| p.into_inner());
    (w.look, w.windows.clone())
}

fn refresh(h: isize) {
    let look = {
        let w = WANTED.lock().unwrap_or_else(|p| p.into_inner());
        w.look.filter(|_| w.windows.contains(&h))
    };
    if let Some(look) = look {
        unsafe { look_after(h, &look, GetForegroundWindow() as isize) };
    }
}

unsafe fn all() {
    let (look, list) = wanted();
    let gone: Vec<isize> = DECOS.with(|d| d.borrow().keys().copied().filter(|h| look.is_none() || !list.contains(h) || IsWindow(*h as HWND) == 0).collect());
    for h in gone {
        if let Some(mut d) = DECOS.with(|d| d.borrow_mut().remove(&h)) {
            PIECES.lock().unwrap_or_else(|p| p.into_inner()).retain(|x| x.1 != h);
            [&mut d.head, &mut d.foot, &mut d.pane].into_iter().for_each(|p| drop_piece(p));
            opaque(h as HWND);
        }
        HEADED.lock().unwrap_or_else(|p| p.into_inner()).retain(|x| *x != h);
    }
    if let Some(look) = look {
        let front = GetForegroundWindow() as isize;
        for h in list {
            look_after(h, &look, front);
        }
    }
}

unsafe extern "system" fn event(_: HWINEVENTHOOK, e: u32, h: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object != 0 || h.is_null() || hint::is_ours(h as isize) {
        return;
    }
    match e {
        // (What lies over what may have changed.)
        EVENT_SYSTEM_FOREGROUND => all(),
        // (Menus and tooltips come and go in numbers: one look for all of them.)
        EVENT_SYSTEM_MINIMIZEEND | EVENT_OBJECT_SHOW | EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY => {
            if GetAncestor(h, GA_ROOT) == h || e == EVENT_OBJECT_DESTROY && DECOS.with(|d| d.try_borrow().is_ok_and(|d| d.contains_key(&(h as isize)))) {
                refresh(h as isize);
                PostThreadMessageW(THREAD.load(Ordering::Relaxed), WM_APP, 0, 0);
            }
        }
        _ => refresh(h as isize),
    }
}

unsafe fn run() {
    THREAD.store(windows_sys::Win32::System::Threading::GetCurrentThreadId(), Ordering::Relaxed);
    for (class, f) in [("DelfinHeader", head_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT), ("DelfinPane", pane_proc)] {
        let class = win::wide(class);
        let wc = WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(f), hInstance: GetModuleHandleW(null()), lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&wc);
    }
    undo_glass();
    const QUIET: u32 = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNTHREAD;
    for (from, to) in [(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND), (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE), (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE)] {
        SetWinEventHook(from, to, null_mut(), Some(event), 0, 0, QUIET);
    }
    all();
    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        if msg.hwnd.is_null() && msg.message == WM_APP {
            // (Many of them may have gathered: once is enough.)
            let mut more: MSG = std::mem::zeroed();
            while PeekMessageW(&mut more, -1isize as HWND, WM_APP, WM_APP, PM_REMOVE) != 0 {}
            all();
        }
        DispatchMessageW(&msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Button; 3] = [Button::Minimise, Button::Maximise, Button::Close];

    #[test]
    fn buttons_as_in_cosmic() {
        assert_eq!(buttons(500, 1.0, &ALL), [(Button::Minimise, 380, 412), (Button::Maximise, 420, 452), (Button::Close, 460, 492)]);
        assert_eq!(buttons(1000, 2.0, &ALL)[2], (Button::Close, 920, 984));
        assert_eq!(buttons(60, 1.0, &ALL).len(), 1, "no room for the others");
    }

    #[test]
    fn parts() {
        assert_eq!(part(500, 1.0, &ALL, true, 470, 15), Part::Button(2, Button::Close));
        assert_eq!(part(500, 1.0, &ALL, true, 200, 15), Part::Bar);
        assert_eq!(part(500, 1.0, &ALL, true, 200, 1), Part::Edge(3));
        assert_eq!(part(500, 1.0, &ALL, true, 2, 1), Part::Edge(4));
        assert_eq!(part(500, 1.0, &ALL, true, 499, 1), Part::Edge(5));
        assert_eq!(part(500, 1.0, &ALL, false, 200, 1), Part::Bar, "can't be resized");
    }

    #[test]
    fn corners() {
        // Outside: the desktop, whole. Inside a program that draws itself: nothing.
        assert_eq!(corner_pixel(0.0, 0.0, 0x444444, None, 0x123456), Some(0xff123456));
        assert_eq!(corner_pixel(1.0, 1.0, 0x444444, None, 0x123456), None);
        assert_eq!(corner_pixel(1.0, 1.0, 0x444444, Some(0x1b1b1b), 0), Some(0xff1b1b1b));
        // On the edge: its line.
        assert_eq!(corner_pixel(1.0, 0.0, 0x444444, None, 0x123456), Some(0xff444444));
        let mut px = vec![0u32; 100 * 13];
        corner(&mut px, 100, 13, 0, 13, 12.0, 0x444444, false, Some(&[0x0000ff; 169]));
        assert_eq!(px[0], 0xff0000ff);
        assert_eq!(px[12 * 100 + 12], 0);
        assert!(px.iter().skip(13).take(80).all(|p| *p == 0));
    }

    #[test]
    fn pulled_from_the_top() {
        // In the middle of the title bar before and after.
        assert_eq!(pulled_down([0, 32, 1920, 1000], (800, 600), (960, 40)), [560, 32, 1360, 632]);
        assert_eq!(pulled_down([0, 32, 1920, 1000], (800, 600), (0, 40))[0], 0);
    }

    #[test]
    fn see_through() {
        assert_eq!(alpha(0), 255);
        assert_eq!(alpha(10), 230);
        assert!(alpha(100) > 100, "never out of sight");
    }
}

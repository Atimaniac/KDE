//! `delfin.exe --screenshot`: freeze the screen, drag a rectangle, and that
//! part goes to the clipboard and to Pictures\Screenshots. Esc or the right
//! mouse button cancels. Plain Win32: nothing to wait for before it shows.
//!
//! Exit code: 0 taken, 1 cancelled, 2 failed.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[link(name = "user32")]
extern "system" {
    fn SetProcessDpiAwarenessContext(ctx: isize) -> i32;
    fn OpenClipboard(owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
}

#[link(name = "kernel32")]
extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    fn GlobalLock(mem: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(mem: *mut c_void) -> i32;
    fn GlobalFree(mem: *mut c_void) -> *mut c_void;
}

const CF_DIB: u32 = 8;

/// A top-down 32-bit picture in memory with its own DC.
struct Pic {
    dc: HDC,
    bits: *mut u32,
    w: i32,
    h: i32,
}

struct State {
    screen: Pic,
    dim: Pic,
    back: Pic,
    start: Option<(i32, i32)>,
    cur: (i32, i32),
    result: Option<RECT>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

unsafe fn pic(w: i32, h: i32) -> Option<Pic> {
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w;
    bi.bmiHeader.biHeight = -h;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    let mut bits: *mut c_void = null_mut();
    let dc = CreateCompatibleDC(null_mut());
    let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        return None;
    }
    SelectObject(dc, bmp);
    Some(Pic { dc, bits: bits as *mut u32, w, h })
}

fn sel_rect(a: (i32, i32), b: (i32, i32)) -> RECT {
    RECT { left: a.0.min(b.0), top: a.1.min(b.1), right: a.0.max(b.0), bottom: a.1.max(b.1) }
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    STATE.with(|s| {
        if let Some(st) = s.borrow().as_ref() {
            let (w, h) = (st.back.w, st.back.h);
            BitBlt(st.back.dc, 0, 0, w, h, st.dim.dc, 0, 0, SRCCOPY);
            if let Some(a) = st.start {
                let r = sel_rect(a, st.cur);
                BitBlt(st.back.dc, r.left, r.top, r.right - r.left, r.bottom - r.top, st.screen.dc, r.left, r.top, SRCCOPY);
                let brush = CreateSolidBrush(0x00f2c6bd); // the panel's lavender (BGR)
                let f = RECT { left: r.left - 2, top: r.top - 2, right: r.right + 2, bottom: r.bottom + 2 };
                FrameRect(st.back.dc, &f, brush);
                let f = RECT { left: r.left - 1, top: r.top - 1, right: r.right + 1, bottom: r.bottom + 1 };
                FrameRect(st.back.dc, &f, brush);
                DeleteObject(brush);
            }
            BitBlt(hdc, 0, 0, w, h, st.back.dc, 0, 0, SRCCOPY);
        }
    });
    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let at = ((lp & 0xffff) as i16 as i32, ((lp >> 16) & 0xffff) as i16 as i32);
    let with = |f: &mut dyn FnMut(&mut State)| {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                f(st);
            }
        })
    };
    match msg {
        WM_PAINT => {
            paint(hwnd);
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            with(&mut |st| {
                st.start = Some(at);
                st.cur = at;
            });
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        WM_MOUSEMOVE => {
            let mut dragging = false;
            with(&mut |st| {
                st.cur = (at.0.clamp(0, st.screen.w), at.1.clamp(0, st.screen.h));
                dragging = st.start.is_some();
            });
            if dragging {
                InvalidateRect(hwnd, null(), 0);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            let mut done = false;
            with(&mut |st| {
                if let Some(a) = st.start.take() {
                    let r = sel_rect(a, st.cur);
                    // A plain click selects nothing: keep waiting.
                    if r.right - r.left > 3 && r.bottom - r.top > 3 {
                        st.result = Some(r);
                        done = true;
                    }
                }
            });
            if done {
                DestroyWindow(hwnd);
            } else {
                InvalidateRect(hwnd, null(), 0);
            }
            return 0;
        }
        WM_RBUTTONUP => {
            DestroyWindow(hwnd);
            return 0;
        }
        WM_KEYDOWN if wp == 0x1B => {
            DestroyWindow(hwnd);
            return 0;
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// The selected part as rows of 0x00RRGGBB.
fn crop(st: &State, r: RECT) -> (usize, usize, Vec<u32>) {
    let (w, h) = ((r.right - r.left) as usize, (r.bottom - r.top) as usize);
    let src = unsafe { std::slice::from_raw_parts(st.screen.bits, (st.screen.w * st.screen.h) as usize) };
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let o = (r.top as usize + y) * st.screen.w as usize + r.left as usize;
        out.extend_from_slice(&src[o..o + w]);
    }
    (w, h, out)
}

/// A packed DIB (header, then bottom-up rows).
fn dib(w: usize, h: usize, px: &[u32]) -> Vec<u8> {
    let mut b = Vec::with_capacity(40 + px.len() * 4);
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(w as i32).to_le_bytes());
    b.extend_from_slice(&(h as i32).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(&[0u8; 24]);
    for row in px.chunks(w).rev() {
        for p in row {
            b.extend_from_slice(&(p | 0xff00_0000).to_le_bytes());
        }
    }
    b
}

unsafe fn copy(bytes: &[u8]) -> bool {
    let mut open = false;
    for _ in 0..20 {
        open = OpenClipboard(null_mut()) != 0;
        if open {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    if !open {
        return false;
    }
    EmptyClipboard();
    let mut ok = false;
    let mem = GlobalAlloc(2, bytes.len());
    if !mem.is_null() {
        let p = GlobalLock(mem) as *mut u8;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            GlobalUnlock(mem);
            ok = !SetClipboardData(CF_DIB, mem).is_null();
        }
        if !ok {
            GlobalFree(mem);
        }
    }
    CloseClipboard();
    ok
}

fn save(w: usize, h: usize, px: &[u32]) -> bool {
    dirs::picture_dir().is_some_and(|d| save_in(&d.join("Screenshots"), w, h, px))
}

fn save_in(dir: &std::path::Path, w: usize, h: usize, px: &[u32]) -> bool {
    let _ = std::fs::create_dir_all(dir);
    let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    let name = chrono::Local::now().format("%Y-%m-%d %H-%M-%S.png").to_string();
    let path = crate::fsops::unique_dest(dir, std::ffi::OsStr::new(&name));
    image::save_buffer(path, &rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8).is_ok()
}

/// A picture: rows of 0x00RRGGBB.
#[derive(Clone)]
pub struct Shot {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

impl Shot {
    /// (None when nothing of it is in the picture.)
    pub fn part(&self, x: i32, y: i32, w: i32, h: i32) -> Option<Shot> {
        let (l, t) = (x.clamp(0, self.w as i32) as usize, y.clamp(0, self.h as i32) as usize);
        let (r, b) = ((x + w).clamp(0, self.w as i32) as usize, (y + h).clamp(0, self.h as i32) as usize);
        if r <= l || b <= t {
            return None;
        }
        let px = (t..b).flat_map(|y| &self.px[y * self.w + l..y * self.w + r]).copied().collect();
        Some(Shot { w: r - l, h: b - t, px })
    }
}

/// Real pixels on every monitor.
pub fn real_pixels() {
    unsafe { SetProcessDpiAwarenessContext(-4) };
}

/// The whole desktop, and where it is: left, top, right, bottom.
pub fn desktop() -> Option<(Shot, [i32; 4])> {
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (w, h) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        let p = pic(w, h)?;
        from_screen(&p, x, y);
        Some((p.take(), [x, y, x + w, y + h]))
    }
}

unsafe fn from_screen(p: &Pic, x: i32, y: i32) {
    let sdc = GetDC(null_mut());
    BitBlt(p.dc, 0, 0, p.w, p.h, sdc, x, y, SRCCOPY | CAPTUREBLT);
    ReleaseDC(null_mut(), sdc);
    GdiFlush();
}

impl Pic {
    /// Its pixels; the memory goes back.
    unsafe fn take(self) -> Shot {
        let px = std::slice::from_raw_parts(self.bits, (self.w * self.h) as usize).iter().map(|p| p & 0xff_ffff).collect();
        let bmp = GetCurrentObject(self.dc, OBJ_BITMAP as u32);
        DeleteDC(self.dc);
        DeleteObject(bmp);
        Shot { w: self.w as usize, h: self.h as usize, px }
    }
}

/// One window, whether something lies over it or not, without its invisible borders.
pub fn grab(h: isize) -> Option<Shot> {
    use windows_sys::Win32::Storage::Xps::PrintWindow;
    unsafe {
        let o = crate::shell::win::rect_of(h).filter(|o| o[2] > o[0] && o[3] > o[1])?;
        let p = pic(o[2] - o[0], o[3] - o[1])?;
        // (A program that hangs would be waited for.)
        let drawn = IsHungAppWindow(h as _) == 0 && PrintWindow(h as _, p.dc as _, 2 /* PW_RENDERFULLCONTENT */) != 0;
        GdiFlush();
        let empty = std::slice::from_raw_parts(p.bits, (p.w * p.h) as usize).iter().all(|p| p & 0xff_ffff == 0);
        if !drawn || empty {
            // It doesn't draw itself on demand: what the screen shows there.
            from_screen(&p, o[0], o[1]);
        }
        let v = crate::shell::tiling::visible(h);
        p.take().part(v[0] - o[0], v[1] - o[1], v[2] - v[0], v[3] - v[1])
    }
}

/// Where a picture goes: 0 the clipboard, 1 Pictures\Screenshots, 2 Documents.
/// (A file is copied as well: it can be pasted at once.)
pub fn deliver(s: &Shot, place: usize) -> bool {
    let copied = unsafe { copy(&dib(s.w, s.h, &s.px)) };
    match place {
        0 => copied,
        1 => save(s.w, s.h, &s.px),
        _ => dirs::document_dir().is_some_and(|d| save_in(&d, s.w, s.h, &s.px)),
    }
}

pub fn window(h: isize) -> i32 {
    real_pixels();
    // (The menu this was picked from fades out.)
    std::thread::sleep(std::time::Duration::from_millis(250));
    match grab(h) {
        Some(s) if deliver(&s, 1) => 0,
        _ => 2,
    }
}

/// `full`: the whole screen at once, nothing to select (Win+Print Screen).
pub fn run(full: bool) -> i32 {
    unsafe {
        // Real pixels on every monitor.
        SetProcessDpiAwarenessContext(-4);
        // Let the flyout that started this finish closing.
        std::thread::sleep(std::time::Duration::from_millis(if full { 50 } else { 450 }));
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (w, h) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        let (Some(screen), Some(dim), Some(back)) = (pic(w, h), pic(w, h), pic(w, h)) else { return 2 };
        let sdc = GetDC(null_mut());
        BitBlt(screen.dc, 0, 0, w, h, sdc, x, y, SRCCOPY | CAPTUREBLT);
        ReleaseDC(null_mut(), sdc);
        GdiFlush();
        if full {
            let st = State { screen, dim, back, start: None, cur: (0, 0), result: None };
            let (w, h, px) = crop(&st, RECT { left: 0, top: 0, right: w, bottom: h });
            let copied = copy(&dib(w, h, &px));
            return if save(w, h, &px) || copied { 0 } else { 2 };
        }
        let n = (w * h) as usize;
        let from = std::slice::from_raw_parts(screen.bits, n);
        let to = std::slice::from_raw_parts_mut(dim.bits, n);
        for (d, s) in to.iter_mut().zip(from) {
            *d = (s >> 1) & 0x007f_7f7f; // half as bright
        }
        STATE.with(|s| *s.borrow_mut() = Some(State { screen, dim, back, start: None, cur: (0, 0), result: None }));

        let class: Vec<u16> = "DelfinScreenshot".encode_utf16().chain(Some(0)).collect();
        let inst = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: inst,
            lpszClassName: class.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_CROSS),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            w,
            h,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if hwnd.is_null() {
            return 2;
        }
        SetForegroundWindow(hwnd);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        STATE.with(|s| {
            let s = s.borrow();
            let Some(st) = s.as_ref() else { return 2 };
            let Some(r) = st.result else { return 1 };
            let (w, h, px) = crop(st, r);
            let copied = copy(&dib(w, h, &px));
            let saved = save(w, h, &px);
            if copied || saved {
                0
            } else {
                2
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts() {
        let s = Shot { w: 3, h: 2, px: vec![1, 2, 3, 4, 5, 6] };
        assert_eq!(s.part(1, 0, 2, 2).unwrap().px, [2, 3, 5, 6]);
        // Only what is there.
        let p = s.part(-5, 1, 7, 9).unwrap();
        assert_eq!((p.w, p.h, p.px), (2, 1, vec![4, 5]));
        assert!(s.part(3, 0, 5, 5).is_none());
    }

    #[test]
    fn dib_layout() {
        let d = dib(2, 2, &[1, 2, 3, 4]);
        assert_eq!(d.len(), 40 + 16);
        assert_eq!(&d[4..8], &2i32.to_le_bytes());
        // Bottom row first, opaque.
        assert_eq!(&d[40..44], &0xff00_0003u32.to_le_bytes());
    }

    #[test]
    fn selection_any_direction() {
        let r = sel_rect((10, 20), (4, 30));
        assert_eq!((r.left, r.top, r.right, r.bottom), (4, 20, 10, 30));
    }
}

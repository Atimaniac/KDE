//! Changing workspaces: the windows of the old one slide away and those of
//! the new one come in from the other side, for 200 ms, as in COSMIC.
//!
//! The windows themselves stay where they are. A window over each monitor
//! shows live pictures of them (DWM thumbnails: the graphics card moves them)
//! while they are hidden and shown underneath. Where Windows gives no such
//! picture, everything changes at once.

use super::win;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmFlush, DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const TIME: Duration = Duration::from_millis(200);

/// Switched on in Settings.
pub static ON: AtomicBool = AtomicBool::new(true);
/// The panels and docks: they stay in front.
pub static ABOVE: Mutex<Vec<isize>> = Mutex::new(Vec::new());

/// A picture on a cover: the thumbnail and its place when the cover doesn't move.
struct Picture {
    thumb: isize,
    at: [i32; 4],
}

struct Cover {
    hwnd: isize,
    rect: [i32; 4],
    old: Vec<Picture>,
    new: Vec<Picture>,
}

pub struct Slide {
    covers: Vec<Cover>,
    down: bool,
}

/// Windows from back to front: what is registered later lies above.
fn back_to_front(list: &[isize]) -> Vec<isize> {
    let mut all: Vec<isize> = win::all_windows().into_iter().filter(|h| list.contains(h)).collect();
    all.reverse();
    all
}

fn minimized(h: isize) -> bool {
    unsafe { IsIconic(h as HWND) != 0 }
}

impl Cover {
    fn new(rect: [i32; 4]) -> Option<Cover> {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        unsafe {
            let class = win::wide("DelfinSlide");
            let module = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: module, lpszClassName: class.as_ptr(), hbrBackground: windows_sys::Win32::Graphics::Gdi::GetStockObject(4 /* BLACK_BRUSH */), ..std::mem::zeroed() };
            RegisterClassW(&wc);
            let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let h = CreateWindowExW(ex, class.as_ptr(), std::ptr::null(), WS_POPUP, rect[0], rect[1], rect[2] - rect[0], rect[3] - rect[1], std::ptr::null_mut(), std::ptr::null_mut(), module, std::ptr::null());
            (!h.is_null()).then_some(Cover { hwnd: h as isize, rect, old: Vec::new(), new: Vec::new() })
        }
    }

    /// The desktop, which doesn't move.
    fn paper(&self) {
        let desk = ["DelfinDesktop", "Progman"].iter().find_map(|c| win::find_class(c));
        let Some((desk, thumb)) = desk.and_then(|d| Some((d, win::thumb_register(self.hwnd, d)?))) else { return };
        let d = win::rect_of(desk).unwrap_or(self.rect);
        let (r, size) = (self.rect, [self.rect[2] - self.rect[0], self.rect[3] - self.rect[1]]);
        let p = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: 0x1 | 0x2 | 0x4 | 0x8 | 0x10,
            rcDestination: RECT { left: 0, top: 0, right: size[0], bottom: size[1] },
            rcSource: RECT { left: r[0] - d[0], top: r[1] - d[1], right: r[2] - d[0], bottom: r[3] - d[1] },
            opacity: 255,
            fVisible: 1,
            fSourceClientAreaOnly: 0,
        };
        unsafe { DwmUpdateThumbnailProperties(thumb, &p) };
    }

    fn picture(&self, h: isize) -> Option<Picture> {
        let m = unsafe { windows_sys::Win32::Graphics::Gdi::MonitorFromWindow(h as HWND, 2) } as isize;
        if minimized(h) || monitor_rect(m) != self.rect {
            return None;
        }
        let thumb = win::thumb_register(self.hwnd, h)?;
        let (w, hh) = win::thumb_source_size(thumb);
        // The picture is of the whole window or of what one sees of it.
        let r = win::rect_of(h)?;
        let r = if (r[2] - r[0], r[3] - r[1]) == (w, hh) { r } else { super::tiling::visible(h) };
        Some(Picture { thumb, at: [r[0] - self.rect[0], r[1] - self.rect[1], r[2] - self.rect[0], r[3] - self.rect[1]] })
    }

    fn draw(&self, moved: i32, enters_from: i32) {
        for (list, by) in [(&self.old, moved), (&self.new, moved + enters_from)] {
            for p in list {
                win::thumb_update(p.thumb, [p.at[0], p.at[1] + by, p.at[2], p.at[3] + by], 255, true);
            }
        }
    }
}

fn monitor_rect(m: isize) -> [i32; 4] {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    unsafe {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(m as _, &mut mi);
        [mi.rcMonitor.left, mi.rcMonitor.top, mi.rcMonitor.right, mi.rcMonitor.bottom]
    }
}

/// Cover the screens with pictures of the windows that leave. `down`: to a
/// workspace further down.
pub fn begin(leaving: &[isize], down: bool) -> Option<Slide> {
    if !ON.load(Ordering::Relaxed) || !win::COSMIC.load(Ordering::Relaxed) {
        return None;
    }
    let screens: Vec<isize> = super::tiling::SCALES.lock().unwrap_or_else(|p| p.into_inner()).iter().map(|s| s.0).collect();
    let mut covers: Vec<Cover> = screens.iter().filter_map(|m| Cover::new(monitor_rect(*m))).collect();
    let leaving = back_to_front(leaving);
    for c in &mut covers {
        c.paper();
        c.old = leaving.iter().filter_map(|h| c.picture(*h)).collect();
    }
    // No pictures to be had of windows that are there: change at once.
    let expected = leaving.iter().filter(|h| !minimized(**h)).count();
    if covers.iter().map(|c| c.old.len()).sum::<usize>() < expected {
        end(&covers);
        return None;
    }
    unsafe {
        for c in &covers {
            c.draw(0, 0);
            ShowWindow(c.hwnd as HWND, SW_SHOWNA);
        }
        for h in ABOVE.lock().unwrap_or_else(|p| p.into_inner()).iter() {
            win::panel_on_top(*h);
        }
        DwmFlush();
    }
    Some(Slide { covers, down })
}

fn end(covers: &[Cover]) {
    for c in covers {
        for p in c.old.iter().chain(&c.new) {
            win::thumb_unregister(p.thumb);
        }
        unsafe { DestroyWindow(c.hwnd as HWND) };
    }
}

impl Slide {
    /// Slide, then hide the windows that left. (Returns when it is done.)
    pub fn run(mut self, coming: Vec<isize>, leaving: Vec<isize>) {
        let coming = back_to_front(&coming);
        for c in &mut self.covers {
            c.new = coming.iter().filter_map(|h| c.picture(*h)).collect();
        }
        let start = Instant::now();
        loop {
            let t = (start.elapsed().as_secs_f32() / TIME.as_secs_f32()).min(1.0);
            let k = super::tiling::ease_in_out(t);
            for c in &self.covers {
                let h = c.rect[3] - c.rect[1];
                let way = if self.down { -1 } else { 1 };
                c.draw((h as f32 * k).round() as i32 * way, -h * way);
            }
            if t >= 1.0 {
                break;
            }
            let waited = Instant::now();
            if unsafe { DwmFlush() } != 0 || waited.elapsed() < Duration::from_millis(1) {
                std::thread::sleep(Duration::from_millis(7));
            }
        }
        leaving.into_iter().for_each(win::hide);
        end(&self.covers);
    }
}

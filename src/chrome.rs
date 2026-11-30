//! Delfin's own title bar: round buttons on the left, the title in the middle,
//! part of the window's (frosted) surface. The window keeps its ordinary
//! frame, so resizing, shadow, snapping, the system menu and Windows' own
//! animations work as before; only the caption is taken over. Windows also
//! fade in when they open and out when they close.
//!
//! Optional (Settings > Personalization > Colors); without it `title_bar` does
//! nothing.

use crate::theme::Palette;
use eframe::egui;

/// Height of the title bar and width of its button area, in points.
#[cfg(windows)]
const HEIGHT: f32 = 32.0;
#[cfg(windows)]
const BUTTONS: f32 = 86.0;

#[cfg(not(windows))]
pub fn title_bar(_ctx: &egui::Context, _pal: &Palette) {}

#[cfg(windows)]
pub use imp::title_bar;

#[cfg(windows)]
mod imp {
    use super::*;
    use eframe::egui::{pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke, ViewportCommand};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    #[link(name = "user32")]
    extern "system" {
        fn GetDpiForWindow(h: HWND) -> u32;
        fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
    }

    /// The title bar is ours right now (read by the window procedure).
    static ON: AtomicBool = AtomicBool::new(false);

    struct State {
        hwnd: isize,
        opened: Option<Instant>,
        shown: bool,
        closing: Option<Instant>,
        done: bool,
    }

    static STATE: Mutex<State> = Mutex::new(State { hwnd: 0, opened: None, shown: false, closing: None, done: false });

    /// What a point of the client area is. `x`, `y` from its top left, `w` its
    /// width, `s` pixels per point.
    pub(super) fn hit(x: i32, y: i32, w: i32, s: f32, resizable: bool, maximized: bool) -> u32 {
        let edge = (5.0 * s) as i32;
        if y < 0 || y >= (HEIGHT * s) as i32 {
            return HTCLIENT;
        }
        if resizable && !maximized && y < edge {
            return if x < edge * 2 {
                HTTOPLEFT
            } else if x >= w - edge * 2 {
                HTTOPRIGHT
            } else {
                HTTOP
            };
        }
        if x < (BUTTONS * s) as i32 {
            HTCLIENT
        } else {
            HTCAPTION
        }
    }

    unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
        if ON.load(Ordering::Relaxed) {
            match msg {
                WM_NCCALCSIZE if wp != 0 => {
                    let p = &mut *(lp as *mut NCCALCSIZE_PARAMS);
                    let top = p.rgrc[0].top;
                    let r = DefSubclassProc(h, msg, wp, lp);
                    // The caption becomes part of the client area. A maximized
                    // window sticks out of the screen by its frame.
                    let dpi = GetDpiForWindow(h);
                    let frame = if IsZoomed(h) != 0 {
                        GetSystemMetricsForDpi(33 /* SM_CYSIZEFRAME */, dpi) + GetSystemMetricsForDpi(92 /* SM_CXPADDEDBORDER */, dpi)
                    } else {
                        0
                    };
                    p.rgrc[0].top = top + frame;
                    return r;
                }
                WM_NCHITTEST => {
                    let r = DefSubclassProc(h, msg, wp, lp);
                    if r as u32 != HTCLIENT {
                        return r;
                    }
                    let mut p = windows_sys::Win32::Foundation::POINT {
                        x: (lp & 0xffff) as i16 as i32,
                        y: ((lp >> 16) & 0xffff) as i16 as i32,
                    };
                    windows_sys::Win32::Graphics::Gdi::ScreenToClient(h, &mut p);
                    let mut c: RECT = std::mem::zeroed();
                    GetClientRect(h, &mut c);
                    let resizable = GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_THICKFRAME != 0;
                    return hit(p.x, p.y, c.right, GetDpiForWindow(h) as f32 / 96.0, resizable, IsZoomed(h) != 0) as LRESULT;
                }
                _ => {}
            }
        }
        DefSubclassProc(h, msg, wp, lp)
    }

    unsafe extern "system" fn main_window(h: HWND, out: LPARAM) -> i32 {
        let mut cls = [0u16; 32];
        let n = GetClassNameW(h, cls.as_mut_ptr(), cls.len() as i32).max(0) as usize;
        // winit's window class; its helper windows have others.
        if String::from_utf16_lossy(&cls[..n]) == "Window Class" {
            *(out as *mut isize) = h as isize;
            return 0;
        }
        1
    }

    fn reframe(h: isize) {
        // SWP_NOSIZE | NOMOVE | NOZORDER | NOACTIVATE | FRAMECHANGED
        unsafe { SetWindowPos(h as HWND, std::ptr::null_mut(), 0, 0, 0, 0, 0x1 | 0x2 | 0x4 | 0x10 | 0x20) };
    }

    fn layered(h: isize, on: bool, alpha: u8) {
        unsafe {
            let ex = GetWindowLongPtrW(h as HWND, GWL_EXSTYLE);
            let new = if on { ex | WS_EX_LAYERED as isize } else { ex & !(WS_EX_LAYERED as isize) };
            if new != ex {
                SetWindowLongPtrW(h as HWND, GWL_EXSTYLE, new);
            }
            if on {
                SetLayeredWindowAttributes(h as HWND, 0, alpha, LWA_ALPHA);
            }
        }
    }

    /// Draw the title bar and run the fades. Call first in every frame.
    pub fn title_bar(ctx: &egui::Context, pal: &Palette) {
        let want = crate::frost::chrome();
        let mut s = STATE.lock().unwrap_or_else(|p| p.into_inner());
        if s.hwnd == 0 {
            if !want {
                return;
            }
            let mut h = 0isize;
            unsafe {
                EnumThreadWindows(windows_sys::Win32::System::Threading::GetCurrentThreadId(), Some(main_window), &mut h as *mut isize as LPARAM);
            }
            if h == 0 {
                return;
            }
            s.hwnd = h;
            unsafe { SetWindowSubclass(h as HWND, Some(proc), 1, 0) };
        }
        if want != ON.swap(want, Ordering::Relaxed) {
            reframe(s.hwnd);
        }
        fade(ctx, &mut s, want);
        let hwnd = s.hwnd;
        drop(s);
        if !want {
            return;
        }

        let (title, focused, maximized) = ctx.input(|i| {
            let v = i.viewport();
            (v.title.clone().unwrap_or_default(), v.focused.unwrap_or(true), v.maximized.unwrap_or(false))
        });
        let style = unsafe { GetWindowLongPtrW(hwnd as HWND, GWL_STYLE) } as u32;
        egui::TopBottomPanel::top("delfin-title-bar")
            .exact_height(HEIGHT)
            .show_separator_line(false)
            .frame(egui::Frame::none().fill(pal.window))
            .show(ctx, |ui| {
                let r = ui.max_rect();
                let c = r.center().y;
                let buttons: Vec<(u8, Color32)> = [
                    (0u8, Color32::from_rgb(0xe0, 0x6c, 0x75), true),
                    (1, Color32::from_rgb(0xe5, 0xc0, 0x6b), style & WS_MINIMIZEBOX != 0),
                    (2, Color32::from_rgb(0x8f, 0xc1, 0x7a), style & WS_MAXIMIZEBOX != 0),
                ]
                .into_iter()
                .filter(|b| b.2)
                .map(|b| (b.0, b.1))
                .collect();
                let area = Rect::from_min_max(r.min, pos2(r.left() + BUTTONS, r.bottom()));
                // Signs show on all buttons while the pointer is near them.
                let near = ui.rect_contains_pointer(area);
                for (k, (what, col)) in buttons.into_iter().enumerate() {
                    let p = pos2(r.left() + 19.0 + k as f32 * 23.0, c);
                    let resp = ui.interact(Rect::from_center_size(p, vec2(23.0, HEIGHT)), ui.id().with(("window-button", what)), Sense::click());
                    let col = if focused || near { col } else { pal.dim.gamma_multiply(0.5) };
                    ui.painter().circle_filled(p, if resp.hovered() { 7.5 } else { 6.5 }, col);
                    if near {
                        let st = Stroke::new(1.3_f32, Color32::from_black_alpha(150));
                        let l = |a: egui::Vec2, b: egui::Vec2| {
                            ui.painter().line_segment([p + a, p + b], st);
                        };
                        match what {
                            0 => {
                                l(vec2(-2.6, -2.6), vec2(2.6, 2.6));
                                l(vec2(-2.6, 2.6), vec2(2.6, -2.6));
                            }
                            1 => l(vec2(-3.2, 0.0), vec2(3.2, 0.0)),
                            _ => {
                                l(vec2(-3.2, 0.0), vec2(3.2, 0.0));
                                if !maximized {
                                    l(vec2(0.0, -3.2), vec2(0.0, 3.2));
                                }
                            }
                        }
                    }
                    if resp.clicked() {
                        ctx.send_viewport_cmd(match what {
                            0 => ViewportCommand::Close,
                            1 => ViewportCommand::Minimized(true),
                            _ => ViewportCommand::Maximized(!maximized),
                        });
                    }
                }
                let w = (r.width() - 2.0 * BUTTONS).max(40.0);
                let mut job = egui::text::LayoutJob::simple_singleline(title, FontId::proportional(13.0), if focused { pal.text } else { pal.dim });
                job.wrap = egui::text::TextWrapping::truncate_at_width(w);
                let g = ui.fonts(|f| f.layout_job(job));
                let at = pos2(r.center().x - g.size().x / 2.0, c - g.size().y / 2.0);
                ui.painter().galley(at, g, pal.text);
                let _ = Align2::CENTER_CENTER;
            });
    }

    fn fade(ctx: &egui::Context, s: &mut State, want: bool) {
        let (fade_in, fade_out) = if want { crate::frost::window_fades() } else { Default::default() };
        let part = |t: Instant, whole: Duration| t.elapsed().as_secs_f32() / whole.as_secs_f32().max(0.001);
        // ---- in: invisible until the first frame is on screen
        if !s.shown {
            match s.opened {
                _ if fade_in.is_zero() => s.shown = true,
                None => {
                    layered(s.hwnd, true, 0);
                    s.opened = Some(Instant::now());
                    ctx.request_repaint();
                }
                Some(t) if unsafe { IsWindowVisible(s.hwnd as HWND) } == 0 && t.elapsed() < Duration::from_secs(3) => {
                    // Not shown yet: the fade hasn't begun.
                    s.opened = Some(Instant::now());
                    ctx.request_repaint();
                }
                Some(t) => {
                    let k = part(t, fade_in);
                    if k >= 1.0 {
                        layered(s.hwnd, true, 255);
                        layered(s.hwnd, false, 255);
                        s.shown = true;
                    } else {
                        layered(s.hwnd, true, (k * 255.0) as u8);
                    }
                    ctx.request_repaint();
                }
            }
        }
        // ---- out: hold the closing back until it is done
        if ctx.input(|i| i.viewport().close_requested()) && !s.done && !fade_out.is_zero() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if s.closing.is_none() {
                s.closing = Some(Instant::now());
                s.shown = true;
            }
        }
        if let Some(t) = s.closing.filter(|_| !s.done) {
            let k = part(t, fade_out);
            if k >= 1.0 {
                s.done = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                layered(s.hwnd, true, (255.0 - k * 255.0) as u8);
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::imp::hit;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    #[test]
    fn parts_of_the_title_bar() {
        let at = |x, y| hit(x, y, 1000, 1.0, true, false);
        assert_eq!(at(30, 16), HTCLIENT, "buttons");
        assert_eq!(at(500, 16), HTCAPTION, "drag");
        assert_eq!(at(500, 2), HTTOP, "resize");
        assert_eq!(at(3, 2), HTTOPLEFT);
        assert_eq!(at(996, 2), HTTOPRIGHT);
        assert_eq!(at(500, 40), HTCLIENT, "content");
        // Maximized or fixed windows aren't resized from the top.
        assert_eq!(hit(500, 2, 1000, 1.0, true, true), HTCAPTION);
        assert_eq!(hit(500, 2, 1000, 1.0, false, false), HTCAPTION);
        // Twice the size on a 200 % display.
        assert_eq!(hit(500, 50, 1000, 2.0, true, false), HTCAPTION);
        assert_eq!(hit(150, 50, 1000, 2.0, true, false), HTCLIENT);
    }
}

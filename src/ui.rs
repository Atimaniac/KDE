//! Delfin's interface written in Slint: the generated components of
//! `ui/*.slint` and what every window needs (a dark title bar, its place on
//! the screen).
//!
//! The shell (`slint_shell`) and the windows started on their own
//! (`delfin.exe --rename`, …) both take their components from here.

slint::include_modules!();

/// A dark title bar for the window with this title (Windows draws it light
/// otherwise), once the window is on screen.
pub fn dark_title_bar(title: &str) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    let Some(h) = own_window(title) else { return };
    let on: i32 = 1;
    unsafe {
        // DWMWA_USE_IMMERSIVE_DARK_MODE (20; 19 on Windows 10 before 20H1).
        for attr in [20u32, 19] {
            DwmSetWindowAttribute(h as _, attr, &on as *const i32 as *const std::ffi::c_void, 4);
        }
        // Draw the frame again: it is already on screen in the light colours.
        use windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos;
        // SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED
        SetWindowPos(h as _, std::ptr::null_mut(), 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0004 | 0x0010 | 0x0020);
    }
}

/// Put a window of this size (logical pixels) in the middle of the primary screen.
pub fn centre(window: &slint::Window, width: f32, height: f32) {
    let (sw, sh) = crate::shell::win::screen_px();
    let scale = window.scale_factor();
    let (w, h) = ((width * scale).round() as i32, (height * scale).round() as i32);
    window.set_position(slint::PhysicalPosition::new((sw - w).max(0) / 2, (sh - h).max(0) / 2));
}

/// Make a list show `rows`, changing it in place so that it keeps its scroll
/// position (and an open menu) while its contents are refreshed. Rows that
/// are the same are left alone.
pub fn sync_rows<T: Clone + PartialEq + 'static>(model: &slint::VecModel<T>, rows: Vec<T>) {
    use slint::Model;
    let (have, want) = (model.row_count(), rows.len());
    for i in (want..have).rev() {
        model.remove(i);
    }
    for (i, r) in rows.into_iter().enumerate() {
        if i < have {
            if model.row_data(i).as_ref() != Some(&r) {
                model.set_row_data(i, r);
            }
        } else {
            model.push(r);
        }
    }
}

/// A list for Slint out of an ordinary one.
pub fn list<T: Clone + 'static>(v: Vec<T>) -> slint::ModelRc<T> {
    slint::ModelRc::new(slint::VecModel::from(v))
}

/// This program's window with that title. (Another program may have one of the
/// same name: Windows' own Task Manager.)
pub fn own_window(title: &str) -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowExW;
    let t = crate::shell::win::wide(title);
    let mut h = std::ptr::null_mut();
    loop {
        h = unsafe { FindWindowExW(std::ptr::null_mut(), h, std::ptr::null(), t.as_ptr()) };
        if h.is_null() {
            return None;
        }
        if crate::shell::win::pid_of(h as _) == std::process::id() {
            return Some(h as isize);
        }
    }
}

// ------------------------------------------------------------------ title bar

/// Height of `TitleBar` and the width of its buttons, in logical pixels
/// (the same numbers as in `ui/widgets.slint`).
const BAR_HEIGHT: f32 = 36.0;
const BAR_BUTTONS: f32 = 128.0;

/// What a point of the client area is for Windows. `x`, `y` from its top
/// left, `w` its width, `s` pixels per logical pixel.
fn bar_hit(x: i32, y: i32, w: i32, s: f32, resizable: bool, maximized: bool) -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{HTCAPTION, HTCLIENT, HTTOP, HTTOPLEFT, HTTOPRIGHT};
    let edge = (5.0 * s) as i32;
    if y < 0 || y >= (BAR_HEIGHT * s) as i32 {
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
    if x >= w - (BAR_BUTTONS * s) as i32 {
        HTCLIENT
    } else {
        HTCAPTION
    }
}

#[link(name = "user32")]
extern "system" {
    fn GetDpiForWindow(h: windows_sys::Win32::Foundation::HWND) -> u32;
    fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
}

thread_local! {
    /// Tells the title bar whether its window is the one in front. (One window in each program.)
    static ACTIVE: std::cell::RefCell<Option<Box<dyn Fn(bool)>>> = const { std::cell::RefCell::new(None) };
}

/// The caption becomes part of the client area (our `TitleBar` is drawn
/// there); the frame stays, so resizing, the shadow and snapping work as ever.
unsafe extern "system" fn bar_proc(
    h: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wp: windows_sys::Win32::Foundation::WPARAM,
    lp: windows_sys::Win32::Foundation::LPARAM,
    _id: usize,
    _data: usize,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::Shell::DefSubclassProc;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    match msg {
        WM_WINDOWPOSCHANGED => {
            let r = DefSubclassProc(h, msg, wp, lp);
            crate::glass::window_moved();
            r
        }
        WM_ACTIVATE => {
            ACTIVE.with(|a| {
                if let Some(f) = &*a.borrow() {
                    f(wp & 0xffff != 0);
                }
            });
            DefSubclassProc(h, msg, wp, lp)
        }
        WM_NCCALCSIZE if wp != 0 => {
            let p = &mut *(lp as *mut NCCALCSIZE_PARAMS);
            let top = p.rgrc[0].top;
            let r = DefSubclassProc(h, msg, wp, lp);
            // A maximized window sticks out of the screen by its frame.
            let dpi = GetDpiForWindow(h);
            let frame = if IsZoomed(h) != 0 {
                GetSystemMetricsForDpi(33 /* SM_CYSIZEFRAME */, dpi) + GetSystemMetricsForDpi(92 /* SM_CXPADDEDBORDER */, dpi)
            } else {
                0
            };
            p.rgrc[0].top = top + frame;
            r
        }
        WM_NCHITTEST => {
            let r = DefSubclassProc(h, msg, wp, lp);
            if r as u32 != HTCLIENT {
                return r;
            }
            let mut p = windows_sys::Win32::Foundation::POINT { x: (lp & 0xffff) as i16 as i32, y: ((lp >> 16) & 0xffff) as i16 as i32 };
            windows_sys::Win32::Graphics::Gdi::ScreenToClient(h, &mut p);
            let mut c: windows_sys::Win32::Foundation::RECT = std::mem::zeroed();
            GetClientRect(h, &mut c);
            let resizable = GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_THICKFRAME != 0;
            bar_hit(p.x, p.y, c.right, GetDpiForWindow(h) as f32 / 96.0, resizable, IsZoomed(h) != 0) as _
        }
        _ => DefSubclassProc(h, msg, wp, lp),
    }
}

/// Give the window with this title Delfin's own title bar. Its `TitleBar`
/// then works: the buttons close, minimise and maximise, the rest of the bar
/// drags the window.
///
/// A window shown before the event loop runs doesn't exist for Windows yet,
/// so this looks for it again until it is there.
pub fn own_title_bar<T>(ui: &T, title: &str)
where
    T: slint::ComponentHandle + 'static,
    for<'a> Chrome<'a>: slint::Global<'a, T>,
{
    install_title_bar(ui.as_weak(), title.to_string(), 0);
}

fn install_title_bar<T>(weak: slint::Weak<T>, title: String, attempt: u32)
where
    T: slint::ComponentHandle + 'static,
    for<'a> Chrome<'a>: slint::Global<'a, T>,
{
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let Some(ui) = weak.upgrade() else { return };
    let Some(h) = own_window(&title) else {
        // Up to two seconds.
        if attempt < 40 {
            slint::Timer::single_shot(std::time::Duration::from_millis(50), move || install_title_bar(weak, title, attempt + 1));
        }
        return;
    };
    crate::shell::own::mark(h);
    dark_title_bar(&title);
    unsafe {
        let keep = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
        let client = || {
            let mut r: windows_sys::Win32::Foundation::RECT = std::mem::zeroed();
            GetClientRect(h as _, &mut r);
            r.bottom
        };
        let before = client();
        windows_sys::Win32::UI::Shell::SetWindowSubclass(h as _, Some(bar_proc), 1, 0);
        // Work out the frame again: the caption is gone.
        SetWindowPos(h as _, std::ptr::null_mut(), 0, 0, 0, 0, SWP_NOSIZE | keep | SWP_FRAMECHANGED);
        // Its height went to the contents: give it back, they have the size they asked for.
        let more = client() - before;
        if more > 0 && IsZoomed(h as _) == 0 {
            let mut r: windows_sys::Win32::Foundation::RECT = std::mem::zeroed();
            GetWindowRect(h as _, &mut r);
            SetWindowPos(h as _, std::ptr::null_mut(), 0, 0, r.right - r.left, r.bottom - r.top - more, keep);
        }
    }
    {
        let weak = ui.as_weak();
        ACTIVE.with(|a| {
            *a.borrow_mut() = Some(Box::new(move |on| {
                // (Not from within a message: Slint may be at work.)
                let weak = weak.clone();
                slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.global::<Chrome>().set_active(on);
                    }
                });
            }));
        });
        ui.global::<Chrome>().set_active(unsafe { GetForegroundWindow() } as isize == h);
    }
    ui.global::<Chrome>().on_command(move |what| unsafe {
        match what {
            0 => {
                PostMessageW(h as _, WM_CLOSE, 0, 0);
            }
            1 => {
                ShowWindow(h as _, SW_MINIMIZE);
            }
            _ => {
                ShowWindow(h as _, if IsZoomed(h as _) != 0 { SW_RESTORE } else { SW_MAXIMIZE });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::bar_hit;
    use windows_sys::Win32::UI::WindowsAndMessaging::{HTCAPTION, HTCLIENT, HTTOP, HTTOPLEFT, HTTOPRIGHT};

    #[test]
    fn parts_of_the_title_bar() {
        let at = |x, y| bar_hit(x, y, 1000, 1.0, true, false);
        assert_eq!(at(970, 16), HTCLIENT, "buttons");
        assert_eq!(at(30, 16), HTCAPTION, "drag at the left edge, too");
        assert_eq!(at(500, 16), HTCAPTION, "drag");
        assert_eq!(at(500, 2), HTTOP, "resize");
        assert_eq!(at(3, 2), HTTOPLEFT);
        assert_eq!(at(996, 2), HTTOPRIGHT);
        assert_eq!(at(500, 40), HTCLIENT, "content");
        assert_eq!(bar_hit(500, 2, 1000, 1.0, true, true), HTCAPTION);
        assert_eq!(bar_hit(500, 2, 1000, 1.0, false, false), HTCAPTION);
        assert_eq!(bar_hit(500, 50, 1000, 2.0, true, false), HTCAPTION);
        assert_eq!(bar_hit(850, 50, 1000, 2.0, true, false), HTCLIENT);
    }
}

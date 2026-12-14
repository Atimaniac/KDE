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
    let Some(h) = crate::shell::win::find_window(title).filter(|&h| crate::shell::win::pid_of(h) == std::process::id()) else { return };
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

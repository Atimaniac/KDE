//! Frosted glass for every Delfin window: the wallpaper, heavily blurred, is
//! drawn behind a window's see-through surfaces, from exactly the part of the
//! screen the window covers, so it looks like the window were ground glass.
//!
//! Drawn by Delfin itself rather than by Windows: the system's own blur is off
//! whenever "Transparency effects" are, gets expensive with large windows and
//! isn't available to every kind of window. One small picture (256 pixels
//! wide) is all this needs. Only the wallpaper shows through, not the windows
//! in between.

use crate::theme::Palette;
use eframe::egui;

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::config::Config;
    use eframe::egui::{pos2, vec2, Color32, Rect};
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant, SystemTime};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};

    const W: u32 = 256;

    /// What the picture was made from; another wallpaper or fit makes a new one.
    #[derive(Clone, PartialEq, Default)]
    pub struct Source {
        path: String,
        changed: Option<SystemTime>,
        style: String,
        color: [u8; 3],
        aspect: u32,
    }

    #[derive(Default)]
    struct State {
        on: bool,
        dark: bool,
        strength: u8,
        shell: bool,
        ready: bool,
        source: Source,
        loading: bool,
        picture: Option<image::RgbImage>,
        texture: Option<egui::TextureHandle>,
        looked: Option<Instant>,
        config_time: Option<SystemTime>,
        config_looked: Option<Instant>,
        hwnd: isize,
        caption: Option<u32>,
        /// The picture is needed even with frosted glass off.
        wanted: bool,
        chrome: bool,
        soft_icons: bool,
        fx: (u8, u8),
    }

    static STATE: Mutex<Option<State>> = Mutex::new(None);

    fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
        let mut g = STATE.lock().unwrap_or_else(|p| p.into_inner());
        f(g.get_or_insert_with(State::default))
    }

    pub fn on() -> bool {
        with(|s| s.on)
    }

    /// Delfin's own title bar (see `chrome`).
    pub fn chrome() -> bool {
        with(|s| s.chrome)
    }

    pub fn soft_icons() -> bool {
        with(|s| s.soft_icons)
    }

    /// How long windows fade in and out (the pop-ups' effect speed).
    pub fn window_fades() -> (Duration, Duration) {
        let ms = Duration::from_millis;
        match with(|s| s.fx) {
            (0, _) => (ms(0), ms(0)),
            (_, 0) => (ms(90), ms(90)),
            (_, 2) => (ms(320), ms(340)),
            _ => (ms(150), ms(170)),
        }
    }

    /// The full-screen start menu is in use: keep the picture ready.
    pub fn want(on: bool) {
        with(|s| s.wanted = on);
    }

    /// How much colour covers the blurred picture (0–100).
    pub fn strength() -> u8 {
        with(|s| s.strength)
    }

    pub fn config_time() -> Option<SystemTime> {
        let f = dirs::config_dir()?.join("delfin").join("config.ini");
        std::fs::metadata(f).and_then(|m| m.modified()).ok()
    }

    /// winit asks Windows for raw mouse and keyboard input, so that while a
    /// Delfin window (or the desktop) is in front every movement of a 1000 Hz
    /// mouse wakes the process and redraws a window, for nothing: egui works
    /// from the window's own messages. Hand the raw input back.
    fn stop_raw_input() {
        #[repr(C)]
        struct RawInputDevice {
            usage_page: u16,
            usage: u16,
            flags: u32,
            target: *mut c_void,
        }
        #[link(name = "user32")]
        extern "system" {
            fn RegisterRawInputDevices(devices: *const RawInputDevice, n: u32, size: u32) -> i32;
        }
        const RIDEV_REMOVE: u32 = 0x1;
        // Generic desktop: 2 mouse, 6 keyboard.
        let list = [2u16, 6].map(|usage| RawInputDevice { usage_page: 1, usage, flags: RIDEV_REMOVE, target: std::ptr::null_mut() });
        unsafe { RegisterRawInputDevices(list.as_ptr(), list.len() as u32, std::mem::size_of::<RawInputDevice>() as u32) };
    }

    /// Set a window's look up from the settings. True for dark mode.
    pub fn start(ctx: &egui::Context) -> bool {
        let dark = read(false);
        crate::theme::apply(ctx, dark);
        install(ctx);
        dark
    }

    /// The same for the desktop shell, which applies its own colours.
    pub fn start_shell(ctx: &egui::Context) {
        read(true);
        install(ctx);
    }

    fn install(ctx: &egui::Context) {
        stop_raw_input();
        ctx.on_begin_pass("frost", Arc::new(paint));
    }

    fn read(shell: bool) -> bool {
        let c = Config::load();
        let t = config_time();
        with(|s| {
            s.on = c.frost;
            s.dark = c.dark;
            s.strength = c.frost_strength;
            s.chrome = c.chrome;
            s.soft_icons = c.soft_icons;
            s.fx = (c.win_fx, c.win_fx_speed);
            s.shell |= shell;
            s.config_time = t;
            s.looked = None;
        });
        c.dark
    }

    /// The shell was told that the look changed.
    pub fn reload_shell() {
        read(true);
    }

    /// Settings changed in another window? Then this one's new (dark, colours).
    pub fn refresh(ctx: &egui::Context) -> Option<(bool, Palette)> {
        let due = with(|s| {
            let due = s.config_looked.is_none_or(|t| t.elapsed() > Duration::from_secs(1));
            if due {
                s.config_looked = Some(Instant::now());
            }
            due
        });
        if !due {
            return None;
        }
        if with(|s| s.config_time == config_time()) {
            return None;
        }
        refresh_now(ctx)
    }

    /// The same at once (this window just saved the settings).
    pub fn refresh_now(ctx: &egui::Context) -> Option<(bool, Palette)> {
        let before = with(|s| (s.on, s.dark, s.strength, s.chrome, s.soft_icons));
        let dark = read(false);
        if with(|s| (s.on, s.dark, s.strength, s.chrome, s.soft_icons)) == before {
            return None;
        }
        crate::theme::apply(ctx, dark);
        Some((dark, crate::theme::palette(dark)))
    }

    // -------------------------------------------------------------- the picture

    fn reg(sub: &str, name: &str) -> Option<String> {
        winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(sub).ok()?.get_value(name).ok()
    }

    pub fn source() -> Source {
        use windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW;
        let mut buf = [0u16; 1024];
        unsafe { SystemParametersInfoW(0x0073 /* SPI_GETDESKWALLPAPER */, buf.len() as u32, buf.as_mut_ptr() as *mut c_void, 0) };
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let path = String::from_utf16_lossy(&buf[..n]);
        let changed = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let style = reg(r"Control Panel\Desktop", "WallpaperStyle").unwrap_or_else(|| "10".into());
        let mut color = [0u8; 3];
        if let Some(c) = reg(r"Control Panel\Colors", "Background") {
            for (k, v) in c.split_whitespace().take(3).enumerate() {
                color[k] = v.parse().unwrap_or(0);
            }
        }
        let (w, h) = crate::shell::win::screen_px();
        Source { path, changed, style, color, aspect: (W as f32 * h.max(1) as f32 / w.max(1) as f32).round() as u32 }
    }

    /// The wallpaper as it fills the screen, 256 pixels wide, blurred.
    pub fn make(s: &Source) -> image::RgbImage {
        let (w, h) = (W, s.aspect.clamp(16, 1024));
        let img = (!s.path.is_empty())
            .then(|| image::ImageReader::open(PathBuf::from(&s.path)).ok()?.with_guessed_format().ok()?.decode().ok())
            .flatten();
        let Some(img) = img else { return image::RgbImage::from_pixel(w, h, image::Rgb(s.color)) };
        let img = img.to_rgb8();
        let small = if s.style == "2" {
            image::imageops::thumbnail(&img, w, h)
        } else {
            // Fill the screen and cut what sticks out (also close enough,
            // blurred like this, for the fits that leave borders).
            let k = (w as f32 / img.width() as f32).max(h as f32 / img.height() as f32);
            let (cw, ch) = ((w as f32 / k) as u32, (h as f32 / k) as u32);
            let (cw, ch) = (cw.clamp(1, img.width()), ch.clamp(1, img.height()));
            let part = image::imageops::crop_imm(&img, (img.width() - cw) / 2, (img.height() - ch) / 2, cw, ch);
            image::imageops::thumbnail(&part.to_image(), w, h)
        };
        // In finer steps than 8 bits, enlarged and with a hint of grain: dark parts
        // would show contour lines otherwise.
        let fine = image::Rgb32FImage::from_fn(w, h, |x, y| {
            let p = small.get_pixel(x, y);
            image::Rgb([p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0])
        });
        let fine = image::imageops::blur(&fine, 5.0);
        let (bw, bh) = (w * 3, h * 3);
        let fine = image::imageops::resize(&fine, bw, bh, image::imageops::FilterType::CatmullRom);
        let mut seed = 0x2545_f491u32;
        image::RgbImage::from_fn(bw, bh, |x, y| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let grain = (seed & 0xffff) as f32 / 65535.0 * 3.0 - 1.5;
            let p = fine.get_pixel(x, y);
            image::Rgb([0, 1, 2].map(|k| (p[k] * 255.0 + grain).round().clamp(0.0, 255.0) as u8))
        })
    }

    #[cfg(test)]
    pub fn make_for_test(p: &std::path::Path) -> image::RgbImage {
        make(&Source { path: p.to_string_lossy().into_owned(), aspect: 144, style: "10".into(), ..Default::default() })
    }

    /// Start making the picture if there is none for the current wallpaper.
    fn check(ctx: &egui::Context) {
        let due = with(|s| {
            let due = !s.loading && s.looked.is_none_or(|t| t.elapsed() > Duration::from_secs(3));
            if due {
                s.looked = Some(Instant::now());
            }
            due
        });
        if !due {
            return;
        }
        let src = source();
        if with(|s| s.ready && s.source == src) {
            return;
        }
        with(|s| s.loading = true);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let pic = make(&src);
            with(|s| {
                s.source = src;
                s.picture = Some(pic);
                s.texture = None;
                s.caption = None;
                s.ready = true;
                s.loading = false;
            });
            ctx.request_repaint();
        });
    }

    // -------------------------------------------------------------- painting

    /// Shell windows that are not one solid rectangle: nothing behind them.
    fn skipped(title: &str) -> bool {
        matches!(title, "Delfin Tooltip" | "Delfin Volume" | crate::shell::PREVIEW_TITLE | crate::shell::SW_TITLE)
    }

    fn paint(ctx: &egui::Context) {
        let (on, shell) = with(|s| (s.on, s.shell));
        let (title, inner) = ctx.input(|i| (i.viewport().title.clone().unwrap_or_default(), i.viewport().inner_rect));
        // The full-screen start menu lies on frosted glass in any case.
        let menu = shell && title == crate::shell::fullmenu::TITLE;
        if !on && !menu {
            if shell && with(|s| s.wanted) {
                check(ctx); // have the picture ready for it
            }
            caption(None);
            return;
        }
        if shell && skipped(&title) {
            return;
        }
        check(ctx);
        let rect = ctx.screen_rect();
        let p = ctx.layer_painter(egui::LayerId::background());
        let Some(tex) = with(|s| {
            if s.texture.is_none() {
                if let Some(pic) = &s.picture {
                    let size = [pic.width() as usize, pic.height() as usize];
                    let img = egui::ColorImage::from_rgb(size, pic.as_raw());
                    s.texture = Some(ctx.load_texture("frost", img, egui::TextureOptions::LINEAR));
                }
            }
            s.texture.clone()
        }) else {
            // Not made yet: the plain colour, so nothing flashes.
            p.rect_filled(rect, 0.0, crate::theme::solid_window(with(|s| s.dark)));
            return;
        };
        // Which part of the monitor the window covers.
        let k = ctx.pixels_per_point();
        let min = inner.map_or(pos2(0.0, 0.0), |r| r.min);
        let (x, y) = (min.x * k, min.y * k);
        let (w, h) = (rect.width() * k, rect.height() * k);
        let m = monitor((x + w / 2.0) as i32, (y + h / 2.0) as i32);
        let (mw, mh) = ((m.right - m.left).max(1) as f32, (m.bottom - m.top).max(1) as f32);
        let (u, v) = ((x - m.left as f32) / mw, (y - m.top as f32) / mh);
        let uv = Rect::from_min_size(pos2(u, v), vec2(w / mw, h / mh));
        p.image(tex.id(), rect, uv, Color32::WHITE);
        if !shell {
            caption(Some((u + w / mw / 2.0, v, w / mw)));
        }
    }

    pub fn monitor(x: i32, y: i32) -> RECT {
        unsafe {
            let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut i: MONITORINFO = std::mem::zeroed();
            i.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(m, &mut i);
            i.rcMonitor
        }
    }

    // -------------------------------------------------------------- title bar

    unsafe extern "system" fn first_window(h: HWND, out: LPARAM) -> i32 {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, IsWindowVisible};
        // A visible window with a title bar (WS_CAPTION).
        if IsWindowVisible(h) != 0 && GetWindowLongPtrW(h, -16) & 0x00C0_0000 == 0x00C0_0000 {
            *(out as *mut isize) = h as isize;
            return 0;
        }
        1
    }

    /// Windows draws the title bar; give it the colour of the glass just below
    /// it (`None` = its normal colour again).
    fn caption(at: Option<(f32, f32, f32)>) {
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        let color = with(|s| {
            if s.shell {
                return None;
            }
            let c = match (at, &s.picture) {
                (Some((u, v, w)), Some(pic)) => {
                    let (pw, ph) = (pic.width() as f32, pic.height() as f32);
                    let row = ((v * ph) as i32).clamp(0, ph as i32 - 1) as u32;
                    let mut sum = [0f32; 3];
                    for i in 0..16 {
                        let x = u - w / 2.0 + w * (i as f32 + 0.5) / 16.0;
                        let px = pic.get_pixel(((x * pw) as i32).clamp(0, pw as i32 - 1) as u32, row);
                        for k in 0..3 {
                            sum[k] += px[k] as f32 / 16.0;
                        }
                    }
                    let t = crate::theme::frost_palette(s.dark, s.strength, false).window;
                    let a = 1.0 - t.a() as f32 / 255.0;
                    let mix = |k: usize, c: u8| (sum[k] * a + c as f32).min(255.0) as u32;
                    // COLORREF: 0x00BBGGRR. In steps of 4, so a moving window rarely changes it.
                    (mix(0, t.r()) | mix(1, t.g()) << 8 | mix(2, t.b()) << 16) & 0x00fc_fcfc
                }
                (Some(_), None) => return None,
                (None, _) => 0xffff_ffff, // DWMWA_COLOR_DEFAULT
            };
            // Never coloured yet: nothing to take back.
            if s.caption == Some(c) || (c == 0xffff_ffff && s.caption.is_none()) {
                return None;
            }
            s.caption = Some(c);
            Some((c, s.dark))
        });
        let Some((c, dark)) = color else { return };
        unsafe {
            use windows_sys::Win32::System::Threading::GetCurrentThreadId;
            use windows_sys::Win32::UI::WindowsAndMessaging::EnumThreadWindows;
            let mut h = with(|s| s.hwnd);
            if h == 0 {
                EnumThreadWindows(GetCurrentThreadId(), Some(first_window), &mut h as *mut isize as LPARAM);
                if h == 0 {
                    // Not shown yet: try again on the next frame.
                    with(|s| s.caption = None);
                    return;
                }
                with(|s| s.hwnd = h);
            }
            let text: u32 = if c == 0xffff_ffff {
                c
            } else if dark {
                0x00f0_f0f0
            } else {
                0x0020_2020
            };
            for (attr, v) in [(35u32 /* CAPTION_COLOR */, c), (36 /* TEXT_COLOR */, text)] {
                DwmSetWindowAttribute(h as HWND, attr, &v as *const u32 as *const c_void, 4);
            }
        }
    }
}

#[cfg(not(windows))]
mod stub {
    use super::*;
    pub fn on() -> bool {
        false
    }
    pub fn strength() -> u8 {
        0
    }
    pub fn soft_icons() -> bool {
        false
    }
    pub fn start(ctx: &egui::Context) -> bool {
        let dark = crate::config::Config::load().dark;
        crate::theme::apply(ctx, dark);
        dark
    }
    pub fn refresh(_ctx: &egui::Context) -> Option<(bool, Palette)> {
        None
    }
}
#[cfg(not(windows))]
pub use stub::*;

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn keeps_the_colour() {
        let f = std::env::temp_dir().join(format!("delfin-frost-{}.png", std::process::id()));
        image::RgbImage::from_pixel(640, 360, image::Rgb([200, 100, 40])).save(&f).unwrap();
        let p = super::make_for_test(&f);
        let _ = std::fs::remove_file(&f);
        let c = p.get_pixel(p.width() / 2, p.height() / 2);
        for (got, want) in c.0.iter().zip([200i32, 100, 40]) {
            assert!((*got as i32 - want).abs() <= 3, "{c:?}");
        }
    }
}

//! Frosted glass for every Delfin window: the wallpaper, heavily blurred, is
//! drawn behind a window's see-through surfaces, from exactly the part of the
//! screen the window covers, so it looks like the window were ground glass.
//! This makes the picture; `glass` shows it.
//!
//! Drawn by Delfin itself rather than by Windows: the system's own blur is off
//! whenever "Transparency effects" are, gets expensive with large windows and
//! isn't available to every kind of window. One small picture (256 pixels
//! wide) is all this needs. Only the wallpaper shows through, not the windows
//! in between.

use std::ffi::c_void;
use std::path::PathBuf;
use std::time::SystemTime;
use windows_sys::Win32::Foundation::{POINT, RECT};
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

pub fn config_time() -> Option<SystemTime> {
    let f = dirs::config_dir()?.join("delfin").join("config.ini");
    std::fs::metadata(f).and_then(|m| m.modified()).ok()
}

/// winit asks Windows for raw mouse and keyboard input, so that while a
/// Delfin window (or the desktop) is in front every movement of a 1000 Hz
/// mouse wakes the process and redraws a window, for nothing: Slint works
/// from the window's own messages. Hand the raw input back.
pub fn stop_raw_input() {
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

fn reg(sub: &str, name: &str) -> Option<String> {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(sub).ok()?.get_value(name).ok()
}

/// The wallpaper of the main monitor.
pub fn source() -> Source {
    let (w, h) = crate::shell::win::screen_px();
    from(crate::wall::primary().map_or_else(|| crate::wall::common().unwrap_or_default(), |m| crate::wall::picture_of(&m.device)), w, h)
}

/// The wallpaper of the monitor at this place.
pub fn source_at(x: i32, y: i32) -> Source {
    let m = monitor(x, y);
    from(crate::wall::picture_of(&crate::wall::device_of(&m)), m.right - m.left, m.bottom - m.top)
}

/// The monitors whose wallpaper isn't that of the main one. (None, as a rule, and then nothing is looked for.)
pub fn others() -> Vec<(String, Source)> {
    if !crate::wall::Walls::load().differ() {
        return Vec::new();
    }
    crate::wall::monitors().into_iter().map(|m| (m.device.clone(), from(crate::wall::picture_of(&m.device), m.rect[2] - m.rect[0], m.rect[3] - m.rect[1]))).collect()
}

fn from(path: PathBuf, w: i32, h: i32) -> Source {
    let changed = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let style = reg(r"Control Panel\Desktop", "WallpaperStyle").unwrap_or_else(|| "10".into());
    let mut color = [0u8; 3];
    if let Some(c) = reg(r"Control Panel\Colors", "Background") {
        for (k, v) in c.split_whitespace().take(3).enumerate() {
            color[k] = v.parse().unwrap_or(0);
        }
    }
    Source { path: path.to_string_lossy().into_owned(), changed, style, color, aspect: (W as f32 * h.max(1) as f32 / w.max(1) as f32).round() as u32 }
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

pub fn monitor(x: i32, y: i32) -> RECT {
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut i: MONITORINFO = std::mem::zeroed();
        i.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(m, &mut i);
        i.rcMonitor
    }
}

#[cfg(test)]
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

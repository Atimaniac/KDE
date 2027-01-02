//! Wallpapers: one for each monitor if wanted, and a picture after the other
//! from a folder (`wallpapers.ini`).
//!
//! The picture all monitors share is Windows' own setting, so Explorer and
//! everything else that asks for the wallpaper see the same one. A slideshow
//! changes that one; the running shell does it. Monitors with a picture of
//! their own keep it.

use image::{imageops, RgbaImage};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, MonitorFromRect, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW;

#[derive(Clone, PartialEq, Debug)]
pub struct Screen {
    /// `\\.\DISPLAY1`
    pub device: String,
    pub rect: [i32; 4],
    pub primary: bool,
}

unsafe fn about(m: HMONITOR) -> Option<Screen> {
    let mut i: MONITORINFOEXW = std::mem::zeroed();
    i.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(m, &mut i as *mut MONITORINFOEXW as *mut MONITORINFO) == 0 {
        return None;
    }
    let n = i.szDevice.iter().position(|c| *c == 0).unwrap_or(i.szDevice.len());
    let r = i.monitorInfo.rcMonitor;
    Some(Screen { device: String::from_utf16_lossy(&i.szDevice[..n]), rect: [r.left, r.top, r.right, r.bottom], primary: i.monitorInfo.dwFlags & 1 != 0 })
}

/// From left to right.
pub fn monitors() -> Vec<Screen> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> i32 {
        (*(l as *mut Vec<Screen>)).extend(about(m));
        1
    }
    let mut out: Vec<Screen> = Vec::new();
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each), &mut out as *mut _ as LPARAM) };
    out.sort_by_key(|m| (m.rect[0], m.rect[1]));
    out
}

pub fn primary() -> Option<Screen> {
    monitors().into_iter().find(|m| m.primary)
}

pub fn device_of(r: &RECT) -> String {
    unsafe { about(MonitorFromRect(r, MONITOR_DEFAULTTONEAREST)) }.map(|m| m.device).unwrap_or_default()
}

// ------------------------------------------------------------------ settings

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Walls {
    /// Monitors with a picture of their own.
    pub own: BTreeMap<String, PathBuf>,
    /// The folder of the slideshow, and how long a picture stays. 0: there is no slideshow.
    pub folder: Option<PathBuf>,
    pub minutes: u32,
    pub mixed: bool,
    /// When the last one came (seconds since 1970).
    pub since: i64,
}

/// How long a picture can stay.
pub const TIMES: [(u32, &str); 8] = [(0, "Never"), (5, "Every 5 minutes"), (15, "Every 15 minutes"), (30, "Every 30 minutes"), (60, "Every hour"), (180, "Every 3 hours"), (720, "Every 12 hours"), (1440, "Every day")];

impl Walls {
    fn file() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("delfin").join("wallpapers.ini"))
    }

    pub fn load() -> Walls {
        Self::file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| Self::read(&t)).unwrap_or_default()
    }

    fn read(text: &str) -> Walls {
        let mut w = Walls::default();
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            let v = v.trim();
            match k.trim() {
                "folder" if !v.is_empty() => w.folder = Some(v.into()),
                "minutes" => w.minutes = v.parse().unwrap_or(0),
                "mixed" => w.mixed = v == "1",
                "since" => w.since = v.parse().unwrap_or(0),
                k => {
                    if let Some(d) = k.strip_prefix("on ").filter(|_| !v.is_empty()) {
                        w.own.insert(d.to_string(), v.into());
                    }
                }
            }
        }
        w
    }

    fn write(&self) -> String {
        let mut s = format!("minutes={}\nmixed={}\nsince={}\n", self.minutes, self.mixed as u8, self.since);
        if let Some(f) = &self.folder {
            s += &format!("folder={}\n", f.display());
        }
        for (d, p) in &self.own {
            s += &format!("on {d}={}\n", p.display());
        }
        s
    }

    pub fn save(&self) {
        if let Some(f) = Self::file() {
            let _ = f.parent().map(std::fs::create_dir_all);
            let _ = crate::config::write_whole(&f, self.write().as_bytes());
        }
    }

    /// Whether any monitor has a picture of its own that is still there.
    pub fn differ(&self) -> bool {
        self.own.values().any(|p| p.is_file())
    }

    pub fn runs(&self) -> bool {
        self.minutes > 0 && self.folder.is_some()
    }

    fn due(&self, now: i64) -> bool {
        // (A clock that was set back must not stop it for years.)
        self.runs() && (now < self.since || now - self.since >= self.minutes as i64 * 60)
    }
}

// ------------------------------------------------------------------ which picture

/// The one all monitors share.
pub fn common() -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let ok = unsafe { SystemParametersInfoW(0x0073 /* SPI_GETDESKWALLPAPER */, buf.len() as u32, buf.as_mut_ptr() as *mut c_void, 0) };
    let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    (ok != 0 && n > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

/// That of a monitor ("": nothing but the colour of the desktop).
pub fn picture_of(device: &str) -> PathBuf {
    Walls::load().own.remove(device).filter(|p| p.is_file()).or_else(common).unwrap_or_default()
}

/// Everything shows its wallpaper again: a monitor has another one.
pub fn announce() {
    std::thread::spawn(|| {
        if let Some(p) = common() {
            crate::settings::sys::set_wallpaper(&p);
        }
        tell_explorer();
    });
}

/// Explorer draws its own desktop: while it is the shell it has to be told about each monitor.
pub fn tell_explorer() {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper};
    let walls = Walls::load();
    if !walls.differ() || !crate::shell::win::explorer_running() {
        return;
    }
    let all = monitors();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(d) = CoCreateInstance::<_, IDesktopWallpaper>(&DesktopWallpaper, None, CLSCTX_ALL) else { return };
        for i in 0..d.GetMonitorDevicePathCount().unwrap_or(0) {
            let Ok(id) = d.GetMonitorDevicePathAt(i) else { continue };
            if let Ok(r) = d.GetMonitorRECT(PCWSTR(id.0)) {
                let here = all.iter().find(|m| m.rect == [r.left, r.top, r.right, r.bottom]);
                if let Some(p) = here.and_then(|m| walls.own.get(&m.device)).filter(|p| p.is_file()) {
                    let _ = d.SetWallpaper(PCWSTR(id.0), &HSTRING::from(p.as_path()));
                }
            }
            CoTaskMemFree(Some(id.0 as *const _));
        }
    }
}

// ------------------------------------------------------------------ one after the other

fn pictures(folder: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| crate::shellops::can_be_wallpaper(&e.to_string_lossy().to_lowercase())) && p.is_file())
        .collect();
    v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    v
}

/// The next one. `dice`: any number, for a mixed order.
fn after<'a>(all: &'a [PathBuf], now: Option<&Path>, mixed: bool, dice: usize) -> Option<&'a PathBuf> {
    let at = now.and_then(|n| all.iter().position(|p| p == n));
    match (all.len(), at) {
        (0, _) => None,
        (1, Some(_)) => None,
        (n, Some(i)) if mixed => all.get((i + 1 + dice % (n - 1)) % n),
        (n, None) if mixed => all.get(dice % n),
        (n, i) => all.get(i.map_or(0, |i| (i + 1) % n)),
    }
}

/// Show the next picture of the folder. (Reads a folder and tells every window: not for the thread of the panel.)
pub fn next() {
    let mut w = Walls::load();
    let Some(folder) = w.folder.clone() else { return };
    let now = chrono::Local::now();
    w.since = now.timestamp();
    w.save();
    if let Some(p) = after(&pictures(&folder), common().as_deref(), w.mixed, now.timestamp_subsec_nanos() as usize / 100) {
        crate::settings::sys::set_wallpaper(p);
        tell_explorer();
    }
}

/// From the shell, every few seconds.
pub fn tick() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static BUSY: AtomicBool = AtomicBool::new(false);
    if !Walls::load().due(chrono::Local::now().timestamp()) || BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        next();
        BUSY.store(false, Ordering::Release);
    });
}

// ------------------------------------------------------------------ drawing

/// How the picture lies on the screen, as Windows would do it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Fit {
    Fill,
    Whole,
    Stretch,
    Tile,
    Middle,
    /// One picture over all monitors.
    Span,
}

fn fit() -> Fit {
    let k = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(r"Control Panel\Desktop").ok();
    let value = |n: &str| k.as_ref().and_then(|k| k.get_value::<String, _>(n).ok());
    if value("TileWallpaper").as_deref() == Some("1") {
        return Fit::Tile;
    }
    match value("WallpaperStyle").as_deref() {
        Some("2") => Fit::Stretch,
        Some("6") => Fit::Whole,
        Some("0") => Fit::Middle,
        Some("22") => Fit::Span,
        _ => Fit::Fill,
    }
}

/// The colour of the desktop, where the picture doesn't cover it.
fn ground() -> [u8; 3] {
    let v: Option<String> = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(r"Control Panel\Colors").ok().and_then(|k| k.get_value("Background").ok());
    let n: Vec<u8> = v.unwrap_or_default().split_whitespace().filter_map(|x| x.parse().ok()).collect();
    if n.len() == 3 { [n[0], n[1], n[2]] } else { [0, 0, 0] }
}

/// `part`: where the monitor is within all of them (x, y, and the size of all), for `Fit::Span`.
fn lay(img: &RgbaImage, w: u32, h: u32, fit: Fit, ground: [u8; 3], part: [u32; 4]) -> RgbaImage {
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let scaled = |s: f32| imageops::resize(img, ((iw * s).round() as u32).max(1), ((ih * s).round() as u32).max(1), imageops::FilterType::Triangle);
    // (Cut first, then made smaller: a large picture costs less.)
    let cover = |w: u32, h: u32| {
        let s = (w as f32 / iw).max(h as f32 / ih);
        let (cw, ch) = (((w as f32 / s).round() as u32).clamp(1, img.width()), ((h as f32 / s).round() as u32).clamp(1, img.height()));
        (cw, ch, (img.width() - cw) / 2, (img.height() - ch) / 2)
    };
    let cut = |x: u32, y: u32, cw: u32, ch: u32| imageops::resize(&*imageops::crop_imm(img, x, y, cw, ch), w, h, imageops::FilterType::Triangle);
    match fit {
        Fit::Stretch => return imageops::resize(img, w, h, imageops::FilterType::Triangle),
        Fit::Fill => {
            let (cw, ch, x, y) = cover(w, h);
            return cut(x, y, cw, ch);
        }
        Fit::Span => {
            let (cw, ch, x, y) = cover(part[2].max(1), part[3].max(1));
            let k = cw as f32 / part[2].max(1) as f32;
            let at = |v: u32| (v as f32 * k).round() as u32;
            let (px, py) = ((x + at(part[0])).min(img.width() - 1), (y + at(part[1])).min(img.height() - 1));
            let _ = ch;
            return cut(px, py, at(w).clamp(1, img.width() - px), at(h).clamp(1, img.height() - py));
        }
        _ => {}
    }
    let mut canvas = RgbaImage::from_pixel(w, h, image::Rgba([ground[0], ground[1], ground[2], 255]));
    let middle = |canvas: &mut RgbaImage, img: &RgbaImage| imageops::overlay(canvas, img, (w as i64 - img.width() as i64) / 2, (h as i64 - img.height() as i64) / 2);
    match fit {
        Fit::Tile => {
            for y in (0..h).step_by(img.height().max(1) as usize) {
                for x in (0..w).step_by(img.width().max(1) as usize) {
                    imageops::overlay(&mut canvas, img, x as i64, y as i64);
                }
            }
        }
        Fit::Whole => middle(&mut canvas, &scaled((w as f32 / iw).min(h as f32 / ih))),
        _ => middle(&mut canvas, img),
    }
    canvas
}

/// The wallpaper of the monitor that fills this part of the screen: width, height, RGBA.
pub fn draw(r: [i32; 4]) -> (usize, usize, Vec<u8>) {
    let (w, h) = ((r[2] - r[0]).max(1) as u32, (r[3] - r[1]).max(1) as u32);
    let path = picture_of(&device_of(&RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] }));
    let ground = ground();
    let picture = (!path.as_os_str().is_empty()).then(|| image::ImageReader::open(&path).ok()?.with_guessed_format().ok()?.decode().ok()).flatten();
    let out = match picture {
        Some(img) => {
            let all = monitors();
            let edge = |k: usize, max: bool| all.iter().map(|m| m.rect[k]).reduce(|a, b| if max { a.max(b) } else { a.min(b) }).unwrap_or(r[k]);
            let (x, y) = (edge(0, false), edge(1, false));
            let part = [(r[0] - x).max(0), (r[1] - y).max(0), edge(2, true) - x, edge(3, true) - y].map(|v| v.max(0) as u32);
            lay(&img.to_rgba8(), w, h, fit(), ground, part)
        }
        // No wallpaper, and no colour either: a gradient.
        None if path.as_os_str().is_empty() && ground == [0; 3] => RgbaImage::from_fn(w, h, |_, y| {
            let t = y as f32 / h as f32;
            let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
            image::Rgba([mix(0x1d, 0x0e), mix(0x2b, 0x4d), mix(0x3a, 0x6e), 255])
        }),
        None => RgbaImage::from_pixel(w, h, image::Rgba([ground[0], ground[1], ground[2], 255])),
    };
    (w as usize, h as usize, out.into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_come_back() {
        let mut w = Walls { folder: Some(r"C:\Zdjęcia = lato".into()), minutes: 30, mixed: true, since: 1_798_800_000, ..Walls::default() };
        w.own.insert(r"\\.\DISPLAY2".into(), r"D:\góry.jpg".into());
        assert_eq!(Walls::read(&w.write()), w);
        assert_eq!(Walls::read("minutes=x\non =a\nnonsense"), Walls::default());
    }

    #[test]
    fn when_the_next_one_comes() {
        let w = Walls { folder: Some("f".into()), minutes: 5, since: 1000, ..Walls::default() };
        assert!(!w.due(1299) && w.due(1300) && w.due(10), "also when the clock was set back");
        assert!(!Walls { minutes: 0, ..w.clone() }.due(99999) && !Walls { folder: None, ..w }.due(99999));
    }

    #[test]
    fn one_after_the_other() {
        let all: Vec<PathBuf> = ["a", "b", "c"].map(PathBuf::from).to_vec();
        let next = |now: &str, mixed, dice| after(&all, Some(Path::new(now)), mixed, dice).unwrap().to_str().unwrap().to_string();
        assert_eq!((next("a", false, 0), next("c", false, 0), next("?", false, 0)), ("b".into(), "a".into(), "a".into()));
        for dice in 0..20 {
            assert_ne!(next("b", true, dice), "b", "never the same again");
        }
        assert!(after(&all[..1], Some(Path::new("a")), true, 3).is_none() && after(&[], None, true, 3).is_none());
    }

    #[test]
    fn fits() {
        // Red at the left, blue at the right.
        let img = RgbaImage::from_fn(400, 100, |x, _| if x < 200 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
        let at = |fit, part, x: u32, y: u32| lay(&img, 100, 100, fit, [0, 255, 0], part).get_pixel(x, y).0[..3].to_vec();
        let one = [0, 0, 100, 100];
        assert_eq!((at(Fit::Fill, one, 10, 50), at(Fit::Fill, one, 90, 50)), (vec![255, 0, 0], vec![0, 0, 255]));
        assert_eq!(at(Fit::Whole, one, 10, 5), vec![0, 255, 0], "the desktop's colour above it");
        assert_eq!(at(Fit::Tile, one, 90, 50), vec![255, 0, 0]);
        // Two monitors side by side: the left one shows the left half only.
        assert_eq!((at(Fit::Span, [0, 0, 200, 50], 95, 20), at(Fit::Span, [100, 0, 200, 50], 5, 20)), (vec![255, 0, 0], vec![0, 0, 255]));
    }
}

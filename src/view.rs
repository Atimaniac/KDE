//! `delfin.exe --view <picture>`: a picture viewer. The other pictures of the
//! folder are a key away; wheel and drag zoom and move. It never changes the
//! file: turning is only for looking.
//!
//! Reading happens on another thread. Besides the picture itself that makes
//! halves of it (a half, a quarter, …): drawing a large photo small straight
//! from all its pixels would be slow and look rough.

use crate::i18n::{tr, trf};
use crate::ui::{Viewer, ViewerText};
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer, Timer};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// What is read by Delfin itself; the others are asked of Windows' codecs.
const OWN: &[&str] = &["png", "jpg", "jpeg", "jfif", "gif", "bmp", "webp", "ico", "tif", "tiff"];
const WINDOWS: &[&str] = &["heic", "heif", "avif", "jxl", "jxr", "wdp", "dds", "dng", "cr2", "cr3", "nef", "arw", "orf", "rw2"];
/// All frames of a moving picture may take this much memory; then it stands still.
const MAX_FRAMES: usize = 400 << 20;

/// Can the viewer show this kind of file?
pub fn can_show(ext: &str) -> bool {
    OWN.contains(&ext) || WINDOWS.contains(&ext)
}

fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// One frame: the picture and its halves.
#[derive(Clone)]
struct Frame {
    levels: Vec<Pixels>,
    ms: u32,
}

#[derive(Clone)]
struct Picture {
    frames: Vec<Frame>,
    width: u32,
    height: u32,
}

// ---------------------------------------------------------------- reading

fn levels(first: image::RgbaImage) -> Vec<Pixels> {
    let mut all = Vec::new();
    let mut now = first;
    loop {
        let (w, h) = now.dimensions();
        all.push(Pixels::clone_from_slice(now.as_raw(), w, h));
        if w.max(h) <= 600 {
            return all;
        }
        now = half(&now);
    }
}

/// Half as large: each pixel the mean of four (see-through ones count less).
fn half(src: &image::RgbaImage) -> image::RgbaImage {
    let (w, h) = src.dimensions();
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let from = src.as_raw();
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    let stride = w as usize * 4;
    for y in 0..nh as usize {
        let a = (y * 2).min(h as usize - 1) * stride;
        let b = (y * 2 + 1).min(h as usize - 1) * stride;
        for x in 0..nw as usize {
            let (l, r) = ((x * 2).min(w as usize - 1) * 4, (x * 2 + 1).min(w as usize - 1) * 4);
            let (mut sum, mut alpha) = ([0u32; 3], 0u32);
            for i in [a + l, a + r, b + l, b + r] {
                let k = from[i + 3] as u32;
                alpha += k;
                for c in 0..3 {
                    sum[c] += from[i + c] as u32 * k;
                }
            }
            let o = (y * nw as usize + x) * 4;
            for c in 0..3 {
                out[o + c] = (sum[c] + alpha / 2).checked_div(alpha).unwrap_or(0) as u8;
            }
            out[o + 3] = ((alpha + 2) / 4) as u8;
        }
    }
    image::RgbaImage::from_raw(nw, nh, out).unwrap_or_default()
}

fn still(img: image::RgbaImage) -> Picture {
    let (width, height) = img.dimensions();
    Picture { frames: vec![Frame { levels: levels(img), ms: 0 }], width, height }
}

/// The frames of a GIF or a WebP that moves.
fn moving(path: &Path, webp: bool) -> Option<Picture> {
    use image::AnimationDecoder;
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let frames = if webp {
        let d = image::codecs::webp::WebPDecoder::new(file).ok()?;
        if !d.has_animation() {
            return None;
        }
        d.into_frames()
    } else {
        image::codecs::gif::GifDecoder::new(file).ok()?.into_frames()
    };
    let mut out: Vec<Frame> = Vec::new();
    let (mut size, mut bytes) = ((0, 0), 0usize);
    for f in frames {
        let Ok(f) = f else { break };
        let (n, d) = f.delay().numer_denom_ms();
        // Very short ones mean "as fast as it goes", which browsers take as 100 ms.
        let ms = n / d.max(1);
        let ms = if ms < 20 { 100 } else { ms };
        let img = f.into_buffer();
        size = img.dimensions();
        bytes += img.as_raw().len() * 4 / 3;
        out.push(Frame { levels: levels(img), ms });
        if bytes > MAX_FRAMES {
            out.truncate(1);
            break;
        }
    }
    (!out.is_empty()).then_some(Picture { frames: out, width: size.0, height: size.1 })
}

fn read_own(path: &Path) -> Result<Picture, String> {
    use image::ImageDecoder;
    let e = |e: image::ImageError| e.to_string();
    let reader = image::ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    let webp = reader.format() == Some(image::ImageFormat::WebP);
    if webp || reader.format() == Some(image::ImageFormat::Gif) {
        if let Some(p) = moving(path, webp) {
            return Ok(p);
        }
    }
    let mut d = reader.into_decoder().map_err(e)?;
    // Cameras write how they were held instead of turning the photo.
    let turned = d.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(d).map_err(e)?;
    if let Some(o) = turned {
        img.apply_orientation(o);
    }
    Ok(still(img.into_rgba8()))
}

/// With Windows' codecs (HEIC, AVIF, camera files, as far as they are installed).
fn read_windows(path: &Path) -> Result<Picture, String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    let e = |e: windows::core::Error| e.message();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(e)?;
        let decoder = factory.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).map_err(e)?;
        let frame = decoder.GetFrame(0).map_err(e)?;
        let conv = factory.CreateFormatConverter().map_err(e)?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).map_err(e)?;
        let (mut w, mut h) = (0, 0);
        conv.GetSize(&mut w, &mut h).map_err(e)?;
        if w == 0 || h == 0 || w as u64 * h as u64 > 400_000_000 {
            return Err(tr("The picture is too large").into());
        }
        let mut px = vec![0u8; w as usize * h as usize * 4];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut px).map_err(e)?;
        image::RgbaImage::from_raw(w, h, px).map(still).ok_or_else(String::new)
    }
}

fn read(path: &Path) -> Result<Picture, String> {
    if OWN.contains(&ext_of(path).as_str()) {
        read_own(path).or_else(|e| read_windows(path).map_err(|_| e))
    } else {
        read_windows(path)
    }
}

/// The pictures of the folder, in the order of their names.
fn neighbours(path: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = path
        .parent()
        .and_then(|d| std::fs::read_dir(d).ok())
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| can_show(&ext_of(p)) && p.is_file()).collect())
        .unwrap_or_default();
    all.sort_by(|a, b| crate::fsops::natural_cmp(&name(a), &name(b)));
    if !all.iter().any(|p| p == path) {
        all.insert(0, path.to_path_buf());
    }
    all
}

fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn turn(p: &Pixels, clockwise: bool) -> Pixels {
    let (w, h) = (p.width() as usize, p.height() as usize);
    let from = p.as_slice();
    let mut out = Pixels::new(h as u32, w as u32);
    let to = out.make_mut_slice();
    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = if clockwise { (h - 1 - y, x) } else { (y, w - 1 - x) };
            to[ny * h + nx] = from[y * w + x];
        }
    }
    out
}

// ---------------------------------------------------------------- the window

struct View {
    ui: Viewer,
    files: Vec<PathBuf>,
    at: usize,
    shown: Option<Picture>,
    frame: usize,
    /// When the next frame is due.
    next_frame: Option<Instant>,
    level: usize,
    /// Read ahead: the pictures before and after.
    cache: HashMap<PathBuf, Result<Picture, String>>,
    asked: Vec<PathBuf>,
    tx: Sender<(PathBuf, Result<Picture, String>)>,
    note_until: Option<Instant>,
}

impl View {
    fn path(&self) -> Option<&PathBuf> {
        self.files.get(self.at)
    }

    fn ask(&mut self, p: PathBuf) {
        if self.cache.contains_key(&p) || self.asked.contains(&p) {
            return;
        }
        self.asked.push(p.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = read(&p);
            let _ = tx.send((p, r));
            crate::pace::nudge();
        });
    }

    fn go(&mut self, to: usize) {
        self.at = to;
        self.shown = None;
        self.next_frame = None;
        self.note_until = None;
        let Some(p) = self.path().cloned() else {
            self.ui.set_has_picture(false);
            self.ui.set_file_name("Delfin".into());
            self.ui.set_facts("".into());
            self.ui.set_many(false);
            return self.ui.set_note(tr("No pictures here").into());
        };
        self.ui.set_file_name(name(&p).into());
        self.ui.set_many(self.files.len() > 1);
        self.ui.set_can_wallpaper(crate::shellops::can_be_wallpaper(&ext_of(&p)));
        // (The picture before stays until this one is there: nothing flashes.)
        self.ask(p.clone());
        self.arrived();
        // Only the neighbours are worth keeping.
        let near = self.near();
        self.cache.retain(|k, _| *k == p || near.contains(k));
    }

    fn near(&self) -> Vec<PathBuf> {
        let n = self.files.len();
        if n < 2 {
            return Vec::new();
        }
        vec![self.files[(self.at + 1) % n].clone(), self.files[(self.at + n - 1) % n].clone()]
    }

    /// Show the picture if it has been read by now.
    fn arrived(&mut self) {
        if self.shown.is_some() {
            return;
        }
        let Some(p) = self.path().cloned() else { return };
        match self.cache.get(&p).cloned() {
            None => {
                if !self.ui.get_has_picture() {
                    self.ui.set_note(tr("Loading…").into());
                }
            }
            Some(Err(e)) => {
                self.ui.set_has_picture(false);
                self.ui.set_facts("".into());
                self.ui.set_note(trf("Can't show this picture: {}", &[&e]).into());
            }
            Some(Ok(pic)) => {
                self.ui.invoke_reset();
                self.ui.set_note("".into());
                self.show(pic);
                for q in self.near() {
                    self.ask(q);
                }
            }
        }
    }

    fn show(&mut self, pic: Picture) {
        let scale = self.ui.window().scale_factor();
        self.ui.set_pic_width(pic.width as f32 / scale);
        self.ui.set_pic_height(pic.height as f32 / scale);
        let size = self.path().and_then(|p| std::fs::metadata(p).ok()).map(|m| crate::fsops::fmt_size(m.len())).unwrap_or_default();
        self.ui.set_facts(format!("{} / {} · {} × {} · {size}", self.at + 1, self.files.len(), pic.width, pic.height).into());
        self.next_frame = (pic.frames.len() > 1).then(|| Instant::now() + Duration::from_millis(pic.frames[0].ms as u64));
        self.frame = 0;
        self.shown = Some(pic);
        self.ui.set_has_picture(true);
        self.level = usize::MAX;
        self.choose_level(self.ui.get_scale());
    }

    /// The smallest of the halves that still has a pixel for each on the screen.
    fn choose_level(&mut self, scale: f32) {
        let Some(f) = self.shown.as_ref().and_then(|p| p.frames.get(self.frame)) else { return };
        let mut level = 0;
        while level + 1 < f.levels.len() && 0.5f32.powi(level as i32 + 1) >= scale {
            level += 1;
        }
        if level != self.level {
            self.level = level;
            self.ui.set_picture(slint::Image::from_rgba8(f.levels[level].clone()));
        }
    }

    fn animate(&mut self) {
        let Some(due) = self.next_frame else { return };
        if Instant::now() < due {
            return;
        }
        let Some(p) = &self.shown else { return };
        self.frame = (self.frame + 1) % p.frames.len();
        let f = &p.frames[self.frame];
        self.next_frame = Some(due.max(Instant::now() - Duration::from_millis(200)) + Duration::from_millis(f.ms as u64));
        let level = self.level.min(f.levels.len() - 1);
        self.ui.set_picture(slint::Image::from_rgba8(f.levels[level].clone()));
    }

    fn rotate(&mut self, clockwise: bool) {
        let Some(mut p) = self.shown.take() else { return };
        for f in p.frames.iter_mut() {
            f.levels = f.levels.iter().map(|l| turn(l, clockwise)).collect();
        }
        (p.width, p.height) = (p.height, p.width);
        self.ui.invoke_reset();
        self.show(p);
    }

    fn say(&mut self, text: String) {
        self.ui.set_note(text.into());
        self.note_until = Some(Instant::now() + Duration::from_secs(3));
    }

    fn trash(&mut self) {
        let Some(p) = self.path().cloned() else { return };
        match trash::delete(&p) {
            Ok(()) => {
                self.files.remove(self.at);
                self.cache.remove(&p);
                let to = if self.at < self.files.len() { self.at } else { 0 };
                self.go(to);
                if !self.files.is_empty() {
                    self.say(trf("Moved to Trash: {}", &[&name(&p)]));
                }
            }
            Err(e) => self.say(e.to_string()),
        }
    }
}

pub fn run(path: PathBuf) -> Result<(), slint::PlatformError> {
    let path = std::path::absolute(&path).unwrap_or(path);
    let ui = Viewer::new()?;
    ui.set_texts(ViewerText {
        prev: tr("Previous picture").into(),
        next: tr("Next picture").into(),
        out: tr("Zoom out").into(),
        r#in: tr("Zoom in").into(),
        fit: tr("Fit the window").into(),
        full_size: tr("Actual size").into(),
        left: tr("Turn left").into(),
        right: tr("Turn right").into(),
        wallpaper: tr("Set as Wallpaper").into(),
        trash: tr("Move to Trash").into(),
        open_with: tr("Open With…").into(),
        full_screen: tr("Full screen").into(),
    });
    let (tx, rx) = channel();
    let files = neighbours(&path);
    let at = files.iter().position(|p| *p == path).unwrap_or(0);
    let view = Rc::new(RefCell::new(View {
        ui: ui.clone_strong(),
        files,
        at,
        shown: None,
        frame: 0,
        next_frame: None,
        level: 0,
        cache: HashMap::new(),
        asked: Vec::new(),
        tx,
        note_until: None,
    }));

    macro_rules! on {
        ($name:ident, |$v:ident $(, $arg:ident)*| $body:expr) => {{
            let view = view.clone();
            ui.$name(move |$($arg),*| {
                #[allow(unused_mut)]
                let Ok(mut $v) = view.try_borrow_mut() else { return };
                $body;
            });
        }};
    }
    on!(on_step, |v, by| {
        let n = v.files.len();
        if n > 1 {
            let to = if by < 0 { (v.at + n - 1) % n } else { (v.at + 1) % n };
            v.go(to);
        }
    });
    on!(on_first, |v, first| {
        let to = if first { 0 } else { v.files.len().saturating_sub(1) };
        v.go(to);
    });
    on!(on_rotate, |v, q| v.rotate(q > 0));
    on!(on_trash, |v| v.trash());
    on!(on_wallpaper, |v| if let Some(p) = v.path().cloned() {
        let text = if crate::shellops::set_wallpaper(&p) { tr("Wallpaper set") } else { tr("Couldn't set the wallpaper") };
        v.say(text.into());
    });
    on!(on_open_with, |v| if let Some(p) = v.path() {
        crate::shellops::open_with(p)
    });
    on!(on_copy, |v| if let Some(p) = v.path().cloned() {
        if crate::shellops::set_files(&[p], false) {
            v.say(tr("Copied").into());
        }
    });
    {
        // Set while something else of the view runs (a new picture): look a moment later.
        let view = view.clone();
        ui.on_scale_changed(move |_| {
            let view = view.clone();
            Timer::single_shot(Duration::ZERO, move || {
                if let Ok(mut v) = view.try_borrow_mut() {
                    let k = v.ui.get_scale();
                    v.choose_level(k);
                }
            });
        });
    }
    let weak = ui.as_weak();
    ui.on_toggle_full(move || {
        if let Some(ui) = weak.upgrade() {
            let on = !ui.get_full();
            ui.set_full(on);
            ui.window().set_fullscreen(on);
        }
    });
    let weak = ui.as_weak();
    ui.on_close_requested(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
    });

    let v = view.clone();
    let poll = crate::pace::start(15, 150, move || {
        let Ok(mut v) = v.try_borrow_mut() else { return true };
        let mut any = false;
        while let Ok((p, r)) = rx.try_recv() {
            v.asked.retain(|q| *q != p);
            v.cache.insert(p, r);
            any = true;
        }
        if any {
            v.arrived();
        }
        v.animate();
        if v.note_until.is_some_and(|t| Instant::now() > t) {
            v.note_until = None;
            v.ui.set_note("".into());
        }
        // (A moving picture.)
        v.next_frame.is_some()
    });

    view.borrow_mut().go(at);
    let title = ui.get_file_name().to_string();
    ui.window().set_size(slint::LogicalSize::new(1000.0, 700.0));
    crate::ui::centre(ui.window(), 1000.0, 700.0);
    crate::glass::dress(&ui);
    ui.show()?;
    crate::ui::own_title_bar(&ui, &title);
    let r = slint::run_event_loop();
    drop(poll);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves() {
        let img = image::RgbaImage::from_fn(1300, 700, |x, _| if x % 2 == 0 { image::Rgba([0, 0, 0, 255]) } else { image::Rgba([200, 100, 50, 255]) });
        let l = levels(img);
        assert_eq!(l.iter().map(|p| (p.width(), p.height())).collect::<Vec<_>>(), [(1300, 700), (650, 350), (325, 175)]);
        let p = l[1].as_slice()[10];
        assert_eq!((p.r, p.g, p.b, p.a), (100, 50, 25, 255));
        // Only the visible ones count for the colour.
        let mut img = image::RgbaImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgba([240, 0, 0, 255]));
        assert_eq!(half(&img).get_pixel(0, 0).0, [240, 0, 0, 64]);
    }

    #[test]
    fn turning() {
        let mut p = Pixels::new(2, 1);
        p.make_mut_slice()[0].r = 1;
        p.make_mut_slice()[1].r = 2;
        let r = |p: &Pixels| p.as_slice().iter().map(|c| c.r).collect::<Vec<_>>();
        let t = turn(&p, true);
        assert_eq!((t.width(), t.height(), r(&t)), (1, 2, vec![1, 2]));
        assert_eq!(r(&turn(&p, false)), [2, 1]);
        assert_eq!(r(&turn(&turn(&p, true), false)), r(&p));
    }

    #[test]
    fn reads_and_lists() {
        let dir = std::env::temp_dir().join(format!("delfin-view-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["p10.png", "p2.png", "p1.png"] {
            image::RgbaImage::from_pixel(30, 20, image::Rgba([9, 8, 7, 255])).save(dir.join(n)).unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        let names: Vec<String> = neighbours(&dir.join("p2.png")).iter().map(|p| name(p)).collect();
        let pic = read(&dir.join("p1.png"));
        let bad = read(&dir.join("notes.txt")).is_err();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(names, ["p1.png", "p2.png", "p10.png"]);
        let pic = pic.unwrap();
        assert_eq!((pic.width, pic.height, pic.frames.len()), (30, 20, 1));
        assert!(bad);
    }
}

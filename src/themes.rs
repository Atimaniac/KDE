//! Themes: a look as a whole, what COSMIC calls a constellation: wallpaper,
//! colours, corners, font and icons. Some come with Delfin; others are saved
//! from the look in use, or read from a file: Delfin's own (`.delfin-theme`, a
//! zip with `theme.ini` and the wallpaper) or COSMIC's (`.ron`, as Settings of
//! COSMIC exports them).

use crate::config::{Config, ACCENTS, ICONS};
use crate::i18n::{tr, trf};
use crate::paint::{Motif, Paint};
use crate::palette::{hex, mix, Own, Palette};
use image::{imageops, Rgba, RgbaImage};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const ENDING: &str = "delfin-theme";
/// No wallpaper is larger; a zip may claim anything.
const MOST: u64 = 80 << 20;

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Bundle {
    pub name: String,
    pub dark: bool,
    pub accent: u8,
    pub corners: u8,
    pub own: Own,
    pub font: String,
    pub mono: String,
    pub icons: u8,
    /// Only COSMIC's themes say something about these: the gap between tiled windows, the line around the active one.
    pub gap: Option<u8>,
    pub hint: Option<u8>,
    /// Its wallpaper is painted…
    pub paint: Option<Paint>,
    /// …or in the file the theme comes from.
    pub file: Option<PathBuf>,
}

/// Those that come along.
pub fn built_in() -> Vec<Bundle> {
    let sky = |seed, colours| Some(Paint { motif: Motif::Sky, colours, seed });
    let hills = |seed, colours| Some(Paint { motif: Motif::Hills, colours, seed });
    let own = |accent, bg, card| Own { accent: Some(accent), bg: Some(bg), card: Some(card), text: None };
    let t = |name: &str, dark, own, paint| Bundle { name: name.into(), dark, own, paint, ..Bundle::default() };
    vec![
        t("Deep space", true, Own::default(), sky(11, [0x070b14, 0x14506a, 0x3a3f9a, 0x8fe3ea])),
        t("Morning mist", false, Own::default(), hills(4, [0xf3d9c4, 0xfdf3e6, 0x9db8bd, 0x2f5a63])),
        Bundle { icons: 2, ..t("Nebula", true, own(0xe79cfe, 0x1a1422, 0x2c2338), sky(23, [0x0c0716, 0x4a1f6e, 0xb0357f, 0xffc2e2])) },
        Bundle { icons: 2, ..t("Embers", true, own(0xffb066, 0x1f1815, 0x322723), hills(9, [0x2a1630, 0xe8794a, 0x8a3b3a, 0x170d12])) },
        Bundle { icons: 2, ..t("Forest", true, own(0x92cf9c, 0x151c18, 0x243029), hills(31, [0x1f3d4a, 0xa9c9a4, 0x4d7f68, 0x0b1a17])) },
        Bundle { icons: 2, ..t("Ocean", true, own(0x7db8ff, 0x0f1826, 0x1c2a40), sky(47, [0x030914, 0x0d3f78, 0x1a8a9c, 0xbfe9ff])) },
        Bundle { icons: 2, ..t("Cherry blossom", false, own(0xa8325e, 0xf0dde3, 0xfcf3f6), hills(15, [0xf9c9d4, 0xfff1ef, 0xd58aa3, 0x6d3350])) },
        Bundle { accent: 8, corners: 2, ..t("Graphite", true, Own { bg: Some(0x161616), card: Some(0x262626), ..Own::default() }, hills(52, [0x2b2d30, 0x8d9196, 0x4a4d52, 0x0d0e10])) },
    ]
}

fn folder() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("delfin").join("themes"))
}

/// The folder of the themes that were saved or read, made if it isn't there.
pub fn make_folder() -> Option<PathBuf> {
    let f = folder()?;
    std::fs::create_dir_all(&f).ok()?;
    Some(f)
}

/// Those that come along, then the ones of the user.
pub fn all() -> Vec<Bundle> {
    let mut own: Vec<PathBuf> = folder()
        .and_then(|f| std::fs::read_dir(f).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == ENDING))
        .collect();
    own.sort();
    built_in().into_iter().chain(own.iter().filter_map(|p| read(p).ok())).collect()
}

/// A name that can be one of a file.
fn plain(name: &str) -> String {
    let s: String = name.chars().filter(|c| !c.is_control() && !r#"\/:*?"<>|"#.contains(*c)).take(60).collect();
    let s = s.trim().trim_end_matches('.').trim();
    if s.is_empty() { tr("Theme").to_string() } else { s.to_string() }
}

// ------------------------------------------------------------------ files

fn write_ini(b: &Bundle) -> String {
    let mut s = format!("name={}\ndark={}\naccent={}\ncorners={}\ncolours={}\nicons={}\n", b.name, b.dark as u8, b.accent, b.corners, b.own.write(), b.icons);
    for (k, v) in [("font", &b.font), ("mono", &b.mono)] {
        if !v.is_empty() {
            s += &format!("{k}={v}\n");
        }
    }
    for (k, v) in [("gap", b.gap), ("hint", b.hint)] {
        if let Some(v) = v {
            s += &format!("{k}={v}\n");
        }
    }
    s
}

fn read_ini(text: &str) -> Bundle {
    let mut b = Bundle { dark: true, ..Bundle::default() };
    let line = |v: &str| v.chars().filter(|c| !c.is_control()).take(80).collect::<String>();
    for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
        let v = v.trim();
        let n = |most: usize| v.parse::<u8>().ok().filter(|n| (*n as usize) < most).unwrap_or(0);
        match k.trim() {
            "name" => b.name = plain(v),
            "dark" => b.dark = v == "1",
            "accent" => b.accent = n(ACCENTS.len()),
            "corners" => b.corners = n(3),
            "colours" => b.own = Own::read(v),
            "icons" => b.icons = n(ICONS.len()),
            "font" => b.font = line(v),
            "mono" => b.mono = line(v),
            "gap" => b.gap = Some(n(33)),
            "hint" => b.hint = Some(n(13)),
            _ => {}
        }
    }
    b
}

fn open_zip(p: &Path) -> Result<zip::ZipArchive<std::fs::File>, String> {
    std::fs::File::open(p).map_err(|e| e.to_string()).and_then(|f| zip::ZipArchive::new(f).map_err(|e| e.to_string()))
}

/// The wallpaper in the file of a theme, and its ending.
fn packed_picture(p: &Path) -> Option<(String, Vec<u8>)> {
    let mut z = open_zip(p).ok()?;
    let name = z.file_names().find(|n| n.strip_prefix("wallpaper.").is_some_and(crate::shellops::can_be_wallpaper))?.to_string();
    let mut out = Vec::new();
    z.by_name(&name).ok()?.take(MOST).read_to_end(&mut out).ok()?;
    Some((name["wallpaper.".len()..].to_string(), out))
}

/// Whether there is a wallpaper in the file of a theme.
pub fn has_picture(p: &Path) -> bool {
    open_zip(p).is_ok_and(|z| z.file_names().any(|n| n.strip_prefix("wallpaper.").is_some_and(crate::shellops::can_be_wallpaper)))
}

/// A theme from a file of Delfin or of COSMIC.
pub fn read(p: &Path) -> Result<Bundle, String> {
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ron")) {
        let text = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
        return from_cosmic(&text, &stem).ok_or_else(|| tr("This is not a theme of COSMIC.").to_string());
    }
    let mut text = String::new();
    open_zip(p)?.by_name("theme.ini").map_err(|_| tr("This is not a theme.").to_string())?.take(1 << 16).read_to_string(&mut text).map_err(|e| e.to_string())?;
    let mut b = read_ini(&text);
    if b.name.is_empty() {
        b.name = plain(&stem);
    }
    b.file = Some(p.to_path_buf());
    Ok(b)
}

/// Save a theme among those of the user. `picture`: its wallpaper.
pub fn keep(b: &Bundle, picture: Option<&Path>) -> Result<PathBuf, String> {
    let to = make_folder().ok_or("no folder")?.join(format!("{}.{ENDING}", plain(&b.name)));
    let picture = picture.and_then(|p| {
        let ext = p.extension()?.to_string_lossy().to_lowercase();
        let small = std::fs::metadata(p).is_ok_and(|m| m.len() <= MOST);
        (small && crate::shellops::can_be_wallpaper(&ext)).then(|| std::fs::read(p).ok().map(|d| (ext, d))).flatten()
    });
    write(&to, b, picture)?;
    Ok(to)
}

fn write(to: &Path, b: &Bundle, picture: Option<(String, Vec<u8>)>) -> Result<(), String> {
    let half = to.with_extension("part");
    let done = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut z = zip::ZipWriter::new(std::fs::File::create(&half)?);
        z.start_file("theme.ini", zip::write::SimpleFileOptions::default())?;
        z.write_all(write_ini(b).as_bytes())?;
        if let Some((ext, data)) = picture {
            z.start_file(format!("wallpaper.{ext}"), zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored))?;
            z.write_all(&data)?;
        }
        z.finish()?;
        std::fs::rename(&half, to)?;
        Ok(())
    })();
    done.map_err(|e| {
        let _ = std::fs::remove_file(&half);
        e.to_string()
    })
}

// ------------------------------------------------------------------ COSMIC's files

/// The fields of the outermost brackets of a RON file, each with its text.
fn fields(text: &str) -> Vec<(&str, &str)> {
    let Some(start) = text.find('(') else { return Vec::new() };
    let body = &text[start + 1..];
    let (mut depth, mut quoted, mut escaped, mut from, mut colon) = (0i32, false, false, 0, None);
    let mut out = Vec::new();
    for (i, c) in body.char_indices() {
        if quoted {
            (quoted, escaped) = (escaped || c != '"', c == '\\' && !escaped);
            continue;
        }
        let end = depth == 0 && matches!(c, ',' | ')');
        if end {
            if let Some(at) = colon.take() {
                out.push((body[from..at].trim(), body[at + 1..i].trim()));
            }
            from = i + 1;
            if c == ')' {
                break;
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ':' if depth == 0 && colon.is_none() => colon = Some(i),
            _ => {}
        }
    }
    out
}

/// `Some((red: 1.0, green: 0.6, blue: 0.1))` or `Some("#ff9f1c")`.
fn colour(v: &str) -> Option<u32> {
    let v = v.trim();
    if v.is_empty() || v == "None" {
        return None;
    }
    if let Some(at) = v.find('#') {
        return hex(v[at..].split('"').next()?);
    }
    let part = |name: &str| -> Option<u32> {
        let rest = v[v.find(name)? + name.len()..].trim_start().strip_prefix(':')?.trim_start();
        let n: f32 = rest.split([',', ')']).next()?.trim().parse().ok()?;
        n.is_finite().then(|| (n.clamp(0.0, 1.0) * 255.0).round() as u32)
    };
    Some(part("red")? << 16 | part("green")? << 8 | part("blue")?)
}

fn from_cosmic(text: &str, name: &str) -> Option<Bundle> {
    let all = fields(text);
    let get = |k: &str| all.iter().find(|f| f.0 == k).map(|f| f.1);
    let palette = get("palette")?;
    let numbers = |v: &str| -> Vec<f32> { v.split(|c: char| !c.is_ascii_digit() && c != '.').filter_map(|n| n.parse().ok()).collect() };
    let round = get("corner_radii").and_then(|v| fields(v).into_iter().find(|f| f.0 == "radius_m").and_then(|f| numbers(f.1).first().copied()));
    let family = |k: &str| get(k).and_then(|v| fields(v).into_iter().find(|f| f.0 == "family").map(|f| f.1.trim_matches('"').to_string())).unwrap_or_default();
    Some(Bundle {
        name: plain(name),
        dark: palette.contains("Dark"),
        corners: round.map_or(0, |r| if r >= 12.0 { 0 } else if r >= 5.0 { 1 } else { 2 }),
        own: Own { accent: get("accent").and_then(colour), bg: get("bg_color").and_then(colour), card: get("primary_container_bg").and_then(colour), text: get("text_tint").and_then(colour) },
        // (COSMIC's usual fonts are Delfin's usual ones.)
        font: Some(family("font")).filter(|f| f != crate::config::FONT).unwrap_or_default(),
        mono: Some(family("mono_font")).filter(|f| !f.contains("Noto Sans Mono")).unwrap_or_default(),
        gap: get("gaps").and_then(|v| numbers(v).last().map(|n| n.min(32.0) as u8)),
        hint: get("active_hint").and_then(|v| v.parse::<u32>().ok()).map(|n| n.min(12) as u8),
        ..Bundle::default()
    })
}

// ------------------------------------------------------------------ in use

/// The look in use, as a theme.
pub fn of_now(name: &str) -> Bundle {
    let c = Config::load();
    Bundle { name: plain(name), dark: c.dark, accent: c.accent, corners: c.corners, own: c.own[c.dark as usize], font: c.font, mono: c.mono, icons: c.icons, ..Bundle::default() }
}

impl Bundle {
    /// Whether the look in use is this one (but for the wallpaper).
    pub fn is(&self, c: &Config) -> bool {
        (self.dark, self.corners, self.own, self.icons) == (c.dark, c.corners, c.own[c.dark as usize], c.icons)
            && (self.accent == c.accent || self.own.accent.is_some())
            && self.font == c.font
            && self.mono == c.mono
    }

    pub fn palette(&self) -> Palette {
        let mut c = Config { dark: self.dark, accent: self.accent, ..Config::default() };
        c.own[self.dark as usize] = self.own;
        c.palette()
    }

    /// Put it into the settings (not the wallpaper: that may take a second).
    pub fn apply(&self, c: &mut Config) {
        c.dark = self.dark;
        c.accent = self.accent;
        c.corners = self.corners;
        c.own[self.dark as usize] = self.own;
        c.font = self.font.clone();
        c.mono = self.mono.clone();
        c.icons = self.icons;
    }

    /// Its wallpaper as a file of its own, in this size when it is painted. None: it has none.
    pub fn wallpaper(&self, w: u32, h: u32) -> Option<PathBuf> {
        let dir = make_folder()?.join("wallpapers");
        std::fs::create_dir_all(&dir).ok()?;
        if let Some(p) = &self.paint {
            let to = dir.join(format!("{} {w}x{h}.png", self.name));
            if !to.is_file() {
                let half = to.with_extension("part");
                crate::paint::paint(p, w, h).save_with_format(&half, image::ImageFormat::Png).ok()?;
                std::fs::rename(&half, &to).ok()?;
            }
            return Some(to);
        }
        let (ext, data) = packed_picture(self.file.as_ref()?)?;
        let to = dir.join(format!("{}.{ext}", plain(&self.name)));
        if std::fs::read(&to).ok().as_ref() != Some(&data) {
            std::fs::write(&to, data).ok()?;
        }
        Some(to)
    }

    /// A small picture of a desktop that looks like this.
    pub fn preview(&self, w: u32, h: u32) -> RgbaImage {
        let c = self.palette();
        let paper = match &self.paint {
            Some(p) => Some(image::DynamicImage::ImageRgb8(crate::paint::paint(p, w, h))),
            None => self.file.as_ref().and_then(|f| packed_picture(f)).and_then(|d| image::load_from_memory(&d.1).ok()),
        };
        let mut img = match paper {
            Some(p) => p.resize_to_fill(w, h, imageops::FilterType::Triangle).to_rgba8(),
            None => {
                let (a, b) = (mix(c.bg, c.accent, 0.55), mix(c.bg, c.accent, 0.08));
                RgbaImage::from_fn(w, h, |x, y| solid(mix(a, b, (x as f32 / w as f32 + y as f32 / h as f32) / 2.0)))
            }
        };
        let k = h as f32 / 144.0;
        let round = [5.0, 2.5, 1.0][self.corners.min(2) as usize] * k;
        let mut put = |x: f32, y: f32, bw: f32, bh: f32, r: f32, c: u32| boxed(&mut img, [x * k, y * k, bw * k, bh * k], r, c);
        let wide = w as f32 / k;
        // The panel, a window with a field and a button, the dock.
        put(0.0, 0.0, wide, 9.0, 0.0, c.bg);
        put(wide / 2.0 - 12.0, 3.5, 24.0, 2.0, k, c.text);
        let (x, y, ww) = (wide / 2.0 - 62.0, 28.0, 124.0);
        put(x - 1.0, y - 1.0, ww + 2.0, 74.0, round + k, c.accent);
        put(x, y, ww, 72.0, round, c.bg);
        put(x + 8.0, y + 8.0, 46.0, 4.0, 2.0 * k, c.text);
        put(x + 8.0, y + 18.0, ww - 16.0, 30.0, round, c.card);
        put(x + 14.0, y + 24.0, 60.0, 3.0, 1.5 * k, c.dim);
        put(x + 14.0, y + 32.0, 40.0, 3.0, 1.5 * k, c.dim);
        put(x + ww - 46.0, y + 55.0, 38.0, 10.0, if self.corners == 0 { 5.0 * k } else { round }, c.accent);
        put(wide / 2.0 - 46.0, 118.0, 92.0, 18.0, if self.corners == 0 { 6.0 * k } else { round }, c.bg);
        for i in 0..5 {
            put(wide / 2.0 - 39.0 + 16.8 * i as f32, 121.5, 11.0, 11.0, 2.5 * k, if i == 2 { c.accent } else { c.chosen });
        }
        img
    }
}

fn solid(c: u32) -> Rgba<u8> {
    Rgba([(c >> 16) as u8, (c >> 8) as u8, c as u8, 255])
}

/// A box with round corners.
fn boxed(img: &mut RgbaImage, [x, y, w, h]: [f32; 4], r: f32, c: u32) {
    let r = r.min(w / 2.0).min(h / 2.0);
    for py in y.floor().max(0.0) as u32..((y + h).ceil() as u32).min(img.height()) {
        for px in x.floor().max(0.0) as u32..((x + w).ceil() as u32).min(img.width()) {
            let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
            let (dx, dy) = ((x + r - cx).max(cx - (x + w - r)).max(0.0), (y + r - cy).max(cy - (y + h - r)).max(0.0));
            let inside = (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            let edge = (cx - x + 0.5).min(x + w - cx + 0.5).min(cy - y + 0.5).min(y + h - cy + 0.5).clamp(0.0, 1.0);
            let a = if r > 0.0 { inside.min(edge) } else { edge };
            let p = img.get_pixel_mut(px, py);
            let under = (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32;
            *p = solid(mix(under, c, a));
        }
    }
}

/// A name that isn't taken yet.
pub fn free_name() -> String {
    let taken = |n: &str| folder().is_some_and(|f| f.join(format!("{}.{ENDING}", plain(n))).exists());
    (1..1000).map(|i| trf("My theme {}", &[&i])).find(|n| !taken(n)).unwrap_or_else(|| tr("Theme").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As COSMIC Settings writes them (shortened; numbers as colours).
    const OLD: &str = r#"(
    palette: Dark((
        name: "cosmic-dark",
        blue: (red: 0.58, green: 0.92, blue: 0.92, alpha: 1.0),
        accent: (red: 0.0, green: 0.0, blue: 0.0, alpha: 1.0),
    )),
    spacing: (space_none: 0, space_m: 24),
    corner_radii: (
        radius_0: (0.0, 0.0, 0.0, 0.0),
        radius_m: (2.0, 2.0, 2.0, 2.0),
    ),
    neutral_tint: Some((red: 0.14, green: 0.13, blue: 0.14)),
    bg_color: Some((red: 0.14117648, green: 0.13725491, blue: 0.14117648, alpha: 1.0)),
    primary_container_bg: Some((
        red: 0.19215687,
        green: 0.1882353,
        blue: 0.19215687,
        alpha: 1.0,
    )),
    text_tint: None,
    accent: Some((red: 1.0, green: 0.62352943, blue: 0.10980392)),
    is_frosted: false,
    gaps: (0, 12),
    active_hint: 6,
    window_hint: None,
)"#;

    #[test]
    fn cosmic_themes() {
        let b = from_cosmic(OLD, "Factorio: nowy?").unwrap();
        assert_eq!((b.name.as_str(), b.dark, b.corners), ("Factorio nowy", true, 2));
        assert_eq!(b.own, Own { accent: Some(0xff9f1c), bg: Some(0x242324), card: Some(0x313031), text: None });
        assert_eq!((b.gap, b.hint), (Some(12), Some(6)));
        // The newer way: colours as text, and fonts.
        let new = r##"(palette: Light((name: "x (y), z: \" q")), corner_radii: (radius_m: (8.0,8.0,8.0,8.0)), accent: Some("#a8325eff"), bg_color: Some("#F0DDE3FF"), font: (family: "Inter", weight: Normal), mono_font: (family: "Noto Sans Mono", weight: Normal), gaps: (0, 8), active_hint: 3)"##;
        let b = from_cosmic(new, "n").unwrap();
        assert_eq!((b.dark, b.corners, b.own.accent, b.own.bg, b.font.as_str(), b.mono.as_str(), b.gap), (false, 1, Some(0xa8325e), Some(0xf0dde3), "Inter", "", Some(8)));
        for bad in ["", "(", "()", "nonsense", "(name: \"", "(accent: Some(", "((((((", "{\"a\": 1}"] {
            assert!(from_cosmic(bad, "n").is_none(), "{bad}");
        }
    }

    /// `DELFIN_RON=file`: a real one.
    #[test]
    fn a_real_file() {
        let Some(f) = std::env::var_os("DELFIN_RON") else { return };
        let b = read(Path::new(&f)).unwrap();
        println!("{b:?}");
        assert!(b.own.accent.is_some() && b.own.bg.is_some());
    }

    #[test]
    fn written_and_read() {
        let dir = std::env::temp_dir().join(format!("delfin-theme-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for b in built_in() {
            assert_eq!(read_ini(&write_ini(&b)), Bundle { paint: None, ..b.clone() });
            let p = b.palette();
            assert!(crate::palette::contrast(p.text, p.bg) >= 7.0 && crate::palette::contrast(p.accent, p.bg) >= 3.0, "{}", b.name);
        }
        let b = Bundle { name: "Żółty".into(), font: "Inter".into(), gap: Some(4), ..built_in()[2].clone() };
        let f = dir.join("a.delfin-theme");
        write(&f, &b, Some(("png".into(), vec![1, 2, 3]))).unwrap();
        assert_eq!(read(&f).unwrap(), Bundle { paint: None, file: Some(f.clone()), ..b });
        assert_eq!(packed_picture(&f), Some(("png".into(), vec![1, 2, 3])));
        std::fs::write(&f, b"not a zip").unwrap();
        assert!(read(&f).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_of_files() {
        assert_eq!((plain(r"..\..\a/b:c"), plain(" x. ")), ("....abc".to_string(), "x".to_string()));
        assert!(!plain("...").is_empty());
    }

    #[test]
    fn in_use() {
        let mut c = Config::default();
        for b in built_in() {
            b.apply(&mut c);
            assert!(b.is(&c));
        }
        assert!(!built_in()[0].is(&c));
    }
}

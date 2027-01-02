//! Themes, the page where one is put together, and the wallpapers of the
//! monitors and of a slideshow.

use super::rows::{Ev, Rows};
use super::{ico, picture, spawn, sys, take, Page, Pixels, Settings, Slot};
use crate::config::{Config, ACCENTS, FONT, ICONS, MONO};
use crate::i18n::{tr, trf};
use crate::palette::{hex, Own};
use crate::shell::panelcfg::PanelCfg;
use crate::themes::{self, Bundle};
use crate::ui::{SetPicture, SetRow};
use crate::wall::{self, Walls};
use slint::{Color, Image, ModelRc, VecModel};
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Default)]
pub struct Look {
    themes: Vec<Bundle>,
    /// Their small pictures, painted on another thread.
    drawn: Slot<Vec<(Bundle, Pixels)>>,
    shown: Vec<(Bundle, Image)>,
    m_themes: Rc<VecModel<SetPicture>>,
    /// A theme's wallpaper that is being painted, or why not.
    paper: Slot<Option<PathBuf>>,
    /// The colour whose picker is open.
    open: usize,
    name: String,
    fonts: Slot<[Vec<String>; 2]>,
    fonts_v: [Vec<String>; 2],
    walls: Walls,
    monitors: Vec<wall::Screen>,
    /// When the wallpaper was last looked at.
    looked: Option<std::time::Instant>,
}

/// The fonts of this PC, and those among them whose letters are all equally wide.
fn fonts() -> [Vec<String>; 2] {
    use windows_sys::Win32::Foundation::LPARAM;
    use windows_sys::Win32::Graphics::Gdi::{EnumFontFamiliesExW, GetDC, ReleaseDC, LOGFONTW, TEXTMETRICW};
    unsafe extern "system" fn each(f: *const LOGFONTW, _: *const TEXTMETRICW, _: u32, to: LPARAM) -> i32 {
        let (f, to) = (&*f, &mut *(to as *mut [Vec<String>; 2]));
        let n = f.lfFaceName.iter().position(|c| *c == 0).unwrap_or(f.lfFaceName.len());
        let name = String::from_utf16_lossy(&f.lfFaceName[..n]);
        // (Names with @ are for writing from top to bottom; signs are no font for texts.)
        if !name.starts_with('@') && f.lfCharSet != 2 {
            if f.lfPitchAndFamily & 3 == 1 {
                to[1].push(name.clone());
            }
            to[0].push(name);
        }
        1
    }
    let mut out: [Vec<String>; 2] = [Vec::new(), Vec::new()];
    unsafe {
        let dc = GetDC(std::ptr::null_mut());
        let mut all: LOGFONTW = std::mem::zeroed();
        all.lfCharSet = 1; // every one
        EnumFontFamiliesExW(dc, &all, Some(each), &mut out as *mut _ as LPARAM, 0);
        ReleaseDC(std::ptr::null_mut(), dc);
    }
    for v in &mut out {
        v.sort_by_key(|n| n.to_lowercase());
        v.dedup();
    }
    out
}

fn ink(c: u32) -> Color {
    Color::from_argb_encoded(0xff00_0000 | c)
}

/// The colours that can be chosen: what it is called, and where it is kept.
type Part = (&'static str, &'static str, fn(&mut Own) -> &mut Option<u32>);
const PARTS: [Part; 4] = [
    ("Accent color", "Of buttons, selected things and the line around the active window", |o| &mut o.accent),
    ("Window background", "Also of the panel, the dock and the title bars", |o| &mut o.bg),
    ("Container background", "Of lists, cards and fields", |o| &mut o.card),
    ("Text tint", "Made lighter or darker until it can be read", |o| &mut o.text),
];

impl Settings {
    pub(super) fn look_enter(&mut self) {
        self.cached.look = Config::load();
        self.cached.panel = PanelCfg::load();
        self.look.walls = Walls::load();
        self.look.monitors = wall::monitors();
        self.look.name = themes::free_name();
        self.list_themes();
        if self.look.fonts_v[0].is_empty() {
            self.look.fonts = spawn(fonts);
        }
    }

    fn list_themes(&mut self) {
        let all = themes::all();
        if all != self.look.themes || self.look.shown.is_empty() {
            self.look.themes = all.clone();
            self.look.drawn = spawn(move || {
                all.into_iter()
                    .map(|b| {
                        let p = b.preview(256, 144);
                        (b, (p.width() as usize, p.height() as usize, p.into_raw()))
                    })
                    .collect()
            });
        }
    }

    pub(super) fn look_poll(&mut self) {
        if let Some(list) = take(&self.look.drawn) {
            self.look.shown = list.into_iter().filter_map(|(b, (w, h, px))| Some((b, picture(w, h, &px)?))).collect();
        }
        // The slideshow went on, or another program chose a wallpaper.
        if self.page == Page::Personalization && self.look.looked.is_none_or(|t| t.elapsed().as_secs() >= 2) {
            self.look.looked = Some(std::time::Instant::now());
            let now = wall::common();
            if now != self.wallpaper {
                self.wallpaper = now;
                self.load_wallpaper();
            }
        }
        if let Some(f) = take(&self.look.fonts) {
            self.look.fonts_v = f;
        }
        if let Some(p) = take(&self.look.paper) {
            match p {
                Some(p) => self.use_wallpaper(p),
                None => self.say(tr("The wallpaper of this theme could not be read."), true),
            }
        }
    }

    pub(super) fn use_theme(&mut self, b: &Bundle) {
        let b = b.clone();
        let dark = b.dark;
        self.change_look(|c| b.apply(c));
        sys::set_windows_light(!dark);
        if b.gap.is_some() || b.hint.is_some() {
            self.change_panel(|p| {
                p.gap = b.gap.unwrap_or(p.gap);
                if let Some(h) = b.hint {
                    p.active_hint = h > 0;
                    p.hint = h.max(1);
                }
            });
        }
        if b.paint.is_some() || b.file.is_some() {
            // (In the size of the largest screen.)
            let size = self.look.monitors.iter().map(|m| (m.rect[2] - m.rect[0], m.rect[3] - m.rect[1])).max_by_key(|s| s.0 as i64 * s.1 as i64).unwrap_or((1920, 1080));
            let has = b.paint.is_some() || b.file.as_ref().is_some_and(|f| themes::has_picture(f));
            if has {
                self.stop_slides();
                self.look.paper = spawn(move || b.wallpaper(size.0 as u32, size.1 as u32));
            }
        }
    }

    /// A picture was chosen by hand: the slideshow would take it away again.
    pub(super) fn stop_slides(&mut self) {
        if self.look.walls.runs() {
            self.change_walls(|w| w.minutes = 0);
        }
    }

    fn change_walls(&mut self, f: impl FnOnce(&mut Walls)) {
        let mut w = Walls::load();
        f(&mut w);
        w.save();
        self.look.walls = w;
    }

    fn read_theme(&mut self) {
        let Some(p) = crate::pick::open_file(self.hwnd, dirs::download_dir().as_deref(), &[(tr("Themes of Delfin and COSMIC"), "*.delfin-theme;*.ron")]) else { return };
        let done = themes::read(&p).and_then(|b| {
            let kept = match &b.file {
                // Delfin's own: as it is.
                Some(f) => {
                    let to = themes::make_folder().ok_or("no folder")?.join(f.file_name().unwrap_or_default());
                    if to != *f {
                        std::fs::copy(f, &to).map_err(|e| e.to_string())?;
                    }
                    to
                }
                None => themes::keep(&b, None)?,
            };
            themes::read(&kept)
        });
        match done {
            Ok(b) => {
                self.use_theme(&b);
                self.list_themes();
                self.say(trf("The theme \"{}\" is in use.", &[&b.name]), false);
            }
            Err(e) => self.say(trf("The theme could not be read: {}", &[&e]), true),
        }
    }

    // -------------------------------------------------------------- rows

    /// At the top of Personalization.
    pub(super) fn theme_rows(&mut self, b: &mut Rows) {
        b.section(tr("Themes"));
        let now = &self.cached.look;
        // (Two may look the same but for the wallpaper: the first is marked.)
        let current = self.look.shown.iter().position(|(t, _)| t.is(now));
        if !self.look.shown.is_empty() {
            let pictures = self.look.shown.iter().enumerate().map(|(i, (_, image))| SetPicture { image: image.clone(), current: current == Some(i) }).collect();
            crate::ui::sync_rows(&self.look.m_themes, pictures);
            let names = self.look.shown.iter().map(|(t, _)| if t.file.is_some() { t.name.clone() } else { tr_name(&t.name).to_string() }).collect();
            b.named_pictures(tr("Wallpaper, colours, corners, font and icons in one click"), ModelRc::from(self.look.m_themes.clone()), names, |s, i| {
                if let Some((t, _)) = s.look.shown.get(i).cloned() {
                    s.use_theme(&t);
                }
            });
        }
        b.link(ico::BRUSH, tr("Customize theme"), tr("Colours, corners, fonts and icons of your own"), |s| s.go(Page::Look));
        let r = SetRow {
            kind: 1,
            control: 6,
            icon: ico::IMAGE.into(),
            title: tr("Theme from a file").into(),
            sub: tr("Themes saved by Delfin, and those of COSMIC on Linux (.ron)").into(),
            button2: tr("Open folder").into(),
            button: tr("Choose a file…").into(),
            enabled: true,
            ..Default::default()
        };
        b.push(r, |s, e| match e {
            Ev::Button => s.read_theme(),
            Ev::Button2 => {
                if let Some(f) = themes::make_folder() {
                    crate::shell::win::spawn_self(Some(&f));
                }
            }
            _ => {}
        });
    }

    /// The page "Customize theme".
    pub(super) fn look_page(&mut self, b: &mut Rows) {
        let c = self.cached.look.clone();
        let mode = c.dark as usize;
        let mut own = c.own[mode];
        let p = c.palette();
        b.section(if c.dark { tr("Colours of the dark mode") } else { tr("Colours of the light mode") });
        for (i, (title, sub, get)) in PARTS.into_iter().enumerate() {
            let chosen = *get(&mut own);
            let now = chosen.unwrap_or([p.accent, p.bg, p.card, p.text][i]);
            let open = self.look.open == i + 1;
            let swatches: Vec<Color> = if i == 0 { ACCENTS.iter().map(|a| ink(if c.dark { a.1 } else { a.2 })).collect() } else { Vec::new() };
            let r = SetRow {
                kind: 7,
                icon: ico::BRUSH.into(),
                title: tr(title).into(),
                sub: tr(sub).into(),
                tint: ink(now),
                value: if i == 0 && chosen.is_none() { c.accent as i32 } else { -1 },
                value_text: format!("#{now:06x}").into(),
                swatches: b.colours(swatches),
                button: if i > 0 && chosen.is_some() { tr("Default").into() } else { "".into() },
                on: open,
                enabled: true,
                ..Default::default()
            };
            b.push(r, move |s, e| {
                let set = |s: &mut Settings, v: Option<u32>| s.change_look_now(|c| *get(&mut c.own[c.dark as usize]) = v);
                match e {
                    Ev::Click => s.look.open = if s.look.open == i + 1 { 0 } else { i + 1 },
                    Ev::Colour(v) => set(s, Some(v)),
                    Ev::Button => set(s, None),
                    Ev::Pick(k) => s.change_look(|c| {
                        c.accent = k as u8;
                        c.own[c.dark as usize].accent = None;
                    }),
                    Ev::Enter(t) => match hex(&t) {
                        Some(v) => set(s, Some(v)),
                        None => s.say(tr("A colour is written like #63d0df."), true),
                    },
                    _ => {}
                }
            });
        }
        b.section(tr("Shapes, fonts and icons"));
        b.choice(ico::SLIDERS, tr("Style"), tr("How round the corners are"), vec![tr("Round").into(), tr("Slightly round").into(), tr("Square").into()], c.corners as usize, true, |s, i| s.change_look(|c| c.corners = i as u8));
        for (k, title, sub, now, usual) in [(0, tr("Interface font"), tr("Of everything Delfin draws"), &c.font, FONT), (1, tr("Monospace font"), tr("Of the text editor"), &c.mono, MONO)] {
            let mut names = vec![trf("{} (default)", &[&usual])];
            names.extend(self.look.fonts_v[k].iter().filter(|f| *f != usual).cloned());
            if !now.is_empty() && !names.contains(now) {
                names.push(now.clone()); // (of a theme: not on this PC)
            }
            let at = names.iter().position(|n| n == now).unwrap_or(0);
            let all = names.clone();
            b.choice(ico::LANGUAGE, title, sub, names, at, true, move |s, i| {
                let f = if i == 0 { String::new() } else { all[i].clone() };
                s.change_look(|c| *(if k == 0 { &mut c.font } else { &mut c.mono }) = f);
            });
        }
        b.choice(ico::FOLDER, tr("Icons"), tr("Of folders and files in the file manager"), ICONS.iter().map(|i| tr(i).to_string()).collect(), c.icons as usize, true, |s, i| s.change_look(|c| c.icons = i as u8));

        b.section(tr("Keep this look"));
        let r = SetRow { kind: 6, title: tr("Name of the theme").into(), value_text: self.look.name.as_str().into(), button: tr("Save as a theme").into(), primary: true, enabled: !self.look.name.trim().is_empty(), ..Default::default() };
        b.push(r, |s, e| match e {
            Ev::Text(t) => s.look.name = t,
            Ev::Button | Ev::Enter(_) if !s.look.name.trim().is_empty() => {
                let t = themes::of_now(&s.look.name);
                match themes::keep(&t, wall::common().as_deref()) {
                    Ok(_) => s.say(trf("\"{}\" is among the themes now, with its wallpaper.", &[&t.name]), false),
                    Err(e) => s.say(trf("The theme could not be saved: {}", &[&e]), true),
                }
                s.list_themes();
            }
            _ => {}
        });
        b.text(tr("A saved theme is a file: Personalization › Open folder. Copy it to another PC to use it there."), false);
        b.button(ico::RESTART, tr("COSMIC's own look"), tr("Colours, corners, fonts and icons as they were at first"), tr("Reset"), !themes::built_in()[0].is(&c) || c.own != [Own::default(); 2], false, |s| {
            s.change_look(|c| {
                let fresh = Config::default();
                (c.accent, c.corners, c.own, c.icons, c.font, c.mono) = (fresh.accent, fresh.corners, fresh.own, fresh.icons, fresh.font, fresh.mono);
            });
        });
    }

    /// What is on the panel and on the dock.
    pub(super) fn applets_page(&mut self, b: &mut Rows) {
        use crate::shell::panelcfg::{usual_dock, usual_wings, APPLETS};
        let texts = |v: &[&'static str]| -> Vec<String> { v.iter().map(|t| tr(t).to_string()).collect() };
        let panel = self.cached.panel.clone();
        b.section(tr("On the dock"));
        b.text(tr("Drag them on the dock to change their order. A right click on the dock or the panel offers the same."), false);
        for (name, called) in APPLETS {
            let places = texts(&["Not on the dock", "Before the programs", "After the programs"]);
            b.choice(ico::APPS, tr(called), "", places, panel.dock_find(name).map_or(0, |f| f.0 + 1), true, move |s, i| s.change_panel(|p| p.dock_put(name, i.checked_sub(1))));
        }
        b.button(ico::RESTART, tr("As on COSMIC"), tr("Launcher, workspaces and applications before the programs"), tr("Reset"), panel.dock_wings != usual_dock(), false, |s| s.change_panel(|p| p.dock_wings = usual_dock()));
        b.section(tr("On the panel"));
        for (name, called) in APPLETS {
            let places = texts(&["Not on the panel", "On the left", "In the middle", "On the right"]);
            b.choice(ico::APPS, tr(called), "", places, panel.find(name).map_or(0, |f| f.0 + 1), true, move |s, i| s.change_panel(|p| p.put(name, i.checked_sub(1))));
        }
        b.button(ico::RESTART, tr("As on COSMIC"), tr("Everything where it was at first"), tr("Reset"), panel.wings != usual_wings(), false, |s| s.change_panel(|p| p.wings = usual_wings()));
    }

    /// Under the wallpaper: one for each monitor, and a slideshow.
    pub(super) fn wall_rows(&mut self, b: &mut Rows) {
        let w = self.look.walls.clone();
        let all = self.look.monitors.clone();
        if all.len() > 1 || !w.own.is_empty() {
            for (i, m) in all.iter().enumerate() {
                let own = w.own.get(&m.device).filter(|p| p.is_file());
                let size = format!("{} × {}", m.rect[2] - m.rect[0], m.rect[3] - m.rect[1]);
                let what = own.and_then(|p| p.file_name()).map_or_else(|| tr("The wallpaper above").to_string(), |n| n.to_string_lossy().to_string());
                let r = SetRow {
                    kind: 1,
                    control: 6,
                    icon: ico::MONITOR.into(),
                    title: trf(if m.primary { "Monitor {} (main)" } else { "Monitor {}" }, &[&(i + 1)]).into(),
                    sub: format!("{what}  ·  {size}").into(),
                    button2: if own.is_some() { tr("As the others").into() } else { "".into() },
                    button: tr("Another picture…").into(),
                    enabled: true,
                    ..Default::default()
                };
                let device = m.device.clone();
                b.push(r, move |s, e| {
                    match e {
                        Ev::Button => {
                            let Some(p) = sys::pick_image(s.hwnd, tr("Choose a wallpaper"), tr("Pictures")) else { return };
                            s.change_walls(|w| drop(w.own.insert(device.clone(), p)));
                        }
                        Ev::Button2 => s.change_walls(|w| drop(w.own.remove(&device))),
                        _ => return,
                    }
                    wall::announce();
                });
            }
        }
        let at = wall::TIMES.iter().position(|t| t.0 == w.minutes).unwrap_or(0);
        b.choice(ico::CLOCK, tr("Change the picture"), tr("A slideshow of the pictures in a folder, while Delfin is the desktop"), wall::TIMES.iter().map(|t| tr(t.1).to_string()).collect(), at, true, |s, i| {
            let minutes = wall::TIMES[i].0;
            s.change_walls(|w| {
                w.minutes = minutes;
                if w.folder.is_none() {
                    w.folder = dirs::picture_dir();
                }
            });
        });
        if w.minutes > 0 {
            let r = SetRow {
                kind: 1,
                control: 6,
                icon: ico::FOLDER.into(),
                title: tr("Pictures from").into(),
                sub: w.folder.as_ref().map(|f| f.display().to_string()).unwrap_or_default().into(),
                button2: tr("Next picture").into(),
                button: tr("Choose a folder…").into(),
                enabled: true,
                ..Default::default()
            };
            b.push(r, |s, e| match e {
                Ev::Button => {
                    if let Some(f) = crate::pick::open_folder(s.hwnd, s.look.walls.folder.as_deref()) {
                        s.change_walls(|w| (w.folder, w.since) = (Some(f), 0));
                    }
                }
                Ev::Button2 => drop(std::thread::spawn(wall::next)),
                _ => {}
            });
            b.switch(ico::SLIDERS, tr("Mixed order"), "", w.mixed, |s, on| s.change_walls(|w| w.mixed = on));
        }
    }
}

/// The names of the themes that come along are translated.
fn tr_name(n: &str) -> &'static str {
    themes::built_in().iter().position(|b| b.name == n).map_or("", |i| tr(["Deep space", "Morning mist", "Nebula", "Embers", "Forest", "Ocean", "Cherry blossom", "Graphite"][i]))
}

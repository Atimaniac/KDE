//! Settings saved to %APPDATA%\delfin\config.ini

use crate::fsops::SortBy;
use crate::palette::{Own, Palette};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewMode {
    Icons,
    Compact,
    Details,
}

#[derive(Clone, PartialEq)]
pub struct Config {
    pub view: ViewMode,
    pub icon_size: f32,
    pub show_hidden: bool,
    pub info_panel: bool,
    pub places_panel: bool,
    /// The place "Recent", and that Delfin adds to it.
    pub recent: bool,
    pub dark: bool,
    pub sort: SortBy,
    pub sort_asc: bool,
    pub folders_first: bool,
    /// Shell: hide minimized windows into the tray.
    pub minimize_to_tray: bool,
    /// User-added entries in the Places panel.
    pub places: Vec<PathBuf>,
    /// Shell: Aero glass (translucent, blurred panel, start menu and pop-ups).
    pub aero: bool,
    /// Glass colour (RGB) and how strong it is (0–100).
    pub aero_color: [u8; 3],
    pub aero_strength: u8,
    /// Task Manager's update speed in ms (0 = paused).
    pub tm_update_ms: u64,
    /// Frosted glass in every Delfin window, and how much colour covers it (0–100).
    pub frost: bool,
    pub frost_strength: u8,
    /// Delfin's own title bar and fading windows.
    pub chrome: bool,
    /// The icons of the file manager: see `ICONS`.
    pub icons: u8,
    /// Pictures, texts and archives open in Delfin's own windows (from the file
    /// manager and the desktop).
    pub own_viewers: bool,
    /// Pop-ups and themes come and go softly.
    pub animations: bool,
    /// The shell runs on the efficient cores while a game fills the screen.
    pub eco_games: bool,
    /// The text editor: wrap long lines, and the size of its letters.
    pub edit_wrap: bool,
    pub edit_size: f32,
    /// The terminal: the size of its letters, and what runs in it ("": the best there is).
    pub term_size: f32,
    pub term_shell: String,
    /// Delfin's own is opened, not Windows Terminal.
    pub own_terminal: bool,
    /// COSMIC's accent colour (see `ACCENTS`) and corners: 0 round, 1 slightly, 2 square.
    pub accent: u8,
    pub corners: u8,
    /// How much room there is around rows: 0 as usual, 1 less, 2 more.
    pub density: u8,
    /// One click opens files (two: as usual).
    pub one_click: bool,
    /// Colours instead of COSMIC's own: in the light mode, in the dark one.
    pub own: [Own; 2],
    /// The font of everything Delfin draws, and that of the text editor ("": the usual one).
    pub font: String,
    pub mono: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            view: ViewMode::Icons,
            icon_size: 64.0,
            show_hidden: false,
            info_panel: false,
            places_panel: true,
            recent: true,
            dark: true,
            sort: SortBy::Name,
            sort_asc: true,
            folders_first: true,
            minimize_to_tray: false,
            places: Vec::new(),
            aero: false,
            aero_color: [0x74, 0xb8, 0xfc],
            aero_strength: 45,
            tm_update_ms: 1000,
            frost: false,
            frost_strength: 45,
            chrome: false,
            icons: 0,
            own_viewers: true,
            eco_games: true,
            animations: true,
            edit_wrap: true,
            edit_size: 14.0,
            term_size: 15.0,
            term_shell: String::new(),
            own_terminal: true,
            accent: 0,
            corners: 0,
            density: 0,
            one_click: false,
            own: [Own::default(); 2],
            font: String::new(),
            mono: String::new(),
        }
    }
}

impl Config {
    fn file() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("delfin").join("config.ini"))
    }

    pub fn load() -> Self {
        let mut c = Self::default();
        let Some(path) = Self::file() else { return c };
        let Ok(text) = fs::read_to_string(path) else {
            return c;
        };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "view" => {
                    c.view = match v {
                        "compact" => ViewMode::Compact,
                        "details" => ViewMode::Details,
                        _ => ViewMode::Icons,
                    }
                }
                "icon_size" => {
                    if let Ok(x) = v.parse::<f32>() {
                        c.icon_size = x.clamp(24.0, 160.0);
                    }
                }
                "show_hidden" => c.show_hidden = v == "1",
                "info_panel" => c.info_panel = v == "1",
                "places_panel" => c.places_panel = v == "1",
                "animations" => c.animations = v != "0",
                "recent" => c.recent = v != "0",
                "term_size" => c.term_size = v.parse().map_or(c.term_size, |x: f32| x.clamp(8.0, 48.0)),
                "term_shell" => c.term_shell = v.to_string(),
                "own_terminal" => c.own_terminal = v != "0",
                "dark" => c.dark = v == "1",
                "folders_first" => c.folders_first = v == "1",
                "sort_asc" => c.sort_asc = v == "1",
                "minimize_to_tray" => c.minimize_to_tray = v == "1",
                "sort" => {
                    c.sort = match v {
                        "size" => SortBy::Size,
                        "modified" => SortBy::Modified,
                        "type" => SortBy::Type,
                        _ => SortBy::Name,
                    }
                }
                "place" => c.places.push(PathBuf::from(v)),
                "aero" => c.aero = v == "1",
                "aero_color" => {
                    if let Ok(x) = u32::from_str_radix(v.trim_start_matches('#'), 16) {
                        c.aero_color = [(x >> 16) as u8, (x >> 8) as u8, x as u8];
                    }
                }
                "frost" => c.frost = v == "1",
                "chrome" => c.chrome = v == "1",
                "accent" => c.accent = v.parse().ok().filter(|a| (*a as usize) < ACCENTS.len()).unwrap_or(0),
                "corners" => c.corners = v.parse().ok().filter(|a| *a < 3).unwrap_or(0),
                "density" => c.density = v.parse().ok().filter(|a| *a < 3).unwrap_or(0),
                "one_click" => c.one_click = v == "1",
                // (Before 0.12: only these or the usual ones.)
                "soft_icons" if v == "1" => c.icons = 1,
                "icons" => c.icons = v.parse().ok().filter(|a| (*a as usize) < ICONS.len()).unwrap_or(0),
                "own_light" => c.own[0] = Own::read(v),
                "own_dark" => c.own[1] = Own::read(v),
                "font" => c.font = v.to_string(),
                "mono" => c.mono = v.to_string(),
                "own_viewers" => c.own_viewers = v == "1",
                "eco_games" => c.eco_games = v == "1",
                "edit_wrap" => c.edit_wrap = v == "1",
                "edit_size" => c.edit_size = v.parse::<f32>().unwrap_or(14.0).clamp(9.0, 48.0),
                "frost_strength" => c.frost_strength = v.parse::<u8>().unwrap_or(45).min(100),
                "tm_update_ms" => c.tm_update_ms = v.parse().unwrap_or(1000),
                "aero_strength" => {
                    if let Ok(x) = v.parse::<u8>() {
                        c.aero_strength = x.min(100);
                    }
                }
                _ => {}
            }
        }
        c
    }

    /// Save what the file manager itself changes and leave the rest as it is
    /// in the file now (Settings or Task Manager may have changed it since).
    pub fn save_view(&self) {
        let mut c = Self::load();
        c.view = self.view;
        c.icon_size = self.icon_size;
        c.show_hidden = self.show_hidden;
        c.info_panel = self.info_panel;
        c.places_panel = self.places_panel;
        c.recent = self.recent;
        c.dark = self.dark;
        c.sort = self.sort;
        c.sort_asc = self.sort_asc;
        c.folders_first = self.folders_first;
        c.one_click = self.one_click;
        c.places = self.places.clone();
        c.save();
    }

    pub fn save(&self) {
        let Some(path) = Self::file() else { return };
        let b = |x: bool| if x { "1" } else { "0" };
        let mut s = String::new();
        s += &format!(
            "view={}\n",
            match self.view {
                ViewMode::Icons => "icons",
                ViewMode::Compact => "compact",
                ViewMode::Details => "details",
            }
        );
        s += &format!("icon_size={}\n", self.icon_size.round());
        s += &format!("show_hidden={}\n", b(self.show_hidden));
        s += &format!("info_panel={}\n", b(self.info_panel));
        s += &format!("places_panel={}\nrecent={}\n", b(self.places_panel), b(self.recent));
        s += &format!("dark={}\n", b(self.dark));
        s += &format!("folders_first={}\n", b(self.folders_first));
        s += &format!("sort_asc={}\n", b(self.sort_asc));
        s += &format!("minimize_to_tray={}\n", b(self.minimize_to_tray));
        s += &format!(
            "sort={}\n",
            match self.sort {
                SortBy::Name => "name",
                SortBy::Size => "size",
                SortBy::Modified => "modified",
                SortBy::Type => "type",
            }
        );
        s += &format!("aero={}\n", b(self.aero));
        s += &format!("aero_color={:02x}{:02x}{:02x}\n", self.aero_color[0], self.aero_color[1], self.aero_color[2]);
        s += &format!("aero_strength={}\n", self.aero_strength);
        s += &format!("tm_update_ms={}\n", self.tm_update_ms);
        s += &format!("frost={}\nfrost_strength={}\n", b(self.frost), self.frost_strength);
        s += &format!("chrome={}\nicons={}\n", b(self.chrome), self.icons);
        s += &format!("accent={}\ncorners={}\ndensity={}\none_click={}\n", self.accent, self.corners, self.density, b(self.one_click));
        s += &format!("own_light={}\nown_dark={}\nfont={}\nmono={}\n", self.own[0].write(), self.own[1].write(), self.font, self.mono);
        s += &format!("eco_games={}\nanimations={}\n", b(self.eco_games), b(self.animations));
        s += &format!("own_viewers={}\nedit_wrap={}\nedit_size={}\n", b(self.own_viewers), b(self.edit_wrap), self.edit_size);
        s += &format!("term_size={}\nterm_shell={}\nown_terminal={}\n", self.term_size, self.term_shell, b(self.own_terminal));
        for p in &self.places {
            s += &format!("place={}\n", p.display());
        }
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = write_whole(&path, s.as_bytes());
    }
}

/// Write a file so that whoever reads it meanwhile gets the old one or the new one,
/// never half of it: a program that read half would take the rest for the usual settings
/// and, when it saved next, write them over yours.
pub fn write_whole(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}-{}.tmp", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let tmp = path.with_file_name(name);
    let mut done = fs::write(&tmp, data);
    if done.is_ok() {
        // (A virus scanner may hold the old one for a moment.)
        for _ in 0..8 {
            done = fs::rename(&tmp, path);
            if done.is_ok() {
                return done;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    let _ = fs::remove_file(&tmp);
    done.or_else(|_| fs::write(path, data))
}

/// COSMIC's accent colours: what they are called, in dark mode, in light mode.
pub const ACCENTS: [(&str, u32, u32); 9] = [
    ("Blue", 0x63d0df, 0x00525a),
    ("Indigo", 0xa1c0eb, 0x2e496d),
    ("Purple", 0xe79cfe, 0x68217c),
    ("Pink", 0xff9cb1, 0x86043a),
    ("Red", 0xfda1a0, 0x78292e),
    ("Orange", 0xffad00, 0x624000),
    ("Yellow", 0xf7e062, 0x534800),
    ("Green", 0x92cf9c, 0x185529),
    ("Warm grey", 0xcabab4, 0x554742),
];

/// What the icons of the file manager can look like.
pub const ICONS: [&str; 4] = ["Delfin's", "Soft colours", "In the accent colour", "Windows' own"];

/// How much higher each row is, with each density.
pub const AIR: [f32; 3] = [0.0, -4.0, 8.0];

/// The fonts that come along: COSMIC's, and the one of the text editor.
pub const FONT: &str = "Open Sans";
pub const MONO: &str = "Consolas";

impl Config {
    /// All colours in use.
    pub fn palette(&self) -> Palette {
        let (_, dark, light) = ACCENTS[(self.accent as usize).min(ACCENTS.len() - 1)];
        Palette::new(self.dark, if self.dark { dark } else { light }, self.own[self.dark as usize])
    }

    /// The accent colour in use: 0xRRGGBB.
    pub fn accent_colour(&self) -> u32 {
        self.palette().accent
    }

    pub fn font_name(&self) -> &str {
        if self.font.is_empty() { FONT } else { &self.font }
    }

    pub fn mono_name(&self) -> &str {
        if self.mono.is_empty() { MONO } else { &self.mono }
    }
}

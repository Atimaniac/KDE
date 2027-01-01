//! Settings saved to %APPDATA%\delfin\config.ini

use crate::fsops::SortBy;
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
    /// Opening and closing effect of the shell's pop-ups (see shell::anim) and its speed (0 fast, 1 normal, 2 slow).
    pub win_fx: u8,
    pub win_fx_speed: u8,
    /// Task Manager's update speed in ms (0 = paused).
    pub tm_update_ms: u64,
    /// Frosted glass in every Delfin window, and how much colour covers it (0–100).
    pub frost: bool,
    pub frost_strength: u8,
    /// Delfin's own title bar (round buttons) and fading windows.
    pub chrome: bool,
    /// Softly coloured folders with a sign on the well-known ones.
    pub soft_icons: bool,
    /// Pictures, texts and archives open in Delfin's own windows (from the file
    /// manager and the desktop).
    pub own_viewers: bool,
    /// The shell runs on the efficient cores while a game fills the screen.
    pub eco_games: bool,
    /// The text editor: wrap long lines, and the size of its letters.
    pub edit_wrap: bool,
    pub edit_size: f32,
    /// The look of the COSMIC desktop: its colours everywhere, and in the shell its
    /// panel, dock, launcher and shortcuts.
    pub cosmic: bool,
    /// COSMIC's accent colour (see `ACCENTS`) and corners: 0 round, 1 slightly, 2 square.
    pub accent: u8,
    pub corners: u8,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            view: ViewMode::Icons,
            icon_size: 64.0,
            show_hidden: false,
            info_panel: false,
            places_panel: true,
            dark: true,
            sort: SortBy::Name,
            sort_asc: true,
            folders_first: true,
            minimize_to_tray: false,
            places: Vec::new(),
            aero: false,
            aero_color: [0x74, 0xb8, 0xfc],
            aero_strength: 45,
            win_fx: 3,
            win_fx_speed: 1,
            tm_update_ms: 1000,
            frost: false,
            frost_strength: 45,
            chrome: false,
            soft_icons: false,
            own_viewers: true,
            eco_games: true,
            edit_wrap: true,
            edit_size: 14.0,
            cosmic: false,
            accent: 0,
            corners: 0,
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
                "win_fx" => c.win_fx = v.parse().unwrap_or(3),
                "win_fx_speed" => c.win_fx_speed = v.parse().unwrap_or(1),
                "frost" => c.frost = v == "1",
                "chrome" => c.chrome = v == "1",
                "cosmic" => c.cosmic = v == "1",
                "accent" => c.accent = v.parse().ok().filter(|a| (*a as usize) < ACCENTS.len()).unwrap_or(0),
                "corners" => c.corners = v.parse().ok().filter(|a| *a < 3).unwrap_or(0),
                "soft_icons" => c.soft_icons = v == "1",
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
        c.dark = self.dark;
        c.sort = self.sort;
        c.sort_asc = self.sort_asc;
        c.folders_first = self.folders_first;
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
        s += &format!("places_panel={}\n", b(self.places_panel));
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
        s += &format!("win_fx={}\nwin_fx_speed={}\n", self.win_fx, self.win_fx_speed);
        s += &format!("tm_update_ms={}\n", self.tm_update_ms);
        s += &format!("frost={}\nfrost_strength={}\n", b(self.frost), self.frost_strength);
        s += &format!("chrome={}\nsoft_icons={}\n", b(self.chrome), b(self.soft_icons));
        s += &format!("cosmic={}\naccent={}\ncorners={}\n", b(self.cosmic), self.accent, self.corners);
        s += &format!("eco_games={}\n", b(self.eco_games));
        s += &format!("own_viewers={}\nedit_wrap={}\nedit_size={}\n", b(self.own_viewers), b(self.edit_wrap), self.edit_size);
        for p in &self.places {
            s += &format!("place={}\n", p.display());
        }
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, s);
    }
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

impl Config {
    /// The accent colour in use: 0xRRGGBB.
    pub fn accent_colour(&self) -> u32 {
        let (_, dark, light) = ACCENTS[(self.accent as usize).min(ACCENTS.len() - 1)];
        if self.dark { dark } else { light }
    }
}

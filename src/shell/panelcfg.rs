//! What the panel itself remembers (%APPDATA%\delfin\panel.ini): which quick
//! settings tiles are hidden and which programs' tray icons stay on the panel.
//! Not in config.ini: every Delfin window rewrites that one from its own copy.

use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Default)]
pub struct PanelCfg {
    /// One bit per quick settings tile (see `tiles`); set = hidden.
    pub hidden_tiles: u16,
    /// File names (lower case) of programs whose tray icons are always shown.
    pub tray_shown: BTreeSet<String>,
    /// Pinned apps and windows in the middle of the panel.
    pub centre: bool,
    /// The start menu fills the screen.
    pub full_menu: bool,
    /// Lower panel with round icons.
    pub slim: bool,
    /// COSMIC: windows share the screen by themselves.
    pub tiling: bool,
}

fn file() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("delfin").join("panel.ini"))
}

impl PanelCfg {
    pub fn load() -> Self {
        let mut c = Self::default();
        let Some(text) = file().and_then(|f| std::fs::read_to_string(f).ok()) else { return c };
        for line in text.lines() {
            match line.split_once('=') {
                Some(("hidden_tiles", v)) => c.hidden_tiles = v.trim().parse().unwrap_or(0),
                Some(("centre", v)) => c.centre = v.trim() == "1",
                Some(("full_menu", v)) => c.full_menu = v.trim() == "1",
                Some(("slim", v)) => c.slim = v.trim() == "1",
                Some(("tiling", v)) => c.tiling = v.trim() == "1",
                Some(("tray", v)) => {
                    c.tray_shown.insert(v.trim().to_lowercase());
                }
                _ => {}
            }
        }
        c
    }

    pub fn save(&self) {
        let Some(f) = file() else { return };
        let mut s = format!("hidden_tiles={}\ncentre={}\nfull_menu={}\nslim={}\ntiling={}\n", self.hidden_tiles, self.centre as u8, self.full_menu as u8, self.slim as u8, self.tiling as u8);
        for t in &self.tray_shown {
            s += &format!("tray={t}\n");
        }
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(f, s);
    }
}

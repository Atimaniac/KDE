//! What the panel itself remembers (%APPDATA%\delfin\panel.ini): which quick
//! settings tiles are hidden and which programs' tray icons stay on the panel.
//! Not in config.ini: every Delfin window rewrites that one from its own copy.

use std::collections::BTreeSet;
use std::path::PathBuf;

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
    /// COSMIC's dock and panel. Sides: 0 bottom, 1 left, 2 right, 3 top (the panel: 0 or 3).
    /// Sizes: 0 (XS) to 4 (XL). Hiding: 0 never, 1 when a window is over it, 2 always.
    pub dock: Bar,
    pub bar: Bar,
    /// COSMIC: live pictures of the windows over an icon of the dock, not only its name.
    pub dock_previews: bool,
    /// COSMIC: the line around the window in front.
    pub active_hint: bool,
    /// COSMIC: workspaces slide past each other.
    pub desk_slide: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Bar {
    pub side: u8,
    pub size: u8,
    pub hide: u8,
}

impl Bar {
    fn read(v: &str, or: Bar) -> Bar {
        let n: Vec<u8> = v.trim().split(',').filter_map(|x| x.parse().ok()).collect();
        match n.as_slice() {
            [side @ 0..=3, size @ 0..=4, hide @ 0..=2] => Bar { side: *side, size: *size, hide: *hide },
            _ => or,
        }
    }
}

impl Default for PanelCfg {
    fn default() -> Self {
        PanelCfg {
            hidden_tiles: 0,
            tray_shown: BTreeSet::new(),
            centre: false,
            full_menu: false,
            slim: false,
            tiling: false,
            dock: Bar { side: 0, size: 2, hide: 0 },
            bar: Bar { side: 3, size: 0, hide: 0 },
            dock_previews: false,
            active_hint: true,
            desk_slide: true,
        }
    }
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
                Some(("dock", v)) => c.dock = Bar::read(v, c.dock),
                Some(("bar", v)) => c.bar = Bar::read(v, c.bar),
                Some(("dock_previews", v)) => c.dock_previews = v.trim() == "1",
                Some(("desk_slide", v)) => c.desk_slide = v.trim() != "0",
                Some(("active_hint", v)) => c.active_hint = v.trim() != "0",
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
        for (name, b) in [("dock", self.dock), ("bar", self.bar)] {
            s += &format!("{name}={},{},{}\n", b.side, b.size, b.hide);
        }
        s += &format!("dock_previews={}\nactive_hint={}\ndesk_slide={}\n", self.dock_previews as u8, self.active_hint as u8, self.desk_slide as u8);
        for t in &self.tray_shown {
            s += &format!("tray={t}\n");
        }
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(f, s);
    }
}

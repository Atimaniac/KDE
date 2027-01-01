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
    /// COSMIC: the gap around tiled windows, how thick the line around the window in front is.
    pub gap: u8,
    pub hint: u8,
    /// COSMIC: going to another window with the keyboard takes the pointer along.
    pub pointer_along: bool,
    /// COSMIC: after the last workspace comes the first.
    pub wrap: bool,
    /// COSMIC: so many workspaces from the first on stay when they are empty.
    pub pinned: u8,
    /// COSMIC: what is on the panel: on the left, in the middle, on the right.
    pub wings: [Vec<String>; 3],
    /// Screenshots: a part, a window or a screen (0..2); to the clipboard, Pictures or Documents (0..2).
    pub shot_mode: u8,
    pub shot_place: u8,
    /// The part taken the last time.
    pub shot_part: [i32; 4],
    /// COSMIC: title bars of other programs in its colours.
    pub frames: bool,
    /// COSMIC: Delfin's header bars over those of Windows, rounder corners, and
    /// windows flying into the dock.
    pub headers: bool,
    pub round: bool,
    pub fly: bool,
    /// COSMIC: how much the windows let through, in percent (0: nothing).
    pub glass: u8,
    /// Settings, the Store and apps of that kind also without Explorer (see `takeover`).
    pub store_apps: bool,
    /// COSMIC: programs (file names, lower case) whose windows are never tiled.
    pub float: BTreeSet<String>,
    /// A click of the middle button pastes what is selected (see `primary`).
    pub middle_paste: bool,
    /// A notification when programs can be updated.
    pub update_news: bool,
    /// Night light: 0 off, 1 on, 2 between two hours; how warm (0 to 100); from, to.
    pub night: u8,
    pub night_warm: u8,
    pub night_hours: [u8; 2],
}

/// What can be on COSMIC's panel, by its name in panel.ini, and what it is called.
pub const APPLETS: [(&str, &str); 17] = [
    ("Workspaces", "Workspaces button"),
    ("Apps", "Applications button"),
    ("Launcher", "Launcher button"),
    ("Numbers", "Numbered workspaces"),
    ("Time", "Date, time and calendar"),
    ("Input", "Keyboard layout"),
    ("Access", "Accessibility"),
    ("Tray", "Notification area"),
    ("Downloads", "Downloads"),
    ("Devices", "USB drives and phones"),
    ("Tiling", "Tiling"),
    ("Sound", "Sound"),
    ("Bluetooth", "Bluetooth"),
    ("Network", "Network"),
    ("Battery", "Power and brightness"),
    ("Bell", "Notifications"),
    ("Power", "Session"),
];

/// As on COSMIC.
pub fn usual_wings() -> [Vec<String>; 3] {
    [&["Workspaces", "Apps"][..], &["Time"], &["Input", "Access", "Tray", "Downloads", "Devices", "Tiling", "Sound", "Bluetooth", "Network", "Battery", "Bell", "Power"]].map(|w| w.iter().map(|s| s.to_string()).collect())
}

/// What is known, each once.
fn read_wings(v: &str) -> [Vec<String>; 3] {
    let mut seen = BTreeSet::new();
    let mut parts = v.trim().split(';');
    std::array::from_fn(|_| {
        let names = parts.next().unwrap_or_default().split(',').map(str::trim);
        names.filter(|n| APPLETS.iter().any(|a| a.0 == *n) && seen.insert(n.to_string())).map(str::to_string).collect()
    })
}

impl PanelCfg {
    /// Which wing something is on, and where in it.
    pub fn find(&self, name: &str) -> Option<(usize, usize)> {
        self.wings.iter().enumerate().find_map(|(w, l)| l.iter().position(|n| n == name).map(|i| (w, i)))
    }

    /// Put it at the end of a wing (None: off the panel).
    pub fn put(&mut self, name: &str, wing: Option<usize>) {
        self.wings.iter_mut().for_each(|l| l.retain(|n| n != name));
        if let Some(l) = wing.and_then(|w| self.wings.get_mut(w)) {
            l.push(name.to_string());
        }
    }

    /// Where something dropped at `x` goes, among what is on the panel (name,
    /// left edge, width) that is `wide`: the wing, the place in it, and where to
    /// show that.
    pub fn place_at(&self, name: &str, x: f32, shown: &[(String, f32, f32)], wide: f32) -> (usize, usize, f32) {
        // (What isn't there now, such as Bluetooth without a radio, has no width.)
        let others: Vec<(usize, usize, f32, f32)> = self
            .wings
            .iter()
            .enumerate()
            .flat_map(|(w, l)| l.iter().filter(|n| *n != name).enumerate().map(move |(i, n)| (w, i, n)))
            .filter_map(|(w, i, n)| shown.iter().find(|s| s.0 == *n && s.2 > 0.0).map(|s| (w, i, s.1, s.2)))
            .collect();
        let third = ((x / wide.max(1.0) * 3.0) as usize).min(2);
        let away = |o: &(usize, usize, f32, f32)| (o.2 - x).max(x - o.2 - o.3).max(0.0);
        let near = others.iter().min_by(|a, b| away(a).total_cmp(&away(b)));
        match near {
            // In the empty part of the panel: a wing with nothing on it gets its first.
            Some(o) if away(o) < wide / 12.0 || others.iter().any(|p| p.0 == third) => {
                let after = x > o.2 + o.3 / 2.0;
                (o.0, o.1 + after as usize, if after { o.2 + o.3 } else { o.2 })
            }
            _ => (third, 0, [0.0, wide / 2.0, wide][third]),
        }
    }

    pub fn insert(&mut self, name: &str, wing: usize, at: usize) {
        self.put(name, None);
        let l = &mut self.wings[wing.min(2)];
        l.insert(at.min(l.len()), name.to_string());
    }

    /// One place to the left or right; beyond the end of its wing into the next.
    pub fn shift(&mut self, name: &str, right: bool) {
        let Some((w, i)) = self.find(name) else { return };
        let last = self.wings[w].len() - 1;
        if right && i < last {
            self.wings[w].swap(i, i + 1);
        } else if !right && i > 0 {
            self.wings[w].swap(i, i - 1);
        } else if let Some(to) = if right { Some(w + 1).filter(|t| *t < 3) } else { w.checked_sub(1) } {
            let n = self.wings[w].remove(i);
            let at = if right { 0 } else { self.wings[to].len() };
            self.wings[to].insert(at, n);
        }
    }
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
            dock: Bar { side: 0, size: 3, hide: 0 },
            bar: Bar { side: 3, size: 0, hide: 0 },
            dock_previews: false,
            active_hint: true,
            desk_slide: true,
            frames: true,
            headers: true,
            round: true,
            fly: true,
            glass: 0,
            store_apps: true,
            float: BTreeSet::new(),
            middle_paste: false,
            update_news: true,
            night: 0,
            night_warm: 50,
            night_hours: [20, 7],
            gap: 8,
            hint: 3,
            pointer_along: false,
            wrap: false,
            pinned: 0,
            wings: usual_wings(),
            shot_mode: 0,
            shot_place: 1,
            shot_part: [0; 4],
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
        let mut knows: Vec<String> = Vec::new();
        let mut look = 1;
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
                Some(("gap", v)) => c.gap = v.trim().parse().unwrap_or(8).min(64),
                Some(("hint", v)) => c.hint = v.trim().parse().unwrap_or(3).clamp(1, 16),
                Some(("pointer_along", v)) => c.pointer_along = v.trim() == "1",
                Some(("shot_mode", v)) => c.shot_mode = v.trim().parse().unwrap_or(0).min(2),
                Some(("shot_place", v)) => c.shot_place = v.trim().parse().unwrap_or(1).min(2),
                Some(("shot_part", v)) => {
                    let n: Vec<i32> = v.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                    c.shot_part = n.try_into().unwrap_or_default();
                }
                Some(("middle_paste", v)) => c.middle_paste = v.trim() == "1",
                Some(("update_news", v)) => c.update_news = v.trim() != "0",
                Some(("night", v)) => {
                    let n: Vec<u8> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    if let [mode @ 0..=2, warm @ 0..=100, from @ 0..=23, to @ 0..=23] = n[..] {
                        (c.night, c.night_warm, c.night_hours) = (mode, warm, [from, to]);
                    }
                }
                Some(("look", v)) => look = v.trim().parse().unwrap_or(1),
                Some(("frames", v)) => c.frames = v.trim() != "0",
                Some(("headers", v)) => c.headers = v.trim() != "0",
                Some(("round", v)) => c.round = v.trim() != "0",
                Some(("fly", v)) => c.fly = v.trim() != "0",
                Some(("glass", v)) => c.glass = v.trim().parse().unwrap_or(0).min(50),
                Some(("store_apps", v)) => c.store_apps = v.trim() != "0",
                Some(("float", v)) => {
                    c.float.insert(v.trim().to_lowercase());
                }
                Some(("wrap", v)) => c.wrap = v.trim() == "1",
                Some(("pinned", v)) => c.pinned = v.trim().parse().unwrap_or(0).min(19),
                Some(("wings", v)) => c.wings = read_wings(v),
                Some(("wings_know", v)) => knows = v.split(',').map(|n| n.trim().to_string()).collect(),
                Some(("active_hint", v)) => c.active_hint = v.trim() != "0",
                Some(("tiling", v)) => c.tiling = v.trim() == "1",
                Some(("tray", v)) => {
                    c.tray_shown.insert(v.trim().to_lowercase());
                }
                _ => {}
            }
        }
        // COSMIC's dock is one size larger than Delfin had it at first. (Unless another was chosen.)
        if look < 2 && c.dock.size == 2 {
            c.dock.size = 3;
        }
        // What is new since the panel was arranged by hand: beside what it is beside usually.
        if c.wings != usual_wings() {
            let know = |n: &str| if knows.is_empty() { !matches!(n, "Downloads" | "Devices") } else { knows.iter().any(|k| k == n) };
            for (w, l) in usual_wings().iter().enumerate() {
                for (i, n) in l.iter().enumerate().filter(|(_, n)| !know(n)) {
                    if c.find(n).is_none() {
                        let (to, at) = i.checked_sub(1).and_then(|b| c.find(&l[b])).map_or((w, 0), |(w, i)| (w, i + 1));
                        c.insert(n, to, at);
                    }
                }
            }
        }
        c
    }

    pub fn save(&self) {
        let Some(f) = file() else { return };
        let mut s = format!("look=2\nhidden_tiles={}\ncentre={}\nfull_menu={}\nslim={}\ntiling={}\n", self.hidden_tiles, self.centre as u8, self.full_menu as u8, self.slim as u8, self.tiling as u8);
        s += &format!("gap={}\nhint={}\npointer_along={}\nwrap={}\npinned={}\n", self.gap, self.hint, self.pointer_along as u8, self.wrap as u8, self.pinned);
        s += &format!("shot_mode={}\nshot_place={}\n", self.shot_mode, self.shot_place);
        if self.shot_part != [0; 4] {
            s += &format!("shot_part={}\n", self.shot_part.map(|n| n.to_string()).join(","));
        }
        if self.wings != usual_wings() {
            s += &format!("wings_know={}\n", APPLETS.map(|a| a.0).join(","));
            s += &format!("wings={}\n", self.wings.iter().map(|w| w.join(",")).collect::<Vec<_>>().join(";"));
        }
        for (name, b) in [("dock", self.dock), ("bar", self.bar)] {
            s += &format!("{name}={},{},{}\n", b.side, b.size, b.hide);
        }
        s += &format!("dock_previews={}\nactive_hint={}\ndesk_slide={}\n", self.dock_previews as u8, self.active_hint as u8, self.desk_slide as u8);
        s += &format!("frames={}\nstore_apps={}\n", self.frames as u8, self.store_apps as u8);
        s += &format!("middle_paste={}\nupdate_news={}\nnight={},{},{},{}\n", self.middle_paste as u8, self.update_news as u8, self.night, self.night_warm, self.night_hours[0], self.night_hours[1]);
        s += &format!("headers={}\nround={}\nfly={}\nglass={}\n", self.headers as u8, self.round as u8, self.fly as u8, self.glass);
        for f in &self.float {
            s += &format!("float={f}\n");
        }
        for t in &self.tray_shown {
            s += &format!("tray={t}\n");
        }
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(f, s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wings_read_and_moved() {
        let mut c = PanelCfg { wings: read_wings("Apps,Nonsense,Apps;Time;Sound,Power"), ..Default::default() };
        assert_eq!(c.wings, [vec!["Apps"], vec!["Time"], vec!["Sound", "Power"]].map(|l| l.into_iter().map(String::from).collect::<Vec<_>>()));
        c.shift("Sound", true);
        assert_eq!(c.find("Sound"), Some((2, 1)));
        c.shift("Power", false);
        assert_eq!(c.find("Power"), Some((1, 1)), "over the edge of its wing");
        c.shift("Power", true);
        assert_eq!(c.find("Power"), Some((2, 0)));
        // Dragging: the time in the middle, sound on the right.
        let d = PanelCfg { wings: read_wings("Apps,Workspaces;;Sound,Bell,Power"), ..Default::default() };
        let shown = [("Workspaces", 60.0, 100.0), ("Apps", 0.0, 60.0), ("Sound", 920.0, 40.0), ("Bell", 960.0, 0.0), ("Power", 960.0, 40.0)].map(|(n, x, w)| (n.to_string(), x, w));
        let at = |n: &str, x: f32| d.place_at(n, x, &shown, 1000.0);
        assert_eq!(at("Power", 10.0), (0, 0, 0.0));
        assert_eq!(at("Power", 150.0), (0, 2, 160.0));
        assert_eq!(at("Apps", 990.0), (2, 3, 1000.0), "after the last, past what has no width");
        assert_eq!(at("Apps", 925.0), (2, 0, 920.0));
        assert_eq!(at("Apps", 500.0), (1, 0, 500.0), "the empty middle");
        let mut e = d;
        e.insert("Apps", 2, 1);
        assert_eq!(e.wings[2], ["Sound", "Apps", "Bell", "Power"]);
        c.put("Apps", None);
        c.put("Time", Some(0));
        assert_eq!((c.find("Apps"), c.find("Time")), (None, Some((0, 0))));
        c.shift("Time", false);
        assert_eq!(c.find("Time"), Some((0, 0)), "nowhere to go");
    }
}

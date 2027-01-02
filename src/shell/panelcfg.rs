//! What the panel itself remembers (%APPDATA%\delfin\panel.ini): which quick
//! settings tiles are hidden and which programs' tray icons stay on the panel.
//! Not in config.ini: every Delfin window rewrites that one from its own copy.

use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Clone)]
pub struct PanelCfg {
    /// File names (lower case) of programs whose tray icons are always shown.
    pub tray_shown: BTreeSet<String>,
    /// COSMIC: windows share the screen by themselves.
    pub tiling: bool,
    /// COSMIC's dock and panel. Sides: 0 bottom, 1 left, 2 right, 3 top (the panel: 0 or 3).
    /// Sizes: 0 (XS) to 4 (XL). Hiding: 0 never, 1 when a window is over it, 2 always.
    pub dock: Bar,
    pub bar: Bar,
    /// Live pictures of the windows over an icon of the dock, not only its name.
    pub dock_previews: bool,
    /// COSMIC: the line around the window in front.
    pub active_hint: bool,
    /// Icons of the dock grow under the pointer.
    pub dock_grow: bool,
    /// COSMIC: workspaces slide past each other.
    pub desk_slide: bool,
    /// COSMIC: the gap around tiled windows, how thick the line around the window in front is.
    pub gap: u8,
    pub hint: u8,
    /// COSMIC: going to another window with the keyboard takes the pointer along.
    pub pointer_along: bool,
    /// COSMIC: after the last workspace comes the first.
    pub wrap: bool,
    /// So many workspaces from the first on stay when they are empty.
    pub pinned: u8,
    /// COSMIC: what is on the panel: on the left, in the middle, on the right.
    pub wings: [Vec<String>; 3],
    /// What is on the dock, before the programs and after them. (The same can be on the panel too.)
    pub dock_wings: [Vec<String>; 2],
    /// The clock of the panel: twelve hours, seconds, the day of the week; the day a week begins with (0: Monday).
    pub clock_12: bool,
    pub clock_seconds: bool,
    pub clock_day: bool,
    pub week_from: u8,
    /// The pointer grows when it is shaken, and goes away over a full-screen window.
    pub shake: bool,
    pub hide_pointer: bool,
    /// What typing in the overview of the workspaces opens: 0 the launcher, 1 the library, 2 nothing.
    pub typing: u8,
    /// Notifications: where (0 top middle, 1 top right, 2 top left, 3 bottom right, 4 bottom left),
    /// for how many seconds, how many at once, also over a full-screen window.
    pub toast_at: u8,
    pub toast_time: u8,
    pub toast_many: u8,
    pub toast_full: bool,
    /// Notifications are kept but don't come up.
    pub dnd: bool,
    /// The magnifier from the start; the colour filter (see `zoom`).
    pub lens: bool,
    pub effect: u8,
    /// Light by day and dark at night: on, dark from, light from.
    pub auto_dark: bool,
    pub dark_hours: [u8; 2],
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
pub const APPLETS: [(&str, &str); 18] = [
    ("Workspaces", "Workspaces button"),
    ("Apps", "Applications button"),
    ("Launcher", "Launcher button"),
    ("Numbers", "Numbered workspaces"),
    ("Time", "Date, time and calendar"),
    ("Input", "Keyboard layout"),
    ("Access", "Accessibility"),
    ("Keys", "On-screen keyboard"),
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

/// The three buttons of COSMIC's dock.
pub fn usual_dock() -> [Vec<String>; 2] {
    [["Launcher", "Workspaces", "Apps"].map(String::from).to_vec(), Vec::new()]
}

fn find_in(wings: &[Vec<String>], name: &str) -> Option<(usize, usize)> {
    wings.iter().enumerate().find_map(|(w, l)| l.iter().position(|n| n == name).map(|i| (w, i)))
}

fn put_in(wings: &mut [Vec<String>], name: &str, wing: Option<usize>) {
    wings.iter_mut().for_each(|l| l.retain(|n| n != name));
    if let Some(l) = wing.and_then(|w| wings.get_mut(w)) {
        l.push(name.to_string());
    }
}

fn shift_in(wings: &mut [Vec<String>], name: &str, right: bool) {
    let Some((w, i)) = find_in(wings, name) else { return };
    let last = wings[w].len() - 1;
    if right && i < last {
        wings[w].swap(i, i + 1);
    } else if !right && i > 0 {
        wings[w].swap(i, i - 1);
    } else if let Some(to) = if right { Some(w + 1).filter(|t| *t < wings.len()) } else { w.checked_sub(1) } {
        let n = wings[w].remove(i);
        let at = if right { 0 } else { wings[to].len() };
        wings[to].insert(at, n);
    }
}

/// What is known, each once.
fn read_wings<const N: usize>(v: &str) -> [Vec<String>; N] {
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
        find_in(&self.wings, name)
    }

    /// Put it at the end of a wing (None: off the panel).
    pub fn put(&mut self, name: &str, wing: Option<usize>) {
        put_in(&mut self.wings, name, wing);
    }

    /// The same for the dock: 0 before the programs, 1 after them.
    pub fn dock_find(&self, name: &str) -> Option<(usize, usize)> {
        find_in(&self.dock_wings, name)
    }

    pub fn dock_put(&mut self, name: &str, wing: Option<usize>) {
        put_in(&mut self.dock_wings, name, wing);
    }

    pub fn dock_shift(&mut self, name: &str, on: bool) {
        shift_in(&mut self.dock_wings, name, on);
    }

    /// Put it before another one (None: at the end of that side).
    pub fn dock_before(&mut self, name: &str, wing: usize, before: Option<&str>) {
        if before == Some(name) {
            return;
        }
        self.dock_put(name, None);
        let l = &mut self.dock_wings[wing.min(1)];
        let at = before.and_then(|b| l.iter().position(|n| n == b)).unwrap_or(l.len());
        l.insert(at, name.to_string());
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
        shift_in(&mut self.wings, name, right);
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
            tray_shown: BTreeSet::new(),
            tiling: false,
            dock: Bar { side: 0, size: 3, hide: 0 },
            bar: Bar { side: 3, size: 0, hide: 0 },
            dock_previews: false,
            active_hint: true,
            dock_grow: true,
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
            wrap: true,
            clock_12: false,
            clock_seconds: false,
            clock_day: false,
            week_from: 0,
            shake: true,
            hide_pointer: true,
            typing: 0,
            toast_at: 0,
            toast_time: 5,
            toast_many: 3,
            toast_full: false,
            dnd: false,
            lens: false,
            effect: 0,
            auto_dark: false,
            dark_hours: [19, 7],
            pinned: 0,
            wings: usual_wings(),
            dock_wings: usual_dock(),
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
    /// Change one thing in the file, and tell the shell.
    pub fn change(f: impl FnOnce(&mut PanelCfg)) {
        let mut c = Self::load();
        f(&mut c);
        c.save();
        crate::theme::notify_shell();
    }

    pub fn load() -> Self {
        let mut c = Self::default();
        let Some(text) = file().and_then(|f| std::fs::read_to_string(f).ok()) else { return c };
        let mut knows: Vec<String> = Vec::new();
        let mut look = 1;
        for line in text.lines() {
            match line.split_once('=') {
                Some(("dock", v)) => c.dock = Bar::read(v, c.dock),
                Some(("bar", v)) => c.bar = Bar::read(v, c.bar),
                Some(("dock_grow", v)) => c.dock_grow = v.trim() != "0",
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
                Some(("clock", v)) => {
                    let n: Vec<u8> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    if let [bits, from @ 0..=6] = n[..] {
                        (c.clock_12, c.clock_seconds, c.clock_day, c.week_from) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, from);
                    }
                }
                Some(("shake", v)) => c.shake = v.trim() != "0",
                Some(("hide_pointer", v)) => c.hide_pointer = v.trim() != "0",
                Some(("typing", v)) => c.typing = v.trim().parse().unwrap_or(0).min(2),
                Some(("toasts", v)) => {
                    let n: Vec<u8> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    if let [at @ 0..=4, time @ 2..=60, many @ 1..=6, full] = n[..] {
                        (c.toast_at, c.toast_time, c.toast_many, c.toast_full) = (at, time, many, full != 0);
                    }
                }
                Some(("dnd", v)) => c.dnd = v.trim() == "1",
                Some(("lens", v)) => c.lens = v.trim() == "1",
                Some(("effect", v)) => c.effect = v.trim().parse().unwrap_or(0).min(5),
                Some(("auto_dark", v)) => {
                    let n: Vec<u8> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    if let [on, dark @ 0..=23, light @ 0..=23] = n[..] {
                        (c.auto_dark, c.dark_hours) = (on != 0, [dark, light]);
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
                Some(("dock_wings", v)) => c.dock_wings = read_wings(v),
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
        // (Workspaces go around on COSMIC; they didn't here at first.)
        if look < 3 {
            c.wrap = true;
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
        let mut s = format!("look=3\ntiling={}\n", self.tiling as u8);
        s += &format!("gap={}\nhint={}\npointer_along={}\nwrap={}\npinned={}\n", self.gap, self.hint, self.pointer_along as u8, self.wrap as u8, self.pinned);
        s += &format!("shot_mode={}\nshot_place={}\n", self.shot_mode, self.shot_place);
        if self.shot_part != [0; 4] {
            s += &format!("shot_part={}\n", self.shot_part.map(|n| n.to_string()).join(","));
        }
        if self.wings != usual_wings() {
            s += &format!("wings_know={}\n", APPLETS.map(|a| a.0).join(","));
            s += &format!("wings={}\n", self.wings.iter().map(|w| w.join(",")).collect::<Vec<_>>().join(";"));
        }
        if self.dock_wings != usual_dock() {
            s += &format!("dock_wings={}\n", self.dock_wings.iter().map(|w| w.join(",")).collect::<Vec<_>>().join(";"));
        }
        for (name, b) in [("dock", self.dock), ("bar", self.bar)] {
            s += &format!("{name}={},{},{}\n", b.side, b.size, b.hide);
        }
        let bits = self.clock_12 as u8 | (self.clock_seconds as u8) << 1 | (self.clock_day as u8) << 2;
        s += &format!("clock={bits},{}\nshake={}\nhide_pointer={}\ntyping={}\n", self.week_from, self.shake as u8, self.hide_pointer as u8, self.typing);
        s += &format!("toasts={},{},{},{}\n", self.toast_at, self.toast_time, self.toast_many, self.toast_full as u8);
        s += &format!("dnd={}\nlens={}\neffect={}\n", self.dnd as u8, self.lens as u8, self.effect);
        s += &format!("auto_dark={},{},{}\n", self.auto_dark as u8, self.dark_hours[0], self.dark_hours[1]);
        s += &format!("dock_grow={}\n", self.dock_grow as u8);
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
        let _ = crate::config::write_whole(&f, s.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_the_dock() {
        let mut c = PanelCfg::default();
        assert_eq!(c.dock_find("Apps"), Some((0, 2)));
        c.dock_put("Sound", Some(1));
        c.dock_put("Time", Some(1));
        assert!(c.find("Sound").is_some(), "on the panel as before");
        c.dock_before("Time", 1, Some("Sound"));
        assert_eq!(c.dock_wings[1], ["Time", "Sound"]);
        c.dock_before("Time", 0, Some("Workspaces"));
        assert_eq!(c.dock_wings, [vec!["Launcher", "Time", "Workspaces", "Apps"], vec!["Sound"]].map(|l| l.into_iter().map(String::from).collect::<Vec<_>>()));
        c.dock_before("Time", 0, Some("Time"));
        c.dock_before("Time", 0, None);
        assert_eq!(c.dock_find("Time"), Some((0, 3)));
        c.dock_shift("Time", true);
        c.dock_shift("Sound", true);
        assert_eq!(c.dock_wings[1], ["Time", "Sound"], "over to the other side; nowhere to go at the end");
        assert_eq!(read_wings::<2>(";Sound,Sound,Nonsense"), [vec![], vec!["Sound".to_string()]], "the three buttons can be taken away");
    }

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

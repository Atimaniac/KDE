//! The full-screen start menu (an alternative to the launcher window, chosen
//! in Settings): tiles of the pinned apps, the recently used ones and the
//! system; all apps; and the search over them. It shares the launcher's list
//! of apps and their icons (`launcher::Menu`).

use super::flyouts::Fly;
use super::{extras, launch, launcher, StartGroup, StartScreen, StartTile, State};
use crate::i18n::{tr, trf};
use crate::popup::{self, item};
use crate::settings::ico;
use crate::shell::startmenu::{self, Launch};
use crate::shell::{pins, win};
use slint::{Color, ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Calm tile colours; white text reads on all of them.
const COLOURS: [[u8; 3]; 8] = [
    [0x5b, 0x8d, 0xb8],
    [0x5a, 0x9a, 0x8e],
    [0xa8, 0x65, 0x72],
    [0x55, 0x6f, 0x90],
    [0x7b, 0x6c, 0xa6],
    [0x9a, 0x7f, 0x4e],
    [0x63, 0x8a, 0x62],
    [0x4d, 0x64, 0x7a],
];

/// The same name always has the same colour.
fn colour(name: &str) -> Color {
    let n = name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let [r, g, b] = COLOURS[n as usize % COLOURS.len()];
    Color::from_rgb_u8(r, g, b)
}

const TERMINAL: &str = "M3 5 H21 V19 H3 Z M7 9 L10 12 L7 15 M12 15 H17";

/// Drawn icons of commands (programs have their own).
pub fn glyph(cmd: &str) -> &'static str {
    match cmd.to_lowercase().as_str() {
        "delfin" | "explorer.exe" => ico::FOLDER,
        "ms-settings:" | "control.exe" => ico::SLIDERS,
        "taskmgr.exe" => "M3 13 H7 L9.5 6 L14 18 L16.5 11 H21",
        "devmgmt.msc" => ico::CHIP,
        "wt.exe" => TERMINAL,
        "delfin --calc" => "M5 3 H19 V21 H5 Z M8 6.5 H16 V9.5 H8 Z M8.4 13 V13.6 M12 13 V13.6 M15.6 13 V13.6 M8.4 17 V17.6 M12 17 V17.6 M15.6 17 V17.6",
        "delfin --edit" => "M6 3 H14 L19 8 V21 H6 Z M14 3 V8 H19 M9 12 H16 M9 15 H16 M9 18 H13",
        "shell:recyclebinfolder" => ico::TRASH,
        _ => "",
    }
}

/// Something that can be started.
#[derive(Clone)]
struct Entry {
    name: String,
    target: Launch,
    /// Counts as "recently used" under its name.
    app: bool,
}

pub struct Start {
    ui: StartScreen,
    fly: Fly,
    menu: Rc<RefCell<launcher::Menu>>,
    /// What is on screen, in order: the tiles of all groups, or the apps.
    entries: Vec<Entry>,
    all: bool,
    selected: Option<usize>,
    armed: Option<(usize, Instant)>,
}

/// The next selected one: 0 left, 1 right, 2 up, 3 down.
fn step(selected: Option<usize>, key: i32, columns: usize, n: usize) -> Option<usize> {
    if n == 0 {
        return None;
    }
    let Some(i) = selected.map(|i| i.min(n - 1)) else { return Some(0) };
    Some(match key {
        0 => i.saturating_sub(1),
        1 => (i + 1).min(n - 1),
        2 if i >= columns => i - columns,
        3 if i + columns < n => i + columns,
        _ => i,
    })
}

pub fn setup(state: &Rc<RefCell<State>>, menu: &Rc<RefCell<launcher::Menu>>) -> Result<Rc<RefCell<Start>>, slint::PlatformError> {
    let ui = StartScreen::new()?;
    crate::glass::dress_with(&ui, true);
    let strings = |v: Vec<&str>| ModelRc::new(VecModel::from(v.into_iter().map(SharedString::from).collect::<Vec<_>>()));
    ui.set_power(strings(extras::POWER.iter().map(|p| tr(p)).collect()));
    ui.set_power_glyphs(strings(extras::POWER_GLYPHS.to_vec()));
    ui.set_user(std::env::var("USERNAME").unwrap_or_default().into());
    ui.set_search_hint(tr("Search applications…").into());
    ui.set_tiles_text(tr("Tiles").into());
    ui.set_apps_text(tr("All apps").into());
    let start = Rc::new(RefCell::new(Start {
        ui,
        fly: Fly::new("Delfin Start (Slint)"),
        menu: menu.clone(),
        entries: Vec::new(),
        all: false,
        selected: None,
        armed: None,
    }));

    let s = start.borrow();
    macro_rules! on {
        ($name:ident, |$x:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = Rc::downgrade(&start);
            s.ui.$name(move |$($arg),*| {
                let Some(x) = weak.upgrade() else { return };
                let Ok(mut $x) = x.try_borrow_mut() else { return };
                $body;
            });
        }};
    }
    on!(on_run, |x, i| x.run(i.max(0) as usize));
    on!(on_key, |x, k| {
        let columns = if x.all { x.ui.get_columns().max(1) as usize } else { 3 };
        x.selected = step(x.selected, k, columns, x.entries.len());
        x.show_selected();
    });
    on!(on_enter, |x| {
        // Just opened and Enter: nothing is selected, nothing happens.
        if let Some(i) = x.selected {
            x.run(i);
        }
    });
    on!(on_escape, |x| {
        if x.ui.get_query().is_empty() {
            x.close();
        } else {
            x.ui.set_query("".into());
            x.all = false;
            x.fill_from_pins();
        }
    });
    on!(on_switch_view, |x| {
        x.all = !x.all;
        x.ui.set_query("".into());
        x.fill_from_pins();
        x.ui.invoke_focus_search();
    });
    on!(on_edited, |x, _q| x.fill_from_pins());
    on!(on_power_clicked, |x, i| {
        let i = i.max(0) as usize;
        // Locking does no harm; the others take two clicks.
        if i == 0 || x.armed.is_some_and(|(j, t)| j == i && t.elapsed() < Duration::from_secs(3)) {
            x.close();
            extras::power(i);
        } else {
            x.armed = Some((i, Instant::now()));
            x.ui.set_armed(i as i32);
        }
    });
    let (weak, st) = (Rc::downgrade(&start), state.clone());
    s.ui.on_menu(move |i| {
        // The menu waits for a choice: nothing may stay borrowed.
        let (weak, st) = (weak.clone(), st.clone());
        slint::Timer::single_shot(Duration::from_millis(10), move || {
            let Some(x) = weak.upgrade() else { return };
            context_menu(&x, &st, i.max(0) as usize);
        });
    });
    let weak = Rc::downgrade(&start);
    s.ui.window().on_close_requested(move || {
        if let Some(mut x) = weak.upgrade().as_ref().and_then(|x| x.try_borrow_mut().ok()) {
            x.fly.open = false;
        }
        slint::CloseRequestResponse::HideWindow
    });
    drop(s);
    Ok(start)
}

/// What a right click on a program offers.
#[derive(Clone)]
enum Act {
    Open,
    Pin(bool),
    Location(PathBuf),
    Props(PathBuf),
    /// Out of its folder in COSMIC's library.
    Home,
}

/// What became of it.
pub enum Chosen {
    Nothing,
    /// Start the program, as a click does.
    Open,
    Pinned,
    /// Something else opens: the start menu is in the way.
    Elsewhere,
    Home,
}

/// The menu of a program in the start menus; waits for a choice and carries it
/// out, except for starting the program. Nothing may stay borrowed.
pub fn app_menu(owner: isize, name: &str, target: &Launch, in_folder: bool) -> Chosen {
    let pinned = pins::load().iter().any(|p| p.same_target(target));
    let mut entries = vec![item(tr("Open"), "", Act::Open)];
    entries.push(item(if pinned { tr("Unpin from taskbar") } else { tr("Pin to taskbar") }, "", Act::Pin(!pinned)));
    if let Launch::Path(p) = target {
        if p.is_file() {
            entries.push(item(tr("Open file location"), "", Act::Location(p.clone())));
            entries.push(item(tr("Properties"), "", Act::Props(p.clone())));
        }
    }
    if in_folder {
        entries.push(item(tr("Move to the library home"), "", Act::Home));
    }
    match popup::show(owner, entries) {
        None => Chosen::Nothing,
        Some(Act::Home) => Chosen::Home,
        Some(Act::Open) => Chosen::Open,
        Some(Act::Pin(on)) => {
            let mut all = pins::load();
            all.retain(|p| !p.same_target(target));
            if on {
                all.push(pins::Pin::new(name.to_string(), target.clone()));
            }
            pins::save(&all);
            Chosen::Pinned
        }
        Some(Act::Location(p)) => {
            win::spawn_self(p.parent());
            Chosen::Elsewhere
        }
        Some(Act::Props(p)) => {
            crate::shellops::properties(&p);
            Chosen::Elsewhere
        }
    }
}

/// The same for a file or folder that was found.
pub fn file_menu(owner: isize, p: &std::path::Path) -> Chosen {
    let entries = vec![
        item(tr("Open"), "", Act::Open),
        item(tr("Open file location"), "", Act::Location(p.to_path_buf())),
        item(tr("Properties"), "", Act::Props(p.to_path_buf())),
    ];
    match popup::show(owner, entries) {
        Some(Act::Open) => Chosen::Open,
        Some(Act::Location(p)) => {
            win::spawn_self(p.parent());
            Chosen::Elsewhere
        }
        Some(Act::Props(p)) => {
            crate::shellops::properties(&p);
            Chosen::Elsewhere
        }
        _ => Chosen::Nothing,
    }
}

fn context_menu(x: &Rc<RefCell<Start>>, state: &Rc<RefCell<State>>, i: usize) {
    let Some((e, owner)) = x.try_borrow().ok().and_then(|x| Some((x.entries.get(i)?.clone(), x.fly.hwnd))) else { return };
    match app_menu(owner, &e.name, &e.target, false) {
        Chosen::Nothing | Chosen::Home => {}
        Chosen::Open => x.borrow_mut().run(i),
        Chosen::Pinned => {
            state.borrow_mut().pins_loaded = false;
            x.borrow_mut().fill_from_pins();
        }
        Chosen::Elsewhere => x.borrow_mut().close(),
    }
}

impl Start {
    pub fn is_open(&self) -> bool {
        self.fly.open
    }

    pub fn close(&mut self) {
        if self.fly.open {
            self.fly.closing();
            let _ = self.ui.hide();
        }
    }

    /// Open it over the whole monitor (screen pixels).
    pub fn open(&mut self, monitor: [i32; 4]) {
        self.all = false;
        self.armed = None;
        self.ui.set_armed(-1);
        self.ui.set_query("".into());
        self.fill_from_pins();
        let w = self.ui.window();
        w.set_position(slint::PhysicalPosition::new(monitor[0], monitor[1]));
        w.set_size(slint::PhysicalSize::new((monitor[2] - monitor[0]) as u32, (monitor[3] - monitor[1]) as u32));
        let _ = self.ui.show();
        self.fly.open = true;
        self.fly.shown();
        crate::glass::window_moved();
        self.ui.invoke_focus_search();
    }

    /// Four times a second.
    pub fn tick(&mut self) {
        if self.fly.lost_focus() {
            self.close();
        }
        if self.armed.is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(3)) {
            self.armed = None;
            self.ui.set_armed(-1);
        }
    }

    /// Icons or apps arrived while it is open.
    pub fn refresh(&mut self) {
        if self.fly.open {
            let keep = self.selected;
            self.fill_from_pins();
            self.selected = keep.filter(|&i| i < self.entries.len());
            self.show_selected();
        }
    }

    pub fn snapshot(&self, name: &str) {
        super::save_snapshot(self.ui.window(), name);
    }

    fn show_selected(&self) {
        self.ui.set_selected(self.selected.map_or(-1, |i| i as i32));
        if let (true, Some(i)) = (self.all, self.selected) {
            self.ui.invoke_reveal(i as i32);
        }
    }

    fn run(&mut self, i: usize) {
        let Some(e) = self.entries.get(i).cloned() else { return };
        if e.app {
            self.menu.borrow_mut().used(&e.name);
        }
        self.close();
        launch(&e.target);
    }

    fn fill_from_pins(&mut self) {
        let menu = self.menu.clone();
        let m = menu.borrow();
        let tile = |e: &Entry| {
            let icon = m.icon_of(&e.name, &e.target);
            let glyph = match &e.target {
                Launch::Cmd(c) if !e.app || icon.is_none() => glyph(c),
                _ => "",
            };
            let glyph = if glyph.is_empty() && !e.app { TERMINAL } else { glyph };
            StartTile {
                name: e.name.as_str().into(),
                has_icon: icon.is_some() && glyph.is_empty(),
                icon: icon.unwrap_or_default(),
                glyph: glyph.into(),
                letter: e.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
                ink: colour(&e.name),
            }
        };
        let app = |a: &startmenu::AppEntry| Entry { name: a.name.clone(), target: a.target.clone(), app: true };
        let query = self.ui.get_query().trim().to_string();
        let grid = self.all || !query.is_empty();
        self.entries.clear();
        if grid {
            if query.is_empty() {
                self.entries = m.apps().iter().map(app).collect();
                self.selected = None;
            } else {
                self.entries = startmenu::search(m.apps(), &query).into_iter().map(|i| app(&m.apps()[i])).collect();
                // The last one runs the typed text as a command.
                self.entries.push(Entry { name: trf("Run \u{201c}{}\u{201d}", &[&query]), target: Launch::Cmd(query), app: false });
                self.selected = Some(0);
            }
            self.ui.set_apps(crate::ui::list(self.entries.iter().map(tile).collect()));
            self.ui.invoke_to_top();
        } else {
            let pinned: Vec<Entry> = pins::load().into_iter().take(12).map(|p| Entry { name: p.name, target: p.target, app: true }).collect();
            let recent = m.recent().iter().filter_map(|n| m.apps().iter().find(|a| &a.name == n)).take(6).map(app).collect();
            let sys = |name: &'static str, cmd: &str| Entry { name: tr(name).to_string(), target: Launch::Cmd(cmd.into()), app: false };
            let system = vec![
                sys("This PC", "delfin"),
                sys("Settings", "ms-settings:"),
                sys("Task Manager", "taskmgr.exe"),
                sys("Device Manager", "devmgmt.msc"),
                sys("Terminal", "wt.exe"),
                sys("Recycle Bin", "shell:RecycleBinFolder"),
            ];
            let mut groups = Vec::new();
            for (caption, list) in [(tr("Pinned"), pinned), (tr("Recently Used"), recent), (tr("System"), system)] {
                if !list.is_empty() {
                    groups.push(StartGroup { caption: caption.into(), first: self.entries.len() as i32, tiles: crate::ui::list(list.iter().map(tile).collect()) });
                    self.entries.extend(list);
                }
            }
            self.ui.set_groups(crate::ui::list(groups));
            self.selected = None;
        }
        self.ui.set_all(grid);
        self.ui.set_selected(self.selected.map_or(-1, |i| i as i32));
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn arrows() {
        assert_eq!(step(None, 3, 3, 10), Some(0));
        assert_eq!(step(Some(0), 3, 3, 10), Some(3));
        assert_eq!(step(Some(8), 3, 3, 10), Some(8), "no row below");
        assert_eq!(step(Some(1), 2, 3, 10), Some(1), "no row above");
        assert_eq!(step(Some(9), 1, 3, 10), Some(9));
        assert_eq!(step(Some(0), 0, 3, 10), Some(0));
        assert_eq!(step(Some(0), 1, 3, 0), None);
    }
}

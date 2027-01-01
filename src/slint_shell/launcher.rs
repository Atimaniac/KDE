//! The application launcher (Slint): search, categories, places, power.

use super::{image_from_rgba, launch, panel_h};
use crate::i18n::tr;
use crate::shell::startmenu::{self, AppEntry, Category, Launch};
use crate::shell::win;
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::extras::{self, POWER};
use super::start::Chosen;
use super::{AppItem, Launcher, LauncherText};

/// Launcher size in logical pixels.
const LAUNCHER_W: f32 = 720.0;
const LAUNCHER_H: f32 = 520.0;
const TITLE: &str = "Delfin Launcher (Slint)";

/// Places on the right of the launcher.
#[derive(Clone, Copy)]
enum Place {
    Home,
    Documents,
    Downloads,
    Pictures,
    Settings,
    TaskManager,
}

const PLACES: [Place; 6] = [Place::Home, Place::Documents, Place::Downloads, Place::Pictures, Place::Settings, Place::TaskManager];

/// The launcher's data (UI thread only).
pub struct Menu {
    apps: Vec<AppEntry>,
    /// Indices into `apps` of what the list shows.
    shown: Vec<usize>,
    category: usize,
    query: String,
    recent: Vec<String>,
    /// Icons by app name (names are unique after merging).
    icons: HashMap<String, Image>,
    /// Of pins that aren't in the list.
    extra_icons: RefCell<HashMap<PathBuf, Option<Image>>>,
    /// Filled by the icon thread: (app name, w, h, RGBA).
    icon_inbox: Arc<Mutex<Vec<(String, usize, usize, Vec<u8>)>>>,
    store: Option<std::sync::mpsc::Receiver<Vec<AppEntry>>>,
    descriptions: Option<std::sync::mpsc::Receiver<Vec<(PathBuf, String)>>>,
    hwnd: isize,
    shown_at: std::time::Instant,
    /// It was the window in front since it opened.
    had_focus: bool,
    pub open: bool,
    power_armed: Option<(usize, std::time::Instant)>,
}

impl Menu {
    pub fn new() -> Self {
        let apps = startmenu::scan();
        let paths = apps
            .iter()
            .filter_map(|a| match &a.target {
                Launch::Path(p) => Some(p.clone()),
                Launch::Cmd(_) => None,
            })
            .collect();
        let m = Menu {
            descriptions: Some(startmenu::describe(paths)),
            store: Some(startmenu::scan_store_apps()),
            apps,
            shown: Vec::new(),
            category: 0,
            query: String::new(),
            recent: startmenu::load_recent(),
            icons: HashMap::new(),
            extra_icons: RefCell::new(HashMap::new()),
            icon_inbox: Arc::new(Mutex::new(Vec::new())),
            hwnd: 0,
            shown_at: std::time::Instant::now(),
            had_focus: false,
            open: false,
            power_armed: None,
        };
        m.load_icons(m.apps.clone());
        m
    }

    pub fn recent(&self) -> &[String] {
        &self.recent
    }

    /// An app was started from the other start menu.
    pub fn used(&mut self, name: &str) {
        startmenu::push_recent(&mut self.recent, name);
    }

    /// The icon of an app, or of a pin that starts the same thing.
    pub fn icon_of(&self, name: &str, target: &Launch) -> Option<Image> {
        let same = |a: &AppEntry| match (&a.target, target) {
            (Launch::Path(a), Launch::Path(b)) => a == b,
            (Launch::Cmd(a), Launch::Cmd(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        };
        let by_name = self.icons.get(name).or_else(|| self.apps.iter().find(|a| same(a)).and_then(|a| self.icons.get(&a.name)));
        by_name.cloned().or_else(|| {
            let Launch::Path(p) = target else { return None };
            let mut extra = self.extra_icons.borrow_mut();
            extra.entry(p.clone()).or_insert_with(|| win::file_icon_rgba(p, true).and_then(|(w, h, px)| image_from_rgba(w, h, &px))).clone()
        })
    }

    /// Everything the launcher lists (to find a Store app by its package).
    pub fn apps(&self) -> &[AppEntry] {
        &self.apps
    }

    /// Read the icons of these apps on a background thread.
    fn load_icons(&self, apps: Vec<AppEntry>) {
        let inbox = self.icon_inbox.clone();
        std::thread::spawn(move || {
            unsafe {
                windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2);
            }
            let me = std::env::current_exe().ok();
            for a in apps {
                let path = match &a.target {
                    Launch::Path(p) => Some(p.clone()),
                    Launch::Cmd(c) if c == "delfin" => me.clone(),
                    Launch::Cmd(_) => None,
                };
                let Some(path) = path else { continue };
                if let Some((w, h, px)) = win::file_icon_rgba(&path, true) {
                    inbox.lock().unwrap_or_else(|p| p.into_inner()).push((a.name, w, h, px));
                }
            }
        });
    }

    /// Pick up finished background work. True when the list should be redrawn.
    fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.store {
            if let Ok(store) = rx.try_recv() {
                let before: std::collections::HashSet<String> = self.apps.iter().map(|a| a.name.clone()).collect();
                startmenu::merge_store_apps(&mut self.apps, store);
                let new: Vec<AppEntry> = self.apps.iter().filter(|a| !before.contains(&a.name)).cloned().collect();
                self.load_icons(new);
                self.store = None;
                changed = true;
            }
        }
        if let Some(rx) = &self.descriptions {
            if let Ok(list) = rx.try_recv() {
                for (path, desc) in list {
                    for a in self.apps.iter_mut() {
                        if matches!(&a.target, Launch::Path(p) if *p == path) {
                            a.desc = desc.clone();
                        }
                    }
                }
                self.descriptions = None;
                changed = true;
            }
        }
        let arrived: Vec<_> = std::mem::take(&mut *self.icon_inbox.lock().unwrap_or_else(|p| p.into_inner()));
        for (name, w, h, px) in arrived {
            if let Some(img) = image_from_rgba(w, h, &px) {
                self.icons.insert(name, img);
                changed = true;
            }
        }
        changed
    }

    fn filter(&mut self) {
        self.shown = if !self.query.trim().is_empty() {
            startmenu::search(&self.apps, &self.query)
        } else {
            match Category::LIST[self.category] {
                Category::All => (0..self.apps.len()).collect(),
                Category::Recent => self
                    .recent
                    .iter()
                    .filter_map(|n| self.apps.iter().position(|a| &a.name == n))
                    .collect(),
                cat => (0..self.apps.len()).filter(|&i| startmenu::category_of(&self.apps[i]) == Some(cat)).collect(),
            }
        };
    }

    fn items(&self) -> Vec<AppItem> {
        self.shown
            .iter()
            .map(|&i| {
                let a = &self.apps[i];
                // (A drawn one for Delfin's own: a program of the same name may have left its icon.)
                let own = matches!(&a.target, Launch::Cmd(c) if c != "delfin");
                let icon = if own { None } else { self.icons.get(&a.name).cloned() };
                AppItem {
                    name: a.name.clone().into(),
                    desc: a.desc.clone().into(),
                    has_icon: icon.is_some(),
                    icon: icon.unwrap_or_default(),
                    glyph: match &a.target {
                        Launch::Cmd(c) => super::start::glyph(c),
                        _ => "",
                    }
                    .into(),
                    letter: a.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
                }
            })
            .collect()
    }
}

fn show_menu_list(l: &Launcher, m: &mut Menu) {
    m.filter();
    l.set_category(m.category as i32);
    l.set_apps(ModelRc::new(VecModel::from(m.items())));
}

/// Open the launcher above the panel of the monitor whose bottom-left
/// corner is `corner` (screen pixels), at that monitor's `scale`.
pub fn open_launcher(l: &Launcher, m: &mut Menu, corner: (i32, i32), scale: f32) {
    let window = l.window();
    let panel = (panel_h() * scale).round() as i32;
    window.set_size(slint::LogicalSize::new(LAUNCHER_W, LAUNCHER_H));
    let height = (LAUNCHER_H * scale).round() as i32;
    window.set_position(slint::PhysicalPosition::new(corner.0, corner.1 - panel - height));
    m.query.clear();
    l.set_query(SharedString::new());
    l.set_selected(0);
    l.set_power_armed(-1);
    l.set_tab(0);
    m.power_armed = None;
    show_menu_list(l, m);
    let _ = l.show();
    m.open = true;
    m.shown_at = std::time::Instant::now();
    m.hwnd = win::find_window(TITLE).filter(|&h| win::pid_of(h) == std::process::id()).unwrap_or(0);
    if m.hwnd != 0 {
        super::tool_window(m.hwnd, false);
        crate::shell::anim::prepare_open(m.hwnd as _);
    }
    crate::glass::window_moved();
    if m.hwnd != 0 {
        win::switch_to(m.hwnd);
    }
    m.had_focus = m.hwnd != 0 && win::foreground() == m.hwnd;
    l.invoke_focus_search();
}

pub fn close_launcher(l: &Launcher, m: &mut Menu) {
    if m.open {
        m.open = false;
        crate::shell::anim::play_close(TITLE);
        let _ = l.hide();
    }
}

fn open_place(p: Place) {
    let self_with = |arg: &str| {
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).arg(arg).spawn();
        }
    };
    let folder = |d: Option<PathBuf>| {
        if let Some(d) = d {
            win::spawn_self(Some(&d));
        }
    };
    match p {
        Place::Home => folder(dirs::home_dir()),
        Place::Documents => folder(dirs::document_dir()),
        Place::Downloads => folder(dirs::download_dir()),
        Place::Pictures => folder(dirs::picture_dir()),
        Place::Settings => self_with("--settings"),
        Place::TaskManager => self_with("--taskmgr"),
    }
}

fn place_label(p: Place) -> &'static str {
    match p {
        Place::Home => tr("Home"),
        Place::Documents => tr("Documents"),
        Place::Downloads => tr("Downloads"),
        Place::Pictures => tr("Pictures"),
        Place::Settings => tr("Settings"),
        Place::TaskManager => tr("Task Manager"),
    }
}

pub fn setup_launcher(menu: Rc<RefCell<Menu>>) -> Result<Launcher, slint::PlatformError> {
    let l = Launcher::new()?;
    crate::glass::dress(&l);
    let strings = |v: Vec<&str>| ModelRc::new(VecModel::from(v.into_iter().map(SharedString::from).collect::<Vec<_>>()));
    l.set_categories(strings(Category::LIST.iter().map(|c| c.label()).collect()));
    l.set_places(strings(PLACES.iter().map(|&p| place_label(p)).collect()));
    l.set_power(strings(POWER.iter().map(|p| tr(p)).collect()));
    l.set_texts(LauncherText {
        search_hint: tr("Type to search").into(),
        nothing: tr("Nothing here").into(),
        run_hint: tr("Press Enter to run it as a command").into(),
        apps_tab: tr("Applications").into(),
        places_tab: tr("Places").into(),
    });
    l.set_user(std::env::var("USERNAME").unwrap_or_default().into());

    let weak = l.as_weak();
    let m = menu.clone();
    l.on_query_edited(move |q| {
        let Some(l) = weak.upgrade() else { return };
        let mut m = m.borrow_mut();
        m.query = q.to_string();
        show_menu_list(&l, &mut m);
    });

    let weak = l.as_weak();
    let m = menu.clone();
    l.on_category_picked(move |i| {
        let Some(l) = weak.upgrade() else { return };
        let mut m = m.borrow_mut();
        m.category = (i.max(0) as usize).min(Category::LIST.len() - 1);
        m.query.clear();
        show_menu_list(&l, &mut m);
    });

    let weak = l.as_weak();
    let m = menu.clone();
    l.on_app_activated(move |i| {
        let Some(l) = weak.upgrade() else { return };
        let mut m = m.borrow_mut();
        let Some(&idx) = m.shown.get(i.max(0) as usize) else { return };
        let app = m.apps[idx].clone();
        startmenu::push_recent(&mut m.recent, &app.name);
        close_launcher(&l, &mut m);
        launch(&app.target);
    });

    let weak = l.as_weak();
    let m = menu.clone();
    l.on_app_menu(move |i| {
        // The menu waits for a choice: nothing may stay borrowed.
        let (weak, m) = (weak.clone(), m.clone());
        slint::Timer::single_shot(Duration::from_millis(10), move || {
            let Some(l) = weak.upgrade() else { return };
            let found = m.try_borrow().ok().and_then(|m| Some((m.apps[*m.shown.get(i.max(0) as usize)?].clone(), m.hwnd)));
            let Some((app, owner)) = found else { return };
            match super::start::app_menu(owner, &app.name, &app.target, false) {
                Chosen::Open => l.invoke_app_activated(i),
                Chosen::Elsewhere => close_launcher(&l, &mut m.borrow_mut()),
                _ => {}
            }
        });
    });

    let weak = l.as_weak();
    let m = menu.clone();
    l.on_run_typed(move |cmd| {
        let Some(l) = weak.upgrade() else { return };
        let cmd = cmd.trim().to_string();
        if cmd.is_empty() {
            return;
        }
        close_launcher(&l, &mut m.borrow_mut());
        launch(&Launch::Cmd(cmd));
    });

    let weak = l.as_weak();
    let m = menu.clone();
    l.on_place_activated(move |i| {
        let Some(l) = weak.upgrade() else { return };
        close_launcher(&l, &mut m.borrow_mut());
        if let Some(&p) = PLACES.get(i.max(0) as usize) {
            open_place(p);
        }
    });

    // Power: click twice (the first click arms the button for 3 seconds).
    let weak = l.as_weak();
    let m = menu.clone();
    l.on_power_activated(move |i| {
        let Some(l) = weak.upgrade() else { return };
        let i = i.max(0) as usize;
        let mut m = m.borrow_mut();
        let armed = m.power_armed.is_some_and(|(j, t)| j == i && t.elapsed() < Duration::from_secs(3));
        if !armed {
            m.power_armed = Some((i, std::time::Instant::now()));
            l.set_power_armed(i as i32);
            return;
        }
        close_launcher(&l, &mut m);
        extras::power(i);
    });

    // Closed by the system (Alt+F4): Slint hides the window, we note it.
    let m = menu.clone();
    l.window().on_close_requested(move || {
        if let Ok(mut m) = m.try_borrow_mut() {
            m.open = false;
        }
        slint::CloseRequestResponse::HideWindow
    });

    let weak = l.as_weak();
    let m = menu;
    l.on_close_requested(move || {
        if let Some(l) = weak.upgrade() {
            close_launcher(&l, &mut m.borrow_mut());
        }
    });
    Ok(l)
}

/// Close the launcher when another window comes to the front (Explorer's
/// start menu does the same), disarm power buttons, pick up background work.
/// True when there are new apps or icons.
pub fn tick_launcher(l: &Launcher, m: &mut Menu) -> bool {
    let news = m.poll();
    if news && m.open {
        let selected = l.get_selected();
        show_menu_list(l, m);
        l.set_selected(selected);
    }
    if m.power_armed.is_some_and(|(_, t)| t.elapsed() >= Duration::from_secs(3)) {
        m.power_armed = None;
        l.set_power_armed(-1);
    }
    if m.open && m.hwnd != 0 && m.shown_at.elapsed() > Duration::from_millis(400) {
        let fg = win::foreground();
        if fg == m.hwnd {
            m.had_focus = true;
        } else if !m.had_focus {
            // Windows didn't let it to the front (opened by a key the hook
            // caught): ask again instead of closing what was just opened.
            win::switch_to(m.hwnd);
            m.had_focus = win::foreground() == m.hwnd;
            if m.shown_at.elapsed() > Duration::from_secs(8) {
                close_launcher(l, m);
            }
        } else if fg != 0 {
            close_launcher(l, m);
        }
    }
    news
}

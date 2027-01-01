//! The COSMIC look of the shell (a setting): a panel along the top, a dock,
//! COSMIC's launcher and app library, and its shortcuts. The windows are in
//! `ui/cosmic/shell.slint`; tiling is `shell::tiling`, the line around the
//! window in front `shell::hint`.
//!
//! The panel is the ordinary one (`Panel`) with other contents; the dock
//! shows the same tasks and hands its clicks to the panel's callbacks.

use super::flyouts::Fly;
use super::{launch, launcher, monitor_of, CosmicDock, CosmicLauncher, CosmicLibrary, FoundItem, LibraryGroup, Monitor, State};
use crate::i18n::{lang, month_in_date, tr, Lang};
use crate::shell::startmenu::{self, Category, Launch};
use crate::shell::tiling::{self, Dir};
use crate::shell::win;
use chrono::{Datelike, Timelike};
use slint::{ComponentHandle, Image, ModelRc};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// The panel's height, the dock's, and the gap under the dock (logical pixels).
pub const BAR_H: f32 = 32.0;
pub const DOCK_H: f32 = 64.0;
pub const DOCK_GAP: f32 = 4.0;
/// Between the panel and the launcher, the library and pop-ups.
const BELOW: f32 = 16.0;
const LIBRARY: (f32, f32) = (1200.0, 690.0);

pub fn on() -> bool {
    win::COSMIC.load(Ordering::Relaxed)
}

/// What the shortcuts of COSMIC do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    Focus(Dir),
    Move(Dir),
    Desk(usize),
    TakeTo(usize),
    Close,
    Maximize,
    Library,
    Terminal,
    Browser,
    Tiling,
    Float,
    Turn,
}

/// A window of ours without a frame of any kind: exactly as large as asked
/// (Windows makes windows with a resizable frame at least 39 pixels high).
pub fn bare(h: isize, at: [i32; 4]) {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let style = GetWindowLongPtrW(h as _, GWL_STYLE) as u32;
        let bare = style & !(WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX) | WS_POPUP;
        if style != bare {
            SetWindowLongPtrW(h as _, GWL_STYLE, bare as isize);
        }
        SetWindowPos(h as _, std::ptr::null_mut(), at[0], at[1], at[2], at[3], SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    }
}

/// The date and time as the panel shows them: "Jan 1 12:00", "1 sty 12:00".
pub fn clock(now: &chrono::DateTime<chrono::Local>) -> String {
    let month: String = month_in_date(now.month()).chars().take(3).collect();
    let time = format!("{:02}:{:02}", now.hour(), now.minute());
    match lang() {
        Lang::Pl => format!("{} {month} {time}", now.day()),
        Lang::En => format!("{month} {} {time}", now.day()),
    }
}

// ---------------------------------------------------------------- dock

pub struct Dock {
    pub ui: CosmicDock,
    title: String,
    pub hwnd: isize,
    /// Where it was last put: left, top, width, height.
    pub at: [i32; 4],
}

impl Dock {
    pub fn new(index: usize, panel: &super::Panel, tasks: ModelRc<super::TaskItem>) -> Result<Dock, slint::PlatformError> {
        let ui = CosmicDock::new()?;
        let title = format!("Delfin Dock (Slint) {}", index + 1);
        ui.set_dock_title(title.as_str().into());
        ui.set_tasks(tasks);
        ui.set_launcher_text(tr("Launcher").into());
        ui.set_workspaces_text(tr("Workspaces").into());
        ui.set_apps_text(tr("Applications").into());
        macro_rules! pass {
            ($($on:ident => $invoke:ident($($a:ident),*);)*) => {$({
                let p = panel.as_weak();
                ui.$on(move |$($a),*| {
                    if let Some(p) = p.upgrade() {
                        p.$invoke($($a),*);
                    }
                });
            })*};
        }
        pass! {
            on_launcher => invoke_launcher();
            on_workspaces => invoke_workspaces();
            on_apps => invoke_apps();
            on_task_left => invoke_task_left(id);
            on_task_middle => invoke_task_middle(id);
            on_task_right => invoke_task_right(id);
            on_task_placed => invoke_task_placed(id, x, w);
            on_panel_right => invoke_panel_right();
        }
        crate::glass::dress(&ui);
        ui.window().on_close_requested(|| slint::CloseRequestResponse::KeepWindowShown);
        ui.show()?;
        Ok(Dock { ui, title, hwnd: 0, at: [0; 4] })
    }

    /// As wide as its icons, in the middle of the bottom edge. Called often:
    /// it does something only when that changed.
    pub fn place(&mut self, m: &Monitor, own_pid: u32) {
        let scale = self.ui.window().scale_factor();
        let px = |v: f32| (v * scale).round() as i32;
        let w = px(self.ui.get_wanted_width()).clamp(1, m.rect[2] - m.rect[0]);
        let h = px(DOCK_H);
        if self.hwnd != 0 && !win::is_window(self.hwnd) {
            self.hwnd = 0; // the window of an earlier dock
        }
        let at = [(m.rect[0] + m.rect[2] - w) / 2, m.rect[3] - px(DOCK_GAP) - h, w, h];
        if self.hwnd != 0 && at == self.at {
            return;
        }
        if self.hwnd == 0 {
            let Some(h) = win::find_window(&self.title).filter(|&h| win::pid_of(h) == own_pid) else { return };
            self.hwnd = h;
            super::tool_window(h, true);
            win::panel_on_top(h);
        }
        self.at = at;
        bare(self.hwnd, at);
        crate::glass::window_moved();
    }
}

// ---------------------------------------------------------------- launcher and library

/// What a row of the launcher or an icon of the library starts.
#[derive(Clone)]
enum Found {
    App(String, Launch),
    Window(isize),
}

pub struct Menus {
    launcher: CosmicLauncher,
    fly: Fly,
    library: CosmicLibrary,
    lib_fly: Fly,
    menu: Rc<RefCell<launcher::Menu>>,
    state: std::rc::Weak<RefCell<State>>,
    found: Vec<Found>,
    group: usize,
}

/// The folders along the bottom of the library: what is in them, the name, the icon.
const GROUPS: [(Option<Category>, &str, i32); 7] = [
    (None, "Library Home", 0),
    (Some(Category::Office), "Office", 1),
    (Some(Category::System), "System", 2),
    (Some(Category::Internet), "Internet", 3),
    (Some(Category::Graphics), "Graphics", 4),
    (Some(Category::Games), "Games", 5),
    (Some(Category::Multimedia), "Multimedia", 6),
];

pub fn setup(state: &Rc<RefCell<State>>, menu: &Rc<RefCell<launcher::Menu>>) -> Result<Rc<RefCell<Menus>>, slint::PlatformError> {
    let (launcher, library) = (CosmicLauncher::new()?, CosmicLibrary::new()?);
    crate::glass::dress(&launcher);
    crate::glass::dress(&library);
    launcher.set_hint(tr("Type to search apps…").into());
    library.set_hint(tr("Type to search apps…").into());
    library.set_groups(crate::ui::list(GROUPS.iter().map(|g| LibraryGroup { name: tr(g.1).into(), icon: g.2 }).collect()));
    let all = Rc::new(RefCell::new(Menus {
        launcher,
        fly: Fly::new("Delfin COSMIC Launcher (Slint)"),
        library,
        lib_fly: Fly::new("Delfin COSMIC Library (Slint)"),
        menu: menu.clone(),
        state: Rc::downgrade(state),
        found: Vec::new(),
        group: 0,
    }));
    let a = all.borrow();
    macro_rules! on {
        ($ui:ident . $name:ident, |$x:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = Rc::downgrade(&all);
            a.$ui.$name(move |$($arg),*| {
                let Some(x) = weak.upgrade() else { return };
                let Ok(mut $x) = x.try_borrow_mut() else { return };
                $body;
            });
        }};
    }
    on!(launcher.on_edited, |x, _q| x.fill_launcher());
    on!(launcher.on_run, |x, i| x.run(i));
    on!(launcher.on_close_requested, |x| x.close());
    on!(library.on_edited, |x, _q| x.fill_library());
    on!(library.on_run, |x, i| x.run(i));
    on!(library.on_close_requested, |x| x.close());
    on!(library.on_group_picked, |x, i| {
        x.group = (i.max(0) as usize).min(GROUPS.len() - 1);
        x.library.set_query("".into());
        x.fill_library();
    });
    let weak = Rc::downgrade(&all);
    a.library.on_menu(move |i| {
        // The menu waits for a choice: nothing may stay borrowed.
        let weak = weak.clone();
        slint::Timer::single_shot(Duration::from_millis(10), move || {
            let Some(x) = weak.upgrade() else { return };
            let found = x.try_borrow().ok().and_then(|x| Some((x.found.get(i.max(0) as usize)?.clone(), x.lib_fly.hwnd)));
            let Some((Found::App(name, target), owner)) = found else { return };
            use super::start::Chosen;
            match super::start::app_menu(owner, &name, &target) {
                Chosen::Open => x.borrow_mut().run(i),
                Chosen::Elsewhere => x.borrow_mut().close(),
                _ => {}
            }
        });
    });
    drop(a);
    Ok(all)
}

impl Menus {
    pub fn is_open(&self) -> bool {
        self.fly.open || self.lib_fly.open
    }

    pub fn close(&mut self) {
        if self.fly.open {
            self.fly.closing();
            let _ = self.launcher.hide();
        }
        if self.lib_fly.open {
            self.lib_fly.closing();
            let _ = self.library.hide();
        }
    }

    /// Four times a second. `news`: apps or icons arrived.
    pub fn tick(&mut self, news: bool) {
        if self.fly.lost_focus() || self.lib_fly.lost_focus() {
            self.close();
        }
        if news && self.fly.open {
            self.fill_launcher();
        } else if news && self.lib_fly.open {
            self.fill_library();
        }
    }

    fn below_panel(m: &Monitor, scale: f32, w: f32, h: f32) -> (slint::PhysicalPosition, slint::PhysicalSize) {
        let px = |v: f32| (v * scale).round() as i32;
        let top = m.rect[1] + px(BAR_H + BELOW);
        let (w, h) = (px(w).min(m.rect[2] - m.rect[0]), px(h).min(m.rect[3] - top - px(DOCK_GAP)));
        (slint::PhysicalPosition::new((m.rect[0] + m.rect[2] - w) / 2, top), slint::PhysicalSize::new(w as u32, h as u32))
    }

    pub fn open_launcher(&mut self, m: &Monitor, scale: f32) {
        let was = self.fly.open;
        self.close();
        if was {
            return;
        }
        self.launcher.set_query("".into());
        self.launcher.set_selected(0);
        self.fill_launcher();
        let w = self.launcher.window();
        let (pos, size) = Self::below_panel(m, scale, 664.0, self.launcher.get_wanted_height());
        w.set_position(pos);
        w.set_size(size);
        let _ = self.launcher.show();
        self.fly.shown();
        self.launcher.invoke_focus_search();
    }

    pub fn open_library(&mut self, m: &Monitor, scale: f32) {
        let was = self.lib_fly.open;
        self.close();
        if was {
            return;
        }
        self.group = 0;
        self.library.set_query("".into());
        self.library.set_selected(-1);
        self.fill_library();
        let w = self.library.window();
        let (pos, size) = Self::below_panel(m, scale, LIBRARY.0, LIBRARY.1);
        w.set_position(pos);
        w.set_size(size);
        let _ = self.library.show();
        self.lib_fly.shown();
        self.library.invoke_focus_search();
    }

    fn app(&self, m: &launcher::Menu, a: &startmenu::AppEntry) -> (Found, FoundItem) {
        let icon = m.icon_of(&a.name, &a.target);
        (Found::App(a.name.clone(), a.target.clone()), item(&a.name, &a.desc, icon, false))
    }

    /// The open windows, or what fits the typed text: windows first, then apps.
    fn fill_launcher(&mut self) {
        let query = self.launcher.get_query().trim().to_string();
        let low = query.to_lowercase();
        let menu = self.menu.clone();
        let m = menu.borrow();
        let mut list = Vec::new();
        if let Some(st) = self.state.upgrade() {
            if let Ok(s) = st.try_borrow() {
                for w in win::task_windows(s.own_pid) {
                    let exe = s.win_exe.get(&w.hwnd).map(|e| std::path::Path::new(e).file_stem().unwrap_or_default().to_string_lossy().to_string()).unwrap_or_default();
                    if query.is_empty() || w.title.to_lowercase().contains(&low) || exe.contains(&low) {
                        let icon = s.win_icons.get(&w.hwnd).and_then(|i| i.1.clone());
                        list.push((Found::Window(w.hwnd), item(&w.title, &exe, icon, true)));
                    }
                }
            }
        }
        if !query.is_empty() {
            list.extend(startmenu::search(m.apps(), &query).into_iter().take(20).map(|i| self.app(&m, &m.apps()[i])));
            if list.is_empty() {
                // Nothing fits: run what was typed.
                list.push((Found::App(query.clone(), Launch::Cmd(query.clone())), item(&query, tr("Run as a command"), None, false)));
            }
        }
        drop(m);
        let (found, items): (Vec<_>, Vec<_>) = list.into_iter().unzip();
        self.found = found;
        self.launcher.set_items(crate::ui::list(items));
        if self.fly.open && self.fly.hwnd != 0 {
            let w = self.launcher.window();
            let size = w.size();
            w.set_size(slint::PhysicalSize::new(size.width, (self.launcher.get_wanted_height() * w.scale_factor()).round() as u32));
        }
    }

    fn fill_library(&mut self) {
        let query = self.library.get_query().trim().to_string();
        let menu = self.menu.clone();
        let m = menu.borrow();
        let list: Vec<_> = if query.is_empty() {
            let wanted = GROUPS[self.group].0;
            m.apps().iter().filter(|a| wanted.is_none() || startmenu::category_of(a) == wanted).map(|a| self.app(&m, a)).collect()
        } else {
            startmenu::search(m.apps(), &query).into_iter().map(|i| self.app(&m, &m.apps()[i])).collect()
        };
        drop(m);
        let (found, items): (Vec<_>, Vec<_>) = list.into_iter().unzip();
        self.found = found;
        self.library.set_apps(crate::ui::list(items));
        self.library.set_group(self.group as i32);
        self.library.set_group_name(tr(GROUPS[self.group].1).into());
    }

    fn run(&mut self, i: i32) {
        let Some(f) = self.found.get(i.max(0) as usize).cloned() else { return };
        self.close();
        match f {
            Found::Window(h) => win::switch_to(h),
            Found::App(name, target) => {
                if let Ok(mut m) = self.menu.try_borrow_mut() {
                    m.used(&name);
                }
                launch(&target);
            }
        }
    }

    pub fn snapshot(&self) {
        if self.fly.open {
            super::save_snapshot(self.launcher.window(), "snap-cosmic-launcher.png");
        }
        if self.lib_fly.open {
            super::save_snapshot(self.library.window(), "snap-cosmic-library.png");
        }
    }
}

fn item(name: &str, desc: &str, icon: Option<Image>, window: bool) -> FoundItem {
    FoundItem {
        name: name.into(),
        desc: desc.into(),
        has_icon: icon.is_some(),
        icon: icon.unwrap_or_default(),
        letter: name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
        window,
    }
}

// ---------------------------------------------------------------- tiling

/// The windows as the panel lists them, for the tiling.
pub fn tile(s: &mut State, windows: &[win::TaskWindow]) {
    let seen: Vec<tiling::Seen> = windows.iter().map(|w| tiling::Seen { hwnd: w.hwnd, minimized: w.minimized, monitor: monitor_of(w.hwnd) }).collect();
    // (A new window is in front already: the one before it is split.)
    let front = s.split_at;
    s.tiler.update(s.desks.current, &seen, front);
    s.split_at = s.last_fg;
}

pub fn key(s: &mut State, key: Key) {
    let front = win::foreground();
    let desk = s.desks.current;
    let ours = front == 0 || win::pid_of(front) == s.own_pid;
    match key {
        Key::Desk(n) => s.desks.run(super::vdesk::Cmd::Go(n), front),
        Key::Terminal => launch(&Launch::Cmd("wt.exe".into())),
        Key::Browser => win::shell_open("https:"),
        Key::Tiling => set_tiling(s, !s.tiler.on),
        _ if ours => {}
        Key::Focus(d) => {
            let to = s.tiler.next_to(desk, front, d).or_else(|| nearest(s, front, d));
            if let Some(h) = to {
                win::switch_to(h);
            }
        }
        Key::Move(d) => {
            // (At the edge a tiled window stays where it is.)
            if !s.tiler.move_window(desk, front, d) && !tiling::is_tiled(front) {
                use crate::shell::snap;
                snap::key(match d {
                    Dir::Left => snap::Dir::Left,
                    Dir::Right => snap::Dir::Right,
                    Dir::Up => snap::Dir::Up,
                    Dir::Down => snap::Dir::Down,
                });
            }
        }
        Key::TakeTo(n) => s.desks.move_window(front, n, true),
        Key::Close => win::close(front),
        Key::Maximize => win::toggle_maximized(front),
        Key::Float => s.tiler.float(front),
        Key::Turn => s.tiler.turn(desk, front),
        Key::Library => {}
    }
    win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
}

/// Without tiling: the window on that side.
fn nearest(s: &State, front: isize, d: Dir) -> Option<isize> {
    let list: Vec<(isize, tiling::Rect)> = win::task_windows(s.own_pid).iter().filter(|w| !w.minimized).filter_map(|w| Some((w.hwnd, win::rect_of(w.hwnd)?))).collect();
    let mid = |r: tiling::Rect| ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2);
    let (x, y) = mid(list.iter().find(|w| w.0 == front)?.1);
    list.iter()
        .filter(|w| w.0 != front)
        .filter_map(|&(h, r)| {
            let (dx, dy) = (mid(r).0 - x, mid(r).1 - y);
            let (ahead, aside) = match d {
                Dir::Left => (-dx, dy.abs()),
                Dir::Right => (dx, dy.abs()),
                Dir::Up => (-dy, dx.abs()),
                Dir::Down => (dy, dx.abs()),
            };
            (ahead > 0).then_some((ahead + 2 * aside, h))
        })
        .min()
        .map(|x| x.1)
}

/// Turn tiling on or off, and remember it.
pub fn set_tiling(s: &mut State, on: bool) {
    s.tiler.set(on);
    for p in &s.panels {
        p.ui.set_tiling(on);
    }
    let mut c = crate::shell::panelcfg::PanelCfg::load();
    c.tiling = on;
    c.save();
    s.look.tiling = on;
    win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
}

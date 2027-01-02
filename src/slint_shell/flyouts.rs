//! Windows that open from the panel and the dock: how they open, where, and when
//! they close; and the menu of a task or a pin.
//!
//! They take the focus when they open and close when another window comes to
//! the front.

use super::{apps, vdesk, MenuEntry, PanelMenu, Slot, State};
use crate::i18n::{tr, trf};
use crate::shell::startmenu::{self, Launch};
use crate::shell::motion::{self, Edge};
use crate::shell::{own, pins, win};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const MENU_W: f32 = 260.0;

/// What a menu entry does.
pub enum Cmd {
    Launch(Launch),
    Pin(pins::Pin),
    Unpin(Launch),
    /// Delfin's Properties window for a file.
    Props(PathBuf),
    /// The folder that holds a file, in Delfin.
    Location(PathBuf),
    /// The graphics card a program gets.
    Card(PathBuf, u8),
    Close(Vec<isize>),
    Minimize(isize),
    Restore(isize),
    /// Put a window on another virtual desktop.
    MoveToDesk(isize, usize),
}

/// Pop-ups come from where the panel is.
pub fn from_bar() -> Edge {
    if super::cosmic::layout().bar.side == 0 { Edge::Bottom } else { Edge::Top }
}

/// One window above the panel.
pub struct Fly {
    title: &'static str,
    pub hwnd: isize,
    pub open: bool,
    pub shown_at: Instant,
    /// It was the window in front since it opened.
    had_focus: bool,
    /// Where it came from, and goes to.
    edge: Edge,
}

impl Fly {
    pub fn new(title: &'static str) -> Self {
        Fly { title, hwnd: 0, open: false, shown_at: Instant::now(), had_focus: false, edge: Edge::Nowhere }
    }

    /// After `show()`: find the window, keep it off the taskbar, bring it to the front.
    pub fn shown<T: ComponentHandle + 'static>(&mut self, ui: &T, edge: Edge) {
        self.edge = edge;
        self.shown_at_once();
        motion::appear(ui, self.hwnd, self.title, edge);
    }

    /// The same without any movement.
    pub fn shown_at_once(&mut self) {
        self.open = true;
        self.shown_at = Instant::now();
        // (Every time: its styles don't survive being hidden.)
        self.settle();
    }

    fn settle(&mut self) {
        self.hwnd = win::find_window(self.title).filter(|&h| win::pid_of(h) == std::process::id()).unwrap_or(0);
        if self.hwnd != 0 {
            super::tool_window(self.hwnd, false);
            win::switch_to(self.hwnd);
        }
        crate::glass::window_moved();
        self.had_focus = self.hwnd != 0 && win::foreground() == self.hwnd;
    }

    /// Before `hide()`.
    pub fn closing(&mut self, window: &slint::Window) {
        self.open = false;
        motion::vanish(window, self.hwnd, self.edge);
    }

    /// The same without any movement.
    pub fn closing_at_once(&mut self) {
        self.open = false;
    }

    /// Another window came to the front. A window Windows never let to the
    /// front stays (and asks again): it must not vanish as soon as it opens.
    pub fn lost_focus(&mut self) -> bool {
        // (The first time Windows has it only now.)
        if self.open && self.hwnd == 0 {
            self.settle();
        }
        if !self.open || self.hwnd == 0 || self.shown_at.elapsed() < Duration::from_millis(400) {
            return false;
        }
        let fg = win::foreground();
        if fg == self.hwnd {
            self.had_focus = true;
            return false;
        }
        if !self.had_focus {
            win::switch_to(self.hwnd);
            self.had_focus = win::foreground() == self.hwnd;
            // Give up after a few seconds: then it closes like any other.
            return self.shown_at.elapsed() > Duration::from_secs(8);
        }
        fg != 0
    }
}

pub struct Flyouts {
    menu: PanelMenu,
    menu_fly: Fly,
    cmds: Vec<Cmd>,
}

/// Where a flyout goes: the monitor of the panel it belongs to.
#[derive(Clone, Copy)]
pub struct Anchor {
    /// Screen pixels: left, top, right, bottom.
    pub monitor: [i32; 4],
    pub scale: f32,
    /// The pointer (screen pixels).
    pub x: i32,
    pub y: i32,
    pub panel: usize,
    /// It belongs to the dock, not to the panel.
    pub dock: bool,
}

impl Anchor {
    pub fn of(s: &State, panel: usize) -> Option<Anchor> {
        let p = s.panels.get(panel)?;
        Some(Anchor { monitor: p.monitor.rect, scale: p.ui.window().scale_factor(), x: super::cursor().0, y: super::cursor().1, panel, dock: super::dockwings::asks() })
    }

    /// The same, for what belongs to the tasks (in the dock).
    pub fn of_tasks(s: &State, panel: usize) -> Option<Anchor> {
        Self::of(s, panel).map(|a| Anchor { dock: true, ..a })
    }

    /// The top-left corner of a window of this size (logical pixels) that
    /// belongs to the panel or the dock: centred on `x_centre` and kept on the
    /// monitor; without one, in the right corner.
    pub fn place(&self, w: f32, h: f32, x_centre: Option<i32>) -> slint::PhysicalPosition {
        let (pw, ph) = ((w * self.scale).round() as i32, (h * self.scale).round() as i32);
        let [left, top, right, bottom] = self.monitor;
        // COSMIC's pop-ups are centred on what was clicked, 4 pixels away.
        let l = super::cosmic::layout();
        let px = |v: f32| (v * self.scale).round() as i32;
        let (side, far) = if self.dock { (l.dock.side, l.dock_h() + super::cosmic::GAP + if l.dock.side == l.bar.side { l.bar_h() } else { 0.0 }) } else { (l.bar.side, l.bar_h()) };
        let (gap, far) = (px(4.0), px(far + 4.0));
        let along = |c: i32, size: i32, from: i32, to: i32| (c - size / 2).clamp(from + gap, (to - size - gap).max(from + gap));
        let x = match (side, x_centre) {
            (1, _) => left + far,
            (2, _) => right - far - pw,
            (_, Some(c)) => along(c, pw, left, right),
            (_, None) => (right - pw - gap).max(left),
        };
        let y = match side {
            0 => bottom - far - ph,
            1 | 2 => along(self.y, ph, top, bottom),
            _ => top + far,
        };
        slint::PhysicalPosition::new(x, y)
    }
}

pub fn setup(state: &Rc<RefCell<State>>) -> Result<Rc<RefCell<Flyouts>>, slint::PlatformError> {
    let menu = PanelMenu::new()?;
    crate::glass::dress(&menu);

    let fly = Rc::new(RefCell::new(Flyouts {
        menu,
        menu_fly: Fly::new("Delfin Menu (Slint)"),
        cmds: Vec::new(),
    }));

    {
        let f = fly.borrow();
        let (weak, st) = (Rc::downgrade(&fly), state.clone());
        f.menu.on_picked(move |i| {
            let Some(fly) = weak.upgrade() else { return };
            let cmd = {
                let mut f = fly.borrow_mut();
                let i = i.max(0) as usize;
                let cmd = (i < f.cmds.len()).then(|| f.cmds.swap_remove(i));
                f.close_menu();
                cmd
            };
            if let Some(cmd) = cmd {
                run(&mut st.borrow_mut(), cmd);
            }
        });
        // Closed by the system (Alt+F4): Slint hides the window, we note it.
        let weak = Rc::downgrade(&fly);
        f.menu.window().on_close_requested(move || {
            if let Some(mut f) = weak.upgrade().as_ref().and_then(|fly| fly.try_borrow_mut().ok()) {
                f.menu_fly.open = false;
            }
            slint::CloseRequestResponse::HideWindow
        });
        let weak = Rc::downgrade(&fly);
        f.menu.on_close_requested(move || {
            if let Some(fly) = weak.upgrade() {
                fly.borrow_mut().close_menu();
            }
        });
    }
    Ok(fly)
}

impl Flyouts {
    pub fn any_open(&self) -> bool {
        self.menu_fly.open
    }

    pub fn close_menu(&mut self) {
        if self.menu_fly.open {
            self.menu_fly.closing(self.menu.window());
            let _ = self.menu.hide();
        }
    }

    pub fn close_all(&mut self) {
        self.close_menu();
    }

    /// `--snap`: pictures of the open flyouts.
    pub fn snapshot_menu(&self, name: &str) {
        super::save_snapshot(self.menu.window(), name);
    }

    /// Close what lost the focus (every tick of the fast timer).
    pub fn tick(&mut self) {
        if self.menu_fly.lost_focus() {
            self.close_menu();
        }
    }

    /// Open the menu with these entries above the pointer.
    pub fn open_menu(&mut self, at: Anchor, heading: &str, items: Vec<(String, Cmd)>) {
        self.close_all();
        if items.is_empty() {
            return;
        }
        let entries: Vec<MenuEntry> =
            items.iter().map(|(text, cmd)| MenuEntry { text: text.into(), danger: matches!(cmd, Cmd::Close(_)) }).collect();
        // Same numbers as the layout in panel.slint.
        let h = 39.0 + 30.0 * entries.len() as f32;
        self.cmds = items.into_iter().map(|(_, c)| c).collect();
        self.menu.set_heading(heading.into());
        self.menu.set_entries(ModelRc::new(VecModel::from(entries)));
        let window = self.menu.window();
        window.set_size(slint::LogicalSize::new(MENU_W, h));
        window.set_position(at.place(MENU_W, h, Some(at.x)));
        let _ = self.menu.show();
        self.menu_fly.shown(&self.menu, Edge::Nowhere);
        self.menu.invoke_focus_keys();
    }

}

// ---------------------------------------------------------------- menus

fn real_file(l: &Launch) -> Option<PathBuf> {
    match l {
        Launch::Path(p) if p.is_file() => Some(p.clone()),
        _ => None,
    }
}

/// The menu of a slot of the panel: (heading, entries).
/// The program of a window and a pin that starts it. (Store apps run inside
/// ApplicationFrameHost: nothing to pin there.)
fn program_of(h: isize, apps: &apps::Menu) -> Option<(PathBuf, pins::Pin)> {
    let exe = win::window_exe(h).filter(|e| {
        let n = e.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        n != "applicationframehost.exe" && n != "explorer.exe"
    })?;
    if std::env::current_exe().is_ok_and(|me| me == exe) {
        let (name, cmd) = own::of_window(h).map_or(("Delfin", "delfin"), |o| (o.name(), o.cmd));
        return (!cmd.is_empty()).then(|| (exe, pins::Pin::new(name.into(), Launch::Cmd(cmd.into()))));
    }
    // A Store / MSIX app can't be started from its exe: pin its
    // Start-menu entry ("shell:AppsFolder\\…") instead.
    let packaged = win::package_key_of_exe(&exe.to_string_lossy()).and_then(|key| {
        apps.apps()
            .iter()
            .find(|a| match &a.target {
                Launch::Path(p) => win::packaged_app_id(&p.to_string_lossy()).and_then(|id| win::package_key_of_aumid(&id)).is_some_and(|k| k == key),
                _ => false,
            })
            .map(pins::Pin::from_app)
    });
    let pin = packaged.unwrap_or_else(|| {
        let name = startmenu::file_description(&exe)
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| exe.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        pins::Pin::new(name, Launch::Path(exe.clone()))
    });
    Some((exe, pin))
}

pub fn pin_of(h: isize, apps: &apps::Menu) -> Option<pins::Pin> {
    program_of(h, apps).map(|p| p.1)
}

pub fn task_menu(s: &State, slot: &Slot, title: &str, apps: &apps::Menu) -> (String, Vec<(String, Cmd)>) {
    let mut items: Vec<(String, Cmd)> = Vec::new();
    match slot {
        Slot::Pin { index, windows } => {
            let Some(pin) = s.pins.get(*index) else { return (String::new(), items) };
            let open = if windows.is_empty() { tr("Open") } else { tr("New window") };
            items.push((open.to_string(), Cmd::Launch(pin.target.clone())));
            items.push((tr("Remove from the dock").to_string(), Cmd::Unpin(pin.target.clone())));
            if let Some(f) = real_file(&pin.target) {
                items.push((tr("Open file location").to_string(), Cmd::Location(f.clone())));
                if let Some((text, exe, card)) = crate::settings::ease::card_entry(&f) {
                    items.push((text.to_string(), Cmd::Card(exe, card)));
                }
                items.push((tr("Properties").to_string(), Cmd::Props(f)));
            }
            if let [h] = windows.as_slice() {
                window_items(s, *h, &mut items);
            }
            if !windows.is_empty() {
                let label = if windows.len() == 1 { tr("Close window") } else { tr("Close all windows") };
                items.push((label.to_string(), Cmd::Close(windows.clone())));
            }
            (pin.name.clone(), items)
        }
        Slot::App(windows) => {
            let Some(&h) = windows.first() else { return (String::new(), items) };
            if windows.len() > 1 {
                if let Some((exe, pin)) = program_of(h, apps) {
                    let pinned = s.pins.iter().any(|p| p.same_target(&pin.target));
                    items.push((tr("New window").to_string(), Cmd::Launch(pin.target.clone())));
                    items.push(if pinned { (tr("Remove from the dock").to_string(), Cmd::Unpin(pin.target.clone())) } else { (tr("Add to the dock").to_string(), Cmd::Pin(pin.clone())) });
                    items.push((tr("Open file location").to_string(), Cmd::Location(exe)));
                    items.push((tr("Close all windows").to_string(), Cmd::Close(windows.clone())));
                    return (pin.name, items);
                }
            }
            if let Some((exe, pin)) = program_of(h, apps) {
                if s.pins.iter().any(|p| p.same_target(&pin.target)) {
                    items.push((tr("Remove from the dock").to_string(), Cmd::Unpin(pin.target.clone())));
                } else {
                    items.push((tr("Add to the dock").to_string(), Cmd::Pin(pin)));
                }
                items.push((tr("Open file location").to_string(), Cmd::Location(exe.clone())));
                items.push((tr("Properties").to_string(), Cmd::Props(exe)));
            }
            window_items(s, h, &mut items);
            items.push((tr("Close window").to_string(), Cmd::Close(vec![h])));
            (title.to_string(), items)
        }
    }
}

/// Minimise or restore, and the other desktops while we run our own.
fn window_items(s: &State, h: isize, items: &mut Vec<(String, Cmd)>) {
    if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(h as _) } != 0 {
        items.push((tr("Restore").to_string(), Cmd::Restore(h)));
    } else {
        items.push((tr("Minimize").to_string(), Cmd::Minimize(h)));
    }
    if vdesk::active() {
        for d in (0..s.desks.count()).filter(|&d| d != s.desks.index()) {
            let name = trf("Workspace {}", &[&(d + 1)]);
            items.push((trf("Move to: {}", &[&name]), Cmd::MoveToDesk(h, d)));
        }
    }
}

fn run(s: &mut State, cmd: Cmd) {
    match cmd {
        Cmd::Launch(l) => super::launch(&l),
        Cmd::Pin(p) => {
            // The file is what counts: the file manager pins too.
            let mut all = pins::load();
            if !all.iter().any(|x| x.same_target(&p.target)) {
                all.push(p);
                pins::save(&all);
            }
            s.pins_loaded = false; // read again on the next tick
        }
        Cmd::Unpin(t) => {
            let mut all = pins::load();
            all.retain(|p| !p.same_target(&t));
            pins::save(&all);
            s.pins_loaded = false;
        }
        Cmd::Props(p) => {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg("--props").arg(p).spawn();
            }
        }
        Cmd::Location(p) => win::spawn_self(p.parent()),
        Cmd::Card(exe, card) => {
            crate::settings::ease::set_card(&exe, card);
        }
        Cmd::Close(ws) => {
            for h in ws {
                win::close(h);
            }
        }
        Cmd::Minimize(h) => win::minimize(h),
        Cmd::Restore(h) => win::activate(h),
        Cmd::MoveToDesk(h, to) => super::cosmic::group(s, h).into_iter().for_each(|h| s.desks.move_window(h, to, false)),
    }
}

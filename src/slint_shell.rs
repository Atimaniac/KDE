//! The panel written in Slint (`delfin.exe --shell-slint`).
//!
//! Stage 2 of moving the shell from egui to Slint: the bottom panel with the
//! launcher button, pinned apps, open windows, the notification area, the
//! keyboard layout and the clock. It reuses the Win32 code of the egui shell
//! (`shell::win`, `shell::tray`, `shell::pins`, …); only the drawing is new.
//!
//! Nothing here redraws on a timer: the timers only read the system, and the
//! models are touched (which is what makes Slint draw) only when something
//! actually changed.

use crate::i18n::tr;
use crate::shell::startmenu::{self, AppEntry, Category, Launch};
use crate::shell::{kbd, pins, startup, tray, win};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

slint::include_modules!();

/// Panel height in logical pixels (the .slint file lays out for this).
const PANEL_H: f32 = 44.0;
/// Launcher size in logical pixels.
const LAUNCHER_W: f32 = 720.0;
const LAUNCHER_H: f32 = 520.0;

/// The tray thread sets this; the UI thread picks it up on its next tick.
static TRAY_DIRTY: AtomicBool = AtomicBool::new(true);

fn image_from_rgba(w: usize, h: usize, px: &[u8]) -> Option<Image> {
    if w == 0 || h == 0 || px.len() < w * h * 4 {
        return None;
    }
    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&px[..w * h * 4], w as u32, h as u32);
    Some(Image::from_rgba8(buf))
}

/// What the panel shows in one slot: a pin (maybe with windows) or a window.
#[derive(Clone, PartialEq)]
enum Slot {
    Pin { index: usize, windows: Vec<isize> },
    Window(isize),
}

struct State {
    own_pid: u32,
    panel_hwnd: isize,
    pins: Vec<pins::Pin>,
    pins_modified: Option<std::time::SystemTime>,
    slots: Vec<Slot>,
    /// The last window in front that isn't the panel.
    last_fg: isize,
    covered_by_fullscreen: bool,
    /// Window icons by window: (HICON they were made from, image).
    win_icons: HashMap<isize, (isize, Option<Image>)>,
    /// Program of each window (looked up once per window).
    win_exe: HashMap<isize, String>,
    /// Counts refreshes; icons are re-checked every few.
    ticks: u32,
    pin_icons: Vec<Option<Image>>,
    /// Tray icons by (hwnd, uid): (icon generation, image).
    tray_icons: HashMap<(isize, u32), (u64, Image)>,
    /// None while Explorer's taskbar owns the notification area.
    tray_shared: Option<tray::Shared>,
    tray_checked: std::time::Instant,
    /// What the tray model holds, to click the right icon.
    tray_rows: Vec<tray::TrayIcon>,
    /// Last values pushed to the UI, so unchanged rows aren't touched.
    last_tasks: Vec<(i32, String, bool, bool, i32)>,
    last_tray: Vec<((isize, u32), u64, String)>,
}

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
const POWER: [&str; 4] = ["Lock", "Log Out", "Restart", "Shut Down"];

/// The launcher's data (UI thread only).
struct Menu {
    apps: Vec<AppEntry>,
    /// Indices into `apps` of what the list shows.
    shown: Vec<usize>,
    category: usize,
    query: String,
    recent: Vec<String>,
    /// Icons by app name (names are unique after merging).
    icons: HashMap<String, Image>,
    /// Filled by the icon thread: (app name, w, h, RGBA).
    icon_inbox: Arc<Mutex<Vec<(String, usize, usize, Vec<u8>)>>>,
    store: Option<std::sync::mpsc::Receiver<Vec<AppEntry>>>,
    descriptions: Option<std::sync::mpsc::Receiver<Vec<(PathBuf, String)>>>,
    hwnd: isize,
    shown_at: std::time::Instant,
    open: bool,
    power_armed: Option<(usize, std::time::Instant)>,
}

impl Menu {
    fn new() -> Self {
        // The scanners repaint an egui context when done; here we poll instead,
        // so a context that nothing draws is enough.
        let nobody = eframe::egui::Context::default();
        let apps = startmenu::scan();
        let paths = apps
            .iter()
            .filter_map(|a| match &a.target {
                Launch::Path(p) => Some(p.clone()),
                Launch::Cmd(_) => None,
            })
            .collect();
        let m = Menu {
            descriptions: Some(startmenu::describe(paths, nobody.clone())),
            store: Some(startmenu::scan_store_apps(nobody)),
            apps,
            shown: Vec::new(),
            category: 0,
            query: String::new(),
            recent: startmenu::load_recent(),
            icons: HashMap::new(),
            icon_inbox: Arc::new(Mutex::new(Vec::new())),
            hwnd: 0,
            shown_at: std::time::Instant::now(),
            open: false,
            power_armed: None,
        };
        m.load_icons(m.apps.clone());
        m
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
                let icon = self.icons.get(&a.name).cloned();
                AppItem {
                    name: a.name.clone().into(),
                    desc: a.desc.clone().into(),
                    has_icon: icon.is_some(),
                    icon: icon.unwrap_or_default(),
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

fn open_launcher(l: &Launcher, m: &mut Menu) {
    let window = l.window();
    let scale = window.scale_factor();
    let (_, sh) = win::screen_px();
    let panel = (PANEL_H * scale).round() as i32;
    window.set_size(slint::LogicalSize::new(LAUNCHER_W, LAUNCHER_H));
    let height = (LAUNCHER_H * scale).round() as i32;
    window.set_position(slint::PhysicalPosition::new(0, sh - panel - height));
    m.query.clear();
    l.set_query(SharedString::new());
    l.set_selected(0);
    l.set_power_armed(-1);
    m.power_armed = None;
    show_menu_list(l, m);
    let _ = l.show();
    m.open = true;
    m.shown_at = std::time::Instant::now();
    if m.hwnd == 0 {
        m.hwnd = win::find_window("Delfin Launcher (Slint)").filter(|&h| win::pid_of(h) == std::process::id()).unwrap_or(0);
        if m.hwnd != 0 {
            unsafe {
                use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW};
                let ex = GetWindowLongPtrW(m.hwnd as _, -20);
                SetWindowLongPtrW(m.hwnd as _, -20, ex | 0x0000_0080); // WS_EX_TOOLWINDOW
            }
        }
    }
    if m.hwnd != 0 {
        win::switch_to(m.hwnd);
    }
    l.invoke_focus_search();
}

fn close_launcher(l: &Launcher, m: &mut Menu) {
    if m.open {
        m.open = false;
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

fn setup_launcher(menu: Rc<RefCell<Menu>>) -> Result<Launcher, slint::PlatformError> {
    let l = Launcher::new()?;
    let strings = |v: Vec<&str>| ModelRc::new(VecModel::from(v.into_iter().map(SharedString::from).collect::<Vec<_>>()));
    l.set_categories(strings(Category::LIST.iter().map(|c| c.label()).collect()));
    l.set_places(strings(PLACES.iter().map(|&p| place_label(p)).collect()));
    l.set_power(strings(POWER.iter().map(|p| tr(p)).collect()));
    l.set_texts(LauncherText {
        search_hint: tr("Type to search").into(),
        nothing: tr("Nothing here").into(),
        run_hint: tr("Press Enter to run it as a command").into(),
    });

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
        match i {
            0 => win::run_hidden("rundll32.exe user32.dll,LockWorkStation"),
            1 => win::run_hidden("shutdown /l"),
            2 => win::run_hidden("shutdown /r /t 0"),
            _ => win::run_hidden("shutdown /s /t 0"),
        }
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
fn tick_launcher(l: &Launcher, m: &mut Menu) {
    if m.poll() && m.open {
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
        if fg != m.hwnd && fg != 0 {
            close_launcher(l, m);
        }
    }
}

pub fn run() -> Result<(), slint::PlatformError> {
    if !win::single_instance("Local\\DelfinShellSlint") {
        return Ok(());
    }
    crate::shell::shell_log("slint panel started");

    let ui = Panel::new()?;
    let tasks = Rc::new(VecModel::<TaskItem>::default());
    let tray_model = Rc::new(VecModel::<TrayItem>::default());
    ui.set_tasks(ModelRc::from(tasks.clone()));
    ui.set_tray(ModelRc::from(tray_model.clone()));

    // The tray host must exist before startup apps run, or they decide there is
    // no taskbar. Next to Explorer (test mode) its tray stays in charge.
    let tray_shared = start_tray_if_free();

    let state = Rc::new(RefCell::new(State {
        own_pid: std::process::id(),
        panel_hwnd: 0,
        pins: Vec::new(),
        pins_modified: None,
        slots: Vec::new(),
        last_fg: 0,
        covered_by_fullscreen: false,
        win_icons: HashMap::new(),
        win_exe: HashMap::new(),
        ticks: 0,
        pin_icons: Vec::new(),
        tray_icons: HashMap::new(),
        tray_shared,
        tray_checked: std::time::Instant::now(),
        tray_rows: Vec::new(),
        last_tasks: Vec::new(),
        last_tray: Vec::new(),
    }));

    // ---------------------------------------------------------------- callbacks

    let menu = Rc::new(RefCell::new(Menu::new()));
    let launcher = setup_launcher(menu.clone())?;
    {
        let weak = launcher.as_weak();
        let m = menu.clone();
        ui.on_launcher(move || {
            let Some(l) = weak.upgrade() else { return };
            let mut m = m.borrow_mut();
            if m.open {
                close_launcher(&l, &mut m);
            } else {
                open_launcher(&l, &mut m);
            }
        });
    }

    {
        let st = state.clone();
        ui.on_task_left(move |id| {
            let s = st.borrow();
            match slot_of(&s, id) {
                Some(Slot::Window(h)) => toggle_window(h, s.last_fg),
                Some(Slot::Pin { index, windows }) => match windows.as_slice() {
                    [] => launch(&s.pins[index].target),
                    // The pin's window in front: minimise it; otherwise bring the first one.
                    ws => {
                        let front = ws.iter().copied().find(|&w| w == s.last_fg);
                        match front {
                            Some(w) => {
                                // More than one: go to the next instead.
                                if ws.len() > 1 {
                                    let i = ws.iter().position(|&x| x == w).unwrap_or(0);
                                    win::activate(ws[(i + 1) % ws.len()]);
                                } else {
                                    win::minimize(w);
                                }
                            }
                            None => win::activate(ws[0]),
                        }
                    }
                },
                None => {}
            }
        });
    }
    {
        let st = state.clone();
        ui.on_task_middle(move |id| {
            let s = st.borrow();
            match slot_of(&s, id) {
                Some(Slot::Window(h)) => win::close(h),
                // Middle click on a pin: a new window, like KDE.
                Some(Slot::Pin { index, .. }) => launch(&s.pins[index].target),
                None => {}
            }
        });
    }
    ui.on_task_right(|_id| {
        // TODO (stage 3): context menu (pin / unpin / close).
    });

    {
        let st = state.clone();
        ui.on_tray_click(move |id, kind| {
            let s = st.borrow();
            let Some(ic) = s.tray_rows.get(id as usize) else { return };
            let (x, y) = cursor();
            // Programs ask where their icon is (Shell_NotifyIconGetRect) before
            // showing a menu: answer with a box around the pointer.
            tray::set_icon_rect(ic.hwnd, ic.uid, [x - 12, y - 12, x + 12, y + 12]);
            let kind = match kind {
                1 => tray::Click::Right,
                2 => tray::Click::Double,
                3 => tray::Click::Middle,
                _ => tray::Click::Left,
            };
            tray::click(ic, kind, (x, y));
        });
    }

    ui.on_kbd_left(|| {
        let list = kbd::layouts();
        if list.len() < 2 {
            return;
        }
        let cur = kbd::current().map(|l| l.hkl);
        let i = list.iter().position(|l| Some(l.hkl) == cur).map(|i| i + 1).unwrap_or(0);
        kbd::switch(list[i % list.len()].hkl);
    });

    ui.on_clock_left(|| {
        // TODO (stage 3): the month calendar.
    });

    // ---------------------------------------------------------------- placing

    // Size and place the panel along the bottom of the primary screen, then
    // make it a tool window that never takes the focus (clicks on it then
    // leave the app you were using in front, so "minimise if in front" works).
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        slint::Timer::single_shot(Duration::from_millis(0), move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            place(&ui, &mut st.borrow_mut());
        });
    }

    // Startup apps, once per sign-in (Explorer does this, and we may be the shell).
    if !win::explorer_running() && win::first_shell_start_this_session() {
        std::thread::spawn(startup::run_startup_items);
    }

    // ---------------------------------------------------------------- polling

    let fast = Timer::default();
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        let tasks = tasks.clone();
        let tray_model = tray_model.clone();
        let launcher_weak = launcher.as_weak();
        let menu = menu.clone();
        fast.start(TimerMode::Repeated, Duration::from_millis(250), move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if let Some(l) = launcher_weak.upgrade() {
                tick_launcher(&l, &mut menu.borrow_mut());
            }
            let mut s = st.borrow_mut();
            if s.panel_hwnd == 0 {
                place(&ui, &mut s);
            }
            refresh_tasks(&mut s, &tasks);
            adopt_tray(&mut s);
            if TRAY_DIRTY.swap(false, Ordering::Relaxed) {
                refresh_tray(&mut s, &tray_model);
            }
            keep_on_top(&mut s);
        });
    }

    let slow = Timer::default();
    {
        let ui_weak = ui.as_weak();
        let tick = move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let now = chrono::Local::now();
            let t: SharedString = now.format("%H:%M").to_string().into();
            let d: SharedString = now.format("%d.%m.%Y").to_string().into();
            if ui.get_clock_time() != t {
                ui.set_clock_time(t);
            }
            if ui.get_clock_date() != d {
                ui.set_clock_date(d);
            }
            let (short, name) = kbd::poll().map(|l| (l.short, l.name)).unwrap_or_default();
            if ui.get_kbd().as_str() != short {
                ui.set_kbd(short.into());
                ui.set_kbd_name(name.into());
            }
        };
        tick();
        slow.start(TimerMode::Repeated, Duration::from_millis(1000), tick);
    }

    // `--snap`: save pictures of the panel and the launcher next to the exe's
    // project folder (to check the look without looking at the screen).
    let _snap_timer = std::env::args().any(|a| a == "--snap").then(|| {
        let ui_weak = ui.as_weak();
        let l_weak = launcher.as_weak();
        let m = menu.clone();
        let t = Timer::default();
        let step = Rc::new(std::cell::Cell::new(0));
        t.start(TimerMode::Repeated, Duration::from_millis(2500), move || {
            let n = step.get();
            step.set(n + 1);
            match n {
                0 => {
                    if let Some(ui) = ui_weak.upgrade() {
                        save_snapshot(ui.window(), "snap-panel.png");
                    }
                    if let Some(l) = l_weak.upgrade() {
                        open_launcher(&l, &mut m.borrow_mut());
                    }
                }
                1 => {
                    if let Some(l) = l_weak.upgrade() {
                        save_snapshot(l.window(), "snap-launcher.png");
                        l.set_query("note".into());
                        l.invoke_query_edited("note".into());
                    }
                }
                2 => {
                    if let Some(l) = l_weak.upgrade() {
                        save_snapshot(l.window(), "snap-search.png");
                        close_launcher(&l, &mut m.borrow_mut());
                    }
                }
                _ => {}
            }
        });
        t
    });

    let r = ui.run();
    win::set_work_area(0);
    crate::shell::shell_log(&format!("slint panel ended: {r:?}"));
    r
}

// ---------------------------------------------------------------- helpers

fn save_snapshot(w: &slint::Window, name: &str) {
    let Ok(buf) = w.take_snapshot() else { return };
    let dir = std::env::current_dir().unwrap_or_default();
    if let Some(img) = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec()) {
        let _ = img.save(dir.join(name));
    }
}

fn cursor() -> (i32, i32) {
    let mut pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

fn slot_of(s: &State, id: i32) -> Option<Slot> {
    s.slots.iter().find(|slot| slot_id(slot) == id).cloned()
}

/// The model id of a slot: the window handle, or -(pin index + 1).
/// (Window handles fit in 32 bits on Windows.)
fn slot_id(slot: &Slot) -> i32 {
    match slot {
        Slot::Window(h) => *h as i32,
        Slot::Pin { index, .. } => -(*index as i32) - 1,
    }
}

fn toggle_window(h: isize, front: isize) {
    if h == front && !unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(h as _) != 0 } {
        win::minimize(h);
    } else {
        win::activate(h);
    }
}

/// Same as the egui shell's `launch`.
fn launch(l: &Launch) {
    let self_with = |arg: &str| {
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).arg(arg).spawn();
        }
    };
    match l {
        Launch::Cmd(c) if c == "delfin" => win::spawn_self(None),
        Launch::Cmd(c) if c.eq_ignore_ascii_case("devmgmt.msc") => self_with("--devmgr"),
        Launch::Cmd(c) if c.eq_ignore_ascii_case("shell:RecycleBinFolder") => self_with("--recyclebin"),
        Launch::Cmd(c) if c.starts_with("ms-settings:") => win::shell_open(c),
        Launch::Cmd(c) => {
            let _ = win::run_cmdline(c);
        }
        Launch::Path(p) if p.is_dir() => win::spawn_self(Some(p)),
        Launch::Path(p) => win::shell_open(p),
    }
}

fn place(ui: &Panel, s: &mut State) {
    let window = ui.window();
    let scale = window.scale_factor();
    let (sw, sh) = win::screen_px();
    let ph = (PANEL_H * scale).round() as i32;
    window.set_size(slint::PhysicalSize::new(sw as u32, ph as u32));
    window.set_position(slint::PhysicalPosition::new(0, sh - ph));

    let Some(h) = win::find_window("Delfin Panel (Slint)") else { return };
    if win::pid_of(h) != s.own_pid {
        return;
    }
    s.panel_hwnd = h;
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW};
        let ex = GetWindowLongPtrW(h as _, -20 /* GWL_EXSTYLE */);
        // WS_EX_TOOLWINDOW (no taskbar button) | WS_EX_NOACTIVATE (never takes the focus)
        SetWindowLongPtrW(h as _, -20, ex | 0x0000_0080 | 0x0800_0000);
    }
    win::panel_on_top(h);
    // Maximised windows stop above the panel (only when we are the shell:
    // next to Explorer's taskbar, Explorer owns the work area).
    if !win::explorer_running() {
        win::set_work_area(ph);
    }
}

/// Let a full-screen window (a game, a video) cover the panel.
fn keep_on_top(s: &mut State) {
    if s.panel_hwnd == 0 {
        return;
    }
    let fg = win::foreground();
    if fg == s.panel_hwnd || fg == 0 {
        return;
    }
    let full = win::is_fullscreen(fg);
    if full != s.covered_by_fullscreen {
        s.covered_by_fullscreen = full;
        if full {
            win::panel_below(s.panel_hwnd, fg);
        } else {
            win::panel_on_top(s.panel_hwnd);
        }
    }
}

fn refresh_tasks(s: &mut State, model: &VecModel<TaskItem>) {
    // Pins (re-read when the file changes: the file manager pins too).
    let m = pins::modified();
    if m != s.pins_modified || (s.pins.is_empty() && s.pins_modified.is_none()) {
        s.pins_modified = m;
        s.pins = pins::load();
        s.pin_icons = s.pins.iter().map(pin_icon).collect();
    }

    let fg = win::foreground();
    if fg != 0 && win::pid_of(fg) != s.own_pid {
        s.last_fg = fg;
    }

    let windows = win::task_windows(s.own_pid);
    s.ticks = s.ticks.wrapping_add(1);
    let alive: std::collections::HashSet<isize> = windows.iter().map(|w| w.hwnd).collect();
    s.win_exe.retain(|h, _| alive.contains(h));
    let mut pin_windows: Vec<Vec<isize>> = vec![Vec::new(); s.pins.len()];
    let mut loose: Vec<isize> = Vec::new();
    for w in &windows {
        let exe = s
            .win_exe
            .entry(w.hwnd)
            .or_insert_with(|| win::window_exe(w.hwnd).map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default())
            .clone();
        match s.pins.iter().position(|p| !exe.is_empty() && p.owns(&exe)) {
            Some(i) => pin_windows[i].push(w.hwnd),
            None => loose.push(w.hwnd),
        }
    }
    let mut slots: Vec<Slot> = pin_windows
        .into_iter()
        .enumerate()
        .map(|(index, windows)| Slot::Pin { index, windows })
        .collect();
    slots.extend(loose.into_iter().map(Slot::Window));

    // Window icons: new windows at once; the others every 2 s (asking a
    // window for its icon is a message round trip), re-read only when the
    // window's HICON changed.
    s.win_icons.retain(|h, _| alive.contains(h));
    let recheck = s.ticks % 8 == 0;
    for w in &windows {
        if !recheck && s.win_icons.contains_key(&w.hwnd) {
            continue;
        }
        let hicon = win::window_icon(w.hwnd);
        let fresh = s.win_icons.get(&w.hwnd).is_none_or(|(old, _)| *old != hicon);
        if fresh {
            let img = win::icon_rgba(hicon).and_then(|(iw, ih, px)| image_from_rgba(iw, ih, &px));
            s.win_icons.insert(w.hwnd, (hicon, img));
        }
    }

    let title_of = |h: isize| windows.iter().find(|w| w.hwnd == h).map(|w| w.title.clone()).unwrap_or_default();
    let rows: Vec<(i32, String, bool, bool, i32)> = slots
        .iter()
        .map(|slot| match slot {
            Slot::Pin { index, windows } => {
                let title = windows.first().map(|&h| title_of(h)).unwrap_or_else(|| s.pins[*index].name.clone());
                (slot_id(slot), title, windows.contains(&s.last_fg), !windows.is_empty(), windows.len() as i32)
            }
            Slot::Window(h) => (slot_id(slot), title_of(*h), *h == s.last_fg, true, 1),
        })
        .collect();

    let shape_changed = slots.len() != s.slots.len() || slots.iter().zip(&s.slots).any(|(a, b)| slot_id(a) != slot_id(b));
    s.slots = slots;
    if !shape_changed && rows == s.last_tasks {
        return;
    }

    let item = |i: usize, (id, title, active, running, count): &(i32, String, bool, bool, i32)| {
        let (icon, letter) = match &s.slots[i] {
            Slot::Pin { index, windows } => {
                let from_window = windows.first().and_then(|h| s.win_icons.get(h)).and_then(|(_, img)| img.clone());
                (s.pin_icons.get(*index).cloned().flatten().or(from_window), s.pins[*index].name.clone())
            }
            Slot::Window(h) => (s.win_icons.get(h).and_then(|(_, img)| img.clone()), title.clone()),
        };
        TaskItem {
            id: *id,
            title: title.clone().into(),
            has_icon: icon.is_some(),
            icon: icon.unwrap_or_default(),
            letter: letter.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
            active: *active,
            running: *running,
            count: *count,
        }
    };

    if shape_changed {
        let items: Vec<TaskItem> = rows.iter().enumerate().map(|(i, r)| item(i, r)).collect();
        model.set_vec(items);
    } else {
        for (i, r) in rows.iter().enumerate() {
            if s.last_tasks.get(i) != Some(r) {
                model.set_row_data(i, item(i, r));
            }
        }
    }
    s.last_tasks = rows;
}

fn pin_icon(p: &pins::Pin) -> Option<Image> {
    match &p.target {
        Launch::Path(path) => win::file_icon_rgba(path, false).and_then(|(w, h, px)| image_from_rgba(w, h, &px)),
        Launch::Cmd(c) => {
            // A command: the icon of the program it starts, when it's a plain exe.
            let exe = c.split_whitespace().next().unwrap_or_default().trim_matches('"');
            let path = if exe.eq_ignore_ascii_case("delfin") { std::env::current_exe().ok()? } else { in_path(exe)? };
            win::file_icon_rgba(&path, false).and_then(|(w, h, px)| image_from_rgba(w, h, &px))
        }
    }
}

fn start_tray_if_free() -> Option<tray::Shared> {
    if win::find_class("Shell_TrayWnd").is_some() {
        return None;
    }
    win::hide_minimized_windows();
    Some(tray::start_with(Box::new(|| TRAY_DIRTY.store(true, Ordering::Relaxed))))
}

/// Explorer was running when we started and has since been closed: take over
/// the notification area (programs re-add their icons on TaskbarCreated).
fn adopt_tray(s: &mut State) {
    if s.tray_shared.is_some() || s.tray_checked.elapsed() < Duration::from_secs(2) {
        return;
    }
    s.tray_checked = std::time::Instant::now();
    s.tray_shared = start_tray_if_free();
}

/// A program named without a folder ("wt.exe"), found the way the command line would.
fn in_path(exe: &str) -> Option<PathBuf> {
    let p = PathBuf::from(exe);
    if p.is_absolute() {
        return p.exists().then_some(p);
    }
    let name = if p.extension().is_some() { exe.to_string() } else { format!("{exe}.exe") };
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|v| std::env::split_paths(&v).collect::<Vec<_>>())
        .map(|d| d.join(&name))
        .find(|c| c.exists())
}

fn refresh_tray(s: &mut State, model: &VecModel<TrayItem>) {
    let Some(shared) = s.tray_shared.clone() else { return };
    let icons: Vec<tray::TrayIcon> = {
        let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
        // Balloons: shown by the notification centre in a later stage; don't let them pile up.
        st.balloons.clear();
        st.icons.iter().filter(|i| !i.hidden && i.icon.is_some()).cloned().collect()
    };

    let rows: Vec<((isize, u32), u64, String)> = icons.iter().map(|i| ((i.hwnd, i.uid), i.icon_gen, i.tip.clone())).collect();
    if rows == s.last_tray {
        return;
    }

    let keys: std::collections::HashSet<(isize, u32)> = rows.iter().map(|r| r.0).collect();
    s.tray_icons.retain(|k, _| keys.contains(k));
    let mut items = Vec::with_capacity(icons.len());
    for (n, ic) in icons.iter().enumerate() {
        let key = (ic.hwnd, ic.uid);
        let cached = s.tray_icons.get(&key).filter(|(gen, _)| *gen == ic.icon_gen).map(|(_, img)| img.clone());
        let img = match cached {
            Some(img) => img,
            None => {
                let Some((w, h, px)) = &ic.icon else { continue };
                let Some(img) = image_from_rgba(*w, *h, px) else { continue };
                s.tray_icons.insert(key, (ic.icon_gen, img.clone()));
                img
            }
        };
        items.push(TrayItem { id: n as i32, tip: ic.tip.clone().into(), icon: img });
    }

    // Same icons in the same order: update in place (no relayout).
    if model.row_count() == items.len() && s.last_tray.iter().map(|r| r.0).eq(rows.iter().map(|r| r.0)) {
        for (i, it) in items.into_iter().enumerate() {
            if s.last_tray[i] != rows[i] {
                model.set_row_data(i, it);
            }
        }
    } else {
        model.set_vec(items);
    }
    s.tray_rows = icons;
    s.last_tray = rows;
}

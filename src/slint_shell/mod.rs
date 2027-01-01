//! The desktop shell (`delfin.exe --shell`).
//!
//! One panel along the bottom of every monitor (each lists the windows on its
//! own monitor; the first one also has the pinned apps, the notification area
//! and the keyboard layout), the launcher, virtual desktops of our own while
//! Explorer isn't running, and reactions to the screen locking, sleep and
//! wake, remote desktop and monitors coming and going.
//!
//! The Win32 code is in `shell` (`shell::win`, `shell::tray`, `shell::pins`, …). Nothing redraws on a timer: the timers read the system
//! and touch the models (which is what makes Slint draw) only on a change.

mod applets;
mod cosmic;
pub(crate) use cosmic::bare;
mod extras;
mod flyouts;
mod keys;
mod launcher;
mod pickers;
mod stackbars;
mod start;
mod switcher;
mod vdesk;
mod winmenu;
mod workspaces;

use crate::config::Config;
use crate::shell::panelcfg::PanelCfg;
use crate::shell::startmenu::Launch;
use crate::shell::{desktop, explorer_catch, kbd, pins, quick, startup, sysevents, tray, win};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(crate) use cosmic::Key as CosmicKey;

// The generated components (`ui/*.slint`).
pub(crate) use crate::ui::*;

/// The dock-like panel (large icons, no titles) is on.
static SLIM: AtomicBool = AtomicBool::new(false);

/// Panel height in logical pixels (the .slint file lays out for this).
/// Not lower: Windows makes no window shorter than 39 pixels (SM_CYMINTRACK),
/// and a panel it stretched no longer sits on the screen's edge.
pub(crate) fn panel_h() -> f32 {
    if cosmic::on() {
        return cosmic::layout().bar_h();
    }
    if SLIM.load(Ordering::Relaxed) {
        52.0
    } else {
        40.0
    }
}

/// Settings were changed (see `theme::notify_shell`).
static LOOK_CHANGED: AtomicBool = AtomicBool::new(false);
/// Someone asked the shell to end (see `theme::quit_shell`).
static QUIT: AtomicBool = AtomicBool::new(false);

/// Wait on a thread of its own for a named event, and raise a flag.
fn watch_event(name: &'static str, flag: &'static AtomicBool) {
    std::thread::spawn(move || unsafe {
        use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
        let ev = CreateEventW(std::ptr::null(), 0, 0, win::wide(crate::shell::own_name(name)).as_ptr());
        while !ev.is_null() && WaitForSingleObject(ev, INFINITE) == 0 {
            flag.store(true, Ordering::Relaxed);
        }
    });
}

/// No button on the panel; with `still`, never takes the focus either.
pub(crate) fn tool_window(h: isize, still: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW};
    unsafe {
        let ex = GetWindowLongPtrW(h as _, -20 /* GWL_EXSTYLE */);
        // WS_EX_TOOLWINDOW, WS_EX_NOACTIVATE
        SetWindowLongPtrW(h as _, -20, ex | 0x0000_0080 | if still { 0x0800_0000 } else { 0 });
    }
}
const TITLE: &str = "Delfin Panel (Slint)";

/// The tray thread sets this; the UI thread picks it up on its next tick.
static TRAY_DIRTY: AtomicBool = AtomicBool::new(true);

pub(crate) fn image_from_rgba(w: usize, h: usize, px: &[u8]) -> Option<Image> {
    if w == 0 || h == 0 || px.len() < w * h * 4 {
        return None;
    }
    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&px[..w * h * 4], w as u32, h as u32);
    Some(Image::from_rgba8(buf))
}

// ---------------------------------------------------------------- monitors

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Monitor {
    pub(crate) handle: isize,
    /// Screen pixels: left, top, right, bottom.
    pub(crate) rect: [i32; 4],
    primary: bool,
}

pub(crate) fn monitors() -> Vec<Monitor> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> i32 {
        let list = &mut *(l as *mut Vec<Monitor>);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(m, &mut mi) != 0 {
            let r = mi.rcMonitor;
            list.push(Monitor { handle: m as isize, rect: [r.left, r.top, r.right, r.bottom], primary: mi.dwFlags & 1 != 0 });
        }
        1
    }
    let mut list: Vec<Monitor> = Vec::new();
    unsafe {
        EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(cb), &mut list as *mut Vec<Monitor> as LPARAM);
    }
    // The primary monitor first: its panel has the tray and the pins.
    list.sort_by_key(|m| (!m.primary, m.rect[0], m.rect[1]));
    if list.is_empty() {
        let (w, h) = win::screen_px();
        list.push(Monitor { handle: 0, rect: [0, 0, w, h], primary: true });
    }
    list
}

pub(crate) fn monitor_of(h: isize) -> isize {
    unsafe { windows_sys::Win32::Graphics::Gdi::MonitorFromWindow(h as _, 2 /* MONITOR_DEFAULTTONEAREST */) as isize }
}

/// Maximised windows on this monitor stop above its panel (and below the one
/// along the top, with COSMIC): the pixels kept free at the left, top, right and bottom.
fn set_work_area(m: &Monitor, [left, top, right, bottom]: [i32; 4]) {
    let mut r = windows_sys::Win32::Foundation::RECT { left: m.rect[0] + left, top: m.rect[1] + top, right: m.rect[2] - right, bottom: m.rect[3] - bottom };
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(
            0x002F, /* SPI_SETWORKAREA */
            0,
            &mut r as *mut _ as *mut std::ffi::c_void,
            0x02, /* SPIF_SENDCHANGE */
        );
    }
}

/// Where this monitor's work area begins and ends now.
fn work_edges(m: &Monitor) -> Option<[i32; 4]> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    if m.handle == 0 {
        return None;
    }
    unsafe {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(m.handle as _, &mut mi) != 0).then_some([mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom])
    }
}

/// A full-screen window (game, video) covering this monitor.
fn covers(h: isize, m: &Monitor) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowLongPtrW, GetWindowRect};
    if h == 0 {
        return false;
    }
    unsafe {
        let mut cls = [0u16; 64];
        let n = GetClassNameW(h as _, cls.as_mut_ptr(), cls.len() as i32);
        let cls = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
        if matches!(cls.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd") {
            return false;
        }
        let style = GetWindowLongPtrW(h as _, -16) as u32;
        if style & 0x00C0_0000 == 0x00C0_0000 {
            return false; // has a title bar: an ordinary maximised window
        }
        let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(h as _, &mut r);
        r.left <= m.rect[0] && r.top <= m.rect[1] && r.right >= m.rect[2] && r.bottom >= m.rect[3]
    }
}

/// The window a panel went below is still in its way: it is there, shown (not
/// minimised, not on another virtual desktop) and still fills the screen.
fn still_covers(h: isize, m: &Monitor) -> bool {
    use windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute;
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindow, IsWindowVisible};
    if h == 0 {
        return false;
    }
    unsafe {
        if IsWindow(h as _) == 0 || IsWindowVisible(h as _) == 0 || IsIconic(h as _) != 0 {
            return false;
        }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(h as _, 14 /* DWMWA_CLOAKED */, &mut cloaked as *mut u32 as *mut std::ffi::c_void, 4);
        if cloaked != 0 {
            return false;
        }
    }
    covers(h, m)
}

thread_local! {
    /// The panels' state, for `foreground_changed` (the thread of the panels only).
    static FOR_FOREGROUND: RefCell<std::rc::Weak<RefCell<State>>> = const { RefCell::new(std::rc::Weak::new()) };
}

/// A window was made, is gone or came to the front (Windows told the shell,
/// see `tray`): let a full-screen one cover its panel, and show the task
/// buttons as they are, now rather than at the next tick (a quarter of a
/// second is a delay one sees). Called on any thread.
fn foreground_changed() {
    // (Several messages in a row: one look.)
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ASKED.swap(true, Ordering::Relaxed) {
        return;
    }
    let asked = slint::invoke_from_event_loop(|| {
        ASKED.store(false, Ordering::Relaxed);
        let Some(state) = FOR_FOREGROUND.with(|w| w.borrow().upgrade()) else { return };
        // Busy (we are inside a tick): that tick or the next one does it.
        if let Ok(mut s) = state.try_borrow_mut() {
            keep_on_top(&mut s);
            if tasks_due(&mut s) {
                refresh_tasks(&mut s);
                tell_min_rects(&mut s);
            }
        };
    });
    if asked.is_err() {
        ASKED.store(false, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------- state

/// What a panel shows in one slot: a pin (maybe with windows) or a window.
#[derive(Clone, PartialEq)]
enum Slot {
    Pin { index: usize, windows: Vec<isize> },
    /// A program that isn't pinned: its windows (one each, except with COSMIC).
    App(Vec<isize>),
}

/// The last: how far (in thousandths, -1 not at all, 2000 nobody knows), which kind, which badge.
type Row = (i32, String, bool, bool, i32, (i32, i32, u64));

struct PanelSlot {
    ui: Panel,
    /// With COSMIC: the dock, which shows the tasks.
    dock: Option<cosmic::Dock>,
    /// With COSMIC: hiding at the edge of the screen.
    bar_hide: cosmic::Hide,
    monitor: Monitor,
    hwnd: isize,
    tasks: Rc<VecModel<TaskItem>>,
    tray: Rc<VecModel<TrayItem>>,
    slots: Vec<Slot>,
    last_rows: Vec<Row>,
    /// The full-screen window this panel went below (0: the panel is on top).
    cover: isize,
    /// Where the panel says its task buttons are: slot id -> (left edge, width), logical pixels.
    places: Rc<RefCell<HashMap<i32, (f32, f32)>>>,
    /// The buttons the places were asked for, and how many more ticks to ask
    /// again (a new button is laid out a moment after it is made).
    placed: Vec<i32>,
    ask_places: u8,
}

struct State {
    own_pid: u32,
    panels: Vec<PanelSlot>,
    pins: Vec<pins::Pin>,
    pins_modified: Option<std::time::SystemTime>,
    pins_loaded: bool,
    /// The last window in front that isn't ours.
    last_fg: isize,
    win_icons: HashMap<isize, (isize, Option<Image>)>,
    win_exe: HashMap<isize, String>,
    pin_icons: Vec<Option<Image>>,
    /// When the windows and their icons were last read, and the window in front then.
    tasks_at: Instant,
    icons_at: Instant,
    seen_fg: isize,
    tray_icons: HashMap<(isize, u32), (u64, Image)>,
    /// None while Explorer's taskbar owns the notification area.
    tray_shared: Option<tray::Shared>,
    tray_checked: Instant,
    /// Explorer's taskbar is there too.
    tray_beside: bool,
    tray_rows: Vec<tray::TrayIcon>,
    last_tray: Vec<((isize, u32), u64, String)>,
    desks: vdesk::Desks,
    /// Our desktops were in use on the last tick (Explorer wasn't running).
    desks_shown: bool,
    /// The windows in the order their buttons stand on the panels: the order
    /// they appeared in. (Windows lists them front to back, which changes
    /// with every click: buttons must not jump about.)
    task_order: Vec<isize>,
    /// The work areas we set (to give back on exit).
    work_areas_set: bool,
    /// Running as EcoQoS while something covers a screen.
    eco: bool,
    /// What was shown above a full-screen window when last looked (for the log), and when.
    over_game: Vec<String>,
    over_game_at: Instant,
    /// The default speakers (opened again now and then: the device can change).
    volume: Option<quick::Volume>,
    wifi: quick::Wifi,
    /// Seconds since the start, for what is read less often than the clock.
    seconds: u32,
    /// The wired adapter that is up, read every few seconds.
    wired: Option<String>,
    look: PanelCfg,
    /// Minimised windows hide in the notification area (a setting), and those that did.
    minimize_to_tray: bool,
    shelved: Vec<isize>,
    big_icons: BigIcons,
    /// All icons of the notification area are shown, not only the chosen ones.
    tray_open: bool,
    /// How the title bars of other programs should look.
    frames: Option<crate::shell::frames::Look>,
    deco: Option<crate::shell::deco::Look>,
    balloons: Vec<tray::Balloon>,
    /// COSMIC: the windows share the screen, and the window the next new one takes half of.
    tiler: crate::shell::tiling::Tiler,
    split_at: isize,
    /// The look changed between COSMIC and the other: new panels.
    rebuild: bool,
    /// A pop-up of the panel, the launcher or the library is open.
    popup_open: bool,
    /// The desktop (wallpaper and icons) is up: started once Explorer's isn't there.
    desktop_started: bool,
    /// COSMIC: Win+R or Win+X is held.
    mode: cosmic::Mode,
    mode_ups: u32,
    /// COSMIC: the tabs above stacked windows.
    stack_bars: Vec<stackbars::Bar>,
    /// COSMIC: how each window looked when it was last in front.
    shots: HashMap<isize, Image>,
    camera: Camera,
}

impl State {
    /// The icon of an open window: its own, or else its program's.
    pub(crate) fn icon_of(&self, h: isize) -> Option<Image> {
        let own = self.win_icons.get(&h).and_then(|i| i.1.clone());
        own.or_else(|| {
            let exe = self.win_exe.get(&h).map(std::path::Path::new).filter(|e| !is_host(e))?;
            self.big_icons.map.get(exe).cloned().flatten()
        })
    }
}

/// Takes small pictures of the window in front now and then, on a thread of
/// its own, so that there is one when it gets minimised.
struct Camera {
    ask: std::sync::mpsc::Sender<isize>,
    done: std::sync::mpsc::Receiver<(isize, crate::shell::shots::Picture)>,
    last: (isize, Option<Instant>),
}

impl Camera {
    fn new() -> Self {
        let (ask, wanted) = std::sync::mpsc::channel::<isize>();
        let (tx, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(h) = wanted.recv() {
                if let Some(p) = crate::shell::shots::of_front(h, 256) {
                    if tx.send((h, p)).is_err() {
                        return;
                    }
                }
            }
        });
        Camera { ask, done, last: (0, None) }
    }
}

/// Half a second after a window came to the front, then every three seconds.
fn take_shots(s: &mut State) {
    while let Ok((h, (w, hh, px))) = s.camera.done.try_recv() {
        if let Some(img) = image_from_rgba(w, hh, &px) {
            s.shots.insert(h, img);
        }
    }
    let fg = win::foreground();
    if fg != s.camera.last.0 {
        s.camera.last = (fg, Some(Instant::now()));
    } else if s.camera.last.1.is_some_and(|t| t.elapsed() >= Duration::from_millis(if s.shots.contains_key(&fg) { 3000 } else { 500 })) {
        // (Not through a pop-up that lies over it, and never of a game.)
        if s.task_order.contains(&fg) && !s.popup_open && !s.panels.iter().any(|p| p.cover != 0) {
            let _ = s.camera.ask.send(fg);
        }
        s.camera.last.1 = Some(Instant::now());
    }
}

/// Large icons of programs, for the dock: read on a thread of their own (a
/// 256-pixel icon takes a few milliseconds).
struct BigIcons {
    map: HashMap<PathBuf, Option<Image>>,
    ask: std::sync::mpsc::Sender<PathBuf>,
    done: std::sync::mpsc::Receiver<(PathBuf, Option<(usize, usize, Vec<u8>)>)>,
    asked: HashSet<PathBuf>,
}

impl BigIcons {
    fn new() -> Self {
        let (ask, wanted) = std::sync::mpsc::channel::<PathBuf>();
        let (tx, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            unsafe {
                windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2);
            }
            while let Ok(p) = wanted.recv() {
                let icon = win::dock_icon_rgba(&p).and_then(|(w, h, px)| {
                    // The panel shows 40 pixels (80 on a large scale).
                    let img = image::RgbaImage::from_raw(w as u32, h as u32, px)?;
                    let img = if w > 96 { image::imageops::resize(&img, 96, 96, image::imageops::FilterType::Triangle) } else { img };
                    Some((img.width() as usize, img.height() as usize, img.into_raw()))
                });
                if tx.send((p, icon)).is_err() {
                    break;
                }
            }
        });
        BigIcons { map: HashMap::new(), ask, done, asked: HashSet::new() }
    }

    /// True when some arrived.
    fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok((p, px)) = self.done.try_recv() {
            self.map.insert(p, px.and_then(|(w, h, px)| image_from_rgba(w, h, &px)));
            any = true;
        }
        any
    }

    fn get(&mut self, p: &std::path::Path) -> Option<Image> {
        if let Some(i) = self.map.get(p) {
            return i.clone();
        }
        if self.asked.insert(p.to_path_buf()) {
            let _ = self.ask.send(p.to_path_buf());
        }
        None
    }
}

/// The start menus: the launcher window and the full screen.
#[derive(Clone)]
struct Menus {
    menu: Rc<RefCell<launcher::Menu>>,
    launcher: slint::Weak<Launcher>,
    start: Rc<RefCell<start::Start>>,
    cosmic: Rc<RefCell<cosmic::Menus>>,
}

impl Menus {
    fn close(&self) {
        if let Some(l) = self.launcher.upgrade() {
            launcher::close_launcher(&l, &mut self.menu.borrow_mut());
        }
        self.start.borrow_mut().close();
        self.cosmic.borrow_mut().close();
    }
}

// ---------------------------------------------------------------- windows hidden in the tray

/// Remember them on disk, so they can be shown again if the shell is
/// restarted (a hidden window would otherwise stay invisible).
fn shelved_file() -> PathBuf {
    std::env::temp_dir().join(crate::shell::own_name("delfin-shelved.txt"))
}

fn save_shelved(list: &[isize]) {
    let text: Vec<String> = list.iter().map(|h| h.to_string()).collect();
    let _ = std::fs::write(shelved_file(), text.join("\n"));
}

fn restore_leftover_shelved() {
    if let Ok(text) = std::fs::read_to_string(shelved_file()) {
        for h in text.lines().filter_map(|l| l.trim().parse::<isize>().ok()) {
            if win::is_window(h) {
                win::unhide(h);
            }
        }
    }
    let _ = std::fs::remove_file(shelved_file());
}

/// The look from the settings: at the start and whenever they change.
fn apply_look(s: &mut State) {
    let c = Config::load();
    s.look = PanelCfg::load();
    s.minimize_to_tray = c.minimize_to_tray;
    if !s.minimize_to_tray {
        for h in std::mem::take(&mut s.shelved) {
            win::unhide(h);
        }
        save_shelved(&s.shelved);
    }
    crate::shell::keymap::reload();
    crate::shell::primary::set(s.look.middle_paste && !s.eco);
    night_light(s);
    s.frames = (c.cosmic && s.look.frames).then_some(crate::shell::frames::Look { dark: c.dark, corners: c.corners });
    s.tiler.set_always(s.look.float.clone());
    if win::COSMIC.swap(c.cosmic, Ordering::Relaxed) != c.cosmic {
        s.rebuild = !s.panels.is_empty();
    }
    // (The dock has large icons too; COSMIC's pop-ups have no effects.)
    cosmic::set_layout(cosmic::Layout { bar: s.look.bar, dock: s.look.dock });
    s.look.slim |= c.cosmic;
    SLIM.store(s.look.slim, Ordering::Relaxed);
    crate::shell::anim::configure(if c.cosmic { 0 } else { c.win_fx }, c.win_fx_speed);
    show_hint(s);
    // (Only when that was changed in Settings: each workspace may have its own.)
    if s.tiler.new_desks != (c.cosmic && s.look.tiling) {
        s.tiler.set_all(c.cosmic && s.look.tiling);
    }
    // (COSMIC's windows are rounder than the things on them by 4, unless they are square.)
    let radius = if !s.look.round { 0.0 } else if c.corners == 2 { 2.0 } else { 12.0 };
    s.deco = c.cosmic.then_some(crate::shell::deco::Look { header: s.look.headers, radius, dark: c.dark, glass: s.look.glass });
    crate::shell::hint::ROUND.store(if c.cosmic { radius.to_bits() } else { 0 }, Ordering::Relaxed);
    crate::shell::anim::FLY.store(c.cosmic && s.look.fly, Ordering::Relaxed);
    s.desks.set_dynamic(c.cosmic);
    s.desks.wrap = c.cosmic && s.look.wrap;
    if c.cosmic && s.panels.is_empty() {
        s.desks.pin_first(s.look.pinned as usize);
    }
    crate::shell::tiling::GAP.store(s.look.gap, Ordering::Relaxed);
    crate::shell::hint::THICK.store(s.look.hint, Ordering::Relaxed);
    win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
    crate::shell::slide::ON.store(s.look.desk_slide, Ordering::Relaxed);
    for p in s.panels.iter_mut() {
        cosmic::dress_bar(&p.ui);
        cosmic::dress_wings(&p.ui, &s.look.wings);
        if let Some(d) = &mut p.dock {
            d.at = [0; 4];
        }
        p.ui.set_tiling(s.tiler.is_on(s.desks.current));
        p.ui.set_slim(s.look.slim);
        p.ui.set_centre(s.look.centre);
        p.hwnd = 0; // place again: another height
        p.last_rows.clear(); // other icons
        p.slots.clear();
    }
    TRAY_DIRTY.store(true, Ordering::Relaxed);
    s.last_tray.clear();
}

// ---------------------------------------------------------------- run

pub fn run() -> Result<(), slint::PlatformError> {
    if !win::single_instance(&crate::shell::own_name("Local\\DelfinShell")) {
        crate::shell::shell_log("another shell is running: exit");
        return Ok(());
    }
    crate::shell::shell_log("started");
    // A fault in the program ends the shell without a word (and Windows
    // starts Explorer): the log says what it was and where.
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        crate::shell::shell_log(&format!("PANIC on thread {:?}: {info}", thread.name().unwrap_or("?")));
        before(info);
    }));
    crate::glass::still();
    sysevents::start();
    explorer_catch::start();
    vdesk::spawn_hotkeys();
    win::spawn_window_events();
    restore_leftover_shelved();
    std::thread::spawn(crate::viewers::ensure);
    watch_event(crate::theme::SHELL_EVENT, &LOOK_CHANGED);
    watch_event(crate::theme::QUIT_EVENT, &QUIT);

    // The tray host must exist before startup apps run, or they decide there is
    // no taskbar.
    let tray_shared = start_tray();

    crate::shell::downloads::start();
    crate::shell::devices::start();
    crate::shell::winget::watch();

    let state = Rc::new(RefCell::new(State {
        own_pid: std::process::id(),
        panels: Vec::new(),
        pins: Vec::new(),
        pins_modified: None,
        pins_loaded: false,
        last_fg: 0,
        win_icons: HashMap::new(),
        win_exe: HashMap::new(),
        pin_icons: Vec::new(),
        tasks_at: Instant::now(),
        icons_at: Instant::now(),
        seen_fg: 0,
        tray_icons: HashMap::new(),
        tray_shared,
        tray_beside: win::explorer_running(),
        tray_checked: Instant::now(),
        tray_rows: Vec::new(),
        last_tray: Vec::new(),
        desks: vdesk::Desks::new(),
        desks_shown: false,
        task_order: Vec::new(),
        work_areas_set: false,
        eco: false,
        over_game: Vec::new(),
        over_game_at: Instant::now(),
        volume: quick::Volume::open(),
        wifi: quick::Wifi::start(),
        seconds: 0,
        wired: quick::wired_name(),
        look: PanelCfg::default(),
        minimize_to_tray: false,
        shelved: Vec::new(),
        big_icons: BigIcons::new(),
        tray_open: false,
        frames: None,
        deco: None,
        balloons: Vec::new(),
        tiler: crate::shell::tiling::Tiler::new(),
        split_at: 0,
        rebuild: false,
        popup_open: false,
        desktop_started: false,
        mode: cosmic::Mode::None,
        mode_ups: 0,
        stack_bars: Vec::new(),
        shots: HashMap::new(),
        camera: Camera::new(),
    }));
    apply_look(&mut state.borrow_mut());
    FOR_FOREGROUND.with(|w| *w.borrow_mut() = Rc::downgrade(&state));
    let _ = win::FOREGROUND_CHANGED.set(foreground_changed);

    let menu = Rc::new(RefCell::new(launcher::Menu::new()));
    let launcher = launcher::setup_launcher(menu.clone())?;

    let fly = flyouts::setup(&state)?;
    let switch = switcher::setup()?;
    let menus = Menus { start: start::setup(&state, &menu)?, menu: menu.clone(), launcher: launcher.as_weak(), cosmic: cosmic::setup(&state, &menu)? };
    let extra = extras::setup(&state, &fly)?;

    build_panels(&state, &menus, &fly, &extra)?;
    let pick = pickers::setup()?;
    crate::shell::clip::start();
    keys::start(state.clone(), menus.clone(), fly.clone(), extra.clone(), switch.clone(), pick.clone());

    // Startup apps, once per sign-in (Explorer does this, and we may be the shell).
    if crate::shell::install::shell_installed() && !win::explorer_running() && win::first_shell_start_this_session() {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(2));
            crate::shell::takeover::mark_started(true);
            startup::run_startup_items();
        });
    }

    // ---------------------------------------------------------------- polling

    let fast = Timer::default();
    {
        let st = state.clone();
        let menus = menus.clone();
        let fly = fly.clone();
        let extra = extra.clone();
        let switch = switch.clone();
        let pick = pick.clone();
        fast.start(TimerMode::Repeated, Duration::from_millis(250), move || {
            if QUIT.swap(false, Ordering::Relaxed) {
                crate::shell::shell_log("asked to end");
                let _ = slint::quit_event_loop();
                return;
            }
            if LOOK_CHANGED.swap(false, Ordering::Relaxed) {
                apply_look(&mut st.borrow_mut());
                extra.borrow_mut().reload();
                crate::glass::reload();
            }
            if std::mem::take(&mut st.borrow_mut().rebuild) {
                menus.close();
                fly.borrow_mut().close_all();
                extra.borrow_mut().close_all();
                if let Err(e) = build_panels(&st, &menus, &fly, &extra) {
                    crate::shell::shell_log(&format!("new panels: {e}"));
                }
            }
            // The keyboard hook leaves the volume, media and Windows keys to Explorer while it runs.
            win::EXPLORER_PRESENT.store(win::explorer_running(), Ordering::Relaxed);
            switch.borrow_mut().tick();
            pick.borrow_mut().tick();
            let events = sysevents::take();
            if events & (sysevents::DISPLAY | sysevents::SESSION) != 0 {
                let _ = rebuild_if_monitors_changed(&st, &menus, &fly, &extra);
                for p in st.borrow_mut().panels.iter_mut() {
                    p.hwnd = 0; // place again (size, scale, work area)
                }
            }
            if events & sysevents::RESUMED != 0 {
                TRAY_DIRTY.store(true, Ordering::Relaxed);
            }
            // Nobody sees the panel while the screen is locked or the PC sleeps.
            if sysevents::locked() {
                fly.borrow_mut().close_all();
                extra.borrow_mut().close_all();
                switch.borrow_mut().close();
                workspaces::close();
                applets::close();
                return;
            }
            fly.borrow_mut().tick();
            let news = menus.launcher.upgrade().is_some_and(|l| launcher::tick_launcher(&l, &mut menus.menu.borrow_mut()));
            menus.cosmic.borrow_mut().tick(news);
            {
                let mut full = menus.start.borrow_mut();
                full.tick();
                if news {
                    full.refresh();
                }
            }
            let mut s = st.borrow_mut();
            let own = s.own_pid;
            let mut work_area = false;
            for p in s.panels.iter_mut() {

                // (After a change of monitors it may have found the old panel, on its way out.)
                if p.hwnd != 0 && !win::is_window(p.hwnd) {
                    p.hwnd = 0;
                }
                if p.hwnd == 0 {
                    place(p, own);
                    work_area = true;
                }
            }
            if work_area {
                apply_work_areas(&mut s);
            }
            s.popup_open = workspaces::is_open() || applets::is_open() || menus.cosmic.borrow().is_open() || fly.borrow().any_open() || extra.borrow().any_open();
            for p in &s.panels {
                p.ui.set_popup_open(s.popup_open);
            }
            cosmic::step(&mut s);
            if cosmic::on() {
                take_shots(&mut s);
            }
            stackbars::sync(&mut s);
            cosmic::watch_mode(&mut s);
            s.desks.go_to_wanted();
            if cosmic::on() {
                cosmic::show_numbers(&s);
            }
            run_desktop_commands(&mut s);
            if !s.desktop_started && !win::explorer_running() && crate::shell::takeover::ready() {
                s.desktop_started = true;
                start_desktop();
            }
            if tasks_due(&mut s) {
                refresh_tasks(&mut s);
                tell_min_rects(&mut s);
            }
            adopt_tray(&mut s);
            if TRAY_DIRTY.swap(false, Ordering::Relaxed) {
                refresh_tray(&mut s);
            }
            keep_on_top(&mut s);
            *crate::shell::slide::ABOVE.lock().unwrap_or_else(|p| p.into_inner()) =
                s.panels.iter().flat_map(|p| [p.hwnd, p.dock.as_ref().map_or(0, |d| d.hwnd)]).filter(|h| *h != 0).collect();
            workspaces::tick(&mut s);
            let balloons = std::mem::take(&mut s.balloons);
            let mut x = extra.borrow_mut();
            x.balloons(balloons, &s);
            x.tick(&s);
            applets::tick(&s, &mut x);
            show_loading(&s, &mut x);
        });
    }

    let slow = Timer::default();
    {
        let st = state.clone();
        let fly = fly.clone();
        let extra = extra.clone();
        let tick = move || {
            if sysevents::locked() {
                return;
            }
            let now = chrono::Local::now();
            let t: SharedString = now.format("%H:%M").to_string().into();
            let long: SharedString = cosmic::clock(&now).into();
            let d: SharedString = now.format("%d.%m.%Y").to_string().into();
            let (mut short, name) = kbd::poll().map(|l| (l.short, l.name)).unwrap_or_default();
            if cosmic::on() {
                short = short.to_lowercase();
            }
            let mut s = st.borrow_mut();
            s.seconds = s.seconds.wrapping_add(1);
            if s.seconds.is_multiple_of(10) || s.volume.is_none() {
                s.volume = quick::Volume::open();
            }
            if cosmic::on() && s.seconds % 30 == 1 {
                applets::look_for_radio();
            }
            if s.seconds.is_multiple_of(20) {
                night_light(&s);
            }
            crate::shell::anim::tidy();
            if s.seconds.is_multiple_of(3) {
                s.wired = quick::wired_name();
            }
            show_status(&s);
            fly.borrow_mut().refresh_mixer(&s);
            extra.borrow_mut().slow_tick(&s);
            for (i, p) in s.panels.iter().enumerate() {
                if p.ui.get_clock_time() != t {
                    p.ui.set_clock_time(t.clone());
                }
                if p.ui.get_clock_long() != long {
                    p.ui.set_clock_long(long.clone());
                }
                if p.ui.get_clock_date() != d {
                    p.ui.set_clock_date(d.clone());
                }
                if i == 0 && p.ui.get_kbd().as_str() != short {
                    if !p.ui.get_kbd().is_empty() {
                        extra.borrow_mut().show_layout(&s, &name);
                    }
                    p.ui.set_kbd(short.clone().into());
                    p.ui.set_kbd_name(name.clone().into());
                }
            }
        };
        tick();
        slow.start(TimerMode::Repeated, Duration::from_millis(1000), tick);
    }

    // `--snap`: save pictures of the panel, the launcher, a task's menu and
    // the calendar in the current folder (to check the look without looking
    // at the screen).
    let _snap_timer = std::env::args().any(|a| a == "--snap").then(|| {
        let st = state.clone();
        let fly = fly.clone();
        let l_weak = launcher.as_weak();
        let m = menu.clone();
        let (extra, full, pick, cosmic_menus) = (extra.clone(), menus.start.clone(), pick.clone(), menus.cosmic.clone());
        let t = Timer::default();
        let step = Rc::new(std::cell::Cell::new(0));
        t.start(TimerMode::Repeated, Duration::from_millis(2500), move || {
            let n = step.get();
            step.set(n + 1);
            match n {
                0 => {
                    let s = st.borrow();
                    for (i, p) in s.panels.iter().enumerate() {
                        if let Some(d) = &p.dock {
                            save_snapshot(d.ui.window(), &format!("snap-dock-{}.png", i + 1));
                        }
                        let name = if i == 0 { "snap-panel.png".to_string() } else { format!("snap-panel-{}.png", i + 1) };
                        save_snapshot(p.ui.window(), &name);
                    }
                    let (corner, scale) = s.panels.first().map(|p| ((p.monitor.rect[0], p.monitor.rect[3]), p.ui.window().scale_factor())).unwrap_or(((0, 0), 1.0));
                    drop(s);
                    if let Some(l) = l_weak.upgrade() {
                        launcher::open_launcher(&l, &mut m.borrow_mut(), corner, scale);
                    }
                }
                1 => {
                    if let Some(l) = l_weak.upgrade() {
                        save_snapshot(l.window(), "snap-launcher.png");
                        launcher::close_launcher(&l, &mut m.borrow_mut());
                    }
                    // The menu of the last task of the first panel (a window, if any).
                    let s = st.borrow();
                    let Some(at) = flyouts::Anchor::of(&s, 0) else { return };
                    let Some(slot) = s.panels[0].slots.last().cloned() else { return };
                    let title = s.panels[0].last_rows.last().map(|r| r.1.clone()).unwrap_or_default();
                    let (heading, items) = flyouts::task_menu(&s, &slot, &title, &m.borrow());
                    drop(s);
                    fly.borrow_mut().open_menu(at, &heading, items);
                }
                2 => {
                    fly.borrow().snapshot_menu("snap-menu.png");
                    let Some(at) = flyouts::Anchor::of(&st.borrow(), 0) else { return };
                    fly.borrow_mut().toggle_calendar(at);
                }
                3 => {
                    fly.borrow().snapshot_calendar("snap-calendar.png");
                    fly.borrow_mut().close_all();
                    let mut x = extra.borrow_mut();
                    x.announce("Delfin", "snap");
                    x.toggle_quick(&st.borrow());
                    x.show_volume(&st.borrow());
                    let extra = extra.clone();
                    Timer::single_shot(Duration::from_millis(700), move || extra.borrow().snapshot_volume());
                }
                4 => {
                    extra.borrow().snapshot();
                    extra.borrow_mut().toggle_centre(&st.borrow());
                }
                5 => {
                    extra.borrow().snapshot();
                    extra.borrow_mut().close_all();
                    let m = st.borrow().panels[0].monitor.rect;
                    full.borrow_mut().open(m);
                }
                6 => {
                    full.borrow().snapshot("snap-start.png");
                    full.borrow_mut().close();
                }
                7 => pick.borrow_mut().open_emoji(&st.borrow()),
                8 => {
                    pick.borrow().snapshot("snap-emoji.png");
                    pick.borrow_mut().close();
                    pick.borrow_mut().screens(&st.borrow());
                }
                9 => {
                    pick.borrow().snapshot("snap-screens.png");
                    pick.borrow_mut().close();
                }
                10 if cosmic::on() => {
                    let Some((m, scale)) = st.borrow().panels.first().map(|p| (p.monitor, p.ui.window().scale_factor())) else { return };
                    cosmic_menus.borrow_mut().open_launcher(&m, scale);
                }
                11 if cosmic::on() => {
                    cosmic_menus.borrow().snapshot();
                    let Some((m, scale)) = st.borrow().panels.first().map(|p| (p.monitor, p.ui.window().scale_factor())) else { return };
                    cosmic_menus.borrow_mut().open_library(&m, scale);
                }
                12 if cosmic::on() => {
                    cosmic_menus.borrow().snapshot();
                    cosmic_menus.borrow_mut().close();
                }
                // `--snap-quit`: done.
                13 if std::env::args().any(|a| a == "--snap-quit") => {
                    let _ = slint::quit_event_loop();
                }
                _ => {}
            }
        });
        t
    });

    // (Not until the last window closes: some are always shown, out of sight.)
    let r = slint::run_event_loop_until_quit();
    {
        let mut s = state.borrow_mut();
        crate::shell::zoom::stop();
        crate::shell::night::stop();
        crate::shell::frames::dress(&[], 0, None);
        crate::shell::deco::undo_glass();
        s.desks.show_all();
        for h in std::mem::take(&mut s.shelved) {
            win::unhide(h);
        }
        save_shelved(&[]);
        if s.work_areas_set {
            for p in &s.panels {
                set_work_area(&p.monitor, [0; 4]);
            }
        }
    }
    crate::shell::shell_log(&format!("ended: {r:?}"));
    r
}

// ---------------------------------------------------------------- panels

/// One panel per monitor, with its callbacks.
fn build_panels(
    state: &Rc<RefCell<State>>,
    menus: &Menus,
    fly: &Rc<RefCell<flyouts::Flyouts>>,
    extra: &Rc<RefCell<extras::Extras>>,
) -> Result<(), slint::PlatformError> {
    let mons = monitors();
    let mut built = Vec::new();
    for (i, m) in mons.into_iter().enumerate() {
        let ui = Panel::new()?;
        ui.set_panel_title(if i == 0 { TITLE.into() } else { format!("{TITLE} {}", i + 1).into() });
        let tasks = Rc::new(VecModel::<TaskItem>::default());
        let tray_model = Rc::new(VecModel::<TrayItem>::default());
        ui.set_tasks(ModelRc::from(tasks.clone()));
        ui.set_tray(ModelRc::from(tray_model.clone()));
        wire_panel(&ui, i, state, menus, fly, extra);
        let places: Rc<RefCell<HashMap<i32, (f32, f32)>>> = Rc::new(RefCell::new(HashMap::new()));
        {
            // (Only this map is touched: the panel may say it at any moment.)
            let places = places.clone();
            ui.on_task_placed(move |id, x, w| {
                places.borrow_mut().insert(id, (x, w));
            });
        }
        {
            let s = state.borrow();
            ui.set_slim(s.look.slim);
            ui.set_centre(s.look.centre);
        }
        ui.set_cosmic(cosmic::on());
        cosmic::dress_bar(&ui);
        cosmic::dress_wings(&ui, &state.borrow().look.wings);
        ui.set_tiling(state.borrow().tiler.is_on(state.borrow().desks.current));
        ui.set_workspaces_text(crate::i18n::tr("Workspaces").into());
        ui.set_apps_text(crate::i18n::tr("Applications").into());
        ui.set_clock_long(cosmic::clock(&chrono::Local::now()).into());
        crate::glass::dress(&ui);
        // The shell ends when it is asked to, not when something closes its panel.
        ui.window().on_close_requested(|| slint::CloseRequestResponse::KeepWindowShown);
        ui.show()?;
        let dock = if cosmic::on() {
            let d = cosmic::Dock::new(i, &ui, ModelRc::from(tasks.clone()))?;
            let (st, x) = (state.clone(), extra.clone());
            let m = m.rect;
            let weak = d.ui.as_weak();
            d.ui.on_hover(move |id, text, at, on| {
                // (Seen from the left or the top of the monitor.)
                let Some(d) = weak.upgrade() else { return };
                let (pos, upright) = (d.window().position(), matches!(cosmic::layout().dock.side, 1 | 2));
                let at = at + if upright { pos.y - m[1] } else { pos.x - m[0] } as f32 / d.window().scale_factor();
                if let (Ok(mut x), Ok(s)) = (x.try_borrow_mut(), st.try_borrow()) {
                    x.hover(&s, i, on.then_some((id, text.as_str())), at, true);
                }
            });
            let (st, menu) = (state.clone(), menus.menu.clone());
            d.ui.on_task_dropped(move |id, to| {
                if let (Ok(mut s), Ok(menu)) = (st.try_borrow_mut(), menu.try_borrow()) {
                    cosmic::dropped(&mut s, i, id, to.max(0) as usize, &menu);
                }
            });
            Some(d)
        } else {
            None
        };
        built.push(PanelSlot {
            bar_hide: cosmic::Hide::default(),
            dock,
            ui,
            monitor: m,
            hwnd: 0,
            tasks,
            tray: tray_model,
            slots: Vec::new(),
            last_rows: Vec::new(),
            cover: 0,
            places,
            placed: Vec::new(),
            ask_places: 0,
        });
    }
    let mut s = state.borrow_mut();
    for old in s.panels.drain(..) {
        let _ = old.ui.hide();
        if let Some(d) = old.dock {
            let _ = d.ui.hide();
        }
    }
    s.panels = built;
    s.last_tray.clear();
    TRAY_DIRTY.store(true, Ordering::Relaxed);
    Ok(())
}

/// Monitors added, removed or moved: a new set of panels.
fn rebuild_if_monitors_changed(
    state: &Rc<RefCell<State>>,
    menus: &Menus,
    fly: &Rc<RefCell<flyouts::Flyouts>>,
    extra: &Rc<RefCell<extras::Extras>>,
) -> Result<(), slint::PlatformError> {
    let now = monitors();
    let same = {
        let s = state.borrow();
        s.panels.len() == now.len() && s.panels.iter().zip(&now).all(|(p, m)| p.monitor.rect == m.rect && p.monitor.primary == m.primary)
    };
    if same {
        return Ok(());
    }
    {
        // Give the old monitors their whole screen back first.
        let s = state.borrow();
        if s.work_areas_set {
            for p in &s.panels {
                set_work_area(&p.monitor, [0; 4]);
            }
        }
    }
    fly.borrow_mut().close_all();
    extra.borrow_mut().close_all();
    build_panels(state, menus, fly, extra)
}

fn wire_panel(
    ui: &Panel,
    index: usize,
    state: &Rc<RefCell<State>>,
    menus: &Menus,
    fly: &Rc<RefCell<flyouts::Flyouts>>,
    extra: &Rc<RefCell<extras::Extras>>,
) {
    {
        let st = state.clone();
        let m = menus.clone();
        let f = fly.clone();
        let x = extra.clone();
        ui.on_launcher(move || {
            x.borrow_mut().close_all();
            toggle_launcher(&st, &m, &f, index);
        });
    }
    {
        let (st, m, f, x) = (state.clone(), menus.clone(), fly.clone(), extra.clone());
        ui.on_apps(move || {
            x.borrow_mut().close_all();
            toggle_library(&st, &m, &f, index);
        });
    }
    ui.on_workspaces(keys::overview);
    {
        let st = state.clone();
        ui.on_configure(move |name| {
            let st = st.clone();
            applets::close();
            Timer::single_shot(Duration::from_millis(10), move || cosmic::configure(&st, &name));
        });
        // (Where everything is, for dragging: the panel says so itself.)
        let shown: Rc<RefCell<Vec<(String, f32, f32)>>> = Rc::default();
        let l = shown.clone();
        ui.on_applet_placed(move |n, x, w| {
            let mut l = l.borrow_mut();
            match l.iter_mut().find(|s| s.0 == n.as_str()) {
                Some(s) => (s.1, s.2) = (x, w),
                None => l.push((n.into(), x, w)),
            }
        });
        let (l, weak, st) = (shown.clone(), ui.as_weak(), state.clone());
        let wide = move || weak.upgrade().map_or(1.0, |ui| ui.window().size().width as f32 / ui.window().scale_factor());
        let w2 = wide.clone();
        ui.on_applet_dragged(move |n, x| st.borrow().look.place_at(&n, x, &l.borrow(), wide()).2);
        ui.on_applet_dropped(move |n, x| {
            if x < 0.0 {
                return;
            }
            let mut c = PanelCfg::load();
            let (w, i, _) = c.place_at(&n, x, &shown.borrow(), w2());
            c.insert(&n, w, i);
            c.save();
            LOOK_CHANGED.store(true, Ordering::Relaxed);
        });
        let st = state.clone();
        ui.on_number_left(move |i| {
            let now = st.borrow().desks.index() as i32;
            if i == now {
                return keys::overview();
            }
            st.borrow_mut().desks.switch(i.max(0) as usize);
            win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
        });
        let st = state.clone();
        ui.on_number_wheel(move |d| {
            if vdesk::active() {
                let mut s = st.borrow_mut();
                s.desks.run(if d > 0 { vdesk::Cmd::Prev } else { vdesk::Cmd::Next }, &[]);
                win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
            }
        });
    }
    for (i, kind) in [applets::Kind::Tiling, applets::Kind::Bluetooth, applets::Kind::Battery, applets::Kind::Access, applets::Kind::Downloads, applets::Kind::Devices].into_iter().enumerate() {
        let (st, f, x) = (state.clone(), fly.clone(), extra.clone());
        let show = move || {
            f.borrow_mut().close_all();
            x.borrow_mut().close_all();
            applets::toggle(kind, index, &st, &x);
        };
        match i {
            0 => ui.on_tiling_left(show),
            1 => ui.on_bluetooth_left(show),
            2 => ui.on_battery_left(show),
            3 => ui.on_access_left(show),
            4 => ui.on_downloads_left(show),
            _ => ui.on_devices_left(show),
        }
    }
    {
        let (st, f, x) = (state.clone(), fly.clone(), extra.clone());
        ui.on_power(move || {
            if cosmic::on() {
                f.borrow_mut().close_all();
                x.borrow_mut().close_all();
                return applets::toggle(applets::Kind::Session, index, &st, &x);
            }
            x.borrow_mut().close_all();
            let Some(at) = flyouts::Anchor::of(&st.borrow(), index) else { return };
            let items = extras::POWER.iter().enumerate().map(|(i, p)| (crate::i18n::tr(p).to_string(), flyouts::Cmd::Power(i))).collect();
            f.borrow_mut().open_menu(at, &std::env::var("USERNAME").unwrap_or_default(), items);
        });
    }
    {
        let st = state.clone();
        let x = extra.clone();
        ui.on_hover(move |id, text, at, on| {
            if let (Ok(mut x), Ok(s)) = (x.try_borrow_mut(), st.try_borrow()) {
                x.hover(&s, index, on.then_some((id, text.as_str())), at, false);
            }
        });
    }
    {
        let st = state.clone();
        let (f, x) = (fly.clone(), extra.clone());
        ui.on_bell_left(move || {
            if cosmic::on() {
                f.borrow_mut().close_all();
                x.borrow_mut().close_all();
                return applets::toggle(applets::Kind::Notifications, index, &st, &x);
            }
            f.borrow_mut().close_all();
            x.borrow_mut().toggle_centre(&st.borrow());
        });
    }
    {
        let x = extra.clone();
        let st = state.clone();
        ui.on_bell_right(move || {
            let mut x = x.borrow_mut();
            x.dnd = !x.dnd;
            x.slow_tick(&st.borrow());
        });
    }
    {
        let st = state.clone();
        ui.on_tray_toggle(move || {
            let mut s = st.borrow_mut();
            s.tray_open = !s.tray_open;
            s.last_tray.clear();
            refresh_tray(&mut s);
        });
    }
    {
        let st = state.clone();
        ui.on_tray_choose(move || {
            let st = st.clone();
            // The menu waits for a choice: after this callback, with nothing borrowed.
            Timer::single_shot(Duration::from_millis(10), move || choose_tray(&st));
        });
    }
    {
        let (st, x, f, m) = (state.clone(), extra.clone(), fly.clone(), menus.clone());
        ui.on_media_do(move |what| {
            let (st, x, f, m) = (st.clone(), x.clone(), f.clone(), m.clone());
            if what == 4 {
                m.close();
                f.borrow_mut().close_all();
            }
            x.borrow_mut().media_do(&st.borrow(), what);
        });
    }
    {
        let (st, x, f) = (state.clone(), extra.clone(), fly.clone());
        ui.on_media_more(move || {
            f.borrow_mut().close_all();
            x.borrow_mut().toggle_quick(&st.borrow());
        });
    }
    {
        let st = state.clone();
        let x = extra.clone();
        ui.on_usb_left(move || {
            let (st, x) = (st.clone(), x.clone());
            Timer::single_shot(Duration::from_millis(10), move || {
                let drives = x.borrow().usb_drives.clone();
                let owner = st.borrow().panels.first().map_or(0, |p| p.hwnd);
                let entries = drives
                    .into_iter()
                    .map(|d| crate::popup::item(&crate::i18n::trf("Eject {}", &[&format!("{} ({}:)", d.label, d.letter)]), "", d))
                    .collect();
                if let Some(d) = crate::popup::show(owner, entries) {
                    x.borrow_mut().eject(d);
                }
            });
        });
    }
    {
        let st = state.clone();
        let f = fly.clone();
        let x = extra.clone();
        ui.on_task_left(move |id| {
            f.borrow_mut().close_all();
            let s = st.borrow();
            let Some(slot) = slot_of(&s, index, id) else { return };
            // COSMIC: several windows are shown, to choose one.
            if cosmic::on() && matches!(&slot, Slot::App(w) | Slot::Pin { windows: w, .. } if w.len() > 1) {
                return x.borrow_mut().toggle_list(&s, index, id);
            }
            x.borrow_mut().close_all();
            match slot {
                Slot::App(w) => toggle_window(w[0], s.last_fg),
                Slot::Pin { index: pin, windows } => match windows.as_slice() {
                    [] => launch(&s.pins[pin].target),
                    ws => match ws.iter().position(|&w| w == s.last_fg) {
                        // The pin's window in front: the next one, or minimise the only one.
                        Some(i) if ws.len() > 1 => win::activate(ws[(i + 1) % ws.len()]),
                        Some(_) => win::minimize(ws[0]),
                        None => win::activate(ws[0]),
                    },
                },
            }
        });
    }
    {
        let st = state.clone();
        let f = fly.clone();
        ui.on_task_middle(move |id| {
            f.borrow_mut().close_all();
            let s = st.borrow();
            match slot_of(&s, index, id) {
                // (COSMIC: a new window, as with a pin.)
                Some(Slot::App(w)) if cosmic::on() => {
                    if let Some(exe) = win::window_exe(w[0]) {
                        win::shell_open(&exe);
                    }
                }
                Some(Slot::App(w)) => win::close(w[0]),
                // Middle click on a pin: a new window, like KDE.
                Some(Slot::Pin { index: pin, .. }) => launch(&s.pins[pin].target),
                None => {}
            }
        });
    }
    {
        // Right click on a task or a pin: its menu.
        let st = state.clone();
        let m = menus.menu.clone();
        let f = fly.clone();
        let x = extra.clone();
        ui.on_task_right(move |id| {
            x.borrow_mut().close_all();
            let s = st.borrow();
            let Some(slot) = slot_of(&s, index, id) else { return };
            let Some(at) = flyouts::Anchor::of_tasks(&s, index) else { return };
            let title = s.panels[index].last_rows.iter().find(|r| r.0 == id).map(|r| r.1.clone()).unwrap_or_default();
            let (heading, items) = flyouts::task_menu(&s, &slot, &title, &m.borrow());
            drop(s);
            f.borrow_mut().open_menu(at, &heading, items);
        });
    }
    {
        // Right click on the panel itself.
        let st = state.clone();
        let f = fly.clone();
        let st2 = state.clone();
        ui.on_panel_right(move || {
            if cosmic::on() {
                let st = st2.clone();
                applets::close();
                return Timer::single_shot(Duration::from_millis(10), move || cosmic::configure(&st, ""));
            }
            let Some(at) = flyouts::Anchor::of(&st.borrow(), index) else { return };
            let (heading, items) = flyouts::panel_menu();
            f.borrow_mut().open_menu(at, &heading, items);
        });
    }
    {
        let st = state.clone();
        let st2 = st.clone();
        let weak = ui.as_weak();
        ui.on_tray_hover(move |id, x, w, on| {
            let (Ok(s), Some(ui)) = (st2.try_borrow(), weak.upgrade()) else { return };
            let Some(ic) = (id >= 0).then(|| s.tray_rows.get(id as usize)).flatten() else { return };
            // (Programs put their menu where their icon is.)
            let r = on_panel(&ui, x, w);
            tray::set_icon_rect(ic.hwnd, ic.uid, r);
            tray::click(ic, if on { tray::Click::Hover } else { tray::Click::Leave }, ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2));
        });
        let (st2, weak) = (state.clone(), ui.as_weak());
        ui.on_tray_place(move |id, x, w| {
            // (Said while the icons are being laid out: looked up right after.)
            let (st, weak) = (st2.clone(), weak.clone());
            Timer::single_shot(Duration::from_millis(1), move || {
                let (Ok(s), Some(ui)) = (st.try_borrow(), weak.upgrade()) else { return };
                if let Some(ic) = (id >= 0).then(|| s.tray_rows.get(id as usize)).flatten() {
                    tray::set_icon_rect(ic.hwnd, ic.uid, on_panel(&ui, x, w));
                }
            });
        });
        ui.on_tray_click(move |id, kind| {
            let s = st.borrow();
            if id < 0 {
                // A window that hid there.
                let h = s.shelved.get((-id - 1) as usize).copied();
                drop(s);
                if let Some(h) = h {
                    unshelve(&mut st.borrow_mut(), h);
                }
                return;
            }
            let Some(ic) = s.tray_rows.get(id as usize) else { return };
            let (x, y) = cursor();
            let kind = match kind {
                1 => tray::Click::Right,
                2 => tray::Click::Double,
                3 => tray::Click::Middle,
                _ => tray::Click::Left,
            };
            tray::click(ic, kind, (x, y));
        });
    }
    {
        let st = state.clone();
        let (f, x) = (fly.clone(), extra.clone());
        ui.on_net_left(move || {
            if cosmic::on() {
                f.borrow_mut().close_all();
                x.borrow_mut().close_all();
                return applets::toggle(applets::Kind::Network, index, &st, &x);
            }
            f.borrow_mut().close_all();
            x.borrow_mut().toggle_quick(&st.borrow());
        });
    }
    ui.on_volume_right(|| launch(&Launch::Cmd("ms-settings:sound".into())));
    {
        let st = state.clone();
        let f = fly.clone();
        let x = extra.clone();
        ui.on_volume_left(move || {
            if cosmic::on() {
                f.borrow_mut().close_all();
                x.borrow_mut().close_all();
                return applets::toggle(applets::Kind::Sound, index, &st, &x);
            }
            x.borrow_mut().close_all();
            let s = st.borrow();
            let Some(at) = flyouts::Anchor::of(&s, index) else { return };
            f.borrow_mut().toggle_mixer(at, &s);
        });
    }
    {
        let st = state.clone();
        let f = fly.clone();
        ui.on_volume_middle(move || {
            let s = st.borrow();
            if let Some(v) = &s.volume {
                v.set_muted(!v.muted());
            }
            show_status(&s);
            f.borrow_mut().refresh_mixer(&s);
        });
    }
    {
        let st = state.clone();
        let f = fly.clone();
        ui.on_volume_wheel(move |d| {
            let s = st.borrow();
            if let Some(v) = &s.volume {
                // Steps of 2 %, on a grid, like Windows.
                let level = ((v.level() / 0.02).round() + d.signum() as f32) * 0.02;
                v.set_level(level);
                if v.muted() && d > 0 {
                    v.set_muted(false);
                }
            }
            show_status(&s);
            f.borrow_mut().refresh_mixer(&s);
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
    {
        let st = state.clone();
        let f = fly.clone();
        let x = extra.clone();
        ui.on_clock_left(move || {
            if cosmic::on() {
                f.borrow_mut().close_all();
                x.borrow_mut().close_all();
                return applets::toggle(applets::Kind::Calendar, index, &st, &x);
            }
            x.borrow_mut().close_all();
            let Some(at) = flyouts::Anchor::of(&st.borrow(), index) else { return };
            f.borrow_mut().toggle_calendar(at);
        });
    }
}

/// COSMIC: the app library, below the panel `index`.
fn toggle_library(state: &Rc<RefCell<State>>, menus: &Menus, fly: &Rc<RefCell<flyouts::Flyouts>>, index: usize) {
    applets::close();
    fly.borrow_mut().close_all();
    let Some((m, scale)) = state.borrow().panels.get(index).map(|p| (p.monitor, p.ui.window().scale_factor())) else { return };
    menus.cosmic.borrow_mut().open_library(&m, scale);
}

/// Open the launcher above the panel `index`, or close it (the launcher
/// button, the Windows key, Alt+F1).
fn toggle_launcher(
    state: &Rc<RefCell<State>>,
    menus: &Menus,
    fly: &Rc<RefCell<flyouts::Flyouts>>,
    index: usize,
) {
    applets::close();
    fly.borrow_mut().close_all();
    if cosmic::on() {
        let Some((m, scale)) = state.borrow().panels.get(index).map(|p| (p.monitor, p.ui.window().scale_factor())) else { return };
        // (Closes the library as well: the Windows key does.)
        let mut c = menus.cosmic.borrow_mut();
        return if c.is_open() { c.close() } else { c.open_launcher(&m, scale) };
    }
    let (corner, scale, full, monitor) = {
        let s = state.borrow();
        let Some(p) = s.panels.get(index) else { return };
        ((p.monitor.rect[0], p.monitor.rect[3]), p.ui.window().scale_factor(), s.look.full_menu, p.monitor.rect)
    };
    let mut start = menus.start.borrow_mut();
    if start.is_open() {
        return start.close();
    }
    let Some(l) = menus.launcher.upgrade() else { return };
    let l = &l;
    let mut m = menus.menu.borrow_mut();
    if m.open {
        launcher::close_launcher(l, &mut m);
    } else if full {
        drop(m);
        start.open(monitor);
    } else {
        launcher::open_launcher(l, &mut m, corner, scale);
    }
}

/// Size and place a panel along the bottom of its monitor, then make it a tool
/// window that never takes the focus (clicks then leave the app you were
/// using in front, so "minimise if in front" works).
fn place(p: &mut PanelSlot, own_pid: u32) {
    let window = p.ui.window();
    let m = p.monitor;
    // Move first: the window takes the scale of the monitor it is on.
    let scale = window.scale_factor();
    let ph = (panel_h() * scale).round() as i32;
    let top = if cosmic::on() && cosmic::layout().bar.side != 0 { m.rect[1] } else { m.rect[3] - ph };
    window.set_position(slint::PhysicalPosition::new(m.rect[0], top));
    window.set_size(slint::PhysicalSize::new((m.rect[2] - m.rect[0]) as u32, ph as u32));

    let title = p.ui.get_panel_title();
    let Some(h) = win::find_window(title.as_str()) else { return };
    if win::pid_of(h) != own_pid {
        return;
    }
    // The scale may have changed with the move; place again next tick.
    if (window.scale_factor() - scale).abs() > 0.01 {
        return;
    }
    p.hwnd = h;
    tool_window(h, true);
    if cosmic::on() {
        p.bar_hide = cosmic::Hide::default();
        cosmic::bare(h, [m.rect[0], top, m.rect[2] - m.rect[0], ph]);
    }
    win::panel_on_top(h);
    p.cover = 0;
}

/// Maximised windows stop above the panels (only when we are the shell:
/// next to Explorer's taskbar, Explorer owns the work area).
fn apply_work_areas(s: &mut State) {
    *crate::shell::tiling::SCALES.lock().unwrap_or_else(|p| p.into_inner()) = s.panels.iter().map(|p| (p.monitor.handle, p.ui.window().scale_factor())).collect();
    if win::explorer_running() {
        return;
    }
    for p in &s.panels {
        let px = |v: f32| (v * p.ui.window().scale_factor()).round() as i32;
        let free = if cosmic::on() { cosmic::layout().insets().map(px) } else { [0, 0, 0, px(panel_h())] };
        let r = p.monitor.rect;
        // Setting it tells every program (and us: sysevents raises DISPLAY,
        // which places the panels again), so only when it is not set yet.
        if work_edges(&p.monitor) != Some([r[0] + free[0], r[1] + free[1], r[2] - free[2], r[3] - free[3]]) {
            set_work_area(&p.monitor, free);
        }
    }
    s.work_areas_set = true;
}

/// Let a full-screen window (a game, a video) cover the panel of its monitor.
///
/// The panel stays below that window for as long as it fills the screen, also
/// while a window on another monitor (or one of ours) is in front: a panel
/// that came back on top of a game would make Windows draw the game through
/// the compositor again, a frame later. A window in front on the panel's own
/// monitor decides anew.
fn keep_on_top(s: &mut State) {
    crate::shell::hint::nudge();
    let fg = win::foreground();
    let other = fg != 0 && win::pid_of(fg) != s.own_pid;
    let fg_monitor = if other { monitor_of(fg) } else { 0 };
    for p in s.panels.iter_mut().filter(|p| p.hwnd != 0) {
        let here = other && (p.monitor.handle == 0 || p.monitor.handle == fg_monitor);
        let cover = if here {
            if covers(fg, &p.monitor) {
                fg
            } else {
                0
            }
        } else if still_covers(p.cover, &p.monitor) {
            p.cover
        } else {
            0
        };
        if cover != p.cover {
            p.cover = cover;
            for h in [p.hwnd, p.dock.as_ref().map_or(0, |d| d.hwnd)].into_iter().filter(|h| *h != 0) {
                if cover != 0 {
                    win::panel_below(h, cover);
                } else {
                    win::panel_on_top(h);
                }
            }
        }
    }
    // While a game or video fills a screen, Delfin shows nothing: let it run
    // on the efficient cores, out of the game's way.
    // (The setting is read only then: it changes rarely.)
    let mut eco = s.panels.iter().any(|p| p.cover != 0);
    if eco && !s.eco {
        eco = crate::config::Config::load().eco_games;
    }
    if eco != s.eco {
        s.eco = eco;
        // (A game moves the mouse a thousand times a second.)
        crate::shell::primary::set(s.look.middle_paste && !eco);
        win::eco(eco);
        crate::shell::shell_log(if eco { "full screen: Delfin on efficient cores" } else { "full screen ended: Delfin as usual" });
    }
    // Anything shown above a full-screen window (an overlay, a pop-up) makes
    // Windows draw the game through the compositor, a frame later. Which
    // frames really went that way only a trace tells (PresentMon); this names
    // the windows that may be the cause, in the log, when they change.
    if s.over_game_at.elapsed() >= Duration::from_secs(1) {
        s.over_game_at = Instant::now();
        let mut over: Vec<String> = Vec::new();
        for p in s.panels.iter().filter(|p| p.cover != 0) {
            for name in windows_above(p.cover, &p.monitor) {
                if !over.contains(&name) {
                    over.push(name);
                }
            }
        }
        if over != s.over_game {
            if !over.is_empty() {
                crate::shell::shell_log(&format!("full screen: shown above it (the compositor may draw it now): {}", over.join(", ")));
            } else if s.panels.iter().any(|p| p.cover != 0) {
                crate::shell::shell_log("full screen: nothing above it any more");
            }
            s.over_game = over;
        }
    }
}

/// The windows shown above a full-screen one on its monitor, by program
/// (or by window class where the program can't be read).
fn windows_above(cover: isize, m: &Monitor) -> Vec<String> {
    use windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindow, GetWindowRect, IsIconic, IsWindowVisible};
    let mut names: Vec<String> = Vec::new();
    unsafe {
        let mut next = GetWindow(cover as _, 3 /* GW_HWNDPREV */);
        // (The order can change while we walk it: not forever.)
        let mut left = 500;
        while !next.is_null() && left > 0 {
            left -= 1;
            let h = next;
            next = GetWindow(h, 3);
            if IsWindowVisible(h) == 0 || IsIconic(h) != 0 {
                continue;
            }
            let mut cloaked = 0u32;
            DwmGetWindowAttribute(h, 14 /* DWMWA_CLOAKED */, &mut cloaked as *mut u32 as *mut std::ffi::c_void, 4);
            if cloaked != 0 {
                continue;
            }
            let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(h, &mut r);
            if r.left.max(m.rect[0]) >= r.right.min(m.rect[2]) || r.top.max(m.rect[1]) >= r.bottom.min(m.rect[3]) {
                continue; // not on this monitor (or empty)
            }
            let name = win::window_exe(h as isize).and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned())).unwrap_or_else(|| {
                let mut cls = [0u16; 64];
                let n = GetClassNameW(h, cls.as_mut_ptr(), cls.len() as i32);
                String::from_utf16_lossy(&cls[..n.max(0) as usize])
            });
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

fn run_desktop_commands(s: &mut State) {
    let active = vdesk::active();
    let cmds = vdesk::take_commands();
    if active {
        let front = cosmic::group(s, s.last_fg);
        for c in cmds {
            win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
            s.desks.run(c, &front);
        }
    } else if s.desks_shown {
        // Explorer came back: it has desktops of its own.
        s.desks.show_all();
    }
    s.desks_shown = active;
}

/// The desktop under all windows: the wallpaper and the icons of the Desktop
/// folders. It is the shell's own Win32 window (`shell::desktop`) on a thread of its own; what the user picks there comes
/// back as actions, carried out on another thread (none of them needs the UI).
fn start_desktop() {
    let (tx, rx) = std::sync::mpsc::channel::<desktop::DeskAction>();
    desktop::start(tx, Config::load().dark);
    std::thread::Builder::new()
        .name("delfin-desktop-actions".into())
        .spawn(move || {
            unsafe {
                windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2);
            }
            while let Ok(action) = rx.recv() {
                use desktop::DeskAction as A;
                match action {
                    A::Open(p, true) => win::spawn_self(Some(&p)),
                    A::Open(p, false) => {
                        if crate::viewers::browse_archives() && crate::archive::is_archive(&p) {
                            win::spawn_self(Some(&p));
                        } else if !crate::viewers::open(&p) {
                            win::shell_open(&p);
                        }
                    }
                    A::ShowInDelfin(p) => {
                        if let Some(parent) = p.parent() {
                            win::spawn_self(Some(parent));
                        }
                    }
                    A::Terminal(p) => {
                        let _ = crate::platform::open_terminal(&p);
                    }
                    A::Trash(p) => {
                        let _ = trash::delete(&p);
                        desktop::refresh();
                    }
                    // The pins file is what counts: the panel reads it again when it changes.
                    A::Pin(name, p) => pins::pin_path(&name, &p),
                    A::Unpin(p) => pins::unpin_path(&p),
                    A::Props(p) => {
                        if let Ok(exe) = std::env::current_exe() {
                            let _ = std::process::Command::new(exe).arg("--props").arg(p).spawn();
                        }
                    }
                    A::Uri(u) => launch(&Launch::Cmd(u.to_string())),
                }
            }
        })
        .ok();
}

/// Network and volume on the first panel (set only when something changed).
/// COSMIC's line around the window in front, unless it is switched off.
fn show_hint(s: &State) {
    let colour = Config::load().accent_colour();
    crate::shell::hint::set(cosmic::on(), if s.look.active_hint { colour } else { crate::shell::hint::NONE });
}

fn show_status(s: &State) {
    let Some(ui) = s.panels.first().map(|p| &p.ui) else { return };
    let (volume, muted) = match &s.volume {
        Some(v) => ((v.level() * 100.0).round() as i32, v.muted()),
        #[cfg(debug_assertions)]
        None if applets::sample() => (64, false),
        None => (-1, false),
    };
    let wifi = {
        let w = s.wifi.state.lock().unwrap_or_else(|p| p.into_inner());
        w.networks.iter().find(|n| n.connected).map(|n| (n.ssid.clone(), n.signal as i32))
    };
    // A cable wins over Wi-Fi, as in Windows.
    let (kind, signal, name) = match (&s.wired, wifi) {
        (Some(name), _) => (1, 100, name.clone()),
        (None, Some((ssid, signal))) => (2, signal, ssid),
        (None, None) => (0, 0, String::new()),
    };
    if !ui.get_status() {
        ui.set_status(true);
    }
    if cosmic::on() {
        let tiled = s.tiler.is_on(s.desks.current);
        if ui.get_tiling() != tiled {
            ui.set_tiling(tiled);
        }
        // (Without a battery: the button for the power mode and the brightness.)
        let sign = quick::battery().map_or("Profile".into(), |(p, charging)| applets::battery_sign(p, charging));
        if ui.get_battery_sign() != sign.as_str() {
            ui.set_battery_sign(sign.into());
        }
        let radio = applets::radio().map_or(0, |on| 1 + on as i32);
        if ui.get_radio() != radio {
            ui.set_radio(radio);
        }
    }
    if ui.get_volume() != volume {
        ui.set_volume(volume);
    }
    if ui.get_muted() != muted {
        ui.set_muted(muted);
    }
    if ui.get_net_kind() != kind {
        ui.set_net_kind(kind);
    }
    if ui.get_net_signal() != signal {
        ui.set_net_signal(signal);
    }
    if ui.get_net_name().as_str() != name {
        ui.set_net_name(name.into());
    }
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

fn slot_of(s: &State, panel: usize, id: i32) -> Option<Slot> {
    s.panels.get(panel)?.slots.iter().find(|slot| slot_id(slot) == id).cloned()
}

/// The model id of a slot: the window handle, or -(pin index + 1).
/// (Window handles fit in 32 bits on Windows.)
/// Tell Windows (through `win::MIN_RECTS`) where the button of every window
/// is, so that minimising and restoring are drawn into and out of it.
fn tell_min_rects(s: &mut State) {
    let mut rects: Vec<(isize, [i32; 4])> = Vec::new();
    for p in s.panels.iter_mut().filter(|p| p.hwnd != 0) {
        // COSMIC: to where the minimised windows are, at the end of the dock.
        if let Some(d) = &p.dock {
            let all = p.slots.iter().flat_map(|x| match x {
                Slot::App(w) | Slot::Pin { windows: w, .. } => w.iter().copied(),
            });
            rects.extend(all.map(|h| (h, d.mini_rect(h))));
            continue;
        }
        // Other buttons than last time: they move, and new ones are only laid
        // out when the panel is next drawn. Ask where they are on the next ticks.
        let ids: Vec<i32> = p.slots.iter().map(slot_id).collect();
        if ids != p.placed {
            p.placed = ids;
            p.ask_places = 3;
        } else if p.ask_places > 0 {
            p.ask_places -= 1;
            p.ui.set_pulse(p.ui.get_pulse().wrapping_add(1));
        }
        let scale = p.ui.window().scale_factor();
        let m = p.monitor.rect;
        let (left, top, bottom) = (m[0], m[3] - (panel_h() * scale).round() as i32, m[3]);
        let mut places = p.places.borrow_mut();
        // (Buttons that are gone.)
        places.retain(|id, _| p.slots.iter().any(|slot| slot_id(slot) == *id));
        for slot in &p.slots {
            let Some(&(x, w)) = places.get(&slot_id(slot)) else { continue };
            let rect = [left + (x * scale).round() as i32, top, left + ((x + w) * scale).round() as i32, bottom];
            match slot {
                Slot::App(windows) | Slot::Pin { windows, .. } => rects.extend(windows.iter().map(|h| (*h, rect))),
            }
        }
    }
    let mut shared = win::MIN_RECTS.lock().unwrap_or_else(|p| p.into_inner());
    if *shared != rects {
        *shared = rects;
    }
}

fn slot_id(slot: &Slot) -> i32 {
    match slot {
        Slot::App(w) => w.first().map_or(0, |h| *h as i32),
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

pub(crate) fn launch(l: &Launch) {
    let self_with = |arg: &str| {
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).arg(arg).spawn();
        }
    };
    match l {
        Launch::Cmd(c) if c == "delfin" => win::spawn_self(None),
        Launch::Cmd(c) if c == "delfin --calc" => self_with("--calc"),
        Launch::Cmd(c) if c == "delfin --edit" => self_with("--edit"),
        Launch::Cmd(c) if c.eq_ignore_ascii_case("devmgmt.msc") => self_with("--devmgr"),
        Launch::Cmd(c) if c.eq_ignore_ascii_case("shell:RecycleBinFolder") => self_with("--recyclebin"),
        Launch::Cmd(c) if c.starts_with("ms-settings:") || c.starts_with("https://") => win::shell_open(c),
        Launch::Cmd(c) if c.eq_ignore_ascii_case("wt.exe") => {
            let _ = win::run_cmdline(terminal());
        }
        Launch::Cmd(c) => {
            let _ = win::run_cmdline(c);
        }
        Launch::Path(p) if p.is_dir() => win::spawn_self(Some(p)),
        Launch::Path(p) => win::shell_open(p),
    }
}

// ---------------------------------------------------------------- tasks

/// Is there anything to read? As the shell we are told when windows change;
/// next to Explorer (or should a message get lost) it is a look now and then.
fn tasks_due(s: &mut State) -> bool {
    let fg = win::foreground();
    // (Next to Explorer the line around the active window hears of most changes: see `hint`.)
    let due = s.tray_beside && (!cosmic::on() || s.tasks_at.elapsed() >= Duration::from_secs(1))
        | win::WINDOWS_DIRTY.swap(false, Ordering::Relaxed)
        | (fg != s.seen_fg)
        | !s.pins_loaded
        | (s.big_icons.asked.len() > s.big_icons.map.len())
        | s.panels.iter().any(|p| p.slots.is_empty())
        | (s.tasks_at.elapsed() >= Duration::from_secs(2));
    if due {
        s.seen_fg = fg;
        s.tasks_at = Instant::now();
    }
    due
}

/// Title bars in COSMIC's colours: of the windows, and the dialogs in front.
fn dress_frames(s: &State, mut windows: Vec<isize>) {
    let fg = win::foreground();
    if fg != 0 && win::pid_of(fg) != s.own_pid && !windows.contains(&fg) {
        windows.push(fg);
    }
    crate::shell::frames::dress(&windows, fg, s.frames);
    crate::shell::deco::set(&windows, s.deco);
}

fn refresh_tasks(s: &mut State) {
    // Pins (re-read when the file changes: the file manager pins too).
    let m = pins::modified();
    if m != s.pins_modified || !s.pins_loaded {
        s.pins_modified = m;
        s.pins_loaded = true;
        s.pins = pins::load();
        s.pin_icons = s.pins.iter().map(pin_icon).collect();
        for p in s.panels.iter_mut() {
            p.slots.clear(); // forces a full update
        }
    }

    let fg = win::foreground();
    if fg != 0 && win::pid_of(fg) != s.own_pid {
        // (A dialog of a program in front: the window it belongs to is the
        // one with the button.)
        s.last_fg = win::root_owner(fg);
    }

    let mut windows = win::task_windows(s.own_pid);
    windows.retain(|w| !s.desks.is_hidden(w.hwnd));
    shelve_minimized(s, &mut windows);
    // COSMIC's dock has the windows of every workspace.
    let elsewhere = if cosmic::on() { win::windows_elsewhere() } else { Vec::new() };
    // Buttons keep their places: new windows go to the end.
    crate::shell::taskbar::forget(win::is_window);
    if !s.tray_beside {
        windows.iter().filter(|w| !s.task_order.contains(&w.hwnd)).for_each(|w| crate::shell::taskbar::button_made(w.hwnd));
    }
    s.task_order.retain(|h| windows.iter().chain(&elsewhere).any(|w| w.hwnd == *h));
    for w in windows.iter().chain(&elsewhere) {
        if !s.task_order.contains(&w.hwnd) {
            s.task_order.push(w.hwnd);
        }
    }
    dress_frames(s, windows.iter().chain(&elsewhere).map(|w| w.hwnd).collect());
    cosmic::tile(s, &windows);
    if vdesk::active() {
        let visible: Vec<isize> = windows.iter().map(|w| w.hwnd).collect();
        s.desks.track(&visible);
    }
    windows.extend(elsewhere);
    windows.sort_by_key(|w| s.task_order.iter().position(|h| *h == w.hwnd));
    let mut alive: HashSet<isize> = windows.iter().map(|w| w.hwnd).collect();
    alive.extend(&s.shelved);
    if s.big_icons.poll() {
        for p in s.panels.iter_mut() {
            p.last_rows.clear();
        }
    }
    s.win_exe.retain(|h, _| alive.contains(h));

    // Window icons: new windows at once; the others when Windows says they
    // changed. Asking a window for its icon is a message to its program and
    // back: it wakes a program that sleeps in the background, and waits for
    // one that is busy. (All of them were asked every 2 s.) Beside Explorer
    // nobody tells us: every 10 s there.
    s.win_icons.retain(|h, _| alive.contains(h));
    s.shots.retain(|h, _| win::is_window(*h)); // (also those on other desktops)
    let redrawn = std::mem::take(&mut *win::REDRAWN.lock().unwrap_or_else(|p| p.into_inner()));
    let recheck = s.tray_beside && s.icons_at.elapsed() >= Duration::from_secs(10);
    if recheck {
        s.icons_at = Instant::now();
    }
    for w in &windows {
        if !recheck && !redrawn.contains(&w.hwnd) && s.win_icons.contains_key(&w.hwnd) {
            continue;
        }
        let hicon = win::window_icon(w.hwnd);
        if s.win_icons.get(&w.hwnd).is_none_or(|(old, _)| *old != hicon) {
            let img = win::icon_rgba(hicon).and_then(|(iw, ih, px)| image_from_rgba(iw, ih, &px));
            s.win_icons.insert(w.hwnd, (hicon, img));
        }
    }

    // Which panel each window goes to; pinned apps' windows on the first
    // monitor group under their pin there.
    let panel_of = |h: isize, panels: &[PanelSlot]| -> usize {
        let m = monitor_of(h);
        panels.iter().position(|p| p.monitor.handle == m).unwrap_or(0)
    };
    let mut per_panel: Vec<Vec<Slot>> = vec![Vec::new(); s.panels.len().max(1)];
    let mut pin_windows: Vec<Vec<isize>> = vec![Vec::new(); s.pins.len()];
    for w in &windows {
        let target = panel_of(w.hwnd, &s.panels);
        let exe = s
            .win_exe
            .entry(w.hwnd)
            .or_insert_with(|| win::window_exe(w.hwnd).map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default())
            .clone();
        let pin = (target == 0).then(|| s.pins.iter().position(|p| !exe.is_empty() && p.owns(&exe, &w.title))).flatten();
        match pin {
            Some(i) => pin_windows[i].push(w.hwnd),
            None => {
                // COSMIC: one icon for a program, however many windows it has.
                let same = |x: &&mut Slot| matches!(x, Slot::App(l) if s.win_exe.get(&l[0]) == Some(&exe));
                let group = cosmic::on() && !exe.is_empty() && !is_host(std::path::Path::new(&exe));
                match per_panel[target].iter_mut().filter(|_| group).find(same) {
                    Some(Slot::App(l)) => l.push(w.hwnd),
                    _ => per_panel[target].push(Slot::App(vec![w.hwnd])),
                }
            }
        }
    }
    let mut first: Vec<Slot> = pin_windows.into_iter().enumerate().map(|(index, windows)| Slot::Pin { index, windows }).collect();
    first.append(&mut per_panel[0]);
    per_panel[0] = first;

    // COSMIC: the minimised ones at the end of the dock too, and where the pins end.
    for (pi, p) in s.panels.iter_mut().enumerate() {
        let Some(d) = &mut p.dock else { continue };
        let minis = windows.iter().filter(|w| w.minimized && !s.tiler.is_behind(w.hwnd) && monitor_of(w.hwnd) == p.monitor.handle).map(|w| (w.hwnd, w.title.clone())).collect();
        d.show_minis(minis, |h| {
            let large = s.win_exe.get(&h).filter(|e| !is_host(std::path::Path::new(e))).and_then(|e| s.big_icons.map.get(std::path::Path::new(e)).cloned().flatten());
            large.or_else(|| s.win_icons.get(&h).and_then(|i| i.1.clone()))
        }, |h| s.shots.get(&h).cloned());
        d.ui.set_pins(per_panel.get(pi).map_or(0, |l| l.iter().filter(|x| matches!(x, Slot::Pin { .. })).count() as i32));
    }

    let slim = s.look.slim;
    let title_of = |h: isize| windows.iter().find(|w| w.hwnd == h).map(|w| w.title.clone()).unwrap_or_default();
    let last_fg = s.last_fg;
    for (pi, slots) in per_panel.into_iter().enumerate() {
        let Some(panel) = s.panels.get(pi) else { continue };
        let rows: Vec<Row> = slots
            .iter()
            .map(|slot| match slot {
                Slot::Pin { index, windows } => {
                    let title = windows.first().map(|&h| title_of(h)).unwrap_or_else(|| s.pins[*index].name.clone());
                    (slot_id(slot), title, windows.contains(&last_fg), !windows.is_empty(), windows.len() as i32, said_by(s, windows))
                }
                Slot::App(w) => (slot_id(slot), title_of(w[0]), w.contains(&last_fg), true, w.len() as i32, said_by(s, w)),
            })
            .collect();
        let shape_changed = slots.len() != panel.slots.len() || slots.iter().zip(&panel.slots).any(|(a, b)| slot_id(a) != slot_id(b));
        if !shape_changed && rows == panel.last_rows {
            s.panels[pi].slots = slots;
            continue;
        }
        // On the dock: the program's large icon (a host of other programs has none of its own).
        let big: Vec<Option<Image>> = slots
            .iter()
            .map(|slot| {
                if !slim {
                    return None;
                }
                let path = match slot {
                    Slot::Pin { index, .. } => pin_path(&s.pins[*index]),
                    Slot::App(w) => s.win_exe.get(&w[0]).filter(|e| !e.is_empty()).map(PathBuf::from).filter(|e| !is_host(e)),
                };
                path.and_then(|p| s.big_icons.get(&p))
            })
            .collect();
        let Some(panel) = s.panels.get(pi) else { continue };
        let item = |i: usize, (id, title, active, running, count, said): &Row| {
            let (icon, letter) = match &slots[i] {
                Slot::Pin { index, windows } => {
                    let from_window = windows.first().and_then(|h| s.win_icons.get(h)).and_then(|(_, img)| img.clone());
                    (s.pin_icons.get(*index).cloned().flatten().or(from_window), s.pins[*index].name.clone())
                }
                Slot::App(w) => (s.win_icons.get(&w[0]).and_then(|(_, img)| img.clone()), title.clone()),
            };
            let icon = big[i].clone().or(icon);
            let windows = match &slots[i] {
                Slot::Pin { windows, .. } => windows,
                Slot::App(w) => w,
            };
            let badge = (said.2 != 0).then(|| crate::shell::taskbar::of(windows).badge).flatten().and_then(|(w, h, px)| image_from_rgba(w, h, &px));
            TaskItem {
                id: *id,
                title: title.clone().into(),
                has_icon: icon.is_some(),
                icon: icon.unwrap_or_default(),
                letter: letter.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
                active: *active,
                running: *running,
                count: *count,
                progress: if said.0 < 0 { -1.0 } else { said.0 as f32 / 1000.0 },
                progress_kind: said.1,
                has_badge: badge.is_some(),
                badge: badge.unwrap_or_default(),
            }
        };
        if shape_changed {
            let items: Vec<TaskItem> = rows.iter().enumerate().map(|(i, r)| item(i, r)).collect();
            panel.tasks.set_vec(items);
        } else {
            for (i, r) in rows.iter().enumerate() {
                if panel.last_rows.get(i) != Some(r) {
                    panel.tasks.set_row_data(i, item(i, r));
                }
            }
        }
        let p = &mut s.panels[pi];
        p.slots = slots;
        p.last_rows = rows;
    }
}

/// What the windows of an icon told the taskbar. A browser that says nothing
/// (Explorer isn't there to ask it): what is known of its downloads.
fn said_by(s: &State, windows: &[isize]) -> (i32, i32, u64) {
    use crate::shell::{downloads, taskbar};
    let said = taskbar::of(windows);
    let (part, kind) = match said.kind {
        taskbar::Kind::None => {
            let exe = windows.first().and_then(|h| s.win_exe.get(h)).and_then(|e| std::path::Path::new(e).file_name()?.to_str());
            let own: Vec<downloads::Download> = exe.map_or_else(Vec::new, |e| downloads::list().into_iter().filter(|d| d.state != downloads::State::Done && d.browser.eq_ignore_ascii_case(e)).collect());
            let paused = own.iter().all(|d| d.state == downloads::State::Waiting);
            (if own.is_empty() { -1 } else { downloads::overall(&own).map_or(2000, |p| (p * 1000.0) as i32) }, 2 * paused as i32)
        }
        taskbar::Kind::Endless => (2000, 0),
        k => ((said.part * 1000.0) as i32, match k {
            taskbar::Kind::Error => 1,
            taskbar::Kind::Paused => 2,
            _ => 0,
        }),
    };
    (part, kind, if said.badge.is_some() { said.badge_gen } else { 0 })
}

/// Downloads and devices on the panel, and what there is to say about them.
fn night_light(s: &State) {
    use chrono::Timelike;
    let now = chrono::Local::now();
    let [from, to] = s.look.night_hours.map(|h| h as u16 * 60);
    let on = s.look.night == 1 || s.look.night == 2 && crate::shell::night::is_night((now.hour() * 60 + now.minute()) as u16, from, to);
    crate::shell::night::set(if on { s.look.night_warm } else { 0 });
}

fn show_loading(s: &State, x: &mut extras::Extras) {
    use crate::shell::{devices, downloads};
    if let Some(names) = crate::shell::winget::news() {
        x.announce(&crate::i18n::trf("{} programs can be updated", &[&names.len()]), &names.iter().take(4).cloned().collect::<Vec<_>>().join(", "));
    }
    for d in downloads::news() {
        x.announce_file(crate::i18n::tr("Download finished"), &d.name, &d.target);
    }
    for (title, text) in devices::news() {
        x.announce(&title, &text);
    }
    let l = downloads::list();
    let running: Vec<downloads::Download> = l.iter().filter(|d| d.state != downloads::State::Done).cloned().collect();
    let part = if running.is_empty() { -1.0 } else { downloads::overall(&running).unwrap_or(2.0) };
    if !running.is_empty() {
        win::WINDOWS_DIRTY.store(true, Ordering::Relaxed); // the dock shows it as well
    }
    let d = devices::now();
    x.usb_drives = d.usb.iter().map(|u| u.drive.clone()).collect();
    let text = match running.len() {
        0 => crate::i18n::tr("Downloads").to_string(),
        1 => format!("{}{}", running[0].name, running[0].part().map(|p| format!(" \u{2013} {:.0}%", p * 100.0)).unwrap_or_default()),
        n => crate::i18n::trf("{} downloads", &[&n]),
    };
    if let Some(p) = s.panels.first() {
        // (For programs that ask where the taskbar is.)
        let (at, size) = (p.ui.window().position(), p.ui.window().size());
        let edge = if at.y <= p.monitor.rect[1] { 1 } else { 3 };
        *tray::PLACE.lock().unwrap_or_else(|p| p.into_inner()) = ([at.x, at.y, at.x + size.width as i32, at.y + size.height as i32], edge);
    }
    let names: Vec<String> = d.usb.iter().map(|u| u.name()).chain(d.phones.iter().map(|p| p.name.clone())).collect();
    for p in &s.panels {
        // (Set only when it changed: every set draws.)
        if (p.ui.get_loading() - part).abs() > 0.004 {
            p.ui.set_loading(part);
        }
        if p.ui.get_downloads() == l.is_empty() {
            p.ui.set_downloads(!l.is_empty());
        }
        if p.ui.get_devices() == names.is_empty() {
            p.ui.set_devices(!names.is_empty());
        }
        if p.ui.get_downloads_text() != text.as_str() {
            p.ui.set_downloads_text(text.as_str().into());
        }
        let n = names.join("\n");
        if p.ui.get_devices_text() != n.as_str() {
            p.ui.set_devices_text(n.into());
        }
        if p.ui.get_usb() == d.usb.is_empty() {
            p.ui.set_usb(!d.usb.is_empty());
        }
    }
}

/// What a program is called: what its file says, or the title of its window.
fn app_name(s: &State, windows: &[isize]) -> String {
    let Some(&h) = windows.first() else { return String::new() };
    s.win_exe
        .get(&h)
        .filter(|e| !e.is_empty() && !is_host(std::path::Path::new(e)))
        .and_then(|e| crate::shell::startmenu::file_description(std::path::Path::new(e)))
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| win::window_title(h))
}

/// Programs that only run others: their own icon says nothing.
fn is_host(exe: &std::path::Path) -> bool {
    const HOSTS: [&str; 8] = ["applicationframehost.exe", "javaw.exe", "java.exe", "python.exe", "pythonw.exe", "mmc.exe", "rundll32.exe", "wscript.exe"];
    exe.file_name().is_some_and(|n| HOSTS.iter().any(|h| n.eq_ignore_ascii_case(h)))
}

/// "Minimize to tray": hide minimised windows; they show as icons there.
fn shelve_minimized(s: &mut State, windows: &mut Vec<win::TaskWindow>) {
    let before = s.shelved.len();
    s.shelved.retain(|&h| win::is_window(h));
    let mut changed = s.shelved.len() != before;
    if s.minimize_to_tray {
        for w in windows.iter().filter(|w| w.minimized) {
            if !s.shelved.contains(&w.hwnd) {
                win::hide(w.hwnd);
                s.shelved.push(w.hwnd);
                changed = true;
            }
        }
        windows.retain(|w| !s.shelved.contains(&w.hwnd));
    }
    if changed {
        save_shelved(&s.shelved);
        s.last_tray.clear();
        TRAY_DIRTY.store(true, Ordering::Relaxed);
    }
}

fn unshelve(s: &mut State, h: isize) {
    win::unhide(h);
    s.shelved.retain(|&x| x != h);
    save_shelved(&s.shelved);
    s.last_tray.clear();
    TRAY_DIRTY.store(true, Ordering::Relaxed);
    win::switch_to(h);
}

/// The file whose icon a pin has.
fn pin_path(p: &pins::Pin) -> Option<PathBuf> {
    match &p.target {
        Launch::Path(path) => Some(path.clone()),
        Launch::Cmd(c) => {
            let exe = c.split_whitespace().next().unwrap_or_default().trim_matches('"');
            let exe = if exe.eq_ignore_ascii_case("wt.exe") { terminal() } else { exe };
            if exe.eq_ignore_ascii_case("delfin") {
                std::env::current_exe().ok()
            } else {
                in_path(exe)
            }
        }
    }
}

/// The terminal to start: Windows Terminal when it is installed (it isn't on
/// a plain Windows 10), else PowerShell.
fn terminal() -> &'static str {
    if in_path("wt.exe").is_some() {
        "wt.exe"
    } else {
        "powershell.exe"
    }
}

fn pin_icon(p: &pins::Pin) -> Option<Image> {
    win::file_icon_rgba(&pin_path(p)?, false).and_then(|(w, h, px)| image_from_rgba(w, h, &px))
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

// ---------------------------------------------------------------- tray

/// Our notification area; beside Explorer's too (see `tray`).
fn start_tray() -> Option<tray::Shared> {
    if !win::explorer_running() {
        win::hide_minimized_windows();
    }
    Some(tray::start(Box::new(|| TRAY_DIRTY.store(true, Ordering::Relaxed))))
}

/// Explorer was closed, or came back.
fn adopt_tray(s: &mut State) {
    if s.tray_checked.elapsed() < Duration::from_secs(2) {
        return;
    }
    s.tray_checked = Instant::now();
    let beside = win::explorer_running();
    if s.tray_beside && !beside {
        win::hide_minimized_windows();
        tray::take_over();
    }
    s.tray_beside = beside;
}

/// A piece of the panel, in pixels of the screen.
fn on_panel(ui: &Panel, x: f32, w: f32) -> [i32; 4] {
    let (k, at) = (ui.window().scale_factor(), ui.window().position());
    let px = |v: f32| (v * k).round() as i32;
    [at.x + px(x), at.y, at.x + px(x + w), at.y + ui.window().size().height as i32]
}

/// The program an icon of the notification area belongs to: its file name.
fn tray_program(hwnd: isize) -> String {
    win::window_exe(hwnd).and_then(|p| Some(p.file_name()?.to_string_lossy().to_lowercase())).unwrap_or_default()
}

/// Right click on the arrow: which icons are always shown.
fn choose_tray(state: &Rc<RefCell<State>>) {
    let (owner, entries) = {
        let s = state.borrow();
        let mut programs: Vec<(String, String)> = Vec::new();
        if let Some(shared) = &s.tray_shared {
            for i in shared.lock().unwrap_or_else(|p| p.into_inner()).icons.iter().filter(|i| !i.hidden) {
                let p = tray_program(i.hwnd);
                if !p.is_empty() && !programs.iter().any(|x| x.0 == p) {
                    let tip = i.tip.lines().next().unwrap_or_default().trim().to_string();
                    programs.push((p.clone(), if tip.is_empty() { p } else { tip }));
                }
            }
        }
        let entries = programs
            .into_iter()
            .map(|(p, name)| {
                let on = s.look.tray_shown.contains(&p);
                crate::popup::check(&crate::i18n::trf("Always show: {}", &[&name]), "", on, p)
            })
            .collect();
        (s.panels.first().map_or(0, |p| p.hwnd), entries)
    };
    let Some(p) = crate::popup::show(owner, entries) else { return };
    let mut c = PanelCfg::load();
    if !c.tray_shown.remove(&p) {
        c.tray_shown.insert(p);
    }
    c.save();
    let mut s = state.borrow_mut();
    s.look = c;
    s.last_tray.clear();
    refresh_tray(&mut s);
}

/// The notification area lives on the first panel.
fn refresh_tray(s: &mut State) {
    let Some(model) = s.panels.first().map(|p| p.tray.clone()) else { return };
    let all: Vec<tray::TrayIcon> = match &s.tray_shared {
        Some(shared) => {
            let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
            s.balloons.append(&mut st.balloons);
            // Programs that died without taking their icon away.
            st.icons.retain(|i| win::is_window(i.hwnd));
            st.icons.iter().filter(|i| !i.hidden && i.icon.is_some()).cloned().collect()
        }
        None => Vec::new(),
    };
    // Only the chosen ones, until the arrow is clicked (with none chosen: all).
    let chosen = !s.look.tray_shown.is_empty();
    let hides = |i: &tray::TrayIcon| chosen && !s.look.tray_shown.contains(&tray_program(i.hwnd));
    let more = all.iter().any(hides);
    let icons: Vec<tray::TrayIcon> = if s.tray_open { all } else { all.into_iter().filter(|i| !hides(i)).collect() };
    if let Some(p) = s.panels.first() {
        p.ui.set_tray_more(more);
        p.ui.set_tray_open(s.tray_open && more);
    }

    let mut rows: Vec<((isize, u32), u64, String)> = icons.iter().map(|i| ((i.hwnd, i.uid), i.icon_gen, i.tip.clone())).collect();
    rows.extend(s.shelved.iter().map(|&h| ((h, u32::MAX), 0, win::window_title(h))));
    if rows == s.last_tray && model.row_count() == rows.len() {
        return;
    }

    let keys: HashSet<(isize, u32)> = rows.iter().map(|r| r.0).collect();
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
        items.push(TrayItem { id: n as i32, tip: ic.tip.clone().into(), own_tip: ic.own_tip && ic.version >= 4, icon: img });
    }
    for (n, h) in s.shelved.iter().enumerate() {
        let icon = s.win_icons.get(h).and_then(|(_, img)| img.clone()).unwrap_or_default();
        items.push(TrayItem { own_tip: false, id: -(n as i32) - 1, tip: win::window_title(*h).into(), icon });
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

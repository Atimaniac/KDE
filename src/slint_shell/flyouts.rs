//! Small windows that open above the panel: the menu of a task, a pin or the
//! panel itself, and the month calendar above the clock.
//!
//! Like the launcher they take the focus when they open and close when
//! another window comes to the front.

use super::{launcher, vdesk, Calendar, DayCell, MenuEntry, PanelMenu, Slot, State, PANEL_H};
use crate::i18n::{tr, trf};
use crate::shell::startmenu::{self, Launch};
use crate::shell::{pins, win};
use chrono::Datelike;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const MENU_W: f32 = 260.0;
const CAL_W: f32 = 300.0;
const CAL_H: f32 = 388.0;

/// What a menu entry does.
pub enum Cmd {
    Launch(Launch),
    Pin(pins::Pin),
    Unpin(Launch),
    /// Delfin's Properties window for a file.
    Props(PathBuf),
    /// The folder that holds a file, in Delfin.
    Location(PathBuf),
    Close(Vec<isize>),
    Minimize(isize),
    Restore(isize),
    /// Put a window on another virtual desktop.
    MoveToDesk(isize, usize),
    /// Start Delfin itself with this argument (`--settings`, `--taskmgr`).
    SelfArg(&'static str),
}

/// One window above the panel.
struct Fly {
    title: &'static str,
    hwnd: isize,
    open: bool,
    shown_at: Instant,
}

impl Fly {
    fn new(title: &'static str) -> Self {
        Fly { title, hwnd: 0, open: false, shown_at: Instant::now() }
    }

    /// After `show()`: find the window, keep it off the taskbar, bring it to the front.
    fn shown(&mut self) {
        self.open = true;
        self.shown_at = Instant::now();
        if self.hwnd == 0 {
            self.hwnd = win::find_window(self.title).filter(|&h| win::pid_of(h) == std::process::id()).unwrap_or(0);
            if self.hwnd != 0 {
                unsafe {
                    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW};
                    let ex = GetWindowLongPtrW(self.hwnd as _, -20 /* GWL_EXSTYLE */);
                    SetWindowLongPtrW(self.hwnd as _, -20, ex | 0x0000_0080); // WS_EX_TOOLWINDOW
                }
            }
        }
        if self.hwnd != 0 {
            win::switch_to(self.hwnd);
        }
    }

    /// Another window came to the front.
    fn lost_focus(&self) -> bool {
        if !self.open || self.hwnd == 0 || self.shown_at.elapsed() < Duration::from_millis(400) {
            return false;
        }
        let fg = win::foreground();
        fg != 0 && fg != self.hwnd
    }
}

pub struct Flyouts {
    menu: PanelMenu,
    menu_fly: Fly,
    cmds: Vec<Cmd>,
    cal: Calendar,
    cal_fly: Fly,
    /// The month the calendar shows: (year, month).
    month: (i32, u32),
}

/// Where a flyout goes: the monitor of the panel it belongs to.
#[derive(Clone, Copy)]
pub struct Anchor {
    /// Screen pixels: left, top, right, bottom.
    pub monitor: [i32; 4],
    pub scale: f32,
    /// The pointer (screen pixels).
    pub x: i32,
}

impl Anchor {
    pub fn of(s: &State, panel: usize) -> Option<Anchor> {
        let p = s.panels.get(panel)?;
        Some(Anchor { monitor: p.monitor.rect, scale: p.ui.window().scale_factor(), x: super::cursor().0 })
    }

    /// The top-left corner of a window of this size (logical pixels) that
    /// sits on the panel, centred on `x` and kept on the monitor.
    fn place(&self, w: f32, h: f32, x_centre: Option<i32>) -> slint::PhysicalPosition {
        let (pw, ph) = ((w * self.scale).round() as i32, (h * self.scale).round() as i32);
        let panel = (PANEL_H * self.scale).round() as i32;
        let [left, _, right, bottom] = self.monitor;
        let x = match x_centre {
            Some(c) => (c - pw / 2).clamp(left, (right - pw).max(left)),
            None => (right - pw).max(left), // the right corner (under it is the clock)
        };
        slint::PhysicalPosition::new(x, bottom - panel - ph)
    }
}

pub fn setup(state: &Rc<RefCell<State>>) -> Result<Rc<RefCell<Flyouts>>, slint::PlatformError> {
    let menu = PanelMenu::new()?;
    let cal = Calendar::new()?;
    let today = chrono::Local::now().date_naive();
    let weekdays: Vec<SharedString> = (0..7).map(|d| crate::i18n::weekday_short(d).into()).collect();
    cal.set_weekdays(ModelRc::new(VecModel::from(weekdays)));
    cal.set_today_text(tr("Today").into());
    cal.set_prev_text(tr("Previous month").into());
    cal.set_next_text(tr("Next month").into());
    cal.set_settings_text(tr("Date and time settings").into());

    let fly = Rc::new(RefCell::new(Flyouts {
        menu,
        menu_fly: Fly::new("Delfin Menu (Slint)"),
        cmds: Vec::new(),
        cal,
        cal_fly: Fly::new("Delfin Calendar (Slint)"),
        month: (today.year(), today.month()),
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
        let weak = Rc::downgrade(&fly);
        f.menu.on_close_requested(move || {
            if let Some(fly) = weak.upgrade() {
                fly.borrow_mut().close_menu();
            }
        });
        let weak = Rc::downgrade(&fly);
        f.cal.on_step(move |by| {
            let Some(fly) = weak.upgrade() else { return };
            let mut f = fly.borrow_mut();
            let today = chrono::Local::now().date_naive();
            f.month = match by {
                0 => (today.year(), today.month()),
                by => {
                    let months = f.month.0 * 12 + f.month.1 as i32 - 1 + by.signum();
                    (months.div_euclid(12), months.rem_euclid(12) as u32 + 1)
                }
            };
            f.fill_calendar();
        });
        let weak = Rc::downgrade(&fly);
        f.cal.on_settings(move || {
            if let Some(fly) = weak.upgrade() {
                fly.borrow_mut().close_calendar();
            }
            win::shell_open("ms-settings:dateandtime");
        });
        let weak = Rc::downgrade(&fly);
        f.cal.on_close_requested(move || {
            if let Some(fly) = weak.upgrade() {
                fly.borrow_mut().close_calendar();
            }
        });
    }
    Ok(fly)
}

impl Flyouts {
    pub fn close_menu(&mut self) {
        if self.menu_fly.open {
            self.menu_fly.open = false;
            let _ = self.menu.hide();
        }
    }

    pub fn close_calendar(&mut self) {
        if self.cal_fly.open {
            self.cal_fly.open = false;
            let _ = self.cal.hide();
        }
    }

    pub fn close_all(&mut self) {
        self.close_menu();
        self.close_calendar();
    }

    /// `--snap`: pictures of the open flyouts.
    pub fn snapshot_menu(&self, name: &str) {
        super::save_snapshot(self.menu.window(), name);
    }

    pub fn snapshot_calendar(&self, name: &str) {
        super::save_snapshot(self.cal.window(), name);
    }

    /// Close what lost the focus (every tick of the fast timer).
    pub fn tick(&mut self) {
        if self.menu_fly.lost_focus() {
            self.close_menu();
        }
        if self.cal_fly.lost_focus() {
            self.close_calendar();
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
        self.menu_fly.shown();
        self.menu.invoke_focus_keys();
    }

    /// The clock was clicked: open the calendar on this month, or close it.
    pub fn toggle_calendar(&mut self, at: Anchor) {
        if self.cal_fly.open {
            self.close_calendar();
            return;
        }
        self.close_all();
        let today = chrono::Local::now().date_naive();
        self.month = (today.year(), today.month());
        self.fill_calendar();
        let window = self.cal.window();
        window.set_size(slint::LogicalSize::new(CAL_W, CAL_H));
        window.set_position(at.place(CAL_W, CAL_H, None));
        let _ = self.cal.show();
        self.cal_fly.shown();
        self.cal.invoke_focus_keys();
    }

    fn fill_calendar(&self) {
        let today = chrono::Local::now().date_naive();
        let (year, month) = self.month;
        let Some(first) = chrono::NaiveDate::from_ymd_opt(year, month, 1) else { return };
        // Weeks start on Monday.
        let start = first - chrono::Duration::days(first.weekday().num_days_from_monday() as i64);
        let days: Vec<DayCell> = (0..42)
            .map(|i| {
                let d = start + chrono::Duration::days(i);
                DayCell { day: d.day() as i32, other: d.month() != month, today: d == today }
            })
            .collect();
        self.cal.set_days(ModelRc::new(VecModel::from(days)));
        self.cal.set_month_title(format!("{} {year}", crate::i18n::month_name(month)).into());
        let weekday = crate::i18n::weekday_name(today.weekday().num_days_from_monday());
        let mut letters = weekday.chars();
        let weekday: String = letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or_default();
        self.cal.set_weekday(weekday.into());
        self.cal.set_date(format!("{} {} {}", today.day(), crate::i18n::month_in_date(today.month()), today.year()).into());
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
pub fn task_menu(s: &State, slot: &Slot, title: &str, apps: &launcher::Menu) -> (String, Vec<(String, Cmd)>) {
    let mut items: Vec<(String, Cmd)> = Vec::new();
    match slot {
        Slot::Pin { index, windows } => {
            let Some(pin) = s.pins.get(*index) else { return (String::new(), items) };
            let open = if windows.is_empty() { tr("Open") } else { tr("New window") };
            items.push((open.to_string(), Cmd::Launch(pin.target.clone())));
            items.push((tr("Unpin from taskbar").to_string(), Cmd::Unpin(pin.target.clone())));
            if let Some(f) = real_file(&pin.target) {
                items.push((tr("Open file location").to_string(), Cmd::Location(f.clone())));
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
        Slot::Window(h) => {
            let h = *h;
            // Store apps run inside ApplicationFrameHost: nothing to pin there.
            let exe = win::window_exe(h).filter(|e| {
                let n = e.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                n != "applicationframehost.exe" && n != "explorer.exe"
            });
            if let Some(exe) = exe {
                // A Store / MSIX app can't be started from its exe: pin its
                // Start-menu entry ("shell:AppsFolder\…") instead.
                let packaged = win::package_key_of_exe(&exe.to_string_lossy()).and_then(|key| {
                    apps.apps()
                        .iter()
                        .find(|a| match &a.target {
                            Launch::Path(p) => {
                                win::packaged_app_id(&p.to_string_lossy()).and_then(|id| win::package_key_of_aumid(&id)).is_some_and(|k| k == key)
                            }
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
                if s.pins.iter().any(|p| p.same_target(&pin.target)) {
                    items.push((tr("Unpin from taskbar").to_string(), Cmd::Unpin(pin.target.clone())));
                } else {
                    items.push((tr("Pin to taskbar").to_string(), Cmd::Pin(pin)));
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
        for d in (0..vdesk::COUNT).filter(|&d| d != s.desks.current) {
            let name = trf("Desktop {}", &[&(d + 1)]);
            items.push((trf("Move to: {}", &[&name]), Cmd::MoveToDesk(h, d)));
        }
    }
}

/// Right click on the panel where there is no button.
pub fn panel_menu() -> (String, Vec<(String, Cmd)>) {
    let items = vec![
        (tr("Task Manager").to_string(), Cmd::SelfArg("--taskmgr")),
        (tr("Settings").to_string(), Cmd::SelfArg("--settings")),
        (tr("Date and time settings").to_string(), Cmd::Launch(Launch::Cmd("ms-settings:dateandtime".into()))),
    ];
    ("Delfin".to_string(), items)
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
        Cmd::Close(ws) => {
            for h in ws {
                win::close(h);
            }
        }
        Cmd::Minimize(h) => win::minimize(h),
        Cmd::Restore(h) => win::activate(h),
        Cmd::MoveToDesk(h, to) => s.desks.move_window(h, to, false),
        Cmd::SelfArg(arg) => {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg(arg).spawn();
            }
        }
    }
}

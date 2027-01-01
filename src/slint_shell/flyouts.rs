//! Small windows that open above the panel: the menu of a task, a pin or the
//! panel itself, and the month calendar above the clock.
//!
//! Like the launcher they take the focus when they open and close when
//! another window comes to the front.

use super::{launcher, vdesk, Calendar, DayCell, MenuEntry, MixRow, Mixer, PanelMenu, Slot, State};
use crate::shell::{audio, quick};
use slint::Model;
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
const MIX_W: f32 = 340.0;
/// The mixer lists at most this many programs.
const MIX_APPS: usize = 8;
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
    /// A command line run without a console window.
    Hidden(String),
    /// Lock, log out, restart, shut down (see `extras::power`).
    Power(usize),
}

/// One window above the panel.
pub struct Fly {
    title: &'static str,
    pub hwnd: isize,
    pub open: bool,
    pub shown_at: Instant,
    /// It was the window in front since it opened.
    had_focus: bool,
}

impl Fly {
    pub fn new(title: &'static str) -> Self {
        Fly { title, hwnd: 0, open: false, shown_at: Instant::now(), had_focus: false }
    }

    /// After `show()`: find the window, keep it off the taskbar, bring it to the front.
    pub fn shown(&mut self) {
        self.open = true;
        self.shown_at = Instant::now();
        // (Every time: its styles don't survive being hidden.)
        self.hwnd = win::find_window(self.title).filter(|&h| win::pid_of(h) == std::process::id()).unwrap_or(0);
        if self.hwnd != 0 {
            super::tool_window(self.hwnd, false);
            crate::shell::anim::prepare_open(self.hwnd as _);
            win::switch_to(self.hwnd);
        }
        crate::glass::window_moved();
        self.had_focus = self.hwnd != 0 && win::foreground() == self.hwnd;
    }

    /// Before `hide()`: the closing effect.
    pub fn closing(&mut self) {
        self.open = false;
        crate::shell::anim::play_close(self.title);
    }

    /// Another window came to the front. A window Windows never let to the
    /// front stays (and asks again): it must not vanish as soon as it opens.
    pub fn lost_focus(&mut self) -> bool {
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
    cal: Calendar,
    cal_fly: Fly,
    /// The month the calendar shows: (year, month).
    month: (i32, u32),
    mix: Mixer,
    mix_fly: Fly,
    mix_rows: Rc<VecModel<MixRow>>,
    /// What the mixer's rows stand for.
    mix_apps: Vec<audio::Session>,
    mix_devices: Vec<audio::Device>,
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
    /// COSMIC: it belongs to the dock, not to the panel.
    pub dock: bool,
}

impl Anchor {
    pub fn of(s: &State, panel: usize) -> Option<Anchor> {
        let p = s.panels.get(panel)?;
        Some(Anchor { monitor: p.monitor.rect, scale: p.ui.window().scale_factor(), x: super::cursor().0, y: super::cursor().1, panel, dock: false })
    }

    /// The same, for what belongs to the tasks (in the dock with COSMIC).
    pub fn of_tasks(s: &State, panel: usize) -> Option<Anchor> {
        Self::of(s, panel).map(|a| Anchor { dock: true, ..a })
    }

    /// The top-left corner of a window of this size (logical pixels) that
    /// sits on the panel, centred on `x` and kept on the monitor.
    pub fn place(&self, w: f32, h: f32, x_centre: Option<i32>) -> slint::PhysicalPosition {
        let (pw, ph) = ((w * self.scale).round() as i32, (h * self.scale).round() as i32);
        let panel = (super::panel_h() * self.scale).round() as i32;
        let [left, top, right, bottom] = self.monitor;
        if super::cosmic::on() {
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
            return slint::PhysicalPosition::new(x, y);
        }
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

    let mix = Mixer::new()?;
    mix.set_heading(tr("Volume mixer").into());
    mix.set_settings_text(tr("Sound settings").into());
    let mix_rows = Rc::new(VecModel::<MixRow>::default());
    mix.set_apps(ModelRc::from(mix_rows.clone()));

    crate::glass::dress(&menu);
    crate::glass::dress(&cal);
    crate::glass::dress(&mix);

    let fly = Rc::new(RefCell::new(Flyouts {
        mix,
        mix_fly: Fly::new("Delfin Mixer (Slint)"),
        mix_rows,
        mix_apps: Vec::new(),
        mix_devices: Vec::new(),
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
        // Closed by the system (Alt+F4): Slint hides the window, we note it.
        let weak = Rc::downgrade(&fly);
        f.menu.window().on_close_requested(move || {
            if let Some(mut f) = weak.upgrade().as_ref().and_then(|fly| fly.try_borrow_mut().ok()) {
                f.menu_fly.open = false;
            }
            slint::CloseRequestResponse::HideWindow
        });
        let weak = Rc::downgrade(&fly);
        f.cal.window().on_close_requested(move || {
            if let Some(mut f) = weak.upgrade().as_ref().and_then(|fly| fly.try_borrow_mut().ok()) {
                f.cal_fly.open = false;
            }
            slint::CloseRequestResponse::HideWindow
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

        // ---- mixer
        let weak = Rc::downgrade(&fly);
        f.mix.window().on_close_requested(move || {
            if let Some(mut f) = weak.upgrade().as_ref().and_then(|fly| fly.try_borrow_mut().ok()) {
                f.mix_fly.open = false;
            }
            slint::CloseRequestResponse::HideWindow
        });
        let weak = Rc::downgrade(&fly);
        f.mix.on_close_requested(move || {
            if let Some(fly) = weak.upgrade() {
                fly.borrow_mut().close_mixer();
            }
        });
        let weak = Rc::downgrade(&fly);
        f.mix.on_settings(move || {
            if let Some(fly) = weak.upgrade() {
                fly.borrow_mut().close_mixer();
            }
            win::shell_open("ms-settings:sound");
        });
        let (weak, st) = (Rc::downgrade(&fly), state.clone());
        f.mix.on_master_changed(move |v| {
            let Some(fly) = weak.upgrade() else { return };
            let s = st.borrow();
            if let Some(vol) = &s.volume {
                vol.set_level(v);
                if vol.muted() && v > 0.0 {
                    vol.set_muted(false);
                }
            }
            super::show_status(&s);
            fly.borrow_mut().refresh_mixer(&s);
        });
        let (weak, st) = (Rc::downgrade(&fly), state.clone());
        f.mix.on_master_mute(move || {
            let Some(fly) = weak.upgrade() else { return };
            let s = st.borrow();
            if let Some(vol) = &s.volume {
                vol.set_muted(!vol.muted());
            }
            super::show_status(&s);
            fly.borrow_mut().refresh_mixer(&s);
        });
        let weak = Rc::downgrade(&fly);
        f.mix.on_app_changed(move |i, v| {
            let Some(fly) = weak.upgrade() else { return };
            let mut f = fly.borrow_mut();
            let i = i.max(0) as usize;
            let Some(app) = f.mix_apps.get_mut(i) else { return };
            app.volume = v.clamp(0.0, 1.0);
            audio::set_session(app.pid, app.system, Some(app.volume), None);
            let row = MixRow { name: app.name.clone().into(), volume: app.volume, muted: app.muted };
            f.mix_rows.set_row_data(i, row);
        });
        let weak = Rc::downgrade(&fly);
        f.mix.on_app_mute(move |i| {
            let Some(fly) = weak.upgrade() else { return };
            let mut f = fly.borrow_mut();
            let i = i.max(0) as usize;
            let Some(app) = f.mix_apps.get_mut(i) else { return };
            app.muted = !app.muted;
            audio::set_session(app.pid, app.system, None, Some(app.muted));
            let row = MixRow { name: app.name.clone().into(), volume: app.volume, muted: app.muted };
            f.mix_rows.set_row_data(i, row);
        });
        let (weak, st) = (Rc::downgrade(&fly), state.clone());
        f.mix.on_device_picked(move |i| {
            let Some(fly) = weak.upgrade() else { return };
            let id = fly.borrow().mix_devices.get(i.max(0) as usize).map(|d| d.id.clone());
            let Some(id) = id else { return };
            audio::set_default(&id);
            let mut s = st.borrow_mut();
            s.volume = quick::Volume::open();
            super::show_status(&s);
            fly.borrow_mut().refresh_mixer(&s);
        });
    }
    Ok(fly)
}

impl Flyouts {
    pub fn any_open(&self) -> bool {
        self.menu_fly.open || self.cal_fly.open || self.mix_fly.open
    }

    pub fn close_menu(&mut self) {
        if self.menu_fly.open {
            self.menu_fly.closing();
            let _ = self.menu.hide();
        }
    }

    pub fn close_calendar(&mut self) {
        if self.cal_fly.open {
            self.cal_fly.closing();
            let _ = self.cal.hide();
        }
    }

    pub fn close_mixer(&mut self) {
        if self.mix_fly.open {
            self.mix_fly.closing();
            let _ = self.mix.hide();
        }
    }

    pub fn close_all(&mut self) {
        self.close_menu();
        self.close_calendar();
        self.close_mixer();
    }

    /// The speaker was clicked: open the volume mixer above it, or close it.
    pub fn toggle_mixer(&mut self, at: Anchor, s: &State) {
        if self.mix_fly.open {
            self.close_mixer();
            return;
        }
        self.close_all();
        self.mix_fly.open = true; // so that the refresh fills it
        self.refresh_mixer(s);
        let h = self.mixer_height();
        let window = self.mix.window();
        window.set_size(slint::LogicalSize::new(MIX_W, h));
        window.set_position(at.place(MIX_W, h, Some(at.x)));
        let _ = self.mix.show();
        self.mix_fly.shown();
        self.mix.invoke_focus_keys();
    }

    /// Same numbers as the layout in panel.slint.
    fn mixer_height(&self) -> f32 {
        150.0 + 28.0 * self.mix_devices.len() as f32 + 48.0 * self.mix_apps.len() as f32
    }

    /// Read the devices, the master volume and each program's volume again
    /// (while the mixer is open: every second, and after each change).
    pub fn refresh_mixer(&mut self, s: &State) {
        if !self.mix_fly.open {
            return;
        }
        let (level, muted) = s.volume.as_ref().map(|v| (v.level(), v.muted())).unwrap_or((0.0, true));
        if (self.mix.get_master() - level).abs() > 0.001 {
            self.mix.set_master(level);
        }
        if self.mix.get_master_muted() != muted {
            self.mix.set_master_muted(muted);
        }

        let devices = audio::devices(true);
        let mut apps = audio::sessions();
        apps.truncate(MIX_APPS);
        let shape = (self.mix_devices.len(), self.mix_apps.len());
        if devices != self.mix_devices {
            let names: Vec<SharedString> = devices.iter().map(|d| d.name.clone().into()).collect();
            self.mix.set_devices(ModelRc::new(VecModel::from(names)));
            self.mix.set_device(devices.iter().position(|d| d.default).map(|i| i as i32).unwrap_or(-1));
            self.mix_devices = devices;
        }
        let row = |a: &audio::Session| MixRow { name: a.name.clone().into(), volume: a.volume, muted: a.muted };
        let same_apps = apps.len() == self.mix_apps.len() && apps.iter().zip(&self.mix_apps).all(|(a, b)| a.pid == b.pid && a.system == b.system);
        if same_apps && self.mix_rows.row_count() == apps.len() {
            // In place: a slider being dragged keeps its grip.
            for (i, a) in apps.iter().enumerate() {
                let old = &self.mix_apps[i];
                if (a.volume - old.volume).abs() > 0.001 || a.muted != old.muted || a.name != old.name {
                    self.mix_rows.set_row_data(i, row(a));
                }
            }
        } else {
            self.mix_rows.set_vec(apps.iter().map(row).collect::<Vec<_>>());
        }
        self.mix_apps = apps;
        // More or fewer rows: the window grows upwards from the panel.
        if shape != (self.mix_devices.len(), self.mix_apps.len()) && self.mix.window().is_visible() {
            let window = self.mix.window();
            let scale = window.scale_factor();
            let (old, new) = (window.size(), self.mixer_height());
            let pos = window.position();
            window.set_size(slint::LogicalSize::new(MIX_W, new));
            window.set_position(slint::PhysicalPosition::new(pos.x, pos.y + old.height as i32 - (new * scale).round() as i32));
        }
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
        if self.mix_fly.lost_focus() {
            self.close_mixer();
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
        window.set_position(at.place(CAL_W, CAL_H, super::cosmic::on().then(|| (at.monitor[0] + at.monitor[2]) / 2)));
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
/// The program of a window and a pin that starts it. (Store apps run inside
/// ApplicationFrameHost: nothing to pin there.)
fn program_of(h: isize, apps: &launcher::Menu) -> Option<(PathBuf, pins::Pin)> {
    let exe = win::window_exe(h).filter(|e| {
        let n = e.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        n != "applicationframehost.exe" && n != "explorer.exe"
    })?;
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

pub fn pin_of(h: isize, apps: &launcher::Menu) -> Option<pins::Pin> {
    program_of(h, apps).map(|p| p.1)
}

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
        Slot::App(windows) => {
            let Some(&h) = windows.first() else { return (String::new(), items) };
            if windows.len() > 1 {
                if let Some((exe, pin)) = program_of(h, apps) {
                    let pinned = s.pins.iter().any(|p| p.same_target(&pin.target));
                    items.push((tr("New window").to_string(), Cmd::Launch(pin.target.clone())));
                    items.push(if pinned { (tr("Unpin from taskbar").to_string(), Cmd::Unpin(pin.target.clone())) } else { (tr("Pin to taskbar").to_string(), Cmd::Pin(pin.clone())) });
                    items.push((tr("Open file location").to_string(), Cmd::Location(exe)));
                    items.push((tr("Close all windows").to_string(), Cmd::Close(windows.clone())));
                    return (pin.name, items);
                }
            }
            if let Some((exe, pin)) = program_of(h, apps) {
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
        for d in (0..s.desks.count()).filter(|&d| d != s.desks.index()) {
            let name = trf(if super::cosmic::on() { "Workspace {}" } else { "Desktop {}" }, &[&(d + 1)]);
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
        Cmd::MoveToDesk(h, to) => super::cosmic::group(s, h).into_iter().for_each(|h| s.desks.move_window(h, to, false)),
        Cmd::SelfArg(arg) => {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg(arg).spawn();
            }
        }
        Cmd::Hidden(cmd) => win::run_hidden(&cmd),
        Cmd::Power(i) => super::extras::power(i),
    }
}

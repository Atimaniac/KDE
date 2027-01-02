//! The COSMIC look of the shell (a setting): a panel along the top, a dock,
//! COSMIC's launcher and app library, and its shortcuts. The windows are in
//! `ui/cosmic/shell.slint`; tiling is `shell::tiling`, the line around the
//! window in front `shell::hint`.
//!
//! The panel is the ordinary one (`Panel`) with other contents; the dock
//! shows the same tasks and hands its clicks to the panel's callbacks.

use super::flyouts::Fly;
use crate::shell::appfolders::{self, Folders};
use super::{launch, LibraryWords, apps, monitor_of, CosmicDock, CosmicLauncher, CosmicLibrary, FoundItem, LibraryGroup, MiniItem, Monitor, Slot, State};
use crate::i18n::{lang, month_in_date, tr, trf, Lang};
use crate::shell::panelcfg::Bar;
use crate::shell::startmenu::{self, Launch};
use crate::shell::tiling::{self, Dir};
use crate::shell::win;
use chrono::{Datelike, Timelike};
use slint::{ComponentHandle, Image, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Between the panel and the launcher, the library and pop-ups.
const BELOW: f32 = 16.0;
/// The gap around the dock, and what stays of a hidden panel (logical pixels).
pub const GAP: f32 = 4.0;
const HANDLE: f32 = 4.0;
const LIBRARY: (f32, f32) = (1200.0, 690.0);

// What COSMIC's sizes XS, S, M, L and XL mean: the icons of the panel, above and
// beside them; those of the dock, above and beside them.
const SIGN: [f32; 5] = [16.0, 20.0, 28.0, 32.0, 48.0];
const SIGN_ABOVE: [f32; 5] = [8.0, 10.0, 14.0, 16.0, 16.0];
const SIGN_BESIDE: [f32; 5] = [12.0, 14.0, 18.0, 20.0, 20.0];
const LETTERS: [f32; 5] = [14.0, 14.0, 20.0, 24.0, 28.0];
const ICON: [f32; 5] = [24.0, 32.0, 40.0, 48.0, 56.0];
const ICON_ABOVE: [f32; 5] = [4.0, 4.0, 8.0, 8.0, 12.0];
const ICON_BESIDE: [f32; 5] = [8.0, 8.0, 12.0, 12.0, 16.0];

/// Where the panel and the dock are, how large, and when they hide.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Layout {
    pub bar: Bar,
    pub dock: Bar,
}

static LAYOUT: Mutex<Layout> = Mutex::new(Layout { bar: Bar { side: 3, size: 0, hide: 0 }, dock: Bar { side: 0, size: 3, hide: 0 } });

pub fn layout() -> Layout {
    *LAYOUT.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn set_layout(mut l: Layout) {
    if l.bar.side != 0 {
        l.bar.side = 3; // its words need the width
    }
    *LAYOUT.lock().unwrap_or_else(|p| p.into_inner()) = l;
    *tiling::INSETS.lock().unwrap_or_else(|p| p.into_inner()) = l.insets();
}

impl Layout {
    pub fn bar_h(&self) -> f32 {
        let i = self.bar.size.min(4) as usize;
        SIGN[i] + 2.0 * SIGN_ABOVE[i]
    }

    pub fn dock_h(&self) -> f32 {
        let i = self.dock.size.min(4) as usize;
        ICON[i] + 2.0 * ICON_ABOVE[i] + 8.0
    }

    /// How far from its edge the dock is: behind the panel, if that is on the same one.
    fn dock_from(&self) -> f32 {
        if self.dock.side == self.bar.side { self.bar_h() } else { 0.0 }
    }

    /// What is kept free of windows: left, top, right, bottom (logical pixels).
    pub fn insets(&self) -> [f32; 4] {
        let mut r = [0.0; 4];
        let edge = |side: u8| [3, 0, 2, 1][side.min(3) as usize];
        if self.bar.hide == 0 {
            r[edge(self.bar.side)] += self.bar_h();
        }
        if self.dock.hide == 0 {
            r[edge(self.dock.side)] += self.dock_h() + GAP;
        }
        r
    }

    /// The same, whether they hide or not: for pop-ups.
    pub fn taken(&self) -> [f32; 4] {
        let shown = |b: Bar| Bar { hide: 0, ..b };
        Layout { bar: shown(self.bar), dock: shown(self.dock) }.insets()
    }
}

/// What the shortcuts of COSMIC do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    Focus(Dir),
    Move(Dir),
    Desk(usize),
    TakeTo(usize),
    LastDesk,
    TakeToLast,
    FullScreen,
    /// Win+R held: arrows make the window larger (true) or smaller.
    Resize(bool),
    Lock,
    LogOut,
    /// The next monitor: go there, take the window there.
    ToScreen(Dir),
    TakeToScreen(Dir),
    Swap,
    Close,
    Maximize,
    Minimize,
    Sticky,
    Library,
    Terminal,
    Browser,
    Tiling,
    Float,
    Turn,
    Stack,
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

/// The date and time as the panel shows them: "Jan 1, 12:00", "1 sty, 12:00".
pub fn clock(now: &chrono::DateTime<chrono::Local>, c: &super::PanelCfg) -> String {
    let month: String = month_in_date(now.month()).chars().take(3).collect();
    let s = if c.clock_seconds { format!(":{:02}", now.second()) } else { String::new() };
    let time = if c.clock_12 {
        let (pm, h) = now.hour12();
        format!("{h}:{:02}{s} {}", now.minute(), if pm { "PM" } else { "AM" })
    } else {
        format!("{:02}:{:02}{s}", now.hour(), now.minute())
    };
    let day = if c.clock_day { format!("{} ", crate::i18n::weekday_short(now.weekday().num_days_from_monday())) } else { String::new() };
    match lang() {
        Lang::Pl => format!("{day}{} {month}, {time}", now.day()),
        Lang::En => format!("{day}{month} {}, {time}", now.day()),
    }
}

// ---------------------------------------------------------------- moving

/// COSMIC's curve for its panels.
fn smoother(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (6.0 * t - 15.0) + 10.0)
}

/// A value between 0 and 1 on its way from one to the other.
#[derive(Default)]
pub struct Glide {
    pub at: f32,
    from: f32,
    to: f32,
    start: Option<Instant>,
}

impl Glide {
    fn aim(&mut self, to: f32) {
        if self.to != to {
            (self.from, self.to, self.start) = (self.at, to, Some(Instant::now()));
        }
    }

    /// True while it moves.
    fn step(&mut self, time: Duration) -> bool {
        let Some(start) = self.start else { return false };
        let t = start.elapsed().as_secs_f32() / time.as_secs_f32();
        self.at = self.from + (self.to - self.from) * smoother(t);
        if t >= 1.0 {
            (self.at, self.start) = (self.to, None);
        }
        true
    }
}

/// Hiding at the edge of the screen: a second after the pointer left, and
/// back once it has been at the edge for a fifth of one.
#[derive(Default)]
pub struct Hide {
    pub glide: Glide,
    left: Option<Instant>,
    near: Option<Instant>,
}

impl Hide {
    /// `over`: the pointer is on it (on the strip that is left of it, when hidden).
    fn look(&mut self, mode: u8, over: bool, covered: bool, hold: bool) {
        if mode == 0 || hold || mode == 1 && !covered {
            self.left = None;
            self.near = None;
            return self.glide.aim(0.0);
        }
        if over {
            self.left = None;
            if self.glide.to == 1.0 && self.near.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(200) {
                self.glide.aim(0.0);
            }
        } else {
            self.near = None;
            if self.left.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(1) {
                self.glide.aim(1.0);
            }
        }
    }
}

fn inside(r: [i32; 4], [x, y]: [i32; 2]) -> bool {
    x >= r[0] && x < r[2] && y >= r[1] && y < r[3]
}

fn touch(a: [i32; 4], b: [i32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// `r` pushed towards `side` of the screen until only the handle is left.
fn pushed(r: [i32; 4], side: u8, hidden: f32, m: [i32; 4], handle: i32) -> [i32; 4] {
    let by = |far: i32| ((far - handle).max(0) as f32 * hidden).round() as i32;
    let (dx, dy) = match side {
        0 => (0, by(m[3] - r[1])),
        1 => (-by(r[2] - m[0]), 0),
        2 => (by(m[2] - r[0]), 0),
        _ => (0, -by(r[3] - m[1])),
    };
    [r[0] + dx, r[1] + dy, r[2] + dx, r[3] + dy]
}

/// Put a window there; what is beyond its monitor isn't shown (there may be another one).
fn put(h: isize, r: [i32; 4], m: [i32; 4], cut: bool) {
    use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, SetWindowRgn};
    unsafe {
        let region = if cut {
            CreateRectRgn((m[0] - r[0]).max(0), (m[1] - r[1]).max(0), m[2].min(r[2]) - r[0], m[3].min(r[3]) - r[1])
        } else {
            std::ptr::null_mut()
        };
        SetWindowRgn(h as _, region, 1);
    }
    bare(h, [r[0], r[1], r[2] - r[0], r[3] - r[1]]);
}

thread_local! {
    static STEPS: slint::Timer = slint::Timer::default();
}

/// Look where the panel and the dock should be, and move them: called four
/// times a second, and much more often while something moves or may hide.
pub fn step(s: &mut State) {
    let next = step_all(s);
    STEPS.with(|t| match next {
        None => t.stop(),
        Some(ms) => {
            let wait = Duration::from_millis(ms);
            if !t.running() || t.interval() != wait {
                t.start(slint::TimerMode::Repeated, wait, || {
                    let Some(state) = super::FOR_FOREGROUND.with(|w| w.borrow().upgrade()) else { return };
                    if let Ok(mut s) = state.try_borrow_mut() {
                        step(&mut s);
                    };
                });
            }
        }
    });
}

fn step_all(s: &mut State) -> Option<u64> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible, IsZoomed};
    let l = layout();
    let pointer = super::cursor();
    let pointer = [pointer.0, pointer.1];
    let hold = s.popup_open;
    let windows: Vec<(isize, [i32; 4], bool)> = s
        .task_order
        .iter()
        .filter(|h| unsafe { IsWindowVisible(**h as _) != 0 && IsIconic(**h as _) == 0 })
        .filter_map(|&h| Some((monitor_of(h), win::rect_of(h)?, unsafe { IsZoomed(h as _) != 0 })))
        .collect();
    let (own, grow, mut moving) = (s.own_pid, s.look.dock_grow, false);
    for p in s.panels.iter_mut() {
        if p.cover != 0 || p.hwnd == 0 {
            continue; // under a game
        }
        let m = p.monitor.rect;
        let here: Vec<_> = windows.iter().filter(|w| w.0 == p.monitor.handle).collect();
        let scale = p.ui.window().scale_factor();
        let px = |v: f32| (v * scale).round() as i32;
        // ---- the panel
        let h = px(l.bar_h());
        let bar = if l.bar.side == 0 { [m[0], m[3] - h, m[2], m[3]] } else { [m[0], m[1], m[2], m[1] + h] };
        if l.bar.hide != 0 || p.bar_hide.glide.at != 0.0 || p.bar_hide.glide.start.is_some() {
            let now = pushed(bar, l.bar.side, p.bar_hide.glide.at, m, px(HANDLE));
            p.bar_hide.look(l.bar.hide, inside(now, pointer), here.iter().any(|w| touch(w.1, bar)), hold);
            if p.bar_hide.glide.step(Duration::from_millis(200)) {
                moving = true;
                let at = p.bar_hide.glide.at;
                put(p.hwnd, pushed(bar, l.bar.side, at, m, px(HANDLE)), m, at != 0.0);
            }
        }
        // ---- the dock
        let Some(d) = &mut p.dock else { continue };
        // (As well while the workspaces are shown.)
        d.spread.aim(if (here.iter().any(|w| w.2) || super::workspaces::is_open()) && l.dock.hide == 0 { 1.0 } else { 0.0 });
        moving |= d.spread.step(Duration::from_millis(300));
        let full = d.rect(&p.monitor, &l);
        let now = pushed(full, l.dock.side, d.hide.glide.at, m, px(HANDLE));
        d.hide.look(l.dock.hide, inside(now, pointer), here.iter().any(|w| touch(w.1, full)), hold);
        moving |= d.hide.glide.step(Duration::from_millis(200));
        // (It gets longer and shorter as the icons come and go.)
        moving |= (d.ui.get_wide() - d.ui.get_wanted()).abs() > 0.02;
        d.ui.set_magnify(grow);
        d.place(&p.monitor, &l, own);
    }
    if moving {
        Some(12)
    } else if l.bar.hide != 0 || l.dock.hide != 0 {
        Some(60)
    } else {
        None
    }
}

// ---------------------------------------------------------------- dock

/// A place on the dock.
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Spot {
    /// On the middle of this icon.
    pub over: Option<usize>,
    /// What is put there comes before this one (always among those that stay).
    pub between: usize,
}

impl Spot {
    /// `x`: from the first icon on; `line`: the gap after the pinned ones.
    fn new(x: f32, step: f32, line: f32, tasks: usize, pins: usize) -> Spot {
        let x = if x > pins as f32 * step { (x - line).max(pins as f32 * step) } else { x } / step.max(1.0);
        let over = (x >= 0.0 && x < tasks as f32 && (0.22..0.78).contains(&x.fract())).then_some(x as usize);
        Spot { over, between: (x.round().max(0.0) as usize).min(pins) }
    }
}

pub struct Dock {
    pub ui: CosmicDock,
    title: String,
    pub hwnd: isize,
    /// Where it was last put: left, top, right, bottom.
    pub at: [i32; 4],
    minis: Rc<VecModel<MiniItem>>,
    /// Applets before the programs, and after them.
    pub wings: [Rc<VecModel<super::DockCell>>; 2],
    pub hidden_windows: Vec<(isize, String, bool)>,
    /// Along the whole edge, while a window is maximised.
    spread: Glide,
    hide: Hide,
}

impl Dock {
    pub fn new(index: usize, panel: &super::Panel, tasks: ModelRc<super::TaskItem>) -> Result<Dock, slint::PlatformError> {
        let ui = CosmicDock::new()?;
        let title = format!("Delfin Dock (Slint) {}", index + 1);
        ui.set_dock_title(title.as_str().into());
        ui.set_tasks(tasks);
        let minis = Rc::new(VecModel::<MiniItem>::default());
        ui.set_minis(ModelRc::from(minis.clone()));
        let wings: [Rc<VecModel<super::DockCell>>; 2] = Default::default();
        ui.set_head(ModelRc::from(wings[0].clone()));
        ui.set_tail(ModelRc::from(wings[1].clone()));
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
            on_task_left => invoke_task_left(id);
            on_task_middle => invoke_task_middle(id);
            on_task_right => invoke_task_right(id);
        }
        ui.on_mini_left(|id| win::switch_to(id as isize));
        crate::glass::dress(&ui);
        ui.window().on_close_requested(|| slint::CloseRequestResponse::KeepWindowShown);
        ui.show()?;
        Ok(Dock { ui, title, hwnd: 0, at: [0; 4], minis, wings, hidden_windows: Vec::new(), spread: Glide::default(), hide: Hide::default() })
    }

    /// The minimised windows, at its end.
    pub fn show_minis(&mut self, list: Vec<(isize, String)>, icon: impl Fn(isize) -> Option<Image>, picture: impl Fn(isize) -> Option<Image>) {
        // (An icon may come later than its window.)
        let list: Vec<_> = list.into_iter().map(|(h, title)| (h, title, icon(h).is_some())).collect();
        if list == self.hidden_windows {
            return;
        }
        let items: Vec<MiniItem> = list
            .iter()
            .map(|(h, title, _)| {
                let icon = icon(*h);
                let picture = picture(*h);
                MiniItem { has_picture: picture.is_some(), picture: picture.unwrap_or_default(), id: *h as i32, title: title.into(), has_icon: icon.is_some(), icon: icon.unwrap_or_default(), letter: title.chars().take(1).collect::<String>().to_uppercase().into() }
            })
            .collect();
        self.minis.set_vec(items);
        self.hidden_windows = list;
    }

    /// Where Windows draws a window shrinking to, and growing from.
    pub fn mini_rect(&self, h: isize) -> [i32; 4] {
        let l = layout();
        let scale = self.ui.window().scale_factor();
        let step = (self.ui.get_step() * scale) as i32;
        let n = self.hidden_windows.len() as i32;
        // (Counted from the end, where the applets are.)
        let place = slint::Model::row_count(&self.wings[1]) as i32 + self.hidden_windows.iter().position(|w| w.0 == h).map_or(0, |k| n - 1 - k as i32);
        let [x0, y0, x1, y1] = self.at;
        if matches!(l.dock.side, 1 | 2) { [x0, y1 - (place + 1) * step, x1, y1 - place * step] } else { [x1 - (place + 1) * step, y0, x1 - place * step, y1] }
    }

    /// What is at a point of the screen: near which icon, between which two.
    pub fn spot(&self, (x, y): (i32, i32)) -> Option<Spot> {
        let scale = self.ui.window().scale_factor();
        let [x0, y0, x1, y1] = self.at;
        let near = (20.0 * scale) as i32;
        if self.hwnd == 0 || !inside([x0 - near, y0 - near, x1 + near, y1 + near], [x, y]) {
            return None;
        }
        let upright = matches!(layout().dock.side, 1 | 2);
        let (at, middle) = if upright { (y, (y0 + y1) as f32 / 2.0) } else { (x, (x0 + x1) as f32 / 2.0) };
        let (step, tasks, pins) = (self.ui.get_step(), slint::Model::row_count(&self.ui.get_tasks()), self.ui.get_pins().max(0) as usize);
        // (As it is without the room that was made for what is coming.)
        let long = self.ui.get_wanted() - if self.ui.get_coming() >= 0 { step } else { 0.0 };
        let head = slint::Model::row_count(&self.wings[0]) as f32;
        let line = if pins > 0 && tasks > pins { 9.0 } else { 0.0 };
        Some(Spot::new((at as f32 - middle) / scale + long / 2.0 - 4.0 - head * step, step, line, tasks, pins))
    }

    /// Where it belongs when it isn't hidden.
    fn rect(&self, m: &Monitor, l: &Layout) -> [i32; 4] {
        let scale = self.ui.window().scale_factor();
        let px = |v: f32| (v * scale).round() as i32;
        let m = m.rect;
        let e = self.spread.at;
        let mix = |a: f32, b: f32| a + (b - a) * e;
        // Along the edge: what the panel leaves of it. (Spread out, it takes the gap as well.)
        let thick = px(mix(l.dock_h(), l.dock_h() + GAP));
        let away = px(l.dock_from() + mix(GAP, 0.0));
        let upright = matches!(l.dock.side, 1 | 2);
        let (a, b) = if upright {
            let bar = px(l.bar_h());
            if l.bar.side == 0 { (m[1], m[3] - bar) } else { (m[1] + bar, m[3]) }
        } else {
            (m[0], m[2])
        };
        let long = mix(self.ui.get_wide() * scale, (b - a) as f32).round().clamp(1.0, (b - a) as f32) as i32;
        let from = (a + b - long) / 2;
        match l.dock.side {
            0 => [from, m[3] - away - thick, from + long, m[3] - away],
            1 => [m[0] + away, from, m[0] + away + thick, from + long],
            2 => [m[2] - away - thick, from, m[2] - away, from + long],
            _ => [from, m[1] + away, from + long, m[1] + away + thick],
        }
    }

    /// Put it there. Called often: it does something only when that changed.
    pub fn place(&mut self, m: &Monitor, l: &Layout, own_pid: u32) {
        let scale = self.ui.window().scale_factor();
        let i = l.dock.size.min(4) as usize;
        let upright = matches!(l.dock.side, 1 | 2);
        self.ui.set_side(l.dock.side as i32);
        self.ui.set_icon_size(ICON[i]);
        self.ui.set_pad_along(ICON_BESIDE[i]);
        self.ui.set_pad_across(ICON_ABOVE[i]);
        self.ui.set_spread(self.spread.at);
        let edge = if upright { (m.rect[3] - m.rect[1]) as f32 / scale - l.bar_h() } else { (m.rect[2] - m.rect[0]) as f32 / scale };
        self.ui.set_room(edge - 2.0 * GAP);
        if self.hwnd != 0 && !win::is_window(self.hwnd) {
            self.hwnd = 0; // the window of an earlier dock
        }
        let hidden = self.hide.glide.at;
        let at = pushed(self.rect(m, l), l.dock.side, hidden, m.rect, (HANDLE * scale).round() as i32);
        if self.hwnd != 0 && at == self.at {
            return;
        }
        if self.hwnd == 0 {
            let Some(h) = win::find_window(&self.title).filter(|&h| win::pid_of(h) == own_pid) else { return };
            self.hwnd = h;
            super::tool_window(h, true);
            win::panel_on_top(h);
            super::dockmove::register(h);
            // From now on new icons grow.
            let ui = self.ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(2500), move || {
                if let Some(ui) = ui.upgrade() {
                    ui.set_settled(true);
                }
            });
        }
        self.at = at;
        put(self.hwnd, at, m.rect, hidden != 0.0);
        crate::glass::window_moved();
    }
}

/// An icon was dragged to before the task number `to` of its dock: pin it,
/// take the pin away, or put it in another place.
pub fn dropped(s: &mut State, panel: usize, id: i32, to: usize, apps: &apps::Menu) {
    let Some(p) = s.panels.get(panel) else { return };
    let Some(from) = p.slots.iter().position(|x| super::slot_id(x) == id) else { return };
    let pins = p.slots.iter().filter(|x| matches!(x, Slot::Pin { .. })).count();
    let slot = p.slots[from].clone();
    // (Before itself and after itself are where it is.)
    if to == from || to == from + 1 && !(from + 1 == pins && to == pins) {
        return;
    }
    match slot {
        Slot::Pin { index, .. } => {
            if index >= s.pins.len() || to == from + 1 {
                return;
            }
            let pin = s.pins.remove(index);
            if to <= pins {
                s.pins.insert(if to > index { to - 1 } else { to }.min(s.pins.len()), pin);
            }
            crate::shell::pins::save(&s.pins);
            s.pins_loaded = false;
        }
        Slot::App(windows) if to <= pins && panel == 0 => {
            if let Some(pin) = windows.first().and_then(|&h| super::flyouts::pin_of(h, apps)) {
                s.pins.insert(to.min(s.pins.len()), pin);
                crate::shell::pins::save(&s.pins);
                s.pins_loaded = false;
            }
        }
        Slot::App(windows) => {
            // Before the windows of the one that stands there.
            let next = s.panels[panel].slots.get(to).and_then(|x| if let Slot::App(w) = x { w.first().copied() } else { None });
            s.task_order.retain(|h| !windows.contains(h));
            let at = next.and_then(|n| s.task_order.iter().position(|h| *h == n)).unwrap_or(s.task_order.len());
            s.task_order.splice(at..at, windows);
        }
    }
    win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
}

/// Sizes of the panel's contents.
pub fn dress_bar(ui: &super::Panel) {
    let i = layout().bar.size.min(4) as usize;
    ui.set_cosmic_icon(SIGN[i]);
    ui.set_cosmic_pad(SIGN_BESIDE[i]);
    ui.set_cosmic_letters(LETTERS[i]);
}

/// What is on the panel, and where. (Programs' icons are on the first one only, like the status.)
pub fn dress_wings(ui: &super::Panel, wings: &[Vec<String>; 3]) {
    let list = |w: &[String]| crate::ui::list(w.iter().map(Into::into).collect());
    ui.set_launcher_text(tr("Launcher").into());
    ui.set_access_text(tr("Accessibility").into());
    ui.set_keys_text(tr("On-screen keyboard").into());
    ui.set_wing_start(list(&wings[0]));
    ui.set_wing_middle(list(&wings[1]));
    ui.set_wing_end(list(&wings[2]));
}

/// The numbers of the workspaces on the panel.
pub fn show_numbers(s: &State) {
    use slint::Model;
    let (count, now) = if super::vdesk::active() { (s.desks.count(), s.desks.index()) } else { (1, 0) };
    for p in &s.panels {
        if p.ui.get_numbers().row_count() != count {
            p.ui.set_numbers(crate::ui::list((1..=count).map(|i| slint::format!("{i}")).collect()));
        }
        if p.ui.get_number() != now as i32 {
            p.ui.set_number(now as i32);
        }
    }
}

/// What can be done with something on the panel. (Waits for a choice: hold nothing.)
pub fn configure(state: &Rc<RefCell<State>>, name: &str, dock: bool) {
    use crate::popup::{check, item, Entry};
    use crate::shell::panelcfg::{PanelCfg, APPLETS};
    #[derive(Clone, Copy)]
    enum Act {
        /// (Of the dock: true.)
        Put(bool, usize, Option<usize>),
        Shift(bool, usize, bool),
        Usual,
        Settings,
        /// The library: from there they are dragged.
        App,
        File,
    }
    let Some(owner) = state.try_borrow().ok().and_then(|s| s.panels.first().map(|p| p.hwnd)).filter(|h| *h != 0) else { return };
    let mut c = PanelCfg::load();
    let places = |dock: bool, i: usize| -> Vec<Entry<Act>> {
        let at = if dock { c.dock_find(APPLETS[i].0) } else { c.find(APPLETS[i].0) };
        let names: &[&'static str] = if dock { &[tr("Before the programs"), tr("After the programs")] } else { &[tr("On the left"), tr("In the middle"), tr("On the right")] };
        let mut e: Vec<Entry<Act>> = names.iter().enumerate().map(|(w, t)| check(t, "", at.is_some_and(|a| a.0 == w), Act::Put(dock, i, Some(w)))).collect();
        if at.is_some() {
            let upright = dock && matches!(layout().dock.side, 1 | 2);
            let (back, on) = if upright { (tr("Move up"), tr("Move down")) } else { (tr("Move left"), tr("Move right")) };
            e.extend([Entry::Line, item(back, "", Act::Shift(dock, i, false)), item(on, "", Act::Shift(dock, i, true)), Entry::Line]);
            e.push(item(if dock { tr("Remove from the dock") } else { tr("Remove from the panel") }, "", Act::Put(dock, i, None)));
        }
        e
    };
    let mut entries = APPLETS.iter().position(|a| a.0 == name).map(|i| places(dock, i)).unwrap_or_default();
    if !entries.is_empty() {
        entries.push(Entry::Line);
    }
    let all = |dock: bool| (0..APPLETS.len()).map(|i| Entry::Sub(tr(APPLETS[i].1).into(), places(dock, i))).collect();
    let mut subs = [Entry::Sub(tr("Applets on the panel").into(), all(false)), Entry::Sub(tr("Applets on the dock").into(), all(true))];
    if dock {
        subs.reverse();
    }
    if dock {
        entries.push(item(tr("Add an app to the dock…"), "", Act::App));
        entries.push(item(tr("Add a file or program…"), "", Act::File));
        entries.push(Entry::Line);
    }
    entries.extend(subs);
    entries.push(item(tr("As on COSMIC"), "", Act::Usual));
    entries.push(item(tr("Panel and dock settings…"), "", Act::Settings));
    let Some(act) = crate::popup::show(owner, entries) else { return };
    match act {
        Act::Put(false, i, w) => c.put(APPLETS[i].0, w),
        Act::Put(true, i, w) => c.dock_put(APPLETS[i].0, w),
        Act::Shift(false, i, on) => c.shift(APPLETS[i].0, on),
        Act::Shift(true, i, on) => c.dock_shift(APPLETS[i].0, on),
        Act::Usual if dock => c.dock_wings = crate::shell::panelcfg::usual_dock(),
        Act::Usual => c.wings = crate::shell::panelcfg::usual_wings(),
        Act::Settings => return win::shell_open("ms-settings:applets"),
        Act::App => {
            if let Some(ui) = state.try_borrow().ok().and_then(|s| s.panels.first().map(|p| p.ui.clone_strong())) {
                ui.invoke_apps();
            }
            return;
        }
        Act::File => {
            if let Some(p) = crate::settings::sys::pick_file(owner, tr("Add a file or program…")) {
                if let Ok(mut s) = state.try_borrow_mut() {
                    let n = s.pins.len();
                    super::dockmove::pin(&mut s, super::dockmove::pin_for(&p), n);
                }
            }
            return;
        }
    }
    c.save();
    super::LOOK_CHANGED.store(true, Ordering::Relaxed);
}

// ---------------------------------------------------------------- launcher and library

/// What a row of the launcher or an icon of the library starts.
#[derive(Clone)]
enum Found {
    App(String, Launch),
    Window(isize),
    /// To be copied: what was worked out.
    Copy(String),
    File(std::path::PathBuf, bool),
}

pub struct Menus {
    launcher: CosmicLauncher,
    fly: Fly,
    library: CosmicLibrary,
    lib_fly: Fly,
    menu: Rc<RefCell<apps::Menu>>,
    state: std::rc::Weak<RefCell<State>>,
    found: Vec<Found>,
    /// 0: home, else the folder with this number, counted from 1.
    group: usize,
    folders: Folders,
    /// Files on the whole PC, when the service for that is installed.
    seeker: Option<crate::search::Seeker>,
    files: Vec<(Found, FoundItem)>,
    poll: Rc<slint::Timer>,
    me: std::rc::Weak<RefCell<Menus>>,
}

pub fn setup(state: &Rc<RefCell<State>>, menu: &Rc<RefCell<apps::Menu>>) -> Result<Rc<RefCell<Menus>>, slint::PlatformError> {
    let (launcher, library) = (CosmicLauncher::new()?, CosmicLibrary::new()?);
    crate::glass::dress(&launcher);
    crate::glass::dress(&library);
    launcher.set_hint(tr("Type to search apps…").into());
    library.set_hint(tr("Type to search apps…").into());
    library.set_words(LibraryWords {
        add: tr("Add group").into(),
        title: tr("Create a new folder").into(),
        label: tr("Folder name").into(),
        save: tr("Save").into(),
        cancel: tr("Cancel").into(),
        delete: tr("Delete").into(),
        ask: tr("Delete this folder?").into(),
        about: tr("The apps in it move to the library home.").into(),
        rename: tr("Rename").into(),
    });
    let all = Rc::new(RefCell::new(Menus {
        launcher,
        fly: Fly::new("Delfin COSMIC Launcher (Slint)"),
        library,
        lib_fly: Fly::new("Delfin COSMIC Library (Slint)"),
        menu: menu.clone(),
        state: Rc::downgrade(state),
        found: Vec::new(),
        group: 0,
        folders: Folders::load(),
        seeker: None,
        files: Vec::new(),
        poll: Rc::default(),
        me: std::rc::Weak::new(),
    }));
    all.borrow_mut().me = Rc::downgrade(&all);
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
    on!(launcher.on_edited, |x, _q| x.typed());
    on!(launcher.on_run, |x, i| x.run(i));
    on!(launcher.on_close_requested, |x| x.close());
    on!(library.on_edited, |x, _q| x.fill_library());
    on!(library.on_run, |x, i| x.run(i));
    on!(library.on_close_requested, |x| x.close());
    on!(library.on_group_picked, |x, i| {
        x.group = (i.max(0) as usize).min(x.folders.0.len());
        x.library.set_query("".into());
        x.fill_library();
    });
    on!(library.on_group_moved, |x, from, to| {
        // (The first one is home.)
        let open = x.group.checked_sub(1).and_then(|i| x.folders.0.get(i).cloned());
        x.folders.reorder((from - 1).max(0) as usize, (to - 1).max(0) as usize);
        x.group = open.and_then(|f| x.folders.0.iter().position(|g| *g == f)).map_or(0, |i| i + 1);
        x.arranged();
    });
    on!(library.on_app_dropped, |x, i, to| x.move_app(i, to));
    on!(library.on_folder_added, |x, name| {
        if let Some(n) = x.folders.add(&name) {
            x.group = n + 1;
        }
        x.arranged();
    });
    on!(library.on_folder_renamed, |x, name| {
        if x.group > 0 {
            let i = x.group - 1;
            x.folders.rename(i, &name);
        }
        x.arranged();
    });
    on!(library.on_folder_deleted, |x| {
        if x.group > 0 {
            let i = x.group - 1;
            x.folders.remove(i);
            x.group = 0;
        }
        x.arranged();
    });
    let weak = Rc::downgrade(&all);
    a.library.on_menu(move |i| {
        // The menu waits for a choice: nothing may stay borrowed.
        let weak = weak.clone();
        slint::Timer::single_shot(Duration::from_millis(10), move || {
            let Some(x) = weak.upgrade() else { return };
            let found = x.try_borrow().ok().and_then(|x| Some((x.found.get(i.max(0) as usize)?.clone(), x.lib_fly.hwnd, x.group > 0)));
            let Some((Found::App(name, target), owner, in_folder)) = found else { return };
            use super::appmenu::Chosen;
            match super::appmenu::app_menu(owner, &name, &target, in_folder) {
                Chosen::Home => x.borrow_mut().move_app(i, 0),
                Chosen::Open => x.borrow_mut().run(i),
                Chosen::Elsewhere => x.borrow_mut().close(),
                _ => {}
            }
        });
    });
    let weak = Rc::downgrade(&all);
    a.launcher.on_menu(move |i| {
        let weak = weak.clone();
        slint::Timer::single_shot(Duration::from_millis(10), move || {
            let Some(x) = weak.upgrade() else { return };
            let found = x.try_borrow().ok().and_then(|x| Some((x.found.get(i.max(0) as usize)?.clone(), x.fly.hwnd)));
            use super::appmenu::Chosen;
            let chosen = match found {
                Some((Found::App(name, target), owner)) => super::appmenu::app_menu(owner, &name, &target, false),
                Some((Found::File(p, _), owner)) => super::appmenu::file_menu(owner, &p),
                _ => return,
            };
            match chosen {
                Chosen::Open => x.borrow_mut().run(i),
                Chosen::Elsewhere => x.borrow_mut().close(),
                _ => {}
            }
        });
    });
    // ---- an app on its way to the dock
    let ui = a.library.as_weak();
    a.library.on_app_pulled(move |i| {
        if let Some(app) = ui.upgrade().and_then(|u| slint::Model::row_data(&u.get_apps(), i.max(0) as usize)) {
            super::dockmove::pick_up(&app.icon, 72.0, true);
        }
    });
    let weak = Rc::downgrade(&all);
    a.library.on_app_released(move |i| {
        let Some(to) = super::dockmove::put_down() else { return false };
        let Some(x) = weak.upgrade() else { return false };
        let x = x.borrow();
        let (Some(Found::App(name, target)), Some(st)) = (x.found.get(i.max(0) as usize), x.state.upgrade()) else { return false };
        if let Ok(mut s) = st.try_borrow_mut() {
            super::dockmove::pin(&mut s, crate::shell::pins::Pin::new(name.clone(), target.clone()), to);
        }
        true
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
            self.fly.closing(self.launcher.window());
            let _ = self.launcher.hide();
        }
        if self.lib_fly.open {
            self.lib_fly.closing(self.library.window());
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

    pub fn below_panel(m: &Monitor, scale: f32, w: f32, h: f32) -> (slint::PhysicalPosition, slint::PhysicalSize) {
        let px = |v: f32| (v * scale).round() as i32;
        let [left, above, right, below] = layout().taken();
        let top = m.rect[1] + px(above + BELOW);
        let (w, h) = (px(w).min(m.rect[2] - m.rect[0] - px(left + right)), px(h).min(m.rect[3] - top - px(below + GAP)));
        (slint::PhysicalPosition::new((m.rect[0] + m.rect[2] - w) / 2, top), slint::PhysicalSize::new(w as u32, h as u32))
    }

    pub fn open_launcher(&mut self, m: &Monitor, scale: f32) {
        let was = self.fly.open;
        self.close();
        if was {
            return;
        }
        // (Installed or removed since the last time?)
        let files = crate::search::service::installed();
        if files != self.seeker.is_some() {
            self.seeker = files.then(crate::search::Seeker::start);
        }
        self.files.clear();
        self.launcher.set_hint(tr(if files { "Type to search apps and files…" } else { "Type to search apps…" }).into());
        self.launcher.set_query("".into());
        self.launcher.set_selected(0);
        self.fill_launcher();
        let w = self.launcher.window();
        let (pos, size) = Self::below_panel(m, scale, 664.0, self.launcher.get_wanted_height());
        w.set_position(pos);
        w.set_size(size);
        let _ = self.launcher.show();
        self.fly.shown(&self.launcher, super::flyouts::from_bar());
        self.launcher.invoke_focus_search();
    }

    pub fn open_library(&mut self, m: &Monitor, scale: f32) {
        let was = self.lib_fly.open;
        self.close();
        if was {
            return;
        }
        self.group = 0;
        self.library.set_dialog(0);
        self.library.set_query("".into());
        self.library.set_selected(-1);
        self.fill_library();
        let w = self.library.window();
        // (It may lie over the dock.)
        let (pos, mut size) = Self::below_panel(m, scale, LIBRARY.0, LIBRARY.1);
        size.height = ((LIBRARY.1 * scale).round() as i32).min(m.rect[3] - pos.y - (GAP * scale).round() as i32).max(1) as u32;
        w.set_position(pos);
        w.set_size(size);
        let _ = self.library.show();
        self.lib_fly.shown(&self.library, super::flyouts::from_bar());
        self.library.invoke_focus_search();
    }

    fn app(&self, m: &apps::Menu, a: &startmenu::AppEntry) -> (Found, FoundItem) {
        let icon = m.icon_of(&a.name, &a.target);
        (Found::App(a.name.clone(), a.target.clone()), item(&a.name, &a.desc, icon, false))
    }

    /// Typed elsewhere already (over the workspaces): goes on from there.
    pub fn look_for(&mut self, text: &str, library: bool) {
        if library && self.lib_fly.open {
            self.library.invoke_start_with(text.into());
            return self.fill_library();
        }
        if self.fly.open {
            self.launcher.invoke_start_with(text.into());
            self.typed();
        }
    }

    /// Another letter: what is known at once, and the files as soon as they are found.
    fn typed(&mut self) {
        let query = self.launcher.get_query().trim().to_string();
        if query.is_empty() {
            self.files.clear();
        } else if let Some(s) = &self.seeker {
            s.ask(&query);
            let me = self.me.clone();
            self.poll.start(slint::TimerMode::Repeated, Duration::from_millis(15), move || {
                if let Some(mut x) = me.upgrade().as_ref().and_then(|x| x.try_borrow_mut().ok()) {
                    x.found_files();
                }
            });
        }
        self.fill_launcher();
    }

    fn found_files(&mut self) {
        let query = self.launcher.get_query().trim().to_string();
        if !self.fly.open || query.is_empty() {
            return self.poll.stop();
        }
        let Some((q, rows, all)) = self.seeker.as_ref().and_then(|s| s.answer()) else { return };
        if q != query {
            return;
        }
        if all {
            self.poll.stop();
        }
        self.files = rows
            .into_iter()
            .map(|(f, icon)| {
                let name = f.path.file_name().unwrap_or_default().to_string_lossy().to_string();
                let place = f.path.parent().unwrap_or(&f.path).to_string_lossy().to_string();
                let icon = icon.and_then(|(w, h, px)| super::image_from_rgba(w, h, &px));
                (Found::File(f.path, f.folder), item(&name, &place, icon, false))
            })
            .collect();
        self.fill_launcher();
    }

    /// The open windows, or what fits the typed text: windows first, then apps.
    fn fill_launcher(&mut self) {
        let query = self.launcher.get_query().trim().to_string();
        let low = query.to_lowercase();
        let menu = self.menu.clone();
        let m = menu.borrow();
        let mut list: Vec<(Found, FoundItem)> = plugins(&query);
        if let Some(st) = self.state.upgrade() {
            if let Ok(s) = st.try_borrow() {
                for w in win::task_windows(s.own_pid).into_iter().chain(win::windows_elsewhere()) {
                    let exe = s.win_exe.get(&w.hwnd).map(|e| std::path::Path::new(e).file_stem().unwrap_or_default().to_string_lossy().to_string()).unwrap_or_default();
                    if query.is_empty() || w.title.to_lowercase().contains(&low) || exe.contains(&low) {
                        let icon = s.icon_of(w.hwnd);
                        list.push((Found::Window(w.hwnd), FoundItem { sign: "Focus".into(), ..item(&w.title, &exe, icon, true) }));
                    }
                }
            }
        }
        if !query.is_empty() {
            list.extend(startmenu::search(m.apps(), &query).into_iter().take(20).map(|i| self.app(&m, &m.apps()[i])));
            let nothing = list.is_empty();
            list.extend(self.files.iter().cloned());
            if nothing {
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

    /// The folders are others now.
    fn arranged(&mut self) {
        self.folders.save();
        self.library.set_query("".into());
        self.library.set_selected(-1);
        self.fill_library();
        self.library.invoke_focus_search();
    }

    /// An app into a folder (0: home).
    fn move_app(&mut self, i: i32, to: i32) {
        let Some(Found::App(_, target)) = self.found.get(i.max(0) as usize).cloned() else { return };
        self.folders.put(&appfolders::id_of(&target), (to > 0).then(|| to as usize - 1));
        self.folders.save();
        self.fill_library();
    }

    fn fill_library(&mut self) {
        let query = self.library.get_query().trim().to_string();
        let menu = self.menu.clone();
        let m = menu.borrow();
        let list: Vec<_> = if query.is_empty() {
            let folder = self.group.checked_sub(1);
            m.apps().iter().filter(|a| self.folders.shows(folder, a)).map(|a| self.app(&m, a)).collect()
        } else {
            startmenu::search(m.apps(), &query).into_iter().map(|i| self.app(&m, &m.apps()[i])).collect()
        };
        drop(m);
        let (found, items): (Vec<_>, Vec<_>) = list.into_iter().unzip();
        self.found = found;
        self.library.set_apps(crate::ui::list(items));
        self.library.set_group(self.group as i32);
        let name = |f: &appfolders::Folder| if f.kind.is_some() { tr(&f.name).to_string() } else { f.name.clone() };
        let mut groups = vec![LibraryGroup { name: tr("Library Home").into() }];
        groups.extend(self.folders.0.iter().map(|f| LibraryGroup { name: name(f).into() }));
        self.library.set_group_name(groups[self.group.min(groups.len() - 1)].name.clone());
        self.library.set_groups(crate::ui::list(groups));
    }

    fn run(&mut self, i: i32) {
        let Some(f) = self.found.get(i.max(0) as usize).cloned() else { return };
        self.close();
        match f {
            Found::Window(h) => win::switch_to(h),
            Found::Copy(t) => {
                crate::shellops::set_text(&t);
            }
            Found::File(p, folder) => open_file(p, folder),
            Found::App(_, target) => launch(&target),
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

/// As a double click in Delfin does: its own viewers first.
fn open_file(p: std::path::PathBuf, folder: bool) {
    std::thread::spawn(move || {
        if folder || (crate::viewers::browse_archives() && crate::archive::is_archive(&p)) {
            win::spawn_self(Some(&p));
        } else if !crate::viewers::open(&p) {
            win::shell_open(&p);
        }
    });
}

/// What COSMIC's launcher does besides searching: sums, the web, the terminal.
fn plugins(query: &str) -> Vec<(Found, FoundItem)> {
    let web = |url: String, name: &str, text: &str| (Found::App(name.into(), Launch::Cmd(url)), item(text, &trf("Search with {}", &[&name]), None, false));
    let sum = query.strip_prefix('=').map(str::trim);
    // (Without the sign only what can't be anything else.)
    let plain = query.chars().any(|c| "+*/^×÷".contains(c)) && query.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '(');
    if let Some(v) = sum.or(plain.then_some(query)).and_then(|q| crate::calc::work_out(&q.replace(',', "."), true).ok()) {
        let text = crate::calc::show(v, lang() == Lang::Pl);
        return vec![(Found::Copy(text.replace('\u{a0}', "")), item(&text, tr("Enter copies the result"), None, false))];
    }
    if let Some(c) = query.strip_prefix("t:").or_else(|| query.strip_prefix(':')).map(str::trim).filter(|c| !c.is_empty()) {
        return vec![(Found::App(c.into(), Launch::Cmd(format!("delfin --term cmd.exe /k {c}"))), item(c, tr("Run in the terminal"), None, false))];
    }
    let pl = lang() == Lang::Pl;
    let places: [(&str, &str, &str); 6] = [
        ("g", "Google", "https://www.google.com/search?q="),
        ("ddg", "DuckDuckGo", "https://duckduckgo.com/?q="),
        ("yt", "YouTube", "https://www.youtube.com/results?search_query="),
        ("w", "Wikipedia", if pl { "https://pl.wikipedia.org/w/index.php?search=" } else { "https://en.wikipedia.org/w/index.php?search=" }),
        ("gh", "GitHub", "https://github.com/search?q="),
        ("?", "DuckDuckGo", "https://duckduckgo.com/?q="),
    ];
    let Some((key, words)) = query.split_once(' ').map(|(k, w)| (k, w.trim())).filter(|(_, w)| !w.is_empty()) else { return Vec::new() };
    places.iter().filter(|p| p.0 == key).map(|p| web(format!("{}{}", p.2, percent(words)), p.1, words)).collect()
}

/// A text as a part of an address.
fn percent(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn item(name: &str, desc: &str, icon: Option<Image>, window: bool) -> FoundItem {
    FoundItem {
        name: name.into(),
        desc: desc.into(),
        has_icon: icon.is_some(),
        icon: icon.unwrap_or_default(),
        letter: name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
        window,
        sign: Default::default(),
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

/// What the arrows do while the Windows key stays held.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Mode {
    #[default]
    None,
    /// The window, larger or smaller, how many steps already.
    Resize(isize, bool, i32),
    /// The window that changes places with the one chosen.
    Swap(isize),
}

/// The Windows key was let go: a swap is carried out.
pub fn end_mode(s: &mut State) {
    s.mode_ups = 0;
    if let Mode::Swap(h) = std::mem::take(&mut s.mode) {
        let other = win::foreground();
        if other != h {
            s.tiler.swap(s.desks.current, h, other);
            win::switch_to(h);
        }
    }
}

/// Four times a second, should the hook have missed it (the lock screen came).
pub fn watch_mode(s: &mut State) {
    s.mode_ups = if s.mode == Mode::None || win::win_key_down() { 0 } else { s.mode_ups + 1 };
    if s.mode_ups >= 3 {
        end_mode(s);
    }
}

/// A window and those stacked with it, itself first.
pub fn group(s: &State, h: isize) -> Vec<isize> {
    let mut all = s.tiler.group(h);
    all.retain(|w| *w != h);
    all.insert(0, h);
    all
}

pub fn key(s: &mut State, key: Key) {
    let front = win::foreground();
    let desk = s.desks.current;
    let ours = front == 0 || win::pid_of(front) == s.own_pid;
    match key {
        Key::Desk(n) => s.desks.run(super::vdesk::Cmd::Go(n), &[]),
        Key::LastDesk => s.desks.run(super::vdesk::Cmd::Last, &[]),
        Key::Terminal => launch(&Launch::Cmd("wt.exe".into())),
        Key::Browser => win::shell_open("https:"),
        Key::Tiling => set_tiling(s, !s.tiler.is_on(desk)),
        Key::Lock => super::extras::power(0),
        Key::LogOut => {} // asks first: see `keys`
        Key::ToScreen(d) => {
            let here = monitor_of(front);
            let mut screens: Vec<Monitor> = s.panels.iter().map(|p| p.monitor).collect();
            screens.sort_by_key(|m| (m.rect[0], m.rect[1]));
            let n = screens.len();
            let i = screens.iter().position(|m| m.handle == here).unwrap_or(0);
            let there = screens[if d == Dir::Left { (i + n - 1) % n } else { (i + 1) % n }].handle;
            // What is in front there.
            if let Some(w) = win::task_windows(s.own_pid).into_iter().find(|w| there != here && !w.minimized && monitor_of(w.hwnd) == there) {
                win::switch_to(w.hwnd);
            }
        }
        _ if ours => {}
        Key::Resize(larger) => {
            s.mode = Mode::Resize(front, larger, 0);
        }
        Key::Swap => {
            s.mode = Mode::Swap(front);
        }
        Key::TakeToScreen(d) => {
            use crate::shell::snap;
            snap::to_monitor(if d == Dir::Left { snap::Dir::Left } else { snap::Dir::Right });
        }
        Key::FullScreen => win::toggle_full_screen(front),
        Key::Minimize => win::minimize(front),
        Key::Sticky => {
            let on = !s.desks.is_sticky(front);
            s.desks.set_sticky(front, on);
        }
        Key::Focus(d) if matches!(s.mode, Mode::Resize(..)) => {
            if let Mode::Resize(h, larger, n) = s.mode {
                // Faster the longer it is held, as there.
                let step = (12 + 2 * n).min(20);
                s.mode = Mode::Resize(h, larger, n + 1);
                let out = if matches!(d, Dir::Left | Dir::Up) { -step } else { step };
                // An edge goes where the arrow points: smaller, the one across from it.
                let edge = match d {
                    d if larger => d,
                    Dir::Left => Dir::Right,
                    Dir::Right => Dir::Left,
                    Dir::Up => Dir::Down,
                    Dir::Down => Dir::Up,
                };
                if !s.desks.is_hidden(h) {
                    s.tiler.push_edge(desk, h, edge, out);
                }
            }
        }
        Key::Focus(d) => {
            let to = s.tiler.next_to(desk, front, d).or_else(|| nearest(s, front, d));
            if let Some(h) = to {
                s.tiler.show_tab(h);
                win::switch_to(h);
                if s.look.pointer_along {
                    let r = tiling::visible(h);
                    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos((r[0] + r[2]) / 2, (r[1] + r[3]) / 2) };
                }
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
        Key::TakeTo(_) | Key::TakeToLast => {
            let last = s.desks.count() - 1;
            let to = if let Key::TakeTo(n) = key { n.min(last) } else { last };
            s.desks.take(&group(s, front), to);
        }
        Key::Close => win::close(front),
        Key::Maximize => win::toggle_maximized(front),
        Key::Float => s.tiler.float(front),
        Key::Turn => s.tiler.turn(desk, front),
        Key::Stack => {
            s.tiler.toggle_stack(desk, front);
            super::stackbars::sync(s);
        }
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

/// Turn tiling on or off on this workspace.
pub fn set_tiling(s: &mut State, on: bool) {
    s.tiler.set(s.desks.current, on);
    for p in &s.panels {
        p.ui.set_tiling(on);
    }
    win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
}

/// Whether new workspaces are tiled, and remember it.
pub fn set_new_desks(s: &mut State, tiled: bool) {
    s.tiler.set_new(tiled);
    let mut c = crate::shell::panelcfg::PanelCfg::load();
    c.tiling = tiled;
    c.save();
    s.look.tiling = tiled;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_on_the_dock() {
        // Three that stay, a line, two that run.
        let at = |x: f32| Spot::new(x, 64.0, 9.0, 5, 3);
        assert_eq!(at(32.0), Spot { over: Some(0), between: 1 });
        assert_eq!(at(3.0), Spot { over: None, between: 0 });
        assert_eq!(at(66.0), Spot { over: None, between: 1 });
        assert_eq!(at(3.0 * 64.0 + 9.0 + 30.0), Spot { over: Some(3), between: 3 });
        assert_eq!(at(3.0 * 64.0 + 5.0), Spot { over: None, between: 3 });
        assert_eq!((at(-50.0).between, at(900.0)), (0, Spot { over: None, between: 3 }));
    }


    const M: [i32; 4] = [0, 0, 1920, 1080];

    #[test]
    fn room_for_windows() {
        let mut l = Layout { bar: Bar { side: 3, size: 0, hide: 0 }, dock: Bar { side: 0, size: 2, hide: 0 } };
        assert_eq!(l.insets(), [0.0, 32.0, 0.0, 68.0]);
        l.dock.side = 3; // both at the top
        assert_eq!(l.insets(), [0.0, 100.0, 0.0, 0.0]);
        l.dock = Bar { side: 1, size: 0, hide: 0 };
        assert_eq!(l.insets(), [44.0, 32.0, 0.0, 0.0]);
        l.dock.hide = 1;
        assert_eq!(l.insets(), [0.0, 32.0, 0.0, 0.0]);
        assert_eq!(l.taken(), [44.0, 32.0, 0.0, 0.0]);
    }

    #[test]
    fn hidden_leaves_a_handle() {
        assert_eq!(pushed([700, 1012, 1200, 1076], 0, 1.0, M, 4), [700, 1076, 1200, 1140]);
        assert_eq!(pushed([0, 0, 1920, 32], 3, 1.0, M, 4), [0, -28, 1920, 4]);
        assert_eq!(pushed([4, 200, 68, 900], 1, 1.0, M, 4), [-60, 200, 4, 900]);
        assert_eq!(pushed([1852, 200, 1916, 900], 2, 1.0, M, 4), [1916, 200, 1980, 900]);
        assert_eq!(pushed([0, 0, 1920, 32], 3, 0.0, M, 4), [0, 0, 1920, 32]);
    }

    #[test]
    fn launcher_plugins() {
        let first = |q: &str| plugins(q).into_iter().next().map(|(f, i)| (f, i.name.to_string()));
        assert!(matches!(first("=2+2*3"), Some((Found::Copy(t), _)) if t == "8"));
        assert!(matches!(first("12*12"), Some((Found::Copy(t), _)) if t == "144"));
        assert!(first("notatnik").is_none() && first("7-zip").is_none() && first("2024").is_none() && first("g").is_none());
        let Some((Found::App(_, Launch::Cmd(url)), name)) = first("g żółw & co") else { panic!() };
        assert_eq!((url.as_str(), name.as_str()), ("https://www.google.com/search?q=%C5%BC%C3%B3%C5%82w%20%26%20co", "żółw & co"));
        assert!(matches!(first("t: dir"), Some((Found::App(_, Launch::Cmd(c)), _)) if c == "delfin --term cmd.exe /k dir"));
    }

    #[test]
    fn gliding() {
        assert_eq!((smoother(0.0), smoother(0.5), smoother(1.0)), (0.0, 0.5, 1.0));
        let mut g = Glide::default();
        assert!(!g.step(Duration::from_millis(1)));
        g.aim(1.0);
        std::thread::sleep(Duration::from_millis(3));
        assert!(g.step(Duration::from_millis(1)));
        assert_eq!(g.at, 1.0);
        assert!(!g.step(Duration::from_millis(1)));
    }

    #[test]
    fn hiding_waits() {
        let mut h = Hide::default();
        h.look(2, false, false, false);
        assert_eq!(h.glide.to, 0.0, "not at once");
        h.left = Instant::now().checked_sub(Duration::from_secs(2));
        h.look(2, false, false, true);
        assert_eq!(h.glide.to, 0.0, "a pop-up is open");
        h.left = Instant::now().checked_sub(Duration::from_secs(2));
        h.look(2, false, false, false);
        assert_eq!(h.glide.to, 1.0);
        h.look(2, true, false, false);
        assert_eq!(h.glide.to, 1.0, "the pointer only passes");
        h.near = Instant::now().checked_sub(Duration::from_secs(1));
        h.look(2, true, false, false);
        assert_eq!(h.glide.to, 0.0);
        // Only when a window is over it.
        h.left = Instant::now().checked_sub(Duration::from_secs(2));
        h.look(1, false, false, false);
        assert_eq!(h.glide.to, 0.0);
    }
}

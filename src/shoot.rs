//! `delfin.exe --screenshot --pick`: COSMIC's way of taking a screenshot. The
//! screen stands still, and one takes a part of it, a window, or a monitor.
//! The windows are in `ui/cosmic/screenshot.slint`, one on each monitor; what
//! is taken and where it goes is `screenshot`.
//!
//! Exit code: 0 taken, 1 cancelled, 2 failed.

use crate::i18n::tr;
use crate::screenshot::{self, Shot};
use crate::shell::panelcfg::PanelCfg;
use crate::shell::win;
use crate::slint_shell::{monitors, tool_window, Monitor};
use crate::ui::{CosmicShot, ShotWindow};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use std::cell::RefCell;
use std::rc::Rc;

/// Left, top, right, bottom, in pixels of the whole desktop.
type Rect = [i32; 4];

/// How near an edge the pointer takes hold of it (logical pixels).
const NEAR: f32 = 8.0;

/// What the pointer has hold of: of left, top, right, bottom those that go along.
type Grip = [bool; 4];

/// What is at that place of the part: nothing (outside), edges, or all of it.
fn grip(r: Rect, x: i32, y: i32, near: i32) -> Option<Grip> {
    if x < r[0] - near || x > r[2] + near || y < r[1] - near || y > r[3] + near {
        return None;
    }
    let close = |a: i32, b: i32| (a - b).abs() <= near;
    // (A part smaller than both handles: the nearer one.)
    let (left, right) = (close(x, r[0]), close(x, r[2]));
    let (top, bottom) = (close(y, r[1]), close(y, r[3]));
    let pick = |a: bool, b: bool, da: i32, db: i32| if a && b { (da <= db, da > db) } else { (a, b) };
    let (left, right) = pick(left, right, (x - r[0]).abs(), (x - r[2]).abs());
    let (top, bottom) = pick(top, bottom, (y - r[1]).abs(), (y - r[3]).abs());
    let g = [left, top, right, bottom];
    Some(if g.contains(&true) { g } else { [true; 4] })
}

/// The shape of the pointer over it, as the window numbers them.
fn shape(g: Option<Grip>) -> i32 {
    match g {
        None => 0,
        Some([true, true, true, true]) => 5,
        Some([l, t, r, b]) if l && t || r && b => 1,
        Some([l, t, r, b]) if r && t || l && b => 2,
        Some([_, t, _, b]) if t || b => 3,
        _ => 4,
    }
}

/// The part after the pointer went from `from` to `to`, within the desktop.
fn pulled(r: Rect, g: Grip, from: (i32, i32), to: (i32, i32), all: Rect) -> Rect {
    let (mut dx, mut dy) = (to.0 - from.0, to.1 - from.1);
    if g == [true; 4] {
        dx = dx.clamp(all[0] - r[0], all[2] - r[2]);
        dy = dy.clamp(all[1] - r[1], all[3] - r[3]);
    }
    let mut n: Rect = std::array::from_fn(|i| r[i] + if g[i] { [dx, dy][i % 2] } else { 0 });
    // Pulled past the edge across from it: turned over.
    if n[0] > n[2] {
        n.swap(0, 2);
    }
    if n[1] > n[3] {
        n.swap(1, 3);
    }
    [n[0].clamp(all[0], all[2]), n[1].clamp(all[1], all[3]), n[2].clamp(all[0], all[2]), n[3].clamp(all[1], all[3])]
}

/// Where the pictures of windows go: side by side, as wide as their share,
/// never larger than they are. Left, top, width, height.
fn places(sizes: &[(f32, f32)], w: f32, h: f32) -> Vec<[f32; 4]> {
    const SPACE: f32 = 32.0;
    let room = (w - SPACE * (sizes.len() + 1) as f32).max(1.0);
    // (The bar is at the bottom.)
    let high = (h - 2.0 * SPACE - 112.0).max(1.0);
    let total: f32 = sizes.iter().map(|s| s.0).sum::<f32>().max(1.0);
    let mut x = SPACE;
    sizes
        .iter()
        .map(|s| {
            let cell = room * s.0 / total;
            let k = (cell / s.0.max(1.0)).min(high / s.1.max(1.0)).min(1.0);
            let (pw, ph) = (s.0 * k, s.1 * k);
            let at = [x + (cell - pw) / 2.0, SPACE + (high - ph) / 2.0, pw, ph];
            x += cell + SPACE;
            at
        })
        .collect()
}

struct Screen {
    ui: CosmicShot,
    monitor: Monitor,
    windows: Vec<Shot>,
}

struct Shoot {
    screens: Vec<Screen>,
    /// The whole desktop.
    all: Rect,
    picture: Shot,
    mode: i32,
    place: usize,
    part: Option<Rect>,
    /// What is being pulled: its part before, what of it, from where.
    pull: Option<(Rect, Grip, (i32, i32))>,
    code: i32,
}

fn image(s: &Shot) -> Image {
    let mut b = SharedPixelBuffer::<Rgba8Pixel>::new(s.w as u32, s.h as u32);
    for (to, from) in b.make_mut_slice().iter_mut().zip(&s.px) {
        *to = Rgba8Pixel { r: (from >> 16) as u8, g: (from >> 8) as u8, b: *from as u8, a: 255 };
    }
    Image::from_rgba8(b)
}

impl Shoot {
    /// A place on one of the monitors, as a place of the desktop.
    fn global(&self, i: usize, x: f32, y: f32) -> (i32, i32) {
        let s = &self.screens[i];
        let k = s.ui.window().scale_factor();
        (s.monitor.rect[0] + (x * k).round() as i32, s.monitor.rect[1] + (y * k).round() as i32)
    }

    fn near(&self, i: usize) -> i32 {
        (NEAR * self.screens[i].ui.window().scale_factor()) as i32
    }

    fn show(&self) {
        let real = self.part.filter(|r| r[2] - r[0] > 3 && r[3] - r[1] > 3);
        for s in &self.screens {
            s.ui.set_mode(self.mode);
            s.ui.set_place(self.place as i32);
            s.ui.set_ready(self.mode == 2 || self.mode == 0 && real.is_some());
            s.ui.set_chosen(real.is_some());
            if let Some(r) = real {
                let (k, m) = (s.ui.window().scale_factor(), s.monitor.rect);
                s.ui.set_left((r[0] - m[0]) as f32 / k);
                s.ui.set_top((r[1] - m[1]) as f32 / k);
                s.ui.set_right((r[2] - m[0]) as f32 / k);
                s.ui.set_bottom((r[3] - m[1]) as f32 / k);
                // (Once: where it begins.)
                let here = r[0] >= m[0] && r[0] < m[2] && r[1] >= m[1] && r[1] < m[3];
                s.ui.set_size(if here { slint::format!("{} × {}", r[2] - r[0], r[3] - r[1]) } else { "".into() });
            }
        }
    }

    fn deliver(&mut self, s: &Shot) {
        for x in &self.screens {
            let _ = x.ui.hide();
        }
        self.code = if screenshot::deliver(s, self.place) { 0 } else { 2 };
        let _ = slint::quit_event_loop();
    }

    /// What was chosen; on monitor `i` when it is a whole one.
    fn take(&mut self, i: usize) {
        let r = match self.mode {
            0 => self.part,
            2 => Some(self.screens[i].monitor.rect),
            _ => None,
        };
        let Some(r) = r else { return };
        if self.mode == 0 {
            let mut c = PanelCfg::load();
            c.shot_part = r;
            c.save();
        }
        let (x, y) = (r[0] - self.all[0], r[1] - self.all[1]);
        if let Some(part) = self.picture.part(x, y, r[2] - r[0], r[3] - r[1]) {
            self.deliver(&part);
        }
    }
}

/// The part taken the last time, while it is still on the screen.
fn kept(r: Rect, all: Rect) -> Option<Rect> {
    (r[2] - r[0] > 3 && r[3] - r[1] > 3 && r[0] >= all[0] && r[1] >= all[1] && r[2] <= all[2] && r[3] <= all[3]).then_some(r)
}

fn start() -> Result<Rc<RefCell<Shoot>>, slint::PlatformError> {
    let (picture, all) = screenshot::desktop().ok_or("no picture of the screen")?;
    let list = monitors();
    // The windows, before ours cover them. (Not the panel, the dock and their pop-ups.)
    let shell = win::find_window("Delfin Panel (Slint)").map_or(0, win::pid_of);
    let windows: Vec<(isize, String, Shot)> = win::task_windows(std::process::id())
        .into_iter()
        .filter(|w| !w.minimized && win::pid_of(w.hwnd) != shell)
        .take(24)
        .filter_map(|w| Some((w.hwnd, w.title, screenshot::grab(w.hwnd)?)))
        .collect();
    let c = PanelCfg::load();
    let words = [tr("Part of the screen"), tr("Window"), tr("Whole screen"), tr("Capture"), tr("Close"), tr("No windows on this screen")];
    let to = [tr("Save to Clipboard"), tr("Save to Pictures"), tr("Save to Documents")];
    let shoot = Rc::new(RefCell::new(Shoot { screens: Vec::new(), all, picture, mode: c.shot_mode as i32, place: c.shot_place as usize, part: kept(c.shot_part, all), pull: None, code: 1 }));
    for (i, m) in list.into_iter().enumerate() {
        let ui = CosmicShot::new()?;
        crate::glass::dress(&ui);
        let title = format!("Delfin COSMIC Screenshot (Slint) {}", i + 1);
        ui.set_window_title(title.as_str().into());
        ui.set_texts(crate::ui::list(words.iter().map(|t| (*t).into()).collect()));
        ui.set_places(crate::ui::list(to.iter().map(|t| (*t).into()).collect()));
        let (w, h) = (m.rect[2] - m.rect[0], m.rect[3] - m.rect[1]);
        {
            let s = shoot.borrow();
            if let Some(own) = s.picture.part(m.rect[0] - all[0], m.rect[1] - all[1], w, h) {
                ui.set_shot(image(&own));
            }
        }
        let (pw, ph, px) = crate::frost::whole(&crate::frost::source(), w as u32, h as u32);
        ui.set_paper(Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&px, pw as u32, ph as u32)));
        macro_rules! on {
            ($name:ident, |$s:ident $(, $arg:ident)*| $body:expr) => {{
                let weak = Rc::downgrade(&shoot);
                ui.$name(move |$($arg),*| {
                    let Some(s) = weak.upgrade() else { return Default::default() };
                    #[allow(unused_mut)]
                    let Ok(mut $s) = s.try_borrow_mut() else { return Default::default() };
                    $body
                });
            }};
        }
        on!(on_pressed, |s, x, y| {
            let p = s.global(i, x, y);
            let near = s.near(i);
            s.pull = Some(match s.part.and_then(|r| grip(r, p.0, p.1, near).map(|g| (r, g))) {
                Some((r, g)) => (r, g, p),
                None => {
                    s.part = None;
                    ([p.0, p.1, p.0, p.1], [false, false, true, true], p)
                }
            });
            s.show();
        });
        on!(on_pulled, |s, x, y| {
            if let Some((r, g, from)) = s.pull {
                let to = s.global(i, x, y);
                s.part = Some(pulled(r, g, from, to, s.all));
                s.show();
            }
        });
        on!(on_let_go, |s| {
            s.pull = None;
            s.part = s.part.filter(|r| r[2] - r[0] > 3 && r[3] - r[1] > 3);
            s.show();
        });
        on!(on_over, |s, x, y| {
            let p = s.global(i, x, y);
            shape(s.part.and_then(|r| grip(r, p.0, p.1, s.near(i))))
        });
        on!(on_mode_picked, |s, m| {
            s.mode = m;
            let mut c = PanelCfg::load();
            c.shot_mode = m as u8;
            c.save();
            s.show();
        });
        on!(on_place_picked, |s, p| {
            s.place = p.max(0) as usize;
            let mut c = PanelCfg::load();
            c.shot_place = p as u8;
            c.save();
            s.show();
        });
        on!(on_window_picked, |s, n| {
            if let Some(w) = s.screens[i].windows.get(n as usize).cloned() {
                s.deliver(&w);
            }
        });
        on!(on_take, |s| s.take(i));
        on!(on_take_to, |s, place| {
            s.place = place as usize;
            s.take(i);
        });
        ui.on_cancel(|| drop(slint::quit_event_loop()));
        ui.window().on_close_requested(|| {
            let _ = slint::quit_event_loop();
            slint::CloseRequestResponse::HideWindow
        });
        let w_ = ui.window();
        w_.set_position(slint::PhysicalPosition::new(m.rect[0], m.rect[1]));
        w_.set_size(slint::PhysicalSize::new(w as u32, h as u32));
        ui.show()?;
        if let Some(hwnd) = win::find_window(&title).filter(|h| win::pid_of(*h) == std::process::id()) {
            tool_window(hwnd, false);
            crate::slint_shell::bare(hwnd, [m.rect[0], m.rect[1], w, h]);
            win::panel_on_top(hwnd);
            if i == 0 {
                win::switch_to(hwnd);
            }
        }
        // ---- the windows of this monitor
        let k = ui.window().scale_factor();
        let here: Vec<&(isize, String, Shot)> = windows.iter().filter(|x| crate::slint_shell::monitor_of(x.0) == m.handle).collect();
        let sizes: Vec<(f32, f32)> = here.iter().map(|x| (x.2.w as f32 / k, x.2.h as f32 / k)).collect();
        let rows = here
            .iter()
            .zip(places(&sizes, w as f32 / k, h as f32 / k))
            .map(|(x, p)| ShotWindow { x: p[0], y: p[1], w: p[2], h: p[3], picture: image(&x.2), title: x.1.as_str().into() })
            .collect();
        ui.set_windows(crate::ui::list(rows));
        ui.invoke_focus_keys();
        let own = here.into_iter().map(|x| x.2.clone()).collect();
        shoot.borrow_mut().screens.push(Screen { ui, monitor: m, windows: own });
    }
    shoot.borrow().show();
    Ok(shoot)
}

pub fn run() -> i32 {
    // (Pressed twice: the one that is open already is enough.)
    if !win::single_instance(&crate::shell::own_name("Local\\DelfinScreenshot")) {
        return 1;
    }
    screenshot::real_pixels();
    let s = match start() {
        Ok(s) => s,
        Err(e) => {
            crate::shell::shell_log(&format!("screenshot: {e}"));
            return screenshot::run(false);
        }
    };
    let _ = slint::run_event_loop_until_quit();
    let code = s.borrow().code;
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Rect = [-100, 0, 2000, 1000];

    #[test]
    fn taking_hold() {
        let r = [100, 100, 500, 400];
        assert_eq!(grip(r, 20, 200, 8), None);
        assert_eq!(shape(grip(r, 103, 96, 8)), 1);
        assert_eq!(shape(grip(r, 498, 102, 8)), 2);
        assert_eq!(shape(grip(r, 300, 400, 8)), 3);
        assert_eq!(shape(grip(r, 100, 250, 8)), 4);
        assert_eq!(grip(r, 300, 250, 8), Some([true; 4]));
        // Hardly larger than a handle: one side or the other, not both.
        assert_eq!(grip([100, 100, 106, 400], 105, 250, 8), Some([false, false, true, false]));
    }

    #[test]
    fn pulling() {
        let r = [100, 100, 500, 400];
        // A new one, to the left and up.
        assert_eq!(pulled([300, 300, 300, 300], [false, false, true, true], (300, 300), (100, 50), ALL), [100, 50, 300, 300]);
        // Moved, but not off the desktop, and as large as it was.
        assert_eq!(pulled(r, [true; 4], (200, 200), (-500, 5000), ALL), [-100, 700, 300, 1000]);
        // One edge, past the other.
        assert_eq!(pulled(r, [true, false, false, false], (100, 200), (600, 200), ALL), [500, 100, 600, 400]);
        assert_eq!(pulled(r, [false, false, true, true], (500, 400), (9000, 9000), ALL), [100, 100, 2000, 1000]);
    }

    #[test]
    fn windows_side_by_side() {
        let all = places(&[(1900.0, 1000.0), (600.0, 400.0), (300.0, 900.0)], 1920.0, 1080.0);
        for (i, a) in all.iter().enumerate() {
            assert!(a[0] >= 32.0 && a[1] >= 32.0 && a[0] + a[2] <= 1888.5 && a[1] + a[3] <= 1080.0 - 143.0, "{a:?}");
            assert!(i == 0 || a[0] >= all[i - 1][0] + all[i - 1][2] + 31.9);
        }
        // Not larger than it is.
        let one = places(&[(400.0, 300.0)], 1920.0, 1080.0);
        assert_eq!((one[0][2], one[0][3]), (400.0, 300.0));
    }
}

//! The look of Delfin's Slint windows, from the settings: light or dark, and
//! frosted glass.
//!
//! Frosted glass: the wallpaper, heavily blurred, is drawn behind a window's
//! see-through surfaces, from exactly the part of the screen the window covers,
//! so it looks like the window were ground glass. `frost` makes the picture;
//! `Backdrop` in `ui/theme.slint` draws it. A window only has to say where it
//! is on the screen, whenever it moves.
//!
//! All windows of a program share one picture and one timer.

use crate::config::Config;
use crate::frost;
use crate::ui::Theme;
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

/// What every window is told.
#[derive(Clone, Default)]
struct Look {
    dark: bool,
    cosmic: bool,
    accent: u32,
    corners: u8,
    frost: bool,
    strength: f32,
    picture: Option<Image>,
}

/// A window that was dressed.
trait Dressed {
    /// Give it the colours. False when the window is gone.
    fn apply(&self, look: &Look) -> bool;
    /// Tell it where on the screen it is.
    fn place(&self);
    /// On glass whatever the setting says.
    fn always(&self) -> bool;
}

#[derive(Default)]
struct Hub {
    windows: Vec<Rc<dyn Dressed>>,
    look: Look,
    config_time: Option<SystemTime>,
    source: Option<frost::Source>,
    pending: Option<Receiver<(frost::Source, SharedPixelBuffer<Rgb8Pixel>)>>,
    /// When the settings and the wallpaper were last looked at.
    settings_at: Option<Instant>,
    wallpaper_at: Option<Instant>,
    /// Its windows say themselves when they move (the shell: nobody drags them).
    still: bool,
    /// The timer runs fast.
    quick: bool,
    timer: Option<Timer>,
}

thread_local! {
    static HUB: RefCell<Hub> = RefCell::new(Hub::default());
}

/// Windows as they are now (nothing stays borrowed while they are told things).
fn windows() -> Vec<Rc<dyn Dressed>> {
    HUB.with(|h| h.try_borrow().map(|h| h.windows.clone()).unwrap_or_default())
}

/// A window moved, changed its size, or is about to be shown.
pub fn window_moved() {
    for w in windows() {
        w.place();
    }
}

/// The settings changed: read them now, not at the next look.
pub fn reload() {
    HUB.with(|h| {
        if let Ok(mut h) = h.try_borrow_mut() {
            h.config_time = None;
        }
    });
    tick(true);
}

/// This program calls `window_moved` itself: no need to look where its windows are.
pub fn still() {
    HUB.with(|h| h.borrow_mut().still = true);
}

/// Twenty looks a second while glass has to follow a window that may be
/// dragged, or a picture is on its way; else one.
const QUICK: Duration = Duration::from_millis(50);
const SLOW: Duration = Duration::from_millis(1000);

struct Window<T: ComponentHandle + 'static> {
    ui: slint::Weak<T>,
    placed: Cell<[f32; 4]>,
    always: bool,
}

impl<T> Dressed for Window<T>
where
    T: ComponentHandle + 'static,
    for<'a> Theme<'a>: slint::Global<'a, T>,
{
    fn apply(&self, look: &Look) -> bool {
        let Some(ui) = self.ui.upgrade() else { return false };
        let theme = ui.global::<Theme>();
        if theme.get_dark() != look.dark {
            theme.invoke_use(look.dark);
        }
        theme.set_cosmic(look.cosmic);
        theme.set_cosmic_accent(slint::Color::from_argb_encoded(0xff00_0000 | look.accent));
        theme.set_corners(look.corners as i32);
        theme.set_strength(look.strength);
        // Without a picture yet the plain colour stays: nothing flashes.
        let glass = (look.frost || self.always) && look.picture.is_some();
        if let (true, Some(p)) = (glass, &look.picture) {
            theme.set_picture(p.clone());
        }
        if theme.get_glass() != glass {
            theme.set_glass(glass);
            self.place();
        }
        true
    }

    /// Where the screen is, seen from the window.
    fn place(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let theme = ui.global::<Theme>();
        let w = ui.window();
        if !theme.get_glass() || w.is_minimized() {
            return;
        }
        let (pos, size, scale) = (w.position(), w.size(), w.scale_factor());
        let m = frost::monitor(pos.x + size.width as i32 / 2, pos.y + size.height as i32 / 2);
        let k = |v: i32| v as f32 / scale;
        let at = [k(m.left - pos.x), k(m.top - pos.y), k(m.right - m.left), k(m.bottom - m.top)];
        if self.placed.replace(at) == at {
            return;
        }
        theme.set_screen_x(at[0]);
        theme.set_screen_y(at[1]);
        theme.set_screen_width(at[2]);
        theme.set_screen_height(at[3]);
    }

    fn always(&self) -> bool {
        self.always
    }
}

/// Give a window its colours, and keep them up to date with the settings and
/// the wallpaper. Call it before the window is shown.
pub fn dress<T>(ui: &T)
where
    T: ComponentHandle + 'static,
    for<'a> Theme<'a>: slint::Global<'a, T>,
{
    dress_with(ui, false);
}

/// The same; with `always`, on glass even when the windows aren't.
pub fn dress_with<T>(ui: &T, always: bool)
where
    T: ComponentHandle + 'static,
    for<'a> Theme<'a>: slint::Global<'a, T>,
{
    let w = Rc::new(Window { ui: ui.as_weak(), placed: Cell::new([0.0; 4]), always });
    HUB.with(|h| h.borrow_mut().windows.push(w.clone()));
    tick(true);
    let look = HUB.with(|h| h.borrow().look.clone());
    w.apply(&look);
    HUB.with(|h| {
        let mut h = h.borrow_mut();
        if h.timer.is_none() {
            let t = Timer::default();
            t.start(TimerMode::Repeated, QUICK, || tick(false));
            h.timer = Some(t);
            h.quick = true;
            // (The first window of the program: winit has asked for raw input by now.)
            frost::stop_raw_input();
        }
    });
}

/// Each time: the picture, when it is made, and where the windows are; every
/// second the settings; every three the wallpaper. `now`: all of it.
fn tick(now: bool) {
    let changed = HUB.with(|h| {
        let Ok(mut h) = h.try_borrow_mut() else { return false };
        let mut changed = false;
        if now || h.settings_at.is_none_or(|t| t.elapsed() >= SLOW * 9 / 10) {
            h.settings_at = Some(Instant::now());
            let time = frost::config_time();
            if h.config_time != time || h.config_time.is_none() {
                h.config_time = time;
                let c = Config::load();
                changed |= h.look.cosmic != c.cosmic || h.look.accent != c.accent_colour() || h.look.corners != c.corners || h.look.dark != c.dark || h.look.frost != c.frost || h.look.strength != c.frost_strength as f32 / 100.0;
                h.look.dark = c.dark;
                h.look.cosmic = c.cosmic;
                h.look.accent = c.accent_colour();
                h.look.corners = c.corners;
                h.look.frost = c.frost;
                h.look.strength = c.frost_strength as f32 / 100.0;
            }
        }
        match h.pending.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok((src, buf))) => {
                h.source = Some(src);
                h.look.picture = Some(Image::from_rgb8(buf));
                h.pending = None;
                changed = true;
            }
            Some(Err(TryRecvError::Disconnected)) => h.pending = None,
            _ => {}
        }
        // Another wallpaper, or the first one that is needed.
        let wanted = h.look.frost || h.windows.iter().any(|w| w.always());
        if wanted && h.pending.is_none() && (now || changed || h.wallpaper_at.is_none_or(|t| t.elapsed() >= SLOW * 29 / 10)) {
            h.wallpaper_at = Some(Instant::now());
            let src = frost::source();
            if h.source.as_ref() != Some(&src) {
                let (tx, rx) = channel();
                h.pending = Some(rx);
                std::thread::spawn(move || {
                    let pic = frost::make(&src);
                    let buf = SharedPixelBuffer::clone_from_slice(pic.as_raw(), pic.width(), pic.height());
                    let _ = tx.send((src, buf));
                });
            }
        }
        let quick = h.pending.is_some() || (wanted && !h.still);
        if quick != h.quick {
            h.quick = quick;
            if let Some(t) = &h.timer {
                t.set_interval(if quick { QUICK } else { SLOW });
            }
        }
        changed
    });
    if changed {
        let look = HUB.with(|h| h.borrow().look.clone());
        let gone: Vec<bool> = windows().iter().map(|w| !w.apply(&look)).collect();
        HUB.with(|h| {
            let mut i = 0;
            h.borrow_mut().windows.retain(|_| {
                i += 1;
                !gone.get(i - 1).copied().unwrap_or(false)
            });
        });
    }
    window_moved();
}

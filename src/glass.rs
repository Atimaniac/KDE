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
use crate::palette::Palette;
use crate::ui::Theme;
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// What every window is told.
#[derive(Clone, Default)]
struct Look {
    colours: Palette,
    corners: u8,
    density: u8,
    font: slint::SharedString,
    mono: slint::SharedString,
    frost: bool,
    strength: f32,
    /// Things move.
    moves: bool,
    picture: Option<Image>,
    /// Of the monitors with a wallpaper of their own.
    others: Vec<(String, Image)>,
}

type Made = (frost::Source, SharedPixelBuffer<Rgb8Pixel>, Vec<(String, frost::Source, SharedPixelBuffer<Rgb8Pixel>)>);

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
    pending: Option<Receiver<Made>>,
    /// What the pictures of `look.others` were made from.
    others: Vec<(String, frost::Source)>,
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

/// Someone waits for changes of the settings.
static WATCHED: AtomicBool = AtomicBool::new(false);

/// Windows tells when a file in the folder of the settings changes: every Delfin
/// window has the new colours at once, and none has to look for them.
fn watch(mut seen: Option<SystemTime>) {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FindFirstChangeNotificationW, FindNextChangeNotification, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE};
    use windows_sys::Win32::System::Threading::{WaitForSingleObject, INFINITE};
    let Some(dir) = dirs::config_dir().map(|d| d.join("delfin")) else { return };
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::thread::Builder::new().name("delfin-settings".into()).spawn(move || unsafe {
        let h = FindFirstChangeNotificationW(crate::shell::win::wide(&dir).as_ptr(), 0, FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME);
        if h == INVALID_HANDLE_VALUE {
            return;
        }
        WATCHED.store(true, Ordering::Relaxed);
        // (Once before the first wait: it may have changed since it was read.)
        loop {
            let now = frost::config_time();
            if now != seen {
                seen = now;
                let _ = slint::invoke_from_event_loop(reload);
            }
            if WaitForSingleObject(h, INFINITE) != 0 || FindNextChangeNotification(h) == 0 {
                break;
            }
            // (A save is more than one change.)
            std::thread::sleep(Duration::from_millis(5));
        }
        // Then the windows look for themselves again.
        WATCHED.store(false, Ordering::Relaxed);
        let _ = slint::invoke_from_event_loop(reload);
    });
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
    /// The pictures, when monitors have different ones, and the monitor whose picture is shown.
    pictures: RefCell<(Option<Image>, Vec<(String, Image)>, String)>,
}

impl<T> Dressed for Window<T>
where
    T: ComponentHandle + 'static,
    for<'a> Theme<'a>: slint::Global<'a, T>,
{
    fn apply(&self, look: &Look) -> bool {
        let Some(ui) = self.ui.upgrade() else { return false };
        let theme = ui.global::<Theme>();
        let c = &look.colours;
        if theme.get_dark() != c.dark {
            theme.invoke_use(c.dark);
        }
        let ink = |c: u32| slint::Color::from_argb_encoded(0xff00_0000 | c);
        theme.set_cosmic_accent(ink(c.accent));
        theme.set_on_accent(ink(c.bright));
        theme.set_base(ink(c.bg));
        theme.set_card(ink(c.card));
        theme.set_chosen(ink(c.chosen));
        theme.set_edge(ink(c.line));
        theme.set_ink(ink(c.text));
        theme.set_pale(ink(c.dim));
        theme.set_mist(ink(c.mist));
        theme.set_font(look.font.clone());
        theme.set_mono(look.mono.clone());
        theme.set_corners(look.corners as i32);
        theme.set_air(crate::config::AIR[look.density as usize % 3]);
        theme.set_strength(look.strength);
        theme.set_quick(if look.moves { 110 * crate::shell::motion::slow() as i64 } else { 0 });
        // Without a picture yet the plain colour stays: nothing flashes.
        let glass = (look.frost || self.always) && look.picture.is_some();
        if let (true, Some(p)) = (glass, &look.picture) {
            theme.set_picture(p.clone());
        }
        *self.pictures.borrow_mut() = if look.others.is_empty() { Default::default() } else { (look.picture.clone(), look.others.clone(), String::new()) };
        self.placed.set([f32::NAN; 4]);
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
        let mut p = self.pictures.borrow_mut();
        if !p.1.is_empty() {
            let here = crate::wall::device_of(&m);
            if here != p.2 {
                let picture = p.1.iter().find(|o| o.0 == here).map(|o| &o.1).or(p.0.as_ref());
                if let Some(i) = picture {
                    theme.set_picture(i.clone());
                }
                p.2 = here;
            }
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
    let w = Rc::new(Window { ui: ui.as_weak(), placed: Cell::new([0.0; 4]), always, pictures: Default::default() });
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
            watch(h.config_time);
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
                crate::shell::motion::set(c.animations);
                let moves = crate::shell::motion::on();
                let (colours, strength) = (c.palette(), c.frost_strength as f32 / 100.0);
                changed |= h.look.colours != colours || h.look.corners != c.corners || h.look.density != c.density || h.look.font != c.font_name() || h.look.mono != c.mono_name() || h.look.frost != c.frost || h.look.strength != strength || h.look.moves != moves;
                h.look.colours = colours;
                h.look.corners = c.corners;
                h.look.density = c.density;
                h.look.font = c.font_name().into();
                h.look.mono = c.mono_name().into();
                h.look.frost = c.frost;
                h.look.strength = strength;
                h.look.moves = moves;
            }
        }
        match h.pending.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok((src, buf, others))) => {
                h.source = Some(src);
                h.look.others = others.iter().map(|o| (o.0.clone(), Image::from_rgb8(o.2.clone()))).collect();
                h.others = others.into_iter().map(|o| (o.0, o.1)).collect();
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
            let others = frost::others();
            if h.source.as_ref() != Some(&src) || h.others != others {
                let (tx, rx) = channel();
                h.pending = Some(rx);
                std::thread::spawn(move || {
                    let picture = |s: &frost::Source| {
                        let p = frost::make(s);
                        SharedPixelBuffer::clone_from_slice(p.as_raw(), p.width(), p.height())
                    };
                    let others = others.into_iter().map(|(d, s)| (d, s.clone(), picture(&s))).collect();
                    let buf = picture(&src);
                    let _ = tx.send((src, buf, others));
                });
            }
        }
        let quick = h.pending.is_some() || (wanted && !h.still);
        // Nothing to look at: the settings say themselves when they change.
        let asleep = !wanted && !quick && WATCHED.load(Ordering::Relaxed);
        if let Some(t) = h.timer.as_ref().filter(|t| t.running() == asleep) {
            if asleep { t.stop() } else { t.restart() }
        }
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

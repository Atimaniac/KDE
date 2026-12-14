//! The look of Delfin's Slint windows, from the settings: light or dark, and
//! frosted glass.
//!
//! Frosted glass: the wallpaper, heavily blurred, is drawn behind a window's
//! see-through surfaces, from exactly the part of the screen the window covers,
//! so it looks like the window were ground glass. `frost` makes the picture;
//! `Backdrop` in `ui/theme.slint` draws it. A window only has to say where it
//! is on the screen, whenever it moves.

use crate::config::Config;
use crate::frost;
use crate::ui::Theme;
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, SystemTime};

type Moved = Rc<dyn Fn()>;

thread_local! {
    /// Windows of this thread that want to know when they move: their handle
    /// (0 until it is known) and what to do.
    static MOVED: RefCell<Vec<Moved>> = const { RefCell::new(Vec::new()) };
}

/// A window moved or changed its size (from its window procedure).
pub fn window_moved() {
    let list = MOVED.with(|m| m.try_borrow().map(|m| m.clone()).unwrap_or_default());
    for f in list {
        f();
    }
}

struct Look {
    config_time: Cell<Option<SystemTime>>,
    source: RefCell<Option<frost::Source>>,
    pending: RefCell<Option<Receiver<(frost::Source, SharedPixelBuffer<Rgb8Pixel>)>>>,
    placed: Cell<[f32; 4]>,
    on: Cell<bool>,
    /// On glass whatever the setting says (the full-screen start menu).
    always: bool,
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

pub fn dress_with<T>(ui: &T, always: bool)
where
    T: ComponentHandle + 'static,
    for<'a> Theme<'a>: slint::Global<'a, T>,
{
    let look = Rc::new(Look {
        config_time: Cell::new(None),
        source: RefCell::new(None),
        pending: RefCell::new(None),
        placed: Cell::new([0.0; 4]),
        on: Cell::new(false),
        always,
    });
    look.read(ui);

    let (weak, l) = (ui.as_weak(), look.clone());
    MOVED.with(|m| {
        m.borrow_mut().push(Rc::new(move || {
            if let Some(ui) = weak.upgrade() {
                l.place(&ui);
            }
        }))
    });

    // The picture, when it is made; other settings or another wallpaper.
    let timer = Rc::new(Timer::default());
    let (weak, keep) = (ui.as_weak(), timer.clone());
    let ticks = Cell::new(0u32);
    timer.start(TimerMode::Repeated, Duration::from_millis(50), move || {
        let Some(ui) = weak.upgrade() else {
            keep.stop();
            return;
        };
        let waiting = look.pending.borrow().is_some();
        if waiting {
            look.take(&ui);
        }
        ticks.set(ticks.get() + 1);
        let each = |n: u32| ticks.get() % n == 0;
        if each(20) {
            look.read(&ui);
        }
        if look.on.get() {
            look.place(&ui);
            if each(60) && !waiting {
                look.paint();
            }
        }
    });
}

impl Look {
    /// The settings, if they changed since the last time.
    fn read<T>(&self, ui: &T)
    where
        T: ComponentHandle + 'static,
        for<'a> Theme<'a>: slint::Global<'a, T>,
    {
        let time = frost::config_time();
        if self.config_time.get() == time && time.is_some() {
            return;
        }
        self.config_time.set(time);
        let c = Config::load();
        let theme = ui.global::<Theme>();
        theme.invoke_use(c.dark);
        theme.set_strength(c.frost_strength as f32 / 100.0);
        let on = c.frost || self.always;
        self.on.set(on);
        if on {
            self.paint();
        }
        // Without a picture yet the plain colour stays: nothing flashes.
        theme.set_glass(on && self.source.borrow().is_some());
    }

    /// Start making the picture if there is none for the current wallpaper.
    fn paint(&self) {
        if self.pending.borrow().is_some() {
            return;
        }
        let src = frost::source();
        if self.source.borrow().as_ref() == Some(&src) {
            return;
        }
        let (tx, rx) = channel();
        *self.pending.borrow_mut() = Some(rx);
        std::thread::spawn(move || {
            let pic = frost::make(&src);
            let buf = SharedPixelBuffer::clone_from_slice(pic.as_raw(), pic.width(), pic.height());
            let _ = tx.send((src, buf));
        });
    }

    fn take<T>(&self, ui: &T)
    where
        T: ComponentHandle + 'static,
        for<'a> Theme<'a>: slint::Global<'a, T>,
    {
        use std::sync::mpsc::TryRecvError;
        let got = self.pending.borrow().as_ref().map(|rx| rx.try_recv());
        match got {
            Some(Ok((src, buf))) => {
                *self.source.borrow_mut() = Some(src);
                let theme = ui.global::<Theme>();
                theme.set_picture(Image::from_rgb8(buf));
                self.place(ui);
                theme.set_glass(self.on.get());
            }
            Some(Err(TryRecvError::Empty)) => return,
            _ => {}
        }
        *self.pending.borrow_mut() = None;
    }

    /// Where the screen is, seen from the window.
    fn place<T>(&self, ui: &T)
    where
        T: ComponentHandle + 'static,
        for<'a> Theme<'a>: slint::Global<'a, T>,
    {
        if !self.on.get() || ui.window().is_minimized() {
            return;
        }
        let w = ui.window();
        let (pos, size, scale) = (w.position(), w.size(), w.scale_factor());
        let m = frost::monitor(pos.x + size.width as i32 / 2, pos.y + size.height as i32 / 2);
        let k = |v: i32| v as f32 / scale;
        let at = [k(m.left - pos.x), k(m.top - pos.y), k(m.right - m.left), k(m.bottom - m.top)];
        if self.placed.replace(at) == at {
            return;
        }
        let theme = ui.global::<Theme>();
        theme.set_screen_x(at[0]);
        theme.set_screen_y(at[1]);
        theme.set_screen_width(at[2]);
        theme.set_screen_height(at[3]);
    }
}

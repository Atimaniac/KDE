//! A look at what other threads have done, often only while something goes on.
//! Who finishes something calls `nudge`, and the window looks at once.

use slint::{Timer, TimerMode};
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

struct Inner {
    timer: Timer,
    look: RefCell<Box<dyn FnMut() -> bool>>,
    quick: Duration,
    slow: Duration,
}

/// It ends when this is dropped.
pub struct Pace(#[allow(dead_code)] Rc<Inner>);

thread_local!(static ALL: RefCell<Vec<Weak<Inner>>> = const { RefCell::new(Vec::new()) });

static ASKED: AtomicBool = AtomicBool::new(false);

impl Inner {
    fn round(&self) {
        // (In use: a dialog within it runs the event loop.)
        let Ok(mut look) = self.look.try_borrow_mut() else { return };
        let every = if look() { self.quick } else { self.slow };
        if self.timer.interval() != every {
            self.timer.set_interval(every);
        }
    }
}

/// `look`: does something go on? Then again after `quick`, else after `slow`.
pub fn start(quick: u64, slow: u64, look: impl FnMut() -> bool + 'static) -> Pace {
    let p = Rc::new(Inner { timer: Timer::default(), look: RefCell::new(Box::new(look)), quick: Duration::from_millis(quick), slow: Duration::from_millis(slow) });
    let w = Rc::downgrade(&p);
    p.timer.start(TimerMode::Repeated, p.quick, move || {
        if let Some(p) = w.upgrade() {
            p.round();
        }
    });
    ALL.with(|a| a.borrow_mut().push(Rc::downgrade(&p)));
    Pace(p)
}

/// Something is done: look now. From any thread.
pub fn nudge() {
    if ASKED.swap(true, Ordering::AcqRel) {
        return;
    }
    let told = slint::invoke_from_event_loop(|| {
        ASKED.store(false, Ordering::Release);
        let all: Vec<_> = ALL.with(|a| {
            a.borrow_mut().retain(|w| w.strong_count() > 0);
            a.borrow().iter().filter_map(Weak::upgrade).collect()
        });
        all.iter().for_each(|p| p.round());
    });
    if told.is_err() {
        ASKED.store(false, Ordering::Release);
    }
}

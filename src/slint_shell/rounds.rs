//! When the shell looks around. It is told when something happens (`win::pulse`) and
//! looks at once; on its own only once a second, and four times while something
//! is open. (It used to be four times a second always: a new window had to
//! wait for its icon, and an idle computer was kept awake.)

use crate::shell::win;
use slint::{Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SOON: Duration = Duration::from_millis(250);
const LATER: Duration = Duration::from_millis(1000);
/// After something happened, more may follow (a window that gets its title and its icon).
const LIVELY: Duration = Duration::from_secs(2);

struct Rounds {
    look: Box<dyn FnMut() -> bool>,
    timer: Timer,
    every: Duration,
    last: Instant,
    told: Instant,
    /// So many in a row that it was told of.
    burst: u32,
}

thread_local! {
    static ROUNDS: RefCell<Option<Rounds>> = const { RefCell::new(None) };
    /// In a round now; something was raised by it.
    static WITHIN: Cell<(bool, bool)> = const { Cell::new((false, false)) };
}

/// A round is asked for already.
static ASKED: AtomicBool = AtomicBool::new(false);

/// How long after the last round: at once, unless it goes on and on (a title that changes all the time).
fn wait(since: Duration, burst: u32) -> Duration {
    let gap = if burst > 5 { SOON } else { Duration::from_millis(16) };
    gap.saturating_sub(since)
}

fn pulse() {
    // (What a round raises itself is for the next one.)
    if WITHIN.get().0 {
        return WITHIN.set((true, true));
    }
    if !ASKED.swap(true, Ordering::AcqRel) {
        let told = slint::invoke_from_event_loop(|| {
            let t = ROUNDS.with(|r| r.try_borrow_mut().ok()?.as_mut().map(|r| {
                r.burst = if r.told.elapsed() > Duration::from_secs(1) { 0 } else { r.burst + 1 };
                r.told = Instant::now();
                wait(r.last.elapsed(), r.burst)
            }));
            Timer::single_shot(t.unwrap_or(SOON), round);
        });
        if told.is_err() {
            ASKED.store(false, Ordering::Release);
        }
    }
}

fn round() {
    ASKED.store(false, Ordering::Release);
    ROUNDS.with(|r| {
        // (Within a round: a menu that is open runs the event loop.)
        let Ok(mut r) = r.try_borrow_mut() else { return };
        let Some(r) = r.as_mut() else { return };
        WITHIN.set((true, false));
        let busy = (r.look)() | WITHIN.get().1;
        WITHIN.set((false, false));
        r.last = Instant::now();
        let every = if busy || r.told.elapsed() < LIVELY { SOON } else { LATER };
        if every != r.every {
            r.every = every;
            r.timer.set_interval(every);
        }
    });
}

/// `look`: one round; does something wait for the next one?
pub fn start(look: impl FnMut() -> bool + 'static) {
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, SOON, round);
    let now = Instant::now();
    ROUNDS.with(|r| *r.borrow_mut() = Some(Rounds { look: Box::new(look), timer, every: SOON, last: now, told: now, burst: 0 }));
    let _ = win::PULSE.set(pulse);
}

/// Before the end: what it holds goes first.
pub fn stop() {
    ROUNDS.with(|r| r.borrow_mut().take());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_once_but_not_all_the_time() {
        let ms = Duration::from_millis;
        assert_eq!(wait(ms(300), 0), ms(0));
        assert_eq!(wait(ms(6), 3), ms(10));
        assert_eq!(wait(ms(50), 6), ms(200));
    }
}

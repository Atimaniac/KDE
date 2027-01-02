//! Movement that costs next to nothing: what moves is a *picture*, drawn once and
//! handed to Windows, whose graphics card moves and fades it. Nothing is drawn
//! again for the frames between, so it is as smooth on a slow computer.
//!
//! - pop-ups come and go: a picture of them fades and slides in their place
//!   (the window itself is there from the start, unseen, and takes the keys);
//! - another theme, wallpaper or the workspaces: a picture of the screen as it was fades
//!   away over the new one.
//!
//! All of it runs on one thread, asleep while nothing moves.

use super::anim::{empty, ghost_window, Painter, Shot};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmFlush, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// From where a pop-up comes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edge {
    Top,
    Bottom,
    Nowhere,
}

const COMES: Duration = Duration::from_millis(160);
const GOES: Duration = Duration::from_millis(110);
const CROSS: Duration = Duration::from_millis(260);
/// The others get so long to take the new colours before the old picture fades.
const HOLD: Duration = Duration::from_millis(140);
/// So far does a pop-up slide, in pixels of a screen at 100%.
const SLIDE: f32 = 10.0;

/// The setting (`animations=` in config.ini).
static WANTED: AtomicBool = AtomicBool::new(true);
/// Poor ones in a row; after three this computer is left in peace.
static POOR: AtomicU8 = AtomicU8::new(0);
static SLOW: AtomicU32 = AtomicU32::new(0);

pub fn set(on: bool) {
    WANTED.store(on, Ordering::Relaxed);
    POOR.store(0, Ordering::Relaxed);
}

/// Does anything move? Not when it is turned off, here or in Windows
/// (Accessibility › Animation effects), and not where it only stutters.
pub fn on() -> bool {
    let mut windows = 1i32;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut windows as *mut i32 as *mut c_void, 0) };
    WANTED.load(Ordering::Relaxed) && windows != 0 && POOR.load(Ordering::Relaxed) < 3
}

/// (For pictures of it: `DELFIN_SLOW=10` makes all ten times as long.)
pub fn slow() -> u32 {
    if SLOW.load(Ordering::Relaxed) == 0 {
        SLOW.store(std::env::var("DELFIN_SLOW").ok().and_then(|v| v.parse().ok()).unwrap_or(1).clamp(1, 100), Ordering::Relaxed);
    }
    SLOW.load(Ordering::Relaxed)
}

/// One picture on its way.
struct Move {
    shot: SendShot,
    /// Where it ends (coming) or begins (going).
    at: [i32; 2],
    /// Away from there by so much at the unseen end.
    off: i32,
    comes: bool,
    wait: Duration,
    time: Duration,
    /// The window it stands for: shown when this is over.
    of: isize,
    /// Told once the picture is on the screen.
    ready: Option<Sender<()>>,
}

struct SendShot(Shot);
unsafe impl Send for SendShot {}

struct Running {
    m: Move,
    painter: Painter,
    ghost: HWND,
    start: Instant,
    frames: u32,
    /// How well it is seen now, 0 to 1.
    seen: f32,
    at_start: f32,
}

/// Fast at first, then it settles: 0 to 1.
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// How far from its place, how well seen, after `t` (0 to 1).
fn step(comes: bool, off: i32, t: f32) -> (i32, u8) {
    let e = if comes { ease(t) } else { 1.0 - ease(t) };
    ((off as f32 * (1.0 - e)).round() as i32, (e * 255.0).round() as u8)
}

/// The other way round: after what part of its time is it seen so well?
fn when(comes: bool, seen: f32) -> f32 {
    1.0 - (if comes { 1.0 - seen } else { seen }).clamp(0.0, 1.0).cbrt()
}

fn engine() -> &'static Sender<Move> {
    static TX: OnceLock<Sender<Move>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel();
        let _ = std::thread::Builder::new().name("delfin-motion".into()).spawn(move || unsafe { run(rx) });
        tx
    })
}

unsafe fn run(rx: Receiver<Move>) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    let mut all: Vec<Running> = Vec::new();
    loop {
        // Asleep until there is something to move.
        if all.is_empty() {
            let Ok(m) = rx.recv() else { return };
            all.extend(begin(m, None));
        }
        loop {
            match rx.try_recv() {
                Ok(m) => {
                    // The same window again, or the screen: only the new picture counts.
                    let (of, old) = (m.of, all.len());
                    // (A pop-up that turns round halfway goes on from there.)
                    let seen = all.iter().find(|r| of != 0 && r.m.of == of).map(|r| r.seen);
                    all.extend(begin(m, seen));
                    let mut i = 0;
                    all.retain(|r| {
                        i += 1;
                        let same = i <= old && r.m.of == of;
                        if same {
                            DestroyWindow(r.ghost);
                        }
                        !same
                    });
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        let mut i = 0;
        while i < all.len() {
            let r = &mut all[i];
            let gone = r.start.elapsed();
            let t = gone.saturating_sub(r.m.wait).as_secs_f32() / r.m.time.as_secs_f32();
            if t < 1.0 {
                if gone >= r.m.wait || r.m.of == 0 {
                    frame(r, t.max(0.0));
                    r.frames += (gone >= r.m.wait) as u32;
                }
                i += 1;
                continue;
            }
            let mut r = all.swap_remove(i);
            if r.m.comes {
                frame(&mut r, 1.0);
                veil(r.m.of, false);
                // (It is on the screen before its picture goes.)
                wait_frame();
            } else if r.m.of != 0 {
                veil(r.m.of, false);
            }
            DestroyWindow(r.ghost);
            // Fewer than 24 a second isn't movement.
            let whole = r.at_start == 0.0;
            let poor = whole && r.frames as f32 / r.m.time.as_secs_f32() < 24.0 && slow() == 1;
            let n = POOR.load(Ordering::Relaxed);
            if whole {
                POOR.store(if poor { n.saturating_add(1) } else { 0 }, Ordering::Relaxed);
            }
            if poor && n == 2 {
                super::shell_log("animations stutter here: no more of them until the next start");
            }
        }
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            DispatchMessageW(&msg);
        }
        if !all.is_empty() {
            wait_frame();
        }
    }
}

/// With the screen's own rhythm.
unsafe fn wait_frame() {
    let waited = Instant::now();
    if DwmFlush() != 0 || waited.elapsed() < Duration::from_millis(1) {
        std::thread::sleep(Duration::from_millis(8));
    }
}

unsafe fn begin(m: Move, seen: Option<f32>) -> Option<Running> {
    let s = &m.shot.0;
    let ghost = ghost_window(RECT { left: m.at[0], top: m.at[1], right: m.at[0] + s.w, bottom: m.at[1] + s.h });
    if ghost.is_null() {
        veil(m.of, false);
        return None;
    }
    let mut r = Running { painter: Painter::new(ghost), ghost, m, start: Instant::now(), frames: 0, seen: 0.0, at_start: 0.0 };
    let from = seen.map_or(0.0, |s| when(r.m.comes, s));
    r.at_start = from;
    frame(&mut r, from);
    ShowWindow(ghost, SW_SHOWNOACTIVATE);
    if let Some(tx) = r.m.ready.take() {
        let _ = tx.send(());
    }
    let now = Instant::now();
    r.start = now.checked_sub(r.m.time.mul_f32(from)).unwrap_or(now);
    Some(r)
}

unsafe fn frame(r: &mut Running, t: f32) {
    let (off, alpha) = step(r.m.comes, r.m.off, t);
    r.seen = alpha as f32 / 255.0;
    let (s, [x, y]) = (&r.m.shot.0, r.m.at);
    // (The panel and others put themselves on top when they change: not over this.)
    if r.m.of == 0 && !GetWindow(r.ghost, GW_HWNDPREV).is_null() {
        SetWindowPos(r.ghost, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    }
    r.painter.present(s, RECT { left: x, top: y + off, right: x + s.w, bottom: y + off + s.h }, alpha);
}

/// Seen or not, while it stays where it is, keeps the keys and is drawn.
fn veil(h: isize, on: bool) {
    if h == 0 {
        return;
    }
    unsafe {
        let v = on as i32;
        let cloaked = DwmSetWindowAttribute(h as HWND, 13 /* DWMWA_CLOAK */, &v as *const i32 as *const c_void, 4) == 0;
        if !cloaked || super::win::wine() {
            // (Wine has no cloaks: a window without any area.)
            SetWindowRgn(h as HWND, if on { CreateRectRgn(0, 0, 0, 0) } else { null_mut() }, 1);
            if !on {
                // (What was drawn without an area is lost, and some of what is drawn
                // just as it gets one: all of it once more, or it stays black.)
                std::thread::spawn(move || {
                    for wait in [40, 120] {
                        std::thread::sleep(Duration::from_millis(wait));
                        InvalidateRect(h as HWND, std::ptr::null(), 0);
                    }
                });
            }
        }
    }
}

/// The window as Slint draws it, with what is see-through.
fn picture(w: &slint::Window) -> Option<Shot> {
    let p = w.take_snapshot().ok()?;
    unsafe {
        let s = empty(p.width() as i32, p.height() as i32)?;
        let to = std::slice::from_raw_parts_mut(s.bits as *mut u32, (s.w * s.h) as usize);
        for (t, p) in to.iter_mut().zip(p.as_slice()) {
            let a = p.a as u32;
            let k = |c: u8| (c as u32 * a + 127) / 255;
            *t = if a == 255 { 0xff00_0000 | (p.r as u32) << 16 | (p.g as u32) << 8 | p.b as u32 } else { a << 24 | k(p.r) << 16 | k(p.g) << 8 | k(p.b) };
        }
        Some(s)
    }
}

fn slide(w: &slint::Window, from: Edge) -> i32 {
    let d = (SLIDE * w.scale_factor()).round() as i32;
    match from {
        Edge::Top => -d,
        Edge::Bottom => d,
        Edge::Nowhere => 0,
    }
}

/// The window `h` (0: the one with this title, Windows has yet to make it) has just
/// been shown: it comes into sight.
pub fn appear<T: slint::ComponentHandle + 'static>(ui: &T, h: isize, title: &'static str, from: Edge) {
    if !on() {
        return;
    }
    veil(h, true);
    let weak = ui.as_weak();
    // (Once Slint knows its size and what is in it.)
    slint::Timer::single_shot(Duration::ZERO, move || {
        let new = h == 0;
        let h = if new { super::win::find_window(title).filter(|h| super::win::pid_of(*h) == std::process::id()).unwrap_or(0) } else { h };
        if new {
            veil(h, true);
        }
        let sent = weak.upgrade().and_then(|ui| {
            let w = ui.window();
            let r = super::win::rect_of(h)?;
            if unsafe { IsWindowVisible(h as HWND) } == 0 {
                return None;
            }
            let s = picture(w).filter(|s| (s.w, s.h) == (r[2] - r[0], r[3] - r[1]))?;
            let m = Move { shot: SendShot(s), at: [r[0], r[1]], off: slide(w, from), comes: true, wait: Duration::ZERO, time: COMES * slow(), of: h, ready: None };
            engine().send(m).ok()
        });
        if sent.is_none() {
            veil(h, false);
        }
    });
}

/// The window is about to be hidden: a picture of it goes in its place.
pub fn vanish(w: &slint::Window, h: isize, to: Edge) {
    if h == 0 || !on() || unsafe { IsWindowVisible(h as HWND) } == 0 {
        return;
    }
    let Some(r) = super::win::rect_of(h) else { return };
    let Some(s) = picture(w).filter(|s| (s.w, s.h) == (r[2] - r[0], r[3] - r[1])) else { return };
    let (tx, rx) = channel();
    let m = Move { shot: SendShot(s), at: [r[0], r[1]], off: slide(w, to), comes: false, wait: Duration::ZERO, time: GOES * slow(), of: h, ready: Some(tx) };
    if engine().send(m).is_ok() {
        // So that there is no moment without either.
        let _ = rx.recv_timeout(Duration::from_millis(40));
    }
}

/// Change what is on the screen, and let the old picture fade away over it.
/// Without a monitor: everywhere, and other programs of Delfin's get time to follow.
pub fn cross<R>(on_monitor: Option<[i32; 4]>, change: impl FnOnce() -> R) -> R {
    if on() {
        unsafe { before(on_monitor) };
    }
    change()
}

unsafe fn before(monitor: Option<[i32; 4]>) {
    let r = monitor.unwrap_or_else(|| {
        let [x, y, w, h] = [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|i| GetSystemMetrics(i));
        [x, y, x + w, y + h]
    });
    let Some(s) = empty(r[2] - r[0], r[3] - r[1]) else { return };
    let screen = GetDC(null_mut());
    let ok = BitBlt(s.dc, 0, 0, s.w, s.h, screen, r[0], r[1], SRCCOPY | CAPTUREBLT) != 0;
    ReleaseDC(null_mut(), screen);
    GdiFlush();
    if !ok {
        return;
    }
    for p in std::slice::from_raw_parts_mut(s.bits as *mut u32, (s.w * s.h) as usize) {
        *p |= 0xff00_0000;
    }
    let (wait, time) = if monitor.is_some() { (Duration::from_millis(20), COMES) } else { (HOLD, CROSS) };
    let (tx, rx) = channel();
    if engine().send(Move { shot: SendShot(s), at: [r[0], r[1]], off: 0, comes: false, wait, time: time * slow(), of: 0, ready: Some(tx) }).is_ok() {
        let _ = rx.recv_timeout(Duration::from_millis(120));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_and_goes() {
        assert_eq!((step(true, -10, 0.0), step(true, -10, 1.0)), ((-10, 0), (0, 255)));
        assert_eq!((step(false, 10, 0.0), step(false, 10, 1.0)), ((0, 255), (10, 0)));
        for comes in [true, false] {
            for s in [0.0, 0.3, 0.8, 1.0] {
                assert!((step(comes, 0, when(comes, s)).1 as f32 / 255.0 - s).abs() < 0.01);
            }
        }
        let mut last = 0;
        for i in 0..=20 {
            let a = step(true, 0, i as f32 / 20.0).1;
            assert!(a >= last);
            last = a;
        }
        assert!(step(true, 0, 0.5).1 > 200, "most of it at once");
    }
}

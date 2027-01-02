//! COSMIC's magnifier and colour filters for the whole screen: Win+= and Win+-,
//! or the wheel with the Windows key held. The picture is enlarged by Windows
//! (its Magnification API), around the pointer, which stays where it is.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// In percent. Each step is half of the real size, as in COSMIC.
static LEVEL: AtomicI32 = AtomicI32::new(100);
const STEP: i32 = 50;
const MOST: i32 = 1000;
/// 0 none, 1 inverted, 2 grey; for eyes that see 3 green, 4 red, 5 blue less.
static EFFECT: AtomicU8 = AtomicU8::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn level() -> i32 {
    LEVEL.load(Ordering::Relaxed)
}

pub fn effect() -> u8 {
    EFFECT.load(Ordering::Relaxed)
}

pub fn step(by: i32) {
    set(level() + by.signum() * STEP);
}

pub fn set(percent: i32) {
    LEVEL.store(percent.clamp(100, MOST), Ordering::Relaxed);
    start();
}

pub fn set_effect(e: u8) {
    EFFECT.store(e, Ordering::Relaxed);
    start();
}

fn idle() -> bool {
    level() == 100 && effect() == 0
}

fn start() {
    if idle() || RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new().name("delfin-zoom".into()).spawn(|| {
        let ok = unsafe { run() };
        RUNNING.store(false, Ordering::Release);
        if !ok {
            // Not to be had (an old or cut-down Windows): its own magnifier.
            super::shell_log("zoom: no Magnification API");
            if level() > 100 {
                let _ = std::process::Command::new("cmd.exe").args(["/c", "start", "", "magnify.exe"]).spawn();
            }
            LEVEL.store(100, Ordering::Relaxed);
            EFFECT.store(0, Ordering::Relaxed);
        } else {
            start(); // asked for again just as it ended
        }
    });
}

/// What is shown at the top left: what the pointer is on stays under it.
fn origin(pointer: i32, from: i32, level: f32) -> i32 {
    from + ((pointer - from) as f32 * (1.0 - 1.0 / level)).round() as i32
}

/// Colours in, colours out (red, green, blue, alpha, one).
fn matrix(effect: u8) -> [f32; 25] {
    let mut m = [0.0; 25];
    (0..5).for_each(|i| m[i * 6] = 1.0);
    match effect {
        1 => (0..3).for_each(|i| {
            m[i * 6] = -1.0;
            m[20 + i] = 1.0;
        }),
        2 => [0.299, 0.587, 0.114].iter().enumerate().for_each(|(i, v)| m[i * 5..i * 5 + 3].fill(*v)),
        // What such eyes don't tell apart is moved to the colours they see
        // (after Fidaner, Lin and Ozguven; rounded).
        3 | 4 => {
            m[0] = if effect == 4 { 1.0 } else { 0.7 };
            m[1] = if effect == 4 { 0.57 } else { 0.0 };
            m[2] = if effect == 4 { 0.56 } else { 0.3 };
            m[5] = if effect == 4 { 0.0 } else { 0.3 };
            m[6] = if effect == 4 { 0.43 } else { 1.0 };
            m[7] = if effect == 4 { -0.56 } else { -0.3 };
        }
        5 => {
            m[5] = 0.3;
            m[6] = 0.7;
            m[10] = -0.3;
            m[11] = 0.3;
        }
        _ => {}
    }
    m
}

unsafe fn run() -> bool {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    // (Wine has the names of these functions only: calling one ends the program.)
    let wine = GetProcAddress(LoadLibraryW(super::win::wide("ntdll.dll").as_ptr()), c"wine_get_version".as_ptr() as *const u8).is_some();
    let dll = LoadLibraryW(super::win::wide("magnification.dll").as_ptr());
    if dll.is_null() || wine {
        return false;
    }
    let f = |name: &[u8]| GetProcAddress(dll, name.as_ptr());
    let (Some(init), Some(end), Some(transform), Some(colour)) =
        (f(b"MagInitialize\0"), f(b"MagUninitialize\0"), f(b"MagSetFullscreenTransform\0"), f(b"MagSetFullscreenColorEffect\0"))
    else {
        return false;
    };
    let init: unsafe extern "system" fn() -> i32 = std::mem::transmute(init);
    let end: unsafe extern "system" fn() -> i32 = std::mem::transmute(end);
    let transform: unsafe extern "system" fn(f32, i32, i32) -> i32 = std::mem::transmute(transform);
    let colour: unsafe extern "system" fn(*const c_void) -> i32 = std::mem::transmute(colour);
    if init() == 0 {
        return false;
    }
    let (left, top) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
    let mut from = (1.0f32, Instant::now());
    let mut to = 1.0f32;
    let mut drawn = (1.0f32, 0, 0);
    let mut shown = 0u8;
    let mut ok = true;
    loop {
        let want = level() as f32 / 100.0;
        // 200 ms from one size to the next.
        let now = from.0 + (to - from.0) * super::tiling::ease_in_out((from.1.elapsed().as_secs_f32() / 0.2).min(1.0));
        if want != to {
            from = (now, Instant::now());
            to = want;
        }
        let e = effect();
        if e != shown {
            ok &= colour(matrix(e).as_ptr() as *const c_void) != 0;
            shown = e;
        }
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        let next = (now, origin(p.x, left, now), origin(p.y, top, now));
        if next != drawn {
            ok &= transform(next.0, next.1, next.2) != 0;
            drawn = next;
        }
        if !ok || now == 1.0 && idle() {
            break;
        }
        std::thread::sleep(Duration::from_millis(if now > 1.0 || to > 1.0 { 8 } else { 200 }));
    }
    end();
    ok
}

/// The size and colours are the program's, not Windows': they end with it.
pub fn stop() {
    LEVEL.store(100, Ordering::Relaxed);
    EFFECT.store(0, Ordering::Relaxed);
    for _ in 0..50 {
        if !RUNNING.load(Ordering::Acquire) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_under_the_pointer() {
        for level in [1.0, 1.5, 4.0] {
            for p in [-1920, -500, 0, 960, 1919] {
                let o = origin(p, -1920, level);
                // Where the pointer's spot of the picture is drawn.
                let at = -1920.0 + (p - o) as f32 * level;
                assert!((at - p as f32).abs() <= level, "{p} {level}: {at}");
            }
        }
        assert_eq!(origin(1919, 0, 1.0), 0);
    }

    #[test]
    fn filters() {
        let out = |m: [f32; 25], c: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| (0..3).map(|k| c[k] * m[k * 5 + i]).sum::<f32>() + m[20 + i]) };
        assert_eq!(out(matrix(0), [0.2, 0.5, 1.0]), [0.2, 0.5, 1.0]);
        assert_eq!(out(matrix(1), [0.0, 0.5, 1.0]), [1.0, 0.5, 0.0]);
        // White and black stay what they are with every filter for weak colours.
        for e in 3..6 {
            assert!(out(matrix(e), [1.0, 1.0, 1.0]).iter().all(|v| (v - 1.0).abs() < 0.02), "{e}: {:?}", out(matrix(e), [1.0; 3]));
            assert!(out(matrix(e), [0.0; 3]).iter().all(|v| v.abs() < 0.02));
        }
        let g = out(matrix(2), [1.0, 0.0, 0.0]);
        assert!(g[0] == g[1] && g[1] == g[2] && (g[0] - 0.299).abs() < 1e-6);
    }
}

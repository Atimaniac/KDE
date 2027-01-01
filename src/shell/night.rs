//! Night light: warmer colours in the evening. Windows' own belongs to Explorer.
//!
//! The graphics card does it on the way to the screen (its table of colours),
//! so it costs no time at all, in games either. Screens in HDR mode ignore it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

type Ramp = [[u16; 256]; 3];

#[link(name = "gdi32")]
extern "system" {
    fn GetDeviceGammaRamp(dc: *mut c_void, ramp: *mut Ramp) -> i32;
    fn SetDeviceGammaRamp(dc: *mut c_void, ramp: *const Ramp) -> i32;
}

/// How warm it should be: 0 (as it is) to 100.
static WARM: AtomicU8 = AtomicU8::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Is it night, from `from` to `to` (minutes of the day)?
pub fn is_night(now: u16, from: u16, to: u16) -> bool {
    if from <= to { (from..to).contains(&now) } else { now >= from || now < to }
}

/// How much of red, green and blue is left: from the white of day (6500 K) down to 2700 K.
fn left(warm: f32) -> [f32; 3] {
    let t = (6500.0 - 38.0 * warm) / 100.0;
    // (The usual approximation of a glowing body's colour.)
    let g = (99.470_8 * t.ln() - 161.119_57) / 255.0;
    let b = (138.517_73 * (t - 10.0).ln() - 305.044_8) / 255.0;
    if warm <= 0.0 { [1.0; 3] } else { [1.0, g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)] }
}

fn plain() -> Ramp {
    [std::array::from_fn(|i| (i * 257) as u16); 3]
}

fn warmer(base: &Ramp, warm: f32) -> Ramp {
    let l = left(warm);
    std::array::from_fn(|c| std::array::from_fn(|i| (base[c][i] as f32 * l[c]).round() as u16))
}

pub fn set(warm: u8) {
    WARM.store(warm.min(100), Ordering::Relaxed);
    if warm > 0 && !RUNNING.swap(true, Ordering::AcqRel) {
        let started = std::thread::Builder::new().name("delfin-night".into()).spawn(|| unsafe {
            run();
            RUNNING.store(false, Ordering::Release);
        });
        if started.is_err() {
            RUNNING.store(false, Ordering::Release);
        }
    }
}

/// Before the shell ends: the colours of day.
pub fn stop() {
    set(0);
    for _ in 0..100 {
        if !RUNNING.load(Ordering::Acquire) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The screens by name, each with its colours before.
unsafe fn screens() -> Vec<(Vec<u16>, Ramp)> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW};
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> i32 {
        let mut i: MONITORINFOEXW = std::mem::zeroed();
        i.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(m, &mut i as *mut _ as *mut _) != 0 {
            (*(l as *mut Vec<Vec<u16>>)).push(i.szDevice.to_vec());
        }
        1
    }
    let mut names: Vec<Vec<u16>> = Vec::new();
    EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each), &mut names as *mut _ as LPARAM);
    names
        .into_iter()
        .map(|n| {
            let mut r = plain();
            let ok = on_screen(&n, |dc| GetDeviceGammaRamp(dc, &mut r));
            // (Much less blue than red: left over from a shell that crashed.)
            let ours = (r[2][255] as u32) * 20 < (r[0][255] as u32) * 19;
            (n, if ok && !ours { r } else { plain() })
        })
        .collect()
}

unsafe fn on_screen(name: &[u16], f: impl FnOnce(*mut c_void) -> i32) -> bool {
    use windows_sys::Win32::Graphics::Gdi::{CreateDCW, DeleteDC};
    let dc = CreateDCW(name.as_ptr(), name.as_ptr(), std::ptr::null(), std::ptr::null());
    if dc.is_null() {
        return false;
    }
    let ok = f(dc as *mut c_void) != 0;
    DeleteDC(dc);
    ok
}

unsafe fn run() {
    let (mut all, mut now, mut said, mut still) = (screens(), 0.0f32, false, 0);
    loop {
        let want = WARM.load(Ordering::Relaxed) as f32;
        if now == want {
            if want == 0.0 {
                return;
            }
            still += 1;
            std::thread::sleep(Duration::from_millis(250));
            // Games, drivers and waking up put the colours back: every ten seconds again.
            if still % 40 != 0 {
                continue;
            }
            let names = screens();
            if names.iter().map(|n| &n.0).ne(all.iter().map(|n| &n.0)) {
                all = names;
            }
        } else {
            // Not at a stroke: the eye shouldn't notice.
            now = if (want - now).abs() < 2.0 { want } else { now + 2.0 * (want - now).signum() };
            std::thread::sleep(Duration::from_millis(20));
        }
        for (name, base) in &all {
            // (Windows refuses what strays too far from usual: then less of it.)
            let ok = [1.0, 0.75, 0.5].iter().any(|k| {
                let r = warmer(base, now * k);
                on_screen(name, |dc| SetDeviceGammaRamp(dc, &r))
            });
            if !ok && !said {
                said = true;
                super::shell_log("night light: the graphics driver refuses it");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_midnight() {
        assert!(is_night(23 * 60, 1200, 420) && is_night(60, 1200, 420) && !is_night(720, 1200, 420) && !is_night(420, 1200, 420));
        assert!(is_night(600, 540, 660) && !is_night(660, 540, 660));
    }

    #[test]
    fn warmer_is_less_blue() {
        assert_eq!(warmer(&plain(), 0.0), plain());
        let (a, b) = (left(40.0), left(100.0));
        assert!(a[0] == 1.0 && a[1] > a[2] && b[2] < a[2] && b[1] < a[1]);
        assert!(left(1.0)[2] > 0.95 && b[2] > 0.25);
    }
}

//! Two things COSMIC does with the pointer: shaken, it becomes large for a
//! moment, to be found; over a full-screen window it goes away when it rests.
//!
//! Windows has nothing for either, so the system's pointers are exchanged
//! (`SetSystemCursor`) and read anew afterwards. Nobody tells us that the mouse
//! moves without seeing every movement, which costs time; so this looks where
//! it is, five times a second while it rests and often while it moves. Only
//! while the pointer is hidden there is a hook: then nothing moves, and the
//! first movement has to bring it back at once.

use std::collections::VecDeque;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static SHAKE: AtomicBool = AtomicBool::new(true);
static HIDE: AtomicBool = AtomicBool::new(true);
/// The thread, once it runs.
static THREAD: AtomicU32 = AtomicU32::new(0);

// COSMIC's numbers (cosmic-comp, backend/render/cursor.rs).
const INTERVAL: Duration = Duration::from_millis(1000);
const SENSITIVITY: f64 = 4.0;
const DIAGONAL: f64 = 100.0;
const HOLD: Duration = Duration::from_millis(2000);
const GROWS: Duration = Duration::from_millis(200);
const RESTS: Duration = Duration::from_secs(3);

/// Where the pointer turned, for the last second.
#[derive(Default)]
struct Path(VecDeque<(f64, f64, Instant)>);

impl Path {
    /// It is there now. True: that was a shake.
    fn to(&mut self, x: f64, y: f64, now: Instant) -> bool {
        while self.0.front().is_some_and(|p| now.duration_since(p.2) >= INTERVAL) {
            self.0.pop_front();
        }
        let same = |a: f64, b: f64| a >= -1.0 && b >= -1.0 || a <= 1.0 && b <= 1.0;
        let n = self.0.len();
        let goes_on = n >= 2 && {
            let (a, b) = (self.0[n - 2], self.0[n - 1]);
            same(b.0 - a.0, x - b.0) && same(b.1 - a.1, y - b.1)
        };
        if goes_on {
            self.0[n - 1] = (x, y, now);
        } else if self.0.back().is_none_or(|p| (p.0, p.1) != (x, y)) {
            self.0.push_back((x, y, now));
        }
        let (mut long, mut b) = (0.0, [f64::MAX, f64::MAX, f64::MIN, f64::MIN]);
        for (i, p) in self.0.iter().enumerate() {
            b = [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)];
            if i > 0 {
                long += (p.0 - self.0[i - 1].0).hypot(p.1 - self.0[i - 1].1);
            }
        }
        let across = (b[2] - b[0]).hypot(b[3] - b[1]);
        let shaken = self.0.len() > 2 && across >= DIAGONAL && long / across > SENSITIVITY;
        if shaken {
            self.0.clear();
        }
        shaken
    }
}

/// As the settings say; the thread starts with the first thing it is needed for.
pub fn set(shake: bool, hide: bool) {
    SHAKE.store(shake, Ordering::Relaxed);
    HIDE.store(hide, Ordering::Relaxed);
    static ONCE: std::sync::Once = std::sync::Once::new();
    if shake || hide {
        ONCE.call_once(|| {
            let _ = std::thread::Builder::new().name("delfin-pointer".into()).stack_size(256 * 1024).spawn(|| unsafe { run() });
        });
    }
}

/// The user's pointers again.
pub fn restore() {
    unsafe { SystemParametersInfoW(0x0057 /* SPI_SETCURSORS */, 0, null_mut(), 0) };
}

/// The arrow, the one for text, the hand.
const SHAPES: [(u32, windows_sys::core::PCWSTR); 3] = [(32512, IDC_ARROW), (32513, IDC_IBEAM), (32649, IDC_HAND)];

/// The pointers as they were, and how large they are.
struct Usual(Vec<(u32, HCURSOR)>, i32);

impl Usual {
    unsafe fn read() -> Usual {
        let all = SHAPES.iter().map(|(id, name)| (*id, CopyImage(LoadCursorW(null_mut(), *name), IMAGE_CURSOR, 0, 0, 0))).filter(|c| !c.1.is_null()).collect();
        Usual(all, GetSystemMetrics(SM_CXCURSOR).max(16))
    }

    /// `k` times as large.
    unsafe fn large(&self, k: f32) {
        let n = ((self.1 as f32 * k) as i32).min(256);
        for (id, c) in &self.0 {
            // (From the file it comes from, where there is a larger one in it.)
            let mut big = CopyImage(*c, IMAGE_CURSOR, n, n, LR_COPYFROMRESOURCE);
            if big.is_null() {
                big = CopyImage(*c, IMAGE_CURSOR, n, n, 0);
            }
            if !big.is_null() {
                // (It belongs to Windows from now on.)
                SetSystemCursor(big, *id);
            }
        }
    }
}

impl Drop for Usual {
    fn drop(&mut self) {
        for c in &self.0 {
            unsafe { DestroyCursor(c.1) };
        }
    }
}

unsafe fn hide() {
    let (and, xor) = ([0xffu8; 128], [0u8; 128]);
    for id in [32512u32, 32513, 32649, 32514, 32515, 32650] {
        let c = CreateCursor(null_mut(), 0, 0, 32, 32, and.as_ptr() as _, xor.as_ptr() as _);
        if !c.is_null() {
            SetSystemCursor(c, id);
        }
    }
}

/// Is what is in front as large as its screen, and another program's?
unsafe fn full_screen() -> bool {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    let h = GetForegroundWindow();
    if h.is_null() || super::win::pid_of(h as isize) == std::process::id() || GetWindowLongPtrW(h, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION {
        return false;
    }
    let mut class = [0u16; 16];
    let n = GetClassNameW(h, class.as_mut_ptr(), 16).max(0) as usize;
    if ["Progman", "WorkerW"].iter().any(|c| c.encode_utf16().eq(class[..n].iter().copied())) {
        return false;
    }
    let mut m: MONITORINFO = std::mem::zeroed();
    m.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let Some(r) = super::win::rect_of(h as isize) else { return false };
    GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m) != 0 && {
        let s = m.rcMonitor;
        r[0] <= s.left && r[1] <= s.top && r[2] >= s.right && r[3] >= s.bottom
    }
}

unsafe extern "system" fn moved(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        PostThreadMessageW(THREAD.load(Ordering::Relaxed), WM_APP, 0, 0);
    }
    CallNextHookEx(null_mut(), code, w, l)
}

/// Until something of the mouse happens.
unsafe fn wait_for_mouse() {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(moved), GetModuleHandleW(std::ptr::null()), 0);
    // (Another window in front, or no hook: a look now and then.)
    let timer = SetTimer(null_mut(), 0, 1000, None);
    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        if msg.message == WM_APP || msg.message == WM_TIMER && (hook.is_null() || !full_screen()) {
            break;
        }
        if msg.message != WM_TIMER {
            DispatchMessageW(&msg);
        }
    }
    KillTimer(null_mut(), timer);
    if !hook.is_null() {
        UnhookWindowsHookEx(hook);
    }
    while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {}
}

unsafe fn run() {
    THREAD.store(windows_sys::Win32::System::Threading::GetCurrentThreadId(), Ordering::Relaxed);
    // (Should Delfin have ended while they were large.)
    restore();
    let mut path = Path::default();
    let mut was = POINT { x: 0, y: 0 };
    let mut moved_at = Instant::now();
    loop {
        let mut p = POINT { x: 0, y: 0 };
        let now = Instant::now();
        let seen = GetCursorPos(&mut p) != 0;
        if seen && (p.x, p.y) != (was.x, was.y) {
            (was, moved_at) = (p, now);
            if SHAKE.load(Ordering::Relaxed) && path.to(p.x as f64, p.y as f64, now) {
                shaken(&mut path);
                moved_at = Instant::now();
                continue;
            }
        }
        let rests = now.duration_since(moved_at);
        if seen && rests >= RESTS && HIDE.load(Ordering::Relaxed) && GetAsyncKeyState(1) >= 0 && full_screen() {
            hide();
            wait_for_mouse();
            restore();
            moved_at = Instant::now();
            continue;
        }
        std::thread::sleep(Duration::from_millis(if rests < Duration::from_millis(400) { 24 } else { 200 }));
    }
}

/// It grows, more with every further shake, and after two seconds becomes small again.
unsafe fn shaken(path: &mut Path) {
    let usual = Usual::read();
    let (mut from, mut size, mut to, mut start, mut until) = (1.0f32, 1.0f32, 2.5f32, Instant::now(), Instant::now() + HOLD);
    let mut drawn = 0.0;
    loop {
        let now = Instant::now();
        let t = (now.duration_since(start).as_secs_f32() / GROWS.as_secs_f32()).min(1.0);
        size = if t < 1.0 { from + (to - from) * super::tiling::ease_in_out(t) } else { to.max(size.min(to)) };
        if (size - drawn).abs() > 0.05 {
            drawn = size;
            usual.large(size);
        }
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        if to > 1.0 && path.to(p.x as f64, p.y as f64, now) {
            (from, to, start, until) = (size, (to + 1.0).min(6.0), now, now + HOLD);
        }
        if to > 1.0 && now >= until {
            (from, to, start) = (size, 1.0, now);
        } else if to <= 1.0 && t >= 1.0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(24));
    }
    restore();
}

#[link(name = "user32")]
extern "system" {
    fn GetAsyncKeyState(key: i32) -> i16;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(points: impl Iterator<Item = (f64, f64)>, ms: u64) -> bool {
        let (mut p, start) = (Path::default(), Instant::now());
        points.enumerate().any(|(i, (x, y))| p.to(x, y, start + Duration::from_millis(ms * i as u64)))
    }

    #[test]
    fn a_shake_is_no_ordinary_movement() {
        let there_and_back = |i: i32| ((if i / 4 % 2 == 0 { i % 4 } else { 4 - i % 4 } * 50) as f64, 300.0);
        assert!(walk((0..40).map(there_and_back), 20), "five times to and fro in 0.8 s");
        assert!(!walk((0..40).map(there_and_back), 80), "too slow");
        assert!(!walk((0..40).map(|i| (i as f64 * 40.0, 300.0 + (i % 2) as f64)), 20), "straight on");
        assert!(!walk((0..40).map(|i| ((i % 2) as f64 * 20.0, 300.0)), 20), "a trembling hand");
        assert!(!walk((0..30).map(|i| { let a = i as f64 / 30.0 * 6.28; (200.0 * a.cos(), 200.0 * a.sin()) }), 20), "once around");
    }
}

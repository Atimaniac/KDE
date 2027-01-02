//! `delfin.exe --osk`: types into the window in front, which stays in front. A
//! second start closes the first.

use crate::i18n::tr;
use crate::shell::win;
use crate::ui::{OnScreenKeyboard, OskKey};
use slint::{ComponentHandle, ModelRc, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

/// A key: its scan code, with 0x100 for the extended ones; 0: none.
struct Key {
    code: u16,
    vk: u16,
    /// What stands on it; "": what the layout says.
    name: &'static str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

const SHIFT: u16 = 0x2A;
const CAPS: u16 = 0x3A;
const CTRL: u16 = 0x1D;
const WIN: u16 = 0x15B;
const ALT: u16 = 0x38;
const ALTGR: u16 = 0x138;
/// Those wait for the next key.
const WAITING: [u16; 5] = [SHIFT, CTRL, WIN, ALT, ALTGR];

fn keys() -> Vec<Key> {
    let mut v = Vec::new();
    let (mut x, mut y) = (0.0, 0.0);
    let mut put = |code: u16, vk: u16, name: &'static str, w: f32, h: f32| {
        v.push(Key { code, vk, name, x, y, w, h });
        x += w;
        if x > 14.99 {
            (x, y) = (0.0, y + h);
        }
    };
    const F: [&str; 12] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];
    put(0x01, VK_ESCAPE, "Esc", 1.0, 0.75);
    for (i, n) in F.iter().enumerate() {
        put(if i < 10 { 0x3B + i as u16 } else { 0x57 + i as u16 - 10 }, VK_F1 + i as u16, n, 1.0, 0.75);
    }
    put(0x152, VK_INSERT, "Ins", 1.0, 0.75);
    put(0x153, VK_DELETE, "Del", 1.0, 0.75);
    put(0x29, 0, "", 1.0, 1.0);
    (0x02..=0x0D).for_each(|c| put(c, 0, "", 1.0, 1.0));
    put(0x0E, VK_BACK, "Backspace", 2.0, 1.0);
    put(0x0F, VK_TAB, "Tab", 1.5, 1.0);
    (0x10..=0x1B).for_each(|c| put(c, 0, "", 1.0, 1.0));
    put(0x2B, 0, "", 1.5, 1.0);
    put(CAPS, VK_CAPITAL, "Caps", 1.75, 1.0);
    (0x1E..=0x28).for_each(|c| put(c, 0, "", 1.0, 1.0));
    put(0x1C, VK_RETURN, "Enter", 2.25, 1.0);
    put(SHIFT, VK_LSHIFT, "Shift", 2.0, 1.0);
    (0x2C..=0x35).for_each(|c| put(c, 0, "", 1.0, 1.0));
    put(0x149, VK_PRIOR, "PgUp", 1.0, 1.0);
    put(0x148, VK_UP, "↑", 1.0, 1.0);
    put(0x151, VK_NEXT, "PgDn", 1.0, 1.0);
    put(CTRL, VK_LCONTROL, "Ctrl", 1.25, 1.0);
    put(WIN, VK_LWIN, "Win", 1.25, 1.0);
    put(ALT, VK_LMENU, "Alt", 1.25, 1.0);
    put(0x39, VK_SPACE, " ", 5.0, 1.0);
    put(ALTGR, VK_RMENU, "AltGr", 1.25, 1.0);
    put(0x147, VK_HOME, "Home", 1.0, 1.0);
    put(0x14F, VK_END, "End", 1.0, 1.0);
    put(0x14B, VK_LEFT, "←", 1.0, 1.0);
    put(0x150, VK_DOWN, "↓", 1.0, 1.0);
    put(0x14D, VK_RIGHT, "→", 1.0, 1.0);
    v
}

/// What a key gives in a layout.
fn gives(code: u16, layout: HKL, shift: bool, caps: bool, altgr: bool) -> String {
    unsafe {
        let vk = MapVirtualKeyExW(code as u32, MAPVK_VSC_TO_VK, layout);
        let mut held = [0u8; 256];
        held[VK_SHIFT as usize] = (shift as u8) << 7;
        held[VK_CAPITAL as usize] = caps as u8;
        if altgr {
            (held[VK_CONTROL as usize], held[VK_MENU as usize]) = (0x80, 0x80);
        }
        let mut b = [0u16; 8];
        // (4: the state of the keyboard stays as it is. Below 0: an accent that waits for a letter.)
        let n = ToUnicodeEx(vk, code as u32, held.as_ptr(), b.as_mut_ptr(), 8, 4, layout);
        String::from_utf16_lossy(&b[..(n.unsigned_abs() as usize).min(8)]).chars().filter(|c| !c.is_control()).collect()
    }
}

fn layout_in_front() -> HKL {
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
        GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut()))
    }
}

fn event(code: u16, vk: u16, up: bool) -> INPUT {
    let flags = if code & 0x100 != 0 { KEYEVENTF_EXTENDEDKEY } else { 0 } | if up { KEYEVENTF_KEYUP } else { 0 };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: code & 0xff, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// A key with those that are held: all down, all up again.
fn strokes(key: (u16, u16), held: &[(u16, u16)]) -> Vec<INPUT> {
    let mut v: Vec<INPUT> = held.iter().map(|k| event(k.0, k.1, false)).collect();
    v.extend([event(key.0, key.1, false), event(key.0, key.1, true)]);
    v.extend(held.iter().rev().map(|k| event(k.0, k.1, true)));
    v
}

struct Osk {
    keys: Vec<Key>,
    rows: Rc<VecModel<OskKey>>,
    held: Vec<u16>,
    layout: HKL,
    caps: bool,
    /// The key that is down, again and again.
    again: Timer,
}

impl Osk {
    fn show(&mut self) {
        let on = |c| self.held.contains(&c);
        let (shift, altgr) = (on(SHIFT), on(ALTGR));
        let rows = self
            .keys
            .iter()
            .map(|k| {
                let plain = k.name.is_empty();
                let text = if plain { gives(k.code, self.layout, shift, self.caps, altgr) } else { k.name.to_string() };
                let alt = if plain && !altgr { gives(k.code, self.layout, shift, self.caps, true) } else { String::new() };
                OskKey { x: k.x, y: k.y, w: k.w, h: k.h, text: text.into(), alt: alt.into(), plain: plain || k.code == 0x39, on: on(k.code) || k.code == CAPS && self.caps }
            })
            .collect();
        crate::ui::sync_rows(&self.rows, rows);
    }

    fn vk(&self, k: &Key) -> u16 {
        if k.vk != 0 { k.vk } else { unsafe { MapVirtualKeyExW(k.code as u32, MAPVK_VSC_TO_VK, self.layout) as u16 } }
    }

    fn press(&mut self, i: usize) -> bool {
        let Some(k) = self.keys.get(i) else { return false };
        let code = k.code;
        if WAITING.contains(&code) {
            if let Some(at) = self.held.iter().position(|h| *h == code) {
                self.held.remove(at);
                // (A second time: the key alone. So the Windows key opens the launcher.)
                if code == WIN || code == ALT {
                    self.send((code, if code == WIN { VK_LWIN } else { VK_LMENU }), &[]);
                }
            } else {
                self.held.push(code);
            }
            self.show();
            return false;
        }
        let key = (code, self.vk(k));
        let mut held: Vec<(u16, u16)> = Vec::new();
        for h in &self.held {
            match *h {
                // (As the key itself does it.)
                ALTGR => held.extend([(CTRL, VK_LCONTROL), (ALTGR, VK_RMENU)]),
                c => held.extend(self.keys.iter().find(|k| k.code == c).map(|k| (c, k.vk))),
            }
        }
        self.send(key, &held);
        if code == CAPS {
            self.caps = !self.caps;
        }
        if !self.held.is_empty() || code == CAPS {
            self.held.clear();
            self.show();
            // (With Ctrl or Alt: once.)
            return held.is_empty() && code != CAPS;
        }
        true
    }

    fn send(&self, key: (u16, u16), held: &[(u16, u16)]) {
        let v = strokes(key, held);
        unsafe { SendInput(v.len() as u32, v.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
    }

    fn look(&mut self) {
        let (l, c) = (layout_in_front(), unsafe { GetKeyState(VK_CAPITAL as i32) } & 1 != 0);
        if (l, c) != (self.layout, self.caps) {
            (self.layout, self.caps) = (l, c);
            self.show();
        }
    }
}

/// Another one that is open.
fn open_one(title: &str) -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowExW;
    let t = win::wide(title);
    let me = std::env::current_exe().ok()?;
    let mut h = std::ptr::null_mut();
    loop {
        h = unsafe { FindWindowExW(std::ptr::null_mut(), h, std::ptr::null(), t.as_ptr()) };
        if h.is_null() {
            return None;
        }
        if win::window_exe(h as isize).is_some_and(|p| p.file_name() == me.file_name()) {
            return Some(h as isize);
        }
    }
}

/// Open it, or close the one that is open.
pub fn toggle() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--osk").spawn();
    }
}

pub fn run() -> Result<(), slint::PlatformError> {
    let title = tr("On-screen keyboard");
    if let Some(h) = open_one(title) {
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(h as _, 0x10 /* WM_CLOSE */, 0, 0) };
        return Ok(());
    }
    // What is typed into: this window mustn't take its place.
    // (Opened from the panel, that one is in front now: then the program below it.)
    let all = win::task_windows(std::process::id());
    let now = win::foreground();
    let front = if all.iter().any(|w| w.hwnd == now) { now } else { all.iter().find(|w| !w.minimized).map_or(0, |w| w.hwnd) };
    let ui = OnScreenKeyboard::new()?;
    ui.set_window_title(title.into());
    let keys = keys();
    let rows = Rc::new(VecModel::default());
    ui.set_keys(ModelRc::from(rows.clone()));
    let high = keys.iter().map(|k| k.y + k.h).fold(0.0, f32::max);
    let osk = Rc::new(RefCell::new(Osk { keys, rows, held: Vec::new(), layout: layout_in_front(), caps: false, again: Timer::default() }));
    osk.borrow_mut().look();
    osk.borrow_mut().show();

    let s = ui.window().scale_factor();
    let (sw, sh) = win::screen_px();
    let unit = (sw as f32 / s * 0.62 / 15.0).clamp(36.0, 62.0).round();
    ui.set_unit(unit);
    let (w, h) = (15.0 * unit + 16.0, high * unit + 42.0);
    ui.window().set_size(slint::LogicalSize::new(w, h));
    ui.window().set_position(slint::PhysicalPosition::new((sw - (w * s) as i32) / 2, sh - ((h + 96.0) * s) as i32));

    let o = osk.clone();
    ui.on_down(move |i| {
        let i = i.max(0) as usize;
        if !o.borrow_mut().press(i) {
            return;
        }
        let again = o.clone();
        o.borrow().again.start(TimerMode::SingleShot, Duration::from_millis(450), move || {
            let more = again.clone();
            again.borrow().again.start(TimerMode::Repeated, Duration::from_millis(40), move || {
                more.borrow_mut().press(i);
            });
        });
    });
    let o = osk.clone();
    ui.on_up(move || o.borrow().again.stop());
    let weak = ui.as_weak();
    ui.on_moved(move |x, y| {
        let Some(ui) = weak.upgrade() else { return };
        let (p, s) = (ui.window().position(), ui.window().scale_factor());
        ui.window().set_position(slint::PhysicalPosition::new(p.x + (x * s) as i32, p.y + (y * s) as i32));
    });
    ui.on_closed(|| drop(slint::quit_event_loop()));

    crate::glass::dress(&ui);
    ui.show()?;
    settle(title, front, 0);
    let o = osk.clone();
    let look = Timer::default();
    look.start(TimerMode::Repeated, Duration::from_millis(400), move || o.borrow_mut().look());
    let r = slint::run_event_loop();
    osk.borrow().again.stop();
    r
}

/// A click on it doesn't make it the active window.
unsafe extern "system" fn passive(h: windows_sys::Win32::Foundation::HWND, msg: u32, wp: usize, lp: isize, _: usize, _: usize) -> isize {
    match msg {
        0x21 /* WM_MOUSEACTIVATE */ => 3, // MA_NOACTIVATE
        _ => windows_sys::Win32::UI::Shell::DefSubclassProc(h, msg, wp, lp),
    }
}

/// Never active, no button on the panel; the window that was in front is again.
fn settle(title: &'static str, front: isize, tries: u32) {
    Timer::single_shot(Duration::from_millis(30), move || match crate::ui::own_window(title) {
        Some(h) => {
            // (Hidden for it: who keeps a list of windows notices that this one isn't on it.)
            unsafe {
                use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, ShowWindow, GWL_EXSTYLE, SW_HIDE, SW_SHOWNOACTIVATE, WS_EX_APPWINDOW};
                ShowWindow(h as _, SW_HIDE);
                SetWindowLongPtrW(h as _, GWL_EXSTYLE, GetWindowLongPtrW(h as _, GWL_EXSTYLE) & !(WS_EX_APPWINDOW as isize));
                crate::slint_shell::tool_window(h, true);
                ShowWindow(h as _, SW_SHOWNOACTIVATE);
            }
            unsafe { windows_sys::Win32::UI::Shell::SetWindowSubclass(h as _, Some(passive), 1, 0) };
            if front != 0 && win::foreground() != front {
                win::activate(front);
            }
            win::set_topmost(h, false);
            win::set_topmost(h, true);
        }
        None if tries < 60 => settle(title, front, tries + 1),
        None => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_full() {
        let k = keys();
        for y in [0.0, 0.75, 1.75, 2.75, 3.75, 4.75] {
            let wide: f32 = k.iter().filter(|k| k.y == y).map(|k| k.w).sum();
            assert!((wide - 15.0).abs() < 0.01, "{y}: {wide}");
        }
        assert!(k.iter().all(|a| k.iter().filter(|b| b.code == a.code).count() == 1), "each key once");
    }

    #[test]
    fn with_keys_held() {
        let v = strokes((0x1E, b'A' as u16), &[(CTRL, VK_LCONTROL), (ALTGR, VK_RMENU)]);
        let seen: Vec<(u16, bool)> = v.iter().map(|i| unsafe { (i.Anonymous.ki.wVk, i.Anonymous.ki.dwFlags & KEYEVENTF_KEYUP != 0) }).collect();
        assert_eq!(seen, [(VK_LCONTROL, false), (VK_RMENU, false), (b'A' as u16, false), (b'A' as u16, true), (VK_RMENU, true), (VK_LCONTROL, true)]);
        assert!(unsafe { v[1].Anonymous.ki.dwFlags } & KEYEVENTF_EXTENDEDKEY != 0);
    }
}

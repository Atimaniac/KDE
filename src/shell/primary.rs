//! As on Linux: what is selected with the mouse is pasted with a click of the
//! middle button, without the clipboard.
//!
//! Windows tells this thread about the mouse afterwards ("raw input"): unlike
//! with a hook, nothing that moves the mouse waits for it. What is selected is
//! asked from the program (UI Automation, as screen readers do), and text is
//! only put where the program says it can be typed.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::*;

static THREAD: AtomicU32 = AtomicU32::new(0);
static ON: AtomicBool = AtomicBool::new(false);
/// Which switching on the thread belongs to: an older one ends.
static TURN: AtomicU32 = AtomicU32::new(0);
/// Longer ones are left alone.
const MOST: usize = 20_000;

/// Switch it on or off; off, there is no thread.
pub fn set(on: bool) {
    if ON.swap(on, Ordering::AcqRel) == on {
        return;
    }
    let turn = TURN.fetch_add(1, Ordering::AcqRel) + 1;
    if on {
        std::thread::Builder::new().name("delfin-primary".into()).spawn(move || unsafe { run(turn) }).ok();
    } else {
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostThreadMessageW(THREAD.load(Ordering::Acquire), 0x0012 /* WM_QUIT */, 0, 0) };
    }
}

/// Windows' plain text boxes answer themselves, faster than over UI Automation.
/// None: it isn't one. Else whether its text is secret, and whether it can be changed.
unsafe fn plain_box(h: windows_sys::Win32::Foundation::HWND) -> Option<(bool, bool)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowLongW, GWL_STYLE};
    let mut c = [0u16; 16];
    let n = GetClassNameW(h, c.as_mut_ptr(), 16).max(0) as usize;
    let style = GetWindowLongW(h, GWL_STYLE);
    String::from_utf16_lossy(&c[..n]).eq_ignore_ascii_case("Edit").then_some((style & 0x20 != 0 /* ES_PASSWORD */, style & 0x800 == 0 /* ES_READONLY */))
}

unsafe fn under(p: (i32, i32)) -> windows_sys::Win32::Foundation::HWND {
    windows_sys::Win32::UI::WindowsAndMessaging::WindowFromPoint(windows_sys::Win32::Foundation::POINT { x: p.0, y: p.1 })
}

unsafe fn selected_plain() -> Option<Option<String>> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, SendMessageTimeoutW, GUITHREADINFO, WM_GETTEXT, WM_GETTEXTLENGTH};
    let mut g: GUITHREADINFO = std::mem::zeroed();
    g.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    if GetGUIThreadInfo(0, &mut g) == 0 || g.hwndFocus.is_null() {
        return None;
    }
    let (secret, _) = plain_box(g.hwndFocus)?;
    let ask = |m: u32, w: usize, l: isize| {
        let mut r = 0usize;
        (SendMessageTimeoutW(g.hwndFocus, m, w, l, 2, 300, &mut r) != 0).then_some(r)
    };
    let text = || {
        // (Beyond 65535 letters its answer has no room for where the selection is.)
        let len = ask(WM_GETTEXTLENGTH, 0, 0).filter(|n| !secret && (1..0xFFFF).contains(n))?;
        let at = ask(0xB0 /* EM_GETSEL */, 0, 0)?;
        let mut t = vec![0u16; len + 1];
        let got = ask(WM_GETTEXT, t.len(), t.as_mut_ptr() as isize)?;
        let s = String::from_utf16_lossy(t.get(..got.min(len))?.get(at & 0xFFFF..at >> 16 & 0xFFFF)?);
        (!s.trim().is_empty() && s.len() <= MOST).then_some(s)
    };
    Some(text())
}

/// The selection where the keyboard is.
unsafe fn selected(ui: &IUIAutomation) -> Option<String> {
    if let Some(s) = selected_plain() {
        return s;
    }
    let e = ui.GetFocusedElement().ok()?;
    if e.CurrentIsPassword().is_ok_and(|p| p.as_bool()) {
        return None;
    }
    let walker = ui.ControlViewWalker().ok()?;
    let mut at = e;
    // (In some programs not the element with the keyboard has the text, but one around it.)
    for _ in 0..4 {
        if let Ok(t) = at.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
            if let Ok(all) = t.GetSelection() {
                let mut s = String::new();
                for i in 0..all.Length().unwrap_or(0) {
                    if let Ok(r) = all.GetElement(i) {
                        s += &r.GetText(MOST as i32 + 1).map(|b| b.to_string()).unwrap_or_default();
                    }
                }
                let s = s.replace('\u{FFFC}', "");
                if !s.trim().is_empty() && s.len() <= MOST {
                    return Some(s);
                }
            }
        }
        at = walker.GetParentElement(&at).ok()?;
    }
    None
}

/// Can text be typed there?
unsafe fn takes_text(ui: &IUIAutomation, p: POINT) -> bool {
    if let Some((secret, open)) = plain_box(under((p.x, p.y))) {
        return open && !secret;
    }
    let Ok(e) = ui.ElementFromPoint(p) else { return false };
    if e.CurrentIsPassword().is_ok_and(|p| p.as_bool()) {
        return false;
    }
    let class = e.CurrentClassName().map(|c| c.to_string()).unwrap_or_default();
    // Terminals and Word say it in no other way.
    if ["TermControl", "ConsoleWindowClass", "_WwG"].contains(&class.as_str()) || class.to_lowercase().starts_with("richedit") {
        return true;
    }
    let Ok(walker) = ui.ControlViewWalker() else { return false };
    let mut at = e;
    for _ in 0..4 {
        if let Ok(v) = at.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
            // (The nearest that knows decides: a page that only shows text says "read only".)
            return v.CurrentIsReadOnly().is_ok_and(|r| !r.as_bool());
        }
        match walker.GetParentElement(&at) {
            Ok(p) => at = p,
            Err(_) => return false,
        }
    }
    false
}

/// The pointer is the one for text.
fn text_pointer() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorInfo, LoadCursorW, CURSORINFO, IDC_IBEAM};
    unsafe {
        let mut c: CURSORINFO = std::mem::zeroed();
        c.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
        GetCursorInfo(&mut c) != 0 && c.hCursor == LoadCursorW(std::ptr::null_mut(), IDC_IBEAM)
    }
}

fn click_here() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{mouse_event, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP};
    unsafe {
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
    }
}

/// What the buttons did, and whether that selected something.
#[derive(Default)]
struct Mouse {
    from: Option<(i32, i32)>,
    last: Option<(Instant, (i32, i32))>,
}

impl Mouse {
    fn down(&mut self, p: (i32, i32)) {
        self.from = Some(p);
    }

    /// Dragged, or clicked twice in the same place.
    fn up(&mut self, p: (i32, i32), now: Instant, twice: Duration) -> bool {
        let Some(f) = self.from.take() else { return false };
        let far = |a: (i32, i32)| (a.0 - p.0).abs() + (a.1 - p.1).abs() > 4;
        let again = self.last.is_some_and(|(t, at)| now.duration_since(t) < twice && !far(at));
        self.last = Some((now, p));
        far(f) || again
    }
}

unsafe fn run(turn: u32) {
    use windows_sys::Win32::UI::Input::{GetRawInputData, RegisterRawInputDevices, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RID_INPUT};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    THREAD.store(windows_sys::Win32::System::Threading::GetCurrentThreadId(), Ordering::Release);
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let Ok(ui) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) else {
        return super::shell_log("middle click: no UI Automation");
    };
    // (A program that hangs isn't waited for long.)
    if let Ok(u) = ui.cast::<IUIAutomation2>() {
        let _ = (u.SetConnectionTimeout(300), u.SetTransactionTimeout(300));
    }
    let class = super::win::wide("Static");
    let h = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
    let device = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_INPUTSINK, hwndTarget: h };
    if h.is_null() || RegisterRawInputDevices(&device, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32) == 0 {
        return super::shell_log("middle click: no raw input");
    }
    // (A process has one receiver, the last that asked, and the library for our windows asks too.)
    SetTimer(std::ptr::null_mut(), 0, 3000, None);
    let twice = Duration::from_millis(windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() as u64);
    let (mut mouse, mut kept, mut over_text) = (Mouse::default(), String::new(), false);
    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
        if msg.message == WM_TIMER {
            // (Switched off before it could be told.)
            if TURN.load(Ordering::Acquire) != turn {
                break;
            }
            RegisterRawInputDevices(&device, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32);
            continue;
        }
        if msg.message != WM_INPUT {
            DispatchMessageW(&msg);
            continue;
        }
        let mut r: RAWINPUT = std::mem::zeroed();
        let mut n = std::mem::size_of::<RAWINPUT>() as u32;
        let got = GetRawInputData(msg.lParam as _, RID_INPUT, &mut r as *mut _ as *mut _, &mut n, std::mem::size_of::<RAWINPUTHEADER>() as u32);
        // (Made by a program, as the click below is: no device.)
        if got == u32::MAX || r.header.hDevice.is_null() {
            continue;
        }
        let b = r.data.mouse.Anonymous.Anonymous.usButtonFlags as u32;
        // Left down and up, middle up. (Movements are over with here.)
        if b & (1 | 2 | 0x20) == 0 {
            continue;
        }
        let p = (msg.pt.x, msg.pt.y);
        if b & 1 != 0 {
            mouse.down(p);
            // (Where it began counts: while dragging the pointer may leave the text.)
            over_text = text_pointer() || plain_box(under(p)).is_some();
        }
        if b & 2 != 0 && mouse.up(p, Instant::now(), twice) && over_text {
            // (The program hears of it only now.)
            std::thread::sleep(Duration::from_millis(60));
            if let Some(s) = selected(&ui) {
                kept = s;
            }
        }
        if b & 0x20 != 0 && !kept.is_empty() && takes_text(&ui, POINT { x: p.0, y: p.1 }) {
            click_here();
            std::thread::sleep(Duration::from_millis(40));
            paste(&kept);
        }
    }
    // (Not when a newer one listens already.)
    if ON.load(Ordering::Acquire) {
        DestroyWindow(h);
        return;
    }
    let gone = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: 1 /* REMOVE */, hwndTarget: std::ptr::null_mut() };
    RegisterRawInputDevices(&gone, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32);
    DestroyWindow(h);
}

/// One line is typed. More would be typed with Enter, which sends messages and
/// runs commands: they go over the clipboard, whose text comes back afterwards.
fn paste(s: &str) {
    use super::clip;
    if s.encode_utf16().count() <= 500 && !s.contains(['\n', '\r', '\t']) {
        return clip::type_text(s);
    }
    // (Something else than text is on it: that would be lost.)
    let Some(old) = clip::only_text() else { return super::shell_log("middle click: a picture or files are on the clipboard") };
    if clip::lend(s) {
        clip::press_paste();
        std::thread::sleep(Duration::from_millis(400));
        clip::lend(&old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting() {
        let (mut m, t, d) = (Mouse::default(), Instant::now(), Duration::from_millis(500));
        m.down((10, 10));
        assert!(!m.up((11, 10), t, d)); // a click
        m.down((11, 10));
        assert!(m.up((11, 10), t + Duration::from_millis(200), d)); // twice
        m.down((11, 10));
        assert!(!m.up((11, 11), t + Duration::from_secs(3), d));
        m.down((10, 10));
        assert!(m.up((90, 12), t + Duration::from_secs(9), d)); // dragged
        assert!(!m.up((90, 12), t + Duration::from_secs(19), d)); // never went down
    }
}

//! The clipboard's history (`Win+V`). Windows shows it in a window that needs
//! Explorer, so without Explorer Delfin remembers what was copied itself: the
//! last texts and pictures, in memory only.
//!
//! Windows' own setting counts (Settings › System › Clipboard, off at first),
//! and what a program asks not to be remembered (password managers do) isn't.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
    fn GetClipboardData(format: u32) -> *mut c_void;
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
    fn GetClipboardSequenceNumber() -> u32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    fn GlobalLock(mem: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(mem: *mut c_void) -> i32;
    fn GlobalSize(mem: *mut c_void) -> usize;
    fn GlobalFree(mem: *mut c_void) -> *mut c_void;
}

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const KEEP: usize = 15;
/// Larger ones aren't remembered.
const MAX_BYTES: usize = 40 << 20;
const KEY: &str = r"Software\Microsoft\Clipboard";

#[derive(Clone, PartialEq)]
pub struct Item {
    format: u32,
    bytes: Arc<Vec<u8>>,
}

static HISTORY: Mutex<VecDeque<Item>> = Mutex::new(VecDeque::new());

impl Item {
    fn text(s: &str) -> Item {
        Item { format: CF_UNICODETEXT, bytes: Arc::new(s.encode_utf16().chain(Some(0)).flat_map(|c| c.to_le_bytes()).collect()) }
    }

    /// One line that tells it from the others.
    pub fn label(&self) -> String {
        if self.format == CF_DIB {
            let at = |i: usize| self.bytes.get(i..i + 4).map_or(0, |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            return crate::i18n::trf("Picture, {} × {}", &[&at(4), &at(8).abs()]);
        }
        let units: Vec<u16> = self.bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|&c| c != 0).take(400).collect();
        let text = String::from_utf16_lossy(&units);
        let line: Vec<&str> = text.split_whitespace().collect();
        line.join(" ").chars().take(120).collect()
    }
}

/// Windows' setting.
pub fn enabled() -> bool {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(KEY)
        .and_then(|k| k.get_value::<u32, _>("EnableClipboardHistory"))
        .is_ok_and(|v| v == 1)
}

pub fn enable() {
    if let Ok((k, _)) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).create_subkey(KEY) {
        let _ = k.set_value("EnableClipboardHistory", &1u32);
    }
}

pub fn items() -> Vec<Item> {
    HISTORY.lock().unwrap_or_else(|p| p.into_inner()).iter().cloned().collect()
}

pub fn clear() {
    HISTORY.lock().unwrap_or_else(|p| p.into_inner()).clear();
}

/// The newest first, each once.
fn remember(h: &mut VecDeque<Item>, new: Item) {
    h.retain(|i| *i != new);
    h.push_front(new);
    h.truncate(KEEP);
}

fn with_clipboard<R>(f: impl FnOnce() -> R) -> Option<R> {
    // Another program can be holding it for a moment.
    for _ in 0..20 {
        if unsafe { OpenClipboard(null_mut()) } != 0 {
            let r = f();
            unsafe { CloseClipboard() };
            return Some(r);
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    None
}

unsafe fn read(format: u32) -> Option<Vec<u8>> {
    let mem = GetClipboardData(format);
    if mem.is_null() {
        return None;
    }
    let n = GlobalSize(mem);
    let p = GlobalLock(mem) as *const u8;
    if p.is_null() {
        return None;
    }
    let bytes = (n > 0 && n <= MAX_BYTES).then(|| std::slice::from_raw_parts(p, n).to_vec());
    GlobalUnlock(mem);
    bytes
}

/// Did the program that copied it ask for it not to be remembered?
unsafe fn private() -> bool {
    let id = |s: &str| RegisterClipboardFormatW(super::win::wide(s).as_ptr());
    if IsClipboardFormatAvailable(id("ExcludeClipboardContentFromMonitorProcessing")) != 0 || IsClipboardFormatAvailable(id("Clipboard Viewer Ignore")) != 0 {
        return true;
    }
    let allowed = id("CanIncludeInClipboardHistory");
    IsClipboardFormatAvailable(allowed) != 0 && read(allowed).is_none_or(|b| b.iter().take(4).all(|&x| x == 0))
}

fn take() {
    let item = with_clipboard(|| unsafe {
        if private() {
            return None;
        }
        if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 {
            let b = read(CF_UNICODETEXT)?;
            let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|&c| c != 0).collect();
            let text = String::from_utf16_lossy(&units);
            return (!text.trim().is_empty()).then(|| Item::text(&text));
        }
        (IsClipboardFormatAvailable(CF_DIB) != 0).then(|| read(CF_DIB)).flatten().map(|b| Item { format: CF_DIB, bytes: Arc::new(b) })
    });
    if let Some(Some(i)) = item {
        remember(&mut HISTORY.lock().unwrap_or_else(|p| p.into_inner()), i);
    }
}

/// Remember what is copied from now on (while Explorer isn't the shell).
pub fn start() {
    std::thread::Builder::new()
        .name("delfin-clipboard".into())
        .spawn(|| {
            let mut seen = unsafe { GetClipboardSequenceNumber() };
            loop {
                // Asking for the number costs nothing and wakes no other program.
                // (Off, as Windows has it at first: only look if that changes.)
                let on = enabled();
                std::thread::sleep(Duration::from_millis(if on { 400 } else { 3000 }));
                let now = unsafe { GetClipboardSequenceNumber() };
                if now == seen {
                    continue;
                }
                seen = now;
                if !super::win::EXPLORER_PRESENT.load(Ordering::Relaxed) && on {
                    take();
                }
            }
        })
        .ok();
}

/// Put it on the clipboard again.
pub fn put(i: &Item) -> bool {
    with_clipboard(|| unsafe {
        let mem = GlobalAlloc(2 /* GMEM_MOVEABLE */, i.bytes.len());
        if mem.is_null() {
            return false;
        }
        let p = GlobalLock(mem) as *mut u8;
        if p.is_null() {
            GlobalFree(mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(i.bytes.as_ptr(), p, i.bytes.len());
        GlobalUnlock(mem);
        EmptyClipboard();
        let ok = !SetClipboardData(i.format, mem).is_null();
        if !ok {
            GlobalFree(mem);
        }
        ok
    })
    .unwrap_or(false)
}

/// The text on the clipboard ("" when nothing is). None: a picture or files.
pub fn only_text() -> Option<String> {
    with_clipboard(|| unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 {
            let b = read(CF_UNICODETEXT)?;
            let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|&c| c != 0).collect();
            return Some(String::from_utf16_lossy(&units));
        }
        let other = [CF_DIB, 15 /* CF_HDROP */, 14 /* CF_ENHMETAFILE */].iter().any(|f| IsClipboardFormatAvailable(*f) != 0);
        (!other).then(String::new)
    })?
}

/// A text on the clipboard for a moment: no history remembers it.
pub fn lend(s: &str) -> bool {
    if !put(&Item::text(s)) {
        return false;
    }
    with_clipboard(|| unsafe {
        let id = RegisterClipboardFormatW(super::win::wide("ExcludeClipboardContentFromMonitorProcessing").as_ptr());
        let mem = GlobalAlloc(0x42 /* GHND */, 4);
        if !mem.is_null() && SetClipboardData(id, mem).is_null() {
            GlobalFree(mem);
        }
    });
    true
}

fn send(keys: &[(u16, u16, u32)]) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT};
    let list: Vec<INPUT> = keys
        .iter()
        .map(|&(vk, scan, flags)| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } })
        .collect();
    unsafe { SendInput(list.len() as u32, list.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
}

/// Ctrl+V in the window in front.
pub fn press_paste() {
    const UP: u32 = 2;
    send(&[(0x11, 0, 0), (b'V' as u16, 0, 0), (b'V' as u16, 0, UP), (0x11, 0, UP)]);
}

/// Type a text in the window in front, whatever the keyboard layout.
pub fn type_text(s: &str) {
    const UNICODE: u32 = 4;
    let keys: Vec<(u16, u16, u32)> = s.encode_utf16().flat_map(|c| [(0, c, UNICODE), (0, c, UNICODE | 2)]).collect();
    send(&keys);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_once_newest_first() {
        let mut h = VecDeque::new();
        for s in ["a", "b", "a"] {
            remember(&mut h, Item::text(s));
        }
        let labels: Vec<String> = h.iter().map(Item::label).collect();
        assert_eq!(labels, ["a", "b"]);
        for i in 0..40 {
            remember(&mut h, Item::text(&i.to_string()));
        }
        assert_eq!(h.len(), KEEP);
        assert_eq!(h[0].label(), "39");
    }

    #[test]
    fn one_line() {
        assert_eq!(Item::text("  first\r\n\tsecond ").label(), "first second");
    }
}

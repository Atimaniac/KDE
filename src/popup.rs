//! Right-click menus: Windows' own popup menu, in the dark colours, built from
//! a plain list. Shows submenus, check marks and shortcuts, and can reach
//! outside the window.

use std::ptr::null;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub enum Entry<T> {
    Item { text: String, act: T, checked: bool, enabled: bool },
    Sub(String, Vec<Entry<T>>),
    Line,
}

/// An entry with its shortcut ("" = none), shown on the right.
pub fn item<T>(text: &str, shortcut: &str, act: T) -> Entry<T> {
    let text = if shortcut.is_empty() { text.to_string() } else { format!("{text}\t{shortcut}") };
    Entry::Item { text, act, checked: false, enabled: true }
}

/// An entry that is on or off.
pub fn check<T>(text: &str, shortcut: &str, on: bool, act: T) -> Entry<T> {
    match item(text, shortcut, act) {
        Entry::Item { text, act, enabled, .. } => Entry::Item { text, act, checked: on, enabled },
        e => e,
    }
}

/// Windows underlines the letter after "&": a name may contain one.
fn escaped(s: &str) -> Vec<u16> {
    crate::shell::win::wide(&s.replace('&', "&&"))
}

unsafe fn build<T>(entries: Vec<Entry<T>>, acts: &mut Vec<T>) -> HMENU {
    let m = CreatePopupMenu();
    // No line at the top, at the bottom, or after another line.
    let mut line = false;
    let mut any = false;
    for e in entries {
        if matches!(e, Entry::Line) {
            line = any;
            continue;
        }
        if line {
            AppendMenuW(m, MF_SEPARATOR, 0, null());
            line = false;
        }
        any = true;
        match e {
            Entry::Item { text, act, checked, enabled } => {
                acts.push(act);
                let flags = MF_STRING | if checked { MF_CHECKED } else { 0 } | if enabled { 0 } else { MF_GRAYED };
                AppendMenuW(m, flags, acts.len(), escaped(&text).as_ptr());
            }
            Entry::Sub(text, list) => {
                let sub = build(list, acts);
                AppendMenuW(m, MF_POPUP, sub as usize, escaped(&text).as_ptr());
            }
            Entry::Line => {}
        }
    }
    m
}

/// Show the menu at the mouse pointer and return what was picked. Comes back
/// only once the menu is closed: hold no borrows over this call.
pub fn show<T>(owner: isize, entries: Vec<Entry<T>>) -> Option<T> {
    show_at(owner, entries, None)
}

/// The same at a place of the screen.
pub fn show_at<T>(owner: isize, entries: Vec<Entry<T>>, at: Option<(i32, i32)>) -> Option<T> {
    let mut acts = Vec::new();
    let picked = unsafe {
        crate::shell::desktop::dark_menus(true);
        let m = build(entries, &mut acts);
        let mut pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        if let Some((x, y)) = at {
            (pt.x, pt.y) = (x, y);
        }
        // Needed so the menu closes when you click elsewhere.
        SetForegroundWindow(owner as _);
        let n = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, owner as _, null());
        DestroyMenu(m);
        n as usize
    };
    (picked > 0 && picked <= acts.len()).then(|| acts.swap_remove(picked - 1))
}

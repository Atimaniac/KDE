//! What programs tell the taskbar about their windows (`ITaskbarList3`): how
//! far a download or a copy is, and a small picture over the icon (unread
//! messages). Windows' part of that looks for the taskbar's window and the one
//! its property "TaskbandHWND" names, and sends that these messages; without
//! Explorer that is `tray`'s. (The numbers were found out by others:
//! ManagedShell, Apache License 2.0. No code of it is used.)

use super::win::{icon_rgba, WINDOWS_DIRTY};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

const USER: u32 = 0x400;
pub const PROGRESS_VALUE: u32 = USER + 64;
pub const PROGRESS_STATE: u32 = USER + 65;
pub const OVERLAY: u32 = USER + 79;
/// How much is all of it.
const WHOLE: f32 = 65534.0;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Kind {
    #[default]
    None,
    /// Something is going on, nobody knows how far it is.
    Endless,
    Normal,
    Error,
    Paused,
}

pub type Picture = (usize, usize, Arc<Vec<u8>>);

#[derive(Clone, Default)]
pub struct Said {
    pub kind: Kind,
    /// 0..1
    pub part: f32,
    pub badge: Option<Picture>,
    /// Another number for every other badge.
    pub badge_gen: u64,
}

static SAID: Mutex<Option<HashMap<isize, Said>>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut HashMap<isize, Said>) -> R) -> R {
    f(SAID.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new))
}

/// One of the messages. False: not one that is understood.
pub fn message(msg: u32, window: isize, value: isize) -> bool {
    let badge = (msg == OVERLAY && value != 0).then(|| icon_rgba(value)).flatten().map(|(w, h, px)| (w, h, Arc::new(px)));
    with(|m| {
        let s = m.entry(window).or_default();
        match msg {
            PROGRESS_VALUE => {
                s.part = (value as f32 / WHOLE).clamp(0.0, 1.0);
                // (A value alone means that it goes on normally.)
                if matches!(s.kind, Kind::None | Kind::Endless) {
                    s.kind = Kind::Normal;
                }
            }
            PROGRESS_STATE => {
                s.kind = match value as u32 {
                    v if v & 4 != 0 => Kind::Error,
                    v if v & 8 != 0 => Kind::Paused,
                    v if v & 2 != 0 => Kind::Normal,
                    v if v & 1 != 0 => Kind::Endless,
                    _ => Kind::None,
                };
                if s.kind == Kind::None {
                    s.part = 0.0;
                }
            }
            OVERLAY => {
                s.badge = badge;
                s.badge_gen += 1;
            }
            _ => return false,
        }
        WINDOWS_DIRTY.store(true, Ordering::Relaxed);
        true
    })
}

/// What one of these windows said: that which is furthest from done, and a badge.
pub fn of(windows: &[isize]) -> Said {
    with(|m| {
        let all: Vec<&Said> = windows.iter().filter_map(|h| m.get(h)).collect();
        let mut s = all.iter().filter(|s| s.kind != Kind::None).min_by(|a, b| a.part.total_cmp(&b.part)).map(|s| (*s).clone()).unwrap_or_default();
        let b = all.iter().find(|s| s.badge.is_some());
        s.badge = b.and_then(|s| s.badge.clone());
        s.badge_gen = b.map_or(0, |s| s.badge_gen);
        s
    })
}

/// Windows that are gone.
pub fn forget(alive: impl Fn(isize) -> bool) {
    with(|m| m.retain(|h, _| alive(*h)));
}

/// Windows promises programs a message when their button is there; only then do
/// they say anything. Without Explorer nobody sends it.
pub fn button_made(window: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, RegisterWindowMessageW};
    static MADE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    unsafe {
        let m = *MADE.get_or_init(|| RegisterWindowMessageW(super::win::wide("TaskbarButtonCreated").as_ptr()));
        PostMessageW(window as _, m, 0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress() {
        assert_eq!(of(&[101]).kind, Kind::None);
        assert!(message(PROGRESS_VALUE, 101, 32767));
        let s = of(&[101, 102]);
        assert_eq!((s.kind, (s.part * 100.0).round()), (Kind::Normal, 50.0));
        message(PROGRESS_STATE, 101, 4);
        message(PROGRESS_VALUE, 101, 65534);
        assert_eq!((of(&[101]).kind, of(&[101]).part), (Kind::Error, 1.0), "it stays red");
        message(PROGRESS_STATE, 102, 1);
        assert_eq!(of(&[101, 102]).kind, Kind::Endless, "the one that isn't done");
        message(PROGRESS_STATE, 101, 0);
        message(PROGRESS_STATE, 102, 0);
        assert_eq!(of(&[101, 102]).kind, Kind::None);
        assert!(!message(USER + 76, 101, 0));
        forget(|h| h != 101 && h != 102);
    }
}

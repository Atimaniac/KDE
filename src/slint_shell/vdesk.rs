//! Virtual desktops without Explorer.
//!
//! Windows' own virtual desktops are run by Explorer: without it there are
//! none, and Win+Ctrl+arrows do nothing. Delfin keeps its own, like KDE's:
//! four desktops; switching hides the windows of the desktop you leave and
//! shows those of the one you go to. The panel only lists the current one.
//!
//! While Explorer is the shell this stays off: Explorer's desktops work, and
//! its windows on other desktops are "cloaked", which the panel skips anyway.
//!
//! Hidden windows are written down, so if Delfin stops (crash, update) they
//! are shown again at its next start instead of staying lost.
//!
//! There is no button on the panel: the keys are Windows' own.
//! Ctrl+Win+Left / Right switch (and stop at the first and the last desktop,
//! as in Windows), Ctrl+Win+1…4 go to a desktop, Ctrl+Win+Shift+Left / Right
//! take the window in front along. A task's menu moves its window too.

use crate::shell::win;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub const COUNT: usize = 4;

#[derive(Clone, Copy, Debug)]
pub enum Cmd {
    Go(usize),
    Next,
    Prev,
    TakeNext,
    TakePrev,
}

static INBOX: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());

pub fn take_commands() -> Vec<Cmd> {
    std::mem::take(&mut *INBOX.lock().unwrap_or_else(|p| p.into_inner()))
}

pub struct Desks {
    pub current: usize,
    /// Which desktop each known window is on.
    assign: HashMap<isize, usize>,
    /// Windows we hid (they are on another desktop).
    hidden: Vec<isize>,
}

fn file() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("delfin").join(crate::shell::own_name("vdesk-hidden.txt")))
}

/// Show a window we hid, as it was (maximised stays maximised), without the focus.
fn show(h: isize) {
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(h as _, 8 /* SW_SHOWNA */);
    }
}

fn alive(h: isize) -> bool {
    win::is_window(h)
}

/// Our own desktops are in use (Explorer isn't running).
pub fn active() -> bool {
    // (Wine always has an explorer.exe.)
    !win::explorer_running() || cfg!(debug_assertions) && std::env::var_os("DELFIN_DESKS").is_some()
}

impl Desks {
    pub fn new() -> Self {
        // Windows a previous run hid and never showed again.
        if let Some(f) = file() {
            if let Ok(t) = std::fs::read_to_string(&f) {
                for h in t.lines().filter_map(|l| l.trim().parse::<isize>().ok()) {
                    if alive(h) {
                        show(h);
                    }
                }
            }
            let _ = std::fs::remove_file(f);
        }
        Desks { current: 0, assign: HashMap::new(), hidden: Vec::new() }
    }

    fn save(&self) {
        let Some(f) = file() else { return };
        if self.hidden.is_empty() {
            let _ = std::fs::remove_file(f);
            return;
        }
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let text: Vec<String> = self.hidden.iter().map(|h| h.to_string()).collect();
        let _ = std::fs::write(f, text.join("\n"));
    }

    /// New windows go to the desktop you are on; closed ones are forgotten.
    pub fn track(&mut self, visible: &[isize]) {
        for &h in visible {
            self.assign.entry(h).or_insert(self.current);
        }
        let before = self.hidden.len();
        self.hidden.retain(|&h| alive(h));
        self.assign.retain(|&h, _| alive(h));
        if self.hidden.len() != before {
            self.save();
        }
    }

    /// The windows of a desktop.
    pub fn on(&self, desk: usize) -> Vec<isize> {
        self.assign.iter().filter(|(_, d)| **d == desk).map(|(h, _)| *h).collect()
    }

    pub fn switch(&mut self, to: usize) {
        let to = to % COUNT;
        if to == self.current {
            return;
        }
        let leaving: Vec<isize> = self
            .assign
            .iter()
            .filter(|(h, d)| **d == self.current && !self.hidden.contains(h))
            .map(|(h, _)| *h)
            .collect();
        for h in leaving {
            win::hide(h);
            self.hidden.push(h);
        }
        let coming: Vec<isize> = self.hidden.iter().copied().filter(|h| self.assign.get(h) == Some(&to)).collect();
        self.hidden.retain(|h| !coming.contains(h));
        for &h in &coming {
            show(h);
        }
        self.current = to;
        self.save();
        // Something of the new desktop gets the keyboard.
        if let Some(&h) = coming.first() {
            win::activate(h);
        }
    }

    /// Put a window on another desktop (and take it along when `follow`).
    pub fn move_window(&mut self, h: isize, to: usize, follow: bool) {
        if h == 0 || !alive(h) {
            return;
        }
        let to = to % COUNT;
        self.assign.insert(h, to);
        if follow {
            self.switch(to);
            win::activate(h);
        } else if to != self.current && !self.hidden.contains(&h) {
            win::hide(h);
            self.hidden.push(h);
            self.save();
        }
    }

    pub fn run(&mut self, cmd: Cmd, front: isize) {
        // Like Windows: no wrapping around at the ends.
        let next = (self.current + 1).min(COUNT - 1);
        let prev = self.current.saturating_sub(1);
        match cmd {
            Cmd::Go(n) => self.switch(n),
            Cmd::Next => self.switch(next),
            Cmd::Prev => self.switch(prev),
            Cmd::TakeNext => self.move_window(front, next, true),
            Cmd::TakePrev => self.move_window(front, prev, true),
        }
    }

    /// Show every hidden window (when Delfin ends, or Explorer comes back).
    pub fn show_all(&mut self) {
        for h in self.hidden.drain(..) {
            if alive(h) {
                show(h);
            }
        }
        self.current = 0;
        self.assign.clear();
        self.save();
    }
}

/// Listen for the desktop keys on a thread of their own (a hotkey goes to the
/// thread that registered it). Keys Explorer still owns are tried again later.
pub fn spawn_hotkeys() {
    std::thread::Builder::new()
        .name("delfin-vdesk-keys".into())
        .spawn(|| unsafe {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
            use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, SetTimer, MSG};
            const ALT: u32 = 0x1;
            const CTRL: u32 = 0x2;
            const SHIFT: u32 = 0x4;
            const WIN: u32 = 0x8;
            const NOREPEAT: u32 = 0x4000;
            // id -> (modifiers, key, command)
            let keys: Vec<(i32, u32, u32, Cmd)> = vec![
                (1, CTRL | WIN, 0x25 /* VK_LEFT */, Cmd::Prev),
                (2, CTRL | WIN, 0x27 /* VK_RIGHT */, Cmd::Next),
                (3, CTRL | WIN | SHIFT, 0x25, Cmd::TakePrev),
                (4, CTRL | WIN | SHIFT, 0x27, Cmd::TakeNext),
                (5, CTRL | WIN, b'1' as u32, Cmd::Go(0)),
                (6, CTRL | WIN, b'2' as u32, Cmd::Go(1)),
                (7, CTRL | WIN, b'3' as u32, Cmd::Go(2)),
                (8, CTRL | WIN, b'4' as u32, Cmd::Go(3)),
            ];
            let _ = ALT;
            let mut registered = vec![false; keys.len()];
            let try_register = |registered: &mut Vec<bool>| {
                let active = active();
                for (i, (id, m, vk, _)) in keys.iter().enumerate() {
                    if active && !registered[i] {
                        registered[i] = RegisterHotKey(std::ptr::null_mut(), *id, m | NOREPEAT, *vk) != 0;
                    } else if !active && registered[i] {
                        // Explorer is back: these keys switch its desktops again.
                        UnregisterHotKey(std::ptr::null_mut(), *id);
                        registered[i] = false;
                    }
                }
            };
            try_register(&mut registered);
            SetTimer(std::ptr::null_mut(), 0, 3000, None);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                match msg.message {
                    0x0312 /* WM_HOTKEY */ => {
                        if let Some((_, _, _, cmd)) = keys.iter().find(|k| k.0 == msg.wParam as i32) {
                            INBOX.lock().unwrap_or_else(|p| p.into_inner()).push(*cmd);
                        }
                    }
                    0x0113 /* WM_TIMER */ => try_register(&mut registered),
                    _ => {}
                }
            }
        })
        .ok();
}

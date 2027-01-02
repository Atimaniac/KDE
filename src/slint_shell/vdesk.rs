//! Virtual desktops without Explorer.
//!
//! Windows' own virtual desktops are run by Explorer: without it there are
//! none, and Win+Ctrl+arrows do nothing. Delfin keeps its own, like COSMIC's:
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
    Last,
    Next,
    Prev,
    TakeNext,
    TakePrev,
}

static INBOX: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());

pub fn push(c: Cmd) {
    INBOX.lock().unwrap_or_else(|p| p.into_inner()).push(c);
}

pub fn take_commands() -> Vec<Cmd> {
    std::mem::take(&mut *INBOX.lock().unwrap_or_else(|p| p.into_inner()))
}

pub struct Desks {
    /// The number of the desktop that is shown: a name for it that stays the
    /// same when others come and go (see `index`).
    pub current: usize,
    /// From the first to the last.
    order: Vec<usize>,
    next: usize,
    /// As in COSMIC: there is always an empty one at the end, and empty ones
    /// in between go away. Else there are `COUNT`.
    dynamic: bool,
    /// Which desktop each known window is on.
    assign: HashMap<isize, usize>,
    /// Windows we hid (they are on another desktop).
    hidden: Vec<isize>,
    /// On every desktop.
    sticky: Vec<isize>,
    /// Desktops that stay when they are empty.
    pinned: Vec<usize>,
    /// After the last comes the first.
    pub wrap: bool,
}

/// More than these aren't made.
const MOST: usize = 20;

/// Take the empty ones out (not the one that is shown, not the last one) and
/// see that the last one is empty.
fn settle(order: &mut Vec<usize>, next: &mut usize, current: usize, full: impl Fn(usize) -> bool) {
    let last = order.last().copied();
    order.retain(|d| *d == current || Some(*d) == last || full(*d));
    if last.is_none_or(&full) && order.len() < MOST {
        order.push(*next);
        *next += 1;
    }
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

fn visible(h: isize) -> bool {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(h as _) != 0 }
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
        Desks { current: 0, order: (0..COUNT).collect(), next: COUNT, dynamic: false, assign: HashMap::new(), hidden: Vec::new(), sticky: Vec::new(), pinned: Vec::new(), wrap: false }
    }

    pub fn count(&self) -> usize {
        self.order.len()
    }

    /// The place of the one that is shown, counted from 0.
    pub fn index(&self) -> usize {
        self.order.iter().position(|d| *d == self.current).unwrap_or(0)
    }

    /// A window on another workspace was chosen: go there.
    pub fn go_to_wanted(&mut self) {
        let h = win::WANTED.swap(0, std::sync::atomic::Ordering::Relaxed);
        if h == 0 || !self.hidden.contains(&h) {
            return;
        }
        if let Some(i) = self.assign.get(&h).and_then(|d| self.order.iter().position(|o| o == d)) {
            self.switch(i);
            win::switch_to(h);
        }
    }

    pub fn is_hidden(&self, h: isize) -> bool {
        self.hidden.contains(&h)
    }

    /// With COSMIC's look they come and go as they are needed.
    pub fn set_dynamic(&mut self, on: bool) {
        if self.dynamic == on {
            return;
        }
        self.dynamic = on;
        if on {
            self.settle();
            return;
        }
        while self.order.len() < COUNT {
            self.order.push(self.next);
            self.next += 1;
        }
        // (The windows of those that are too many go to the last one.)
        let last = self.order[COUNT - 1];
        let gone = self.order.split_off(COUNT);
        self.assign.values_mut().filter(|d| gone.contains(d)).for_each(|d| *d = last);
        if gone.contains(&self.current) {
            self.switch(COUNT - 1);
        }
    }

    fn settle(&mut self) {
        if self.dynamic {
            let (assign, hidden, sticky, pinned) = (&self.assign, &self.hidden, &self.sticky, &self.pinned);
            // (A program that lives in the notification area has windows, too: hidden by itself.)
            let full = |d: usize| pinned.contains(&d) || assign.iter().any(|(h, on)| *on == d && !sticky.contains(h) && (hidden.contains(h) || visible(*h)));
            settle(&mut self.order, &mut self.next, self.current, full);
        }
    }

    fn save(&self) {
        *win::ELSEWHERE.lock().unwrap_or_else(|p| p.into_inner()) = self.hidden.clone();
        let Some(f) = file() else { return };
        if self.hidden.is_empty() {
            let _ = std::fs::remove_file(f);
            return;
        }
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let text: Vec<String> = self.hidden.iter().map(|h| h.to_string()).collect();
        let _ = crate::config::write_whole(&f, text.join("\n").as_bytes());
    }

    /// New windows go to the desktop you are on; closed ones are forgotten.
    pub fn track(&mut self, seen: &[isize]) {
        for &h in seen {
            self.assign.entry(h).or_insert(self.current);
        }
        let before = self.hidden.len();
        self.hidden.retain(|&h| alive(h));
        self.assign.retain(|&h, _| alive(h));
        self.sticky.retain(|&h| alive(h));
        if self.hidden.len() != before {
            self.save();
        }
        self.settle();
    }

    /// The windows of a desktop.
    pub fn on(&self, index: usize) -> Vec<isize> {
        let id = self.order.get(index);
        self.assign.iter().filter(|(_, d)| Some(*d) == id).map(|(h, _)| *h).collect()
    }

    pub fn switch(&mut self, to: usize) {
        self.go(to, true);
    }

    pub fn go(&mut self, to: usize, slides: bool) {
        let Some(&id) = self.order.get(to) else { return };
        if id == self.current {
            return;
        }
        let down = to > self.index();
        let leaving: Vec<isize> = self
            .assign
            .iter()
            .filter(|(h, d)| **d == self.current && !self.hidden.contains(h) && !self.sticky.contains(h) && visible(**h))
            .map(|(h, _)| *h)
            .collect();
        let coming: Vec<isize> = self.hidden.iter().copied().filter(|h| self.assign.get(h) == Some(&id)).collect();
        self.hidden.extend(&leaving);
        self.hidden.retain(|h| !coming.contains(h));
        // (Written down first: nothing may stay lost.)
        self.save();
        // Both slide past; then the ones that leave are hidden.
        let slide = if slides { crate::shell::slide::begin(&leaving, down) } else { None };
        for &h in &coming {
            show(h);
        }
        match slide {
            Some(s) => s.run(coming.clone(), leaving),
            None => leaving.into_iter().for_each(win::hide),
        }
        self.current = id;
        for h in &self.sticky {
            self.assign.insert(*h, id);
        }
        self.settle();
        // Something of the new desktop gets the keyboard: what was in front there.
        let front = win::all_windows().into_iter().find(|h| coming.contains(h));
        if let Some(h) = front {
            win::activate(h);
        }
    }

    /// Put a window on another desktop (and take it along when `follow`).
    pub fn move_window(&mut self, h: isize, to: usize, follow: bool) {
        let Some(&id) = self.order.get(to).filter(|_| h != 0 && alive(h)) else { return };
        self.assign.insert(h, id);
        if follow {
            // (It comes along: it doesn't slide.)
            self.go(to, false);
            win::activate(h);
        } else if id != self.current && !self.hidden.contains(&h) {
            win::hide(h);
            self.hidden.push(h);
            self.save();
            self.settle();
        }
    }

    pub fn run(&mut self, cmd: Cmd, front: &[isize]) {
        // Like Windows: no wrapping around at the ends (unless asked for).
        let last = self.count() - 1;
        let i = self.index();
        let next = if i < last { i + 1 } else if self.wrap { 0 } else { last };
        let prev = if i > 0 { i - 1 } else if self.wrap { last } else { 0 };
        let to = match cmd {
            Cmd::Go(n) => n.min(last),
            Cmd::Last => last,
            Cmd::Next | Cmd::TakeNext => next,
            Cmd::Prev | Cmd::TakePrev => prev,
        };
        if matches!(cmd, Cmd::TakeNext | Cmd::TakePrev) {
            self.take(front, to);
        } else {
            self.switch(to);
        }
    }

    pub fn is_sticky(&self, h: isize) -> bool {
        self.sticky.contains(&h)
    }

    pub fn set_sticky(&mut self, h: isize, on: bool) {
        self.sticky.retain(|x| *x != h);
        if on {
            self.sticky.push(h);
            self.assign.insert(h, self.current);
        }
        self.settle();
    }

    pub fn is_pinned(&self, index: usize) -> bool {
        self.order.get(index).is_some_and(|d| self.pinned.contains(d))
    }

    /// How many are pinned now.
    pub fn toggle_pinned(&mut self, index: usize) -> usize {
        if let Some(&id) = self.order.get(index) {
            match self.pinned.iter().position(|p| *p == id) {
                Some(i) => drop(self.pinned.remove(i)),
                None => self.pinned.push(id),
            }
            self.settle();
        }
        self.pinned.len()
    }

    /// At the start: as many as there were.
    pub fn pin_first(&mut self, n: usize) {
        while self.order.len() < n.min(MOST - 1) {
            self.order.push(self.next);
            self.next += 1;
        }
        self.pinned = self.order.iter().copied().take(n).collect();
        self.settle();
    }

    /// Go there with these windows, the first of them in front.
    pub fn take(&mut self, windows: &[isize], to: usize) {
        let Some((&first, others)) = windows.split_first() else { return };
        let Some(&id) = self.order.get(to) else { return };
        for h in others {
            self.assign.insert(*h, id);
        }
        self.move_window(first, to, true);
    }

    /// Show every hidden window (when Delfin ends, or Explorer comes back).
    pub fn show_all(&mut self) {
        for h in self.hidden.drain(..) {
            if alive(h) {
                show(h);
            }
        }
        self.assign.clear();
        self.save();
        self.settle();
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
            let mut keys: Vec<(i32, u32, u32, Cmd)> = Vec::new();
            for (k, cmd, take) in [(0x25 /* VK_LEFT */, Cmd::Prev, Cmd::TakePrev), (0x27 /* VK_RIGHT */, Cmd::Next, Cmd::TakeNext), (0x26 /* VK_UP */, Cmd::Prev, Cmd::TakePrev), (0x28 /* VK_DOWN */, Cmd::Next, Cmd::TakeNext)]
                .into_iter()
                .chain([(b'H' as u32, Cmd::Prev, Cmd::TakePrev), (b'J' as u32, Cmd::Next, Cmd::TakeNext), (b'K' as u32, Cmd::Prev, Cmd::TakePrev)])
            {
                keys.push((keys.len() as i32 + 1, CTRL | WIN, k, cmd));
                keys.push((keys.len() as i32 + 1, CTRL | WIN | SHIFT, k, take));
            }
            for n in 0..9 {
                keys.push((keys.len() as i32 + 1, CTRL | WIN, b'1' as u32 + n, Cmd::Go(n as usize)));
            }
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

#[cfg(test)]
mod tests {
    use super::settle;

    #[test]
    fn come_and_go() {
        let (mut order, mut next) = (vec![0], 1);
        // Nothing open: one is enough.
        settle(&mut order, &mut next, 0, |_| false);
        assert_eq!(order, [0]);
        // A window on it: an empty one follows.
        settle(&mut order, &mut next, 0, |d| d == 0);
        assert_eq!(order, [0, 1]);
        settle(&mut order, &mut next, 1, |d| d < 2);
        assert_eq!(order, [0, 1, 2]);
        // The middle one lost its windows: it stays while it is shown.
        settle(&mut order, &mut next, 1, |d| d == 0);
        assert_eq!(order, [0, 1, 2]);
        settle(&mut order, &mut next, 0, |d| d == 0);
        assert_eq!(order, [0, 2]);
        settle(&mut order, &mut next, 2, |d| d == 0);
        assert_eq!(order, [0, 2]);
    }
}

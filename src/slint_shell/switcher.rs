//! Alt+Tab: COSMIC's list of windows, which looks like its launcher.
//!
//! The keyboard hook (`shell::win`) swallows Alt+Tab and sends the keys
//! here, so the switcher works without the keyboard focus: Tab and the arrows
//! move, letting go of Alt (or Enter) switches, Esc cancels.

use super::{CosmicLauncher, State};
use crate::shell::win::{self, SwitchKey};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const TITLE: &str = "Delfin COSMIC Launcher (Slint) 2";

pub struct Switch {
    /// Only the windows of the program in front.
    same: bool,
    /// The list of the launcher.
    list: CosmicLauncher,
    items: Vec<win::TaskWindow>,
    sel: usize,
    open: bool,
    opened: Instant,
    hwnd: isize,
    /// Ticks in a row on which Alt was up while the switcher was open.
    alt_up_ticks: u32,
}

pub fn setup() -> Result<Rc<RefCell<Switch>>, slint::PlatformError> {
    let list = CosmicLauncher::new()?;
    crate::glass::dress(&list);
    list.set_switching(true);
    let sw = Rc::new(RefCell::new(Switch {
        list,
        same: false,
        items: Vec::new(),
        sel: 0,
        open: false,
        opened: Instant::now(),
        hwnd: 0,
        alt_up_ticks: 0,
    }));
    let weak = Rc::downgrade(&sw);
    sw.borrow().list.on_run(move |i| {
        let Some(sw) = weak.upgrade() else { return };
        let mut sw = sw.borrow_mut();
        if (i.max(0) as usize) < sw.items.len() {
            sw.sel = i.max(0) as usize;
            sw.confirm();
        }
    });
    // Closed by the system: let go of the keyboard too.
    let weak = Rc::downgrade(&sw);
    sw.borrow().list.window().on_close_requested(move || {
        if let Some(mut sw) = weak.upgrade().as_ref().and_then(|sw| sw.try_borrow_mut().ok()) {
            sw.close();
        }
        slint::CloseRequestResponse::HideWindow
    });
    Ok(sw)
}

impl Switch {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn key(&mut self, key: SwitchKey, s: &State) {
        use SwitchKey as K;
        if !self.open {
            // Closed: Alt+Tab opens it on the previous window (Shift: the last).
            let by_win = matches!(key, K::NextByWin | K::PrevByWin);
            self.same = matches!(key, K::NextSame | K::PrevSame);
            if matches!(key, K::Next | K::Prev) || by_win || self.same {
                win::SWITCHER_BY_WIN.store(by_win, Ordering::Relaxed);
                self.show(s, matches!(key, K::Prev | K::PrevByWin | K::PrevSame));
            }
            return;
        }
        let n = self.items.len();
        match key {
            K::Next | K::NextByWin | K::NextSame | K::Down => self.sel = (self.sel + 1) % n,
            K::Prev | K::PrevByWin | K::PrevSame | K::Up => self.sel = (self.sel + n - 1) % n,
            K::Confirm => return self.confirm(),
            K::Cancel => return self.close(),
        }
        self.list.invoke_go(self.sel as i32);
    }

    /// Alt was let go without us hearing of it (the hook missed the key, or
    /// was replaced): switch anyway, so the keys never stay taken.
    pub fn tick(&mut self) {
        if !self.open || self.opened.elapsed() < Duration::from_millis(300) {
            return;
        }
        // Up on two ticks in a row (or up for the hook as well): switch.
        if win::SWITCHER_BY_WIN.load(Ordering::Relaxed) {
            self.alt_up_ticks = if win::win_key_down() { 0 } else { self.alt_up_ticks + 1 };
            if self.alt_up_ticks >= 3 {
                self.confirm();
            }
            return;
        }
        let system = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x12 /* VK_MENU */) } < 0;
        if system {
            self.alt_up_ticks = 0;
            return;
        }
        self.alt_up_ticks += 1;
        if self.alt_up_ticks >= 2 || !win::ALT_HELD.load(Ordering::Relaxed) {
            self.confirm();
        }
    }

    fn show(&mut self, s: &State, last: bool) {
        // In front-to-back order: the second one is the window used before this one.
        let mut items: Vec<_> = win::task_windows(s.own_pid).into_iter().filter(|w| !s.desks.is_hidden(w.hwnd)).chain(win::windows_elsewhere()).collect();
        if self.same {
            let exe = |h: isize| s.win_exe.get(&h).filter(|e| !e.is_empty());
            let front = items.first().and_then(|w| exe(w.hwnd)).cloned();
            items.retain(|w| front.is_some() && exe(w.hwnd) == front.as_ref());
        }
        if items.is_empty() {
            return;
        }
        let Some(panel) = s.panels.first() else { return };
        let n = items.len();
        self.sel = if last { n - 1 } else { (n > 1) as usize };
        let rows = items
            .iter()
            .map(|t| {
                let exe = s.win_exe.get(&t.hwnd).map(|e| std::path::Path::new(e).file_stem().unwrap_or_default().to_string_lossy().to_string()).unwrap_or_default();
                super::cosmic::item(&t.title, &exe, s.icon_of(t.hwnd), true)
            })
            .collect();
        self.list.set_items(crate::ui::list(rows));
        self.list.set_window_title(TITLE.into());
        self.list.invoke_go(self.sel as i32);
        let scale = panel.ui.window().scale_factor();
        let (pos, size) = super::cosmic::Menus::below_panel(&panel.monitor, scale, 664.0, self.list.get_wanted_height());
        let w = self.list.window();
        w.set_position(pos);
        w.set_size(size);
        win::mask_alt_menu();
        let _ = self.list.show();
        self.hwnd = win::find_window(TITLE).filter(|&h| win::pid_of(h) == s.own_pid).unwrap_or(0);
        if self.hwnd != 0 {
            super::tool_window(self.hwnd, true);
            win::panel_on_top(self.hwnd);
        }
        self.items = items;
        self.open = true;
        self.alt_up_ticks = 0;
        self.opened = Instant::now();
        win::SWITCHER_OPEN.store(true, Ordering::Relaxed);
    }

    fn confirm(&mut self) {
        let target = self.items.get(self.sel).map(|t| t.hwnd);
        self.close();
        if let Some(h) = target {
            win::switch_to(h);
        }
    }

    pub fn close(&mut self) {
        win::SWITCHER_OPEN.store(false, Ordering::Relaxed);
        win::SWITCHER_BY_WIN.store(false, Ordering::Relaxed);
        if self.open {
            self.open = false;
            let _ = self.list.hide();
        }
        self.items.clear();
    }
}

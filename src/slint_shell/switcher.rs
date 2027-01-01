//! Alt+Tab: a card for every window, with a live picture of it.
//!
//! The keyboard hook (`shell::win`) swallows Alt+Tab and sends the keys
//! here, so the switcher works without the keyboard focus: Tab and the arrows
//! move, letting go of Alt (or Enter) switches, Esc cancels.

use super::{CosmicLauncher, State, SwitchItem, Switcher};
use crate::shell::win::{self, SwitchKey};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

// The same numbers as the layout in panel.slint (logical pixels).
const CARD_W: f32 = 236.0;
const CARD_H: f32 = 188.0;
const GAP: f32 = 14.0;
const PAD: f32 = 22.0;
/// The picture's place inside a card: left, top, width, height.
const PICTURE: [f32; 4] = [8.0, 8.0, 220.0, 140.0];
const TITLE: &str = "Delfin Switcher (Slint)";

pub struct Switch {
    ui: Switcher,
    /// Only the windows of the program in front.
    same: bool,
    /// COSMIC's: the list of its launcher.
    list: CosmicLauncher,
    items: Vec<win::TaskWindow>,
    sel: usize,
    cols: usize,
    /// DWM thumbnail of each item.
    thumbs: Vec<Option<isize>>,
    open: bool,
    opened: Instant,
    hwnd: isize,
    /// Opened with Win+Tab: it stays until a window is chosen, or another one
    /// than this comes to the front.
    stays: Option<isize>,
    /// Ticks in a row on which Alt was up while the switcher was open.
    alt_up_ticks: u32,
}

pub fn setup() -> Result<Rc<RefCell<Switch>>, slint::PlatformError> {
    let ui = Switcher::new()?;
    crate::glass::dress(&ui);
    let list = CosmicLauncher::new()?;
    crate::glass::dress(&list);
    list.set_switching(true);
    let sw = Rc::new(RefCell::new(Switch {
        ui,
        list,
        same: false,
        items: Vec::new(),
        sel: 0,
        cols: 1,
        thumbs: Vec::new(),
        open: false,
        opened: Instant::now(),
        hwnd: 0,
        stays: None,
        alt_up_ticks: 0,
    }));
    let weak = Rc::downgrade(&sw);
    sw.borrow().ui.on_picked(move |i| {
        let Some(sw) = weak.upgrade() else { return };
        let mut sw = sw.borrow_mut();
        if (i.max(0) as usize) < sw.items.len() {
            sw.sel = i.max(0) as usize;
            sw.confirm();
        }
    });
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
    sw.borrow().ui.window().on_close_requested(move || {
        if let Some(mut sw) = weak.upgrade().as_ref().and_then(|sw| sw.try_borrow_mut().ok()) {
            sw.close();
        }
        slint::CloseRequestResponse::HideWindow
    });
    Ok(sw)
}

impl Switch {
    /// Win+Tab.
    pub fn overview(&mut self, s: &State) {
        if self.open {
            return self.close();
        }
        self.show(s, false);
        if self.open {
            self.stays = Some(win::foreground());
            win::SWITCHER_STAYS.store(true, Ordering::Relaxed);
        }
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
            K::Next | K::NextByWin | K::NextSame => self.sel = (self.sel + 1) % n,
            K::Prev | K::PrevByWin | K::PrevSame => self.sel = (self.sel + n - 1) % n,
            K::Up | K::Down if super::cosmic::on() => self.sel = if key == K::Up { self.sel + n - 1 } else { self.sel + 1 } % n,
            K::Up if self.sel >= self.cols => self.sel -= self.cols,
            K::Down if self.sel + self.cols < n => self.sel += self.cols,
            K::Up | K::Down => {}
            K::Confirm => return self.confirm(),
            K::Cancel => return self.close(),
        }
        self.ui.set_selected(self.sel as i32);
        self.list.invoke_go(self.sel as i32);
    }

    /// Alt was let go without us hearing of it (the hook missed the key, or
    /// was replaced): switch anyway, so the keys never stay taken.
    pub fn tick(&mut self) {
        if !self.open || self.opened.elapsed() < Duration::from_millis(300) {
            return;
        }
        if let Some(front) = self.stays {
            if win::foreground() != front {
                self.close();
            }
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
        let mut items: Vec<_> = win::task_windows(s.own_pid).into_iter().filter(|w| !s.desks.is_hidden(w.hwnd)).chain(win::windows_elsewhere().into_iter().filter(|_| super::cosmic::on())).collect();
        if self.same {
            let exe = |h: isize| s.win_exe.get(&h).filter(|e| !e.is_empty());
            let front = items.first().and_then(|w| exe(w.hwnd)).cloned();
            items.retain(|w| front.is_some() && exe(w.hwnd) == front.as_ref());
        }
        if items.is_empty() {
            return;
        }
        if super::cosmic::on() {
            return self.show_list(s, items, last);
        }
        let Some(panel) = s.panels.first() else { return };
        let (mon, scale) = (panel.monitor.rect, panel.ui.window().scale_factor());
        let n = items.len();
        let screen_w = (mon[2] - mon[0]) as f32 / scale;
        let max_cols = (((screen_w * 0.9 - 2.0 * PAD + GAP) / (CARD_W + GAP)).floor() as usize).max(1);
        self.cols = n.min(max_cols);
        let rows = n.div_ceil(self.cols);
        let w = 2.0 * PAD + self.cols as f32 * (CARD_W + GAP) - GAP;
        let h = 2.0 * PAD + rows as f32 * (CARD_H + GAP) - GAP;
        self.sel = if last { n - 1 } else { (n > 1) as usize };

        let rows_model: Vec<SwitchItem> = items
            .iter()
            .map(|t| {
                let icon = s.win_icons.get(&t.hwnd).and_then(|(_, img)| img.clone());
                SwitchItem {
                    title: t.title.clone().into(),
                    has_icon: icon.is_some(),
                    icon: icon.unwrap_or_default(),
                    letter: t.title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
                }
            })
            .collect();
        self.ui.set_items(ModelRc::new(VecModel::from(rows_model)));
        self.ui.set_cols(self.cols as i32);
        self.ui.set_selected(self.sel as i32);

        let window = self.ui.window();
        window.set_size(slint::LogicalSize::new(w, h));
        let (pw, ph) = ((w * scale).round() as i32, (h * scale).round() as i32);
        window.set_position(slint::PhysicalPosition::new(
            mon[0] + ((mon[2] - mon[0]) - pw) / 2,
            mon[1] + ((mon[3] - mon[1]) - ph) / 2,
        ));
        win::mask_alt_menu();
        let _ = self.ui.show();
        // (Looked up on every show: the styles don't survive a hide.)
        self.hwnd = win::find_window(TITLE).filter(|&h| win::pid_of(h) == s.own_pid).unwrap_or(0);
        if self.hwnd != 0 {
            // The hook drives it; no button on the panel.
            super::tool_window(self.hwnd, true);
            crate::glass::window_moved();
        }

        // Live pictures, fitted into the top of each card.
        self.thumbs = items
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if self.hwnd == 0 || t.minimized {
                    return None;
                }
                let id = win::thumb_register(self.hwnd, t.hwnd)?;
                let (sw, sh) = win::thumb_source_size(id);
                if sw <= 0 || sh <= 0 {
                    win::thumb_unregister(id);
                    return None;
                }
                let (col, row) = ((i % self.cols) as f32, (i / self.cols) as f32);
                let (x, y) = (PAD + col * (CARD_W + GAP) + PICTURE[0], PAD + row * (CARD_H + GAP) + PICTURE[1]);
                let fit = (PICTURE[2] / sw as f32).min(PICTURE[3] / sh as f32).min(1.0 / scale);
                let (tw, th) = (sw as f32 * fit, sh as f32 * fit);
                let (left, top) = (x + (PICTURE[2] - tw) / 2.0, y + (PICTURE[3] - th) / 2.0);
                let px = |v: f32| (v * scale).round() as i32;
                win::thumb_update(id, [px(left), px(top), px(left + tw), px(top + th)], 255, true);
                Some(id)
            })
            .collect();
        self.items = items;
        self.open = true;
        self.alt_up_ticks = 0;
        self.opened = Instant::now();
        win::SWITCHER_OPEN.store(true, Ordering::Relaxed);
    }

    /// COSMIC's switcher looks like its launcher, without the search field.
    fn show_list(&mut self, s: &State, items: Vec<win::TaskWindow>, last: bool) {
        const TITLE: &str = "Delfin COSMIC Launcher (Slint) 2";
        let Some(panel) = s.panels.first() else { return };
        let n = items.len();
        self.sel = if last { n - 1 } else { (n > 1) as usize };
        let rows = items
            .iter()
            .map(|t| {
                let exe = s.win_exe.get(&t.hwnd).map(|e| std::path::Path::new(e).file_stem().unwrap_or_default().to_string_lossy().to_string()).unwrap_or_default();
                super::cosmic::item(&t.title, &exe, s.win_icons.get(&t.hwnd).and_then(|i| i.1.clone()), true)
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
        win::SWITCHER_STAYS.store(false, Ordering::Relaxed);
        win::SWITCHER_BY_WIN.store(false, Ordering::Relaxed);
        self.stays = None;
        for id in self.thumbs.drain(..).flatten() {
            win::thumb_unregister(id);
        }
        if self.open {
            self.open = false;
            let _ = self.ui.hide();
            let _ = self.list.hide();
        }
        self.items.clear();
    }
}

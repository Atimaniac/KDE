//! Global shortcuts of the shell: the Windows key and its combinations,
//! Alt+Tab, Ctrl+Shift+Esc, the volume and media keys.
//!
//! `shell::win` registers them and runs the keyboard hook. Its thread hands
//! each key to the UI thread, which acts on it here.

use super::{extras, flyouts, pickers, switcher, Menus, Slot, State};
use crate::i18n::tr;
use crate::shell::startmenu::Launch;
use crate::shell::win::{self, Hotkey, MediaKey};
use crate::shell::{kbd, media, quick, snap};
use std::cell::RefCell;
use std::rc::Rc;

/// What the keys act on (UI thread only).
pub struct Ctx {
    pub state: Rc<RefCell<State>>,
    pub menus: Menus,
    pub fly: Rc<RefCell<flyouts::Flyouts>>,
    pub extra: Rc<RefCell<extras::Extras>>,
    pub switch: Rc<RefCell<switcher::Switch>>,
    pub pick: Rc<RefCell<pickers::Pickers>>,
    /// Windows that Win+D minimised (the next Win+D brings them back).
    shown_desktop: Vec<isize>,
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = const { RefCell::new(None) };
}

pub fn start(
    state: Rc<RefCell<State>>,
    menus: Menus,
    fly: Rc<RefCell<flyouts::Flyouts>>,
    extra: Rc<RefCell<extras::Extras>>,
    switch: Rc<RefCell<switcher::Switch>>,
    pick: Rc<RefCell<pickers::Pickers>>,
) {
    CTX.with(|c| *c.borrow_mut() = Some(Ctx { state, menus, fly, extra, switch, pick, shown_desktop: Vec::new() }));
    let (tx, rx) = std::sync::mpsc::channel::<Hotkey>();
    win::spawn_hotkeys(tx);
    std::thread::Builder::new()
        .name("delfin-keys".into())
        .spawn(move || {
            while let Ok(key) = rx.recv() {
                let _ = slint::invoke_from_event_loop(move || handle(key));
            }
        })
        .ok();
}

fn self_with(arg: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg(arg).spawn();
    }
}

impl Ctx {
    fn close_all(&self) {
        super::applets::close();
        self.fly.borrow_mut().close_all();
        self.extra.borrow_mut().close_all();
        self.menus.close();
    }

    /// Minimise the windows, but not `keep`.
    fn minimize(&mut self, keep: isize) {
        let own = self.state.borrow().own_pid;
        for t in win::task_windows(own).into_iter().filter(|t| !t.minimized && t.hwnd != keep) {
            win::minimize(t.hwnd);
            self.shown_desktop.push(t.hwnd);
        }
    }

    /// And back, in the order they were in: the one in front last.
    fn restore(&mut self) {
        for h in self.shown_desktop.drain(..).rev() {
            if win::is_window(h) {
                win::restore(h);
            }
        }
    }
}

/// The launcher, looking for this already.
pub fn search(text: String) {
    handle(Hotkey::Launcher);
    CTX.with(|c| {
        if let Ok(Some(c)) = c.try_borrow().as_deref() {
            c.menus.cosmic.borrow_mut().look_for(&text);
        }
    });
}

/// All windows, until one is chosen (the panel's button for it).
pub fn overview() {
    handle(Hotkey::Overview);
}

/// With the COSMIC look some of Windows' keys do what they do there.
fn as_cosmic(key: Hotkey) -> Hotkey {
    use super::cosmic::Key;
    use crate::shell::tiling::Dir;
    let dir = |d| match d {
        snap::Dir::Left => Dir::Left,
        snap::Dir::Right => Dir::Right,
        snap::Dir::Up => Dir::Up,
        snap::Dir::Down => Dir::Down,
    };
    match key {
        Hotkey::Snap(d) => Hotkey::Cosmic(Key::Focus(dir(d))),
        Hotkey::ToMonitor(d) => Hotkey::Cosmic(Key::Move(dir(d))),
        Hotkey::Pin(i) => Hotkey::Cosmic(Key::Desk(i)),
        Hotkey::QuickSettings => Hotkey::Cosmic(Key::Library),
        Hotkey::MinimizeAll => Hotkey::Cosmic(Key::Maximize),
        Hotkey::LauncherOrClose => Hotkey::Cosmic(Key::Close),
        Hotkey::LauncherOrStack => Hotkey::Cosmic(Key::Stack),
        Hotkey::LauncherOrResize => Hotkey::Cosmic(Key::Resize(true)),
        Hotkey::OverviewOrSwitch => Hotkey::Switch(win::SwitchKey::NextByWin),
        Hotkey::PowerMenu => Hotkey::Cosmic(Key::Swap),
        Hotkey::Run("magnify.exe") | Hotkey::EmojiOrZoom => Hotkey::Zoom(1),
        k => k,
    }
}

fn handle(key: Hotkey) {
    let key = if super::cosmic::on() { as_cosmic(key) } else { key };
    CTX.with(|c| {
        let Ok(mut c) = c.try_borrow_mut() else { return };
        let Some(c) = c.as_mut() else { return };
        match key {
            Hotkey::FileManager => win::spawn_self(None),
            Hotkey::Cosmic(super::cosmic::Key::Library) => {
                c.extra.borrow_mut().close_all();
                super::toggle_library(&c.state, &c.menus, &c.fly, 0);
            }
            Hotkey::Cosmic(super::cosmic::Key::LogOut) => {
                c.close_all();
                super::applets::ask_log_out(&c.state, &c.extra);
            }
            Hotkey::Raise(h) => win::switch_to(h),
            Hotkey::WindowMenu(h) => {
                c.close_all();
                // (The menu waits for a choice: nothing may stay borrowed.)
                let state = c.state.clone();
                slint::Timer::single_shot(std::time::Duration::from_millis(10), move || super::winmenu::open(&state, h, h != 0));
            }
            Hotkey::Zoom(by) => {
                crate::shell::zoom::step(by);
                c.extra.borrow_mut().show_zoom(&c.state.borrow());
            }
            Hotkey::WinUp => {
                super::cosmic::end_mode(&mut c.state.borrow_mut());
                c.extra.borrow_mut().show_mode(&c.state.borrow());
            }
            Hotkey::Cosmic(k) => {
                super::cosmic::key(&mut c.state.borrow_mut(), k);
                c.extra.borrow_mut().show_mode(&c.state.borrow());
            }
            Hotkey::Launcher | Hotkey::LauncherOrClose | Hotkey::LauncherOrStack | Hotkey::LauncherOrResize => {
                super::workspaces::close();
                c.extra.borrow_mut().close_all();
                super::toggle_launcher(&c.state, &c.menus, &c.fly, 0);
            }
            Hotkey::ShowDesktop => {
                if c.shown_desktop.is_empty() {
                    c.minimize(0);
                } else {
                    c.restore();
                }
            }
            Hotkey::MinimizeAll => c.minimize(0),
            Hotkey::RestoreAll => c.restore(),
            Hotkey::MinimizeOthers => {
                if c.shown_desktop.is_empty() {
                    c.minimize(win::foreground());
                } else {
                    c.restore();
                }
            }
            Hotkey::Clipboard | Hotkey::Emoji | Hotkey::EmojiOrZoom | Hotkey::Screens => {
                c.close_all();
                let (s, mut p) = (c.state.borrow(), c.pick.borrow_mut());
                match key {
                    Hotkey::Clipboard => p.clipboard(&s),
                    Hotkey::Emoji | Hotkey::EmojiOrZoom => p.open_emoji(&s),
                    _ => p.screens(&s),
                }
            }
            Hotkey::Overview if super::cosmic::on() => {
                c.close_all();
                super::workspaces::toggle(&c.state);
            }
            Hotkey::Overview | Hotkey::OverviewOrSwitch => {
                c.close_all();
                c.switch.borrow_mut().overview(&c.state.borrow());
            }
            Hotkey::Screenshot(full) => {
                if let Ok(exe) = std::env::current_exe() {
                    let mut cmd = std::process::Command::new(exe);
                    cmd.arg("--screenshot");
                    if !full && super::cosmic::on() {
                        cmd.arg("--pick");
                    }
                    if full {
                        cmd.arg("--full");
                    }
                    let _ = cmd.spawn();
                }
            }
            Hotkey::Workspace(next, take) => super::vdesk::push(match (next, take) {
                (false, false) => super::vdesk::Cmd::Prev,
                (true, false) => super::vdesk::Cmd::Next,
                (false, true) => super::vdesk::Cmd::TakePrev,
                (true, true) => super::vdesk::Cmd::TakeNext,
            }),
            Hotkey::ToMonitor(d) => snap::to_monitor(d),
            Hotkey::NextLayout => kbd::next(),
            Hotkey::Run(what) => {
                super::workspaces::close();
                super::launch(&Launch::Cmd(what.into()));
            }
            Hotkey::Switch(k) => {
                c.fly.borrow_mut().close_all();
                c.extra.borrow_mut().close_all();
                c.menus.close();
                super::applets::close();
                c.switch.borrow_mut().key(k, &c.state.borrow());
            }
            Hotkey::Media(k) => c.extra.borrow().media.send(match k {
                MediaKey::Next => media::Cmd::Next,
                MediaKey::Prev => media::Cmd::Prev,
                MediaKey::PlayPause => media::Cmd::TogglePlay,
                MediaKey::Stop => media::Cmd::Stop,
            }),
            Hotkey::Volume(step) => {
                let mut s = c.state.borrow_mut();
                // The default device may have just changed: act on the current one.
                s.volume = quick::Volume::open();
                if let Some(v) = &s.volume {
                    if step == 0 {
                        v.set_muted(!v.muted());
                    } else {
                        // 2 % a step, on a grid, like Windows.
                        v.set_level(((v.level() / 0.02).round() + step as f32) * 0.02);
                        if v.muted() && step > 0 {
                            v.set_muted(false);
                        }
                    }
                }
                super::show_status(&s);
                c.fly.borrow_mut().refresh_mixer(&s);
                c.extra.borrow_mut().show_volume(&s);
            }
            Hotkey::TaskManager => self_with("--taskmgr"),
            Hotkey::SystemInfo => super::launch(&Launch::Cmd("ms-settings:about".into())),
            Hotkey::Snap(d) => snap::key(d),
            Hotkey::Settings => super::launch(&Launch::Cmd("ms-settings:".into())),
            Hotkey::QuickSettings => {
                c.fly.borrow_mut().close_all();
                c.extra.borrow_mut().toggle_quick(&c.state.borrow());
            }
            Hotkey::Notifications => {
                c.fly.borrow_mut().close_all();
                c.extra.borrow_mut().toggle_centre(&c.state.borrow());
            }
            Hotkey::PowerMenu => {
                let at = flyouts::Anchor::of(&c.state.borrow(), 0);
                if let Some(mut at) = at {
                    at.x = at.monitor[0]; // above the launcher button
                    let cmd = |c: &str| flyouts::Cmd::Launch(Launch::Cmd(c.to_string()));
                    let hidden = |c: &str| flyouts::Cmd::Hidden(c.to_string());
                    let items = vec![
                        (tr("Installed apps").to_string(), cmd("ms-settings:appsfeatures")),
                        (tr("System").to_string(), cmd("ms-settings:about")),
                        (tr("Device Manager").to_string(), cmd("devmgmt.msc")),
                        (tr("Terminal").to_string(), cmd("wt.exe")),
                        (tr("Task Manager").to_string(), flyouts::Cmd::SelfArg("--taskmgr")),
                        (tr("Settings").to_string(), cmd("ms-settings:")),
                        ("Delfin".to_string(), cmd("delfin")),
                        // Signing out and shutting down are in the launcher, where they take two clicks.
                        (tr("Lock").to_string(), hidden("rundll32.exe user32.dll,LockWorkStation")),
                    ];
                    c.fly.borrow_mut().open_menu(at, "Delfin", items);
                }
            }
            Hotkey::Pin(i) => {
                // Like a click on the pin: switch to its window, or start it.
                let s = c.state.borrow();
                let Some(pin) = s.pins.get(i) else { return };
                let window = s.panels.first().and_then(|p| {
                    p.slots.iter().find_map(|slot| match slot {
                        Slot::Pin { index, windows } if *index == i => windows.first().copied(),
                        _ => None,
                    })
                });
                match window {
                    Some(h) => win::switch_to(h),
                    None => super::launch(&pin.target),
                }
            }
        }
    });
}

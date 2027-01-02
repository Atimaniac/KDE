//! Global shortcuts of the shell: the Windows key and its combinations,
//! Alt+Tab, Ctrl+Shift+Esc, the volume and media keys.
//!
//! `shell::win` registers them and runs the keyboard hook. Its thread hands
//! each key to the UI thread, which acts on it here.

use super::{extras, flyouts, pickers, switcher, Menus, State};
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
                let _ = slint::invoke_from_event_loop(move || {
                    handle(key);
                    win::pulse();
                });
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

/// The launcher or the library, looking for this already.
pub fn search(text: String, library: bool) {
    handle(if library { Hotkey::Cosmic(super::cosmic::Key::Library) } else { Hotkey::Launcher });
    CTX.with(|c| {
        if let Ok(Some(c)) = c.try_borrow().as_deref() {
            c.menus.cosmic.borrow_mut().look_for(&text, library);
        }
    });
}

/// All windows, until one is chosen (the panel's button for it).
pub fn overview() {
    handle(Hotkey::Overview);
}

/// Some of Windows' keys do what they do in COSMIC.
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
    let key = as_cosmic(key);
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
            Hotkey::Launcher => {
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
            Hotkey::RestoreAll => c.restore(),
            Hotkey::MinimizeOthers => {
                if c.shown_desktop.is_empty() {
                    c.minimize(win::foreground());
                } else {
                    c.restore();
                }
            }
            Hotkey::Clipboard | Hotkey::Emoji | Hotkey::Screens => {
                c.close_all();
                let (s, mut p) = (c.state.borrow(), c.pick.borrow_mut());
                match key {
                    Hotkey::Clipboard => p.clipboard(&s),
                    Hotkey::Emoji => p.open_emoji(&s),
                    _ => p.screens(&s),
                }
            }
            Hotkey::Overview => {
                c.close_all();
                super::workspaces::toggle(&c.state);
            }
            Hotkey::Screenshot(full) => {
                if let Ok(exe) = std::env::current_exe() {
                    let mut cmd = std::process::Command::new(exe);
                    cmd.arg("--screenshot");
                    if !full {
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
                c.extra.borrow_mut().show_volume(&s);
            }
            Hotkey::TaskManager => self_with("--taskmgr"),
            Hotkey::SystemInfo => super::launch(&Launch::Cmd("ms-settings:about".into())),
            Hotkey::Settings => super::launch(&Launch::Cmd("ms-settings:".into())),
            Hotkey::Notifications => {
                c.close_all();
                super::applets::toggle(super::applets::Kind::Notifications, 0, &c.state, &c.extra);
            }
            // (`as_cosmic` made something else of these.)
            Hotkey::Snap(_)
            | Hotkey::ToMonitor(_)
            | Hotkey::Pin(_)
            | Hotkey::QuickSettings
            | Hotkey::MinimizeAll
            | Hotkey::LauncherOrClose
            | Hotkey::LauncherOrStack
            | Hotkey::LauncherOrResize
            | Hotkey::OverviewOrSwitch
            | Hotkey::PowerMenu
            | Hotkey::EmojiOrZoom => {}
        }
    });
}

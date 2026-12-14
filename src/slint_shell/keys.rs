//! Global shortcuts of the shell: the Windows key and its combinations,
//! Alt+Tab, Ctrl+Shift+Esc, the volume and media keys.
//!
//! `shell::win` registers them and runs the keyboard hook (the same code the
//! egui shell uses). Its thread hands each key to the UI thread, which acts
//! on it here.

use super::{flyouts, launcher, switcher, Launcher, Slot, State};
use crate::i18n::tr;
use crate::shell::startmenu::Launch;
use crate::shell::win::{self, Hotkey, MediaKey};
use crate::shell::{media, quick, snap};
use std::cell::RefCell;
use std::rc::Rc;

/// What the keys act on (UI thread only).
pub struct Ctx {
    pub state: Rc<RefCell<State>>,
    pub menu: Rc<RefCell<launcher::Menu>>,
    pub launcher: slint::Weak<Launcher>,
    pub fly: Rc<RefCell<flyouts::Flyouts>>,
    pub switch: Rc<RefCell<switcher::Switch>>,
    media: media::Media,
    /// Windows that Win+D minimised (the next Win+D brings them back).
    shown_desktop: Vec<isize>,
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = const { RefCell::new(None) };
}

pub fn start(
    state: Rc<RefCell<State>>,
    menu: Rc<RefCell<launcher::Menu>>,
    launcher: slint::Weak<Launcher>,
    fly: Rc<RefCell<flyouts::Flyouts>>,
    switch: Rc<RefCell<switcher::Switch>>,
) {
    // The media thread repaints an egui context on a change; nothing draws this one.
    let nobody = eframe::egui::Context::default();
    let media = media::Media::start(nobody.clone());
    CTX.with(|c| *c.borrow_mut() = Some(Ctx { state, menu, launcher, fly, switch, media, shown_desktop: Vec::new() }));
    let (tx, rx) = std::sync::mpsc::channel::<Hotkey>();
    win::spawn_hotkeys(tx, nobody);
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

fn handle(key: Hotkey) {
    CTX.with(|c| {
        let Ok(mut c) = c.try_borrow_mut() else { return };
        let Some(c) = c.as_mut() else { return };
        match key {
            Hotkey::FileManager => win::spawn_self(None),
            Hotkey::Launcher => {
                if let Some(l) = c.launcher.upgrade() {
                    super::toggle_launcher(&c.state, &c.menu, &l, &c.fly, 0);
                }
            }
            Hotkey::ShowDesktop => {
                if c.shown_desktop.is_empty() {
                    let own = c.state.borrow().own_pid;
                    for t in win::task_windows(own).into_iter().filter(|t| !t.minimized) {
                        win::minimize(t.hwnd);
                        c.shown_desktop.push(t.hwnd);
                    }
                } else {
                    // Back in the order they were in: the one in front last.
                    for h in c.shown_desktop.drain(..).rev() {
                        if win::is_window(h) {
                            win::restore(h);
                        }
                    }
                }
            }
            Hotkey::Switch(k) => {
                c.fly.borrow_mut().close_all();
                if let Some(l) = c.launcher.upgrade() {
                    launcher::close_launcher(&l, &mut c.menu.borrow_mut());
                }
                c.switch.borrow_mut().key(k, &c.state.borrow());
            }
            Hotkey::Media(k) => c.media.send(match k {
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
            }
            Hotkey::TaskManager => self_with("--taskmgr"),
            Hotkey::SystemInfo => super::launch(&Launch::Cmd("ms-settings:about".into())),
            Hotkey::Snap(d) => snap::key(d),
            Hotkey::Settings => super::launch(&Launch::Cmd("ms-settings:".into())),
            Hotkey::QuickSettings => {
                let s = c.state.borrow();
                if let Some(mut at) = flyouts::Anchor::of(&s, 0) {
                    at.x = at.monitor[2]; // the right corner, where the speaker is
                    c.fly.borrow_mut().toggle_mixer(at, &s);
                }
            }
            // The notification centre isn't in the Slint shell yet.
            Hotkey::Notifications => {}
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

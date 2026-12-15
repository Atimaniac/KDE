//! The shell's small windows besides the launcher and the menus: quick
//! settings, notifications (the centre and the pop-up of a new one), the
//! volume display, tooltips and window previews.
//!
//! Those that take the focus (quick settings, the centre) open and close like
//! the other flyouts. The rest must never take it, least of all from a game:
//! Windows gives it to a window that is shown, so these are shown once, at the
//! start, outside the screen, and only moved in and out of sight.

use super::flyouts::{Anchor, Fly, Flyouts};
use super::{image_from_rgba, launch, panel_h, NotifCard, NotificationCentre, Preview, QuickSettings, QuickTile, Slot, State, ToastPopup, Tooltip, VolumeDisplay};
use crate::i18n::{tr, trf};
use crate::settings::ico;
use crate::shell::panelcfg::PanelCfg;
use crate::shell::startmenu::Launch;
use crate::shell::{media, notify, quick, source, toast_activate, tray, usb, win};
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

const QUICK_W: f32 = 400.0;
const NOTIF_W: f32 = 400.0;
const NOTIF_H: f32 = 620.0;
const TOAST_W: f32 = 380.0;
/// How long a new notification stays on screen.
const TOAST_TIME: Duration = Duration::from_secs(6);
const OSD_SIZE: (f32, f32) = (300.0, 56.0);
const OSD_TIME: Duration = Duration::from_millis(1600);
const PREVIEW_SIZE: (f32, f32) = (300.0, 214.0);
const HOVER_DELAY: Duration = Duration::from_millis(450);

pub const POWER: [&str; 4] = ["Lock", "Log Out", "Restart", "Shut Down"];
pub const POWER_GLYPHS: [&str; 4] = [ico::LOCK, "M14 4 H5 V20 H14 M10 12 H21 M17 8 L21 12 L17 16", ico::RESTART, ico::POWER];

/// Lock, log out, restart, shut down.
pub fn power(i: usize) {
    win::run_hidden(match i {
        0 => "rundll32.exe user32.dll,LockWorkStation",
        1 => "shutdown /l",
        2 => "shutdown /r /t 0",
        _ => "shutdown /s /t 0",
    });
}

/// A window that never takes the focus.
struct Ghost {
    title: &'static str,
    hwnd: isize,
    seen: bool,
}

impl Ghost {
    fn new(title: &'static str, window: &slint::Window, show: impl FnOnce() -> Result<(), slint::PlatformError>) -> Ghost {
        window.set_position(slint::PhysicalPosition::new(-30000, -30000));
        let _ = show();
        Ghost { title, hwnd: 0, seen: false }
    }

    /// Once Windows knows it: no taskbar button, no focus.
    fn settle(&mut self) {
        if self.hwnd == 0 {
            self.hwnd = win::find_window(self.title).filter(|&h| win::pid_of(h) == std::process::id()).unwrap_or(0);
            if self.hwnd != 0 {
                super::tool_window(self.hwnd, true);
            }
        }
    }

    fn at(&mut self, window: &slint::Window, w: f32, h: f32, pos: slint::PhysicalPosition) {
        self.settle();
        window.set_size(slint::LogicalSize::new(w, h));
        window.set_position(pos);
        self.seen = true;
        if self.hwnd != 0 {
            win::panel_on_top(self.hwnd);
        }
        crate::glass::window_moved();
    }

    fn away(&mut self, window: &slint::Window) {
        if self.seen {
            self.seen = false;
            window.set_position(slint::PhysicalPosition::new(-30000, -30000));
        }
    }
}

/// What the pointer rests on.
#[derive(Clone, PartialEq)]
enum Over {
    Window(isize),
    Text(String),
}

/// How much of a track was played, 0 to 1.
fn played(t: &media::Track) -> f32 {
    if t.duration > 0.0 { (t.position_now() / t.duration) as f32 } else { 0.0 }
}

/// The windows a program can be found by.
fn candidates(s: &State) -> Vec<source::Candidate> {
    win::task_windows(s.own_pid)
        .into_iter()
        .map(|w| source::Candidate { exe: s.win_exe.get(&w.hwnd).cloned().unwrap_or_default(), hwnd: w.hwnd, title: w.title })
        .collect()
}

pub struct Extras {
    /// The cover shown on the panel.
    panel_art: Option<u64>,
    quick: QuickSettings,
    quick_fly: Fly,
    /// The height it was last given.
    quick_h: std::cell::Cell<f32>,
    bright: quick::Brightness,
    editing: bool,
    hidden_tiles: u16,
    tiles: Rc<VecModel<QuickTile>>,
    armed: Option<(usize, Instant)>,
    pub media: media::Media,
    art: Option<(u64, Image)>,

    centre: NotificationCentre,
    centre_fly: Fly,
    cards: Rc<VecModel<NotifCard>>,
    notifier: notify::Notifier,
    pub dnd: bool,
    logos: HashMap<String, Image>,
    toast: ToastPopup,
    toast_ghost: Ghost,
    queue: VecDeque<notify::Toast>,
    toast_now: Option<(notify::Toast, Instant)>,

    osd: VolumeDisplay,
    osd_ghost: Ghost,
    osd_at: Option<Instant>,
    tip: Tooltip,
    tip_ghost: Ghost,
    preview: Preview,
    preview_ghost: Ghost,
    thumb: Option<isize>,
    /// Where the pointer is on the panel, since when, and the place above it.
    over: Option<(Over, Instant, Anchor)>,
    /// When it left (the preview waits a moment, so the pointer can go into it).
    left: Option<Instant>,
    pointer_in_preview: bool,

    usb_mask: u32,
    pub usb_drives: Vec<usb::Drive>,
    eject: Option<Receiver<(String, Result<(), String>)>>,
}

// Bits of `PanelCfg::hidden_tiles`.
const FILES: i32 = 0;
const TERMINAL: i32 = 1;
const TASKS: i32 = 2;
const NET: i32 = 3;
const DND: i32 = 4;
const SHOT: i32 = 5;

const BELL: &str = "M6 17 V11 A6 6 0 0 1 18 11 V17 L20 19 H4 Z M10 21.5 H14";
const TERMINAL_GLYPH: &str = "M3 5 H21 V19 H3 Z M7 9 L10 12 L7 15 M12 15 H17";
const SHOT_GLYPH: &str = "M4 9 V4 H9 M15 4 H20 V9 M20 15 V20 H15 M9 20 H4 V15 M9 12 H15 M12 9 V15";

fn self_with(args: &[&str]) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).args(args).spawn();
    }
}

fn strings(v: &[&'static str]) -> ModelRc<SharedString> {
    crate::ui::list(v.iter().map(|s| SharedString::from(tr(s))).collect())
}

pub fn setup(state: &Rc<RefCell<State>>, fly: &Rc<RefCell<Flyouts>>) -> Result<Rc<RefCell<Extras>>, slint::PlatformError> {
    let quick_ui = QuickSettings::new()?;
    let centre = NotificationCentre::new()?;
    let (toast, osd, tip, preview) = (ToastPopup::new()?, VolumeDisplay::new()?, Tooltip::new()?, Preview::new()?);
    crate::glass::dress(&quick_ui);
    crate::glass::dress(&centre);
    crate::glass::dress(&toast);
    crate::glass::dress(&osd);
    crate::glass::dress(&tip);
    crate::glass::dress(&preview);
    let tiles = Rc::new(VecModel::<QuickTile>::default());
    let cards = Rc::new(VecModel::<NotifCard>::default());
    quick_ui.set_tiles(ModelRc::from(tiles.clone()));
    quick_ui.set_power(strings(&POWER));
    quick_ui.set_power_glyphs(crate::ui::list(POWER_GLYPHS.iter().map(|g| SharedString::from(*g)).collect()));
    quick_ui.set_edit_hint(tr("Click the tiles you want to see, then the pencil again.").into());
    quick_ui.set_armed_text(tr("Click again to confirm").into());
    centre.set_cards(ModelRc::from(cards.clone()));
    centre.set_heading(tr("Notifications").into());
    centre.set_dnd_text(tr("Do not disturb").into());
    centre.set_clear_text(tr("Clear all").into());

    let x = Rc::new(RefCell::new(Extras {
        quick: quick_ui,
        quick_fly: Fly::new("Delfin Quick Settings (Slint)"),
        quick_h: Default::default(),
        panel_art: None,
        bright: quick::Brightness::start(),
        editing: false,
        hidden_tiles: PanelCfg::load().hidden_tiles,
        tiles,
        armed: None,
        media: media::Media::start(),
        art: None,
        centre,
        centre_fly: Fly::new("Delfin Notifications (Slint)"),
        cards,
        notifier: notify::Notifier::start(),
        dnd: false,
        logos: HashMap::new(),
        toast_ghost: Ghost::new("Delfin Toast (Slint)", toast.window(), || toast.show()),
        toast,
        queue: VecDeque::new(),
        toast_now: None,
        osd_ghost: Ghost::new("Delfin Volume (Slint)", osd.window(), || osd.show()),
        osd,
        osd_at: None,
        tip_ghost: Ghost::new("Delfin Tooltip (Slint)", tip.window(), || tip.show()),
        tip,
        preview_ghost: Ghost::new("Delfin Preview (Slint)", preview.window(), || preview.show()),
        preview,
        thumb: None,
        over: None,
        left: None,
        pointer_in_preview: false,
        usb_mask: 0,
        usb_drives: Vec::new(),
        eject: None,
    }));
    wire(&x, state, fly);
    Ok(x)
}

fn wire(x: &Rc<RefCell<Extras>>, state: &Rc<RefCell<State>>, fly: &Rc<RefCell<Flyouts>>) {
    let e = x.borrow();
    /// Connect a callback: `$x` is this, `$s` the panel's state.
    macro_rules! on {
        ($ui:ident . $name:ident, |$x:ident, $s:ident $(, $arg:ident)*| $body:expr) => {{
            let (weak, st) = (Rc::downgrade(x), state.clone());
            e.$ui.$name(move |$($arg),*| {
                let Some(x) = weak.upgrade() else { return };
                #[allow(unused_mut)]
                let (Ok(mut $x), Ok(mut $s)) = (x.try_borrow_mut(), st.try_borrow_mut()) else { return };
                let _ = &mut $s;
                $body;
            });
        }};
    }
    on!(quick.on_tile, |x, s, id| x.tile(&s, id));
    on!(quick.on_set_brightness, |x, s, v| {
        x.bright.set(v as u32);
        x.quick.set_brightness(v)
    });
    on!(quick.on_set_volume, |x, s, v| {
        if let Some(vol) = &s.volume {
            vol.set_level(v as f32 / 100.0);
            if vol.muted() && v > 0 {
                vol.set_muted(false);
            }
        }
        super::show_status(&s);
        x.refresh_quick(&s)
    });
    on!(quick.on_mute, |x, s| {
        if let Some(vol) = &s.volume {
            vol.set_muted(!vol.muted());
        }
        super::show_status(&s);
        x.refresh_quick(&s)
    });
    on!(quick.on_media, |x, s, what| {
        if what == 4 {
            x.close_quick();
        }
        x.media_do(&s, what)
    });
    on!(quick.on_seek, |x, s, at| if let Some(t) = x.media.current() {
        x.media.send(media::Cmd::Seek(t.duration * at as f64 / 1000.0));
    });
    on!(quick.on_edit, |x, s| {
        x.editing = !x.editing;
        x.refresh_quick(&s);
        x.fit_quick(&s)
    });
    on!(quick.on_settings, |x, s| {
        x.close_quick();
        launch(&Launch::Cmd("ms-settings:".into()))
    });
    on!(quick.on_power_clicked, |x, s, i| {
        let i = i.max(0) as usize;
        // Locking does no harm; the others take two clicks.
        if i == 0 || x.armed.is_some_and(|(j, t)| j == i && t.elapsed() < Duration::from_secs(3)) {
            x.close_quick();
            power(i);
        } else {
            x.armed = Some((i, Instant::now()));
            x.quick.set_armed(i as i32);
        }
    });
    on!(quick.on_close_requested, |x, s| x.close_quick());
    {
        // The mixer is another flyout: it opens where this one was.
        let (weak, st, f) = (Rc::downgrade(x), state.clone(), fly.clone());
        e.quick.on_mixer(move || {
            let Some(x) = weak.upgrade() else { return };
            x.borrow_mut().close_quick();
            let s = st.borrow();
            if let Some(mut at) = Anchor::of(&s, 0) {
                at.x = at.monitor[2];
                f.borrow_mut().toggle_mixer(at, &s);
            }
        });
    }
    on!(centre.on_set_dnd, |x, s, on| {
        x.dnd = on;
        x.centre.set_dnd(on);
        x.show_bell(&s)
    });
    on!(centre.on_clear, |x, s| {
        x.notifier.clear();
        x.refresh_centre();
        x.show_bell(&s)
    });
    on!(centre.on_opened, |x, s, id| {
        let t = x.notifier.all().into_iter().find(|t| t.id == id as u32);
        x.close_centre();
        if let Some(t) = t {
            x.open_notification(&s, &t, None);
        }
    });
    on!(centre.on_dismissed, |x, s, id| {
        x.notifier.remove(id as u32);
        x.refresh_centre();
        x.show_bell(&s)
    });
    on!(centre.on_action, |x, s, id, i| {
        let t = x.notifier.all().into_iter().find(|t| t.id == id as u32);
        x.close_centre();
        if let Some(t) = t {
            x.open_notification(&s, &t, Some(i.max(0) as usize));
        }
    });
    on!(centre.on_close_requested, |x, s| x.close_centre());
    on!(toast.on_opened, |x, s| if let Some((t, _)) = x.toast_now.take() {
        x.open_notification(&s, &t, None);
    });
    on!(toast.on_dismissed, |x, s| if let Some((t, _)) = x.toast_now.take() {
        if let Some(b) = &t.balloon {
            tray::balloon_done(b, false);
        }
        if t.id != 0 {
            x.notifier.remove(t.id);
        }
    });
    on!(toast.on_action, |x, s, i| if let Some((t, _)) = x.toast_now.take() {
        x.open_notification(&s, &t, Some(i.max(0) as usize));
    });
    on!(preview.on_picked, |x, s| if let Some((Over::Window(h), ..)) = x.over.take() {
        x.hide_preview();
        win::switch_to(h);
    });
    on!(preview.on_closed, |x, s| if let Some((Over::Window(h), ..)) = x.over.take() {
        x.hide_preview();
        win::close(h);
    });
    on!(preview.on_pointer, |x, s, inside| {
        x.pointer_in_preview = inside;
        if !inside {
            x.left = Some(Instant::now());
        }
    });
    // Closed by the system (Alt+F4): Slint hides the window, we note it.
    let weak = Rc::downgrade(x);
    e.quick.window().on_close_requested(move || {
        if let Some(mut x) = weak.upgrade().as_ref().and_then(|x| x.try_borrow_mut().ok()) {
            x.quick_fly.open = false;
        }
        slint::CloseRequestResponse::HideWindow
    });
    let weak = Rc::downgrade(x);
    e.centre.window().on_close_requested(move || {
        if let Some(mut x) = weak.upgrade().as_ref().and_then(|x| x.try_borrow_mut().ok()) {
            x.centre_fly.open = false;
        }
        slint::CloseRequestResponse::HideWindow
    });
    for w in [e.toast.window(), e.osd.window(), e.tip.window(), e.preview.window()] {
        w.on_close_requested(|| slint::CloseRequestResponse::KeepWindowShown);
    }
}

impl Extras {
    pub fn close_all(&mut self) {
        self.close_quick();
        self.close_centre();
        self.over = None;
        self.hide_preview();
        self.tip_ghost.away(self.tip.window());
    }

    /// The settings were changed.
    pub fn reload(&mut self) {
        self.hidden_tiles = PanelCfg::load().hidden_tiles;
    }

    // ------------------------------------------------------------- quick settings

    fn close_quick(&mut self) {
        if self.quick_fly.open {
            self.quick_fly.closing();
            let _ = self.quick.hide();
        }
    }

    pub fn toggle_quick(&mut self, s: &State) {
        if self.quick_fly.open {
            return self.close_quick();
        }
        self.close_all();
        self.editing = false;
        self.armed = None;
        self.quick.set_armed(-1);
        s.wifi.scan();
        self.refresh_quick(s);
        self.quick_fly.open = true;
        self.fit_quick(s);
        let _ = self.quick.show();
        self.quick_fly.shown();
        self.quick.invoke_focus_keys();
    }

    /// As high as its contents, in the corner above the panel.
    fn fit_quick(&self, s: &State) {
        let Some(at) = Anchor::of(s, 0).filter(|_| self.quick_fly.open) else { return };
        let h = self.quick.get_wanted_height();
        self.quick_h.set(h);
        let w = self.quick.window();
        w.set_size(slint::LogicalSize::new(QUICK_W, h));
        w.set_position(at.place(QUICK_W, h, None));
        crate::glass::window_moved();
    }

    fn tile(&mut self, s: &State, id: i32) {
        if self.editing {
            self.hidden_tiles ^= 1 << id;
            let mut c = PanelCfg::load();
            c.hidden_tiles = self.hidden_tiles;
            c.save();
            return self.refresh_quick(s);
        }
        match id {
            DND => {
                self.dnd = !self.dnd;
                self.show_bell(s);
                return self.refresh_quick(s);
            }
            NET => launch(&Launch::Cmd("ms-settings:network".into())),
            FILES => win::spawn_self(None),
            TERMINAL => launch(&Launch::Cmd("wt.exe".into())),
            TASKS => self_with(&["--taskmgr"]),
            _ => {
                // After the flyout is gone from the screen.
                slint::Timer::single_shot(Duration::from_millis(400), || self_with(&["--screenshot"]));
            }
        }
        self.close_quick();
    }

    fn refresh_quick(&mut self, s: &State) {
        let ui = &self.quick;
        let wifi = {
            let w = s.wifi.state.lock().unwrap_or_else(|p| p.into_inner());
            w.networks.iter().find(|n| n.connected).map(|n| n.ssid.clone())
        };
        let (net, icon, on) = match (&s.wired, wifi) {
            (Some(n), _) => (n.clone(), ico::ETHERNET, true),
            (None, Some(n)) => (n, ico::WIFI, true),
            (None, None) => (tr("Not connected").to_string(), ico::GLOBE, false),
        };
        let tile = |id: i32, title: &str, sub: &str, glyph: &str, on: bool| QuickTile {
            id,
            title: title.into(),
            sub: sub.into(),
            glyph: glyph.into(),
            on,
            off_list: self.hidden_tiles & (1 << id) != 0,
        };
        let all = vec![
            tile(NET, tr("Network"), &net, icon, on),
            tile(DND, tr("Do not disturb"), if self.dnd { tr("On") } else { tr("Off") }, BELL, self.dnd),
            tile(FILES, tr("Files"), "", ico::FOLDER, false),
            tile(TERMINAL, tr("Terminal"), "", TERMINAL_GLYPH, false),
            tile(SHOT, tr("Screenshot"), "", SHOT_GLYPH, false),
            tile(TASKS, tr("Task Manager"), "", ico::SLIDERS, false),
        ];
        let shown = all.into_iter().filter(|t| self.editing || !t.off_list).collect();
        crate::ui::sync_rows(&self.tiles, shown);
        ui.set_editing(self.editing);
        let bright = *self.bright.value.lock().unwrap_or_else(|p| p.into_inner());
        ui.set_has_brightness(bright.is_some());
        ui.set_brightness(bright.unwrap_or(0) as i32);
        let vol = s.volume.as_ref().map(|v| ((v.level() * 100.0).round() as i32, v.muted()));
        ui.set_has_volume(vol.is_some());
        let (level, muted) = vol.unwrap_or_default();
        ui.set_volume(level);
        ui.set_muted(muted);
        let battery = quick::battery().map(|(p, charging)| format!("{p}%  {}", if charging { tr("Charging") } else { tr("On battery") })).unwrap_or_default();
        ui.set_battery(battery.into());

        let track = self.media.current().filter(|t| !t.title.is_empty());
        ui.set_has_track(track.is_some());
        if let Some(t) = track {
            ui.set_track(t.title.as_str().into());
            ui.set_artist(if t.artist.is_empty() { t.app.as_str() } else { t.artist.as_str() }.into());
            ui.set_playing(t.playing);
            ui.set_played(played(&t));
            let known = t.duration > 0.0;
            ui.set_time(if known { media::fmt_time(t.position_now()) } else { String::new() }.into());
            ui.set_time_left(if known { format!("-{}", media::fmt_time(t.duration - t.position_now())) } else { String::new() }.into());
            ui.set_can_seek(known && t.can_seek);
            ui.set_can_shuffle(t.can_shuffle);
            ui.set_shuffle(t.shuffle);
            ui.set_can_repeat(t.can_repeat);
            ui.set_repeat(match t.repeat {
                media::Repeat::Off => 0,
                media::Repeat::List => 1,
                media::Repeat::Track => 2,
            });
            if self.art.as_ref().is_none_or(|a| a.0 != t.art_gen) {
                self.art = t.art.as_ref().and_then(|a| image_from_rgba(a.0, a.1, &a.2)).map(|i| (t.art_gen, i));
                ui.set_art(self.art.as_ref().map(|a| a.1.clone()).unwrap_or_default());
            }
            ui.set_has_art(self.art.is_some());
        }
    }

    // ------------------------------------------------------------- what is playing

    /// The player on the panel.
    fn show_media(&mut self, s: &State) {
        let Some(ui) = s.panels.first().map(|p| &p.ui) else { return };
        let Some(t) = self.media.current().filter(|t| !t.title.is_empty()) else {
            if ui.get_media() {
                ui.set_media(false);
            }
            return;
        };
        ui.set_media_title(t.title.as_str().into());
        ui.set_media_artist(if t.artist.is_empty() { t.app.as_str() } else { t.artist.as_str() }.into());
        ui.set_media_playing(t.playing);
        // In steps of half a percent: each change draws.
        let part = (played(&t) * 200.0).round() / 200.0;
        ui.set_media_played(part);
        ui.set_media_time(if t.duration > 0.0 { format!("-{}", media::fmt_time(t.duration - t.position_now())) } else { String::new() }.into());
        ui.set_media_tip(trf("Go to {}\nRight-click: player controls", &[&if t.app.is_empty() { tr("the player") } else { t.app.as_str() }]).into());
        if self.panel_art != Some(t.art_gen) {
            self.panel_art = Some(t.art_gen);
            let art = t.art.as_ref().and_then(|a| image_from_rgba(a.0, a.1, &a.2));
            ui.set_media_has_art(art.is_some());
            ui.set_media_art(art.unwrap_or_default());
        }
        ui.set_media(true);
    }

    /// The buttons of the player (here and on the panel).
    pub fn media_do(&mut self, s: &State, what: i32) {
        let now = self.media.current();
        self.media.send(match what {
            -1 => media::Cmd::Prev,
            1 => media::Cmd::Next,
            2 => media::Cmd::Shuffle(!now.is_some_and(|t| t.shuffle)),
            3 => media::Cmd::Repeat(match now.map(|t| t.repeat).unwrap_or_default() {
                media::Repeat::Off => media::Repeat::List,
                media::Repeat::List => media::Repeat::Track,
                media::Repeat::Track => media::Repeat::Off,
            }),
            4 => return self.go_to_player(s),
            _ => media::Cmd::TogglePlay,
        });
    }

    /// Bring up the window that plays, and in a browser the tab that plays.
    fn go_to_player(&mut self, s: &State) {
        let Some(track) = self.media.current() else { return };
        let wins = source::player_windows(&track.source, &track.title, candidates(s));
        let Some(first) = wins.first() else {
            // A Store app playing in the background: start (show) it.
            if track.source.contains('!') {
                win::activate_packaged(&track.source);
            }
            return;
        };
        // The window right away (the click gives the panel the right to).
        win::switch_to(first.hwnd);
        let title = track.title.to_lowercase();
        let showing = !title.is_empty() && first.title.to_lowercase().contains(&title);
        let browsers: Vec<isize> = wins.iter().filter(|w| source::is_browser(&source::stem(&w.exe))).map(|w| w.hwnd).collect();
        if !browsers.is_empty() && !showing {
            // The tab on another thread: the browser can take a moment to answer.
            let shown = first.hwnd;
            std::thread::spawn(move || {
                if let Some(h) = source::select_tab(&browsers, &track.title, &track.artist).filter(|&h| h != shown) {
                    win::switch_to(h);
                }
            });
        }
    }

    // ------------------------------------------------------------- notifications

    fn close_centre(&mut self) {
        if self.centre_fly.open {
            self.centre_fly.closing();
            let _ = self.centre.hide();
        }
    }

    pub fn toggle_centre(&mut self, s: &State) {
        if self.centre_fly.open {
            return self.close_centre();
        }
        self.close_all();
        let Some(at) = Anchor::of(s, 0) else { return };
        self.toast_now = None;
        self.refresh_centre();
        let room = (at.monitor[3] - at.monitor[1]) as f32 / at.scale - panel_h() - 40.0;
        let h = NOTIF_H.min(room);
        let w = self.centre.window();
        w.set_size(slint::LogicalSize::new(NOTIF_W, h));
        w.set_position(at.place(NOTIF_W, h, None));
        let _ = self.centre.show();
        self.centre_fly.open = true;
        self.centre_fly.shown();
        self.centre.invoke_focus_keys();
    }

    fn card(&mut self, t: &notify::Toast) -> NotifCard {
        if !self.logos.contains_key(&t.aumid) {
            if let Some(img) = t.icon.as_ref().and_then(|i| image_from_rgba(i.0, i.1, &i.2)) {
                self.logos.insert(t.aumid.clone(), img);
            }
        }
        let icon = self.logos.get(&t.aumid).cloned();
        NotifCard {
            id: t.id as i32,
            app: t.app.as_str().into(),
            when: notify::ago(t.time).into(),
            title: t.title.as_str().into(),
            body: t.body.lines().take(6).collect::<Vec<_>>().join("\n").into(),
            has_icon: icon.is_some(),
            icon: icon.unwrap_or_default(),
            actions: crate::ui::list(t.details.actions.iter().map(|a| a.label.as_str().into()).collect()),
        }
    }

    fn refresh_centre(&mut self) {
        let all = self.notifier.all();
        let cards: Vec<NotifCard> = all.iter().map(|t| self.card(t)).collect();
        self.cards.set_vec(cards);
        self.centre.set_dnd(self.dnd);
        self.centre.set_note(
            if self.notifier.allowed() { tr("No new notifications") } else { tr("Windows doesn't let Delfin read notifications (Settings › Privacy › Notifications).") }.into(),
        );
    }

    fn show_bell(&self, s: &State) {
        if let Some(p) = s.panels.first() {
            p.ui.set_unread(self.notifier.count() as i32);
            p.ui.set_dnd(self.dnd);
        }
    }

    /// Open what a notification is about (`button`: do what that button says),
    /// and drop it.
    fn open_notification(&mut self, s: &State, t: &notify::Toast, button: Option<usize>) {
        if t.id != 0 {
            self.notifier.remove(t.id);
        }
        self.show_bell(s);
        if let Some(b) = &t.balloon {
            return tray::balloon_done(b, true);
        }
        if let Some(a) = button.and_then(|i| t.details.actions.get(i)) {
            if toast_activate::activate(&t.aumid, &a.args, a.kind) {
                return;
            }
        }
        if t.aumid.is_empty() || toast_activate::activate(&t.aumid, &t.details.launch, t.details.kind) {
            return;
        }
        // Its app to the front, then.
        if let Some(w) = source::player_windows(&t.aumid, "", candidates(s)).first() {
            win::switch_to(w.hwnd);
        } else if t.aumid.contains('!') {
            win::activate_packaged(&t.aumid);
        }
    }

    /// Something Delfin itself has to say.
    pub fn announce(&mut self, title: &str, body: &str) {
        self.queue.push_back(notify::Toast { app: "Delfin".into(), title: title.into(), body: body.into(), time: chrono::Utc::now().timestamp(), ..Default::default() });
    }

    /// Old-style balloons of the notification area.
    pub fn balloons(&mut self, list: Vec<tray::Balloon>, s: &State) {
        for b in list.into_iter().filter(|b| !b.title.is_empty() || !b.text.is_empty()) {
            let exe = win::window_exe(b.hwnd);
            let app = exe.as_ref().and_then(|e| crate::taskmgr::sys::file_description(e)).or_else(|| exe.and_then(|e| Some(e.file_stem()?.to_string_lossy().into_owned()))).unwrap_or_default();
            if !self.dnd {
                self.queue.push_back(notify::Toast { app, title: b.title.clone(), body: b.text.clone(), time: chrono::Utc::now().timestamp(), balloon: Some(b), ..Default::default() });
            }
        }
        self.show_bell(s);
    }

    fn tick_toasts(&mut self, s: &State) {
        let fresh = self.notifier.take_fresh();
        // (Next to Explorer, Windows shows them itself.)
        if !self.dnd && !win::EXPLORER_PRESENT.load(Ordering::Relaxed) {
            self.queue.extend(fresh);
        }
        if self.toast_now.as_ref().is_some_and(|(_, since)| since.elapsed() > TOAST_TIME) {
            if let Some((notify::Toast { balloon: Some(b), .. }, _)) = self.toast_now.take() {
                tray::balloon_done(&b, false);
            }
        }
        if self.toast_now.is_none() {
            // While a game or video fills the screen they appear on, they wait:
            // a window above a full-screen one makes Windows draw it through
            // the compositor, a frame later. (They are in the notifications
            // list meanwhile and come up when the game is left.)
            let held = s.panels.first().is_some_and(|p| p.cover != 0);
            match (if held { None } else { self.queue.pop_front() }, Anchor::of(s, 0)) {
                (Some(t), Some(at)) => {
                    let card = self.card(&t);
                    self.toast.set_card(card);
                    self.toast.window().set_size(slint::LogicalSize::new(TOAST_W, 120.0));
                    // Its rows are only made when it is drawn, and without them it is too low:
                    // draw it once, out of sight.
                    let _ = self.toast.window().take_snapshot();
                    let h = self.toast.get_wanted_height();
                    let mut pos = at.place(TOAST_W, h, None);
                    let gap = (12.0 * at.scale) as i32;
                    (pos.x, pos.y) = (pos.x - gap, pos.y - gap);
                    self.toast_ghost.at(self.toast.window(), TOAST_W, h, pos);
                    self.toast_now = Some((t, Instant::now()));
                }
                _ => self.toast_ghost.away(self.toast.window()),
            }
        }
    }

    // ------------------------------------------------------------- volume display

    /// A volume key was pressed.
    pub fn show_volume(&mut self, s: &State) {
        let (Some(v), Some(at)) = (&s.volume, Anchor::of(s, 0)) else { return };
        self.osd.set_volume((v.level() * 100.0).round() as i32);
        self.osd.set_muted(v.muted());
        let (w, h) = OSD_SIZE;
        let mut pos = at.place(w, h, Some((at.monitor[0] + at.monitor[2]) / 2));
        pos.y -= (24.0 * at.scale) as i32;
        self.osd_ghost.at(self.osd.window(), w, h, pos);
        self.osd_at = Some(Instant::now());
    }

    // ------------------------------------------------------------- tooltips and previews

    /// The pointer came to rest on a task (`id`) or on a sign that has a text,
    /// `x` logical pixels from the left of panel `panel`, or it left.
    pub fn hover(&mut self, s: &State, panel: usize, what: Option<(i32, &str)>, x: f32) {
        let Some((id, text)) = what else {
            self.left = Some(Instant::now());
            return;
        };
        let Some(mut at) = Anchor::of(s, panel) else { return };
        at.x = at.monitor[0] + (x * at.scale) as i32;
        let over = match super::slot_of(s, panel, id).filter(|_| text.is_empty()) {
            Some(Slot::Window(h)) => Over::Window(h),
            Some(Slot::Pin { index, windows }) => match windows.iter().find(|&&h| h == s.last_fg).or(windows.first()) {
                Some(&h) => Over::Window(h),
                None => Over::Text(s.pins.get(index).map(|p| p.name.clone()).unwrap_or_default()),
            },
            None => Over::Text(text.to_string()),
        };
        self.left = None;
        // Moving along the panel: what is open follows at once.
        let open = self.preview_ghost.seen || self.tip_ghost.seen;
        let since = if open { Instant::now().checked_sub(HOVER_DELAY).unwrap_or_else(Instant::now) } else { Instant::now() };
        if self.over.as_ref().is_none_or(|o| o.0 != over) {
            self.hide_preview();
            self.tip_ghost.away(self.tip.window());
            self.over = Some((over, since, at));
        }
        if open {
            self.tick_hover(s);
        }
    }

    /// A click on the panel: what was said about it is in the way.
    pub fn forget_hover(&mut self) {
        self.over = None;
        self.hide_preview();
        self.tip_ghost.away(self.tip.window());
    }

    fn hide_preview(&mut self) {
        if let Some(id) = self.thumb.take() {
            win::thumb_unregister(id);
        }
        self.pointer_in_preview = false;
        self.preview_ghost.away(self.preview.window());
    }

    fn tick_hover(&mut self, s: &State) {
        let gone = self.left.is_some_and(|t| t.elapsed() > Duration::from_millis(300)) && !self.pointer_in_preview;
        if gone {
            self.left = None;
            return self.forget_hover();
        }
        let Some((over, since, at)) = self.over.clone() else { return };
        if since.elapsed() < HOVER_DELAY || self.left.is_some() || self.preview_ghost.seen || self.tip_ghost.seen {
            return;
        }
        match over {
            Over::Text(t) if t.is_empty() => {}
            Over::Text(t) => {
                self.tip.set_text(t.into());
                let (w, h) = (self.tip.get_wanted_width(), self.tip.get_wanted_height());
                let mut pos = at.place(w, h, Some(at.x));
                pos.y -= (6.0 * at.scale) as i32;
                self.tip_ghost.at(self.tip.window(), w, h, pos);
            }
            Over::Window(h) => self.show_preview(s, h, at),
        }
    }

    fn show_preview(&mut self, s: &State, hwnd: isize, at: Anchor) {
        let windows = win::task_windows(s.own_pid);
        let Some(w) = windows.iter().find(|w| w.hwnd == hwnd) else { return };
        self.preview.set_heading(w.title.as_str().into());
        let (pw, ph) = PREVIEW_SIZE;
        let mut pos = at.place(pw, ph, Some(at.x));
        pos.y -= (6.0 * at.scale) as i32;
        self.preview_ghost.at(self.preview.window(), pw, ph, pos);
        // The live picture, fitted under the title.
        let dest = self.preview_ghost.hwnd;
        self.thumb = (dest != 0 && !w.minimized).then(|| win::thumb_register(dest, hwnd)).flatten();
        if let Some(id) = self.thumb {
            let (sw, sh) = win::thumb_source_size(id);
            if sw > 0 && sh > 0 {
                let (bw, bh) = (pw - 20.0, ph - 46.0);
                let fit = (bw / sw as f32).min(bh / sh as f32);
                let (tw, th) = (sw as f32 * fit, sh as f32 * fit);
                let (l, t) = (10.0 + (bw - tw) / 2.0, 36.0 + (bh - th) / 2.0);
                let px = |v: f32| (v * at.scale).round() as i32;
                win::thumb_update(id, [px(l), px(t), px(l + tw), px(t + th)], 255, true);
            }
        }
        self.preview.set_note(if self.thumb.is_none() { tr("Minimized").into() } else { "".into() });
    }

    // ------------------------------------------------------------- USB drives

    pub fn eject(&mut self, d: usb::Drive) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.eject = Some(rx);
        std::thread::spawn(move || {
            let name = if d.label.is_empty() { format!("{}:", d.letter) } else { format!("{} ({}:)", d.label, d.letter) };
            let _ = tx.send((name, usb::eject(d.devinst)));
        });
    }

    fn tick_usb(&mut self, s: &State) {
        let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        if mask != self.usb_mask || usb::CHANGED.swap(false, Ordering::Relaxed) {
            self.usb_mask = mask;
            self.usb_drives = usb::drives();
            if let Some(p) = s.panels.first() {
                p.ui.set_usb(!self.usb_drives.is_empty());
            }
        }
        if let Some((name, r)) = self.eject.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.eject = None;
            match r {
                Ok(()) => self.announce(tr("Safe to remove hardware"), &trf("{} can now be removed.", &[&name])),
                Err(e) => self.announce(&trf("Can't eject {}", &[&name]), &e),
            }
            self.usb_mask = 0;
        }
    }

    // ------------------------------------------------------------- timers

    /// Four times a second.
    pub fn tick(&mut self, s: &State) {
        for g in [&mut self.toast_ghost, &mut self.osd_ghost, &mut self.tip_ghost, &mut self.preview_ghost] {
            g.settle();
        }
        if self.quick_fly.lost_focus() {
            self.close_quick();
        }
        if self.centre_fly.lost_focus() {
            self.close_centre();
        }
        if self.armed.is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(3)) {
            self.armed = None;
            self.quick.set_armed(-1);
        }
        if self.osd_at.is_some_and(|t| t.elapsed() > OSD_TIME) {
            self.osd_at = None;
            self.osd_ghost.away(self.osd.window());
        }
        // Rows that come and go (the volume, what plays) change the height, and
        // the first of them are only known once the window was laid out.
        if self.quick_fly.open && self.quick.get_wanted_height() != self.quick_h.get() {
            self.fit_quick(s);
        }
        self.tick_toasts(s);
        self.tick_hover(s);
    }

    /// Once a second.
    pub fn slow_tick(&mut self, s: &State) {
        self.tick_usb(s);
        self.show_bell(s);
        self.show_media(s);
        if self.quick_fly.open {
            self.refresh_quick(s);
        }
        if self.centre_fly.open && self.cards.iter().count() != self.notifier.count() {
            self.refresh_centre();
        }
    }

    /// `--snap`: pictures of them.
    pub fn snapshot(&self) {
        if self.quick_fly.open {
            super::save_snapshot(self.quick.window(), "snap-quick.png");
        }
        if self.centre_fly.open {
            super::save_snapshot(self.centre.window(), "snap-notifications.png");
        }
        if self.toast_ghost.seen {
            super::save_snapshot(self.toast.window(), "snap-toast.png");
        }
    }

    pub fn snapshot_volume(&self) {
        super::save_snapshot(self.osd.window(), "snap-volume.png");
    }
}

use slint::Model;

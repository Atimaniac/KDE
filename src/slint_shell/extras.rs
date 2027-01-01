//! The shell's small windows besides the launcher and the menus: quick
//! settings, notifications (the centre and the pop-up of a new one), the
//! volume display, tooltips and window previews.
//!
//! Those that take the focus (quick settings, the centre) open and close like
//! the other flyouts. The rest must never take it, least of all from a game:
//! Windows gives it to a window that is shown, so these are shown once, at the
//! start, outside the screen, and only moved in and out of sight.

use super::flyouts::{Anchor, Fly, Flyouts};
use super::{CosmicMode, CosmicOsd, CosmicToasts};
use super::{image_from_rgba, launch, panel_h, NotifCard, NotificationCentre, Preview, PreviewTab, PreviewWindow, QuickSettings, QuickTile, Slot, State, ToastPopup, Tooltip, VolumeDisplay};
use crate::i18n::{tr, trf};
use crate::settings::ico;
use crate::shell::panelcfg::PanelCfg;
use crate::shell::startmenu::Launch;
use crate::shell::{media, notify, quick, source, tabs, toast_activate, tray, usb, win};
use slint::{ComponentHandle, Image, ModelRc, SharedString, Timer, VecModel};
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
/// The previews, as `Preview` in `ui/quick.slint` lays them out (logical
/// pixels): the edge, a window's column and the gap after it, the title, the
/// picture under it, a row of the list of tabs and how many rows show.
const PREVIEW_EDGE: f32 = 8.0;
const PREVIEW_COLUMN: f32 = 232.0;
const PREVIEW_STEP: f32 = 240.0;
const PREVIEW_HEAD: f32 = 30.0;
const PREVIEW_PICTURE: f32 = 132.0;
const PREVIEW_ROW: f32 = 26.0;
const PREVIEW_ROWS: usize = 12;
/// The pointer rests this long on a preview before the desktop shows it.
const PEEK_DELAY: Duration = Duration::from_millis(150);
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
    /// A task: its windows.
    Windows(Vec<isize>),
    Text(String),
}

/// A window in the previews.
struct Shown {
    hwnd: isize,
    thumb: Option<isize>,
    title: String,
    minimized: bool,
    /// A browser: its tabs, the one that was in front when the previews
    /// opened, and the one that is now (the pointer resting on a tab shows it).
    browser: bool,
    tabs: Vec<tabs::Tab>,
    original: Option<usize>,
    current: Option<usize>,
}

/// The windows of the task `id` on a panel, always in the same order.
fn windows_of(s: &State, panel: usize, id: i32) -> Vec<isize> {
    let mut list = match super::slot_of(s, panel, id) {
        Some(Slot::App(windows)) => windows,
        Some(Slot::Pin { windows, .. }) => windows,
        None => Vec::new(),
    };
    list.sort_by_key(|h| s.task_order.iter().position(|o| o == h).unwrap_or(usize::MAX));
    list
}

fn stack_id(t: &notify::Toast) -> i32 {
    if t.id != 0 {
        return t.id as i32;
    }
    // (Of a program's icon: by what it says.)
    let n = t.title.bytes().chain(t.body.bytes()).fold(7u32, |n, b| n.wrapping_mul(31).wrapping_add(b as u32));
    -((n >> 1) as i32) - 1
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
    pub(super) bright: quick::Brightness,
    editing: bool,
    hidden_tiles: u16,
    tiles: Rc<VecModel<QuickTile>>,
    armed: Option<(usize, Instant)>,
    pub media: media::Media,
    art: Option<(u64, Image)>,

    centre: NotificationCentre,
    centre_fly: Fly,
    cards: Rc<VecModel<NotifCard>>,
    pub(super) notifier: notify::Notifier,
    pub dnd: bool,
    logos: HashMap<String, Image>,
    toast: ToastPopup,
    toast_ghost: Ghost,
    queue: VecDeque<notify::Toast>,
    toast_now: Option<(notify::Toast, Instant)>,

    osd: VolumeDisplay,
    osd_ghost: Ghost,
    osd_at: Option<Instant>,
    /// The same with COSMIC's look.
    cosmic_osd: CosmicOsd,
    cosmic_osd_ghost: Ghost,
    stack: CosmicToasts,
    stack_ghost: Ghost,
    stack_rows: Rc<VecModel<NotifCard>>,
    stacked: Vec<(notify::Toast, Instant)>,
    mode_ui: CosmicMode,
    mode_ghost: Ghost,
    mode_shown: super::cosmic::Mode,
    tip: Tooltip,
    tip_ghost: Ghost,
    preview: Preview,
    preview_ghost: Ghost,
    preview_rows: Rc<VecModel<PreviewWindow>>,
    preview_at: Option<Anchor>,
    shown: Vec<Shown>,
    tabs: tabs::Tabs,
    /// The tabs each browser window had when last asked (shown at once the next time).
    tabs_known: HashMap<isize, Vec<tabs::Tab>>,
    /// What the pointer came to rest on in the previews: the window, its tab.
    resting: Option<(usize, Option<usize>)>,
    rest_timer: Timer,
    /// While previews show: answers about tabs, and whether the pointer is still there.
    watch_timer: Timer,
    peeking: bool,
    me: std::rc::Weak<RefCell<Extras>>,
    /// Where the pointer is on the panel, since when, and the place above it.
    over: Option<(Over, Instant, Anchor)>,
    /// When it left (the preview waits a moment, so the pointer can go into it).
    left: Option<Instant>,
    pointer_in_preview: bool,
    /// The previews were opened by a click: they stay until one is chosen, or
    /// another window comes to the front.
    listed: bool,
    listed_over: bool,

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
    let (cosmic_osd, stack, mode_ui) = (CosmicOsd::new()?, CosmicToasts::new()?, CosmicMode::new()?);
    crate::glass::dress(&cosmic_osd);
    crate::glass::dress(&stack);
    crate::glass::dress(&mode_ui);
    let stack_rows = Rc::new(VecModel::<NotifCard>::default());
    stack.set_cards(ModelRc::from(stack_rows.clone()));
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
        cosmic_osd_ghost: Ghost::new("Delfin COSMIC OSD (Slint)", cosmic_osd.window(), || cosmic_osd.show()),
        cosmic_osd,
        stack_ghost: Ghost::new("Delfin COSMIC Toasts (Slint)", stack.window(), || stack.show()),
        stack,
        stack_rows,
        stacked: Vec::new(),
        mode_ghost: Ghost::new("Delfin COSMIC Mode (Slint)", mode_ui.window(), || mode_ui.show()),
        mode_ui,
        mode_shown: super::cosmic::Mode::None,
        tip_ghost: Ghost::new("Delfin Tooltip (Slint)", tip.window(), || tip.show()),
        tip,
        preview_ghost: Ghost::new("Delfin Preview (Slint)", preview.window(), || preview.show()),
        preview,
        preview_rows: Rc::new(VecModel::default()),
        preview_at: None,
        shown: Vec::new(),
        tabs: tabs::Tabs::start(),
        tabs_known: HashMap::new(),
        resting: None,
        rest_timer: Timer::default(),
        watch_timer: Timer::default(),
        peeking: false,
        me: std::rc::Weak::new(),
        over: None,
        left: None,
        pointer_in_preview: false,
        listed: false,
        listed_over: false,
        usb_mask: 0,
        usb_drives: Vec::new(),
        eject: None,
    }));
    {
        let mut e = x.borrow_mut();
        e.me = Rc::downgrade(&x);
        e.preview.set_windows(ModelRc::from(e.preview_rows.clone()));
    }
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
    on!(stack.on_opened, |x, s, id| if let Some(t) = x.unstack(id) {
        x.open_notification(&s, &t, None);
    });
    on!(stack.on_dismissed, |x, s, id| if let Some(t) = x.unstack(id) {
        match &t.balloon {
            Some(b) => tray::balloon_done(b, false),
            None => x.notifier.remove(t.id),
        }
        x.show_bell(&s);
    });
    on!(stack.on_action, |x, s, id, i| if let Some(t) = x.unstack(id) {
        x.open_notification(&s, &t, Some(i.max(0) as usize));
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
    on!(preview.on_picked, |x, s, i, tab| {
        let x = &mut *x;
        let Some(w) = x.shown.get_mut(i.max(0) as usize) else { return };
        let h = w.hwnd;
        if let Some(t) = usize::try_from(tab).ok().filter(|_| w.browser) {
            if w.current != Some(t) {
                x.tabs.select(h, t);
            }
            // (It stays: nothing to put back.)
            w.current = Some(t);
            w.original = Some(t);
        } else {
            w.original = w.current;
        }
        x.tabs_known.remove(&h);
        x.over = None;
        x.hide_preview();
        win::switch_to(h);
    });
    on!(preview.on_closed, |x, s, i| if let Some(h) = x.shown.get(i.max(0) as usize).map(|w| w.hwnd) {
        x.over = None;
        x.hide_preview();
        win::close(h);
    });
    on!(preview.on_over, |x, s, i, tab| {
        x.resting = Some((i.max(0) as usize, usize::try_from(tab).ok()));
        let me = x.me.clone();
        x.rest_timer.start(slint::TimerMode::SingleShot, PEEK_DELAY, move || {
            if let Some(mut x) = me.upgrade().as_ref().and_then(|x| x.try_borrow_mut().ok()) {
                x.peek();
            }
        });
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

    pub fn any_open(&self) -> bool {
        self.quick_fly.open || self.centre_fly.open || self.listed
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

    /// The cover of what plays.
    pub(super) fn cover(&mut self, t: &media::Track) -> Option<Image> {
        if self.art.as_ref().map(|a| a.0) != Some(t.art_gen) {
            self.art = t.art.as_ref().and_then(|a| image_from_rgba(a.0, a.1, &a.2)).map(|i| (t.art_gen, i));
        }
        self.art.as_ref().filter(|a| a.0 == t.art_gen).map(|a| a.1.clone())
    }

    pub(super) fn card(&mut self, t: &notify::Toast) -> NotifCard {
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

    pub(super) fn show_bell(&self, s: &State) {
        if let Some(p) = s.panels.first() {
            p.ui.set_unread(self.notifier.count() as i32);
            p.ui.set_dnd(self.dnd);
        }
    }

    /// Open what a notification is about (`button`: do what that button says),
    /// and drop it.
    pub(super) fn open_notification(&mut self, s: &State, t: &notify::Toast, button: Option<usize>) {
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
        if super::cosmic::on() {
            return self.tick_stack(s);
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
                    // COSMIC shows them in the middle of the top edge.
                    let cosmic = super::cosmic::on();
                    let mut pos = at.place(TOAST_W, h, cosmic.then(|| (at.monitor[0] + at.monitor[2]) / 2));
                    if !cosmic {
                        let gap = (12.0 * at.scale) as i32;
                        (pos.x, pos.y) = (pos.x - gap, pos.y - gap);
                    }
                    self.toast_ghost.at(self.toast.window(), TOAST_W, h, pos);
                    self.toast_now = Some((t, Instant::now()));
                }
                _ => self.toast_ghost.away(self.toast.window()),
            }
        }
    }

    /// (Balloons have no number of their own: they are told apart by place.)
    fn unstack(&mut self, id: i32) -> Option<notify::Toast> {
        let i = self.stacked.iter().position(|(t, _)| stack_id(t) == id)?;
        let t = self.stacked.remove(i).0;
        self.stack_rows.set_vec(Vec::new());
        Some(t)
    }

    /// COSMIC: three at once, two of a program, for five seconds.
    fn tick_stack(&mut self, s: &State) {
        const SHOWN: Duration = Duration::from_secs(5);
        #[cfg(debug_assertions)]
        if std::env::var("DELFIN_SAMPLE").is_ok_and(|v| v == "toasts") {
            std::env::set_var("DELFIN_SAMPLE", "1");
            self.queue.extend(super::applets::sample_toasts());
            self.show_osd(s, super::applets::speaker_sign(40, false), 40, "");
        }
        let before = self.stacked.len();
        for (t, _) in self.stacked.extract_if(.., |(_, since)| since.elapsed() > SHOWN) {
            if let Some(b) = &t.balloon {
                tray::balloon_done(b, false);
            }
        }
        let held = s.panels.first().is_some_and(|p| p.cover != 0);
        while !held && self.stacked.len() < 3 {
            let of = |app: &str| self.stacked.iter().filter(|(t, _)| t.app == app).count();
            let Some(i) = self.queue.iter().position(|t| of(&t.app) < 2) else { break };
            let Some(t) = self.queue.remove(i) else { break };
            self.stacked.insert(0, (t, Instant::now()));
            self.stack_rows.set_vec(Vec::new());
        }
        if self.stacked.is_empty() {
            if self.stack_ghost.seen {
                self.stack_rows.set_vec(Vec::new());
            }
            return self.stack_ghost.away(self.stack.window());
        }
        if self.stack_rows.row_count() == self.stacked.len() && before == self.stacked.len() {
            return;
        }
        let list: Vec<notify::Toast> = self.stacked.iter().map(|x| x.0.clone()).collect();
        let cards: Vec<NotifCard> = list.iter().map(|t| NotifCard { id: stack_id(t), ..self.card(t) }).collect();
        self.stack_rows.set_vec(cards);
        let Some(at) = Anchor::of(s, 0) else { return };
        // (Laid out once out of sight: then its height is known.)
        let _ = self.stack.window().take_snapshot();
        let h = self.stack.get_wanted_height();
        let mut pos = at.place(300.0, h, Some((at.monitor[0] + at.monitor[2]) / 2));
        pos.y += (4.0 * at.scale) as i32 * if super::cosmic::layout().bar.side == 0 { -1 } else { 1 };
        self.stack_ghost.at(self.stack.window(), 300.0, h, pos);
    }

    /// What Win+R and Win+X are for, over the window they are about.
    pub fn show_mode(&mut self, s: &State) {
        use super::cosmic::Mode;
        let same = match (self.mode_shown, s.mode) {
            (Mode::Resize(a, x, _), Mode::Resize(b, y, _)) => (a, x) == (b, y),
            (a, b) => a == b,
        };
        if same {
            return;
        }
        self.mode_shown = s.mode;
        let (h, words) = match s.mode {
            Mode::None => return self.mode_ghost.away(self.mode_ui.window()),
            Mode::Resize(h, ..) => (h, ["Win + R:", tr("arrows enlarge the window"), "Win + Shift + R:", tr("arrows make it smaller")]),
            Mode::Swap(h) => (h, ["Win + X:", tr("go to another window to change places with it"), "", ""]),
        };
        self.mode_ui.set_first(words[0].into());
        self.mode_ui.set_first_text(words[1].into());
        self.mode_ui.set_second(words[2].into());
        self.mode_ui.set_second_text(words[3].into());
        let Some(r) = win::rect_of(h) else { return };
        let scale = s.panels.first().map_or(1.0, |p| p.ui.window().scale_factor());
        // (Laid out once: then its width is known.)
        let _ = self.mode_ui.window().take_snapshot();
        let w = self.mode_ui.get_wanted_width();
        let pos = slint::PhysicalPosition::new((r[0] + r[2] - (w * scale) as i32) / 2, (r[1] + r[3] - (40.0 * scale) as i32) / 2);
        self.mode_ghost.at(self.mode_ui.window(), w, 40.0, pos);
    }

    // ------------------------------------------------------------- volume display

    /// COSMIC: near the bottom edge, for a moment.
    fn show_osd(&mut self, s: &State, sign: &str, value: i32, text: &str) {
        let Some(at) = Anchor::of(s, 0) else { return };
        self.cosmic_osd.set_sign(sign.into());
        self.cosmic_osd.set_value(value);
        self.cosmic_osd.set_text(text.into());
        let px = |v: f32| (v * at.scale).round() as i32;
        let below = super::cosmic::layout().taken()[3] + 48.0;
        let pos = slint::PhysicalPosition::new((at.monitor[0] + at.monitor[2] - px(392.0)) / 2, at.monitor[3] - px(below + 52.0));
        self.cosmic_osd_ghost.at(self.cosmic_osd.window(), 392.0, 52.0, pos);
        self.osd_at = Some(Instant::now());
    }

    /// How much the screen is enlarged.
    pub fn show_zoom(&mut self, s: &State) {
        self.show_osd(s, "Search", -1, &format!("{}%", crate::shell::zoom::level()));
    }

    /// Another keyboard layout is in use.
    pub fn show_layout(&mut self, s: &State, name: &str) {
        if super::cosmic::on() {
            self.show_osd(s, "Keyboard", -1, name);
        }
    }

    /// A volume key was pressed.
    pub fn show_volume(&mut self, s: &State) {
        if super::cosmic::on() {
            let Some(v) = &s.volume else { return };
            let (level, muted) = ((v.level() * 100.0).round() as i32, v.muted());
            return self.show_osd(s, super::applets::speaker_sign(level, muted), if muted { 0 } else { level }, "");
        }
        let (Some(v), Some(at)) = (&s.volume, Anchor::of_tasks(s, 0)) else { return };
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
    /// (`dock`: of the dock, with COSMIC, and there `x` may be from the top.)
    pub fn hover(&mut self, s: &State, panel: usize, what: Option<(i32, &str)>, x: f32, dock: bool) {
        if self.listed {
            return; // the list of an icon's windows is open
        }
        let Some((id, text)) = what else {
            self.left = Some(Instant::now());
            return;
        };
        let Some(mut at) = Anchor::of(s, panel) else { return };
        at.x = at.monitor[0] + (x * at.scale) as i32;
        at.dock = dock;
        if dock && matches!(super::cosmic::layout().dock.side, 1 | 2) {
            at.y = at.monitor[1] + (x * at.scale) as i32;
        }
        let cosmic = super::cosmic::on();
        let over = match super::slot_of(s, panel, id).filter(|_| text.is_empty()) {
            // COSMIC: only the name of the program.
            Some(Slot::App(windows)) if cosmic && !s.look.dock_previews => Over::Text(super::app_name(s, &windows)),
            Some(Slot::Pin { index, .. }) if cosmic && !s.look.dock_previews => Over::Text(s.pins.get(index).map(|p| p.name.clone()).unwrap_or_default()),
            Some(Slot::App(_)) => Over::Windows(windows_of(s, panel, id)),
            Some(Slot::Pin { index, .. }) if windows_of(s, panel, id).is_empty() => Over::Text(s.pins.get(index).map(|p| p.name.clone()).unwrap_or_default()),
            Some(Slot::Pin { .. }) => Over::Windows(windows_of(s, panel, id)),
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

    /// COSMIC: a click on an icon with several windows shows them, to choose
    /// one; another click puts them away.
    pub fn toggle_list(&mut self, s: &State, panel: usize, id: i32) {
        if self.listed {
            return self.forget_hover();
        }
        let list = windows_of(s, panel, id);
        self.forget_hover();
        if let Some(at) = Anchor::of_tasks(s, panel) {
            self.listed = true;
            self.listed_over = false;
            self.show_preview(s, &list, at);
        }
    }

    /// A click on the panel: what was said about it is in the way.
    pub fn forget_hover(&mut self) {
        self.over = None;
        self.hide_preview();
        self.tip_ghost.away(self.tip.window());
    }

    fn hide_preview(&mut self) {
        self.listed = false;
        self.rest_timer.stop();
        self.watch_timer.stop();
        self.resting = None;
        self.end_peek();
        for w in self.shown.drain(..) {
            if let Some(id) = w.thumb {
                win::thumb_unregister(id);
            }
        }
        self.pointer_in_preview = false;
        self.preview_ghost.away(self.preview.window());
    }

    /// The pointer left the panel and the previews a moment ago: away with them.
    fn tick_leave(&mut self) -> bool {
        // (A list that was clicked open goes once the pointer was in it and left.)
        self.listed_over |= self.pointer_in_preview;
        if self.listed && !self.listed_over {
            return false;
        }
        let gone = self.left.is_some_and(|t| t.elapsed() > Duration::from_millis(300)) && !self.pointer_in_preview;
        if gone {
            self.left = None;
            self.forget_hover();
        }
        gone
    }

    fn tick_hover(&mut self, s: &State) {
        if self.tick_leave() {
            return;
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
                if !super::cosmic::on() {
                    pos.y -= (6.0 * at.scale) as i32;
                }
                self.tip_ghost.at(self.tip.window(), w, h, pos);
            }
            Over::Windows(list) => self.show_preview(s, &list, at),
        }
    }

    fn show_preview(&mut self, s: &State, list: &[isize], at: Anchor) {
        let windows = win::task_windows(s.own_pid);
        // As many as fit side by side on the monitor.
        let fit = ((((at.monitor[2] - at.monitor[0]) as f32 / at.scale) - PREVIEW_EDGE) / PREVIEW_STEP).floor().max(1.0) as usize;
        self.shown = list
            .iter()
            .filter_map(|h| windows.iter().find(|w| w.hwnd == *h))
            .take(fit)
            .map(|w| {
                let browser = s.win_exe.get(&w.hwnd).is_some_and(|e| tabs::has_tabs(e));
                let tabs = self.tabs_known.get(&w.hwnd).filter(|_| browser).cloned().unwrap_or_default();
                let front = tabs.iter().position(|t| t.selected);
                Shown { hwnd: w.hwnd, thumb: None, title: w.title.clone(), minimized: w.minimized, browser, tabs, original: front, current: front }
            })
            .collect();
        if self.shown.is_empty() {
            return;
        }
        for w in self.shown.iter().filter(|w| w.browser) {
            self.tabs.list(w.hwnd);
        }
        self.preview_at = Some(at);
        self.lay_out_preview();
        let me = self.me.clone();
        self.watch_timer.start(slint::TimerMode::Repeated, Duration::from_millis(50), move || {
            if let Some(mut x) = me.upgrade().as_ref().and_then(|x| x.try_borrow_mut().ok()) {
                x.watch_preview();
            }
        });
    }

    /// The previews as `shown` says: what they say, how large the window is,
    /// where the live pictures go.
    fn lay_out_preview(&mut self) {
        let Some(at) = self.preview_at else { return };
        let rows: Vec<PreviewWindow> = self
            .shown
            .iter()
            .map(|w| PreviewWindow {
                title: w.title.as_str().into(),
                note: if w.minimized { tr("Minimized").into() } else { "".into() },
                tabs: ModelRc::new(VecModel::from(
                    w.tabs.iter().enumerate().map(|(i, t)| PreviewTab { title: t.name.as_str().into(), selected: w.current == Some(i) }).collect::<Vec<_>>(),
                )),
            })
            .collect();
        self.preview_rows.set_vec(rows);
        let listed = self.shown.iter().map(|w| if w.tabs.len() > 1 { w.tabs.len().min(PREVIEW_ROWS) } else { 0 }).max().unwrap_or(0);
        let pw = PREVIEW_EDGE + self.shown.len() as f32 * PREVIEW_STEP;
        let ph = PREVIEW_EDGE * 2.0 + PREVIEW_HEAD + PREVIEW_PICTURE + if listed > 0 { 6.0 + listed as f32 * PREVIEW_ROW } else { 0.0 };
        let mut pos = at.place(pw, ph, Some(at.x));
        pos.y -= (6.0 * at.scale) as i32;
        self.preview_ghost.at(self.preview.window(), pw, ph, pos);
        // The live pictures, each fitted under its title.
        let dest = self.preview_ghost.hwnd;
        for (i, w) in self.shown.iter_mut().enumerate() {
            if w.thumb.is_none() && dest != 0 && !w.minimized {
                w.thumb = win::thumb_register(dest, w.hwnd);
            }
            let Some(id) = w.thumb else { continue };
            let (sw, sh) = win::thumb_source_size(id);
            if sw > 0 && sh > 0 {
                let (bw, bh) = (PREVIEW_COLUMN - 12.0, PREVIEW_PICTURE - 6.0);
                let fit = (bw / sw as f32).min(bh / sh as f32);
                let (tw, th) = (sw as f32 * fit, sh as f32 * fit);
                let l = PREVIEW_EDGE + i as f32 * PREVIEW_STEP + 6.0 + (bw - tw) / 2.0;
                let t = PREVIEW_EDGE + PREVIEW_HEAD + (bh - th) / 2.0;
                let px = |v: f32| (v * at.scale).round() as i32;
                win::thumb_update(id, [px(l), px(t), px(l + tw), px(t + th)], 255, true);
            }
        }
    }

    /// Twenty times a second while previews show: the tabs the browsers
    /// answered with, and whether the pointer is still on the previews.
    fn watch_preview(&mut self) {
        // A list that was clicked open: a click elsewhere or Esc puts it away.
        // (On the dock its own click does.)
        if self.listed && !self.pointer_in_preview {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
            let (x, y) = super::cursor();
            let on_dock = self.preview_at.is_some_and(|a| win::find_window(&format!("Delfin Dock (Slint) {}", a.panel + 1)).and_then(win::rect_of).is_some_and(|r| x >= r[0] && x < r[2] && y >= r[1] && y < r[3]));
            let pressed = unsafe { GetAsyncKeyState(1) < 0 || GetAsyncKeyState(2) < 0 } && !on_dock;
            if pressed || unsafe { GetAsyncKeyState(0x1B) < 0 } {
                return self.forget_hover();
            }
        }
        let mut news = false;
        while let Ok((h, tabs)) = self.tabs.answers.try_recv() {
            if let Some(w) = self.shown.iter_mut().find(|w| w.hwnd == h) {
                // (Not while the pointer has moved another tab to the front.)
                if w.current == w.original && w.tabs != tabs {
                    w.original = tabs.iter().position(|t| t.selected);
                    w.current = w.original;
                    w.tabs = tabs.clone();
                    news = true;
                }
            }
            self.tabs_known.insert(h, tabs);
        }
        if news {
            self.lay_out_preview();
        }
        if !self.preview_ghost.seen {
            self.watch_timer.stop();
            return;
        }
        let inside = win::rect_of(self.preview_ghost.hwnd).is_some_and(|r| {
            let (x, y) = super::cursor();
            x >= r[0] && x < r[2] && y >= r[1] && y < r[3]
        });
        if inside != self.pointer_in_preview {
            self.pointer_in_preview = inside;
            if inside {
                self.left = None;
            } else {
                // Off the previews: the desktop is as it was, at once.
                self.left = Some(Instant::now());
                self.rest_timer.stop();
                self.resting = None;
                self.end_peek();
            }
        }
        self.tick_leave();
    }

    /// The pointer rests on a preview: the desktop shows that window, and of
    /// a browser that tab.
    fn peek(&mut self) {
        let Some((i, tab)) = self.resting else { return };
        let dest = self.preview_ghost.hwnd;
        let Some(w) = self.shown.get_mut(i) else { return };
        let want = tab.or(w.original);
        if w.browser && want.is_some() && want != w.current {
            if let Some(t) = want {
                self.tabs.select(w.hwnd, t);
            }
            w.current = want;
        }
        win::peek(Some(w.hwnd), dest);
        self.peeking = true;
    }

    /// The desktop as it was: all windows, each browser's own tab in front.
    fn end_peek(&mut self) {
        if std::mem::take(&mut self.peeking) {
            win::peek(None, self.preview_ghost.hwnd);
        }
        for w in self.shown.iter_mut().filter(|w| w.browser && w.current != w.original) {
            if let Some(t) = w.original {
                self.tabs.select(w.hwnd, t);
            }
            w.current = w.original;
        }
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
        for g in [&mut self.cosmic_osd_ghost, &mut self.stack_ghost, &mut self.mode_ghost, &mut self.toast_ghost, &mut self.osd_ghost, &mut self.tip_ghost, &mut self.preview_ghost] {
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
            self.cosmic_osd_ghost.away(self.cosmic_osd.window());
        }
        // Rows that come and go (the volume, what plays) change the height, and
        // the first of them are only known once the window was laid out.
        if self.quick_fly.open && self.quick.get_wanted_height() != self.quick_h.get() {
            self.fit_quick(s);
        }
        self.tick_toasts(s);
        self.show_mode(s);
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

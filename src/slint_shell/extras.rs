//! The shell's small windows besides the launcher and the menus: new
//! notifications, the volume display, tooltips and window previews.
//!
//! They must never take the focus, least of all from a game:
//! Windows gives it to a window that is shown, so these are shown once, at the
//! start, outside the screen, and only moved in and out of sight.

use super::flyouts::Anchor;
use super::{CosmicMode, CosmicOsd, CosmicToasts};
use super::{image_from_rgba, NotifCard, Preview, PreviewTab, PreviewWindow, Slot, State, Tooltip};
use crate::i18n::{tr, trf};
use crate::shell::motion::{self, Edge};
use crate::shell::{media, notify, quick, source, tabs, toast_activate, tray, usb, win};
use slint::{ComponentHandle, Image, ModelRc, Timer, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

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

    /// The same; when it wasn't there yet, it comes in from that side.
    fn comes<T: ComponentHandle + 'static>(&mut self, ui: &T, w: f32, h: f32, pos: slint::PhysicalPosition, from: Edge) {
        let new = !self.seen;
        self.at(ui.window(), w, h, pos);
        if new {
            motion::appear(ui, self.hwnd, self.title, from);
        }
    }

    fn goes(&mut self, window: &slint::Window, to: Edge) {
        if self.seen {
            motion::vanish(window, self.hwnd, to);
        }
        self.away(window);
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

/// The windows a program can be found by.
fn candidates(s: &State) -> Vec<source::Candidate> {
    win::task_windows(s.own_pid)
        .into_iter()
        .map(|w| source::Candidate { exe: s.win_exe.get(&w.hwnd).cloned().unwrap_or_default(), hwnd: w.hwnd, title: w.title })
        .collect()
}

pub struct Extras {
    pub(super) bright: quick::Brightness,
    pub media: media::Media,
    art: Option<(u64, Image)>,

    pub(super) notifier: notify::Notifier,
    pub dnd: bool,
    logos: HashMap<String, Image>,
    queue: VecDeque<notify::Toast>,

    osd_at: Option<Instant>,
    /// The volume display.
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

    pub usb_drives: Vec<usb::Drive>,
    eject: Option<Receiver<(String, Result<(), String>)>>,
}

pub fn setup(state: &Rc<RefCell<State>>) -> Result<Rc<RefCell<Extras>>, slint::PlatformError> {
    let (tip, preview) = (Tooltip::new()?, Preview::new()?);
    let (cosmic_osd, stack, mode_ui) = (CosmicOsd::new()?, CosmicToasts::new()?, CosmicMode::new()?);
    crate::glass::dress(&cosmic_osd);
    crate::glass::dress(&stack);
    crate::glass::dress(&mode_ui);
    let stack_rows = Rc::new(VecModel::<NotifCard>::default());
    stack.set_cards(ModelRc::from(stack_rows.clone()));
    crate::glass::dress(&tip);
    crate::glass::dress(&preview);
    let x = Rc::new(RefCell::new(Extras {
        bright: quick::Brightness::start(),
        media: media::Media::start(),
        art: None,
        notifier: notify::Notifier::start(),
        dnd: false,
        logos: HashMap::new(),
        queue: VecDeque::new(),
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
        usb_drives: Vec::new(),
        eject: None,
    }));
    {
        let mut e = x.borrow_mut();
        e.me = Rc::downgrade(&x);
        e.preview.set_windows(ModelRc::from(e.preview_rows.clone()));
    }
    wire(&x, state);
    Ok(x)
}

fn wire(x: &Rc<RefCell<Extras>>, state: &Rc<RefCell<State>>) {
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
    for w in [e.tip.window(), e.preview.window()] {
        w.on_close_requested(|| slint::CloseRequestResponse::KeepWindowShown);
    }
}

impl Extras {
    pub fn close_all(&mut self) {
        self.over = None;
        self.hide_preview();
        self.tip_ghost.away(self.tip.window());
    }

    pub fn any_open(&self) -> bool {
        self.listed
    }

    // ------------------------------------------------------------- quick settings

    // ------------------------------------------------------------- what is playing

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
        if let Some(f) = &t.file {
            return win::reveal(f);
        }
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

    /// A file that is there now: a click shows it in its folder.
    pub fn announce_file(&mut self, title: &str, body: &str, file: &std::path::Path) {
        self.announce(title, body);
        if let Some(t) = self.queue.back_mut() {
            t.file = Some(file.to_path_buf());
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
        // (The settings can change it, too.)
        if self.dnd != s.look.dnd {
            self.dnd = s.look.dnd;
            self.show_bell(s);
        }
        let fresh = self.notifier.take_fresh();
        // (Next to Explorer, Windows shows them itself.)
        if !self.dnd && !win::EXPLORER_PRESENT.load(Ordering::Relaxed) {
            self.queue.extend(fresh);
        }
        self.tick_stack(s);
    }

    /// (Balloons have no number of their own: they are told apart by place.)
    fn unstack(&mut self, id: i32) -> Option<notify::Toast> {
        let i = self.stacked.iter().position(|(t, _)| stack_id(t) == id)?;
        let t = self.stacked.remove(i).0;
        self.stack_rows.set_vec(Vec::new());
        Some(t)
    }

    /// A few at once, two of a program, for some seconds (as the settings say).
    fn tick_stack(&mut self, s: &State) {
        let shown = Duration::from_secs(s.look.toast_time as u64);
        #[cfg(debug_assertions)]
        if std::env::var("DELFIN_SAMPLE").is_ok_and(|v| v == "toasts") {
            std::env::set_var("DELFIN_SAMPLE", "1");
            self.queue.extend(super::applets::sample_toasts());
            self.show_osd(s, super::applets::speaker_sign(40, false), 40, "");
        }
        let before = self.stacked.len();
        for (t, _) in self.stacked.extract_if(.., |(_, since)| since.elapsed() > shown) {
            if let Some(b) = &t.balloon {
                tray::balloon_done(b, false);
            }
        }
        let held = s.panels.first().is_some_and(|p| p.cover != 0) && !s.look.toast_full;
        while !held && self.stacked.len() < s.look.toast_many as usize {
            let of = |app: &str| self.stacked.iter().filter(|(t, _)| t.app == app).count();
            let Some(i) = self.queue.iter().position(|t| of(&t.app) < 2) else { break };
            let Some(t) = self.queue.remove(i) else { break };
            self.stacked.insert(0, (t, Instant::now()));
            self.stack_rows.set_vec(Vec::new());
        }
        if self.stacked.is_empty() {
            if self.stack_ghost.seen {
                self.stack_ghost.goes(self.stack.window(), super::flyouts::from_bar());
                self.stack_rows.set_vec(Vec::new());
            }
            return;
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
        let (pos, edge) = if s.look.toast_at == 0 {
            let mut pos = at.place(300.0, h, Some((at.monitor[0] + at.monitor[2]) / 2));
            pos.y += (4.0 * at.scale) as i32 * if super::cosmic::layout().bar.side == 0 { -1 } else { 1 };
            (pos, super::flyouts::from_bar())
        } else {
            let px = |v: f32| (v * at.scale).round() as i32;
            let [l, t, r, b] = super::cosmic::layout().taken().map(|v| px(v + 8.0));
            let x = if s.look.toast_at % 2 == 1 { at.monitor[2] - r - px(300.0) } else { at.monitor[0] + l };
            let (y, edge) = if s.look.toast_at < 3 { (at.monitor[1] + t, Edge::Top) } else { (at.monitor[3] - b - px(h), Edge::Bottom) };
            (slint::PhysicalPosition::new(x, y), edge)
        };
        self.stack_ghost.comes(&self.stack, 300.0, h, pos, edge);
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
            Mode::None => return self.mode_ghost.goes(self.mode_ui.window(), Edge::Bottom),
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
        self.mode_ghost.comes(&self.mode_ui, w, 40.0, pos, Edge::Bottom);
    }

    // ------------------------------------------------------------- volume display

    /// Near the bottom edge, for a moment.
    fn show_osd(&mut self, s: &State, sign: &str, value: i32, text: &str) {
        let Some(at) = Anchor::of(s, 0) else { return };
        self.cosmic_osd.set_sign(sign.into());
        self.cosmic_osd.set_value(value);
        self.cosmic_osd.set_text(text.into());
        let px = |v: f32| (v * at.scale).round() as i32;
        let below = super::cosmic::layout().taken()[3] + 48.0;
        let pos = slint::PhysicalPosition::new((at.monitor[0] + at.monitor[2] - px(392.0)) / 2, at.monitor[3] - px(below + 52.0));
        self.cosmic_osd_ghost.comes(&self.cosmic_osd, 392.0, 52.0, pos, Edge::Bottom);
        self.osd_at = Some(Instant::now());
    }

    /// How much the screen is enlarged.
    pub fn show_zoom(&mut self, s: &State) {
        self.show_osd(s, "Search", -1, &format!("{}%", crate::shell::zoom::level()));
    }

    /// Another keyboard layout is in use.
    pub fn show_layout(&mut self, s: &State, name: &str) {
        self.show_osd(s, "Keyboard", -1, name);
    }

    /// A volume key was pressed.
    pub fn show_volume(&mut self, s: &State) {
        let Some(v) = &s.volume else { return };
        let (level, muted) = ((v.level() * 100.0).round() as i32, v.muted());
        self.show_osd(s, super::applets::speaker_sign(level, muted), if muted { 0 } else { level }, "");
    }

    // ------------------------------------------------------------- tooltips and previews

    /// The pointer came to rest on a task (`id`) or on a sign that has a text,
    /// `x` logical pixels from the left of panel `panel`, or it left.
    /// (`dock`: of the dock, with COSMIC, and there `x` may be from the top.)
    pub fn hover(&mut self, s: &State, panel: usize, what: Option<(i32, &str)>, x: f32, dock: bool) {
        if self.listed {
            return; // the list of an icon's windows is open
        }
        win::pulse();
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
        let over = match super::slot_of(s, panel, id).filter(|_| text.is_empty()) {
            // Only the name of the program.
            Some(Slot::App(windows)) if !s.look.dock_previews => Over::Text(super::app_name(s, &windows)),
            Some(Slot::Pin { index, .. }) if !s.look.dock_previews => Over::Text(s.pins.get(index).map(|p| p.name.clone()).unwrap_or_default()),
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

    /// A click on an icon with several windows shows them, to choose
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
                let pos = at.place(w, h, Some(at.x));
                self.tip_ghost.comes(&self.tip, w, h, pos, Edge::Nowhere);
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

    fn tick_usb(&mut self) {
        if let Some((name, r)) = self.eject.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.eject = None;
            match r {
                Ok(()) => self.announce(tr("Safe to remove hardware"), &trf("{} can now be removed.", &[&name])),
                Err(e) => self.announce(&trf("Can't eject {}", &[&name]), &e),
            }
            crate::shell::devices::look_again();
        }
    }

    // ------------------------------------------------------------- timers

    /// Four times a second.
    pub fn tick(&mut self, s: &State) {
        for g in [&mut self.cosmic_osd_ghost, &mut self.stack_ghost, &mut self.mode_ghost, &mut self.tip_ghost, &mut self.preview_ghost] {
            g.settle();
        }
        if self.osd_at.is_some_and(|t| t.elapsed() > OSD_TIME) {
            self.osd_at = None;
            self.cosmic_osd_ghost.goes(self.cosmic_osd.window(), Edge::Bottom);
        }
        self.tick_toasts(s);
        self.show_mode(s);
        self.tick_hover(s);
    }

    /// Something is shown, or soon will be, that has its time.
    pub fn busy(&self) -> bool {
        self.over.is_some() || self.left.is_some() || self.osd_at.is_some() || !self.stacked.is_empty() || !self.queue.is_empty() || self.mode_ghost.seen
    }

    /// Once a second.
    pub fn slow_tick(&mut self, s: &State) {
        self.tick_usb();
        self.show_bell(s);
    }
}

use slint::Model;

//! The pop-ups of COSMIC's panel, with the contents and the order of its
//! applets. What they show is made into rows here, four times a second while
//! one is open; only rows that changed are touched, so a slider keeps its grip.

use super::extras::{self, Extras};
use super::flyouts::{Anchor, Fly};
use super::{AppletDay, AppletRow, CosmicApplet, State};
use crate::i18n::{tr, trf};
use crate::shell::powermode::{self, Mode};
use crate::shell::{access, devices, downloads, audio, bt, quick, vpn, win};
use chrono::Datelike;
use slint::{ComponentHandle, Image, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Sound,
    Network,
    Bluetooth,
    Battery,
    Notifications,
    Tiling,
    Session,
    Calendar,
    Access,
    Downloads,
    Devices,
}

const LINE: i32 = 0;
const SWITCH: i32 = 1;
const ITEM: i32 = 2;
const SLIDER: i32 = 3;
const TEXTS: i32 = 4;
const MEDIA: i32 = 5;
const POWER: i32 = 6;
const PASSWORD: i32 = 7;
const CARD: i32 = 8;
const SIGN: i32 = 9;
const CALENDAR: i32 = 10;
const RIGHT: i32 = 11;
const SMALL: i32 = 12;
const ANSWER: i32 = 13;
const CHOICE: i32 = 14;
const BAR: i32 = 15;
const VOLUME: i32 = 16;

// What a row does.
const SETTINGS: i32 = 1;
const OUT: i32 = 2;
const IN: i32 = 3;
const OUTS: i32 = 4;
const INS: i32 = 5;
const PLAYER: i32 = 6;
const AIRPLANE: i32 = 7;
const WIFI: i32 = 8;
const OTHERS: i32 = 9;
const SECRET: i32 = 10;
const RADIO: i32 = 11;
const DEVICES: i32 = 12;
const BRIGHT: i32 = 13;
const DND: i32 = 14;
const CLEAR: i32 = 15;
const TILE: i32 = 16;
const HINT: i32 = 17;
const LOCK: i32 = 18;
const LEAVE: i32 = 19;
const ENDING: i32 = 20;
const NEW_DESKS: i32 = 21;
const VPNS: i32 = 22;
const READER: i32 = 23;
const LENS: i32 = 24;
const CONTRAST: i32 = 25;
const INVERT: i32 = 26;
const GREY: i32 = 27;
const PAIR_ASK: i32 = 28;
const NIGHT: i32 = 37;
const LOADS: i32 = 34;
const NO_LOADS: i32 = 35;
const PHOTO_JOB: i32 = 36;
const APPS: i32 = 38;
const MODE: i32 = 30;
// From here on with a number.
/// A VPN connection, a Bluetooth device.
const VPN: i32 = 100;
const BT: i32 = 300;
/// A Bluetooth device that isn't paired.
const NEW_BT: i32 = 600;
const DEVICE: i32 = 1000;
/// A download; a drive, a phone, and its photos.
const LOAD: i32 = 5000;
const USB: i32 = 6000;
const PHONE: i32 = 6100;
const PHOTOS: i32 = 6200;
const NET: i32 = 2000;
/// A program that plays something.
const VOICE: i32 = 7000;
const GROUP: i32 = 3000;
const GROUP_CLEAR: i32 = 4000;
/// Notifications have numbers of their own, of any size.
const TOAST: i32 = 1 << 20;

/// What takes a moment to find out: read on another thread.
#[derive(Default, Clone)]
struct Slow {
    radio: Option<bool>,
    devices: Vec<bt::Device>,
    adapters: Vec<crate::settings::sys::Adapter>,
    mode: Option<Mode>,
    vpns: Vec<vpn::Vpn>,
    /// The screen reader runs, high contrast is on.
    reader: bool,
    contrast: bool,
}

struct Applet {
    ui: CosmicApplet,
    fly: Fly,
    kind: Kind,
    at: Option<Anchor>,
    state: std::rc::Weak<RefCell<State>>,
    extra: std::rc::Weak<RefCell<Extras>>,
    rows: Rc<VecModel<AppletRow>>,
    height: f32,
    slow: Arc<Mutex<Slow>>,
    asked: Option<Instant>,
    input: Option<quick::Volume>,
    /// Lists that were opened: of devices, networks, notifications of a program.
    open_list: i32,
    groups: HashSet<String>,
    joining: Option<quick::Net>,
    /// Asked to log out, restart or shut down: which, when.
    ending: Option<(usize, Instant)>,
    /// The devices, networks and programs behind the rows' numbers.
    outs: Vec<audio::Device>,
    ins: Vec<audio::Device>,
    /// Programs that play something, when they were asked for, and their icons.
    voices: Vec<audio::Session>,
    voices_at: Option<Instant>,
    faces: std::collections::HashMap<std::path::PathBuf, Option<Image>>,
    nets: Vec<quick::Net>,
    vpns: Vec<vpn::Vpn>,
    bts: Vec<bt::Device>,
    new_bts: Vec<bt::Found>,
    loads: Vec<downloads::Download>,
    plugged: devices::Devices,
    /// What is being connected.
    busy: Option<String>,
    done: Arc<Mutex<Option<bool>>>,
    apps: Vec<String>,
    day: chrono::NaiveDate,
}

thread_local! {
    static APPLET: RefCell<Option<Rc<RefCell<Applet>>>> = const { RefCell::new(None) };
}

fn applet() -> Option<Rc<RefCell<Applet>>> {
    APPLET.with(|a| a.borrow().clone())
}

/// Is there a Bluetooth radio, and is it on? (Looked up now and then.)
static RADIO_NOW: Mutex<Option<bool>> = Mutex::new(None);

pub fn radio() -> Option<bool> {
    #[cfg(debug_assertions)]
    if sample() {
        return Some(true);
    }
    *RADIO_NOW.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn look_for_radio() {
    std::thread::spawn(|| {
        let r = crate::settings::sys::bluetooth();
        *RADIO_NOW.lock().unwrap_or_else(|p| p.into_inner()) = r;
    });
}

pub fn is_open() -> bool {
    applet().is_some_and(|a| a.try_borrow().map_or(true, |a| a.fly.open))
}

pub fn close() {
    if let Some(a) = applet() {
        if let Ok(mut a) = a.try_borrow_mut() {
            a.close();
        }
    }
}

/// A button of the panel was clicked (or rested on, while another one's is open).
pub fn toggle(kind: Kind, panel: usize, state: &Rc<RefCell<State>>, extra: &Rc<RefCell<Extras>>) {
    let a = match applet() {
        Some(a) => a,
        None => match make(state, extra) {
            Ok(a) => a,
            Err(e) => return crate::shell::shell_log(&format!("applets: {e}")),
        },
    };
    let mut a = a.borrow_mut();
    let same = a.fly.open && a.kind == kind;
    a.close();
    if !same {
        a.open(kind, panel);
    }
}

/// Win+Shift+Esc.
pub fn ask_log_out(state: &Rc<RefCell<State>>, extra: &Rc<RefCell<Extras>>) {
    toggle(Kind::Session, 0, state, extra);
    if let Some(a) = applet() {
        if let Ok(mut a) = a.try_borrow_mut() {
            if let Some(at) = &mut a.at {
                at.x = at.monitor[2];
            }
            a.ending = Some((1, Instant::now()));
            a.height = 0.0;
        }
    }
}

/// Four times a second.
pub fn tick(s: &State, x: &mut Extras) {
    let Some(a) = applet() else { return };
    let Ok(mut a) = a.try_borrow_mut() else { return };
    if !a.fly.open {
        return;
    }
    if a.fly.lost_focus() {
        return a.close_with(s);
    }
    if let Some((i, since)) = a.ending {
        if since.elapsed() >= Duration::from_secs(60) {
            a.close_with(s);
            return extras::power(i);
        }
    }
    let done = a.done.lock().unwrap_or_else(|p| p.into_inner()).take();
    if let Some(ok) = done {
        a.busy = None;
        a.asked = None;
        if !ok {
            let page = if a.kind == Kind::Network { "ms-settings:network-vpn" } else { settings_page(a.kind) };
            a.close_with(s);
            return win::shell_open(page);
        }
    }
    if a.asked.is_none_or(|t| t.elapsed() > Duration::from_secs(4)) {
        a.ask();
    }
    a.show(s, x);
}

fn make(state: &Rc<RefCell<State>>, extra: &Rc<RefCell<Extras>>) -> Result<Rc<RefCell<Applet>>, slint::PlatformError> {
    let ui = CosmicApplet::new()?;
    crate::glass::dress(&ui);
    let rows = Rc::new(VecModel::<AppletRow>::default());
    ui.set_rows(ModelRc::from(rows.clone()));
    ui.set_password_label(tr("Enter the password or encryption key").into());
    ui.set_cancel_text(tr("Cancel").into());
    ui.set_connect_text(tr("Connect").into());
    let a = Rc::new(RefCell::new(Applet {
        ui,
        fly: Fly::new("Delfin COSMIC Applet (Slint)"),
        kind: Kind::Sound,
        at: None,
        state: Rc::downgrade(state),
        extra: Rc::downgrade(extra),
        rows,
        height: 0.0,
        slow: Arc::default(),
        voices: Vec::new(),
        voices_at: None,
        faces: Default::default(),
        asked: None,
        input: None,
        open_list: 0,
        groups: HashSet::new(),
        joining: None,
        ending: None,
        outs: Vec::new(),
        ins: Vec::new(),
        nets: Vec::new(),
        vpns: Vec::new(),
        bts: Vec::new(),
        new_bts: Vec::new(),
        loads: Vec::new(),
        plugged: Default::default(),
        busy: None,
        done: Arc::default(),
        apps: Vec::new(),
        day: chrono::Local::now().date_naive(),
    }));
    let b = a.borrow();
    macro_rules! on {
        ($name:ident, |$a:ident, $s:ident, $x:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = Rc::downgrade(&a);
            b.ui.$name(move |$($arg),*| {
                let Some(a) = weak.upgrade() else { return };
                let Ok(mut $a) = a.try_borrow_mut() else { return };
                let (Some(s), Some(x)) = ($a.state.upgrade(), $a.extra.upgrade()) else { return };
                #[allow(unused_mut)]
                let (Ok(mut $s), Ok(mut $x)) = (s.try_borrow_mut(), x.try_borrow_mut()) else { return };
                $body;
                if $a.fly.open {
                    $a.show(&$s, &mut $x);
                }
                super::show_status(&$s);
            });
        }};
    }
    on!(on_clicked, |a, s, x, id| a.clicked(&mut s, &mut x, id));
    on!(on_toggled, |a, s, x, id, on| a.toggled(&mut s, &mut x, id, on));
    on!(on_slid, |a, s, x, id, v| a.slid(&s, &x, id, v));
    on!(on_part, |a, s, x, id, k| a.part(&mut s, &mut x, id, k));
    on!(on_typed, |a, s, x, id, text| {
        let _ = &mut x;
        if id == PAIR_ASK {
            bt::answer(bt::Answer::Pin(text.to_string()));
        }
        if let Some(n) = a.joining.take() {
            s.wifi.connect(n, Some(text.to_string()));
        }
    });
    let weak = Rc::downgrade(&a);
    b.ui.on_close_requested(move || {
        if let Some(mut a) = weak.upgrade().as_ref().and_then(|a| a.try_borrow_mut().ok()) {
            a.close();
        }
    });
    drop(b);
    APPLET.with(|x| *x.borrow_mut() = Some(a.clone()));
    Ok(a)
}

fn row(kind: i32, id: i32, text: &str) -> AppletRow {
    AppletRow { kind, id, text: text.into(), ..Default::default() }
}

fn line() -> AppletRow {
    row(LINE, 0, "")
}

pub fn wifi_sign(signal: u32) -> &'static str {
    match signal {
        75.. => "WifiFull",
        50.. => "WifiGood",
        25.. => "WifiOk",
        _ => "WifiWeak",
    }
}

pub fn speaker_sign(v: i32, muted: bool) -> &'static str {
    match v {
        _ if muted => "VolumeMuted",
        0 => "VolumeMuted",
        1..=32 => "VolumeLow",
        33..=65 => "VolumeMedium",
        _ => "VolumeHigh",
    }
}

fn mic_sign(v: i32, muted: bool) -> &'static str {
    match v {
        _ if muted => "MicMuted",
        0 => "MicMuted",
        1..=32 => "MicLow",
        33..=65 => "MicMedium",
        _ => "MicHigh",
    }
}

/// The battery's icon on the panel and in its pop-up.
pub fn battery_sign(percent: u8, charging: bool) -> String {
    let level = match percent {
        90.. => 100,
        65.. => 80,
        35.. => 50,
        15.. => 20,
        _ => 10,
    };
    format!("{}{level}", if charging { "Charging" } else { "Battery" })
}

fn speed(bits: u64) -> String {
    let mbit = bits as f64 / 1e6;
    if bits == 0 || bits == u64::MAX {
        String::new()
    } else if mbit >= 1000.0 {
        format!("{} Gb/s", (mbit / 100.0).round() / 10.0)
    } else {
        format!("{} Mb/s", mbit.round())
    }
}

fn time_left(s: u64) -> String {
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s.div_ceil(60)),
        _ => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

fn settings_page(k: Kind) -> &'static str {
    match k {
        Kind::Sound => "ms-settings:sound",
        Kind::Network => "ms-settings:network",
        Kind::Bluetooth => "ms-settings:bluetooth",
        Kind::Battery => "ms-settings:powersleep",
        Kind::Notifications => "ms-settings:notifications",
        Kind::Tiling => "ms-settings:personalization",
        Kind::Session => "ms-settings:",
        Kind::Calendar => "ms-settings:dateandtime",
        Kind::Access => "ms-settings:easeofaccess-display",
        Kind::Downloads => "ms-settings:",
        Kind::Devices => "ms-settings:connecteddevices",
    }
}

impl Applet {
    fn open(&mut self, kind: Kind, panel: usize) {
        let (Some(state), Some(extra)) = (self.state.upgrade(), self.extra.upgrade()) else { return };
        let (Ok(s), Ok(mut x)) = (state.try_borrow(), extra.try_borrow_mut()) else { return };
        let Some(at) = Anchor::of(&s, panel) else { return };
        self.kind = kind;
        self.at = Some(at);
        self.open_list = 0;
        self.groups.clear();
        self.joining = None;
        self.ending = None;
        self.day = chrono::Local::now().date_naive();
        if kind == Kind::Sound {
            self.input = quick::Volume::open_input();
        }
        if kind == Kind::Network {
            s.wifi.set_active(true);
        }
        if kind == Kind::Bluetooth {
            bt::look(true);
        }
        devices::WATCHED.store(kind == Kind::Devices, std::sync::atomic::Ordering::Relaxed);
        self.ui.set_password_label(tr(if kind == Kind::Bluetooth { "Enter the PIN of the device (often 0000 or 1234)" } else { "Enter the password or encryption key" }).into());
        self.ask();
        self.rows.set_vec(Vec::new());
        self.height = 0.0;
        self.show(&s, &mut x);
        let _ = self.ui.show();
        self.fly.shown(&self.ui, super::flyouts::from_bar());
        self.ui.invoke_focus_keys();
        // (Texts are only measured once it has a window.)
        self.fit();
    }

    fn close(&mut self) {
        if self.fly.open {
            bt::look(false);
            devices::WATCHED.store(false, std::sync::atomic::Ordering::Relaxed);
            self.fly.closing(self.ui.window());
            let _ = self.ui.hide();
            if let Some(s) = self.state.upgrade() {
                if let Ok(s) = s.try_borrow() {
                    s.wifi.set_active(false);
                };
            }
        }
        self.joining = None;
        self.ending = None;
        self.input = None;
    }

    fn ask(&mut self) {
        self.asked = Some(Instant::now());
        let (slow, kind) = (self.slow.clone(), self.kind);
        if !matches!(kind, Kind::Network | Kind::Bluetooth | Kind::Battery | Kind::Access) {
            return;
        }
        std::thread::spawn(move || {
            let mut new = slow.lock().unwrap_or_else(|p| p.into_inner()).clone();
            match kind {
                Kind::Network => {
                    new.adapters = crate::settings::sys::adapters();
                    new.vpns = vpn::all();
                    new.radio = crate::settings::sys::bluetooth();
                }
                Kind::Bluetooth => {
                    new.radio = crate::settings::sys::bluetooth();
                    new.devices = bt::devices();
                }
                Kind::Access => (new.reader, new.contrast) = (access::reader(), access::contrast()),
                _ => new.mode = powermode::get(),
            }
            *slow.lock().unwrap_or_else(|p| p.into_inner()) = new;
        });
    }

    fn show(&mut self, s: &State, x: &mut Extras) {
        #[allow(unused_mut)]
        let mut slow = self.slow.lock().unwrap_or_else(|p| p.into_inner()).clone();
        #[cfg(debug_assertions)]
        if sample() {
            slow.radio = Some(true);
            slow.vpns = [("Biuro", true), ("Dom", false)].map(|(n, connected)| vpn::Vpn { name: n.into(), connected }).to_vec();
            slow.devices = [("WH-1000XM5", true, "Headphones"), ("MX Master 3S", true, "Mouse"), ("Galaxy S25 Ultra", false, "Phone")].map(|(n, connected, sign)| bt::Device { name: n.into(), connected, sign }).to_vec();
            slow.mode = Some(Mode::Balanced);
        }
        let rows = match self.kind {
            Kind::Sound => self.sound(s, x),
            Kind::Network => self.network(s, &slow),
            Kind::Bluetooth => self.bluetooth(&slow),
            Kind::Battery => self.battery(x, &slow),
            Kind::Notifications => self.notifications(x),
            Kind::Tiling => self.tiling(s),
            Kind::Session => self.session(),
            Kind::Calendar => self.calendar(s),
            Kind::Access => self.access(&slow),
            Kind::Downloads => self.downloads(),
            Kind::Devices => self.devices(),
        };
        let same_kinds = rows.len() == self.rows.row_count() && rows.iter().zip(self.rows.iter()).all(|(a, b)| a.kind == b.kind && a.id == b.id);
        if same_kinds {
            for (i, r) in rows.into_iter().enumerate() {
                if self.rows.row_data(i).as_ref() != Some(&r) {
                    self.rows.set_row_data(i, r);
                }
            }
        } else {
            self.rows.set_vec(rows);
        }
        self.fit();
    }

    /// As high as what is in it, on the edge the panel is at.
    fn fit(&mut self) {
        let Some(at) = self.at else { return };
        let l = super::cosmic::layout();
        let [_, top, _, bottom] = l.taken();
        let most = (at.monitor[3] - at.monitor[1]) as f32 / at.scale - top - bottom - 8.0;
        let h = self.ui.get_wanted_height().clamp(40.0, most.clamp(40.0, 1000.0));
        if (h - self.height).abs() > 0.5 {
            self.height = h;
            let w = self.ui.window();
            w.set_size(slint::LogicalSize::new(360.0, h));
            w.set_position(at.place(360.0, h, Some(at.x)));
        }
    }

    // ------------------------------------------------------------- the rows

    fn sound(&mut self, s: &State, x: &mut Extras) -> Vec<AppletRow> {
        let level = |v: &quick::Volume| ((v.level() * 100.0).round() as i32, v.muted());
        let (out, out_muted) = s.volume.as_ref().map(level).unwrap_or((0, true));
        let (inn, in_muted) = self.input.as_ref().map(level).unwrap_or((0, true));
        self.outs = audio::devices(true);
        self.ins = audio::devices(false);
        let slider = |id: i32, v: i32, sign: &str| AppletRow { sign: sign.into(), value: v, right: format!("{v}%").into(), ..row(SLIDER, id, "") };
        let mut r = vec![slider(OUT, out, speaker_sign(out, out_muted)), slider(IN, inn, mic_sign(inn, in_muted)), line()];
        for (id, head, list, first) in [(OUTS, tr("Output"), &self.outs, 0), (INS, tr("Input"), &self.ins, 500)] {
            let now = list.iter().find(|d| d.default).map_or(tr("No device selected"), |d| d.name.as_str());
            r.push(AppletRow { sub: now.into(), ..row(ITEM, id, head) });
            if self.open_list == id {
                r.extend(list.iter().enumerate().map(|(i, d)| AppletRow { indent: true, ..row(ITEM, DEVICE + first + i as i32, &d.name) }));
            }
        }
        // Each program by itself. (Asked for once a second: Windows starts to count them each time.)
        if self.voices_at.is_none_or(|t| t.elapsed() >= Duration::from_millis(900)) {
            self.voices_at = Some(Instant::now());
            self.voices = audio::sessions();
            #[cfg(debug_assertions)]
            if sample() && self.voices.len() < 2 {
                self.voices.extend(sample_voices());
            }
        }
        if !self.voices.is_empty() {
            r.push(line());
            let open = self.open_list == APPS;
            r.push(AppletRow { arrow: if open { 2 } else { 1 }, ..row(ITEM, APPS, tr("Programs")) });
            if open {
                for (i, v) in self.voices.clone().iter().enumerate() {
                    let level = (v.volume * 100.0).round() as i32;
                    let art = v.exe.as_ref().and_then(|p| self.faces.entry(p.clone()).or_insert_with(|| crate::fileicons::icon_pixels(p, 1).and_then(|(w, h, px)| super::image_from_rgba(w, h, &px))).clone());
                    r.push(AppletRow { value: level, right: format!("{level}%").into(), sign: speaker_sign(level, v.muted).into(), has_picture: art.is_some(), picture: art.unwrap_or_default(), ..row(VOLUME, VOICE + i as i32, &v.name) });
                }
            }
        }
        if let Some(t) = x.media.current().filter(|t| !t.title.is_empty()) {
            let cut = |s: &str, n: usize| if s.chars().count() > n { s.chars().take(n - 2).collect::<String>() + "…" } else { s.to_string() };
            let art: Option<Image> = x.cover(&t);
            r.push(line());
            r.push(AppletRow {
                sub: if t.artist.is_empty() { tr("Unknown artist").into() } else { cut(&t.artist, 27).into() },
                has_picture: art.is_some(),
                picture: art.unwrap_or_default(),
                on: t.playing,
                ..row(MEDIA, PLAYER, &cut(&t.title, 32))
            });
        }
        r.extend([line(), row(ITEM, SETTINGS, tr("Sound settings…"))]);
        r
    }

    fn network(&mut self, s: &State, slow: &Slow) -> Vec<AppletRow> {
        let mut r = Vec::new();
        #[cfg_attr(debug_assertions, allow(unused_mut))]
        let (present, on, mut nets, status) = {
            let w = s.wifi.state.lock().unwrap_or_else(|p| p.into_inner());
            (w.present, w.radio_on, w.networks.clone(), w.status.clone())
        };
        #[cfg(debug_assertions)]
        let (present, on, mut nets, status) = if sample() { (true, true, sample_nets(), status) } else { (present, on, nets, status) };
        let address = |wifi: bool| slow.adapters.iter().find(|a| a.up && a.wifi == wifi && !a.gateway.is_empty());
        if let Some(name) = &s.wired {
            let a = address(false);
            r.push(AppletRow {
                sign: "Wired".into(),
                sign_size: 40.0,
                sub: a.and_then(|a| a.ipv4.first()).map(|ip| trf("IPv4 address: {}", &[ip])).unwrap_or_default().into(),
                right: a.map(|a| speed(a.speed)).filter(|v| !v.is_empty()).unwrap_or_else(|| tr("Connected").into()).into(),
                ..row(TEXTS, 0, name)
            });
            r.push(line());
        }
        let airplane = present && !on && slow.radio != Some(true);
        if present {
            r.push(AppletRow { on: airplane, ..row(SWITCH, AIRPLANE, tr("Airplane mode")) });
            r.push(line());
            r.push(AppletRow { on, ..row(SWITCH, WIFI, tr("Wi-Fi")) });
        } else if s.wired.is_none() {
            r.push(AppletRow { sign: "Offline".into(), sign_size: 40.0, ..row(SIGN, 0, tr("Not connected")) });
        }
        if airplane {
            r.push(line());
            r.push(AppletRow {
                sign: "Airplane".into(),
                sign_size: 48.0,
                sub: tr("Turn it off to use Wi-Fi and Bluetooth.").into(),
                ..row(SIGN, 0, tr("Airplane mode is on"))
            });
        } else if on {
            r.push(line());
            nets.sort_by_key(|n| (!n.connected, n.profile.is_empty(), std::cmp::Reverse(n.signal)));
            let net = |i: usize, n: &quick::Net| AppletRow { sign: wifi_sign(n.signal).into(), ..row(ITEM, NET + i as i32, &n.ssid) };
            for (i, n) in nets.iter().enumerate().filter(|(_, n)| n.connected || !n.profile.is_empty()) {
                r.push(AppletRow {
                    sub: if n.connected { address(true).and_then(|a| a.ipv4.first()).map(|ip| trf("IPv4 address: {}", &[ip])).unwrap_or_default().into() } else { "".into() },
                    right: if n.connected { tr("Connected").into() } else { "".into() },
                    ..net(i, n)
                });
            }
            if r.last().is_some_and(|l| l.kind != LINE) {
                r.push(line());
            }
            if !status.is_empty() {
                r.push(row(SMALL, 0, &status));
            }
            let open = self.open_list == OTHERS;
            r.push(AppletRow { arrow: if open { 2 } else { 1 }, ..row(ITEM, OTHERS, tr("Visible wireless networks")) });
            if let Some(n) = self.joining.as_ref().filter(|_| open) {
                r.push(AppletRow { sign: wifi_sign(n.signal).into(), ..row(PASSWORD, SECRET, &n.ssid) });
            } else if open {
                r.extend(nets.iter().enumerate().filter(|(_, n)| !n.connected && n.profile.is_empty()).map(|(i, n)| net(i, n)));
            }
        }
        self.nets = nets;
        self.vpns = slow.vpns.clone();
        if !self.vpns.is_empty() {
            if r.last().is_some_and(|l| l.kind != LINE) {
                r.push(line());
            }
            let open = self.open_list == VPNS;
            r.push(AppletRow { arrow: if open { 2 } else { 1 }, ..row(ITEM, VPNS, tr("VPN connections")) });
            r.extend(self.vpns.iter().enumerate().filter(|(_, v)| open || v.connected).map(|(i, v)| AppletRow {
                sign: "Vpn".into(),
                right: if self.busy.as_ref() == Some(&v.name) { tr("Connecting…").into() } else if v.connected { tr("Connected").into() } else { "".into() },
                ..row(ITEM, VPN + i as i32, &v.name)
            }));
        }
        r.extend([line(), row(ITEM, SETTINGS, tr("Network settings…"))]);
        r
    }

    fn bluetooth(&mut self, slow: &Slow) -> Vec<AppletRow> {
        let on = slow.radio == Some(true);
        let mut r = vec![AppletRow { on, ..row(SWITCH, RADIO, tr("Bluetooth")) }];
        if let Some((name, ask)) = bt::asks().or_else(sample_ask).filter(|_| on) {
            r.push(line());
            match ask {
                bt::Ask::Enter => r.push(AppletRow { sign: "Bluetooth".into(), ..row(PASSWORD, PAIR_ASK, &name) }),
                bt::Ask::Type(pin) => r.push(AppletRow { sign: "Bluetooth".into(), sign_size: 40.0, sub: trf("Type {} on the device, then press Enter there.", &[&pin]).into(), ..row(SIGN, 0, &name) }),
                bt::Ask::Same(pin) => {
                    r.push(AppletRow { sign: "Bluetooth".into(), sign_size: 40.0, sub: trf("Does the device show the same number: {}?", &[&pin]).into(), ..row(SIGN, 0, &name) });
                    r.push(AppletRow { actions: crate::ui::list(vec![tr("Cancel").into(), tr("Confirm").into()]), ..row(ANSWER, PAIR_ASK, "") });
                }
            }
            return r;
        }
        if on {
            self.bts = slow.devices.clone();
            let busy = self.busy.clone();
            let device = |(i, d): (usize, &bt::Device)| AppletRow {
                sign: d.sign.into(),
                sign_size: 16.0,
                right: if busy.as_ref() == Some(&d.name) { tr("Connecting…").into() } else if d.connected { tr("Connected").into() } else { "".into() },
                ..row(ITEM, BT + i as i32, &d.name)
            };
            let connected: Vec<_> = slow.devices.iter().enumerate().filter(|(_, d)| d.connected).map(device).collect();
            if !connected.is_empty() {
                r.push(line());
                r.extend(connected);
            }
            r.push(line());
            let open = self.open_list == DEVICES;
            r.push(AppletRow { arrow: if open { 2 } else { 1 }, ..row(ITEM, DEVICES, tr("Other Bluetooth devices")) });
            if open {
                r.extend(slow.devices.iter().enumerate().filter(|(_, d)| !d.connected).map(device));
            }
            r.push(line());
            self.new_bts = bt::found();
            #[cfg(debug_assertions)]
            if sample() {
                self.new_bts = ["JBL Flip 6", "Keychron K3"].map(|n| bt::Found { id: n.into(), name: n.into() }).to_vec();
            }
            let none = self.new_bts.is_empty();
            r.push(AppletRow { sub: if none { tr("Looking for devices… Switch on pairing on the device.").into() } else { "".into() }, ..row(TEXTS, 0, tr("New devices")) });
            r.extend(self.new_bts.iter().take(12).enumerate().map(|(i, d)| AppletRow {
                sign: "Bluetooth".into(),
                sign_size: 16.0,
                right: if self.busy.as_ref() == Some(&d.name) { tr("Pairing…").into() } else { "".into() },
                ..row(ITEM, NEW_BT + i as i32, &d.name)
            }));
        }
        r.extend([line(), row(ITEM, SETTINGS, tr("Bluetooth settings…"))]);
        r
    }

    fn battery(&mut self, x: &mut Extras, slow: &Slow) -> Vec<AppletRow> {
        let mut r = Vec::new();
        if let Some((percent, charging)) = quick::battery() {
            let left = quick::battery_left().filter(|_| !charging);
            let sub = match left {
                Some(s) => trf("{} until empty ({}%)", &[&if s >= 3600 { format!("{} h {} min", s / 3600, s % 3600 / 60) } else { format!("{} min", s / 60) }, &percent]),
                None => format!("{percent}%"),
            };
            r.push(AppletRow { sign: battery_sign(percent, charging).into(), sub: sub.into(), ..row(TEXTS, 0, tr("Battery")) });
            r.push(line());
        }
        for (i, (m, name, about)) in [
            (Mode::Saver, tr("Power saver"), tr("Less power use, less performance.")),
            (Mode::Balanced, tr("Balanced"), tr("Standard performance and battery use.")),
            (Mode::Fast, tr("High performance"), tr("High performance and more power use.")),
        ]
        .into_iter()
        .enumerate()
        {
            r.push(AppletRow { sub: about.into(), check: slow.mode == Some(m), ..row(ITEM, MODE + i as i32, name) });
        }
        r.push(line());
        if let Some(b) = *x.bright.value.lock().unwrap_or_else(|p| p.into_inner()) {
            let sign = if b < 33 { "BrightLow" } else if b < 66 { "BrightMedium" } else { "BrightHigh" };
            r.push(AppletRow { sign: sign.into(), value: b as i32, right: format!("{b}%").into(), ..row(SLIDER, BRIGHT, "") });
            r.push(line());
        }
        r.push(row(ITEM, SETTINGS, tr("Power and battery settings…")));
        r
    }

    fn notifications(&mut self, x: &mut Extras) -> Vec<AppletRow> {
        let mut r = vec![AppletRow { on: x.dnd, ..row(SWITCH, DND, tr("Do not disturb")) }, line()];
        let all = x.notifier.all();
        #[cfg(debug_assertions)]
        let all = if sample() { sample_toasts() } else { all };
        self.apps = Vec::new();
        for t in &all {
            if !self.apps.contains(&t.app) {
                self.apps.push(t.app.clone());
            }
        }
        if all.is_empty() {
            let allowed = x.notifier.allowed();
            r.push(AppletRow {
                sign: "Bell".into(),
                sign_size: 40.0,
                sub: if allowed { "".into() } else { tr("Windows doesn't let Delfin read notifications (Settings › Privacy › Notifications).").into() },
                ..row(SIGN, 0, tr("No notifications"))
            });
            return r;
        }
        r.push(row(RIGHT, CLEAR, tr("Clear all notifications")));
        for (g, app) in self.apps.iter().enumerate() {
            // (Newest first; of each program only that one until asked for more.)
            let of: Vec<_> = all.iter().filter(|t| t.app == *app).collect();
            let open = self.groups.contains(app);
            for t in of.iter().take(if open { usize::MAX } else { 1 }) {
                let c = x.card(t);
                r.push(AppletRow {
                    kind: CARD,
                    id: TOAST + t.id as i32,
                    sign: c.app,
                    right: c.when,
                    text: c.title,
                    sub: c.body,
                    picture: c.icon,
                    has_picture: c.has_icon,
                    actions: c.actions,
                    ..Default::default()
                });
            }
            if of.len() > 1 {
                r.push(row(RIGHT, GROUP + g as i32, &if open { tr("Show less").to_string() } else { trf("Show {} more", &[&(of.len() - 1)]) }));
                if open {
                    r.push(row(RIGHT, GROUP_CLEAR + g as i32, tr("Clear group")));
                }
            }
        }
        r
    }

    fn tiling(&mut self, s: &State) -> Vec<AppletRow> {
        let key = |text: &str, keys: &str| AppletRow { right: keys.into(), ..row(TEXTS, 0, text) };
        vec![
            AppletRow { on: s.tiler.is_on(s.desks.current), ..row(SWITCH, TILE, tr("Tile current workspace")) },
            line(),
            AppletRow { value: !s.tiler.new_desks as i32, actions: crate::ui::list(vec![tr("Tiled").into(), tr("Floating").into()]), ..row(CHOICE, NEW_DESKS, tr("New workspace behavior")) },
            line(),
            key(tr("Navigate windows"), tr("Win + arrows")),
            key(tr("Move window"), tr("Shift + Win + arrows")),
            key(tr("Toggle floating window"), "Win + G"),
            line(),
            AppletRow { on: s.look.active_hint, ..row(SWITCH, HINT, tr("Active hint")) },
            line(),
            row(ITEM, SETTINGS, tr("Window management settings…")),
        ]
    }

    fn downloads(&mut self) -> Vec<AppletRow> {
        use downloads::State as S;
        self.loads = downloads::list();
        let size = |b: u64| crate::fsops::fmt_size(b);
        let mut r = Vec::new();
        for done in [false, true] {
            let some: Vec<(usize, &downloads::Download)> = self.loads.iter().enumerate().filter(|(_, d)| (d.state == S::Done) == done).collect();
            if some.is_empty() {
                continue;
            }
            if !r.is_empty() {
                r.push(line());
            }
            if done {
                r.push(row(RIGHT, NO_LOADS, tr("Clear list")));
            }
            r.extend(some.into_iter().take(8).map(|(i, d)| {
                let got = match d.total {
                    _ if d.state == S::Done => size(d.got),
                    Some(t) => trf("{} of {}", &[&size(d.got), &size(t)]),
                    None => size(d.got),
                };
                let more = match d.state {
                    S::Waiting => format!(" \u{2013} {}", tr("waiting")),
                    S::Running if d.speed > 0.0 => format!(" \u{2013} {}/s{}", size(d.speed as u64), d.seconds_left().map(|s| format!(" \u{2013} {}", time_left(s))).unwrap_or_default()),
                    _ => String::new(),
                };
                let sign = if done { "Ok" } else { "Download" };
                AppletRow {
                    sign: sign.into(),
                    sub: format!("{got}{more}").into(),
                    value: if done { -1 } else { d.part().map_or(2000, |p| (p * 1000.0) as i32) },
                    on: d.state == S::Waiting,
                    actions: crate::ui::list(vec!["Folder".into()]),
                    ..row(BAR, LOAD + i as i32, &d.name)
                }
            }));
        }
        if r.is_empty() {
            r.push(AppletRow { sign: "Download".into(), sign_size: 40.0, sub: tr("Files your browser downloads show up here.").into(), ..row(SIGN, 0, tr("No downloads")) });
        }
        r.extend([line(), row(ITEM, LOADS, tr("Open the Downloads folder"))]);
        r
    }

    fn devices(&mut self) -> Vec<AppletRow> {
        self.plugged = devices::now();
        let d = &self.plugged;
        let size = |b: u64| crate::fsops::fmt_size(b);
        let used = |free: u64, total: u64| if total > 0 { 1000 - (free as f64 / total as f64 * 1000.0) as i32 } else { -1 };
        let mut r: Vec<AppletRow> = d
            .usb
            .iter()
            .enumerate()
            .map(|(i, u)| AppletRow {
                sign: "Drive".into(),
                sub: if u.total > 0 { trf("{} free of {}", &[&size(u.free), &size(u.total)]).into() } else { "".into() },
                value: used(u.free, u.total),
                actions: crate::ui::list(vec!["Eject".into()]),
                ..row(BAR, USB + i as i32, &u.name())
            })
            .collect();
        for (i, p) in d.phones.iter().enumerate() {
            if !r.is_empty() {
                r.push(line());
            }
            let battery = p.battery.map(|b| format!(" \u{2013} {}", trf("battery {}%", &[&b]))).unwrap_or_default();
            let room = if p.total > 0 { trf("{} free of {}", &[&size(p.free), &size(p.total)]) } else { tr("Phone").to_string() };
            r.push(AppletRow {
                sign: "Phone".into(),
                sub: if p.locked { tr("Unlock it and allow file transfer.").into() } else { format!("{room}{battery}").into() },
                value: if p.locked { -1 } else { used(p.free, p.total) },
                actions: if p.locked { Default::default() } else { crate::ui::list(vec!["Folder".into()]) },
                ..row(BAR, PHONE + i as i32, &p.name)
            });
            match d.job.as_ref().filter(|j| j.phone == p.name) {
                Some(j) => r.push(AppletRow {
                    sign: "Download".into(),
                    sub: j.total.map_or(j.file.clone(), |t| format!("{} / {t} \u{2013} {}", j.done, j.file)).into(),
                    value: j.total.map_or(2000, |t| (j.done * 1000 / t.max(1)) as i32),
                    actions: crate::ui::list(vec!["Close".into()]),
                    ..row(BAR, PHOTO_JOB, if j.total.is_some() { tr("Copying photos") } else { tr("Looking for photos…") })
                }),
                None if !p.locked && d.job.is_none() => r.push(AppletRow { indent: true, ..row(ITEM, PHOTOS + i as i32, tr("Copy new photos to this PC")) }),
                None => {}
            }
        }
        if r.is_empty() {
            r.push(AppletRow { sign: "Drive".into(), sign_size: 40.0, ..row(SIGN, 0, tr("Nothing is plugged in")) });
        }
        r.extend([line(), row(ITEM, SETTINGS, tr("Device settings…"))]);
        r
    }

    fn access(&mut self, slow: &Slow) -> Vec<AppletRow> {
        use crate::shell::zoom;
        let switch = |id: i32, text: &str, on: bool| AppletRow { on, ..row(SWITCH, id, text) };
        vec![
            switch(READER, tr("Screen reader"), slow.reader),
            switch(LENS, tr("Magnifier"), zoom::level() > 100),
            switch(CONTRAST, tr("High contrast"), slow.contrast),
            switch(INVERT, tr("Invert colors"), zoom::effect() == 1),
            switch(GREY, tr("Shades of grey"), zoom::effect() == 2),
            switch(NIGHT, tr("Night light"), crate::shell::panelcfg::PanelCfg::load().night != 0),
            line(),
            row(ITEM, SETTINGS, tr("Accessibility settings…")),
        ]
    }

    fn session(&mut self) -> Vec<AppletRow> {
        if let Some((i, since)) = self.ending {
            let left = 60u64.saturating_sub(since.elapsed().as_secs());
            let (sign, ask, does) = match i {
                1 => ("LogOut", tr("Close all apps and log out?"), trf("You will be logged out in {} s.", &[&left])),
                2 => ("Reboot", tr("Restart now?"), trf("The PC will restart in {} s.", &[&left])),
                _ => ("Shutdown", tr("Shut down now?"), trf("The PC will shut down in {} s.", &[&left])),
            };
            return vec![
                AppletRow { sign: sign.into(), sign_size: 40.0, sub: does.into(), ..row(SIGN, 0, ask) },
                AppletRow { actions: crate::ui::list(vec![tr("Cancel").into(), match i { 1 => tr("Log Out"), 2 => tr("Restart"), _ => tr("Turn off") }.into()]), ..row(ANSWER, ENDING, "") },
            ];
        }
        vec![
            row(ITEM, SETTINGS, tr("Settings…")),
            line(),
            AppletRow { sign: "Lock".into(), right: "Win + L".into(), ..row(ITEM, LOCK, tr("Lock screen")) },
            AppletRow { sign: "LogOut".into(), ..row(ITEM, LEAVE, tr("Log Out")) },
            line(),
            AppletRow { actions: crate::ui::list([tr("Sleep"), tr("Restart"), tr("Shut Down")].map(Into::into).to_vec()), ..row(POWER, ENDING, "") },
        ]
    }

    /// The first day shown: that of the week the month begins in.
    fn first_shown(&self, from: u8) -> chrono::NaiveDate {
        let first = self.day.with_day(1).unwrap_or(self.day);
        first - chrono::Duration::days((first.weekday().num_days_from_monday() as i64 - from as i64).rem_euclid(7))
    }

    fn calendar(&mut self, s: &State) -> Vec<AppletRow> {
        let from = s.look.week_from;
        let names: Vec<slint::SharedString> = (0..7).map(|d| crate::i18n::weekday_short(d + from as u32).into()).collect();
        if self.ui.get_weekdays().iter().ne(names.iter().cloned()) {
            self.ui.set_weekdays(crate::ui::list(names));
        }
        let today = chrono::Local::now().date_naive();
        let start = self.first_shown(from);
        let days: Vec<AppletDay> = (0..42)
            .map(|i| start + chrono::Duration::days(i))
            .map(|d| AppletDay { day: d.day() as i32, other: d.month() != self.day.month(), today: d == today, chosen: d == self.day })
            .collect();
        if self.ui.get_days().iter().ne(days.iter().cloned()) {
            self.ui.set_days(crate::ui::list(days));
        }
        let name = crate::i18n::weekday_name(self.day.weekday().num_days_from_monday());
        let date = format!("{} {} {}", self.day.day(), crate::i18n::month_in_date(self.day.month()), self.day.year());
        vec![AppletRow { sub: name.into(), ..row(CALENDAR, 0, &date) }, line(), row(ITEM, SETTINGS, tr("Date, time and calendar settings…"))]
    }

    // ------------------------------------------------------------- what they do

    fn clicked(&mut self, s: &mut State, x: &mut Extras, id: i32) {
        let list = |a: &mut Self, id: i32| a.open_list = if a.open_list == id { 0 } else { id };
        match id {
            SETTINGS => {
                self.close_with(s);
                win::shell_open(settings_page(self.kind));
            }
            OUT => {
                if let Some(v) = &s.volume {
                    v.set_muted(!v.muted());
                }
            }
            IN => {
                if let Some(v) = &self.input {
                    v.set_muted(!v.muted());
                }
            }
            OUTS | INS | APPS | OTHERS | DEVICES | VPNS => {
                self.joining = None;
                list(self, id);
            }
            PLAYER => {
                self.close_with(s);
                x.media_do(s, 4);
            }
            SECRET => self.joining = None,
            CLEAR => {
                x.notifier.clear();
                x.show_bell(s);
            }
            LOCK => {
                self.close_with(s);
                extras::power(0);
            }
            LEAVE => self.ending = Some((1, Instant::now())),
            MODE..=32 => {
                let m = [Mode::Saver, Mode::Balanced, Mode::Fast][(id - MODE) as usize];
                let slow = self.slow.clone();
                slow.lock().unwrap_or_else(|p| p.into_inner()).mode = Some(m);
                std::thread::spawn(move || {
                    powermode::set(m);
                    let now = powermode::get();
                    slow.lock().unwrap_or_else(|p| p.into_inner()).mode = now;
                });
            }
            LOADS => {
                self.close_with(s);
                win::spawn_self(dirs::download_dir().as_deref());
            }
            NO_LOADS => downloads::clear(),
            PHOTO_JOB => {}
            LOAD..USB => {
                let Some(d) = self.loads.get((id - LOAD) as usize).cloned() else { return };
                self.close_with(s);
                if d.state == downloads::State::Done { win::shell_open(d.target.as_os_str()) } else { win::spawn_self(d.target.parent()) }
            }
            USB..PHONE => {
                let Some(u) = self.plugged.usb.get((id - USB) as usize).cloned() else { return };
                self.close_with(s);
                win::spawn_self(Some(&u.root()));
            }
            PHONE..PHOTOS => {
                let Some(p) = self.plugged.phones.get((id - PHONE) as usize).cloned() else { return };
                self.close_with(s);
                win::spawn_self(Some(&p.path));
            }
            PHOTOS..=6299 => {
                if let Some(p) = self.plugged.phones.get((id - PHOTOS) as usize) {
                    devices::bring_photos(p);
                }
            }
            VOICE..=7999 => {
                if let Some(v) = self.voices.get_mut((id - VOICE) as usize) {
                    v.muted = !v.muted;
                    audio::set_session(v.pid, v.system, None, Some(v.muted));
                }
            }
            TOAST.. => {
                let t = x.notifier.all().into_iter().find(|t| t.id as i32 == id - TOAST);
                self.close_with(s);
                if let Some(t) = t {
                    x.open_notification(s, &t, None);
                }
            }
            GROUP_CLEAR.. => {
                if let Some(app) = self.apps.get((id - GROUP_CLEAR) as usize) {
                    x.notifier.all().iter().filter(|t| t.app == *app).for_each(|t| x.notifier.remove(t.id));
                    x.show_bell(s);
                }
            }
            GROUP.. => {
                if let Some(app) = self.apps.get((id - GROUP) as usize).cloned() {
                    if !self.groups.remove(&app) {
                        self.groups.insert(app);
                    }
                }
            }
            NET.. => {
                let Some(n) = self.nets.get((id - NET) as usize).cloned() else { return };
                if n.connected {
                    s.wifi.disconnect();
                } else if !n.secured || !n.profile.is_empty() {
                    s.wifi.connect(n, None);
                } else if n.security().is_none() {
                    // Of a company or school: Windows asks for name and certificate.
                    self.close_with(s);
                    win::shell_open("ms-settings:network-wifi");
                } else {
                    self.joining = Some(n);
                }
            }
            NEW_BT..=999 => {
                let Some(d) = self.new_bts.get((id - NEW_BT) as usize).cloned() else { return };
                self.work(d.name, move || bt::pair(&d.id));
            }
            PAIR_ASK => bt::answer(bt::Answer::No),
            BT..NEW_BT => {
                let Some(d) = self.bts.get((id - BT) as usize).cloned() else { return };
                // (What plays no sound can only be connected from its own side.)
                self.work(d.name.clone(), move || bt::connect(&d.name, !d.connected));
            }
            VPN..BT => {
                let Some(v) = self.vpns.get((id - VPN) as usize).cloned() else { return };
                self.work(v.name.clone(), move || {
                    if v.connected {
                        vpn::disconnect(&v.name);
                        return true;
                    }
                    vpn::connect(&v.name)
                });
            }
            DEVICE.. => {
                let i = (id - DEVICE) as usize;
                let d = if i >= 500 { self.ins.get(i - 500) } else { self.outs.get(i) };
                if let Some(d) = d {
                    audio::set_default(&d.id);
                    self.open_list = 0;
                    if i >= 500 {
                        self.input = quick::Volume::open_input();
                    } else {
                        s.volume = quick::Volume::open();
                    }
                }
            }
            _ => {}
        }
    }

    /// Something that takes a while; false means that Windows has to do it.
    fn work(&mut self, name: String, f: impl FnOnce() -> bool + Send + 'static) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(name);
        let done = self.done.clone();
        std::thread::spawn(move || {
            let ok = f();
            *done.lock().unwrap_or_else(|p| p.into_inner()) = Some(ok);
        });
    }

    /// (The state is borrowed already.)
    fn close_with(&mut self, s: &State) {
        s.wifi.set_active(false);
        self.close();
    }

    fn toggled(&mut self, s: &mut State, x: &mut Extras, id: i32, on: bool) {
        let radio = |slow: Arc<Mutex<Slow>>, on: bool| {
            std::thread::spawn(move || {
                let ok = crate::settings::sys::set_bluetooth(on);
                let now = if ok { Some(on) } else { crate::settings::sys::bluetooth() };
                slow.lock().unwrap_or_else(|p| p.into_inner()).radio = now;
                *RADIO_NOW.lock().unwrap_or_else(|p| p.into_inner()) = now;
            });
        };
        match id {
            AIRPLANE => {
                s.wifi.set_radio(!on);
                if radio_known(&self.slow) {
                    radio(self.slow.clone(), !on);
                }
            }
            WIFI => s.wifi.set_radio(on),
            RADIO => radio(self.slow.clone(), on),
            DND => {
                x.dnd = on;
                crate::shell::panelcfg::PanelCfg::change(|c| c.dnd = on);
                x.show_bell(s);
            }
            READER | CONTRAST => {
                let slow = self.slow.clone();
                let mut now = slow.lock().unwrap_or_else(|p| p.into_inner());
                *if id == READER { &mut now.reader } else { &mut now.contrast } = on;
                drop(now);
                self.asked = Some(Instant::now());
                std::thread::spawn(move || if id == READER { access::set_reader(on) } else { access::set_contrast(on) });
            }
            LENS => crate::shell::zoom::set(if on { 150 } else { 100 }),
            INVERT => crate::shell::panelcfg::PanelCfg::change(|c| c.effect = on as u8),
            GREY => crate::shell::panelcfg::PanelCfg::change(|c| c.effect = 2 * on as u8),
            NIGHT => {
                let mut c = crate::shell::panelcfg::PanelCfg::load();
                c.night = on as u8;
                c.save();
                crate::theme::notify_shell();
            }
            TILE => super::cosmic::set_tiling(s, on),
            HINT => {
                let mut c = crate::shell::panelcfg::PanelCfg::load();
                c.active_hint = on;
                c.save();
                s.look.active_hint = on;
                super::show_hint(s);
            }
            _ => {}
        }
    }

    fn slid(&mut self, s: &State, x: &Extras, id: i32, v: i32) {
        let set = |vol: &Option<quick::Volume>| {
            if let Some(vol) = vol {
                vol.set_level(v as f32 / 100.0);
                if v > 0 && vol.muted() {
                    vol.set_muted(false);
                }
            }
        };
        match id {
            OUT => set(&s.volume),
            IN => set(&self.input),
            BRIGHT => x.bright.set(v.max(1) as u32),
            VOICE..=7999 => {
                if let Some(s) = self.voices.get_mut((id - VOICE) as usize) {
                    (s.volume, s.muted) = (v as f32 / 100.0, s.muted && v == 0);
                    audio::set_session(s.pid, s.system, Some(s.volume), Some(s.muted));
                }
            }
            _ => {}
        }
    }

    fn part(&mut self, s: &mut State, x: &mut Extras, id: i32, k: i32) {
        match id {
            PLAYER => x.media_do(s, k),
            PHOTO_JOB => devices::stop_photos(),
            LOAD..USB => {
                let Some(d) = self.loads.get((id - LOAD) as usize).cloned() else { return };
                self.close_with(s);
                if d.state == downloads::State::Done { win::reveal(&d.target) } else { win::spawn_self(d.target.parent()) }
            }
            USB..PHONE => {
                if let Some(u) = self.plugged.usb.get((id - USB) as usize) {
                    x.eject(u.drive.clone());
                }
            }
            PHONE..PHOTOS => self.clicked(s, x, id),
            NEW_DESKS => super::cosmic::set_new_desks(s, k == 0),
            PAIR_ASK => bt::answer(if k == 1 { bt::Answer::Yes } else { bt::Answer::No }),
            ENDING if self.ending.is_some() => {
                let i = self.ending.take().map_or(0, |e| e.0);
                if k == 1 {
                    self.close_with(s);
                    extras::power(i);
                }
            }
            ENDING if k == 0 => {
                self.close_with(s);
                std::thread::spawn(|| unsafe {
                    windows_sys::Win32::System::Power::SetSuspendState(0, 0, 0);
                });
            }
            ENDING => self.ending = Some((k as usize + 1, Instant::now())),
            0 if k >= 100 => {
                self.day = self.first_shown(s.look.week_from) + chrono::Duration::days((k - 100) as i64);
            }
            0 => {
                let m = chrono::Months::new(1);
                self.day = if k < 0 { self.day.checked_sub_months(m) } else { self.day.checked_add_months(m) }.unwrap_or(self.day);
            }
            TOAST.. => {
                let t = x.notifier.all().into_iter().find(|t| t.id as i32 == id - TOAST);
                let Some(t) = t else { return };
                if k < 0 {
                    x.notifier.remove(t.id);
                    x.show_bell(s);
                } else {
                    self.close_with(s);
                    x.open_notification(s, &t, Some(k as usize));
                }
            }
            _ => {}
        }
    }
}

/// Something to look at where there is no hardware (test builds only).
#[cfg(debug_assertions)]
pub fn sample() -> bool {
    std::env::var_os("DELFIN_SAMPLE").is_some()
}

#[cfg(debug_assertions)]
fn sample_nets() -> Vec<quick::Net> {
    [("Dom 5 GHz", "Dom 5 GHz", 88, true), ("Biuro", "Biuro", 60, false), ("Sąsiad", "", 40, false), ("Kawiarnia", "", 20, false)]
        .map(|(ssid, profile, signal, connected)| quick::Net { ssid: ssid.into(), profile: profile.into(), signal, secured: true, connected, auth: 7, cipher: 4 })
        .to_vec()
}

#[cfg(debug_assertions)]
fn sample_voices() -> Vec<audio::Session> {
    [("Firefox", 0.8, false), ("Spotify", 0.45, false), ("Discord", 1.0, true)].map(|(name, volume, muted)| audio::Session { pid: 0, name: name.into(), exe: None, volume, muted, system: false }).to_vec()
}

#[cfg(debug_assertions)]
pub fn sample_toasts() -> Vec<crate::shell::notify::Toast> {
    let now = chrono::Local::now().timestamp();
    [("Discord", "Nowa wiadomość", "Gramy dziś wieczorem?", 120), ("Discord", "Ala", "Wysłała zdjęcie", 900), ("Aktualizacje", "Gotowe do instalacji", "Zapisz pracę i uruchom komputer ponownie, kiedy Ci pasuje. Potrwa to kilka minut.", 7300)]
        .into_iter()
        .enumerate()
        .map(|(i, (app, title, body, ago))| crate::shell::notify::Toast { id: i as u32 + 1, app: app.into(), aumid: app.into(), title: title.into(), body: body.into(), time: now - ago, ..Default::default() })
        .collect()
}

/// (`DELFIN_SAMPLE=pin`: to look at the question.)
fn sample_ask() -> Option<(String, bt::Ask)> {
    (cfg!(debug_assertions) && std::env::var("DELFIN_SAMPLE").is_ok_and(|v| v == "pin")).then(|| ("JBL Flip 6".into(), bt::Ask::Same("402 817".into())))
}

fn radio_known(slow: &Arc<Mutex<Slow>>) -> bool {
    slow.lock().unwrap_or_else(|p| p.into_inner()).radio.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_and_speeds() {
        assert_eq!(battery_sign(100, false), "Battery100");
        assert_eq!(battery_sign(64, true), "Charging50");
        assert_eq!(battery_sign(3, false), "Battery10");
        assert_eq!(speed(1_000_000_000), "1 Gb/s");
        assert_eq!(speed(2_500_000_000), "2.5 Gb/s");
        assert_eq!(speed(866_700_000), "867 Mb/s");
        assert_eq!(speed(0), "");
        assert_eq!((speaker_sign(50, false), speaker_sign(50, true), mic_sign(0, false)), ("VolumeMedium", "VolumeMuted", "MicMuted"));
    }
}

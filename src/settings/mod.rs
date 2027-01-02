//! Delfin Settings (`delfin.exe --settings [page]`): Delfin's own take on the
//! Windows 11 Settings app, which can't start without Explorer. System
//! (display, sound, power, storage, about), devices, network,
//! personalization, apps, accounts, time and language, Windows Update and
//! Delfin itself. `page` is a Delfin page name or an `ms-settings:` link.
//!
//! Each page is built as a list of rows with what they do (`rows`), from the
//! values in `Settings`; the window (`ui/settings.slint`) shows any such list.

pub(crate) mod ico;
pub(crate) mod ease;
mod keys;
mod look;
mod more;
mod rows;
mod software;
mod terminal;
pub(crate) mod sys;

use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::shell::panelcfg::PanelCfg;
use crate::shell::quick;
use crate::taskmgr::sys::{fmt_bytes, StartupItem};
use crate::ui::{SetPicture, SetRow, SetText, SettingsWindow, SideRow};
use rows::{as_text, Act, Ev, Lists, Rows};
use slint::{Color, ComponentHandle, Image, ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Slot<T> = Arc<Mutex<Option<T>>>;
type Pixels = (usize, usize, Vec<u8>);

fn take<T>(s: &Slot<T>) -> Option<T> {
    s.lock().unwrap_or_else(|p| p.into_inner()).take()
}

/// Run `f` on its own thread; the result lands in the returned slot.
fn spawn<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Slot<T> {
    let slot: Slot<T> = Arc::new(Mutex::new(None));
    let s = slot.clone();
    std::thread::spawn(move || {
        unsafe { windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2) };
        let v = f();
        *s.lock().unwrap_or_else(|p| p.into_inner()) = Some(v);
        crate::pace::nudge();
    });
    slot
}

// ------------------------------------------------------------------ pages

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Page {
    System,
    Display,
    Sound,
    Power,
    Storage,
    About,
    Devices,
    Mouse,
    Keyboard,
    Shortcuts,
    Printers,
    Network,
    Personalization,
    Look,
    Applets,
    Apps,
    Installed,
    Software,
    Startup,
    Accounts,
    Passwords,
    Variables,
    Time,
    Update,
    Delfin,
    Access,
    Notices,
    Defaults,
    Terminal,
}

const TOP: [Page; 10] =
    [Page::System, Page::Devices, Page::Network, Page::Personalization, Page::Apps, Page::Accounts, Page::Time, Page::Access, Page::Update, Page::Delfin];

const ALL: [Page; 29] = [
    Page::Terminal,
    Page::Access,
    Page::Notices,
    Page::Defaults,
    Page::System,
    Page::Display,
    Page::Sound,
    Page::Power,
    Page::Storage,
    Page::About,
    Page::Devices,
    Page::Mouse,
    Page::Keyboard,
    Page::Shortcuts,
    Page::Printers,
    Page::Network,
    Page::Personalization,
    Page::Look,
    Page::Applets,
    Page::Apps,
    Page::Installed,
    Page::Software,
    Page::Startup,
    Page::Accounts,
    Page::Passwords,
    Page::Variables,
    Page::Time,
    Page::Update,
    Page::Delfin,
];

impl Page {
    fn parent(self) -> Page {
        match self {
            Page::Display | Page::Sound | Page::Power | Page::Storage | Page::About | Page::Notices => Page::System,
            Page::Mouse | Page::Keyboard | Page::Shortcuts | Page::Printers => Page::Devices,
            Page::Look | Page::Applets => Page::Personalization,
            Page::Terminal => Page::Delfin,
            Page::Passwords | Page::Variables => Page::Accounts,
            Page::Installed | Page::Software | Page::Startup | Page::Defaults => Page::Apps,
            p => p,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Page::System => tr("System"),
            Page::Display => tr("Display"),
            Page::Sound => tr("Sound"),
            Page::Power => tr("Power & battery"),
            Page::Storage => tr("Storage"),
            Page::About => tr("About"),
            Page::Devices => tr("Bluetooth & devices"),
            Page::Mouse => tr("Mouse"),
            Page::Keyboard => tr("Keyboard"),
            Page::Shortcuts => tr("Keyboard shortcuts"),
            Page::Printers => tr("Printers"),
            Page::Passwords => tr("Saved passwords"),
            Page::Variables => tr("Environment variables"),
            Page::Network => tr("Network & internet"),
            Page::Personalization => tr("Personalization"),
            Page::Look => tr("Customize theme"),
            Page::Applets => tr("Applets"),
            Page::Apps => tr("Apps"),
            Page::Installed => tr("Installed apps"),
            Page::Software => tr("Software"),
            Page::Startup => tr("Startup"),
            Page::Accounts => tr("Accounts"),
            Page::Time => tr("Time & language"),
            Page::Update => "Windows Update",
            Page::Delfin => "Delfin",
            Page::Access => tr("Accessibility"),
            Page::Notices => tr("Notifications"),
            Page::Defaults => tr("Default apps"),
            Page::Terminal => tr("Terminal"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Page::System => ico::MONITOR,
            Page::Display => ico::MONITOR,
            Page::Sound => ico::SPEAKER,
            Page::Power => ico::POWER,
            Page::Storage => ico::DRIVE,
            Page::About => ico::INFO,
            Page::Devices => ico::BLUETOOTH,
            Page::Mouse => ico::MOUSE,
            Page::Keyboard | Page::Shortcuts => ico::KEYBOARD,
            Page::Printers => ico::PRINTER,
            Page::Passwords => ico::LOCK,
            Page::Variables => ico::SLIDERS,
            Page::Network => ico::GLOBE,
            Page::Personalization | Page::Look => ico::BRUSH,
            Page::Apps | Page::Applets => ico::APPS,
            Page::Installed => ico::LIST,
            Page::Software => ico::UPDATE,
            Page::Startup => ico::START,
            Page::Accounts => ico::PERSON,
            Page::Time => ico::CLOCK,
            Page::Update => ico::UPDATE,
            Page::Delfin => ico::DELFIN,
            Page::Access => ico::EASE,
            Page::Notices => ico::BELL,
            Page::Defaults => ico::LIST,
            Page::Terminal => ico::TERMINAL,
        }
    }

    /// The colour of the icon in the side bar.
    fn tint(self) -> Color {
        let hex = |v: u32| Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8);
        match self.parent() {
            Page::System => hex(0x4cc2ff),
            Page::Devices => hex(0x3b9cf0),
            Page::Network => hex(0x5fb2f2),
            Page::Personalization => hex(0xf7894a),
            Page::Apps => hex(0xa98bf5),
            Page::Accounts => hex(0x4fc47b),
            Page::Time => hex(0x2fb8c6),
            Page::Update => hex(0x3d8bfd),
            Page::Access => hex(0x6f9df5),
            _ => hex(0x3daee9),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Page::System => "system",
            Page::Display => "display",
            Page::Sound => "sound",
            Page::Power => "power",
            Page::Storage => "storage",
            Page::About => "about",
            Page::Devices => "devices",
            Page::Mouse => "mouse",
            Page::Keyboard => "keyboard",
            Page::Shortcuts => "shortcuts",
            Page::Printers => "printers",
            Page::Passwords => "passwords",
            Page::Variables => "variables",
            Page::Network => "network",
            Page::Personalization => "personalization",
            Page::Look => "theme",
            Page::Applets => "applets",
            Page::Apps => "apps",
            Page::Installed => "installed",
            Page::Software => "software",
            Page::Startup => "startup",
            Page::Accounts => "accounts",
            Page::Time => "time",
            Page::Update => "update",
            Page::Delfin => "delfin",
            Page::Access => "accessibility",
            Page::Notices => "notifications",
            Page::Defaults => "defaults",
            Page::Terminal => "terminal",
        }
    }
}

/// The page for a Delfin page name or an `ms-settings:` link (None = Delfin
/// has no such page).
pub fn page_for(uri: &str) -> Option<Page> {
    let p = uri.trim().trim_start_matches("ms-settings:").to_lowercase();
    let p = p.as_str();
    if let Some(pg) = ALL.iter().find(|pg| pg.name() == p) {
        return Some(*pg);
    }
    let starts = |s: &str| p.starts_with(s);
    Some(match p {
        "" | "home" => Page::System,
        "apps-volume" => Page::Sound,
        "startupapps" => Page::Startup,
        "personalization-background" | "personalization" | "colors" | "themes" | "taskbar" | "lockscreen" => Page::Personalization,
        _ if starts("display") || starts("screenrotation") || starts("nightlight") => Page::Display,
        _ if starts("sound") => Page::Sound,
        _ if starts("powersleep") || starts("batterysaver") || starts("power") => Page::Power,
        _ if starts("storage") => Page::Storage,
        _ if starts("about") || starts("deviceencryption") => Page::About,
        _ if starts("mousetouchpad") || starts("devices-touchpad") => Page::Mouse,
        _ if starts("printers") => Page::Printers,
        _ if starts("keyboard") || starts("typing") || starts("regionlanguage-keyboard") => Page::Keyboard,
        _ if starts("bluetooth") || starts("connecteddevices") || starts("usb") || starts("camera") || starts("autoplay") => {
            Page::Devices
        }
        _ if starts("network") || starts("wifi") || starts("ethernet") || starts("proxy") || starts("airplanemode") || starts("datausage") => {
            Page::Network
        }
        _ if starts("personalization") => Page::Personalization,
        _ if starts("appsfeatures") || starts("optionalfeatures") => Page::Installed,
        _ if starts("defaultapps") => Page::Defaults,
        _ if starts("easeofaccess") => Page::Access,
        _ if starts("notifications") || starts("quiethours") => Page::Notices,
        _ if starts("apps") => Page::Apps,
        _ if starts("yourinfo") || starts("accounts") || starts("emailandaccounts") || starts("otherusers") || starts("signinoptions") => {
            Page::Accounts
        }
        _ if starts("dateandtime") || starts("region") => Page::Time,
        _ if starts("windowsupdate") => Page::Update,
        _ => return None,
    })
}

/// Things the search box finds (English; shown translated).
const SEARCH: &[(&str, Page)] = &[
    ("Screen reader", Page::Access),
    ("Magnifier", Page::Access),
    ("High contrast", Page::Access),
    ("Colour filter", Page::Access),
    ("Pointer size", Page::Access),
    ("Shake the pointer to find it", Page::Access),
    ("Mono sound", Page::Access),
    ("On-screen keyboard", Page::Access),
    ("Sticky keys", Page::Access),
    ("Notifications", Page::Notices),
    ("Do not disturb", Page::Notices),
    ("Default apps", Page::Defaults),
    ("Web browser", Page::Defaults),
    ("Terminal", Page::Terminal),
    ("Profiles", Page::Terminal),
    ("Interface density", Page::Personalization),
    ("Clock of the panel", Page::Time),
    ("Balance", Page::Sound),
    ("Brightness", Page::Display),
    ("Resolution", Page::Display),
    ("Refresh rate", Page::Display),
    ("Orientation", Page::Display),
    ("Volume", Page::Sound),
    ("Volume mixer", Page::Sound),
    ("Microphone", Page::Sound),
    ("Sleep", Page::Power),
    ("Battery", Page::Power),
    ("Power plan", Page::Power),
    ("Screen and sleep", Page::Power),
    ("Temporary files", Page::Storage),
    ("Recycle Bin", Page::Storage),
    ("Disk Cleanup", Page::Storage),
    ("Search files on the whole PC", Page::Storage),
    ("Rename this PC", Page::About),
    ("Processor", Page::About),
    ("Device Manager", Page::About),
    ("Bluetooth", Page::Devices),
    ("Printers", Page::Printers),
    ("Keyboard layouts", Page::Keyboard),
    ("Keyboard shortcuts", Page::Shortcuts),
    ("Caps Lock", Page::Shortcuts),
    ("Compose key", Page::Shortcuts),
    ("Software", Page::Software),
    ("Find software", Page::Software),
    ("Night light", Page::Display),
    ("Middle click pastes", Page::Mouse),
    ("Mouse pointers", Page::Mouse),
    ("Double-click speed", Page::Mouse),
    ("Proxy", Page::Network),
    ("DNS servers", Page::Network),
    ("Windows Firewall", Page::Network),
    ("Power button", Page::Power),
    ("Saved passwords", Page::Passwords),
    ("Environment variables", Page::Variables),
    ("Pointer speed", Page::Mouse),
    ("Primary mouse button", Page::Mouse),
    ("Wi-Fi", Page::Network),
    ("IP address", Page::Network),
    ("Network adapters", Page::Network),
    ("Dark mode", Page::Personalization),
    ("Background", Page::Personalization),
    ("Themes", Page::Personalization),
    ("Slideshow", Page::Personalization),
    ("Accent color", Page::Look),
    ("Interface font", Page::Look),
    ("Icons", Page::Look),
    ("Applets", Page::Applets),
    ("Wallpaper", Page::Personalization),
    ("Transparency effects", Page::Personalization),
    ("Uninstall", Page::Installed),
    ("Startup apps", Page::Startup),
    ("Optional features", Page::Apps),
    ("Your info", Page::Accounts),
    ("Time zone", Page::Time),
    ("Language", Page::Time),
    ("Date and time", Page::Time),
    ("Region", Page::Time),
    ("Check for updates", Page::Update),
    ("Update history", Page::Update),
    ("Delfin updates", Page::Delfin),
    ("Replace Windows Task Manager", Page::Delfin),
];

pub use more::{elevated, run_do};

// ------------------------------------------------------------------ start

const MUTEX: &str = "Local\\DelfinSettings";

fn hwnd_file() -> PathBuf {
    std::env::temp_dir().join("delfin-settings.hwnd")
}

fn goto_file() -> PathBuf {
    std::env::temp_dir().join("delfin-settings.goto")
}

/// Signalled by a second start after it wrote the page it wants.
const GOTO_EVENT: &str = "Local\\DelfinSettingsGoto";
static GOTO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Wait (without polling) for a second start asking for a page.
fn spawn_goto_waiter() {
    std::thread::spawn(move || unsafe {
        use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
        let name = sys::wide(GOTO_EVENT);
        let ev = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        if ev.is_null() {
            return;
        }
        while WaitForSingleObject(ev, INFINITE) == 0 {
            GOTO.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
}

/// One window: a second start shows the open one at the asked page (false).
fn only_one(start: Page) -> bool {
    unsafe {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        let m = sys::wide(MUTEX);
        let h = windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, m.as_ptr());
        if !h.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = std::fs::write(goto_file(), start.name());
            {
                use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent};
                let name = sys::wide(GOTO_EVENT);
                let ev = OpenEventW(0x0002 /* EVENT_MODIFY_STATE */, 0, name.as_ptr());
                if !ev.is_null() {
                    SetEvent(ev);
                    windows_sys::Win32::Foundation::CloseHandle(ev);
                }
            }
            if let Some(w) = std::fs::read_to_string(hwnd_file()).ok().and_then(|s| s.trim().parse::<isize>().ok()) {
                use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindow, SetForegroundWindow, ShowWindow};
                let w = w as windows_sys::Win32::Foundation::HWND;
                if IsWindow(w) != 0 {
                    if IsIconic(w) != 0 {
                        ShowWindow(w, 9);
                    }
                    SetForegroundWindow(w);
                }
            }
            return false;
        }
    }
    let _ = std::fs::remove_file(goto_file());
    true
}

/// This process's main window.
fn own_window() -> isize {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        let out = &mut *(lp as *mut (u32, isize));
        let mut pid = 0;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == out.0 && IsWindowVisible(h) != 0 {
            out.1 = h as isize;
            return 0;
        }
        1
    }
    let mut st = (std::process::id(), 0isize);
    unsafe { EnumWindows(Some(each), &mut st as *mut _ as LPARAM) };
    st.1
}

/// Windows' own wallpapers, as thumbnails.
fn gallery() -> Vec<(PathBuf, Pixels)> {
    let mut files = Vec::new();
    let root = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())).join("Web").join("Wallpaper");
    if let Ok(rd) = std::fs::read_dir(&root) {
        for d in rd.flatten() {
            if let Ok(inner) = std::fs::read_dir(d.path()) {
                for f in inner.flatten() {
                    let p = f.path();
                    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                    if matches!(ext.as_str(), "jpg" | "jpeg" | "png") {
                        files.push(p);
                    }
                }
            }
        }
    }
    files.sort();
    files.truncate(12);
    files.into_iter().filter_map(|p| sys::load_image(&p, 200).map(|i| (p, i))).collect()
}

/// Make the corners of a square picture transparent (a round avatar).
fn round_mask(w: usize, h: usize, px: &[u8]) -> Vec<u8> {
    let mut out = px.to_vec();
    let (cx, cy, r) = (w as f32 / 2.0, h as f32 / 2.0, w.min(h) as f32 / 2.0);
    for y in 0..h {
        for x in 0..w {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let a = (r - d + 0.5).clamp(0.0, 1.0);
            let i = (y * w + x) * 4 + 3;
            out[i] = (out[i] as f32 * a) as u8;
        }
    }
    out
}

// ------------------------------------------------------------------ state

#[derive(Default)]
struct Wu {
    checking: bool,
    installing: bool,
    checked: Option<chrono::DateTime<chrono::Local>>,
    updates: Vec<sys::Update>,
    history: Vec<sys::HistoryItem>,
    error: Option<String>,
    restart: bool,
}

struct DisplayState {
    monitors: Vec<crate::display::Monitor>,
    sel: usize,
    /// Waiting for "Keep changes": (device, previous mode, since).
    pending: Option<(String, crate::display::Mode, Instant)>,
}

/// Volume, brightness and Wi-Fi: started the first time a page needs them.
struct Quick {
    wifi: quick::Wifi,
    bright: quick::Brightness,
    vol: Option<quick::Volume>,
}

pub struct Settings {
    ui: SettingsWindow,
    lists: Rc<Lists>,
    rows: Rc<VecModel<SetRow>>,
    acts: Vec<Act>,
    side: Rc<VecModel<SideRow>>,
    m_gallery: Rc<VecModel<SetPicture>>,
    side_pages: Vec<Page>,
    /// The page the rows on screen belong to.
    shown: Option<Page>,

    page: Page,
    back: Vec<Page>,
    query: String,
    hwnd: isize,

    about: Slot<sys::About>,
    about_v: Option<sys::About>,
    account: Slot<sys::Account>,
    account_v: Option<sys::Account>,
    quick: Option<Quick>,
    /// The Wi-Fi network being joined, and its password so far.
    wifi_open: Option<String>,
    wifi_password: String,
    keys: keys::Keys,
    soft: software::Software,
    display: Option<DisplayState>,
    plans: Vec<sys::Plan>,
    timeouts: [u32; 4],
    drives: Vec<sys::Drive>,
    temp: Slot<u64>,
    temp_v: Option<u64>,
    bin: (u64, u64),
    adapters: Slot<Vec<sys::Adapter>>,
    adapters_v: Option<Vec<sys::Adapter>>,
    adapters_at: Option<Instant>,
    open_adapters: HashSet<String>,
    mouse: Option<sys::Mouse>,
    wallpaper: Option<PathBuf>,
    wall_px: Slot<Pixels>,
    wall: Option<Image>,
    look: look::Look,
    gallery: Slot<Vec<(PathBuf, Pixels)>>,
    gallery_v: Option<Vec<(PathBuf, Image)>>,
    apps: Slot<Vec<(sys::InstalledApp, Option<Pixels>)>>,
    apps_v: Option<Vec<(sys::InstalledApp, Option<Image>)>>,
    file_icons: HashMap<PathBuf, Option<Image>>,
    app_query: String,
    app_sort: usize,
    startup: Vec<StartupItem>,
    more: more::More,
    ease: ease::Ease,
    terminal: terminal::Terminal,
    zones: Vec<(String, String)>,
    zone: String,
    wu: Arc<Mutex<Wu>>,
    devices: Slot<Vec<crate::devmgr::sys::Device>>,
    devices_v: Option<Vec<crate::devmgr::sys::Device>>,
    class_icons: HashMap<u128, Option<Image>>,
    bt: Slot<Option<bool>>,
    bt_v: Option<Option<bool>>,
    /// The full hardware report (About), read in the background.
    hw: Slot<sys::Hardware>,
    hw_v: Option<sys::Hardware>,
    /// Displays for the report: name, resolution.
    screens: Vec<(String, String)>,
    /// Sound: devices and apps playing.
    out_devs: Vec<crate::shell::audio::Device>,
    in_devs: Vec<crate::shell::audio::Device>,
    sessions: Vec<crate::shell::audio::Session>,
    sessions_at: Instant,
    updater: crate::update::Updater,
    rename: Option<String>,
    armed: Option<(String, Instant)>,
    toasts: Arc<Mutex<Vec<(String, bool)>>>,
    toast: Option<Instant>,
    /// Background jobs that changed something: reload this page.
    reload: Arc<Mutex<HashSet<Page>>>,
    /// Values read when a page opens (not at every refresh).
    cached: Cached,
}

#[derive(Default)]
struct Cached {
    auto_time: bool,
    time_server: String,
    fit: usize,
    transparency: bool,
    tm_replaced: bool,
    battery: Option<(u8, bool)>,
    look: Config,
    panel: PanelCfg,
    win_anim: bool,
}

fn picture(w: usize, h: usize, px: &[u8]) -> Option<Image> {
    crate::slint_shell::image_from_rgba(w, h, px)
}

impl Settings {
    /// Volume, brightness and Wi-Fi, started on first use.
    fn qp(&mut self) -> &mut Quick {
        self.quick.get_or_insert_with(|| {
            Quick { wifi: quick::Wifi::start(), bright: quick::Brightness::start(), vol: quick::Volume::open() }
        })
    }

    pub fn say(&self, msg: impl Into<String>, bad: bool) {
        self.toasts.lock().unwrap_or_else(|p| p.into_inner()).push((msg.into(), bad));
    }

    /// A second click within 5 s confirms `key`.
    fn confirm(&mut self, key: &str) -> bool {
        if self.is_armed(key) {
            self.armed = None;
            true
        } else {
            self.armed = Some((key.to_string(), Instant::now()));
            false
        }
    }

    fn is_armed(&self, key: &str) -> bool {
        self.armed.as_ref().is_some_and(|(k, t)| k == key && t.elapsed() < Duration::from_secs(5))
    }

    fn go(&mut self, page: Page) {
        if page != self.page {
            self.back.push(self.page);
            if self.back.len() > 50 {
                self.back.remove(0);
            }
            self.enter(page);
        }
        self.query.clear();
        self.ui.set_query("".into());
    }

    fn go_back(&mut self) {
        if let Some(p) = self.back.pop() {
            self.enter(p);
        }
    }

    /// Load what a page shows when it is opened.
    fn enter(&mut self, page: Page) {
        if self.page == Page::Network && page != Page::Network {
            if let Some(q) = &self.quick {
                q.wifi.set_active(false);
            }
        }
        if page != self.page {
            self.rename = None;
            self.wifi_open = None;
        }
        self.page = page;
        self.more.enter(page);
        self.read_ease(page);
        if page == Page::Terminal {
            self.terminal.draft = None;
            self.read_terminal();
        }
        match page {
            Page::Software => self.software_enter(),
            Page::Shortcuts => {
                self.cached.look = Config::load();
                self.keys = Default::default();
            }
            Page::Display => {
                self.cached.panel = PanelCfg::load();
                let monitors = crate::display::monitors();
                let sel = monitors.iter().position(|m| m.primary).unwrap_or(0);
                self.display = Some(DisplayState { monitors, sel, pending: None });
                self.qp();
            }
            Page::Sound => {
                self.qp().vol = quick::Volume::open();
                self.read_sound();
            }
            Page::Power => {
                self.cached.battery = quick::battery();
                self.plans = sys::plans();
                self.timeouts = sys::timeouts();
            }
            Page::Storage => {
                self.drives = sys::drives();
                self.bin = sys::recycle_bin();
                self.temp_v = None;
                self.temp = spawn(|| sys::dir_size(&std::env::temp_dir()));
            }
            Page::Devices => {
                self.devices = spawn(|| crate::devmgr::sys::list(false));
                self.bt = spawn(sys::bluetooth);
            }
            Page::Mouse => {
                self.cached.panel = PanelCfg::load();
                self.mouse = Some(sys::mouse());
            }
            Page::About => {
                if self.hw_v.is_none() {
                    self.hw = spawn(sys::hardware);
                }
                self.adapters = spawn(sys::adapters);
                self.screens = crate::display::monitors()
                    .iter()
                    .map(|m| {
                        let c = m.current;
                        let main = if m.primary { tr(" (main)") } else { "" };
                        (format!("{}{main}", m.name), format!("{} × {}, {} Hz", c.w, c.h, c.hz))
                    })
                    .collect();
            }
            Page::Network => {
                self.qp().wifi.set_active(true);
                self.adapters = spawn(sys::adapters);
                self.adapters_at = Some(Instant::now());
            }
            Page::Look | Page::Applets => self.look_enter(),
            Page::Personalization => {
                self.look_enter();
                self.cached.fit = sys::wallpaper_fit();
                self.cached.win_anim = sys::windows_animations();
                self.cached.transparency = sys::transparency();
                self.wallpaper = sys::wallpaper();
                self.load_wallpaper();
                if self.gallery_v.is_none() {
                    self.gallery = spawn(gallery);
                }
            }
            Page::Installed if self.apps_v.is_none() => {
                self.apps = spawn(|| {
                    sys::installed_apps()
                        .into_iter()
                        .map(|a| {
                            let px = a.icon.as_ref().and_then(|p| crate::fileicons::icon_pixels(p, 1));
                            (a, px)
                        })
                        .collect()
                });
            }
            Page::Startup => self.startup = crate::taskmgr::sys::startup_items(),
            Page::Time => {
                if self.zones.is_empty() {
                    self.zones = sys::time_zones();
                }
                self.zone = sys::current_time_zone();
                self.cached.auto_time = sys::auto_time();
                self.cached.time_server = sys::time_server();
            }
            Page::Delfin => {
                self.cached.tm_replaced = crate::taskmgr::replaced();
                self.cached.look = Config::load();
                self.cached.panel = PanelCfg::load();
            }
            Page::Update => {
                let fresh = self.wu.lock().unwrap_or_else(|p| p.into_inner()).checked.is_none();
                if fresh {
                    self.check_updates();
                }
            }
            _ => {}
        }
    }

    fn read_sound(&mut self) {
        self.out_devs = crate::shell::audio::devices(true);
        self.in_devs = crate::shell::audio::devices(false);
        self.sessions = crate::shell::audio::sessions();
        self.sessions_at = Instant::now();
    }

    fn load_wallpaper(&mut self) {
        if let Some(p) = self.wallpaper.clone() {
            self.wall_px = spawn(move || sys::load_image(&p, 480).unwrap_or((0, 0, Vec::new())));
        }
    }

    fn use_wallpaper(&mut self, p: PathBuf) {
        if crate::shell::motion::cross(None, || sys::set_wallpaper(&p)) {
            self.wallpaper = Some(p);
            self.load_wallpaper();
            std::thread::spawn(crate::wall::tell_explorer);
        }
    }

    fn check_updates(&mut self) {
        let wu = self.wu.clone();
        {
            let mut w = wu.lock().unwrap_or_else(|p| p.into_inner());
            if w.checking || w.installing {
                return;
            }
            w.checking = true;
            w.error = None;
        }
        std::thread::spawn(move || {
            let r = sys::search_updates();
            let mut w = wu.lock().unwrap_or_else(|p| p.into_inner());
            w.checking = false;
            w.checked = Some(chrono::Local::now());
            w.restart = sys::reboot_pending();
            match r {
                Ok((u, h)) => {
                    w.updates = u;
                    w.history = h;
                }
                Err(e) => w.error = Some(e),
            }
            drop(w);
            crate::pace::nudge();
        });
    }

    fn install_updates(&mut self) {
        let wu = self.wu.clone();
        wu.lock().unwrap_or_else(|p| p.into_inner()).installing = true;
        let toasts = self.toasts.clone();
        std::thread::spawn(move || {
            let r = sys::install_updates();
            let mut w = wu.lock().unwrap_or_else(|p| p.into_inner());
            w.installing = false;
            w.checked = None;
            let msg = match r {
                Ok(restart) => {
                    w.restart = restart || sys::reboot_pending();
                    w.updates.clear();
                    (tr("Updates installed.").to_string(), false)
                }
                Err(u32::MAX) => (tr("Administrator rights are needed.").to_string(), true),
                Err(c) => (trf("Some updates could not be installed (code {}).", &[&c]), true),
            };
            drop(w);
            toasts.lock().unwrap_or_else(|p| p.into_inner()).push(msg);
            crate::pace::nudge();
        });
    }

    /// Run `f` in the background; its message becomes a toast and `page` reloads.
    fn job(&self, page: Page, f: impl FnOnce() -> (String, bool) + Send + 'static) {
        let (toasts, reload) = (self.toasts.clone(), self.reload.clone());
        std::thread::spawn(move || {
            unsafe { windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2) };
            let (msg, bad) = f();
            if !msg.is_empty() {
                toasts.lock().unwrap_or_else(|p| p.into_inner()).push((msg, bad));
            }
            reload.lock().unwrap_or_else(|p| p.into_inner()).insert(page);
            crate::pace::nudge();
        });
    }

    /// Change the look in the settings file (as it is now) and tell the shell.
    fn change_look(&mut self, f: impl FnOnce(&mut Config)) {
        let mut c = Config::load();
        let before = c.clone();
        f(&mut c);
        let other = before.palette() != c.palette() || (before.corners, before.icons, &before.font, before.frost) != (c.corners, c.icons, &c.font, c.frost);
        let save = || {
            c.save();
            crate::theme::notify_shell();
            crate::glass::reload();
        };
        // The old colours fade away over the new ones, everywhere at once.
        if other { crate::shell::motion::cross(None, save) } else { save() }
        self.cached.look = c;
    }

    /// The same at once: while a colour or a slider is dragged.
    fn change_look_now(&mut self, f: impl FnOnce(&mut Config)) {
        let mut c = Config::load();
        f(&mut c);
        c.save();
        self.cached.look = c;
        crate::theme::notify_shell();
    }

    fn change_panel(&mut self, f: impl FnOnce(&mut PanelCfg)) {
        let mut p = PanelCfg::load();
        f(&mut p);
        p.save();
        self.cached.panel = p;
        crate::theme::notify_shell();
    }

    /// Pick up results from background threads.
    fn poll(&mut self) {
        // Apps that start or stop playing sound, and device changes.
        if self.page == Page::Sound && self.sessions_at.elapsed() > Duration::from_secs(2) {
            self.read_sound();
        }
        if let Some(a) = take(&self.about) {
            self.about_v = Some(a);
        }
        if let Some(a) = take(&self.account) {
            if let Some((w, h, px)) = &a.picture {
                if let Some(img) = picture(*w, *h, &round_mask(*w, *h, px)) {
                    self.ui.set_avatar(img);
                    self.ui.set_has_avatar(true);
                }
            }
            self.account_v = Some(a);
        }
        if let Some((w, h, px)) = take(&self.wall_px) {
            self.wall = picture(w, h, &px);
        }
        if let Some(list) = take(&self.gallery) {
            self.gallery_v = Some(list.into_iter().filter_map(|(p, (w, h, px))| Some((p, picture(w, h, &px)?))).collect());
        }
        self.look_poll();
        self.more.poll();
        self.poll_keys();
        self.software_poll();
        if let Some(v) = take(&self.temp) {
            self.temp_v = Some(v);
        }
        if let Some(v) = take(&self.adapters) {
            self.adapters_v = Some(v);
        }
        if let Some(v) = take(&self.devices) {
            self.devices_v = Some(v);
        }
        if let Some(v) = take(&self.hw) {
            self.hw_v = Some(v);
        }
        if let Some(v) = take(&self.bt) {
            self.bt_v = Some(v);
        }
        if let Some(list) = take(&self.apps) {
            self.apps_v = Some(list.into_iter().map(|(a, px)| (a, px.and_then(|(w, h, px)| picture(w, h, &px)))).collect());
        }
        let msgs: Vec<(String, bool)> = std::mem::take(&mut *self.toasts.lock().unwrap_or_else(|p| p.into_inner()));
        if let Some((m, bad)) = msgs.into_iter().last() {
            self.ui.set_toast(m.into());
            self.ui.set_toast_bad(bad);
            self.toast = Some(Instant::now());
        }
        if self.toast.is_some_and(|t| t.elapsed() > Duration::from_secs(6)) {
            self.toast = None;
            self.ui.set_toast("".into());
        }
        let reload: Vec<Page> = self.reload.lock().unwrap_or_else(|p| p.into_inner()).drain().collect();
        for p in reload {
            if p == Page::Installed {
                self.apps_v = None;
            }
            if p == self.page {
                self.enter(p);
            }
        }
        // Network details go stale; refresh while the page is open.
        if self.page == Page::Network && self.adapters_at.is_some_and(|t| t.elapsed() > Duration::from_secs(5)) {
            self.adapters = spawn(sys::adapters);
            self.adapters_at = Some(Instant::now());
        }
        // Back to the old screen mode if the new one wasn't confirmed in time.
        if self.display.as_ref().and_then(|d| d.pending.as_ref()).is_some_and(|p| p.2.elapsed() >= Duration::from_secs(15)) {
            self.revert_display();
            self.say(tr("The previous settings were restored."), false);
        }
        // Another start asked for a page.
        if GOTO.swap(false, std::sync::atomic::Ordering::Relaxed) {
            if let Ok(name) = std::fs::read_to_string(goto_file()) {
                let _ = std::fs::remove_file(goto_file());
                if let Some(p) = page_for(&name) {
                    self.go(p);
                }
            }
        }
        if self.hwnd == 0 {
            self.hwnd = own_window();
            if self.hwnd != 0 {
                let _ = std::fs::write(hwnd_file(), self.hwnd.to_string());
            }
        }
    }

    // ------------------------------------------------------------- showing

    fn refresh(&mut self) {
        let ui = self.ui.clone_strong();
        let (name, sub) = match (&self.about_v, &self.account_v) {
            (Some(a), Some(acc)) => (a.full_name.clone(), acc.email.clone().unwrap_or_else(|| tr("Local account").to_string())),
            (Some(a), None) => (a.full_name.clone(), String::new()),
            _ => (std::env::var("USERNAME").unwrap_or_default(), String::new()),
        };
        let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
        ui.set_initial(initial.into());
        ui.set_user(name.into());
        ui.set_account(sub.into());
        ui.set_can_back(!self.back.is_empty());
        let parent = self.page.parent();
        ui.set_parent_title(if parent != self.page { parent.title().into() } else { "".into() });
        ui.set_page_title(self.page.title().into());
        self.show_side();

        let lists = self.lists.clone();
        let mut b = Rows::new(&lists);
        match self.page {
            Page::System => self.system_page(&mut b),
            Page::Display => self.display_page(&mut b),
            Page::Sound => self.sound_page(&mut b),
            Page::Power => self.power_page(&mut b),
            Page::Storage => self.storage_page(&mut b),
            Page::About => self.about_page(&mut b),
            Page::Devices => self.devices_page(&mut b),
            Page::Mouse => self.mouse_page(&mut b),
            Page::Keyboard => self.keyboard_page(&mut b),
            Page::Shortcuts => self.shortcuts_page(&mut b),
            Page::Printers => self.printers_page(&mut b),
            Page::Passwords => self.passwords_page(&mut b),
            Page::Variables => self.variables_page(&mut b),
            Page::Network => self.network_page(&mut b),
            Page::Personalization => self.personalization_page(&mut b),
            Page::Look => self.look_page(&mut b),
            Page::Applets => self.applets_page(&mut b),
            Page::Apps => self.apps_page(&mut b),
            Page::Installed => self.installed_page(&mut b),
            Page::Software => self.software_page(&mut b),
            Page::Startup => self.startup_page(&mut b),
            Page::Accounts => self.accounts_page(&mut b),
            Page::Time => self.time_page(&mut b),
            Page::Update => self.update_page(&mut b),
            Page::Delfin => self.delfin_page(&mut b),
            Page::Access => self.access_page(&mut b),
            Page::Notices => self.notices_page(&mut b),
            Page::Defaults => self.defaults_page(&mut b),
            Page::Terminal => self.terminal_page(&mut b),
        }
        self.acts = b.acts;
        if self.shown == Some(self.page) {
            crate::ui::sync_rows(&self.rows, b.rows);
        } else {
            // Another page: new rows, from the top.
            self.shown = Some(self.page);
            self.rows.set_vec(b.rows);
            ui.invoke_to_top();
        }
    }

    fn show_side(&mut self) {
        let q = self.query.trim().to_lowercase();
        let mut rows = Vec::new();
        self.side_pages.clear();
        let mut add = |rows: &mut Vec<SideRow>, label: &str, trail: String, pg: Page, on: bool| {
            rows.push(SideRow { label: label.into(), trail: trail.into(), icon: pg.icon().into(), tint: pg.tint(), on });
            self.side_pages.push(pg);
        };
        if q.is_empty() {
            for pg in TOP {
                add(&mut rows, pg.title(), String::new(), pg, self.page.parent() == pg);
            }
        } else {
            let mut hits: Vec<(&str, Page)> = ALL.iter().filter(|pg| pg.title().to_lowercase().contains(&q)).map(|pg| (pg.title(), *pg)).collect();
            for (label, pg) in SEARCH {
                let t = tr(label);
                if (t.to_lowercase().contains(&q) || label.to_lowercase().contains(&q)) && !hits.iter().any(|h| h.0 == t) {
                    hits.push((t, *pg));
                }
            }
            for (label, pg) in hits {
                let trail = if pg.parent() != pg { format!("{} › {}", pg.parent().title(), pg.title()) } else { pg.title().to_string() };
                add(&mut rows, label, trail, pg, false);
            }
        }
        self.ui.set_no_results(if rows.is_empty() { tr("No results").into() } else { "".into() });
        crate::ui::sync_rows(&self.side, rows);
    }

    // ---------------------------------------------------------- System

    /// "Windows Update" in one line.
    fn update_state(&self) -> &'static str {
        let w = self.wu.lock().unwrap_or_else(|p| p.into_inner());
        if w.restart {
            tr("Restart required")
        } else if w.checking {
            tr("Checking for updates…")
        } else if !w.updates.is_empty() {
            tr("Updates available")
        } else {
            tr("Look for updates")
        }
    }

    /// This PC: its wallpaper, name and model.
    fn pc_heading(&self, b: &mut Rows) {
        let a = self.about_v.clone().unwrap_or_default();
        let model = format!("{} {}", a.maker, a.model);
        let r = SetRow {
            kind: 3,
            icon: ico::MONITOR.into(),
            tint: Page::System.tint(),
            image: self.wall.clone().unwrap_or_default(),
            has_image: self.wall.is_some(),
            title: a.computer.as_str().into(),
            sub: model.trim().into(),
            button: if self.rename.is_none() && self.about_v.is_some() { tr("Rename this PC").into() } else { "".into() },
            enabled: true,
            ..Default::default()
        };
        b.push(r, move |s, _| {
            s.go(Page::About);
            s.rename = Some(a.computer.clone());
        });
    }

    fn system_page(&mut self, b: &mut Rows) {
        self.pc_heading(b);
        b.link(ico::UPDATE, "Windows Update", self.update_state(), |s| s.go(Page::Update));
        let items = [
            (Page::Display, tr("Monitors, brightness, resolution, orientation")),
            (Page::Sound, tr("Volume levels, output, input, sound devices")),
            (Page::Notices, tr("Do not disturb, where and how long they come up, of which programs")),
            (Page::Power, tr("Sleep, battery usage, power plan")),
            (Page::Storage, tr("Storage space, drives, cleanup")),
            (Page::About, tr("Device specifications, rename PC, Windows specifications")),
        ];
        for (pg, sub) in items {
            b.link(pg.icon(), pg.title(), sub, move |s| s.go(pg));
        }
        b.outside(ico::CHIP, tr("Device Manager"), tr("Hardware and drivers"), |_| spawn_self(&["--devmgr"]));
        b.outside(ico::SLIDERS, tr("Task Manager"), tr("Processes, performance, startup apps, services"), |_| spawn_self(&["--taskmgr"]));
    }

    // ---------------------------------------------------------- Display

    fn revert_display(&mut self) {
        if let Some(d) = &mut self.display {
            if let Some((dev, old, _)) = d.pending.take() {
                crate::display::apply(&dev, old);
            }
            d.monitors = crate::display::monitors();
        }
    }

    /// Change the mode of the chosen monitor; it has to be confirmed then.
    fn change_mode(&mut self, f: impl FnOnce(&crate::display::Monitor, &mut crate::display::Mode)) {
        let Some(d) = &mut self.display else { return };
        let Some(m) = d.monitors.get(d.sel).filter(|_| d.pending.is_none()).cloned() else { return };
        let cur = m.current;
        let (w, h) = if cur.orient % 2 == 1 { (cur.h, cur.w) } else { (cur.w, cur.h) };
        let mut want = crate::display::Mode { w, h, ..cur };
        f(&m, &mut want);
        let r = crate::display::apply(&m.device, want);
        if r == 0 {
            d.pending = Some((m.device.clone(), cur, Instant::now()));
        }
        d.monitors = crate::display::monitors();
        if r != 0 {
            self.say(trf("Windows refused this mode (code {}).", &[&r]), true);
        }
    }

    fn display_page(&mut self, b: &mut Rows) {
        let bright = *self.qp().bright.value.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(v) = bright {
            b.slider(ico::CONTRAST, tr("Brightness"), tr("Adjust the brightness of your screen"), v as i32, (0, 100), "", |s, v, _| s.qp().bright.set(v as u32));
        }
        self.night_rows(b);
        let Some(st) = &self.display else { return };
        let Some(mon) = st.monitors.get(st.sel) else {
            b.text(tr("No display found."), false);
            return;
        };
        if let Some((_, _, since)) = &st.pending {
            let left = 15u64.saturating_sub(since.elapsed().as_secs());
            let r = SetRow {
                kind: 1,
                control: 6,
                icon: ico::MONITOR.into(),
                title: tr("Keep these display settings?").into(),
                sub: trf("Reverting to the previous display settings in {} seconds.", &[&left]).into(),
                button: tr("Keep changes").into(),
                primary: true,
                button2: tr("Revert").into(),
                enabled: true,
                ..Default::default()
            };
            b.push(r, |s, e| match e {
                Ev::Button => {
                    if let Some(d) = &mut s.display {
                        d.pending = None;
                    }
                }
                Ev::Button2 => s.revert_display(),
                _ => {}
            });
        }
        if st.monitors.len() > 1 {
            b.section(tr("Displays"));
            let names = st.monitors.iter().enumerate().map(|(i, m)| format!("{}. {}{}", i + 1, m.name, if m.primary { tr(" (main)") } else { "" })).collect();
            b.choice(ico::MONITOR, tr("Display"), tr("Choose the display to change"), names, st.sel, true, |s, i| {
                if let Some(d) = &mut s.display {
                    d.sel = i;
                }
            });
        }
        b.section(tr("Scale & layout"));
        let scale = (self.ui.window().scale_factor() * 100.0).round() as u32;
        b.push(
            SetRow {
                kind: 1,
                control: 8,
                icon: ico::SLIDERS.into(),
                title: tr("Scale").into(),
                sub: tr("The size of text, apps and other items").into(),
                value_text: format!("{scale}%").into(),
                ..Default::default()
            },
            |_, _| {},
        );
        let free = st.pending.is_none();
        let cur = mon.current;
        let (w, h) = if cur.orient % 2 == 1 { (cur.h, cur.w) } else { (cur.w, cur.h) };
        let mut sizes: Vec<(u32, u32)> = mon.modes.iter().map(|m| (m.w, m.h)).collect();
        sizes.dedup();
        let names = sizes.iter().enumerate().map(|(i, (w, h))| if i == 0 { format!("{w} × {h} ({})", tr("Recommended")) } else { format!("{w} × {h}") }).collect();
        let now = sizes.iter().position(|&x| x == (w, h)).unwrap_or(0);
        b.choice(ico::MONITOR, tr("Display resolution"), tr("Adjust the resolution to fit your connected display"), names, now, free, move |s, i| {
            let (w, h) = sizes[i];
            s.change_mode(|m, want| {
                (want.w, want.h) = (w, h);
                // The same rate if this size has it, else its highest.
                let rates: Vec<u32> = m.modes.iter().filter(|m| m.w == w && m.h == h).map(|m| m.hz).collect();
                if !rates.contains(&want.hz) {
                    want.hz = rates.iter().copied().max().unwrap_or(60);
                }
            });
        });
        let names = (0..4).map(|o| crate::display::orient_label(o).to_string()).collect();
        b.choice(ico::RESTART, tr("Display orientation"), "", names, cur.orient as usize, free, |s, i| s.change_mode(|_, want| want.orient = i as u32));
        let mut rates: Vec<u32> = mon.modes.iter().filter(|m| m.w == w && m.h == h).map(|m| m.hz).collect();
        rates.sort_unstable_by(|a, b| b.cmp(a));
        rates.dedup();
        let names = rates.iter().map(|r| format!("{r} Hz")).collect();
        let now = rates.iter().position(|&r| r == cur.hz).unwrap_or(0);
        b.choice(ico::MONITOR, tr("Refresh rate"), tr("A higher rate gives smoother motion"), names, now, free, move |s, i| {
            let hz = rates[i];
            s.change_mode(|_, want| want.hz = hz);
        });

        b.section(tr("Related settings"));
        b.link(ico::IMAGE, tr("Background"), tr("Wallpaper and how it fits the screen"), |s| s.go(Page::Personalization));
        b.outside(ico::MONITOR, tr("Advanced display"), tr("Display adapter, colour depth and driver"), |_| sys::start("rundll32.exe display.dll,ShowAdapterSettings"));
    }

    // ---------------------------------------------------------- Sound

    fn file_icon(&mut self, p: &std::path::Path) -> Option<Image> {
        self.file_icons.entry(p.to_path_buf()).or_insert_with(|| crate::fileicons::icon_pixels(p, 1).and_then(|(w, h, px)| picture(w, h, &px))).clone()
    }

    fn sound_page(&mut self, b: &mut Rows) {
        b.section(tr("Output"));
        match self.qp().vol.as_ref().map(|v| (v.level(), v.muted())) {
            Some((level, muted)) => {
                b.volume(None, ico::SPEAKER, tr("Volume"), tr("Default output device"), (level * 100.0).round() as i32, muted, |s, v| {
                    let Some(vol) = &s.qp().vol else { return };
                    match v {
                        Some(v) => {
                            vol.set_level(v as f32 / 100.0);
                            if vol.muted() {
                                vol.set_muted(false);
                            }
                        }
                        None => vol.set_muted(!vol.muted()),
                    }
                });
            }
            None => b.plain(ico::SPEAKER, tr("No output device found"), ""),
        }
        if let Some(now) = self.qp().vol.as_ref().and_then(|v| v.balance()) {
            b.slider(ico::SLIDERS, tr("Balance"), tr("Left  ·  middle: 0  ·  right"), (now * 100.0).round() as i32, (-100, 100), "", |s, v, _| {
                if let Some(vol) = &s.qp().vol {
                    // (The middle is easy to hit.)
                    vol.set_balance(if v.abs() < 6 { 0.0 } else { v as f32 / 100.0 });
                }
            });
        }
        // Output and input devices: pick the default one here.
        for (output, title, icon) in [(true, tr("Choose where to play sound"), ico::SPEAKER), (false, tr("Choose a device for speaking or recording"), ico::MIC)] {
            if !output {
                b.section(tr("Input"));
            }
            let devs = if output { self.out_devs.clone() } else { self.in_devs.clone() };
            if devs.is_empty() {
                if !output {
                    b.plain(icon, tr("No input device found"), "");
                }
                continue;
            }
            let now = devs.iter().position(|d| d.default).unwrap_or(0);
            let names = devs.iter().map(|d| d.name.clone()).collect();
            b.choice(icon, title, "", names, now, true, move |s, i| {
                if devs.get(i).is_some_and(|d| !crate::shell::audio::set_default(&d.id)) {
                    s.say(tr("The device could not be set as default."), true);
                }
                s.qp().vol = quick::Volume::open();
                s.read_sound();
            });
        }

        // Each app's volume.
        b.section(tr("Volume mixer"));
        let sessions = self.sessions.clone();
        // None read (there's always at least System sounds): Windows' own mixer.
        if sessions.is_empty() {
            b.outside(ico::SLIDERS, tr("Volume mixer"), tr("App volume"), |_| sys::start("sndvol.exe"));
        }
        for x in sessions {
            let icon = x.exe.as_ref().and_then(|p| self.file_icon(p));
            b.volume(icon, ico::SPEAKER, &x.name, "", (x.volume * 100.0).round() as i32, x.muted, move |s, v| {
                crate::shell::audio::set_session(x.pid, x.system, v.map(|v| v as f32 / 100.0), v.is_none().then_some(!x.muted));
                s.sessions = crate::shell::audio::sessions();
                s.sessions_at = Instant::now();
            });
        }
        b.section(tr("Advanced"));
        b.outside(ico::SPEAKER, tr("More sound settings"), tr("Sounds, communications, device properties"), |_| sys::start("rundll32.exe shell32.dll,Control_RunDLL mmsys.cpl,,2"));
    }

    // ---------------------------------------------------------- Power

    fn power_page(&mut self, b: &mut Rows) {
        let battery = self.cached.battery;
        if let Some((pct, charging)) = battery {
            let r = SetRow {
                kind: 3,
                icon: ico::BATTERY.into(),
                tint: Page::Power.tint(),
                title: format!("{pct}%").into(),
                sub: if charging { tr("Charging") } else { tr("On battery") }.into(),
                ..Default::default()
            };
            b.push(r, |_, _| {});
        }
        b.section(tr("Power"));
        if !self.plans.is_empty() {
            let now = self.plans.iter().position(|p| p.active).unwrap_or(0);
            let names = self.plans.iter().map(|p| p.name.clone()).collect();
            b.choice(ico::POWER, tr("Power plan"), tr("Balance performance and energy use"), names, now, true, |s, i| {
                if s.plans.get(i).is_some_and(|p| !sys::set_plan(&p.guid)) {
                    s.say(tr("The power plan could not be changed."), true);
                }
                s.plans = sys::plans();
                s.timeouts = sys::timeouts();
            });
        }
        b.section(tr("Screen and sleep"));
        let rows: &[(usize, &str)] = if battery.is_some() {
            &[
                (1, "On battery power, turn off my screen after"),
                (0, "When plugged in, turn off my screen after"),
                (3, "On battery power, put my device to sleep after"),
                (2, "When plugged in, put my device to sleep after"),
            ]
        } else {
            &[(0, "Turn off my screen after"), (2, "Put my device to sleep after")]
        };
        for &(which, label) in rows {
            let m = self.timeouts[which] / 60;
            // Something set outside Delfin: show the nearest choice.
            let now = MINUTES.iter().position(|&x| x == m).unwrap_or_else(|| {
                (0..MINUTES.len()).filter(|&i| MINUTES[i] != 0).min_by_key(|&i| (MINUTES[i] as i64 - m as i64).abs()).unwrap_or(0)
            });
            let names = MINUTES.iter().map(|&m| minutes_label(m)).collect();
            b.choice(if which < 2 { ico::MONITOR } else { ico::POWER }, tr(label), "", names, now, true, move |s, i| {
                if !sys::set_timeout(which, MINUTES[i] * 60) {
                    s.say(tr("The setting could not be changed."), true);
                }
                s.timeouts = sys::timeouts();
            });
        }
        self.button_rows(b, battery.is_some());
    }

    // ---------------------------------------------------------- Storage

    fn storage_page(&mut self, b: &mut Rows) {
        for (title, fixed) in [(tr("Drives"), true), (tr("Other drives"), false)] {
            let list: Vec<&sys::Drive> = self.drives.iter().filter(|d| (d.kind == 3) == fixed).collect();
            if list.is_empty() {
                continue;
            }
            b.section(title);
            for d in list {
                let label = match (d.label.as_str(), d.kind) {
                    ("", 3) => tr("Local Disk"),
                    ("", 2) => tr("Removable drive"),
                    ("", 4) => tr("Network drive"),
                    ("", _) => tr("Drive"),
                    (l, _) => l,
                };
                let used = d.total.saturating_sub(d.free);
                let percent = (used as f64 / d.total.max(1) as f64 * 100.0).round() as i32;
                let r = SetRow {
                    kind: 1,
                    control: 7,
                    icon: ico::DRIVE.into(),
                    title: format!("{label} ({})", d.root.trim_end_matches('\\')).into(),
                    sub: trf("{} used of {}  ·  {} free  ·  {}", &[&fmt_bytes(used as f64), &fmt_bytes(d.total as f64), &fmt_bytes(d.free as f64), &d.fs]).into(),
                    value: percent,
                    value_text: format!("{percent}%").into(),
                    enabled: true,
                    ..Default::default()
                };
                let root = d.root.clone();
                b.push(r, move |_, _| spawn_self(&[root.as_str()]));
            }
        }

        b.section(tr("Cleanup"));
        let sub = match self.temp_v {
            Some(t) => trf("{} in your temporary folder", &[&fmt_bytes(t as f64)]),
            None => tr("Measuring…").to_string(),
        };
        let label = if self.is_armed("temp") { tr("Click again to delete") } else { tr("Clean up") };
        b.button(ico::FOLDER, tr("Temporary files"), &sub, label, self.temp_v.is_some_and(|t| t > 0), false, |s| {
            if s.confirm("temp") {
                s.temp_v = None;
                s.job(Page::Storage, || (trf("Freed {}.", &[&fmt_bytes(sys::clean_temp() as f64)]), false));
            }
        });
        let (size, items) = self.bin;
        let label = if self.is_armed("bin") { tr("Click again to empty") } else { tr("Empty") };
        b.button(ico::TRASH, tr("Recycle Bin"), &trf("{} · {} items", &[&fmt_bytes(size as f64), &items]), label, items > 0, false, |s| {
            if s.confirm("bin") {
                if sys::empty_recycle_bin() {
                    s.say(tr("The Recycle Bin is empty."), false);
                }
                s.bin = sys::recycle_bin();
            }
        });
        b.section(tr("Finding files"));
        self.search_row(b);
        b.section(tr("More about drives"));
        b.outside(ico::DRIVE, tr("Disk Cleanup"), tr("System files, update leftovers, thumbnails"), |_| sys::start("cleanmgr.exe"));
        b.outside(ico::DRIVE, tr("Disks & volumes"), tr("Partitions and drive letters"), |_| sys::start("diskmgmt.msc"));
        self.optimize_row(b);
    }

    // ---------------------------------------------------------- About

    fn save_name(&mut self) {
        let Some(n) = self.rename.clone() else { return };
        if !sys::valid_computer_name(&n) || self.about_v.as_ref().is_some_and(|a| a.computer == n) {
            return;
        }
        self.rename = None;
        self.job(Page::About, move || {
            if sys::rename_computer(&n) {
                (trf("The PC will be called {} after a restart.", &[&n]), false)
            } else {
                (tr("The PC could not be renamed.").to_string(), true)
            }
        });
    }

    fn about_page(&mut self, b: &mut Rows) {
        let Some(a) = self.about_v.clone() else {
            b.text(tr("Loading…"), false);
            return;
        };
        self.pc_heading(b);
        if let Some(name) = &self.rename {
            b.section(tr("Rename your PC"));
            b.text(tr("Letters, numbers and hyphens, up to 15 characters. The new name is used after a restart."), false);
            let r = SetRow {
                kind: 6,
                title: tr("Device name").into(),
                value_text: name.as_str().into(),
                button: tr("Save").into(),
                primary: true,
                enabled: sys::valid_computer_name(name) && *name != a.computer,
                button2: tr("Cancel").into(),
                ..Default::default()
            };
            b.push(r, |s, e| match e {
                Ev::Text(t) => s.rename = Some(t),
                Ev::Button | Ev::Enter(_) => s.save_name(),
                Ev::Button2 => s.rename = None,
                _ => {}
            });
        }

        let own = |v: Vec<(&str, String)>| -> Vec<(String, String)> { v.into_iter().map(|(k, v)| (k.to_string(), v)).collect() };
        let device = own(vec![
            (tr("Device name"), a.computer.clone()),
            (tr("Processor"), a.cpu.clone()),
            (tr("Installed RAM"), fmt_bytes(a.ram as f64)),
            (tr("System type"), trf("{} operating system", &[&a.arch])),
            (tr("Manufacturer"), a.maker.clone()),
            (tr("Model"), a.model.clone()),
        ]);
        let windows = own(vec![
            (tr("Edition"), a.edition.clone()),
            (tr("Version"), a.version.clone()),
            (tr("Installed on"), a.installed.clone()),
            (tr("OS build"), a.build.clone()),
        ]);
        let head = as_text(&device) + &as_text(&windows);
        b.section(tr("Device specifications"));
        b.lines(device, true);
        b.section(tr("Windows specifications"));
        b.lines(windows, true);

        // The full specification: everything a technician would ask for.
        match self.hw_v.clone() {
            None => {
                b.section(tr("Full specification"));
                b.text(tr("Reading the hardware…"), false);
            }
            Some(hw) => {
                let sections = self.hardware(&hw);
                let mut all = head;
                for (title, lines) in sections.iter().filter(|s| !s.1.is_empty()) {
                    all += &format!("\r\n{title}\r\n{}", as_text(lines));
                }
                b.section(tr("Full specification"));
                b.button(ico::LIST, tr("Full specification"), tr("For support requests and forums"), tr("Copy everything"), true, false, move |s| {
                    crate::shellops::set_text(&all);
                    s.say(tr("The full specification is copied."), false);
                });
                for (title, lines) in sections {
                    if lines.iter().any(|l| !l.1.is_empty()) {
                        b.section(title);
                        b.lines(lines, false);
                    }
                }
            }
        }

        b.section(tr("Related"));
        b.outside(ico::CHIP, tr("Device Manager"), tr("Hardware and drivers"), |_| spawn_self(&["--devmgr"]));
        b.outside(ico::SLIDERS, tr("Advanced system settings"), tr("Performance, user profiles, environment variables"), |_| sys::start("SystemPropertiesAdvanced.exe"));
        b.outside(ico::SHIELD, tr("System protection"), tr("Restore points"), |_| sys::start("SystemPropertiesProtection.exe"));
        b.outside(ico::MONITOR, tr("Remote Desktop"), tr("Connect to this PC from another device"), |_| sys::start("SystemPropertiesRemote.exe"));
        b.outside(ico::GLOBE, tr("Domain or workgroup"), "", |_| sys::start("SystemPropertiesComputerName.exe"));
    }

    /// The hardware report: sections of labels and values.
    fn hardware(&self, hw: &sys::Hardware) -> Vec<(&'static str, Vec<(String, String)>)> {
        let gb = |b: u64| fmt_bytes(b as f64);
        let yes_no = |v: bool| if v { tr("On").to_string() } else { tr("Off").to_string() };
        let joined = |v: Vec<String>| v.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ·  ");
        let dated = |v: &str, date: &str| if date.is_empty() { v.to_string() } else { format!("{v}  ({date})") };
        let line = |k: &str, v: String| (k.to_string(), v);

        let c = &hw.cpu;
        let mut cpu = vec![line(tr("Name"), c.name.clone())];
        if c.cores > 0 {
            cpu.push(line(tr("Cores / threads"), format!("{} / {}", c.cores, c.threads)));
        }
        if c.mhz > 0 {
            let mut ghz = format!("{:.2} GHz", c.mhz as f64 / 1000.0);
            if crate::i18n::lang() == crate::i18n::Lang::Pl {
                ghz = ghz.replace('.', ",");
            }
            cpu.push(line(tr("Base speed"), ghz));
        }
        let cache = [("L2", c.l2_kb), ("L3", c.l3_kb)].iter().filter(|x| x.1 > 0).map(|(n, kb)| format!("{n} {}", gb(*kb as u64 * 1024))).collect();
        cpu.push(line(tr("Cache"), joined(cache)));
        cpu.push(line(tr("Socket"), c.socket.clone()));
        if let Some(v) = c.virtualization {
            cpu.push(line(tr("Virtualization"), yes_no(v)));
        }

        let mut mem = vec![line(tr("Installed"), trf("{} ({} usable)", &[&gb(hw.installed_ram.max(hw.usable_ram)), &gb(hw.usable_ram)]))];
        if let Some(m) = hw.modules.first() {
            let speed = if m.speed > 0 { format!("{} MT/s", m.speed) } else { String::new() };
            mem.push(line(tr("Type and speed"), format!("{} {speed}", m.kind).trim().to_string()));
        }
        if hw.slots > 0 {
            mem.push(line(tr("Slots"), trf("{} of {} used", &[&hw.modules.len(), &hw.slots])));
        }
        mem.extend(hw.modules.iter().map(|m| line(&m.slot, joined(vec![gb(m.size), m.maker.clone(), m.part.clone()]))));

        let mut gpu = Vec::new();
        for g in &hw.gpus {
            gpu.push(line(tr("Name"), g.name.clone()));
            if g.memory > 0 {
                gpu.push(line(tr("Graphics memory"), gb(g.memory)));
            }
            if !g.driver.is_empty() {
                gpu.push(line(tr("Driver"), dated(&g.driver, &g.driver_date)));
            }
        }

        let disks = hw
            .disks
            .iter()
            .map(|d| {
                let known = |s: &str| if s == "Unspecified" { String::new() } else { s.to_string() };
                let health = match d.health.as_str() {
                    "Healthy" => tr("Healthy"),
                    "Warning" => tr("Warning"),
                    "Unhealthy" => tr("Failing"),
                    h => h,
                };
                line(&d.name, joined(vec![gb(d.size), known(&d.media), known(&d.bus), health.to_string()]))
            })
            .collect();

        let mut firmware = vec![line(tr("Motherboard"), hw.board.clone())];
        if !hw.bios.is_empty() {
            firmware.push(line("BIOS", dated(&hw.bios, &hw.bios_date)));
        }
        firmware.push(line(tr("Firmware"), hw.firmware.clone()));
        if let Some(sb) = hw.secure_boot {
            firmware.push(line("Secure Boot", yes_no(sb)));
        }

        let net = self.adapters_v.iter().flatten().filter(|a| a.up).map(|a| line(&a.name, joined(vec![a.description.clone(), a.ipv4.join(", "), a.mac.clone()]))).collect();

        let up = hw.uptime_secs;
        let (d, h, m) = (up / 86400, up % 86400 / 3600, up % 3600 / 60);
        let mut system = vec![line(tr("Up time"), if d > 0 { trf("{} d {} h {} min", &[&d, &h, &m]) } else { trf("{} h {} min", &[&h, &m]) })];
        match hw.domain.strip_prefix("WORKGROUP:") {
            Some(wg) => system.push(line(tr("Workgroup"), wg.to_string())),
            None => system.push(line(tr("Domain"), hw.domain.clone())),
        }
        vec![
            (tr("Processor"), cpu),
            (tr("Memory"), mem),
            (tr("Graphics"), gpu),
            (tr("Disks"), disks),
            (tr("Displays"), self.screens.clone()),
            (tr("Motherboard and firmware"), firmware),
            (tr("Network"), net),
            (tr("System"), system),
        ]
    }

    // ---------------------------------------------------------- Bluetooth & devices

    fn devices_page(&mut self, b: &mut Rows) {
        match self.bt_v {
            Some(Some(on)) => b.switch(ico::BLUETOOTH, "Bluetooth", if on { tr("Discoverable as this PC") } else { tr("Turned off") }, on, |s, on| {
                s.bt_v = Some(Some(on));
                s.job(Page::Devices, move || if sys::set_bluetooth(on) { (String::new(), false) } else { (tr("Bluetooth could not be switched.").to_string(), true) });
            }),
            Some(None) => b.plain(ico::BLUETOOTH, "Bluetooth", tr("This PC has no Bluetooth")),
            None => b.plain(ico::BLUETOOTH, "Bluetooth", tr("Loading…")),
        }
        b.outside(ico::PLUS, tr("Add device"), tr("Bluetooth, wireless displays, other devices"), |_| sys::start("DevicePairingWizard.exe"));

        // Devices people care about, by type.
        let types: [(&str, &str); 9] = [
            ("Bluetooth", ico::BLUETOOTH),
            ("Mouse", ico::MOUSE),
            ("Keyboard", ico::KEYBOARD),
            ("AudioEndpoint", ico::SPEAKER),
            ("Monitor", ico::MONITOR),
            ("Camera", ico::CAMERA),
            ("Image", ico::CAMERA),
            ("PrintQueue", ico::PRINTER),
            ("WPD", ico::DRIVE),
        ];
        let devs = self.devices_v.clone();
        if devs.is_none() {
            b.text(tr("Loading…"), false);
        }
        let devs = devs.unwrap_or_default();
        for (class, icon) in types {
            let list: Vec<&crate::devmgr::sys::Device> = devs
                .iter()
                .filter(|d| d.class.eq_ignore_ascii_case(class))
                // Paired Bluetooth devices, not the radio's own helpers.
                .filter(|d| class != "Bluetooth" || d.instance_id.to_uppercase().contains("\\DEV_"))
                .collect();
            let Some(first) = list.first() else { continue };
            b.section(&first.class_display);
            for d in list {
                let status = if d.disabled() {
                    tr("Disabled").to_string()
                } else if d.has_problem() {
                    crate::devmgr::sys::problem_text(d.problem).to_string()
                } else if class == "Bluetooth" || class == "AudioEndpoint" {
                    tr("Connected").to_string()
                } else {
                    d.manufacturer.clone()
                };
                let image = self
                    .class_icons
                    .entry(d.class_guid)
                    .or_insert_with(|| crate::devmgr::sys::class_icon(d.class_guid).and_then(|(w, h, px)| picture(w, h, &px)))
                    .clone();
                b.pictured(image, icon, &d.name, &status);
            }
        }

        b.section(tr("Related settings"));
        b.link(ico::MOUSE, tr("Mouse"), tr("Buttons, pointer speed, scrolling"), |s| s.go(Page::Mouse));
        b.link(ico::KEYBOARD, tr("Keyboard"), tr("Layouts, keys held down"), |s| s.go(Page::Keyboard));
        b.link(ico::KEYBOARD, tr("Keyboard shortcuts"), tr("Other keys, your own commands, the Windows key, Caps Lock"), |s| s.go(Page::Shortcuts));
        b.link(ico::PRINTER, tr("Printers"), tr("Default printer, waiting documents"), |s| s.go(Page::Printers));
        b.outside(ico::CHIP, tr("Device Manager"), tr("Hardware and drivers"), |_| spawn_self(&["--devmgr"]));
    }

    // ---------------------------------------------------------- Mouse

    fn change_mouse(&mut self, f: impl FnOnce(&mut sys::Mouse)) {
        if let Some(m) = &mut self.mouse {
            f(m);
            sys::set_mouse(*m);
        }
    }

    fn mouse_page(&mut self, b: &mut Rows) {
        let Some(m) = self.mouse else { return };
        b.choice(ico::MOUSE, tr("Primary mouse button"), "", vec![tr("Left").into(), tr("Right").into()], m.swap as usize, true, |s, i| s.change_mouse(|m| m.swap = i == 1));
        b.slider(ico::MOUSE, tr("Mouse pointer speed"), "", m.speed as i32, (1, 20), "", |s, v, _| s.change_mouse(|m| m.speed = v as u32));
        b.switch(ico::MOUSE, tr("Enhance pointer precision"), tr("The pointer moves farther when you move the mouse faster"), m.precision, |s, on| s.change_mouse(|m| m.precision = on));
        b.section(tr("Scrolling"));
        b.slider(ico::SLIDERS, tr("Lines to scroll at a time"), "", m.wheel_lines as i32, (1, 100), "", |s, v, _| s.change_mouse(|m| m.wheel_lines = v as u32));
        b.switch(
            ico::MOUSE,
            tr("Middle click pastes"),
            tr("As on Linux: what you selected with the mouse goes where you click, without the clipboard. Browsers use more memory while it is on"),
            self.cached.panel.middle_paste,
            |s, on| s.change_panel(|p| p.middle_paste = on),
        );
        self.pointer_rows(b);
    }

    fn night_rows(&self, b: &mut Rows) {
        let p = &self.cached.panel;
        let modes = [tr("Off"), tr("On"), tr("In the evening and at night")].map(String::from).to_vec();
        b.choice(ico::CONTRAST, tr("Night light"), tr("Warmer colours are easier on the eyes (not for screens in HDR mode)"), modes, p.night as usize, true, |s, i| s.change_panel(|p| p.night = i as u8));
        if p.night == 0 {
            return;
        }
        b.slider(ico::SLIDERS, tr("Warmth"), "", p.night_warm as i32, (10, 100), "%", |s, v, done| {
            if done {
                s.change_panel(|p| p.night_warm = v as u8);
            }
        });
        if p.night == 2 {
            let hours: Vec<String> = (0..24).map(|h| format!("{h}:00")).collect();
            b.choice(ico::CLOCK, tr("From"), "", hours.clone(), p.night_hours[0] as usize, true, |s, i| s.change_panel(|p| p.night_hours[0] = i as u8));
            b.choice(ico::CLOCK, tr("Until"), "", hours, p.night_hours[1] as usize, true, |s, i| s.change_panel(|p| p.night_hours[1] = i as u8));
        }
    }

    // ---------------------------------------------------------- Network

    fn network_page(&mut self, b: &mut Rows) {
        let (present, radio_on, nets, wifi_status) = {
            let q = self.qp();
            let w = q.wifi.state.lock().unwrap_or_else(|p| p.into_inner());
            (w.present, w.radio_on, w.networks.clone(), w.status.clone())
        };
        let adapters = self.adapters_v.clone().unwrap_or_default();
        let up = adapters.iter().find(|a| a.up && !a.gateway.is_empty()).or_else(|| adapters.iter().find(|a| a.up));
        let (icon, title, sub) = match up {
            Some(a) => {
                let ssid = nets.iter().find(|n| a.wifi && n.connected).map(|n| n.ssid.clone());
                (
                    if a.wifi { ico::WIFI } else { ico::ETHERNET },
                    ssid.unwrap_or_else(|| a.name.clone()),
                    if a.gateway.is_empty() { tr("Connected, no internet") } else { tr("Connected") },
                )
            }
            None => (ico::GLOBE, tr("Not connected").to_string(), if self.adapters_v.is_none() { tr("Loading…") } else { tr("No network connection") }),
        };
        b.push(SetRow { kind: 3, icon: icon.into(), tint: Page::Network.tint(), title: title.into(), sub: sub.into(), ..Default::default() }, |_, _| {});

        if present {
            b.section("Wi-Fi");
            b.switch(ico::WIFI, "Wi-Fi", &wifi_status, radio_on, |s, on| s.qp().wifi.set_radio(on));
            if radio_on && nets.is_empty() {
                b.text(tr("Looking for networks…"), false);
            }
            for net in nets.into_iter().filter(|_| radio_on) {
                self.wifi_row(b, net);
            }
        }

        b.section(tr("Network adapters"));
        for a in &adapters {
            let speed = (a.speed > 0 && a.speed != u64::MAX).then(|| crate::taskmgr::sys::fmt_bits(a.speed as f64));
            let state = if a.up {
                let ip = a.ipv4.first().cloned().unwrap_or_else(|| tr("Connected").to_string());
                format!("{ip}{}", speed.as_ref().map(|s| format!("  ·  {s}")).unwrap_or_default())
            } else {
                tr("Disconnected").to_string()
            };
            let name = a.name.clone();
            b.link(if a.wifi { ico::WIFI } else { ico::ETHERNET }, &a.name, &format!("{}  ·  {state}", a.description), move |s| {
                if !s.open_adapters.remove(&name) {
                    s.open_adapters.insert(name.clone());
                }
            });
            if self.open_adapters.contains(&a.name) {
                let line = |k: &str, v: String| (k.to_string(), v);
                let lines = vec![
                    line(tr("Description"), a.description.clone()),
                    line(tr("Physical address (MAC)"), a.mac.clone()),
                    line(tr("IPv4 address"), a.ipv4.join(", ")),
                    line(tr("IPv6 address"), a.ipv6.join("\n")),
                    line(tr("Default gateway"), a.gateway.join(", ")),
                    line(tr("DNS servers"), a.dns.join(", ")),
                    line(tr("Link speed"), speed.unwrap_or_default()),
                ];
                b.lines(lines, true);
                self.ip_rows(b, a);
            }
        }
        self.proxy_rows(b);
        self.firewall_rows(b);
    }

    fn wifi_row(&mut self, b: &mut Rows, net: quick::Net) {
        let state = match (net.connected, net.secured) {
            (true, true) => tr("Connected, secured"),
            (true, false) => tr("Connected, open"),
            (false, true) => tr("Secured"),
            (false, false) => tr("Open"),
        };
        let sub = format!("{state}  ·  {}%", net.signal);
        let open = self.wifi_open.as_deref() == Some(net.ssid.as_str());
        // A new network with a password: ask for it. Others join at once.
        let ask = net.secured && net.profile.is_empty();
        let label = if net.connected { tr("Disconnect") } else { tr("Connect") };
        let n = net.clone();
        b.button(if net.secured { ico::LOCK } else { ico::WIFI }, &net.ssid, &sub, label, !open, false, move |s| {
            if n.connected {
                s.qp().wifi.disconnect();
            } else if ask && n.security().is_some() {
                s.wifi_open = Some(n.ssid.clone());
                s.wifi_password.clear();
            } else {
                // (Enterprise networks: the status says that Windows has to do it.)
                s.qp().wifi.connect(n.clone(), None);
            }
        });
        if open && ask && !net.connected {
            let r = SetRow {
                kind: 6,
                title: tr("Password").into(),
                value_text: self.wifi_password.as_str().into(),
                password: true,
                button: tr("Connect").into(),
                primary: true,
                enabled: self.wifi_password.len() >= 8,
                button2: tr("Cancel").into(),
                ..Default::default()
            };
            b.push(r, move |s, e| match e {
                Ev::Text(t) => s.wifi_password = t,
                Ev::Button2 => {
                    s.wifi_open = None;
                    s.wifi_password.clear();
                }
                Ev::Button | Ev::Enter(_) if s.wifi_password.len() >= 8 => {
                    let password = std::mem::take(&mut s.wifi_password);
                    s.wifi_open = None;
                    s.qp().wifi.connect(net.clone(), Some(password));
                }
                _ => {}
            });
        }
    }

    // ---------------------------------------------------------- Personalization

    fn personalization_page(&mut self, b: &mut Rows) {
        let name = self.wallpaper.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| tr("(none)").to_string());
        self.theme_rows(b);
        b.section(tr("Background"));
        b.push(
            SetRow {
                kind: 3,
                icon: ico::IMAGE.into(),
                tint: Page::Personalization.tint(),
                image: self.wall.clone().unwrap_or_default(),
                has_image: self.wall.is_some(),
                title: tr("Personalize your background").into(),
                sub: name.into(),
                button: tr("Browse photos").into(),
                enabled: true,
                ..Default::default()
            },
            |s, _| {
                if let Some(p) = sys::pick_image(s.hwnd, tr("Choose a wallpaper"), tr("Pictures")) {
                    s.stop_slides();
                    s.use_wallpaper(p);
                }
            },
        );
        let fits = sys::FITS.iter().map(|f| tr(f.0).to_string()).collect();
        b.choice(ico::MONITOR, tr("Choose a fit for your desktop image"), "", fits, self.cached.fit, true, |s, i| {
            sys::set_wallpaper_fit(i);
            s.cached.fit = i;
        });
        if let Some(gal) = self.gallery_v.as_ref().filter(|g| !g.is_empty()) {
            let pics = gal.iter().map(|(p, image)| SetPicture { image: image.clone(), current: self.wallpaper.as_ref() == Some(p) }).collect();
            crate::ui::sync_rows(&self.m_gallery, pics);
            b.pictures(tr("Windows pictures"), ModelRc::from(self.m_gallery.clone()), |s, i| {
                if let Some(p) = s.gallery_v.as_ref().and_then(|g| g.get(i)).map(|g| g.0.clone()) {
                    s.stop_slides();
                    s.use_wallpaper(p);
                }
            });
        }

        self.wall_rows(b);

        let look = self.cached.look.clone();
        let panel = &self.cached.panel;
        b.section(tr("Colors"));
        b.choice(ico::CONTRAST, tr("Choose your mode"), tr("Delfin and Windows apps follow this"), vec![tr("Light").into(), tr("Dark").into()], look.dark as usize, true, |s, i| {
            let dark = i == 1;
            s.change_look(|c| c.dark = dark);
            sys::set_windows_light(!dark);
        });
        b.switch(ico::CLOCK, tr("Light by day, dark at night"), tr("What you choose by hand in between stays until the next change"), panel.auto_dark, |s, on| s.change_panel(|p| p.auto_dark = on));
        if panel.auto_dark {
            let hours: Vec<String> = (0..24).map(|h| format!("{h}:00")).collect();
            b.choice(ico::CLOCK, tr("Dark from"), "", hours.clone(), panel.dark_hours[0] as usize, true, |s, i| s.change_panel(|p| p.dark_hours[0] = i as u8));
            b.choice(ico::CLOCK, tr("Light from"), "", hours, panel.dark_hours[1] as usize, true, |s, i| s.change_panel(|p| p.dark_hours[1] = i as u8));
        }
        b.choice(ico::LIST, tr("Interface density"), tr("How much room there is around rows and cards"), ["Comfortable", "Compact", "Spacious"].map(|t| tr(t).to_string()).to_vec(), look.density as usize, true, |s, i| s.change_look(|c| c.density = i as u8));
        b.switch(ico::SLIDERS, tr("Animations"), tr("Pop-ups, themes and workspaces come and go softly. Turned off by itself where it would stutter"), look.animations, |s, on| s.change_look(|c| c.animations = on));
        b.switch(ico::MONITOR, tr("Tile windows automatically"), tr("Windows share the screen side by side (Win+Y)"), panel.tiling, |s, on| s.change_panel(|p| p.tiling = on));
        self.float_rows(b);
        let panel = &self.cached.panel;
        b.switch(ico::BRUSH, tr("Title bars in COSMIC's colours"), tr("Of every program whose title bar Windows draws (Windows 11)"), panel.frames, |s, on| s.change_panel(|p| p.frames = on));
        b.switch(ico::BRUSH, tr("COSMIC's header bars"), tr("Title in the middle and COSMIC's buttons, over the title bars Windows draws"), panel.headers, |s, on| s.change_panel(|p| p.headers = on));
        b.switch(ico::SLIDERS, tr("Window corners as on COSMIC"), tr("Rounder than Windows draws them, where the desktop is behind"), panel.round, |s, on| s.change_panel(|p| p.round = on));
        b.switch(ico::MONITOR, tr("Windows fly into the dock"), tr("COSMIC's animation when a window is minimised or comes back"), panel.fly, |s, on| s.change_panel(|p| p.fly = on));
        b.slider(ico::SLIDERS, tr("Frosted windows"), tr("Every program lets through what is behind it, blurred. Its text becomes paler too. 0: off"), panel.glass as i32, (0, 50), " %", |s, v, done| {
            if done {
                s.change_panel(|p| p.glass = v as u8);
            }
        });
        use crate::shell::panelcfg::Bar;
        let texts = |v: &[&'static str]| -> Vec<String> { v.iter().map(|t| tr(t).to_string()).collect() };
        let bar = |b: &mut Rows, heads: [(&'static str, &'static str); 3], sides: &'static [(&'static str, u8)], now: Bar, set: fn(&mut PanelCfg) -> &mut Bar| {
            let names: Vec<String> = sides.iter().map(|x| tr(x.0).to_string()).collect();
            let at = sides.iter().position(|x| x.1 == now.side).unwrap_or(0);
            b.choice(ico::MONITOR, tr(heads[0].0), tr(heads[0].1), names, at, true, move |s, i| s.change_panel(|p| set(p).side = sides[i].1));
            b.choice(ico::SLIDERS, tr(heads[1].0), tr(heads[1].1), texts(&["Extra small", "Small", "Medium", "Large", "Extra large"]), now.size as usize, true, move |s, i| s.change_panel(|p| set(p).size = i as u8));
            b.choice(ico::CLOCK, tr(heads[2].0), tr(heads[2].1), texts(&["Never", "When a window is over it", "Always"]), now.hide as usize, true, move |s, i| s.change_panel(|p| set(p).hide = i as u8));
        };
        bar(b, [("Panel position", ""), ("Panel size", ""), ("Hide the panel", "")], &[("Top", 3), ("Bottom", 0)], panel.bar, |p| &mut p.bar);
        bar(b, [("Dock position", ""), ("Dock size", ""), ("Hide the dock", "")], &[("Bottom", 0), ("Left", 1), ("Right", 2), ("Top", 3)], panel.dock, |p| &mut p.dock);
        b.switch(ico::MONITOR, tr("Sliding workspaces"), tr("The windows slide away when you go to another workspace"), panel.desk_slide, |s, on| s.change_panel(|p| p.desk_slide = on));
        b.slider(ico::SLIDERS, tr("Gaps around tiled windows"), "", panel.gap as i32, (0, 32), " px", |s, v, done| {
            if done {
                s.change_panel(|p| p.gap = v as u8);
            }
        });
        b.slider(ico::SLIDERS, tr("Active window hint size"), "", panel.hint as i32, (1, 12), " px", |s, v, done| {
            if done {
                s.change_panel(|p| p.hint = v as u8);
            }
        });
        b.switch(ico::MONITOR, tr("Workspaces go around"), tr("After the last one comes the first"), panel.wrap, |s, on| s.change_panel(|p| p.wrap = on));
        b.choice(ico::KEYBOARD, tr("Typing in the overview of workspaces"), "", ["Opens the launcher", "Opens the library", "Does nothing"].map(|t| tr(t).to_string()).to_vec(), panel.typing as usize, true, |s, i| s.change_panel(|p| p.typing = i as u8));
        b.switch(ico::MOUSE, tr("Focus follows cursor"), tr("The window under the pointer becomes the active one, without a click"), sys::focus_follows(), |_, on| sys::set_focus_follows(on));
        b.switch(ico::MOUSE, tr("Cursor follows focus"), tr("Going to another window with the keyboard takes the pointer there"), panel.pointer_along, |s, on| s.change_panel(|p| p.pointer_along = on));
        b.link(ico::APPS, tr("Applets"), tr("What is on the panel and on the dock"), |s| s.go(Page::Applets));
        b.switch(ico::SLIDERS, tr("Icons grow under the pointer"), tr("On the dock; COSMIC itself doesn't do that"), panel.dock_grow, |s, on| s.change_panel(|p| p.dock_grow = on));
        b.switch(ico::IMAGE, tr("Window previews over the dock"), tr("Live pictures of the windows instead of the name only"), panel.dock_previews, |s, on| s.change_panel(|p| p.dock_previews = on));
        self.search_row(b);
        b.switch(ico::GLASS, tr("Frosted glass"), tr("The blurred wallpaper shows through every Delfin window, in light and dark mode"), look.frost, |s, on| s.change_look(|c| c.frost = on));
        if look.frost {
            b.slider(ico::SLIDERS, tr("Opacity"), tr("How much colour covers the glass"), look.frost_strength as i32, (0, 100), "%", |s, v, done| {
                // Saved when the slider is let go, not on every step.
                if done {
                    s.change_look_now(|c| c.frost_strength = v as u8);
                }
            });
        }
        b.switch(ico::BRUSH, tr("Transparency effects"), tr("Windows and surfaces appear translucent"), self.cached.transparency, |s, on| {
            sys::set_transparency(on);
            s.cached.transparency = on;
        });

        b.section(tr("Effects"));
        b.switch(ico::MONITOR, tr("Windows animations"), tr("Windows minimizing and maximizing, controls inside windows"), self.cached.win_anim, |s, on| {
            sys::set_windows_animations(on);
            s.cached.win_anim = on;
        });

        b.section(tr("Related settings"));
        b.link(ico::MONITOR, tr("Display"), tr("Resolution, orientation, brightness"), |s| s.go(Page::Display));
        b.link(ico::MOUSE, tr("Mouse pointers"), "", |s| s.go(Page::Mouse));
        b.outside(ico::LANGUAGE, tr("Fonts"), "", |_| spawn_self(&["C:\\Windows\\Fonts"]));
    }

    // ---------------------------------------------------------- Apps

    fn apps_page(&mut self, b: &mut Rows) {
        b.link(ico::UPDATE, tr("Software"), tr("Find, install and update programs from one place"), |s| s.go(Page::Software));
        b.link(ico::LIST, tr("Installed apps"), tr("Uninstall and modify your apps"), |s| s.go(Page::Installed));
        b.link(ico::IMAGE, tr("Default apps"), tr("What opens web pages, music, pictures and texts"), |s| s.go(Page::Defaults));
        b.link(ico::START, tr("Startup"), tr("Apps that start automatically when you sign in"), |s| s.go(Page::Startup));
        b.outside(ico::PLUS, tr("Optional features"), tr("Turn Windows features on or off"), |_| sys::start("optionalfeatures.exe"));
    }

    fn installed_page(&mut self, b: &mut Rows) {
        let search = SetRow { kind: 6, title: tr("Search apps").into(), value_text: self.app_query.as_str().into(), enabled: true, ..Default::default() };
        b.push(search, |s, e| {
            if let Ev::Text(t) = e {
                s.app_query = t;
            }
        });
        let sorts = vec![tr("Name (A to Z)").into(), tr("Size (large to small)").into(), tr("Install date").into()];
        b.choice(ico::LIST, tr("Sort by:"), "", sorts, self.app_sort, true, |s, i| s.app_sort = i);
        let Some(apps) = &self.apps_v else {
            b.text(tr("Loading…"), false);
            return;
        };
        let q = self.app_query.trim().to_lowercase();
        let mut list: Vec<&(sys::InstalledApp, Option<Image>)> =
            apps.iter().filter(|(a, _)| q.is_empty() || a.name.to_lowercase().contains(&q) || a.publisher.to_lowercase().contains(&q)).collect();
        match self.app_sort {
            1 => list.sort_by(|a, b| b.0.size.cmp(&a.0.size)),
            2 => list.sort_by(|a, b| b.0.date.cmp(&a.0.date)),
            _ => {}
        }
        b.text(&trf("{} apps found", &[&list.len()]), false);
        for (a, icon) in list {
            let size = if a.size > 0 { fmt_bytes(a.size as f64) } else { String::new() };
            let sub = [a.version.as_str(), a.publisher.as_str(), a.date.as_str(), size.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("  |  ");
            let key = format!("un:{}", a.name);
            let r = SetRow {
                kind: 1,
                control: 6,
                icon: ico::APPS.into(),
                image: icon.clone().unwrap_or_default(),
                has_image: icon.is_some(),
                title: a.name.as_str().into(),
                sub: sub.into(),
                button: if self.is_armed(&key) { tr("Click again to uninstall").into() } else { tr("Uninstall").into() },
                button2: if a.modify.is_some() { tr("Modify").into() } else { "".into() },
                enabled: true,
                ..Default::default()
            };
            let a = a.clone();
            b.push(r, move |s, e| match e {
                Ev::Button if s.confirm(&key) => {
                    sys::start(&a.uninstall);
                    s.say(trf("Uninstalling {}…", &[&a.name]), false);
                    // The list is read again once the uninstaller had a moment.
                    let reload = s.reload.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(4));
                        reload.lock().unwrap_or_else(|p| p.into_inner()).insert(Page::Installed);
                    });
                }
                Ev::Button2 => {
                    if let Some(m) = &a.modify {
                        sys::start(m);
                    }
                }
                _ => {}
            });
        }
    }

    fn startup_page(&mut self, b: &mut Rows) {
        b.text(tr("Apps can start when you sign in. Turned off apps start the next time you open them yourself."), false);
        if self.startup.is_empty() {
            b.text(tr("No apps start automatically."), false);
        }
        for it in self.startup.clone() {
            let sub = if it.machine { format!("{}  ·  {}", tr("All users"), it.command) } else { it.command.clone() };
            let (name, on) = (it.name.clone(), it.enabled);
            b.switch(ico::START, &name, &sub, on, move |s, on| {
                if let Err(e) = crate::taskmgr::sys::set_startup(&it, on) {
                    s.say(e, true);
                }
                s.startup = crate::taskmgr::sys::startup_items();
            });
        }
    }

    // ---------------------------------------------------------- Accounts

    fn accounts_page(&mut self, b: &mut Rows) {
        let a = self.about_v.clone().unwrap_or_default();
        let acc = self.account_v.clone().unwrap_or_default();
        let mut sub = Vec::new();
        if a.full_name != a.user {
            sub.push(a.user.clone());
        }
        sub.extend(acc.email.clone());
        sub.push(if acc.admin { tr("Administrator") } else { tr("Standard user") }.to_string());
        b.push(
            SetRow {
                kind: 3,
                icon: ico::PERSON.into(),
                tint: Page::Accounts.tint(),
                image: if self.ui.get_has_avatar() { self.ui.get_avatar() } else { Image::default() },
                has_image: self.ui.get_has_avatar(),
                title: a.full_name.as_str().into(),
                sub: sub.join("\n").into(),
                ..Default::default()
            },
            |_, _| {},
        );
        b.section(tr("Account settings"));
        b.outside(ico::PERSON, tr("User accounts"), tr("Add users, change account types and passwords"), |_| sys::start("netplwiz.exe"));
        b.link(ico::LOCK, tr("Saved passwords"), tr("For programs, websites and other computers"), |s| s.go(Page::Passwords));
        b.outside(ico::FOLDER, tr("Your user folder"), &std::env::var("USERPROFILE").unwrap_or_default(), |_| {
            if let Some(h) = dirs::home_dir() {
                spawn_self(&[h.to_string_lossy().as_ref()]);
            }
        });
        b.link(ico::SLIDERS, tr("Environment variables"), tr("PATH and others"), |s| s.go(Page::Variables));
    }

    // ---------------------------------------------------------- Time & language

    fn language(&self, b: &mut Rows, title: &str) {
        use crate::i18n::Lang;
        let now = (crate::i18n::lang() == Lang::Pl) as usize;
        b.choice(ico::LANGUAGE, title, tr("Menus and windows of Delfin"), vec!["English".into(), "Polski".into()], now, true, |s, i| {
            crate::i18n::set_lang(if i == 1 { Lang::Pl } else { Lang::En });
            s.ui.set_texts(texts());
            s.say(tr("Some open Delfin windows switch language after they are reopened."), false);
        });
    }

    fn time_page(&mut self, b: &mut Rows) {
        use chrono::Datelike;
        let now = chrono::Local::now();
        let d = now.date_naive();
        let date = format!("{}, {} {} {}", crate::i18n::weekday_name(d.weekday().num_days_from_monday()), d.day(), crate::i18n::month_in_date(d.month()), d.year());
        b.push(
            SetRow { kind: 3, icon: ico::CLOCK.into(), tint: Page::Time.tint(), title: now.format("%H:%M:%S").to_string().into(), sub: date.into(), ..Default::default() },
            |_, _| {},
        );
        b.section(tr("Date & time"));
        let sub = if self.cached.auto_time { trf("On  ·  {}", &[&self.cached.time_server]) } else { tr("Off").to_string() };
        b.button(ico::CLOCK, tr("Set time automatically"), &sub, tr("Sync now"), true, false, |s| {
            s.job(Page::Time, || {
                if sys::sync_time() {
                    (tr("The clock is synchronized.").to_string(), false)
                } else {
                    (tr("The clock could not be synchronized.").to_string(), true)
                }
            });
        });
        if !self.zones.is_empty() {
            let names = self.zones.iter().map(|z| z.1.clone()).collect();
            let now = self.zones.iter().position(|z| z.0 == self.zone).unwrap_or(usize::MAX >> 33);
            b.choice(ico::GLOBE, tr("Time zone"), "", names, now, true, |s, i| {
                let Some(id) = s.zones.get(i).map(|z| z.0.clone()) else { return };
                if sys::set_time_zone(&id) {
                    s.zone = id;
                } else {
                    s.say(tr("The time zone could not be changed."), true);
                }
            });
        }
        self.clock_rows(b);
        b.section(tr("Clock of the panel"));
        let p = self.cached.panel.clone();
        b.switch(ico::CLOCK, tr("Twelve hours"), tr("3:00 PM instead of 15:00"), p.clock_12, |s, on| s.change_panel(|p| p.clock_12 = on));
        b.switch(ico::CLOCK, tr("Seconds"), "", p.clock_seconds, |s, on| s.change_panel(|p| p.clock_seconds = on));
        b.switch(ico::CLOCK, tr("Day of the week"), "", p.clock_day, |s, on| s.change_panel(|p| p.clock_day = on));
        let days: Vec<String> = (0..7).map(|d| crate::i18n::weekday_name(d).to_string()).collect();
        b.choice(ico::CLOCK, tr("The week begins on"), tr("In the calendar"), days, p.week_from as usize, true, |s, i| s.change_panel(|p| p.week_from = i as u8));
        b.section(tr("Language & region"));
        self.language(b, tr("Delfin display language"));
        self.format_rows(b);
        b.link(ico::KEYBOARD, tr("Keyboard layouts"), "", |s| s.go(Page::Keyboard));
    }

    // ---------------------------------------------------------- Windows Update

    fn update_page(&mut self, b: &mut Rows) {
        let (busy, installing, checked, updates, history, error, restart) = {
            let w = self.wu.lock().unwrap_or_else(|p| p.into_inner());
            (w.checking || w.installing, w.installing, w.checked, w.updates.clone(), w.history.clone(), w.error.clone(), w.restart)
        };
        let last = checked.map(|t| trf("Last checked: {}", &[&t.format("%H:%M")])).unwrap_or_default();
        let (title, sub) = if installing {
            (tr("Installing updates…"), tr("This can take a while. You can keep using your PC.").to_string())
        } else if restart {
            (tr("Restart required"), tr("Restart your PC to finish installing updates.").to_string())
        } else if busy {
            (tr("Checking for updates…"), String::new())
        } else if let Some(e) = &error {
            (tr("Couldn't check for updates"), e.clone())
        } else if !updates.is_empty() {
            (tr("Updates available"), last)
        } else if checked.is_some() {
            (tr("You're up to date"), last)
        } else {
            ("Windows Update", String::new())
        };
        let none = updates.is_empty();
        let button = if restart {
            if self.is_armed("reboot") {
                tr("Click again to restart")
            } else {
                tr("Restart now")
            }
        } else if none {
            tr("Check for updates")
        } else {
            tr("Install all")
        };
        b.push(
            SetRow {
                kind: 3,
                icon: ico::UPDATE.into(),
                tint: Page::Update.tint(),
                title: title.into(),
                sub: sub.into(),
                bad: error.is_some() && !busy && !restart,
                button: button.into(),
                primary: true,
                enabled: restart || !busy,
                ..Default::default()
            },
            move |s, _| {
                if restart {
                    if s.confirm("reboot") {
                        sys::start("shutdown.exe /r /t 0");
                    }
                } else if none {
                    s.check_updates();
                } else {
                    s.install_updates();
                }
            },
        );
        for u in &updates {
            let state = if installing { tr("Installing…") } else { tr("Ready to install") };
            let size = if u.size > 0 { format!("  ·  {}", fmt_bytes(u.size as f64)) } else { String::new() };
            b.plain(ico::UPDATE, &u.title, &format!("{state}{size}"));
        }
        b.section(tr("Update history"));
        if history.is_empty() {
            b.text(if busy { tr("Loading…") } else { tr("No updates have been installed yet.") }, false);
        }
        for h in history.iter().take(30) {
            let res = match h.result {
                2 => tr("Successfully installed"),
                3 => tr("Installed with errors"),
                4 => tr("Failed to install"),
                5 => tr("Cancelled"),
                _ => tr("In progress"),
            };
            b.plain(if h.result == 4 { ico::INFO } else { ico::LIST }, &h.title, &format!("{res}  ·  {}", h.date));
        }
        b.section(tr("Related"));
        b.link(ico::DELFIN, tr("Delfin updates"), tr("Delfin updates itself from GitHub"), |s| s.go(Page::Delfin));
    }

    // ---------------------------------------------------------- Delfin

    fn delfin_page(&mut self, b: &mut Rows) {
        use crate::update::State;
        b.push(
            SetRow {
                kind: 3,
                icon: ico::DELFIN.into(),
                tint: Page::Delfin.tint(),
                title: "Delfin".into(),
                sub: trf("Version {}", &[&crate::update::CURRENT]).into(),
                ..Default::default()
            },
            |_, _| {},
        );
        b.section(tr("Updates"));
        let state = self.updater.get();
        let msg = match &state {
            State::Idle => tr("Delfin updates itself from GitHub").to_string(),
            State::Checking => tr("Checking for updates…").to_string(),
            State::UpToDate => tr("You have the latest version.").to_string(),
            State::Available(r) => trf("Version {} is available.", &[&r.version]),
            State::Downloading => tr("Downloading…").to_string(),
            State::Installed => tr("Update installed. Restart Delfin to use it.").to_string(),
            State::Error(e) => e.clone(),
        };
        let (label, main) = match &state {
            State::Available(_) => (tr("Download and install"), true),
            State::Installed => (tr("Restart Delfin"), true),
            _ => (tr("Check for updates"), false),
        };
        let free = !matches!(state, State::Checking | State::Downloading);
        b.button(ico::UPDATE, tr("Delfin updates"), &msg, label, free, main, |s| {
            match s.updater.get() {
                State::Available(r) => s.updater.install(r),
                State::Installed => restart_shell(),
                _ => s.updater.check(),
            }
        });
        if let State::Available(r) = &state {
            if !r.notes.trim().is_empty() {
                b.section(tr("Release notes"));
                b.text(r.notes.trim(), false);
            }
        }
        if let State::Error(e) = &state {
            b.text(e, true);
        }
        b.section(tr("Language"));
        self.language(b, tr("Language"));
        b.link(ico::START, tr("First steps"), tr("The questions of the first start once more"), |_| spawn_self(&["--welcome"]));
        b.section(tr("Files"));
        b.switch(ico::IMAGE, tr("Open pictures, texts and archives in Delfin"), tr("From the file manager and the desktop"), self.cached.look.own_viewers, |s, on| s.change_look(|c| c.own_viewers = on));
        b.switch(ico::TERMINAL, tr("Delfin's own terminal"), tr("Tabs, divided windows and the colours of the theme; otherwise Windows Terminal opens"), self.cached.look.own_terminal, |s, on| s.change_look(|c| c.own_terminal = on));
        b.link(ico::TERMINAL, tr("Terminal"), tr("Profiles, colours and keys"), |s| s.go(Page::Terminal));
        b.section(tr("Shell"));
        b.switch(ico::CHIP, tr("Efficient cores during games"), tr("While a game or video fills the screen, Delfin runs slower on the efficient cores of the processor"), self.cached.look.eco_games, |s, on| s.change_look(|c| c.eco_games = on));
        b.switch(
            ico::SLIDERS,
            tr("Replace Windows Task Manager"),
            tr("Ctrl+Shift+Esc opens Delfin's Task Manager (asks for administrator rights)"),
            self.cached.tm_replaced,
            |s, on| {
                if let Err(e) = crate::taskmgr::replace(on) {
                    s.say(e, true);
                }
                s.cached.tm_replaced = crate::taskmgr::replaced();
            },
        );
        b.outside(ico::FOLDER, tr("Delfin's settings folder"), "", |_| {
            if let Some(d) = dirs::config_dir() {
                spawn_self(&[d.join("delfin").to_string_lossy().as_ref()]);
            }
        });
        b.switch(ico::MONITOR, tr("Minimize to tray"), tr("Minimized windows leave the taskbar and wait in the notification area"), self.cached.look.minimize_to_tray, |s, on| {
            s.change_look(|c| c.minimize_to_tray = on);
        });
        b.switch(ico::APPS, tr("Store apps without Explorer"), tr("Windows Settings, the Store, Xbox and the like open although Explorer doesn't run (Windows 11; from the next sign-in)"), self.cached.panel.store_apps, |s, on| s.change_panel(|p| p.store_apps = on));
        let label = if self.is_armed("explorer") { tr("Click again to switch") } else { tr("Back to Explorer") };
        b.button(ico::RESTART, tr("Back to Explorer"), tr("Windows Explorer becomes the shell again"), label, true, false, |s| {
            if s.confirm("explorer") {
                if let Err(e) = crate::setup::back_to_explorer() {
                    s.say(e, true);
                }
            }
        });
    }
}

const MINUTES: [u32; 16] = [1, 2, 3, 5, 10, 15, 20, 25, 30, 45, 60, 120, 180, 240, 300, 0];

fn minutes_label(m: u32) -> String {
    match m {
        0 => tr("Never").to_string(),
        1 => tr("1 minute").to_string(),
        m if m < 60 => trf("{} minutes", &[&m]),
        60 => tr("1 hour").to_string(),
        m => trf("{} hours", &[&(m / 60)]),
    }
}

fn texts() -> SetText {
    SetText { search: tr("Find a setting").into(), on: tr("On").into(), off: tr("Off").into(), copy: tr("Copy").into(), back: tr("Back").into() }
}

// ------------------------------------------------------------------ the window

pub fn run(page: Option<String>) -> Result<(), slint::PlatformError> {
    let start = page.as_deref().and_then(page_for).unwrap_or(Page::System);
    if !only_one(start) {
        return Ok(());
    }
    let ui = SettingsWindow::new()?;
    ui.set_window_title(tr("Settings").into());
    ui.set_texts(texts());
    let (rows, side) = (Rc::new(VecModel::<SetRow>::default()), Rc::new(VecModel::<SideRow>::default()));
    ui.set_rows(ModelRc::from(rows.clone()));
    ui.set_side(ModelRc::from(side.clone()));

    let set = Rc::new(RefCell::new(Settings {
        ui: ui.clone_strong(),
        lists: Rc::default(),
        m_gallery: Rc::default(),
        rows,
        acts: Vec::new(),
        side,
        side_pages: Vec::new(),
        shown: None,
        page: start,
        back: Vec::new(),
        query: String::new(),
        hwnd: 0,
        about: spawn(sys::about),
        about_v: None,
        account: spawn(sys::account),
        account_v: None,
        quick: None,
        wifi_open: None,
        wifi_password: String::new(),
        display: None,
        plans: Vec::new(),
        timeouts: [0; 4],
        drives: Vec::new(),
        temp: Slot::default(),
        temp_v: None,
        bin: (0, 0),
        adapters: Slot::default(),
        adapters_v: None,
        adapters_at: None,
        open_adapters: HashSet::new(),
        mouse: None,
        wallpaper: sys::wallpaper(),
        wall_px: Slot::default(),
        wall: None,
        look: look::Look::default(),
        gallery: Slot::default(),
        gallery_v: None,
        apps: Slot::default(),
        apps_v: None,
        file_icons: HashMap::new(),
        app_query: String::new(),
        app_sort: 0,
        startup: Vec::new(),
        more: Default::default(),
        ease: Default::default(),
        terminal: Default::default(),
        keys: Default::default(),
        soft: Default::default(),
        zones: Vec::new(),
        zone: String::new(),
        wu: Arc::default(),
        devices: Slot::default(),
        devices_v: None,
        class_icons: HashMap::new(),
        bt: Slot::default(),
        bt_v: None,
        hw: Slot::default(),
        hw_v: None,
        screens: Vec::new(),
        out_devs: Vec::new(),
        in_devs: Vec::new(),
        sessions: Vec::new(),
        sessions_at: Instant::now(),
        updater: crate::update::Updater::default(),
        rename: None,
        armed: None,
        toasts: Arc::default(),
        toast: None,
        reload: Arc::default(),
        cached: Cached::default(),
    }));
    spawn_goto_waiter();
    {
        let mut s = set.borrow_mut();
        s.load_wallpaper();
        s.enter(start);
        s.refresh();
    }

    /// Do something to the settings and show the result.
    fn act(set: &Rc<RefCell<Settings>>, f: impl FnOnce(&mut Settings)) {
        // (Busy while Windows' own file dialog is open.)
        if let Ok(mut s) = set.try_borrow_mut() {
            f(&mut s);
            s.poll();
            s.refresh();
        }
    }
    let at = |i: i32| i.max(0) as usize;
    let s = set.clone();
    ui.on_event(move |i, what, value, text| {
        act(&s, |s| {
            if let (Some(a), Some(e)) = (s.acts.get(at(i)).cloned(), Ev::from(what, value, &text)) {
                a(s, e);
            }
        })
    });
    let s = set.clone();
    ui.on_side_clicked(move |i| {
        act(&s, |s| {
            if let Some(&p) = s.side_pages.get(at(i)) {
                s.go(p);
            }
        })
    });
    let s = set.clone();
    ui.on_query_edited(move |q| act(&s, |s| s.query = q.to_string()));
    let s = set.clone();
    ui.on_query_entered(move || {
        act(&s, |s| {
            if let Some(&p) = s.side_pages.first().filter(|_| !s.query.trim().is_empty()) {
                s.go(p);
            }
        })
    });
    let s = set.clone();
    ui.on_account_clicked(move || act(&s, |s| s.go(Page::Accounts)));
    let s = set.clone();
    ui.on_back(move || act(&s, |s| s.go_back()));
    let s = set.clone();
    ui.on_to_parent(move || act(&s, |s| s.go(s.page.parent())));

    // What changes by itself: background work, the clock, sound, countdowns.
    // (Once a second; when something is done in the background, at once.)
    let s = set.clone();
    let tick = crate::pace::start(250, 1000, move || {
        // (Nobody sees it.)
        if !s.try_borrow().is_ok_and(|s| s.ui.window().is_minimized()) {
            act(&s, |_| ());
        }
        false
    });

    ui.window().set_size(slint::LogicalSize::new(1120.0, 760.0));
    crate::ui::centre(ui.window(), 1120.0, 760.0);
    crate::glass::dress(&ui);
    ui.show()?;
    crate::ui::own_title_bar(&ui, tr("Settings"));
    let r = slint::run_event_loop();
    drop(tick);
    r
}

fn spawn_self(args: &[&str]) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).args(args).spawn();
    }
}

/// Restart the Delfin shell so an installed update takes over.
fn restart_shell() {
    use std::os::windows::process::CommandExt;
    let exe = crate::update::target_path().or_else(|| std::env::current_exe().ok()).unwrap_or_default();
    let script = format!(
        "Get-CimInstance Win32_Process -Filter \"Name='delfin.exe'\" | Where-Object {{ $_.CommandLine -like '*--shell*' }} | Sort-Object {{ $_.CommandLine -like '*--guarded*' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force }}; Start-Sleep -Milliseconds 800; Start-Process -FilePath '{}' -ArgumentList '--shell'",
        exe.display()
    );
    let _ = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(0x0800_0000)
        .spawn();
}

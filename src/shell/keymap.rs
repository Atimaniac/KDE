//! COSMIC's shortcuts as the user wants them (%APPDATA%\delfin\shortcuts.ini):
//! other keys for what the shell can do, commands of one's own, what the
//! Windows key does by itself and what Caps Lock is used for.
//!
//! The file only holds what differs. Each line is `name=Win+Q, Win+F4`
//! (nothing after the `=`: no keys), `run=Win+Enter=wt.exe` for a command, or
//! `super=` and `caps=`. The keyboard hook (`win`) asks here first; without
//! differences there is nothing to look up.

use super::win::{Hotkey, SwitchKey};
use crate::shell::tiling::Dir;
use crate::slint_shell::CosmicKey as K;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::RwLock;

pub const ALT: u8 = 1;
pub const CTRL: u8 = 2;
pub const SHIFT: u8 = 4;
pub const WIN: u8 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Chord {
    pub mods: u8,
    pub key: u32,
}

/// Something the shell can do: its name in the file, what it is called, its usual keys.
pub struct Action {
    pub id: &'static str,
    pub title: &'static str,
    pub does: Hotkey,
    pub usual: &'static str,
}

const fn a(id: &'static str, title: &'static str, does: Hotkey, usual: &'static str) -> Action {
    Action { id, title, does, usual }
}

/// In COSMIC's groups.
pub const GROUPS: [(&str, &[Action]); 6] = {
    use Hotkey::{Cosmic as C, Workspace as W};
    [
        ("Accessibility", &[
            a("zoom_in", "Zoom in", Hotkey::Zoom(1), "Win+=, Win+."),
            a("zoom_out", "Zoom out", Hotkey::Zoom(-1), "Win+-, Win+,"),
            a("screen_reader", "Screen reader", Hotkey::Run("narrator.exe"), "Win+Alt+S"),
        ]),
        ("Manage windows", &[
            a("close", "Close window", C(K::Close), "Win+Q"),
            // (Without keys on COSMIC, too: there for those who want some.)
            a("minimize", "Minimize window", C(K::Minimize), ""),
            a("sticky", "Window on all workspaces", C(K::Sticky), ""),
            a("maximize", "Maximize window", C(K::Maximize), "Win+M"),
            a("fullscreen", "Full screen", C(K::FullScreen), "Win+F11"),
            a("window_menu", "Window menu", Hotkey::WindowMenu(0), "Alt+Space"),
            a("resize_out", "Resize window outwards", C(K::Resize(true)), "Win+R"),
            a("resize_in", "Resize window inwards", C(K::Resize(false)), "Win+Shift+R"),
            a("show_desktop", "Show desktop", Hotkey::ShowDesktop, "Win+D"),
        ]),
        ("Move windows", &[
            a("move_left", "Move window left", C(K::Move(Dir::Left)), "Win+Shift+Left, Win+Shift+H"),
            a("move_right", "Move window right", C(K::Move(Dir::Right)), "Win+Shift+Right, Win+Shift+L"),
            a("move_up", "Move window up", C(K::Move(Dir::Up)), "Win+Shift+Up, Win+Shift+K"),
            a("move_down", "Move window down", C(K::Move(Dir::Down)), "Win+Shift+Down, Win+Shift+J"),
            a("take_prev", "Move window to the previous workspace", W(false, true), "Win+Ctrl+Shift+Left, Win+Ctrl+Shift+Up"),
            a("take_next", "Move window to the next workspace", W(true, true), "Win+Ctrl+Shift+Right, Win+Ctrl+Shift+Down"),
            a("take_screen_left", "Move window to the previous monitor", C(K::TakeToScreen(Dir::Left)), "Win+Alt+Shift+Left, Win+Alt+Shift+Up"),
            a("take_screen_right", "Move window to the next monitor", C(K::TakeToScreen(Dir::Right)), "Win+Alt+Shift+Right, Win+Alt+Shift+Down"),
        ]),
        ("Navigation", &[
            a("focus_left", "Focus window to the left", C(K::Focus(Dir::Left)), "Win+Left, Win+H"),
            a("focus_right", "Focus window to the right", C(K::Focus(Dir::Right)), "Win+Right"),
            a("focus_up", "Focus window above", C(K::Focus(Dir::Up)), "Win+Up, Win+K"),
            a("focus_down", "Focus window below", C(K::Focus(Dir::Down)), "Win+Down, Win+J"),
            a("prev_desk", "Previous workspace", W(false, false), "Win+Ctrl+Left, Win+Ctrl+Up"),
            a("next_desk", "Next workspace", W(true, false), "Win+Ctrl+Right, Win+Ctrl+Down"),
            a("last_desk", "Last workspace", C(K::LastDesk), "Win+0"),
            a("screen_left", "Previous monitor", C(K::ToScreen(Dir::Left)), "Win+Alt+Left, Win+Alt+Up"),
            a("screen_right", "Next monitor", C(K::ToScreen(Dir::Right)), "Win+Alt+Right, Win+Alt+Down"),
            a("switcher", "Window switcher", Hotkey::Switch(SwitchKey::NextByWin), "Win+Tab"),
        ]),
        ("System", &[
            a("launcher", "Launcher", Hotkey::Launcher, "Win+/, Alt+F1"),
            a("library", "App library", C(K::Library), "Win+A"),
            a("workspaces", "Workspaces", Hotkey::Overview, "Win+W"),
            a("terminal", "Terminal", C(K::Terminal), "Win+T"),
            a("browser", "Web browser", C(K::Browser), "Win+B"),
            a("files", "Files", Hotkey::FileManager, "Win+F, Win+E"),
            a("settings", "Settings", Hotkey::Settings, "Win+I"),
            a("screenshot", "Screenshot", Hotkey::Screenshot(false), "PrtScn, Win+Shift+S"),
            a("notifications", "Notifications", Hotkey::Notifications, "Win+N"),
            a("clipboard", "Clipboard history", Hotkey::Clipboard, "Win+V"),
            a("emoji", "Emoji", Hotkey::Emoji, "Win+;"),
            a("layout", "Next keyboard layout", Hotkey::NextLayout, "Win+Space"),
            a("lock", "Lock", C(K::Lock), "Win+Esc"),
            a("log_out", "Log out", C(K::LogOut), "Win+Shift+Esc"),
        ]),
        ("Window tiling", &[
            a("tiling", "Tile windows automatically", C(K::Tiling), "Win+Y"),
            a("float", "Float window", C(K::Float), "Win+G"),
            a("turn", "Turn the split", C(K::Turn), "Win+O"),
            a("swap", "Swap windows", C(K::Swap), "Win+X"),
            a("stack", "Stack windows", C(K::Stack), "Win+S"),
        ]),
    ]
};

pub fn actions() -> impl Iterator<Item = &'static Action> {
    GROUPS.iter().flat_map(|g| g.1.iter())
}

const NAMES: [(&str, u32); 41] = [
    ("Left", 0x25), ("Up", 0x26), ("Right", 0x27), ("Down", 0x28), ("Tab", 0x09), ("Enter", 0x0D), ("Esc", 0x1B), ("Space", 0x20),
    ("Backspace", 0x08), ("Home", 0x24), ("End", 0x23), ("PgUp", 0x21), ("PgDn", 0x22), ("Insert", 0x2D), ("Delete", 0x2E), ("PrtScn", 0x2C),
    ("Pause", 0x13), ("Menu", 0x5D), ("=", 0xBB), ("-", 0xBD), (".", 0xBE), (",", 0xBC), (";", 0xBA), ("/", 0xBF), ("`", 0xC0), ("[", 0xDB),
    ("\\", 0xDC), ("]", 0xDD), ("'", 0xDE), ("Num+", 0x6B), ("Num-", 0x6D), ("Num*", 0x6A), ("Num/", 0x6F), ("Num.", 0x6E), ("ScrLk", 0x91),
    ("Mail", 0xB4), ("Player", 0xB5), ("App1", 0xB6), ("Calc", 0xB7), ("HomePage", 0xAC), ("Search", 0xAA),
];

impl Chord {
    /// `Win+Shift+Q`
    pub fn read(text: &str) -> Option<Chord> {
        let (mut mods, mut rest) = (0, text.trim());
        while let Some((m, r)) = [("Win+", WIN), ("Ctrl+", CTRL), ("Alt+", ALT), ("Shift+", SHIFT)].iter().find_map(|(n, m)| {
            let head = rest.get(..n.len())?;
            (head.eq_ignore_ascii_case(n) && rest.len() > n.len()).then(|| (*m, &rest[n.len()..]))
        }) {
            mods |= m;
            rest = r;
        }
        let key = if let Some(k) = NAMES.iter().find(|k| k.0.eq_ignore_ascii_case(rest)) {
            k.1
        } else if let Some(n) = rest.strip_prefix(['F', 'f']).and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)) {
            0x6F + n
        } else if let Some(n) = rest.strip_prefix("Num").and_then(|n| n.parse::<u32>().ok()).filter(|n| *n < 10) {
            0x60 + n
        } else {
            let mut c = rest.chars();
            let k = c.next()?.to_ascii_uppercase();
            (c.next().is_none() && k.is_ascii_alphanumeric()).then_some(k as u32)?
        };
        Some(Chord { mods, key })
    }

    pub fn write(self) -> String {
        let mut s = String::new();
        for (n, m) in [("Win+", WIN), ("Ctrl+", CTRL), ("Alt+", ALT), ("Shift+", SHIFT)] {
            if self.mods & m != 0 {
                s += n;
            }
        }
        match self.key {
            k if NAMES.iter().any(|n| n.1 == k) => s += NAMES.iter().find(|n| n.1 == k).map_or("", |n| n.0),
            k @ 0x70..=0x87 => s += &format!("F{}", k - 0x6F),
            k @ 0x60..=0x69 => s += &format!("Num{}", k - 0x60),
            k => s.push(char::from_u32(k).unwrap_or('?')),
        }
        s
    }

    /// Can it be used? A letter alone would be gone for typing; some keys are Windows' for good.
    pub fn usable(self) -> bool {
        let named = NAMES.iter().any(|n| n.1 == self.key);
        let known = named || matches!(self.key, 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x69 | 0x70..=0x87);
        let alone_ok = matches!(self.key, 0x70..=0x87 | 0x2C | 0x13 | 0x91 | 0xAA..=0xB7);
        let windows = [(WIN, 0x4C), (CTRL | ALT, 0x2E), (ALT, 0x09), (CTRL | SHIFT, 0x1B)].contains(&(self.mods, self.key));
        known && !windows && (self.mods & !SHIFT != 0 || alone_ok)
    }
}

pub fn read_list(text: &str) -> Vec<Chord> {
    // (A comma is a key as well: `Win+,`.)
    text.split(", ").filter_map(Chord::read).collect()
}

pub fn write_list(keys: &[Chord]) -> String {
    keys.iter().map(|k| k.write()).collect::<Vec<_>>().join(", ")
}

/// What the Windows key does alone, as in COSMIC's settings.
pub const SUPER: [(&str, &str); 4] = [("launcher", "Launcher"), ("workspaces", "Workspaces"), ("applications", "App library"), ("off", "Nothing")];
/// What Caps Lock is used for, and which key it is then.
pub const CAPS: [(&str, &str, u8); 6] =
    [("usual", "Caps Lock", 0), ("escape", "Esc", 0x1B), ("control", "Ctrl", 0xA2), ("backspace", "Backspace", 0x08), ("super", "Windows key", 0x5B), ("off", "Nothing", 0xFF)];

/// The Compose key (see `compose`).
pub const COMPOSE: [(&str, &str, u8); 5] = [("off", "None", 0), ("rctrl", "Right Ctrl", 0xA3), ("menu", "Menu key", 0x5D), ("caps", "Caps Lock", 0x14), ("scroll", "Scroll Lock", 0x91)];

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Shortcuts {
    /// Only what isn't as usual.
    pub changed: Vec<(String, Vec<Chord>)>,
    pub commands: Vec<(Chord, String)>,
    /// Places in `SUPER`, `CAPS` and `COMPOSE`.
    pub alone: usize,
    pub caps: usize,
    pub compose: usize,
}

impl Shortcuts {
    fn file() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("delfin").join("shortcuts.ini"))
    }

    pub fn load() -> Self {
        Self::file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| Self::read(&t)).unwrap_or_default()
    }

    fn read(text: &str) -> Self {
        let mut s = Self::default();
        for (name, v) in text.lines().filter_map(|l| l.split_once('=')) {
            let (name, v) = (name.trim(), v.trim());
            match name {
                "super" => s.alone = SUPER.iter().position(|x| x.0 == v).unwrap_or(0),
                "caps" => s.caps = CAPS.iter().position(|x| x.0 == v).unwrap_or(0),
                "compose" => s.compose = COMPOSE.iter().position(|x| x.0 == v).unwrap_or(0),
                // (`Win+==calc.exe` is a key too.)
                "run" => {
                    if let Some((i, c)) = v.match_indices('=').find_map(|(i, _)| Some((i, Chord::read(&v[..i])?))) {
                        if !v[i + 1..].trim().is_empty() {
                            s.commands.push((c, v[i + 1..].trim().to_string()));
                        }
                    }
                }
                _ if actions().any(|a| a.id == name) => s.changed.push((name.to_string(), read_list(v))),
                _ => {}
            }
        }
        s
    }

    fn write(&self) -> String {
        let mut t = format!("super={}\ncaps={}\ncompose={}\n", SUPER[self.alone].0, CAPS[self.caps].0, COMPOSE[self.compose].0);
        for (id, keys) in &self.changed {
            t += &format!("{id}={}\n", write_list(keys));
        }
        for (k, c) in &self.commands {
            t += &format!("run={}={c}\n", k.write());
        }
        t
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(f) = Self::file() else { return Ok(()) };
        if let Some(d) = f.parent() {
            std::fs::create_dir_all(d)?;
        }
        crate::config::write_whole(&f, self.write().as_bytes())
    }

    pub fn keys(&self, a: &Action) -> Vec<Chord> {
        self.changed.iter().find(|c| c.0 == a.id).map_or_else(|| read_list(a.usual), |c| c.1.clone())
    }

    pub fn is_changed(&self, a: &Action) -> bool {
        self.changed.iter().any(|c| c.0 == a.id)
    }

    fn set(&mut self, a: &Action, keys: Vec<Chord>) {
        self.changed.retain(|c| c.0 != a.id);
        if keys != read_list(a.usual) {
            self.changed.push((a.id.to_string(), keys));
        }
    }

    pub fn reset(&mut self, a: &Action) {
        self.changed.retain(|c| c.0 != a.id);
    }

    /// Nobody else has these keys from now on. What had them.
    fn free(&mut self, k: Chord) -> Option<String> {
        let mut had = None;
        for a in actions() {
            let mut keys = self.keys(a);
            if keys.contains(&k) {
                keys.retain(|x| *x != k);
                self.set(a, keys);
                had = Some(crate::i18n::tr(a.title).to_string());
            }
        }
        if let Some(i) = self.commands.iter().position(|c| c.0 == k) {
            had = Some(self.commands.remove(i).1);
        }
        had
    }

    /// These keys instead of the ones it had (None: no keys). What else had them.
    pub fn give(&mut self, a: &Action, k: Option<Chord>) -> Option<String> {
        if let Some(k) = k.filter(|k| self.keys(a).contains(k)) {
            self.set(a, vec![k]);
            return None;
        }
        let had = k.and_then(|k| self.free(k));
        self.set(a, k.into_iter().collect());
        had
    }

    pub fn add_command(&mut self, k: Chord, command: &str) -> Option<String> {
        let had = self.free(k);
        self.commands.push((k, command.trim().to_string()));
        had
    }

    /// What the hook has to know: keys with another meaning, and keys with none any more.
    fn table(&self) -> HashMap<Chord, Option<Hotkey>> {
        let mut t = HashMap::new();
        for a in actions().filter(|a| self.is_changed(a)) {
            for k in read_list(a.usual) {
                t.entry(k).or_insert(None);
            }
            for k in self.keys(a) {
                t.insert(k, Some(a.does));
            }
        }
        for (k, c) in &self.commands {
            t.insert(*k, Some(Hotkey::Run(kept(c))));
        }
        t
    }
}

/// Commands live as long as the shell (a key is a small, copied thing). Each once.
fn kept(c: &str) -> &'static str {
    static ALL: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut all = ALL.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(s) = all.iter().find(|s| **s == c) {
        return s;
    }
    let s: &'static str = Box::leak(c.to_string().into_boxed_str());
    all.push(s);
    s
}

// ------------------------------------------------------------------ the shell's side

static TABLE: RwLock<Option<HashMap<Chord, Option<Hotkey>>>> = RwLock::new(None);
static ANY: AtomicBool = AtomicBool::new(false);
static ALONE: AtomicU8 = AtomicU8::new(0);
static CAPS_KEY: AtomicU8 = AtomicU8::new(0);
static COMPOSE_KEY: AtomicU8 = AtomicU8::new(0);
/// Keys after the Compose key so far. (Only the hook's thread has it.)
static COMPOSING: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
/// The key the hook took, while it is held.
static HELD: AtomicU32 = AtomicU32::new(0);

pub fn reload() {
    let s = Shortcuts::load();
    let t = s.table();
    ANY.store(!t.is_empty(), Ordering::Relaxed);
    ALONE.store(s.alone as u8, Ordering::Relaxed);
    COMPOSE_KEY.store(COMPOSE[s.compose].2, Ordering::Relaxed);
    CAPS_KEY.store(CAPS[s.caps].2, Ordering::Relaxed);
    *TABLE.write().unwrap_or_else(|p| p.into_inner()) = Some(t);
}

/// The Windows key pressed alone.
pub fn alone() -> Option<Hotkey> {
    match ALONE.load(Ordering::Relaxed) {
        1 => Some(Hotkey::Overview),
        2 => Some(Hotkey::Cosmic(K::Library)),
        3 => None,
        _ => Some(Hotkey::Launcher),
    }
}

/// What becomes of a key.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fate {
    /// As usual.
    Usual,
    /// It was for the shell: it goes no further.
    Taken,
    /// The shell doesn't want it any more: it is for the program in front.
    Theirs,
}

/// What a key types, with Shift and AltGr as they are held.
unsafe fn letter(key: u32) -> Option<char> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, GetKeyboardLayout, MapVirtualKeyExW, ToUnicodeEx};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let layout = GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut()));
    let mut held = [0u8; 256];
    for k in [0x10, 0x11, 0x12] {
        held[k] = if GetAsyncKeyState(k as i32) < 0 { 0x80 } else { 0 };
    }
    held[0x14] = (GetKeyState(0x14) & 1) as u8;
    let mut out = [0u16; 8];
    // (4: without touching a dead key that waits for its letter.)
    let n = ToUnicodeEx(key, MapVirtualKeyExW(key, 0, layout), held.as_ptr(), out.as_mut_ptr(), 8, 4, layout);
    // (A dead key gives its mark, below zero.)
    char::decode_utf16(out.iter().copied().take(n.unsigned_abs() as usize)).next()?.ok().filter(|c| !c.is_control())
}

/// A key pressed after the Compose key.
fn composed(key: u32) {
    let mut c = COMPOSING.lock().unwrap_or_else(|p| p.into_inner());
    let Some(mut keys) = c.take() else { return };
    let Some(l) = (unsafe { letter(key) }) else { return }; // Esc and the like: never mind
    keys.push(l);
    match super::compose::make(&keys) {
        super::compose::Made::More => *c = Some(keys),
        super::compose::Made::Sign(s) => {
            drop(c);
            super::clip::type_text(&s);
        }
        super::compose::Made::Nothing => {}
    }
}

/// From the keyboard hook: a key went down or up.
pub fn take(key: u32, down: bool, typed: bool) -> Fate {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{keybd_event, GetAsyncKeyState, KEYEVENTF_KEYUP};
    let compose = COMPOSE_KEY.load(Ordering::Relaxed) as u32;
    if compose != 0 && typed {
        if key == compose {
            if !down {
                HELD.store(0, Ordering::Relaxed);
            } else if HELD.swap(key, Ordering::Relaxed) != key {
                // (Once more: never mind.)
                let mut c = COMPOSING.lock().unwrap_or_else(|p| p.into_inner());
                *c = if c.is_some() { None } else { Some(String::new()) };
            }
            return Fate::Taken;
        }
        let modifier = matches!(key, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0xA0..=0xA5);
        if down && !modifier && COMPOSING.lock().unwrap_or_else(|p| p.into_inner()).is_some() {
            HELD.store(key, Ordering::Relaxed);
            composed(key);
            return Fate::Taken;
        }
    }
    let caps = CAPS_KEY.load(Ordering::Relaxed);
    if key == 0x14 && caps != 0 && typed {
        if caps != 0xFF {
            unsafe { keybd_event(caps, 0, if down { 0 } else { KEYEVENTF_KEYUP }, 0) };
        }
        return Fate::Taken;
    }
    if !down {
        return if HELD.compare_exchange(key, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok() { Fate::Taken } else { Fate::Usual };
    }
    if !ANY.load(Ordering::Relaxed) || matches!(key, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5 | 0xE8) {
        return Fate::Usual;
    }
    let held = |k: i32| unsafe { GetAsyncKeyState(k) } < 0;
    let mods = [(0x12, ALT), (0x11, CTRL), (0x10, SHIFT), (0x5B, WIN), (0x5C, WIN)].iter().fold(0, |m, (k, b)| if held(*k) { m | b } else { m });
    // (Never waits: while the table is being changed the key is as usual.)
    let Ok(t) = TABLE.try_read() else { return Fate::Usual };
    let Some(does) = t.as_ref().and_then(|t| t.get(&Chord { mods, key })).copied() else { return Fate::Usual };
    drop(t);
    // (Alt+F1 and what has the Windows key is registered with Windows: that would still answer.)
    if does.is_none() && mods & WIN == 0 && (mods, key) != (ALT, 0x70) {
        return Fate::Theirs;
    }
    let again = HELD.swap(key, Ordering::Relaxed) == key;
    if mods & (WIN | ALT) != 0 && !again {
        // Windows mustn't think Alt or the Windows key was pressed alone.
        unsafe {
            keybd_event(0xE8, 0, 0, 0);
            keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
        }
    }
    if let Some(h) = does {
        let repeats = matches!(h, Hotkey::Zoom(_) | Hotkey::Cosmic(K::Focus(_) | K::Move(_)));
        if !again || repeats {
            super::win::hook_send(h);
        }
    }
    Fate::Taken
}

// ------------------------------------------------------------------ Settings' side

/// Keys as they are pressed, for Settings. None: given up (Esc, or nothing for ten seconds).
/// The keys go nowhere else meanwhile.
pub fn listen() -> std::sync::mpsc::Receiver<Option<Chord>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        *HEARD.lock().unwrap_or_else(|p| p.into_inner()) = None;
        MODS.store(0, Ordering::Relaxed);
        let hook = || SetWindowsHookExW(WH_KEYBOARD_LL, Some(listening), GetModuleHandleW(std::ptr::null()), 0);
        // The shell puts its own hook in front again now and then: this one too.
        let (mut h, mut n) = (hook(), 0);
        SetTimer(std::ptr::null_mut(), 0, 100, None);
        let mut msg: MSG = std::mem::zeroed();
        let heard = loop {
            if GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) <= 0 {
                break None;
            }
            if let Some(k) = HEARD.lock().unwrap_or_else(|p| p.into_inner()).take() {
                break k;
            }
            n += 1;
            if n > 100 {
                break None;
            }
            let old = h;
            h = hook();
            UnhookWindowsHookEx(old);
        };
        let _ = tx.send(heard);
        // (The keys are still held: their release shouldn't open anything.)
        std::thread::sleep(std::time::Duration::from_millis(50));
        UnhookWindowsHookEx(h);
    });
    rx
}

static HEARD: std::sync::Mutex<Option<Option<Chord>>> = std::sync::Mutex::new(None);
static MODS: AtomicU8 = AtomicU8::new(0);

unsafe extern "system" fn listening(code: i32, wp: usize, lp: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallNextHookEx, PostThreadMessageW, KBDLLHOOKSTRUCT};
    if code != 0 {
        return CallNextHookEx(std::ptr::null_mut(), code, wp, lp);
    }
    let k = (*(lp as *const KBDLLHOOKSTRUCT)).vkCode;
    let down = wp == 0x0100 || wp == 0x0104;
    // (The keys don't reach Windows: what is held is counted here.)
    let m = match k {
        0x12 | 0xA4 | 0xA5 => ALT,
        0x11 | 0xA2 | 0xA3 => CTRL,
        0x10 | 0xA0 | 0xA1 => SHIFT,
        0x5B | 0x5C => WIN,
        _ => 0,
    };
    if m != 0 {
        if down {
            MODS.fetch_or(m, Ordering::Relaxed);
        } else {
            MODS.fetch_and(!m, Ordering::Relaxed);
            // (One that was down before: let it go in Windows too.)
            return CallNextHookEx(std::ptr::null_mut(), code, wp, lp);
        }
    } else if down {
        let c = Chord { mods: MODS.load(Ordering::Relaxed), key: k };
        let said = if c == (Chord { mods: 0, key: 0x1B }) { Some(None) } else { c.usable().then_some(Some(c)) };
        if let Some(s) = said {
            *HEARD.lock().unwrap_or_else(|p| p.into_inner()) = Some(s);
            PostThreadMessageW(windows_sys::Win32::System::Threading::GetCurrentThreadId(), 0, 0, 0);
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_by_name() {
        for a in actions() {
            let keys = read_list(a.usual);
            assert_eq!(write_list(&keys).replace("Win+Alt+Shift", "").len(), a.usual.replace("Win+Alt+Shift", "").len(), "{}", a.id);
            assert_eq!(read_list(&write_list(&keys)), keys);
            assert!((!keys.is_empty() || ["minimize", "sticky"].contains(&a.id)) && keys.iter().all(|k| k.usable()), "{}", a.id);
        }
        // Each key does one thing.
        let all: Vec<Chord> = actions().flat_map(|a| read_list(a.usual)).collect();
        assert!(all.iter().enumerate().all(|(i, k)| !all[..i].contains(k)));
        assert_eq!(Chord::read("win+shift+f12"), Some(Chord { mods: WIN | SHIFT, key: 0x7B }));
        assert_eq!(Chord::read("Win+"), None);
        assert!(!Chord { mods: 0, key: 0x41 }.usable() && !Chord { mods: WIN, key: 0x4C }.usable());
    }

    #[test]
    fn changed_and_kept() {
        let find = |id: &str| actions().find(|a| a.id == id).unwrap();
        let (close, files) = (find("close"), find("files"));
        let f = Chord::read("Win+F").unwrap();
        let mut s = Shortcuts::default();
        // Files had it, and keeps its other one.
        assert!(s.give(close, Some(f)).is_some());
        assert_eq!(s.keys(close), [f]);
        assert_eq!(write_list(&s.keys(files)), "Win+E");
        s.add_command(Chord::read("Win+=").unwrap(), "calc.exe a=b");
        (s.alone, s.caps, s.compose) = (1, 2, 3);
        assert_eq!(Shortcuts::read(&s.write()), s);
        let t = s.table();
        assert_eq!(t[&Chord::read("Win+Q").unwrap()], None);
        assert_eq!(t[&f], Some(close.does));
        assert_eq!(t[&Chord::read("Win+=").unwrap()], Some(Hotkey::Run("calc.exe a=b")));
        // None, and back to the usual ones.
        s.give(close, None);
        assert!(s.keys(close).is_empty() && s.is_changed(close));
        s.reset(close);
        assert_eq!(write_list(&s.keys(close)), "Win+Q");
    }
}

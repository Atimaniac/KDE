//! What is particular to the terminal (%APPDATA%\delfin\terminal.ini): colour
//! schemes, profiles, its keys.

use crate::shell::keymap::{self, Chord, ALT, CTRL, SHIFT};
use std::path::{Path, PathBuf};

// ------------------------------------------------------------------ colours

#[derive(Clone, PartialEq, Debug)]
pub struct Scheme {
    pub name: String,
    pub text: u32,
    pub bg: u32,
    pub named: [u32; 16],
}

const fn s(text: u32, bg: u32, named: [u32; 16]) -> (u32, u32, [u32; 16]) {
    (text, bg, named)
}

/// Well-known ones (each by its own authors, all free to use).
const KNOWN: [(&str, (u32, u32, [u32; 16])); 8] = [
    ("Dracula", s(0xf8f8f2, 0x282a36, [0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2, 0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff])),
    ("Gruvbox Dark", s(0xebdbb2, 0x282828, [0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984, 0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2])),
    ("Gruvbox Light", s(0x3c3836, 0xfbf1c7, [0xfbf1c7, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0x7c6f64, 0x928374, 0x9d0006, 0x79740e, 0xb57614, 0x076678, 0x8f3f71, 0x427b58, 0x3c3836])),
    ("Nord", s(0xd8dee9, 0x2e3440, [0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0, 0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4])),
    ("One Half Dark", s(0xdcdfe4, 0x282c34, [0x282c34, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xdcdfe4, 0x5a6374, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xdcdfe4])),
    ("Solarized Dark", s(0x839496, 0x002b36, [0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x586e75, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3])),
    ("Solarized Light", s(0x657b83, 0xfdf6e3, [0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x586e75, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3])),
    ("Tango Dark", s(0xd3d7cf, 0x2e3436, [0x2e3436, 0xcc0000, 0x4e9a06, 0xc4a000, 0x3465a4, 0x75507b, 0x06989a, 0xd3d7cf, 0x555753, 0xef2929, 0x8ae234, 0xfce94f, 0x729fcf, 0xad7fa8, 0x34e2e2, 0xeeeeec])),
];

const NAMES: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];

fn dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("delfin"))
}

fn schemes_dir() -> Option<PathBuf> {
    dir().map(|d| d.join("terminal-colours"))
}

/// The file of a scheme of COSMIC's terminal (`.ron`).
pub fn read_scheme(text: &str) -> Option<Scheme> {
    // Names with their values, and which brackets they are in.
    let (mut inside, mut name) = (Vec::<String>::new(), String::new());
    let (mut word, mut last) = (String::new(), String::new());
    let (mut text_, mut bg, mut named) = (None, None, [None; 16]);
    let mut c = text.chars().peekable();
    while let Some(x) = c.next() {
        match x {
            '/' if c.peek() == Some(&'/') => while c.next().is_some_and(|x| x != '\n') {},
            '"' => {
                let v: String = c.by_ref().take_while(|x| *x != '"').collect();
                let colour = crate::palette::hex(&v);
                match (inside.last().map(String::as_str), last.as_str()) {
                    (Some(""), "name") => name = v,
                    (Some(""), "foreground") => text_ = colour,
                    (Some(""), "background") => bg = colour,
                    (Some(g @ ("normal" | "bright")), n) => {
                        if let Some(i) = NAMES.iter().position(|k| *k == n) {
                            named[i + if g == "bright" { 8 } else { 0 }] = colour;
                        }
                    }
                    _ => {}
                }
            }
            '(' => inside.push(std::mem::take(&mut last)),
            ')' => drop(inside.pop()),
            ':' => last = std::mem::take(&mut word),
            ',' => {
                word.clear();
                last.clear();
            }
            x if x.is_alphanumeric() || x == '_' => word.push(x),
            _ => {}
        }
    }
    let mut all = [0; 16];
    for i in 0..16 {
        // (Without bright ones: the same again.)
        all[i] = named[i].or(named[i % 8])?;
    }
    Some(Scheme { name: name.trim().chars().take(60).collect(), text: text_?, bg: bg?, named: all }).filter(|s| !s.name.is_empty())
}

pub fn schemes() -> Vec<Scheme> {
    let mut all: Vec<Scheme> = KNOWN.iter().map(|(n, c)| Scheme { name: n.to_string(), text: c.0, bg: c.1, named: c.2 }).collect();
    for e in schemes_dir().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().take(200) {
        if let Some(s) = std::fs::read_to_string(e.path()).ok().and_then(|t| read_scheme(&t)) {
            all.retain(|x| x.name != s.name);
            all.push(s);
        }
    }
    all.sort_by_key(|s| s.name.to_lowercase());
    all
}

/// Keep a scheme from a file. Its name.
pub fn import(p: &Path) -> Result<String, String> {
    let t = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
    let s = read_scheme(&t).ok_or_else(|| crate::i18n::tr("This isn't a colour scheme of COSMIC's terminal (.ron).").to_string())?;
    let d = schemes_dir().ok_or("no folder")?;
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let file: String = s.name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect();
    crate::config::write_whole(&d.join(format!("{file}.ron")), t.as_bytes()).map_err(|e| e.to_string())?;
    Ok(s.name)
}

/// When the file was written the last time.
pub fn changed() -> Option<std::time::SystemTime> {
    std::fs::metadata(Prefs::file()?).ok()?.modified().ok()
}

// ------------------------------------------------------------------ keys

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Copy,
    Paste,
    All,
    Find,
    Right,
    Down,
    Tab,
    Window,
    Close,
    Larger,
    Smaller,
    Usual,
    Next,
    Previous,
    /// Another pane, in this direction.
    Go(i32, i32),
    /// The tab to the left or right.
    Shift(i32),
    /// Pages up and down in what was.
    Page(i32),
    Whole,
    Full,
}

pub struct Bind {
    pub id: &'static str,
    pub title: &'static str,
    pub does: Do,
    pub usual: &'static str,
}

const fn b(id: &'static str, title: &'static str, does: Do, usual: &'static str) -> Bind {
    Bind { id, title, does, usual }
}

pub const BINDS: [Bind; 24] = [
    b("copy", "Copy", Do::Copy, "Ctrl+Shift+C"),
    b("paste", "Paste", Do::Paste, "Ctrl+Shift+V, Shift+Insert"),
    b("all", "Select All", Do::All, "Ctrl+Shift+A"),
    b("find", "Find…", Do::Find, "Ctrl+Shift+F"),
    b("tab", "New tab", Do::Tab, "Ctrl+Shift+T"),
    b("window", "New window", Do::Window, "Ctrl+Shift+N"),
    b("close", "Close", Do::Close, "Ctrl+Shift+W"),
    b("next", "Next tab", Do::Next, "Ctrl+Tab"),
    b("previous", "Previous tab", Do::Previous, "Ctrl+Shift+Tab"),
    b("tab_left", "Move tab left", Do::Shift(-1), "Ctrl+Shift+PgUp"),
    b("tab_right", "Move tab right", Do::Shift(1), "Ctrl+Shift+PgDn"),
    b("split_right", "Split to the right", Do::Right, "Ctrl+Shift+D"),
    b("split_down", "Split downwards", Do::Down, "Ctrl+Shift+R"),
    b("go_left", "Go to the pane on the left", Do::Go(-1, 0), "Ctrl+Shift+Left"),
    b("go_right", "Go to the pane on the right", Do::Go(1, 0), "Ctrl+Shift+Right"),
    b("go_up", "Go to the pane above", Do::Go(0, -1), "Ctrl+Shift+Up"),
    b("go_down", "Go to the pane below", Do::Go(0, 1), "Ctrl+Shift+Down"),
    b("whole", "Only this pane, or all of them", Do::Whole, "Ctrl+Shift+X"),
    b("full", "Full screen", Do::Full, "F11"),
    b("page_up", "A page back", Do::Page(-1), "Shift+PgUp"),
    b("page_down", "A page forward", Do::Page(1), "Shift+PgDn"),
    b("larger", "Larger text", Do::Larger, "Ctrl+=, Ctrl+Shift+=, Ctrl+Num+"),
    b("smaller", "Smaller text", Do::Smaller, "Ctrl+-, Ctrl+Num-"),
    b("size", "Usual size", Do::Usual, "Ctrl+0"),
];

/// The key that Slint calls `text`, as Windows counts keys.
pub fn chord(text: &str, ctrl: bool, shift: bool, alt: bool) -> Option<Chord> {
    use slint::platform::Key;
    let c = text.chars().next()?;
    const SPECIAL: [(Key, u32); 26] = [
        (Key::LeftArrow, 0x25), (Key::UpArrow, 0x26), (Key::RightArrow, 0x27), (Key::DownArrow, 0x28), (Key::Tab, 0x09), (Key::Backtab, 0x09), (Key::Return, 0x0D),
        (Key::Home, 0x24), (Key::End, 0x23), (Key::PageUp, 0x21), (Key::PageDown, 0x22), (Key::Insert, 0x2D), (Key::Delete, 0x2E), (Key::Backspace, 0x08),
        (Key::F1, 0x70), (Key::F2, 0x71), (Key::F3, 0x72), (Key::F4, 0x73), (Key::F5, 0x74), (Key::F6, 0x75), (Key::F7, 0x76), (Key::F8, 0x77), (Key::F9, 0x78), (Key::F10, 0x79), (Key::F11, 0x7A), (Key::F12, 0x7B),
    ];
    let key = match SPECIAL.iter().find(|k| char::from(k.0) == c) {
        Some(k) => k.1,
        None if c.is_ascii_alphanumeric() => c.to_ascii_uppercase() as u32,
        None if c == '+' && !shift => 0x6B,
        None => {
            let mut b = [0; 2];
            let u = c.encode_utf16(&mut b);
            let v = if u.len() == 1 { unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::VkKeyScanW(u[0]) } } else { -1 };
            if v == -1 {
                return None;
            }
            (v & 0xff) as u32
        }
    };
    Some(Chord { mods: if ctrl { CTRL } else { 0 } | if shift || c == char::from(Key::Backtab) { SHIFT } else { 0 } | if alt { ALT } else { 0 }, key })
}

// ------------------------------------------------------------------ all of it

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Profile {
    pub name: String,
    pub command: String,
    pub folder: String,
    pub scheme: String,
    /// It stays when its program has ended.
    pub hold: bool,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Prefs {
    /// The scheme in the light mode and in the dark one ("": the colours of the theme).
    pub schemes: [String; 2],
    pub profiles: Vec<Profile>,
    /// Only what isn't as usual.
    keys: Vec<(String, Vec<Chord>)>,
}

impl Prefs {
    fn file() -> Option<PathBuf> {
        dir().map(|d| d.join("terminal.ini"))
    }

    pub fn load() -> Prefs {
        Self::file().and_then(|f| std::fs::read_to_string(f).ok()).map_or_else(Default::default, |t| Self::read(&t))
    }

    pub fn change(f: impl FnOnce(&mut Prefs)) -> Prefs {
        let mut p = Self::load();
        f(&mut p);
        if let Some(file) = Self::file() {
            if let Some(d) = file.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = crate::config::write_whole(&file, p.write().as_bytes());
        }
        p
    }

    fn read(t: &str) -> Prefs {
        let mut p = Prefs::default();
        for l in t.lines() {
            if let Some(n) = l.strip_prefix('[').and_then(|l| l.trim_end().strip_suffix(']')) {
                p.profiles.push(Profile { name: n.to_string(), ..Default::default() });
                continue;
            }
            let Some((k, v)) = l.split_once('=') else { continue };
            match (k, p.profiles.last_mut()) {
                ("command", Some(x)) => x.command = v.into(),
                ("folder", Some(x)) => x.folder = v.into(),
                ("scheme", Some(x)) => x.scheme = v.into(),
                ("hold", Some(x)) => x.hold = v == "1",
                ("light", None) => p.schemes[0] = v.into(),
                ("dark", None) => p.schemes[1] = v.into(),
                (k, None) => {
                    if let Some(b) = k.strip_prefix("key_").and_then(|k| BINDS.iter().find(|b| b.id == k)) {
                        p.keys.push((b.id.into(), keymap::read_list(v)));
                    }
                }
                _ => {}
            }
        }
        p
    }

    fn write(&self) -> String {
        let line = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
        let mut t = format!("light={}\ndark={}\n", line(&self.schemes[0]), line(&self.schemes[1]));
        self.keys.iter().for_each(|(k, v)| t += &format!("key_{k}={}\n", keymap::write_list(v)));
        for p in &self.profiles {
            t += &format!("[{}]\ncommand={}\nfolder={}\nscheme={}\nhold={}\n", line(&p.name).replace(']', ")"), line(&p.command), line(&p.folder), line(&p.scheme), p.hold as u8);
        }
        t
    }

    pub fn keys(&self, b: &Bind) -> Vec<Chord> {
        self.keys.iter().find(|k| k.0 == b.id).map_or_else(|| keymap::read_list(b.usual), |k| k.1.clone())
    }

    pub fn is_changed(&self, b: &Bind) -> bool {
        self.keys.iter().any(|k| k.0 == b.id)
    }

    pub fn reset(&mut self, b: &Bind) {
        self.keys.retain(|k| k.0 != b.id);
    }

    /// Only this key from now on, or none. What had it until now loses it.
    pub fn give(&mut self, b: &Bind, key: Option<Chord>) -> Option<&'static str> {
        let had = key.and_then(|k| BINDS.iter().find(|o| o.id != b.id && self.keys(o).contains(&k)));
        if let (Some(h), Some(k)) = (had, key) {
            let left: Vec<Chord> = self.keys(h).into_iter().filter(|x| *x != k).collect();
            self.reset(h);
            self.keys.push((h.id.into(), left));
        }
        self.reset(b);
        self.keys.push((b.id.into(), key.into_iter().collect()));
        had.map(|h| h.title)
    }

    pub fn does(&self, k: Chord) -> Option<Do> {
        BINDS.iter().find(|b| self.keys(b).contains(&k)).map(|b| b.does)
    }

    /// For a menu.
    pub fn shown(&self, d: Do) -> String {
        BINDS.iter().find(|b| b.does == d).and_then(|b| self.keys(b).first().map(|k| k.write())).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_and_read() {
        let mut p = Prefs { schemes: ["".into(), "Nord".into()], ..Default::default() };
        p.profiles.push(Profile { name: "Serwer [1]".into(), command: "ssh a@b".into(), folder: r"C:\".into(), scheme: "Dracula".into(), hold: true });
        let k = Chord::read("Ctrl+Shift+C").unwrap();
        assert_eq!(p.does(k), Some(Do::Copy));
        assert_eq!(p.give(&BINDS[1], Some(k)), Some("Copy"));
        assert_eq!((p.does(k), p.keys(&BINDS[0]).len()), (Some(Do::Paste), 0));
        p.profiles[0].name = "Serwer [1)".into();
        assert_eq!(Prefs::read(&p.write()), p);
        p.reset(&BINDS[0]);
        assert!(!p.is_changed(&BINDS[0]));
    }

    #[test]
    fn keys_of_slint() {
        use slint::platform::Key;
        let s = |k: Key| String::from(char::from(k));
        let p = Prefs::default();
        assert_eq!(p.does(chord("c", true, true, false).unwrap()), Some(Do::Copy));
        assert_eq!(p.does(chord("C", true, true, false).unwrap()), Some(Do::Copy));
        assert_eq!(p.does(chord("c", true, false, false).unwrap()), None);
        assert_eq!(p.does(chord(&s(Key::Backtab), true, false, false).unwrap()), Some(Do::Previous));
        assert_eq!(p.does(chord(&s(Key::PageUp), false, true, false).unwrap()), Some(Do::Page(-1)));
        assert_eq!(p.does(chord("0", true, false, false).unwrap()), Some(Do::Usual));
        let all: Vec<Chord> = BINDS.iter().flat_map(|b| keymap::read_list(b.usual)).collect();
        assert!(all.iter().enumerate().all(|(i, k)| !all[..i].contains(k)), "each key once");
        assert!(BINDS.iter().all(|b| !keymap::read_list(b.usual).is_empty()));
    }

    #[test]
    fn a_scheme_of_cosmic() {
        let part = |n: &str, c: &str| format!("{n}: ({}),\n", NAMES.map(|k| format!("{k}: \"{c}\",")).join("\n"));
        let t = format!("(\n name: \"My one\",\n foreground: \"#eeeeee\", // text\n background: \"#101010\",\n cursor: \"#ffffff\",\n {}{}{})", part("normal", "#112233"), part("bright", "#445566"), part("dim", "#000000"));
        let s = read_scheme(&t).unwrap();
        assert_eq!((s.name.as_str(), s.text, s.bg, s.named[1], s.named[9]), ("My one", 0xeeeeee, 0x101010, 0x112233, 0x445566));
        assert!(read_scheme("(name: \"x\")").is_none() && read_scheme("").is_none());
    }
}

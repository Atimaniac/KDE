//! Accessibility, notifications and default apps.

use super::rows::{Ev, Rows};
use super::{ico, sys, Page, Settings};
use crate::i18n::{tr, trf};
use crate::shell::access;
use crate::ui::SetRow;
use std::path::PathBuf;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
use winreg::RegKey;

fn user(path: &str) -> Option<RegKey> {
    RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(path, KEY_READ).ok()
}

fn set_number(path: &str, name: &str, v: u32) -> bool {
    RegKey::predef(HKEY_CURRENT_USER).create_subkey_with_flags(path, KEY_SET_VALUE).and_then(|k| k.0.set_value(name, &v)).is_ok()
}

fn number(path: &str, name: &str) -> Option<u32> {
    user(path)?.get_value(name).ok()
}

// ------------------------------------------------------------------ what Windows knows

const CURSORS: &str = r"Control Panel\Cursors";
const ACCESS: &str = r"Software\Microsoft\Accessibility";
const AUDIO: &str = r"Software\Microsoft\Multimedia\Audio";
const NOTICES: &str = r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";

/// 1 (as usual) to 8.
fn pointer_size() -> u32 {
    number(ACCESS, "CursorSize").unwrap_or(1).clamp(1, 8)
}

fn set_pointer_size(n: u32) {
    let px = 32 + (n - 1) * 16;
    set_number(ACCESS, "CursorSize", n);
    set_number(CURSORS, "CursorBaseSize", px);
    // (What Windows' own settings call; it isn't written down anywhere.)
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(0x2029 /* SPI_SETCURSORSIZE */, 0, px as usize as *mut _, 1) };
}

/// A flag of one of Windows' helps for the keyboard.
fn help(get: u32, size: usize) -> Option<Vec<u32>> {
    let mut v = vec![0u32; size];
    v[0] = (size * 4) as u32;
    (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(get, v[0], v.as_mut_ptr() as _, 0) } != 0).then_some(v)
}

fn set_help(get: u32, size: usize, on: bool) {
    if let Some(mut v) = help(get, size) {
        v[1] = if on { v[1] | 1 } else { v[1] & !1 };
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(get + 1, v[0], v.as_mut_ptr() as _, 0x1 | 0x2) };
    }
}

/// Programs that have shown notifications: their number there, a name, whether they may.
pub fn senders() -> Vec<(String, String, bool)> {
    let Some(k) = user(NOTICES) else { return Vec::new() };
    let mut all: Vec<(String, String, bool)> = k
        .enum_keys()
        .filter_map(Result::ok)
        .filter(|id| !id.starts_with("Windows.System") && !id.starts_with("MicrosoftWindows"))
        .map(|id| {
            let on = k.open_subkey_with_flags(&id, KEY_READ).ok().and_then(|s| s.get_value::<u32, _>("Enabled").ok()) != Some(0);
            (id.clone(), sender_name(&id), on)
        })
        .collect();
    all.sort_by_key(|a| a.1.to_lowercase());
    all
}

/// "Claude_pzs8sxrjxfjjc!Claude" → "Claude"; "com.squirrel.Discord.Discord" → "Discord".
fn sender_name(id: &str) -> String {
    let registered = ["Software\\Classes\\AppUserModelId\\"].iter().find_map(|p| user(&format!("{p}{id}"))?.get_value::<String, _>("DisplayName").ok());
    if let Some(n) = registered.filter(|n| !n.is_empty() && !n.starts_with("ms-resource:") && !n.starts_with('@')) {
        return n;
    }
    let (family, app) = id.split_once('!').unwrap_or((id, ""));
    let n = if app.is_empty() || app.eq_ignore_ascii_case("app") { family.split('_').next().unwrap_or(family) } else { app };
    let n = n.rsplit(['\\', '/']).next().unwrap_or(n);
    let n = n.strip_suffix(".exe").unwrap_or(n);
    n.rsplit('.').find(|p| !p.is_empty() && !p.chars().all(|c| c.is_ascii_digit())).unwrap_or(n).to_string()
}

/// What opens a kind of file or address now: its name.
fn opens(what: &str) -> Option<String> {
    use windows_sys::Win32::UI::Shell::{AssocQueryStringW, ASSOCSTR_FRIENDLYAPPNAME};
    let w = crate::shell::win::wide(what);
    let (mut buf, mut n) = ([0u16; 260], 260u32);
    let hr = unsafe { AssocQueryStringW(0, ASSOCSTR_FRIENDLYAPPNAME, w.as_ptr(), std::ptr::null(), buf.as_mut_ptr(), &mut n) };
    (hr >= 0 && n > 1).then(|| String::from_utf16_lossy(&buf[..(n as usize).min(260)]).trim_end_matches('\0').to_string()).filter(|s| !s.is_empty())
}

/// What one uses for what; of files the ending that is asked about.
const KINDS: [(&str, &str, &str); 8] = [
    ("Web browser", "https", ico::GLOBE),
    ("Mail", "mailto", ico::LIST),
    ("Music", ".mp3", ico::SPEAKER),
    ("Video", ".mp4", ico::START),
    ("Photos", ".jpg", ico::IMAGE),
    ("Text files", ".txt", ico::LANGUAGE),
    ("PDF", ".pdf", ico::LIST),
    ("Archives", ".zip", ico::FOLDER),
];

/// Windows lets only its own window change it: that one, for this ending.
fn choose(owner: isize, ending: &str) {
    use windows_sys::Win32::UI::Shell::{SHOpenWithDialog, OPENASINFO};
    let name = crate::shell::win::wide(ending);
    let info = OPENASINFO { pcszFile: name.as_ptr(), pcszClass: std::ptr::null(), oaifInFlags: 0x1 | 0x2 | 0x8 /* ALLOW_REGISTRATION | REGISTER_EXT | FORCE_REGISTRATION */ };
    unsafe { SHOpenWithDialog(owner as _, &info) };
}

#[derive(Default)]
pub struct Ease {
    reader: bool,
    contrast: bool,
    senders: Vec<(String, String, bool)>,
    defaults: Vec<Option<String>>,
}

impl Settings {
    /// Before a page of these is shown.
    pub(super) fn read_ease(&mut self, page: Page) {
        match page {
            Page::Access => (self.ease.reader, self.ease.contrast) = (access::reader(), access::contrast()),
            Page::Notices => self.ease.senders = senders(),
            Page::Defaults => self.ease.defaults = KINDS.iter().map(|k| opens(k.1)).collect(),
            _ => {}
        }
    }

    pub(super) fn access_page(&mut self, b: &mut Rows) {
        let p = self.cached.panel.clone();
        b.section(tr("Vision"));
        b.switch(ico::SPEAKER, tr("Screen reader"), tr("Windows' Narrator reads what is on the screen (Win+Alt+S)"), self.ease.reader, |s, on| {
            s.ease.reader = on;
            std::thread::spawn(move || access::set_reader(on));
        });
        b.switch(ico::MONITOR, tr("Magnifier from the start"), tr("Win+= and Win+- or the wheel with the Windows key held change the size at any time"), p.lens, |s, on| s.change_panel(|p| p.lens = on));
        b.switch(ico::CONTRAST, tr("High contrast"), tr("Few, clear colours in all programs"), self.ease.contrast, |s, on| {
            s.ease.contrast = on;
            std::thread::spawn(move || access::set_contrast(on));
        });
        let filters = ["None", "Invert colors", "Shades of grey", "Green weakness (deuteranopia)", "Red weakness (protanopia)", "Blue weakness (tritanopia)"].map(|f| tr(f).to_string()).to_vec();
        b.choice(ico::CONTRAST, tr("Colour filter"), tr("For the whole screen"), filters, p.effect as usize, true, |s, i| s.change_panel(|p| p.effect = i as u8));
        b.switch(ico::MOUSE, tr("Shake the pointer to find it"), tr("Move the mouse quickly to and fro: the pointer becomes large for a moment"), p.shake, |s, on| s.change_panel(|p| p.shake = on));
        b.slider(ico::MOUSE, tr("Pointer size"), "", pointer_size() as i32, (1, 8), "", |_, v, last| {
            if last {
                set_pointer_size(v.clamp(1, 8) as u32);
            }
        });
        b.switch(ico::MOUSE, tr("Hide the pointer in full screen"), tr("Over films and games, when it has rested for three seconds"), p.hide_pointer, |s, on| s.change_panel(|p| p.hide_pointer = on));

        b.section(tr("Hearing"));
        b.switch(ico::SPEAKER, tr("Mono sound"), tr("Left and right sound the same. From the next sign-in on"), number(AUDIO, "AccessibilityMonoMixState") == Some(1), |s, on| {
            if !set_number(AUDIO, "AccessibilityMonoMixState", on as u32) {
                s.say(tr("The setting could not be changed."), true);
            }
        });

        b.section(tr("Mobility"));
        b.button(ico::KEYBOARD, tr("On-screen keyboard"), tr("Types into the window in front. Its button can be put on the panel, too"), tr("Open"), true, false, |_| super::spawn_self(&["--osk"]));
        // (SPI_GETSTICKYKEYS, SPI_GETFILTERKEYS)
        for (get, size, title, sub) in [
            (0x003A, 2, tr("Sticky keys"), tr("Shift, Ctrl, Alt and the Windows key one after the other instead of together")),
            (0x0032, 6, tr("Filter keys"), tr("Keys that are touched only briefly, or repeat, are left out")),
        ] {
            b.switch(ico::KEYBOARD, title, sub, help(get, size).is_some_and(|v| v[1] & 1 != 0), move |_, on| set_help(get, size, on));
        }
        b.link(ico::KEYBOARD, tr("Keyboard shortcuts"), "", |s| s.go(Page::Shortcuts));
    }

    pub(super) fn notices_page(&mut self, b: &mut Rows) {
        let p = self.cached.panel.clone();
        b.switch(ico::INFO, tr("Do not disturb"), tr("Notifications are kept, but don't come up"), p.dnd, |s, on| s.change_panel(|p| p.dnd = on));
        b.switch(ico::MONITOR, tr("Also in full screen"), tr("Over films and games, too. Otherwise they wait"), p.toast_full, |s, on| s.change_panel(|p| p.toast_full = on));
        let places = ["Top, in the middle", "Top right", "Top left", "Bottom right", "Bottom left"].map(|t| tr(t).to_string()).to_vec();
        b.choice(ico::SLIDERS, tr("Where they come up"), "", places, p.toast_at as usize, true, |s, i| s.change_panel(|p| p.toast_at = i as u8));
        b.slider(ico::CLOCK, tr("How long they stay"), "", p.toast_time as i32, (2, 30), " s", |s, v, last| {
            if last {
                s.change_panel(|p| p.toast_time = v as u8);
            }
        });
        b.slider(ico::LIST, tr("How many at once"), "", p.toast_many as i32, (1, 6), "", |s, v, last| {
            if last {
                s.change_panel(|p| p.toast_many = v as u8);
            }
        });
        b.section(tr("Programs"));
        if self.ease.senders.is_empty() {
            b.text(tr("No program has shown a notification yet."), false);
        }
        for (i, (id, name, on)) in self.ease.senders.clone().into_iter().enumerate() {
            let sub = if id == name { String::new() } else { id.clone() };
            b.switch(ico::APPS, &name, &sub, on, move |s, on| {
                if set_number(&format!("{NOTICES}\\{id}"), "Enabled", on as u32) {
                    if let Some(x) = s.ease.senders.get_mut(i) {
                        x.2 = on;
                    }
                } else {
                    s.say(tr("The setting could not be changed."), true);
                }
            });
        }
    }

    pub(super) fn defaults_page(&mut self, b: &mut Rows) {
        b.text(tr("Windows itself keeps these. Of files its window for choosing comes up; of the browser and mail its settings."), false);
        for (i, (title, what, icon)) in KINDS.into_iter().enumerate() {
            let now = self.ease.defaults.get(i).cloned().flatten();
            let sub = now.map_or_else(|| tr("Not chosen yet").to_string(), |n| if what.starts_with('.') { format!("{n}  ·  {what}") } else { n });
            b.button(icon, tr(title), &sub, tr("Change"), true, false, move |s| {
                if what.starts_with('.') {
                    choose(s.hwnd, what);
                    s.read_ease(Page::Defaults);
                } else {
                    sys::start("ms-settings:defaultapps");
                }
            });
        }
        let r = SetRow {
            kind: 6,
            title: tr("Another kind of file, such as .svg").into(),
            value_text: self.more.field("ending").into(),
            button: tr("Choose…").into(),
            enabled: ending(&self.more.field("ending")).is_some(),
            ..Default::default()
        };
        b.push(r, |s, e| match e {
            Ev::Text(t) => drop(s.more.form.insert("ending", t)),
            Ev::Button | Ev::Enter(_) => {
                if let Some(x) = ending(&s.more.field("ending")) {
                    choose(s.hwnd, &x);
                }
            }
            _ => {}
        });
        b.section(tr("Of Delfin"));
        let own = self.cached.look.own_viewers;
        b.switch(ico::DELFIN, tr("Open pictures, texts and archives in Delfin"), tr("From the file manager and the desktop"), own, |s, on| s.change_look(|c| c.own_viewers = on));
        b.switch(ico::TERMINAL, tr("Delfin's own terminal"), "", self.cached.look.own_terminal, |s, on| s.change_look(|c| c.own_terminal = on));
        b.text(&trf("The file manager: {}", &[&tr("menu of the file manager › Open folders in Delfin by default")]), false);
    }
}

/// "svg", "*.SVG" → ".svg"
fn ending(t: &str) -> Option<String> {
    let t = t.trim().trim_start_matches('*').trim_start_matches('.').to_lowercase();
    (!t.is_empty() && t.len() <= 20 && t.chars().all(|c| c.is_alphanumeric() || "-_+".contains(c))).then(|| format!(".{t}"))
}

/// The graphics cards of this PC by name (the same twice counts twice).
pub fn graphics_cards() -> Vec<String> {
    let k = RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey_with_flags(r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}", KEY_READ);
    let Ok(k) = k else { return Vec::new() };
    k.enum_keys()
        .filter_map(Result::ok)
        .filter(|n| n.len() == 4)
        .filter_map(|n| {
            let s = k.open_subkey_with_flags(n, KEY_READ).ok()?;
            // (A real one has memory written down, a virtual one of a remote desktop has none.)
            s.get_raw_value("HardwareInformation.qwMemorySize").or_else(|_| s.get_raw_value("HardwareInformation.MemorySize")).ok()?;
            s.get_value::<String, _>("DriverDesc").ok()
        })
        .collect()
}

/// Is there a choice at all?
pub fn has_two_cards() -> bool {
    static N: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *N.get_or_init(|| graphics_cards().len() > 1)
}

/// What a menu offers for this program: what it says, and the card it would get then.
pub fn card_entry(program: &std::path::Path) -> Option<(&'static str, PathBuf, u8)> {
    if !has_two_cards() {
        return None;
    }
    let lnk = program.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
    let exe = if lnk { crate::shell::startmenu::shortcut_info(program)?.1? } else { program.to_path_buf() };
    if !exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        return None;
    }
    Some(if card_of(&exe.to_string_lossy()) == 2 { (tr("Let Windows choose the graphics card"), exe, 0) } else { (tr("Always use the fast graphics card"), exe, 2) })
}

const GPU: &str = r"Software\Microsoft\DirectX\UserGpuPreferences";

/// Which card a program gets: 0 Windows decides, 1 the one that saves power, 2 the fast one.
pub fn card_of(exe: &str) -> u8 {
    user(GPU).and_then(|k| k.get_value::<String, _>(exe).ok()).and_then(|v| v.split(';').find_map(|p| p.trim().strip_prefix("GpuPreference=")?.parse().ok())).filter(|n| *n < 3).unwrap_or(0)
}

pub fn set_card(exe: &std::path::Path, which: u8) -> bool {
    let exe: PathBuf = exe.into();
    let Ok((k, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(GPU) else { return false };
    let name = exe.to_string_lossy().into_owned();
    // (There may be more in it: those stay.)
    let old: String = k.get_value(&name).unwrap_or_default();
    let mut parts: Vec<String> = old.split(';').map(str::trim).filter(|p| !p.is_empty() && !p.starts_with("GpuPreference=")).map(String::from).collect();
    if which > 0 {
        parts.push(format!("GpuPreference={which}"));
    }
    if parts.is_empty() {
        let _ = k.delete_value(&name);
        return true;
    }
    k.set_value(&name, &(parts.join(";") + ";")).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_senders() {
        for (id, name) in [("Claude_pzs8sxrjxfjjc!Claude", "Claude"), ("com.squirrel.Discord.Discord", "Discord"), ("Microsoft.Paint_8wekyb3d8bbwe!App", "Paint"), ("{6D809377-6AF0}\\Foo\\foo bar.exe", "foo bar"), ("Chrome", "Chrome"), ("", "")] {
            assert_eq!(sender_name(id), name, "{id}");
        }
    }

    #[test]
    fn endings() {
        assert_eq!((ending(" *.SVG"), ending("7z"), ending(".a b"), ending("")), (Some(".svg".into()), Some(".7z".into()), None, None));
    }

    #[test]
    fn a_card_for_a_program() {
        let p = std::path::Path::new(r"C:\delfin test\x.exe");
        assert!(set_card(p, 2));
        assert_eq!(card_of(&p.to_string_lossy()), 2);
        assert!(set_card(p, 0));
        assert_eq!(card_of(&p.to_string_lossy()), 0);
    }
}

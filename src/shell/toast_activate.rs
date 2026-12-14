//! Clicking a notification, and its buttons ("Reply", "Mark as read", "Open").
//!
//! `UserNotificationListener` (see `notify.rs`) hands out a toast's text but
//! not what clicking it should do. Windows keeps the whole toast (its XML:
//! the `launch` arguments and the `<action>` buttons) in the user's
//! notification database, so that is read here, by the toast's id.
//!
//! Activating works the way Windows does it:
//! * `activationType="protocol"`: open the link (`https:`, `mailto:`, an app's own scheme);
//! * desktop apps register a COM "toast activator" (in their Start Menu
//!   shortcut or under `AppUserModelId`): call it with the arguments;
//! * Store apps without one: start the app.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use windows::core::{GUID, HSTRING};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_LOCAL_SERVER};
use windows::Win32::UI::Notifications::INotificationActivationCallback;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Foreground,
    Background,
    Protocol,
}

#[derive(Clone, Debug, Default)]
pub struct ToastAction {
    pub label: String,
    pub args: String,
    pub kind: Kind,
}

#[derive(Clone, Debug, Default)]
pub struct Details {
    pub launch: String,
    pub kind: Kind,
    pub actions: Vec<ToastAction>,
}

fn database() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join(r"Microsoft\Windows\Notifications\wpndatabase.db"))
}

/// What clicking toast `id` does, and its buttons.
pub fn details(id: u32) -> Option<Details> {
    use rusqlite::{Connection, OpenFlags};
    let db = Connection::open_with_flags(database()?, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
    let _ = db.busy_timeout(std::time::Duration::from_millis(300));
    let payload: Vec<u8> = db
        .query_row("SELECT Payload FROM Notification WHERE Id = ?1", [id as i64], |r| r.get(0))
        .ok()?;
    Some(parse(&String::from_utf8_lossy(&payload)))
}

// ---------------------------------------------------------------- the XML

fn unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The value of `name="…"` in one tag.
fn attr(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(i) = rest.find(name) {
        let before_ok = i == 0 || rest.as_bytes()[i - 1].is_ascii_whitespace();
        let after = rest[i + name.len()..].trim_start();
        if before_ok {
            if let Some(v) = after.strip_prefix('=') {
                let v = v.trim_start();
                let q = v.chars().next()?;
                if q == '"' || q == '\'' {
                    let end = v[1..].find(q)? + 1;
                    return Some(unescape(&v[1..end]));
                }
            }
        }
        rest = &rest[i + name.len()..];
    }
    None
}

fn kind_of(tag: &str) -> Kind {
    match attr(tag, "activationType").as_deref() {
        Some("protocol") => Kind::Protocol,
        Some("background") => Kind::Background,
        _ => Kind::Foreground,
    }
}

/// Every `<name …>` tag in the document.
fn tags<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<{name}");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        // `<toast` must not match `<toastx`.
        if after.starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/') {
            if let Some(end) = after.find('>') {
                out.push(&after[..end]);
                rest = &after[end..];
                continue;
            }
        }
        rest = after;
    }
    out
}

pub fn parse(xml: &str) -> Details {
    let toast = tags(xml, "toast").into_iter().next().unwrap_or_default();
    let actions = tags(xml, "action")
        .into_iter()
        // Context-menu entries belong to Windows' own menu; system actions ("dismiss", "snooze") are Windows' too.
        .filter(|t| attr(t, "placement").as_deref() != Some("contextMenu"))
        .filter(|t| attr(t, "activationType").as_deref() != Some("system"))
        .filter_map(|t| {
            let label = attr(t, "content")?;
            (!label.is_empty()).then(|| ToastAction { label, args: attr(t, "arguments").unwrap_or_default(), kind: kind_of(t) })
        })
        .take(5)
        .collect();
    Details { launch: attr(toast, "launch").unwrap_or_default(), kind: kind_of(toast), actions }
}

// ---------------------------------------------------------------- activating

static ACTIVATORS: Mutex<Option<HashMap<String, Option<GUID>>>> = Mutex::new(None);

/// The COM toast activator an app registered, if any.
fn activator(aumid: &str) -> Option<GUID> {
    let mut cache = ACTIVATORS.lock().unwrap_or_else(|p| p.into_inner());
    let map = cache.get_or_insert_with(HashMap::new);
    if let Some(v) = map.get(aumid) {
        return *v;
    }
    let found = from_registry(aumid).or_else(|| from_shortcuts(aumid));
    map.insert(aumid.to_string(), found);
    found
}

fn parse_guid(s: &str) -> Option<GUID> {
    let s = s.trim().trim_start_matches('{').trim_end_matches('}');
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    (hex.len() == 32).then(|| u128::from_str_radix(&hex, 16).ok().map(GUID::from_u128)).flatten()
}

fn from_registry(aumid: &str) -> Option<GUID> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let path = format!(r"Software\Classes\AppUserModelId\{aumid}");
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(|root| {
        let k = winreg::RegKey::predef(root).open_subkey(&path).ok()?;
        parse_guid(&k.get_value::<String, _>("CustomActivator").ok()?)
    })
}

/// Start Menu shortcuts carry the app's id and its activator's CLSID.
fn from_shortcuts(aumid: &str) -> Option<GUID> {
    use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_AppUserModel_ToastActivatorCLSID};
    use windows::Win32::System::Com::StructuredStorage::{PropVariantToGUID, PropVariantToStringAlloc};
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreFromParsingName, GPS_DEFAULT};

    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = dirs::config_dir() {
        dirs.push(d.join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(pd) = std::env::var("ProgramData") {
        dirs.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    let mut stack = dirs;
    let mut seen = 0;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                continue;
            }
            seen += 1;
            if seen > 2000 {
                return None;
            }
            unsafe {
                let store: windows::core::Result<IPropertyStore> =
                    SHGetPropertyStoreFromParsingName(&HSTRING::from(p.as_os_str()), None::<&windows::Win32::System::Com::IBindCtx>, GPS_DEFAULT);
                let Ok(store) = store else { continue };
                let Ok(id) = store.GetValue(&PKEY_AppUserModel_ID) else { continue };
                let Ok(id) = PropVariantToStringAlloc(&id) else { continue };
                let id_str = id.to_string().unwrap_or_default();
                windows::Win32::System::Com::CoTaskMemFree(Some(id.0 as _));
                if !id_str.eq_ignore_ascii_case(aumid) {
                    continue;
                }
                let Ok(v) = store.GetValue(&PKEY_AppUserModel_ToastActivatorCLSID) else { return None };
                return PropVariantToGUID(&v).ok().filter(|g| *g != GUID::zeroed());
            }
        }
    }
    None
}

/// Do what clicking the toast (or one of its buttons) does. False when
/// there was no way to reach the app.
pub fn activate(aumid: &str, args: &str, kind: Kind) -> bool {
    if kind == Kind::Protocol && !args.is_empty() {
        super::win::shell_open(args);
        return true;
    }
    if aumid.is_empty() {
        return false;
    }
    if let Some(clsid) = activator(aumid) {
        unsafe {
            // Let the app bring its window to the front.
            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX /* ASFW_ANY */);
            if let Ok(cb) = CoCreateInstance::<_, INotificationActivationCallback>(&clsid, None, CLSCTX_LOCAL_SERVER) {
                if cb.Activate(&HSTRING::from(aumid), &HSTRING::from(args), &[]).is_ok() {
                    return true;
                }
            }
        }
    }
    if aumid.contains('!') {
        return super::win::activate_packaged(aumid);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_launch_and_actions() {
        let xml = r#"<toast launch="action=open&amp;id=5" activationType="foreground"><visual/><actions>
            <input id="r" type="text"/>
            <action content="Reply" arguments="reply&amp;id=5" activationType="background" hint-inputId="r"/>
            <action content="Open site" arguments="https://example.com" activationType="protocol"/>
            <action content="Dismiss" arguments="dismiss" activationType="system"/>
            <action content="Settings" arguments="s" placement="contextMenu"/>
        </actions></toast>"#;
        let d = parse(xml);
        assert_eq!(d.launch, "action=open&id=5");
        assert_eq!(d.kind, Kind::Foreground);
        assert_eq!(d.actions.len(), 2);
        assert_eq!(d.actions[0].label, "Reply");
        assert_eq!(d.actions[0].kind, Kind::Background);
        assert_eq!(d.actions[1].kind, Kind::Protocol);
        assert_eq!(d.actions[1].args, "https://example.com");
    }

    #[test]
    fn guid_from_registry_text() {
        assert!(parse_guid("{01234567-89AB-CDEF-0123-456789ABCDEF}").is_some());
        assert!(parse_guid("nope").is_none());
    }
}

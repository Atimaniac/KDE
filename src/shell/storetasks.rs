//! Store apps that start at sign-in. They aren't in the Run keys: each app
//! names its tasks in its manifest, and Windows keeps in the registry which of
//! them are on. Explorer starts them; without it Delfin does.

use std::path::{Path, PathBuf};
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
use winreg::RegKey;

const MODEL: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel";

#[derive(Clone, Debug)]
pub struct Task {
    pub name: String,
    /// Its place under `MODEL`.
    pub key: String,
    pub on: bool,
    exe: PathBuf,
    args: String,
    /// It is the app itself, by this name; else a helper of it.
    app: Option<String>,
}

#[derive(Debug, PartialEq, Default)]
struct Declared {
    id: String,
    title: String,
    exe: String,
    args: String,
    app: Option<String>,
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    loop {
        let i = rest.find(name)?;
        let (before, after) = (rest[..i].chars().next_back(), rest[i + name.len()..].trim_start());
        rest = &rest[i + name.len()..];
        if let Some(v) = after.strip_prefix('=').filter(|_| before.is_some_and(char::is_whitespace)) {
            let v = v.trim_start();
            let q = v.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let v = &v[1..];
            return Some(v[..v.find(q)?].replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&apos;", "'").replace("&amp;", "&"));
        }
    }
}

/// The start-up tasks in a manifest.
fn declared(xml: &str) -> Vec<Declared> {
    let (mut app, mut extension, mut list) = ((String::new(), String::new()), None, Vec::new());
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        if let Some(r) = rest.strip_prefix("!--") {
            rest = r.find("-->").map_or("", |e| &r[e..]);
            continue;
        }
        let Some(e) = rest.find('>') else { break };
        let tag = &rest[..e];
        rest = &rest[e..];
        // (`uap5:Extension`, `desktop:StartupTask`: the part before the colon varies.)
        let name = tag.split([' ', '\t', '\r', '\n', '/']).next().unwrap_or("").rsplit(':').next().unwrap_or("");
        match name {
            "Application" => app = (attribute(tag, "Id").unwrap_or_default(), attribute(tag, "Executable").unwrap_or_default()),
            "Extension" => extension = (attribute(tag, "Category").as_deref() == Some("windows.startupTask")).then(|| (attribute(tag, "Executable"), attribute(tag, "Parameters").unwrap_or_default())),
            "StartupTask" => {
                if let (Some((exe, args)), Some(id)) = (&extension, attribute(tag, "TaskId")) {
                    let exe = exe.clone().unwrap_or_else(|| app.1.clone()).replace('/', "\\");
                    // (Only what lies in the app's own folder.)
                    if exe.to_lowercase().ends_with(".exe") && !exe.contains(':') && !exe.split('\\').any(|p| p.is_empty() || p == "..") {
                        let own = exe.eq_ignore_ascii_case(&app.1.replace('/', "\\"));
                        list.push(Declared { id, title: attribute(tag, "DisplayName").unwrap_or_default(), exe, args: args.clone(), app: own.then(|| app.0.clone()) });
                    }
                }
            }
            _ => {}
        }
    }
    list
}

/// `Name_Version_Arch_Resource_Publisher`: `Name_Publisher` and the version. None: a part of an app.
fn family(full: &str) -> Option<(String, Vec<u32>)> {
    let p: Vec<&str> = full.split('_').collect();
    let [name, version, _, resource, publisher] = p[..] else { return None };
    matches!(resource, "" | "neutral").then(|| (format!("{name}_{publisher}"), version.split('.').map(|n| n.parse().unwrap_or(0)).collect()))
}

pub fn all() -> Vec<Task> {
    let Ok(model) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(MODEL) else { return Vec::new() };
    let Ok(packages) = model.open_subkey(r"Repository\Packages") else { return Vec::new() };
    // The newest of each: old ones stay listed for a while after an update.
    let mut newest: std::collections::HashMap<String, (Vec<u32>, String)> = Default::default();
    for full in packages.enum_keys().flatten() {
        if let Some((f, v)) = family(&full) {
            let e = newest.entry(f).or_default();
            if *e < (v.clone(), full.clone()) {
                *e = (v, full);
            }
        }
    }
    let mut list = Vec::new();
    for (f, (_, full)) in newest {
        let Ok(states) = model.open_subkey(format!(r"SystemAppData\{f}")) else { continue };
        let ids: Vec<(String, u32)> = states.enum_keys().flatten().filter_map(|k| Some((k.clone(), states.open_subkey(&k).ok()?.get_value("State").ok()?))).collect();
        if ids.is_empty() {
            continue;
        }
        let Ok(k) = packages.open_subkey(&full) else { continue };
        let Ok(root) = k.get_value::<String, _>("PackageRootFolder") else { continue };
        let Ok(xml) = std::fs::read_to_string(Path::new(&root).join("AppxManifest.xml")) else { continue };
        for d in declared(&xml) {
            let Some((id, state)) = ids.iter().find(|i| i.0.eq_ignore_ascii_case(&d.id)) else { continue };
            // (Names from the app's own tables of words begin with "ms-resource:".)
            let nice = |s: String| (!s.is_empty() && !s.starts_with("ms-resource:") && !s.starts_with('@')).then_some(s);
            let name = nice(d.title).or_else(|| nice(k.get_value("DisplayName").unwrap_or_default())).unwrap_or_else(|| f.split('_').next().unwrap_or("").rsplit('.').next().unwrap_or("").to_string());
            list.push(Task { name, key: format!(r"SystemAppData\{f}\{id}"), on: matches!(state, 2 | 4), exe: Path::new(&root).join(d.exe), args: d.args, app: d.app.map(|a| format!("{f}!{a}")) });
        }
    }
    list.sort_by_key(|t| t.name.to_lowercase());
    list
}

/// As the Task Manager does: on or off by the user.
pub fn switch(key: &str, on: bool) -> Result<(), String> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(format!(r"{MODEL}\{key}"), KEY_READ | KEY_SET_VALUE)
        .and_then(|k| k.set_value("State", &if on { 2u32 } else { 1u32 }))
        .map_err(|e| e.to_string())
}

/// Those that are on and don't run yet. (Needs COM.)
pub fn start_all() {
    for t in all().into_iter().filter(|t| t.on) {
        let Some(name) = t.exe.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        if !super::takeover::processes(&[&name]).is_empty() {
            continue;
        }
        let ok = match &t.app {
            Some(id) => super::win::activate_packaged_with(id, &t.args),
            None => {
                use std::os::windows::process::CommandExt;
                std::process::Command::new(&t.exe).raw_arg(&t.args).spawn().is_ok()
            }
        };
        if !ok {
            super::shell_log(&format!("start-up: {}: the Store app didn't start", t.name));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests() {
        let xml = r#"<Package><!-- <Application Id="No"> --><Applications><Application Id="Spotify" Executable="Spotify.exe">
            <Extensions><desktop:Extension Category="windows.startupTask" Executable="Helper/Start.exe" EntryPoint="x" Parameters="--a &quot;b&quot;">
            <desktop:StartupTask TaskId="Help" Enabled="true" DisplayName="Spotify &amp; Co" /></desktop:Extension>
            <uap5:Extension Category="windows.startupTask"><uap5:StartupTask
              TaskId='Main' DisplayName="ms-resource:x"/></uap5:Extension>
            <uap:Extension Category="windows.protocol"><x:StartupTask TaskId="Odd"/></uap:Extension></Extensions></Application></Applications></Package>"#;
        let d = declared(xml);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0], Declared { id: "Help".into(), title: "Spotify & Co".into(), exe: r"Helper\Start.exe".into(), args: "--a \"b\"".into(), app: None });
        assert_eq!((d[1].id.as_str(), d[1].exe.as_str(), d[1].app.as_deref()), ("Main", "Spotify.exe", Some("Spotify")));
        assert_eq!(family("A.B_1.10.0.0_x64__pub"), Some(("A.B_pub".into(), vec![1, 10, 0, 0])));
        assert_eq!(family("A.B_1.0.0.0_neutral_split.scale-100_pub"), None);
    }
}

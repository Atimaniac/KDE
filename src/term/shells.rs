//! What can run in a terminal: PowerShell, the Command Prompt, Linux, Git Bash.

use crate::i18n::tr;
use std::path::{Path, PathBuf};
use windows_sys::Win32::System::Registry::*;

#[derive(Clone, PartialEq, Debug)]
pub struct Shell {
    pub name: String,
    pub command: String,
    /// Of a profile: where it begins, its colours, and that it stays.
    pub folder: Option<PathBuf>,
    pub scheme: String,
    pub hold: bool,
    /// It is a profile.
    pub own: bool,
}

impl Shell {
    pub fn new(name: &str, command: &str) -> Shell {
        Shell { name: name.into(), command: command.into(), folder: None, scheme: String::new(), hold: false, own: false }
    }
}

fn in_path(exe: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(exe)).find(|p| p.is_file())
}

fn quoted(p: &Path) -> String {
    let p = p.display().to_string();
    if p.contains(' ') { format!("\"{p}\"") } else { p }
}

/// The Linux systems of WSL.
fn linux() -> Vec<String> {
    let root = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    let mut out = Vec::new();
    unsafe {
        let mut key: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, crate::shell::win::wide(root).as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return out;
        }
        for i in 0..64 {
            let (mut name, mut n) = ([0u16; 256], 256u32);
            if RegEnumKeyExW(key, i, name.as_mut_ptr(), &mut n, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) != 0 {
                break;
            }
            let (mut v, mut size) = ([0u16; 256], 510u32);
            if RegGetValueW(key, name.as_ptr(), crate::shell::win::wide("DistributionName").as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), v.as_mut_ptr() as *mut _, &mut size) == 0 {
                let s = String::from_utf16_lossy(&v[..v.iter().position(|c| *c == 0).unwrap_or(0)]);
                // (Docker's own are no systems to work in.)
                if !s.is_empty() && !s.starts_with("docker-desktop") {
                    out.push(s);
                }
            }
        }
        RegCloseKey(key);
    }
    out.sort();
    out
}

/// All there are, the best first.
pub fn all() -> Vec<Shell> {
    let mut out = Vec::new();
    // ---- one's own first
    for p in super::prefs::Prefs::load().profiles {
        if !p.name.is_empty() && !p.command.is_empty() {
            out.push(Shell { folder: Some(PathBuf::from(&p.folder)).filter(|f| f.is_dir()), scheme: p.scheme, hold: p.hold, own: true, ..Shell::new(&p.name, &p.command) });
        }
    }
    let mut add = |name: &str, command: String| out.push(Shell::new(name, &command));
    let programs = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| r"C:\Program Files".into());
    if let Some(p) = [programs.join(r"PowerShell\7\pwsh.exe")].into_iter().find(|p| p.is_file()).or_else(|| in_path("pwsh.exe")) {
        add("PowerShell", format!("{} -NoLogo", quoted(&p)));
    }
    if in_path("powershell.exe").is_some() {
        add("Windows PowerShell", "powershell.exe -NoLogo".into());
    }
    add(tr("Command Prompt"), "cmd.exe".into());
    for d in linux() {
        add(&d, format!("wsl.exe -d \"{d}\""));
    }
    let bash = programs.join(r"Git\bin\bash.exe");
    if bash.is_file() {
        add("Git Bash", format!("{} -i -l", quoted(&bash)));
    }
    out
}

/// What a new tab runs: one of these, or a command of one's own (`term_shell=` in config.ini).
pub fn usual(all: &[Shell], chosen: &str) -> Shell {
    if let Some(s) = chosen.strip_prefix("profile:").and_then(|n| all.iter().find(|s| s.name == n)) {
        return s.clone();
    }
    // (None chosen: the best of what is installed, not a profile for something particular.)
    let first = || all.iter().find(|s| !s.own).or(all.first());
    let program = match chosen.strip_prefix('"') {
        Some(c) => c.split('"').next().unwrap_or(""),
        None => chosen.split(' ').next().unwrap_or(""),
    };
    if !program.is_empty() && !all.iter().any(|s| s.command == chosen) && (Path::new(program).is_file() || in_path(program).is_some()) {
        let name = Path::new(program).file_stem().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        return Shell::new(&name, chosen);
    }
    all.iter().find(|s| !s.own && s.command == chosen).or_else(first).cloned().unwrap_or_else(|| Shell::new("cmd", "cmd.exe"))
}

/// The command line again, from its parts.
pub fn joined(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if !a.is_empty() && !a.contains([' ', '\t', '"']) {
                return a.clone();
            }
            // Backslashes count only before a quotation mark.
            let (mut s, mut back) = (String::from("\""), 0);
            for c in a.chars() {
                match c {
                    '\\' => back += 1,
                    '"' => {
                        s.extend(std::iter::repeat_n('\\', back + 1));
                        back = 0;
                    }
                    _ => back = 0,
                }
                s.push(c);
            }
            s.extend(std::iter::repeat_n('\\', back));
            s + "\""
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines() {
        let j = |a: &[&str]| joined(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(j(&["ping", "a.b", "-n", "3"]), "ping a.b -n 3");
        assert_eq!(j(&[r"C:\Program Files\x.exe", "", r"C:\my dir\", r#"a"b"#]), r#""C:\Program Files\x.exe" "" "C:\my dir\\" "a\"b""#);
        let all = [Shell::new("a", "a.exe"), Shell::new("b", "b.exe")];
        assert_eq!((usual(&all, "b.exe").name.as_str(), usual(&all, "gone").name.as_str(), usual(&[], "").command.as_str()), ("b", "a", "cmd.exe"));
    }
}

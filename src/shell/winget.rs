//! Programs as on Linux: found, installed, updated and removed by name, from
//! one place. Windows' package manager (`winget`) does the work; it answers
//! with tables for people, in the language of Windows, which are read here.

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Package {
    pub name: String,
    pub id: String,
    pub version: String,
    /// The newer version there is (of an update).
    pub newer: String,
    pub source: String,
}

/// How many cells of a console a letter takes.
fn cells(c: char) -> usize {
    match c as u32 {
        0x0300..=0x036F | 0x200B..=0x200F => 0,
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// The columns of a line that begin at these cells.
fn cut(line: &str, starts: &[usize]) -> Vec<String> {
    let mut out = vec![String::new(); starts.len()];
    let mut at = 0;
    for c in line.chars() {
        if let Some(i) = starts.iter().rposition(|s| *s <= at) {
            out[i].push(c);
        }
        at += cells(c);
    }
    out.into_iter().map(|s| s.trim().to_string()).collect()
}

/// The tables in what winget said. What the columns are called depends on the
/// language; the line of dashes under their names is the same in every one.
fn tables(text: &str, updates: bool) -> Vec<Package> {
    // (A wheel turns at the beginning, each picture of it over the one before.)
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r').rsplit('\r').next().unwrap_or("")).collect();
    let mut all: Vec<Package> = Vec::new();
    for (i, l) in lines.iter().enumerate().skip(1) {
        if l.len() < 10 || !l.bytes().all(|b| b == b'-') {
            continue;
        }
        let head = lines[i - 1];
        let (mut starts, mut at, mut space) = (Vec::new(), 0, true);
        for c in head.chars() {
            if space && !c.is_whitespace() {
                starts.push(at);
            }
            space = c.is_whitespace();
            at += cells(c);
        }
        if starts.len() < 3 {
            continue;
        }
        for row in lines[i + 1..].iter().take_while(|r| !r.trim().is_empty()) {
            let c = cut(row, &starts);
            // (Under the table: how many there are.)
            if c[0].is_empty() || c[1].is_empty() || c[1].contains(' ') || c[2].is_empty() {
                continue;
            }
            let more = c.len() > 4;
            let p = Package {
                name: c[0].clone(),
                id: c[1].clone(),
                version: c[2].clone(),
                newer: if updates { c.get(3).cloned().unwrap_or_default() } else { String::new() },
                source: if c.len() > 3 && (!updates || more) { c[c.len() - 1].clone() } else { String::new() },
            };
            if !all.iter().any(|a| a.id == p.id) {
                all.push(p);
            }
        }
    }
    all
}

/// Its exit code and what it said. None: there is no winget.
fn run(args: &[&str]) -> Option<(i32, String)> {
    let out = Command::new("winget.exe")
        .args(args)
        .args(["--accept-source-agreements", "--disable-interactivity"])
        .stdin(Stdio::null())
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    Some((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned()))
}

/// What can be updated. None: no winget.
pub fn updates() -> Option<Vec<Package>> {
    run(&["upgrade"]).map(|(_, t)| tables(&t, true).into_iter().filter(|p| !p.newer.is_empty()).collect())
}

pub fn search(words: &str) -> Option<Vec<Package>> {
    run(&["search", "--count", "60", "--query", words]).map(|(_, t)| tables(&t, false))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Install,
    Update,
    Remove,
}

/// Do it and wait for it. An installer that needs administrator rights asks for them itself.
pub fn work(what: Do, p: &Package) -> Result<(), String> {
    // (A name too long for its column ends with dots: then what there is of it has to do.)
    let (id, whole) = (p.id.trim_end_matches('\u{2026}'), !p.id.ends_with('\u{2026}'));
    let mut args = vec![
        match what {
            Do::Install => "install",
            Do::Update => "upgrade",
            Do::Remove => "uninstall",
        },
        "--id",
        id,
        "--silent",
    ];
    if whole {
        args.push("--exact");
    }
    if what != Do::Remove {
        args.push("--accept-package-agreements");
    }
    if !p.source.is_empty() {
        args.extend(["--source", &p.source]);
    }
    match run(&args) {
        None => Err(crate::i18n::tr("winget is missing. It comes with “App Installer” from the Microsoft Store.").into()),
        // 3010: done, after a restart of the PC.
        Some((0 | 3010, _)) => Ok(()),
        Some((code, text)) => {
            // The last thing it said is the reason.
            let last = text.lines().map(|l| l.rsplit('\r').next().unwrap_or("").trim()).rfind(|l| l.chars().filter(|c| c.is_alphabetic()).count() > 3).unwrap_or("").to_string();
            Err(if last.is_empty() { format!("winget: {code:#x}") } else { last })
        }
    }
}

// ------------------------------------------------------------------ news of updates

static NEWS: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// Names of programs with updates, once after each look.
pub fn news() -> Option<Vec<String>> {
    NEWS.lock().unwrap_or_else(|p| p.into_inner()).take()
}

/// Look once a day, not right at sign-in.
pub fn watch() {
    std::thread::Builder::new()
        .name("delfin-updates".into())
        .spawn(|| {
            let stamp = dirs::data_local_dir().map(|d| d.join("delfin").join("updates.txt"));
            let day = Duration::from_secs(24 * 3600);
            std::thread::sleep(Duration::from_secs(180));
            loop {
                let fresh = stamp.as_ref().and_then(|f| f.metadata().ok()?.modified().ok()?.elapsed().ok()).is_some_and(|t| t < day);
                if !fresh && super::panelcfg::PanelCfg::load().update_news {
                    if let Some(l) = updates() {
                        if let Some(f) = &stamp {
                            let _ = std::fs::write(f, l.len().to_string());
                        }
                        if !l.is_empty() {
                            *NEWS.lock().unwrap_or_else(|p| p.into_inner()) = Some(l.into_iter().map(|p| p.name).collect());
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(3600));
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_it_says() {
        let t = "\r   - \r   \\ \r                \rNazwa                Identyfikator      Wersja Dostępne Źródło\n-------------------------------------------------------------\nMozilla Firefox (pl) Mozilla.Firefox.pl 145.0  146.0.1  winget\nZażółć 日本           Kto.To             1.2    1.3      winget\nDostępne uaktualnienia: 2.\n";
        let l = tables(t, true);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0], Package { name: "Mozilla Firefox (pl)".into(), id: "Mozilla.Firefox.pl".into(), version: "145.0".into(), newer: "146.0.1".into(), source: "winget".into() });
        assert_eq!((l[1].name.as_str(), l[1].id.as_str(), l[1].newer.as_str()), ("Zażółć 日本", "Kto.To", "1.3"));
        let t = "Name Id         Version Match     Source\r\n-----------------------------------------\r\nVLC  Videos.VLC 3.0     Tag: play winget\r\nVLC  XPDM1      Unknown           msstore\r\n";
        let l = tables(t, false);
        assert_eq!((l[0].id.as_str(), l[0].source.as_str(), l[0].newer.as_str()), ("Videos.VLC", "winget", ""));
        assert_eq!((l[1].version.as_str(), l[1].source.as_str()), ("Unknown", "msstore"));
        assert!(tables("No package found matching input criteria.\n", false).is_empty());
    }
}

// Hide the console window in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod archive;
#[cfg(all(test, windows))]
mod bench;
#[cfg(windows)]
mod calc;
mod config;
#[cfg(windows)]
mod device;
mod devmgr;
#[cfg(windows)]
mod display;
#[cfg(windows)]
mod edit;
#[cfg(windows)]
mod files;
mod fast;
mod filetypes;
mod fsops;
mod i18n;
#[cfg(windows)]
mod laps;
mod fileicons;
#[cfg(windows)]
mod frost;
#[cfg(windows)]
mod glass;
#[cfg(windows)]
mod inside;
#[cfg(windows)]
mod props;
#[cfg(windows)]
mod osk;
#[cfg(windows)]
mod pick;
mod platform;
#[cfg(windows)]
mod plug;
#[cfg(windows)]
mod popup;
#[cfg(windows)]
mod recent;
#[cfg(windows)]
mod recyclebin;
#[cfg(windows)]
mod renamebox;
mod shellops;
#[cfg(windows)]
mod screenshot;
#[cfg(windows)]
mod taskbutton;
#[cfg(windows)]
mod welcome;
#[cfg(windows)]
mod shoot;
#[cfg(windows)]
mod search;
#[cfg(windows)]
mod setup;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod shellobj;
#[cfg(windows)]
mod dragdrop;
#[cfg(windows)]
mod nativemenu;
#[cfg(windows)]
mod paint;
mod pace;
mod palette;
#[cfg(windows)]
mod themes;
#[cfg(windows)]
mod wall;
#[cfg(windows)]
mod slint_shell;
#[cfg(windows)]
mod ui;
mod theme;
#[cfg(windows)]
mod view;
#[cfg(windows)]
mod viewers;
#[cfg(windows)]
mod taskmgr;
#[cfg(windows)]
mod term;
#[cfg(windows)]
mod undo;
#[cfg(windows)]
mod update;

use std::path::PathBuf;

/// The folder or file to open, from Delfin's own arguments or Explorer's
/// (`/select,C:\file`, `/e,C:\folder`, `/root,…`), which programs pass on.
fn start_path(args: &[String]) -> Option<PathBuf> {
    let mut it = args.iter().filter(|a| !a.starts_with("--")).peekable();
    while let Some(a) = it.next() {
        let lower = a.to_lowercase();
        let rest = ["/select,", "/e,", "/root,", "/n,"]
            .iter()
            .find(|p| lower.starts_with(**p))
            .map(|p| a[p.len()..].to_string());
        match rest {
            Some(r) if r.trim().is_empty() => {
                if let Some(next) = it.next() {
                    return Some(PathBuf::from(next.trim_matches('"')));
                }
            }
            Some(r) => return Some(PathBuf::from(r.trim_matches('"'))),
            None if a.starts_with('/') && a.len() <= 8 && !a.contains('\\') => continue, // /e /n alone
            None => return Some(PathBuf::from(a.trim_matches('"'))),
        }
    }
    None
}

fn main() -> Result<(), slint::PlatformError> {
    // The file search service: before anything that belongs to a user.
    #[cfg(windows)]
    {
        let mut args = std::env::args().skip(1);
        match args.next().as_deref() {
            Some("--index-service") => std::process::exit(search::service::run()),
            #[cfg(debug_assertions)]
            Some("--index-try") => std::process::exit(search::service::run_try(&args.next().unwrap_or("C:\\".into()))),
            _ => {}
        }
    }
    // Delete the exe an earlier update replaced (it was still running then).
    #[cfg(windows)]
    update::cleanup_old();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);

    // Installer (`delfin-setup.exe` or `--setup`) and uninstaller (`--uninstall`,
    // what Windows Settings › Apps runs).
    #[cfg(windows)]
    {
        // Task manager. When it replaces taskmgr.exe, Windows starts it as
        // `delfin.exe --taskmgr <path of taskmgr.exe>`, so this comes first.
        if has("--taskmgr") {
            if let Err(e) = taskmgr::run() {
                platform::message("Delfin", &e.to_string());
            }
            return Ok(());
        }
        if let Some(i) = args.iter().position(|a| a == "--replace-taskmgr") {
            let on = args.get(i + 1).map(|v| v != "off").unwrap_or(true);
            if let Err(e) = taskmgr::replace(on) {
                platform::message("Delfin", &e);
            }
            return Ok(());
        }
        if let Some(i) = args.iter().position(|a| a == "--props") {
            if let Some(p) = args.get(i + 1) {
                if let Err(e) = props::run(std::path::PathBuf::from(p)) {
                    platform::message("Delfin", &e.to_string());
                }
                return Ok(());
            }
        }
        if let Some(i) = args.iter().position(|a| a == "--rename") {
            if let Some(p) = args.get(i + 1) {
                if let Err(e) = renamebox::run(std::path::PathBuf::from(p)) {
                    platform::message("Delfin", &e.to_string());
                }
                return Ok(());
            }
        }
        if has("--screenshot") {
            if has("--pick") {
                std::process::exit(shoot::run());
            }
            let window = args.iter().position(|a| a == "--window").and_then(|i| args.get(i + 1)?.parse().ok());
            std::process::exit(window.map_or_else(|| screenshot::run(has("--full")), screenshot::window));
        }
        if let Some(i) = args.iter().position(|a| a == "--edit") {
            if let Err(e) = edit::run(args.get(i + 1).map(std::path::PathBuf::from)) {
                platform::message("Delfin", &e.to_string());
            }
            return Ok(());
        }
        if let Some(i) = args.iter().position(|a| a == "--view") {
            if let Some(p) = args.get(i + 1) {
                if let Err(e) = view::run(std::path::PathBuf::from(p)) {
                    platform::message("Delfin", &e.to_string());
                }
                return Ok(());
            }
        }
        if let Some(i) = args.iter().position(|a| a == "--term") {
            let (folder, command) = term::asked(&args[i + 1..]);
            if let Err(e) = term::run(folder, command) {
                platform::message("Delfin", &e.to_string());
            }
            return Ok(());
        }
        if has("--calc") {
            if let Err(e) = calc::run() {
                platform::message("Delfin", &e.to_string());
            }
            return Ok(());
        }
        if has("--osk") || has("--welcome") {
            if let Err(e) = if has("--osk") { osk::run() } else { welcome::run() } {
                platform::message("Delfin", &e.to_string());
            }
            return Ok(());
        }
        if has("--recyclebin") {
            if let Err(e) = recyclebin::run() {
                platform::message("Delfin", &e.to_string());
            }
            return Ok(());
        }
        if has("--devmgr") {
            if let Err(e) = devmgr::run() {
                platform::message("Delfin", &e.to_string());
            }
            return Ok(());
        }
        if let Some(i) = args.iter().position(|a| a == "--devmgr-do") {
            std::process::exit(devmgr::run_action(&args[i + 1..]));
        }
        if let Some(i) = args.iter().position(|a| a == "--settings-do") {
            std::process::exit(settings::run_do(&args[i + 1..]));
        }
        if let Some(i) = args.iter().position(|a| a == "--settings") {
            if let Err(e) = settings::run(args.get(i + 1).filter(|a| !a.starts_with("--")).cloned()) {
                platform::message("Delfin", &e.to_string());
            }
            return Ok(());
        }
        if has("--display") {
            if let Err(e) = settings::run(Some("display".into())) {
                platform::message("Delfin", &e.to_string());
            }
            return Ok(());
        }
        if has("--uninstall") {
            if let Err(e) = setup::run_uninstall() {
                platform::message("Delfin", &e.to_string());
            }
            return Ok(());
        }
        if has("--silent") && (has("--setup") || setup::started_as_setup()) {
            std::process::exit(setup::run_install_silent());
        }
        if has("--setup") || (setup::started_as_setup() && !has("--shell")) {
            if let Err(e) = setup::run_install() {
                platform::message("Delfin", &e.to_string());
            }
            return Ok(());
        }
    }

    // Desktop shell mode (panel + launcher + desktop), replaces explorer.exe.
    // (`--shell-slint` is what it was called while the old one still existed.)
    #[cfg(windows)]
    if has("--shell") || has("--shell-slint") {
        // As the shell of this PC a second process looks after it (see `shell::guard`).
        if !has("--guarded") && !has("--apart") && (shell::install::shell_installed() || std::env::var_os("DELFIN_GUARD").is_some()) {
            std::process::exit(shell::guard::run());
        }
        if let Err(e) = slint_shell::run() {
            shell::shell_log(&format!("failed: {e}"));
            std::process::exit(3);
        }
        return Ok(());
    }
    if has("--install-shell") {
        match platform::install_shell() {
            Ok(m) => platform::message("Delfin", &m),
            Err(e) => platform::message("Delfin – error", &e),
        }
        return Ok(());
    }
    if has("--uninstall-shell") {
        // (Explorer comes back right away.)
        #[cfg(windows)]
        let done = setup::back_to_explorer().map(|_| i18n::tr("Windows Explorer is the shell again.").to_string());
        #[cfg(not(windows))]
        let done = platform::uninstall_shell();
        match done {
            Ok(m) => platform::message("Delfin", &m),
            Err(e) => platform::message("Delfin – error", &e),
        }
        return Ok(());
    }

    // File manager, optionally in a folder: `delfin.exe C:\Projects`
    // For tests: what "This PC" or a folder on a phone holds, written to a
    // file (`--device-list <path> <file>`), or a copy from or to a device
    // (`--device-copy <from> <folder> <file>`), without a window.
    #[cfg(windows)]
    if let Some(i) = args.iter().position(|a| a == "--device-list" || a == "--device-copy") {
        let copy = args[i] == "--device-copy";
        let rest: Vec<&String> = args[i + 1..].iter().collect();
        let report = match (copy, rest.as_slice()) {
            (false, [path, _]) => match device::list(std::path::Path::new(path.as_str())) {
                Ok(v) => v.iter().map(|e| format!("{}\t{}\t{}\t{}\t{}\n", if e.is_dir { "folder" } else { "file" }, e.name, e.size, e.note, e.path.display())).collect(),
                Err(e) => format!("error: {e}\n"),
            },
            (true, [from, to, _]) => {
                // (With how far the bar would say it is, four times a second.)
                let watching = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
                let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                let (w, s) = (watching.clone(), seen.clone());
                let watcher = std::thread::spawn(move || {
                    while w.load(std::sync::atomic::Ordering::Relaxed) {
                        if let Some((done, total, name)) = fsops::progress::now() {
                            s.lock().unwrap().push(format!("{done}/{total} bytes={} {name}", fsops::progress::in_bytes()));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                });
                let (from, to) = (PathBuf::from(from.as_str()), PathBuf::from(to.as_str()));
                // (On a thread of its own, as the window does it.)
                let result = std::thread::spawn(move || if device::is_device(&from) || device::is_device(&to) { device::copy_to(&[from], &to) } else { fsops::paste(&[from], &to, false) })
                    .join()
                    .unwrap_or_else(|_| Err("the copying thread failed".into()));
                watching.store(false, std::sync::atomic::Ordering::Relaxed);
                let _ = watcher.join();
                format!("{result:?}\n{}\n", seen.lock().unwrap().join("\n"))
            }
            _ => "arguments?\n".to_string(),
        };
        if let Some(out) = rest.last() {
            let _ = std::fs::write(out.as_str(), report);
        }
        return Ok(());
    }
    let start = start_path(&args);

    #[cfg(windows)]
    if let Err(e) = files::run(start) {
        platform::message("Delfin", &e.to_string());
    }
    Ok(())
}

// Hide the console window in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(windows)]
mod archive;
mod chrome;
mod config;
#[cfg(windows)]
mod devmgr;
#[cfg(windows)]
mod display;
mod fsops;
mod i18n;
mod fileicons;
mod frost;
mod icons;
#[cfg(windows)]
mod props;
mod platform;
#[cfg(windows)]
mod recyclebin;
#[cfg(windows)]
mod renamebox;
mod shellops;
#[cfg(windows)]
mod screenshot;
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
mod slint_shell;
#[cfg(windows)]
mod ui;
mod theme;
#[cfg(windows)]
mod taskmgr;
#[cfg(windows)]
mod update;

use eframe::egui;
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

fn main() -> Result<(), eframe::Error> {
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
            std::process::exit(screenshot::run());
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
        if let Some(i) = args.iter().position(|a| a == "--settings") {
            return settings::run(args.get(i + 1).filter(|a| !a.starts_with("--")).cloned());
        }
        if has("--display") {
            return settings::run(Some("display".into()));
        }
        if has("--uninstall") {
            return setup::run_uninstall();
        }
        if has("--silent") && (has("--setup") || setup::started_as_setup()) {
            std::process::exit(setup::run_install_silent());
        }
        if has("--setup") || (setup::started_as_setup() && !has("--shell")) {
            return setup::run_install();
        }
    }

    // New panel written in Slint (work in progress, runs next to Explorer's
    // shell or on its own): `delfin.exe --shell-slint`.
    #[cfg(windows)]
    if has("--shell-slint") {
        if let Err(e) = slint_shell::run() {
            platform::message("Delfin", &e.to_string());
        }
        return Ok(());
    }

    // Desktop shell mode (panel + launcher + desktop), replaces explorer.exe.
    if has("--shell") {
        #[cfg(windows)]
        return shell::run();
        #[cfg(not(windows))]
        {
            platform::message("Delfin", "Shell mode is only available on Windows.");
            return Ok(());
        }
    }
    if has("--install-shell") {
        match platform::install_shell() {
            Ok(m) => platform::message("Delfin", &m),
            Err(e) => platform::message("Delfin – error", &e),
        }
        return Ok(());
    }
    if has("--uninstall-shell") {
        match platform::uninstall_shell() {
            Ok(m) => platform::message("Delfin", &m),
            Err(e) => platform::message("Delfin – error", &e),
        }
        return Ok(());
    }

    // File manager, optionally in a folder: `delfin.exe C:\Projects`
    let start = start_path(&args);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Delfin")
            .with_app_id("delfin")
            .with_icon(theme::app_icon())
            .with_inner_size([1180.0, 740.0])
            .with_min_inner_size([640.0, 400.0])
            // Delfin registers its own drop target (see dragdrop.rs).
            .with_drag_and_drop(false),
        ..Default::default()
    };

    eframe::run_native(
        "Delfin",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, start)))),
    )
}

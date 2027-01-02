//! What the desktop shell does with Windows: windows, the notification area,
//! shortcuts, sound, networks, notifications, the Start Menu's programs. How it
//! looks is in `slint_shell`.

pub(crate) mod anim;
pub(crate) mod carry;
pub(crate) mod own;
pub(crate) mod pointer;
pub(crate) mod motion;
pub(crate) mod appfolders;
pub(crate) mod audio;
pub(crate) mod bt;
pub(crate) mod clip;
pub(crate) mod compose;
pub(crate) mod desktop;
pub(crate) mod explorer_catch;
pub(crate) mod deco;
pub(crate) mod frames;
pub(crate) mod guard;
pub(crate) mod hint;
pub mod install;
pub(crate) mod kbd;
pub(crate) mod keymap;
pub(crate) mod media;
pub(crate) mod night;
pub(crate) mod notify;
pub(crate) mod panelcfg;
pub(crate) mod pins;
pub(crate) mod powermode;
pub(crate) mod primary;
pub(crate) mod quick;
pub(crate) mod slide;
pub(crate) mod snap;
pub(crate) mod source;
pub(crate) mod startmenu;
pub(crate) mod startup;
pub(crate) mod storetasks;
pub(crate) mod sysevents;
pub(crate) mod tabs;
pub(crate) mod shots;
pub(crate) mod tiling;
pub(crate) mod toast_activate;
pub(crate) mod tray;
pub(crate) mod usb;
pub(crate) mod access;
pub(crate) mod devices;
pub(crate) mod downloads;
pub(crate) mod takeover;
pub(crate) mod taskbar;
pub(crate) mod vpn;
pub(crate) mod win;
pub(crate) mod winget;
pub(crate) mod winmouse;
pub(crate) mod zoom;

/// `--apart`: a shell for tests, on a Windows desktop of its own beside the
/// one in use. What there is one of in a session gets another name.
pub(crate) fn own_name(name: &str) -> String {
    static APART: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *APART.get_or_init(|| std::env::args().any(|a| a == "--apart")) {
        format!("{name}.apart")
    } else {
        name.to_string()
    }
}

/// One line in %LOCALAPPDATA%\delfin\shell.log: when the shell started and
/// why it stopped (kept short).
pub(crate) fn shell_log(what: &str) {
    use std::io::Write;
    let Some(dir) = dirs::data_local_dir().map(|d| d.join("delfin")) else { return };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("shell.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 64 * 1024) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} pid {}: {what}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"), std::process::id());
    }
}

//! What the desktop shell does with Windows: windows, the notification area,
//! shortcuts, sound, networks, notifications, the Start Menu's programs. How it
//! looks is in `slint_shell`.

pub(crate) mod anim;
pub(crate) mod audio;
pub(crate) mod clip;
pub(crate) mod desktop;
pub(crate) mod explorer_catch;
pub mod install;
pub(crate) mod kbd;
pub(crate) mod media;
pub(crate) mod notify;
pub(crate) mod panelcfg;
pub(crate) mod pins;
pub(crate) mod quick;
pub(crate) mod snap;
pub(crate) mod source;
pub(crate) mod startmenu;
pub(crate) mod startup;
pub(crate) mod sysevents;
pub(crate) mod toast_activate;
pub(crate) mod tray;
pub(crate) mod usb;
pub(crate) mod win;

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

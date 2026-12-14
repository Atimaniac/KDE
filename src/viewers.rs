//! Which files Delfin opens in its own windows (pictures, texts, archives), and
//! telling Windows that it can.
//!
//! From Delfin's file manager and desktop they open there at once (a switch in
//! Settings › Delfin). For other programs Windows asks which program to use:
//! Delfin is on that list. It can't put itself first; only the user can.

use crate::shellops::is_text;
use std::path::Path;
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

const PICTURE: &str = "Delfin.Picture";
const TEXT: &str = "Delfin.Text";
const ARCHIVE: &str = "Delfin.Archive";

const PICTURES: &[&str] = &["png", "jpg", "jpeg", "jfif", "gif", "bmp", "webp", "ico", "tif", "tiff", "heic", "heif", "avif"];
const TEXTS: &[&str] = &["txt", "log", "ini", "cfg", "conf", "md", "json", "xml", "yaml", "yml", "toml", "csv", "nfo", "srt"];
const ARCHIVES: &[&str] = &["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst", "cab"];

fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// What starts Delfin's window for this file.
fn argument(p: &Path) -> Option<&'static str> {
    let ext = ext_of(p);
    // (Scripts do something when they are opened.)
    if matches!(ext.as_str(), "bat" | "cmd" | "ps1" | "reg" | "js" | "py" | "html" | "svg") {
        return None;
    }
    if crate::view::can_show(&ext) {
        Some("--view")
    } else if is_text(&ext) {
        Some("--edit")
    } else {
        None
    }
}

/// Open a file in Delfin's own window. False: it has none for it, or the user
/// doesn't want it.
pub fn open(p: &Path) -> bool {
    let Some(arg) = argument(p) else { return false };
    crate::config::Config::load().own_viewers && start(arg, p)
}

pub fn start(arg: &str, p: &Path) -> bool {
    std::env::current_exe().is_ok_and(|exe| std::process::Command::new(exe).arg(arg).arg(p).spawn().is_ok())
}

/// Does an archive open like a folder?
pub fn browse_archives() -> bool {
    crate::config::Config::load().own_viewers
}

// ---------------------------------------------------------------- Windows' list

fn kinds() -> [(&'static str, &'static [&'static str], &'static str, &'static str); 3] {
    use crate::i18n::tr;
    [(PICTURE, PICTURES, "--view ", tr("Picture")), (TEXT, TEXTS, "--edit ", tr("Text")), (ARCHIVE, ARCHIVES, "", tr("Archive"))]
}

/// Put Delfin on the list of programs for these files.
pub fn register(exe: &Path) -> std::io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (classes, _) = hkcu.create_subkey(r"Software\Classes")?;
    let (caps, _) = hkcu.create_subkey(r"Software\Delfin\Capabilities")?;
    caps.set_value("ApplicationName", &"Delfin")?;
    caps.set_value("ApplicationDescription", &crate::i18n::tr("Pictures, texts and archives in Delfin"))?;
    let (assoc, _) = caps.create_subkey("FileAssociations")?;
    for (id, exts, arg, name) in kinds() {
        let (k, _) = classes.create_subkey(id)?;
        k.set_value("", &name)?;
        k.set_value("FriendlyTypeName", &name)?;
        k.create_subkey("Application")?.0.set_value("ApplicationName", &"Delfin")?;
        k.create_subkey("DefaultIcon")?.0.set_value("", &format!("{},0", exe.display()))?;
        k.create_subkey(r"shell\open\command")?.0.set_value("", &format!("\"{}\" {arg}\"%1\"", exe.display()))?;
        for e in exts {
            classes.create_subkey(format!(r".{e}\OpenWithProgids"))?.0.set_value(id, &"")?;
            assoc.set_value(format!(".{e}"), &id)?;
        }
    }
    hkcu.create_subkey(r"Software\RegisteredApplications")?.0.set_value("Delfin", &r"Software\Delfin\Capabilities")?;
    tell_windows();
    Ok(())
}

pub fn unregister() {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(classes) = hkcu.open_subkey_with_flags(r"Software\Classes", winreg::enums::KEY_ALL_ACCESS) {
        for (id, exts, ..) in kinds() {
            let _ = classes.delete_subkey_all(id);
            for e in exts {
                if let Ok(k) = classes.open_subkey_with_flags(format!(r".{e}\OpenWithProgids"), winreg::enums::KEY_SET_VALUE) {
                    let _ = k.delete_value(id);
                }
            }
        }
    }
    let _ = hkcu.delete_subkey_all(r"Software\Delfin\Capabilities");
    if let Ok(k) = hkcu.open_subkey_with_flags(r"Software\RegisteredApplications", winreg::enums::KEY_SET_VALUE) {
        let _ = k.delete_value("Delfin");
    }
    tell_windows();
}

/// After an update the installer doesn't run: the installed program looks for
/// itself whether it is on the list.
pub fn ensure() {
    let Ok(exe) = std::env::current_exe() else { return };
    if exe != crate::setup::install_dir().join("delfin.exe") {
        return; // not the installed one
    }
    let want = format!("\"{}\" --view \"%1\"", exe.display());
    let have = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(format!(r"Software\Classes\{PICTURE}\shell\open\command"))
        .and_then(|k| k.get_value::<String, _>(""));
    if have.map_or(true, |h| h != want) {
        let _ = register(&exe);
    }
}

fn tell_windows() {
    // SHCNE_ASSOCCHANGED
    unsafe { windows_sys::Win32::UI::Shell::SHChangeNotify(0x0800_0000, 0, std::ptr::null(), std::ptr::null()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_window() {
        let a = |n: &str| argument(Path::new(n));
        assert_eq!(a(r"C:\x\Photo.JPG"), Some("--view"));
        assert_eq!(a("notes.txt"), Some("--edit"));
        // These run, or have a program that knows them better.
        assert_eq!((a("run.bat"), a("page.html"), a("x.exe"), a("noext")), (None, None, None, None));
    }
}

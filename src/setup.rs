//! Installer and uninstaller. They are the same `delfin.exe`:
//!
//! * named `delfin-setup*.exe` (as published on GitHub) or run with `--setup`,
//!   it shows the install wizard;
//! * `delfin.exe --uninstall` (what Windows "Apps" runs) removes it again.
//!
//! Everything is per user: the program goes to `%LOCALAPPDATA%\Programs\Delfin`
//! and all registry entries live under HKEY_CURRENT_USER, so no admin rights.

use crate::i18n::{tr, trf, Lang};
use crate::ui::{SetupOption, SetupWindow};
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode};
use std::cell::RefCell;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Delfin";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Was this exe started as the installer?
pub fn started_as_setup() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase()))
        .is_some_and(|n| n.starts_with("delfin-setup") || n.starts_with("delfin_setup"))
}

pub fn install_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from(r"C:\Delfin"))
        .join("Programs")
        .join("Delfin")
}

pub fn installed_exe() -> PathBuf {
    install_dir().join("delfin.exe")
}

fn start_menu_link() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs\Delfin.lnk"))
}

fn desktop_link() -> Option<PathBuf> {
    dirs::desktop_dir().map(|d| d.join("Delfin.lnk"))
}

#[derive(Clone, Copy)]
struct Options {
    /// Delfin replaces Explorer: panel, launcher, desktop, tray at sign-in.
    shell: bool,
    /// Folders and drives open in Delfin everywhere in Windows.
    folders: bool,
    start_menu: bool,
    desktop: bool,
    /// Open Delfin's task manager instead of taskmgr.exe (asks for admin rights).
    taskmgr: bool,
}

// ------------------------------------------------------------------ install

fn run_hidden(cmd: &str) {
    let _ = Command::new("cmd.exe")
        .raw_arg(format!("/C {cmd}"))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

/// Copy this exe into the install folder. A running Delfin keeps the old file
/// locked, but it can be renamed out of the way (deleted on its next start).
fn copy_program() -> Result<PathBuf, String> {
    let src = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir();
    let dst = installed_exe();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if src == dst {
        return Ok(dst);
    }
    if std::fs::copy(&src, &dst).is_err() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let old = dir.join(format!("delfin.old-{stamp}.exe"));
        std::fs::rename(&dst, &old).map_err(|e| e.to_string())?;
        std::fs::copy(&src, &dst).map_err(|e| e.to_string())?;
    }
    Ok(dst)
}

/// A .lnk via the WScript.Shell COM object (paths passed through the environment,
/// so names with spaces or Polish letters need no quoting).
fn create_shortcut(lnk: &Path, target: &Path, description: &str) -> Result<(), String> {
    let script = "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:DELFIN_LNK); \
                  $s.TargetPath = $env:DELFIN_TARGET; \
                  $s.WorkingDirectory = $env:DELFIN_DIR; \
                  $s.IconLocation = $env:DELFIN_TARGET + ',0'; \
                  $s.Description = $env:DELFIN_DESC; \
                  $s.Save()";
    if let Some(d) = lnk.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("DELFIN_LNK", lnk)
        .env("DELFIN_TARGET", target)
        .env("DELFIN_DIR", target.parent().unwrap_or(Path::new(".")))
        .env("DELFIN_DESC", description)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() && lnk.exists() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// The entry in Settings › Apps (and Control Panel › Programs).
fn register_uninstall(exe: &Path) -> Result<(), String> {
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(UNINSTALL_KEY)
        .map_err(|e| e.to_string())?;
    let size_kb = std::fs::metadata(exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    let s = |name: &str, v: String| k.set_value(name, &v).map_err(|e| e.to_string());
    s("DisplayName", "Delfin".into())?;
    s("DisplayVersion", crate::update::CURRENT.into())?;
    s("Publisher", "Atimaniac".into())?;
    s("DisplayIcon", format!("{},0", exe.display()))?;
    s("InstallLocation", install_dir().display().to_string())?;
    s("UninstallString", format!("\"{}\" --uninstall", exe.display()))?;
    s("URLInfoAbout", "https://github.com/Atimaniac/Cosmic".into())?;
    k.set_value("NoModify", &1u32).map_err(|e| e.to_string())?;
    k.set_value("NoRepair", &1u32).map_err(|e| e.to_string())?;
    k.set_value("EstimatedSize", &size_kb).map_err(|e| e.to_string())?;
    Ok(())
}

fn install(o: Options) -> Result<(), String> {
    let exe = copy_program().map_err(|e| trf("Couldn't copy Delfin: {}", &[&e]))?;
    if o.start_menu {
        if let Some(l) = start_menu_link() {
            create_shortcut(&l, &exe, tr("File manager")).map_err(|e| trf("Couldn't create the shortcut: {}", &[&e]))?;
        }
    }
    if o.desktop {
        if let Some(l) = desktop_link() {
            create_shortcut(&l, &exe, tr("File manager")).map_err(|e| trf("Couldn't create the shortcut: {}", &[&e]))?;
        }
    }
    register_uninstall(&exe)?;
    // (Being on Windows' list of programs is nice to have.)
    let _ = crate::viewers::register(&exe);
    if o.taskmgr && !crate::taskmgr::replaced() {
        // Windows shows its administrator prompt; saying no just skips this.
        let _ = crate::taskmgr::replace(true);
    }
    // These copy the exe to the same place (already there) and write the
    // registry: Winlogon "Shell" and the Directory/Drive open handlers.
    if o.shell {
        crate::platform::install_shell()?;
    } else if crate::platform::shell_installed() {
        // Installed as shell before, not any more.
        crate::platform::uninstall_shell()?;
    }
    if !o.shell && o.folders {
        crate::platform::set_folder_handler(true)?;
    }
    if !o.folders {
        let _ = crate::platform::set_folder_handler(false);
    }
    Ok(())
}

fn explorer_running() -> bool {
    Command::new("tasklist.exe")
        .args(["/FI", "IMAGENAME eq explorer.exe", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains("explorer.exe"))
        .unwrap_or(false)
}

/// End a running Delfin shell, if any.
fn close_running_shell() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_TERMINATE};
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    if crate::theme::quit_shell() {
        return true;
    }
    // Versions before 0.9 can't be asked (they ignore being closed).
    let title: Vec<u16> = "Delfin Panel".encode_utf16().chain(Some(0)).collect();
    unsafe {
        let h = FindWindowW(std::ptr::null(), title.as_ptr());
        if h.is_null() {
            return false;
        }
        let p = OpenProcess(PROCESS_TERMINATE | 0x0010_0000 /* SYNCHRONIZE */, 0, crate::shell::win::pid_of(h as isize));
        if p.is_null() {
            return false;
        }
        TerminateProcess(p, 0);
        WaitForSingleObject(p, 2000);
        CloseHandle(p);
    }
    true
}

/// Swap Explorer for the Delfin shell right now, without signing out.
fn switch_now() {
    let exe = installed_exe();
    let old_shell = close_running_shell();
    if explorer_running() {
        run_hidden("taskkill /f /im explorer.exe");
    }
    // Give the old shell / Explorer a moment to go away (only one shell runs).
    // Meanwhile Windows starts Explorer by itself: a shell whose window went
    // away counts as one that crashed (AutoRestartShell), and that happens
    // about a second after the old Delfin shell was closed, after the look
    // above. So Explorer is ended once more right before the new shell starts
    // (ended by taskkill, it isn't started again), with a moment for its
    // taskbar to go: a shell that finds one runs beside Explorer instead.
    let wait = if old_shell { 3 } else { 2 };
    run_hidden(&format!(
        "ping -n {wait} 127.0.0.1 >nul & taskkill /f /im explorer.exe >nul 2>&1 & ping -n 2 127.0.0.1 >nul & start \"\" \"{}\" --shell",
        exe.display()
    ));
}

/// Explorer is the shell again, now and at the next sign-in.
pub fn back_to_explorer() -> Result<(), String> {
    crate::platform::uninstall_shell()?;
    let had_shell = close_running_shell();
    if had_shell || !explorer_running() {
        // (It stood in for Explorer, which wouldn't become the shell beside it.)
        crate::shell::takeover::end_host();
        crate::shell::takeover::mark_started(true);
        // Once the shell is gone, so that Explorer becomes it.
        run_hidden("ping -n 3 127.0.0.1 >nul & start \"\" explorer.exe");
    }
    Ok(())
}

// ------------------------------------------------------------------ uninstall

fn uninstall(remove_settings: bool) -> Result<(), String> {
    // Give taskmgr.exe back to Windows first (asks for administrator rights).
    if crate::taskmgr::replaced() {
        let _ = crate::taskmgr::replace(false);
    }
    // The file search is for the whole PC: needs them as well.
    if crate::search::service::installed() {
        let _ = crate::settings::elevated(&["search", "0"]);
    }
    // Back to Explorer as shell and folder handler.
    crate::platform::uninstall_shell()?;
    for l in [start_menu_link(), desktop_link()].into_iter().flatten() {
        let _ = std::fs::remove_file(l);
    }
    crate::viewers::unregister();
    let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(UNINSTALL_KEY);
    let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(r"Software\Delfin");

    // If Delfin is the running shell, close it and bring Explorer back.
    let had_shell = close_running_shell();
    if had_shell || !explorer_running() {
        // (It stood in for Explorer, which wouldn't become the shell beside it.)
        crate::shell::takeover::end_host();
        crate::shell::takeover::mark_started(true);
        run_hidden("ping -n 3 127.0.0.1 >nul & start \"\" explorer.exe");
    }
    // The files can only go once this program has exited.
    let mut cmd = format!("ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"", install_dir().display());
    if remove_settings {
        if let Some(cfg) = dirs::config_dir() {
            cmd += &format!(" & rmdir /s /q \"{}\"", cfg.join("delfin").display());
        }
    }
    run_hidden(&cmd);
    Ok(())
}

// ------------------------------------------------------------------ the window

#[derive(PartialEq, Eq, Clone, Copy)]
enum Mode {
    Install,
    Uninstall,
}

enum Page {
    Options,
    Working,
    Done(Result<(), String>),
}

struct Wizard {
    ui: SetupWindow,
    mode: Mode,
    page: Page,
    opts: Options,
    remove_settings: bool,
    result: Arc<Mutex<Option<Result<(), String>>>>,
}

const DEFAULTS: Options = Options { shell: true, folders: true, start_menu: true, desktop: false, taskmgr: true };

/// `--setup --silent`: install with the default choices (shell, folders,
/// Start menu shortcut) without showing the wizard. Exit code 0 = success.
pub fn run_install_silent() -> i32 {
    match install(DEFAULTS) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

pub fn run_install() -> Result<(), slint::PlatformError> {
    run(Mode::Install)
}

pub fn run_uninstall() -> Result<(), slint::PlatformError> {
    run(Mode::Uninstall)
}

fn run(mode: Mode) -> Result<(), slint::PlatformError> {
    let ui = SetupWindow::new()?;
    let w = Rc::new(RefCell::new(Wizard { ui: ui.clone_strong(), mode, page: Page::Options, opts: DEFAULTS, remove_settings: false, result: Arc::default() }));
    w.borrow().show();

    let x = w.clone();
    ui.on_toggled(move |i, on| x.borrow_mut().toggle(i, on));
    let x = w.clone();
    ui.on_main(move || x.borrow_mut().main());
    let x = w.clone();
    ui.on_other(move || {
        // Cancel, Close or "At next sign-in": nothing more to do.
        let _ = x.borrow().ui.hide();
    });
    let x = w.clone();
    ui.on_language(move |polish| {
        crate::i18n::set_lang(if polish { Lang::Pl } else { Lang::En });
        x.borrow().show();
    });
    // While it works the window stays: closing it would leave half an install.
    let x = w.clone();
    ui.window().on_close_requested(move || match x.try_borrow().as_ref().map(|w| &w.page) {
        Ok(Page::Working) => slint::CloseRequestResponse::KeepWindowShown,
        _ => slint::CloseRequestResponse::HideWindow,
    });
    let tick = Timer::default();
    let x = w.clone();
    tick.start(TimerMode::Repeated, std::time::Duration::from_millis(100), move || {
        let mut w = x.borrow_mut();
        let done = w.result.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(r) = done {
            w.page = Page::Done(r);
            w.show();
        }
    });

    crate::ui::centre(ui.window(), 600.0, 500.0);
    crate::glass::dress(&ui);
    ui.show()?;
    crate::ui::own_title_bar(&ui, ui.get_window_title().as_str());
    let r = slint::run_event_loop();
    drop(tick);
    r
}

impl Wizard {
    fn start(&mut self, job: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.page = Page::Working;
        let slot = self.result.clone();
        std::thread::spawn(move || {
            let r = job();
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
        });
        self.show();
    }

    fn toggle(&mut self, i: i32, on: bool) {
        if self.mode == Mode::Uninstall {
            self.remove_settings = on;
        } else {
            let o = &mut self.opts;
            match i {
                0 => o.shell = on,
                1 => o.folders = on,
                2 => o.start_menu = on,
                3 => o.desktop = on,
                _ => o.taskmgr = on,
            }
            // As the shell, Delfin opens the folders too.
            o.folders |= o.shell;
        }
        self.show();
    }

    /// The main button: what it does depends on the step.
    fn main(&mut self) {
        match (self.mode, &self.page) {
            (Mode::Install, Page::Options) => {
                let o = self.opts;
                self.start(move || install(o));
            }
            (Mode::Uninstall, Page::Options) => {
                let remove = self.remove_settings;
                self.start(move || uninstall(remove));
            }
            (Mode::Install, Page::Done(Ok(()))) => {
                if self.opts.shell {
                    switch_now();
                } else {
                    let _ = Command::new(installed_exe()).spawn();
                }
                let _ = self.ui.hide();
            }
            _ => {}
        }
    }

    fn show(&self) {
        let ui = &self.ui;
        let installing = self.mode == Mode::Install;
        let mut heading = "";
        let mut text = String::new();
        let mut options: Vec<(&str, bool, bool)> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let (mut main, mut other) = ("", "");
        match &self.page {
            Page::Options if installing => {
                let o = self.opts;
                text = tr("Delfin replaces Windows Explorer: COSMIC's panel, dock, tiling and workspaces on Windows, plus the Delfin file manager.").into();
                options = vec![
                    (tr("Use Delfin as the Windows shell (panel, launcher, desktop)"), o.shell, true),
                    (tr("Open folders in Delfin instead of Explorer"), o.folders, !o.shell),
                    (tr("Start menu shortcut"), o.start_menu, true),
                    (tr("Desktop shortcut"), o.desktop, true),
                    (tr("Replace Windows Task Manager (asks for administrator rights)"), o.taskmgr, true),
                ];
                notes = vec![trf("Installs to: {}", &[&install_dir().display()]), tr("Only for your Windows account. No administrator rights needed.").into()];
                (main, other) = (tr("Install"), tr("Cancel"));
            }
            Page::Options => {
                text = tr("Remove Delfin from this computer? Windows Explorer becomes the shell and file manager again.").into();
                options = vec![(tr("Also remove my Delfin settings"), self.remove_settings, true)];
                notes = vec![tr("If Delfin is running as your shell, it closes and Explorer starts.").into()];
                (main, other) = (tr("Uninstall"), tr("Cancel"));
            }
            Page::Working => heading = if installing { tr("Installing…") } else { tr("Removing…") },
            Page::Done(Err(e)) => {
                heading = tr("Something went wrong");
                text = e.clone();
                other = tr("Close");
            }
            Page::Done(Ok(())) if !installing => {
                heading = tr("Delfin has been removed.");
                notes = vec![tr("Its files are deleted a few seconds after this window closes.").into()];
                other = tr("Close");
            }
            Page::Done(Ok(())) => {
                heading = tr("Delfin is installed.");
                if self.opts.shell {
                    text = tr("Delfin starts as your shell the next time you sign in. You can also switch right now: Explorer closes and the Delfin panel starts (open windows stay open).").into();
                    notes = vec![tr("If anything goes wrong: Ctrl+Shift+Esc → Run new task → explorer.exe").into()];
                    (main, other) = (tr("Switch now"), tr("At next sign-in"));
                } else {
                    text = tr("Open Delfin from the Start menu.").into();
                    (main, other) = (tr("Open Delfin"), tr("Close"));
                }
            }
        }
        ui.set_window_title(if installing { tr("Delfin Setup") } else { tr("Uninstall Delfin") }.into());
        ui.set_version(trf("Version {}", &[&crate::update::CURRENT]).into());
        ui.set_polish(crate::i18n::lang() == Lang::Pl);
        ui.set_heading(heading.into());
        ui.set_failed(matches!(self.page, Page::Done(Err(_))));
        ui.set_text(text.into());
        ui.set_working(matches!(self.page, Page::Working));
        let options = options.into_iter().map(|(text, on, enabled)| SetupOption { text: text.into(), on, enabled }).collect();
        ui.set_options(crate::ui::list(options));
        let notes: ModelRc<SharedString> = crate::ui::list(notes.into_iter().map(SharedString::from).collect());
        ui.set_notes(notes);
        ui.set_main_button(main.into());
        ui.set_other_button(other.into());
    }
}

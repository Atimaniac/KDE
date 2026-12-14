//! `delfin.exe --rename <path>`: a small window asking for a new name.
//!
//! The desktop is a plain Win32 window with no text fields of its own, so
//! renaming one of its icons opens this instead (F2, or Rename in its menu).

use crate::i18n::{tr, trf};
use crate::ui::RenameDialog;
use slint::ComponentHandle;
use std::path::{Path, PathBuf};

fn display_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// Rename the file; `Err` is the message to show.
fn rename(path: &Path, text: &str) -> Result<(), String> {
    let name = text.trim();
    if name.is_empty() || name.contains(|c: char| matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
        return Err(tr("Invalid name").to_string());
    }
    let new = path.with_file_name(name);
    if new == path {
        return Ok(());
    }
    let only_case = new.to_string_lossy().to_lowercase() == path.to_string_lossy().to_lowercase();
    if new.exists() && !only_case {
        return Err(tr("An item with that name already exists").to_string());
    }
    std::fs::rename(path, &new).map_err(|e| trf("Rename failed: {}", &[&e]))
}

pub fn run(path: PathBuf) -> Result<(), slint::PlatformError> {
    let ui = RenameDialog::new()?;
    let name = display_name(&path);
    let title = tr("Rename");
    ui.set_window_title(title.into());
    ui.set_prompt(trf("New name for \u{201c}{}\u{201d}:", &[&name]).into());
    ui.set_rename_text(tr("Rename").into());
    ui.set_cancel_text(tr("Cancel").into());
    ui.set_name(name.clone().into());

    // The name without its extension is selected, like Windows does (bytes, as Slint counts).
    let stem = if path.is_dir() { name.len() } else { Path::new(&name).file_stem().map(|s| s.to_string_lossy().len()).unwrap_or(name.len()) };

    let weak = ui.as_weak();
    ui.on_rename(move |text| {
        let Some(ui) = weak.upgrade() else { return };
        match rename(&path, text.as_str()) {
            Ok(()) => {
                let _ = ui.hide();
            }
            Err(e) => ui.set_error(e.into()),
        }
    });
    let weak = ui.as_weak();
    ui.on_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
    });

    crate::ui::centre(ui.window(), 420.0, 190.0);
    crate::glass::dress(&ui);
    ui.show()?;
    crate::ui::own_title_bar(&ui, title);
    ui.invoke_select_name(stem as i32);
    // Ends when the window is hidden or closed: it is the only one.
    slint::run_event_loop()
}

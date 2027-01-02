//! The menu of a program or a file in the launcher and the library.

use crate::i18n::tr;
use crate::popup::{self, item};
use crate::shell::startmenu::Launch;
use crate::shell::{pins, win};
use std::path::PathBuf;

/// What a right click on a program offers.
#[derive(Clone)]
enum Act {
    Open,
    Pin(bool),
    Location(PathBuf),
    Props(PathBuf),
    Card(PathBuf, u8),
    /// Out of its folder in COSMIC's library.
    Home,
}

/// What became of it.
pub enum Chosen {
    Nothing,
    /// Start the program, as a click does.
    Open,
    Pinned,
    /// Something else opens: the launcher is in the way.
    Elsewhere,
    Home,
}

/// The menu of a program; waits for a choice and carries it
/// out, except for starting the program. Nothing may stay borrowed.
pub fn app_menu(owner: isize, name: &str, target: &Launch, in_folder: bool) -> Chosen {
    let pinned = pins::load().iter().any(|p| p.same_target(target));
    let mut entries = vec![item(tr("Open"), "", Act::Open)];
    entries.push(item(if pinned { tr("Remove from the dock") } else { tr("Add to the dock") }, "", Act::Pin(!pinned)));
    if let Launch::Path(p) = target {
        if p.is_file() {
            entries.push(item(tr("Open file location"), "", Act::Location(p.clone())));
            entries.push(item(tr("Properties"), "", Act::Props(p.clone())));
            if let Some((text, exe, card)) = crate::settings::ease::card_entry(p) {
                entries.push(item(text, "", Act::Card(exe, card)));
            }
        }
    }
    if in_folder {
        entries.push(item(tr("Move to the library home"), "", Act::Home));
    }
    match popup::show(owner, entries) {
        None => Chosen::Nothing,
        Some(Act::Home) => Chosen::Home,
        Some(Act::Open) => Chosen::Open,
        Some(Act::Pin(on)) => {
            let mut all = pins::load();
            all.retain(|p| !p.same_target(target));
            if on {
                all.push(pins::Pin::new(name.to_string(), target.clone()));
            }
            pins::save(&all);
            Chosen::Pinned
        }
        Some(Act::Card(exe, card)) => {
            crate::settings::ease::set_card(&exe, card);
            Chosen::Nothing
        }
        Some(Act::Location(p)) => {
            win::spawn_self(p.parent());
            Chosen::Elsewhere
        }
        Some(Act::Props(p)) => {
            crate::shellops::properties(&p);
            Chosen::Elsewhere
        }
    }
}

/// The same for a file or folder that was found.
pub fn file_menu(owner: isize, p: &std::path::Path) -> Chosen {
    let entries = vec![
        item(tr("Open"), "", Act::Open),
        item(tr("Open file location"), "", Act::Location(p.to_path_buf())),
        item(tr("Properties"), "", Act::Props(p.to_path_buf())),
    ];
    match popup::show(owner, entries) {
        Some(Act::Open) => Chosen::Open,
        Some(Act::Location(p)) => {
            win::spawn_self(p.parent());
            Chosen::Elsewhere
        }
        Some(Act::Props(p)) => {
            crate::shellops::properties(&p);
            Chosen::Elsewhere
        }
        _ => Chosen::Nothing,
    }
}

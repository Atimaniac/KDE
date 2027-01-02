//! The installed apps and their icons, for the launcher and the library.

use super::image_from_rgba;
use crate::shell::startmenu::{self, AppEntry, Launch};
use crate::shell::{own, win};
use slint::Image;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// (UI thread only.)
pub struct Menu {
    apps: Vec<AppEntry>,
    /// Icons by app name (names are unique after merging).
    icons: HashMap<String, Image>,
    /// Of pins that aren't in the list.
    extra_icons: RefCell<HashMap<PathBuf, Option<Image>>>,
    /// Filled by the icon thread: (app name, w, h, RGBA).
    icon_inbox: Arc<Mutex<Vec<(String, usize, usize, Vec<u8>)>>>,
    store: Option<std::sync::mpsc::Receiver<Vec<AppEntry>>>,
    descriptions: Option<std::sync::mpsc::Receiver<Vec<(PathBuf, String)>>>,
}

impl Menu {
    pub fn new() -> Self {
        let apps = startmenu::scan();
        let paths = apps
            .iter()
            .filter_map(|a| match &a.target {
                Launch::Path(p) => Some(p.clone()),
                Launch::Cmd(_) => None,
            })
            .collect();
        let m = Menu {
            descriptions: Some(startmenu::describe(paths)),
            store: Some(startmenu::scan_store_apps()),
            apps,
            icons: HashMap::new(),
            extra_icons: RefCell::new(HashMap::new()),
            icon_inbox: Arc::new(Mutex::new(Vec::new())),
        };
        m.load_icons(m.apps.clone());
        m
    }

    /// The icon of an app, or of a pin that starts the same thing.
    pub fn icon_of(&self, name: &str, target: &Launch) -> Option<Image> {
        let same = |a: &AppEntry| match (&a.target, target) {
            (Launch::Path(a), Launch::Path(b)) => a == b,
            (Launch::Cmd(a), Launch::Cmd(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        };
        let by_name = self.icons.get(name).or_else(|| self.apps.iter().find(|a| same(a)).and_then(|a| self.icons.get(&a.name)));
        by_name.cloned().or_else(|| {
            let Launch::Path(p) = target else { return None };
            let mut extra = self.extra_icons.borrow_mut();
            extra.entry(p.clone()).or_insert_with(|| win::file_icon_rgba(p, true).and_then(|(w, h, px)| image_from_rgba(w, h, &px))).clone()
        })
    }

    /// Everything the launcher lists (to find a Store app by its package).
    pub fn apps(&self) -> &[AppEntry] {
        &self.apps
    }

    /// Read the icons of these apps on a background thread.
    fn load_icons(&self, apps: Vec<AppEntry>) {
        let inbox = self.icon_inbox.clone();
        std::thread::spawn(move || {
            unsafe {
                windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2);
            }
            let me = std::env::current_exe().ok();
            for a in apps {
                let own = if let Launch::Cmd(c) = &a.target { own::of_cmd(c) } else { None };
                if let Some(own) = own {
                    if let Some((w, h, px)) = own.icon() {
                        inbox.lock().unwrap_or_else(|p| p.into_inner()).push((a.name, w, h, px));
                    }
                    continue;
                }
                let path = match &a.target {
                    Launch::Path(p) => Some(p.clone()),
                    Launch::Cmd(c) if c == "delfin" => me.clone(),
                    Launch::Cmd(c) => super::in_path(c),
                };
                let Some(path) = path else { continue };
                if let Some((w, h, px)) = win::file_icon_rgba(&path, true) {
                    inbox.lock().unwrap_or_else(|p| p.into_inner()).push((a.name, w, h, px));
                }
            }
        });
    }

    /// Pick up finished background work. True when the list should be redrawn.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.store {
            if let Ok(store) = rx.try_recv() {
                let before: std::collections::HashSet<String> = self.apps.iter().map(|a| a.name.clone()).collect();
                startmenu::merge_store_apps(&mut self.apps, store);
                let new: Vec<AppEntry> = self.apps.iter().filter(|a| !before.contains(&a.name)).cloned().collect();
                self.load_icons(new);
                self.store = None;
                changed = true;
            }
        }
        if let Some(rx) = &self.descriptions {
            if let Ok(list) = rx.try_recv() {
                for (path, desc) in list {
                    for a in self.apps.iter_mut() {
                        if matches!(&a.target, Launch::Path(p) if *p == path) {
                            a.desc = desc.clone();
                        }
                    }
                }
                self.descriptions = None;
                changed = true;
            }
        }
        let arrived: Vec<_> = std::mem::take(&mut *self.icon_inbox.lock().unwrap_or_else(|p| p.into_inner()));
        for (name, w, h, px) in arrived {
            if let Some(img) = image_from_rgba(w, h, &px) {
                self.icons.insert(name, img);
                changed = true;
            }
        }
        changed
    }

}

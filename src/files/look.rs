//! What the icons of the file manager look like: drawn ones for most files,
//! Windows' own for programs, shortcuts and the like (read on a thread of
//! their own: a folder full of programs would otherwise stutter).

use crate::filetypes::{kind_color, kind_of, Kind};
use crate::ui::FileIconData;
use slint::{Color, Image};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

/// 0 = 16 px, 1 = 32 px, 2 = 48 px.
type Key = (PathBuf, u8);
type Pixels = (usize, usize, Vec<u8>);

pub struct Icons {
    images: HashMap<Key, Option<Image>>,
    pending: HashSet<Key>,
    ask: Sender<Key>,
    done: Receiver<(Key, Option<Pixels>)>,
    /// The user's well-known folders and their signs.
    known: Vec<(PathBuf, &'static str)>,
    /// Which ones (see `config::ICONS`), and the accent colour.
    pub set: u8,
    pub accent: u32,
}

fn color([r, g, b]: [u8; 3]) -> Color {
    Color::from_rgb_u8(r, g, b)
}

impl Icons {
    pub fn new(set: u8, accent: u32) -> Icons {
        let (ask, wanted) = channel::<Key>();
        let (tx, done) = channel();
        std::thread::Builder::new()
            .name("delfin-file-icons".into())
            .spawn(move || {
                unsafe {
                    windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2);
                }
                while let Ok(key) = wanted.recv() {
                    let px = crate::fileicons::icon_pixels(&key.0, key.1);
                    if tx.send((key, px)).is_err() {
                        break;
                    }
                    crate::pace::nudge();
                }
            })
            .ok();
        let known = [
            (dirs::desktop_dir(), "M2 5 H22 V17 H2 Z M12 17 V21 M7 21 H17"),
            (dirs::document_dir(), "M3 5 H21 M3 12 H21 M3 19 H15"),
            (dirs::download_dir(), "M12 2 V16 M6 10 L12 16 L18 10 M3 21 H21"),
            (dirs::audio_dir(), "M9 19 V4 L20 2 V17 M9 19 A3 3 0 1 1 3 19 A3 3 0 1 1 9 19 M20 17 A3 3 0 1 1 14 17 A3 3 0 1 1 20 17"),
            (dirs::picture_dir(), "M1 21 L9 9 L14 16 L17 12 L23 21 Z M16 5 A2 2 0 1 0 20 5 A2 2 0 1 0 16 5"),
            (dirs::video_dir(), "M6 3 L21 12 L6 21 Z"),
        ]
        .into_iter()
        .filter_map(|(d, sign)| Some((d?, sign)))
        .collect();
        Icons { images: HashMap::new(), pending: HashSet::new(), ask, done, known, set, accent }
    }

    /// Take the icons that are ready. True if there were any.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok((key, px)) = self.done.try_recv() {
            self.pending.remove(&key);
            let img = px.and_then(|(w, h, px)| crate::slint_shell::image_from_rgba(w, h, &px));
            self.images.insert(key, img);
            any = true;
        }
        any
    }

    pub fn folder(&self, path: &Path) -> FileIconData {
        let sign = if matches!(self.set, 1 | 2) { self.known.iter().find(|(d, _)| d == path).map_or("", |(_, s)| s) } else { "" };
        let ink = match self.set {
            1 => [0xa4, 0xb4, 0xe6],
            2 => [(self.accent >> 16) as u8, (self.accent >> 8) as u8, self.accent as u8],
            _ => kind_color(Kind::Folder),
        };
        FileIconData { kind: 0, ink: color(ink), sign: sign.into(), ..Default::default() }
    }

    /// The icon of a file or folder, shown `size` pixels wide.
    pub fn of(&mut self, path: &Path, is_dir: bool, ext: &str, size: f32) -> FileIconData {
        // (Windows' for everything, or only for what brings its own.)
        if is_dir && self.set != 3 {
            return self.folder(path);
        }
        if self.set == 3 || crate::fileicons::has_own_icon(ext) {
            let tier = if size <= 24.0 {
                0
            } else if size <= 40.0 {
                1
            } else {
                2
            };
            let key = (path.to_path_buf(), tier);
            match self.images.get(&key) {
                Some(Some(image)) => return FileIconData { kind: 4, image: image.clone(), ..Default::default() },
                Some(None) => {}
                None => {
                    if self.pending.insert(key.clone()) {
                        let _ = self.ask.send(key);
                    }
                }
            }
        }
        // (Until Windows' icon is in, and for everything else.)
        if is_dir {
            return self.folder(path);
        }
        let label: String = ext.to_uppercase().chars().take(4).collect();
        FileIconData { kind: 1, ink: color(kind_color(kind_of(ext, false))), label: label.into(), ..Default::default() }
    }

    pub fn drive() -> FileIconData {
        FileIconData { kind: 2, ..Default::default() }
    }

    /// Files used lately: a clock.
    pub fn recent() -> FileIconData {
        FileIconData { kind: 5, ..Default::default() }
    }

    pub fn computer() -> FileIconData {
        FileIconData { kind: 3, ..Default::default() }
    }
}

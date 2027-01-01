//! What is in the file that is selected: the beginning of a text, or a small
//! picture. Read on another thread, for the information panel.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

const BYTES: u64 = 24 * 1024;
const LINES: usize = 60;

#[derive(Debug, PartialEq)]
pub enum Inside {
    Text(String),
    Picture(usize, usize, Vec<u8>),
    Nothing,
}

pub struct Previews {
    /// What was asked for last.
    of: Option<PathBuf>,
    tx: Sender<(PathBuf, Inside)>,
    rx: Receiver<(PathBuf, Inside)>,
}

impl Default for Previews {
    fn default() -> Self {
        let (tx, rx) = channel();
        Previews { of: None, tx, rx }
    }
}

impl Previews {
    /// The file that is selected now. True when it is another one: what was shown must go.
    pub fn ask(&mut self, p: Option<PathBuf>) -> bool {
        if self.of == p {
            return false;
        }
        self.of = p.clone();
        if let Some(p) = p {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let i = look(&p);
                let _ = tx.send((p, i));
            });
        }
        true
    }

    /// What arrived for it.
    pub fn poll(&mut self) -> Option<Inside> {
        let mut got = None;
        while let Ok((p, i)) = self.rx.try_recv() {
            if self.of.as_ref() == Some(&p) {
                got = Some(i);
            }
        }
        got
    }
}

fn look(p: &Path) -> Inside {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let size = std::fs::metadata(p).map_or(0, |m| m.len());
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "jfif" | "gif" | "bmp" | "webp" | "ico" | "tif" | "tiff") {
        let small = (size < 60 << 20).then(|| crate::settings::sys::load_image(p, 480)).flatten();
        return small.map_or(Inside::Nothing, |(w, h, px)| Inside::Picture(w, h, px));
    }
    // (A program or a film is no text, whatever its first bytes look like.)
    use crate::filetypes::{kind_of, Kind};
    if size == 0 || !crate::shellops::is_text(&ext) && !matches!(kind_of(&ext, false), Kind::Text | Kind::Code | Kind::Other) {
        return Inside::Nothing;
    }
    let mut b = Vec::new();
    if std::fs::File::open(p).and_then(|f| f.take(BYTES).read_to_end(&mut b)).is_err() {
        return Inside::Nothing;
    }
    beginning(&b, size > BYTES, crate::shellops::is_text(&ext)).map_or(Inside::Nothing, Inside::Text)
}

/// The first lines. `cut`: the file goes on. `sure`: its name says that it is a text.
fn beginning(b: &[u8], cut: bool, sure: bool) -> Option<String> {
    // (Not half a letter at the end.)
    let mut b = b;
    if cut {
        for _ in 0..3 {
            match std::str::from_utf8(b) {
                Err(e) if e.valid_up_to() + 4 > b.len() => b = &b[..e.valid_up_to()],
                _ => break,
            }
        }
    }
    let (text, is_text, plain) = crate::edit::as_text(b);
    if !is_text || !sure && !plain {
        return None;
    }
    let lines: Vec<String> = text.lines().take(LINES).map(|l| l.replace('\t', "    ").chars().filter(|c| !c.is_control()).take(160).collect()).collect();
    let more = cut || text.lines().count() > LINES;
    let s = lines.join("\n");
    (!s.trim().is_empty()).then(|| if more { format!("{s}\n…") } else { s })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beginnings() {
        assert_eq!(beginning("a\tb\r\nżółw".as_bytes(), false, true).unwrap(), "a    b\nżółw");
        assert_eq!(beginning(&"ż".as_bytes()[..1], true, true), None, "half a letter only");
        assert_eq!(beginning(&"ab\u{17c}".as_bytes()[..3], true, true).unwrap(), "ab\n…");
        assert_eq!(beginning(b"MZ\0\0", false, false), None);
        assert_eq!(beginning(&[0xb3, 0xf3], false, false), None, "an unknown kind that isn't UTF-8");
        assert!(beginning(&[b'a', 0xb3], false, true).is_some(), "an old text file");
        assert_eq!(beginning("x\n".repeat(100).as_bytes(), false, true).unwrap().lines().count(), LINES + 1);
        assert_eq!(beginning(b" \n", false, true), None);
    }
}

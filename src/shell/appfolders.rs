//! The folders of the app library, as the user arranged them.
//!
//! A folder that comes with it is filled by kind of program; what was put in
//! or taken out by hand is written down. One of the user's own has only what
//! was put into it. What is in no folder is in the library's home.

use super::startmenu::{self, AppEntry, Category, Launch};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub name: String,
    /// Filled by itself with this kind.
    pub kind: Option<Category>,
    put_in: Vec<String>,
    taken_out: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Folders(pub Vec<Folder>);

/// (The first three are there from the beginning, as on COSMIC; the others were until 0.16.)
const KINDS: [(&str, Category); 7] = [
    ("Office", Category::Office),
    ("System", Category::System),
    ("Utilities", Category::Utilities),
    ("Internet", Category::Internet),
    ("Graphics", Category::Graphics),
    ("Games", Category::Games),
    ("Multimedia", Category::Multimedia),
];

/// What tells one program from the others.
pub fn id_of(target: &Launch) -> String {
    match target {
        Launch::Path(p) => p.to_string_lossy().to_lowercase(),
        Launch::Cmd(c) => format!("cmd:{}", c.to_lowercase()),
    }
}

impl Folder {
    fn has(&self, id: &str, kind: Option<Category>) -> bool {
        self.put_in.iter().any(|i| i == id) || self.kind.is_some() && self.kind == kind && !self.taken_out.iter().any(|i| i == id)
    }

    fn take_out(&mut self, id: &str) {
        self.put_in.retain(|i| i != id);
        if self.kind.is_some() && !self.taken_out.iter().any(|i| i == id) {
            self.taken_out.push(id.to_string());
        }
    }
}

impl Default for Folders {
    fn default() -> Self {
        Folders(KINDS[..3].iter().map(|(n, k)| Folder { name: n.to_string(), kind: Some(*k), put_in: Vec::new(), taken_out: Vec::new() }).collect())
    }
}

impl Folders {
    fn file() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("delfin").join("library.txt"))
    }

    pub fn load() -> Self {
        Self::file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| Self::read(&t)).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(f) = Self::file() else { return };
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // (Never half a file.)
        let new = f.with_extension("new");
        if std::fs::write(&new, self.write()).is_ok() {
            let _ = std::fs::rename(new, f);
        }
    }

    fn read(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()?.trim() != "library 1" {
            return None;
        }
        let mut all: Vec<Folder> = Vec::new();
        for l in lines {
            let (what, rest) = l.split_once('\t').unwrap_or((l, ""));
            match (what, all.last_mut()) {
                ("folder", _) => {
                    let (kind, name) = rest.split_once('\t').unwrap_or(("", rest));
                    let kind = KINDS.iter().find(|k| k.0 == kind).map(|k| k.1);
                    all.push(Folder { name: name.to_string(), kind, put_in: Vec::new(), taken_out: Vec::new() });
                }
                ("+", Some(f)) => f.put_in.push(rest.to_string()),
                ("-", Some(f)) => f.taken_out.push(rest.to_string()),
                _ => {}
            }
        }
        Some(Folders(all))
    }

    fn write(&self) -> String {
        let mut s = String::from("library 1\n");
        for f in &self.0 {
            let kind = KINDS.iter().find(|k| Some(k.1) == f.kind).map_or("", |k| k.0);
            s += &format!("folder\t{kind}\t{}\n", f.name);
            f.put_in.iter().for_each(|i| s += &format!("+\t{i}\n"));
            f.taken_out.iter().for_each(|i| s += &format!("-\t{i}\n"));
        }
        s
    }

    /// Is this program in the folder (None: at home, in no folder)?
    pub fn shows(&self, folder: Option<usize>, app: &AppEntry) -> bool {
        self.shows_id(folder, &id_of(&app.target), startmenu::category_of(app))
    }

    fn shows_id(&self, folder: Option<usize>, id: &str, kind: Option<Category>) -> bool {
        match folder {
            Some(i) => self.0.get(i).is_some_and(|f| f.has(id, kind)),
            None => !self.0.iter().any(|f| f.has(id, kind)),
        }
    }

    fn clean(name: &str) -> String {
        name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().chars().take(60).collect()
    }

    /// A new, empty one at the end. Its number.
    pub fn add(&mut self, name: &str) -> Option<usize> {
        let name = Self::clean(name);
        if name.is_empty() {
            return None;
        }
        self.0.push(Folder { name, kind: None, put_in: Vec::new(), taken_out: Vec::new() });
        Some(self.0.len() - 1)
    }

    pub fn rename(&mut self, i: usize, name: &str) {
        let name = Self::clean(name);
        if let Some(f) = self.0.get_mut(i).filter(|_| !name.is_empty()) {
            f.name = name;
        }
    }

    /// What was in it is at home again.
    pub fn remove(&mut self, i: usize) {
        if i < self.0.len() {
            self.0.remove(i);
        }
    }

    /// Put a program into a folder, and out of all others. None: home.
    pub fn put(&mut self, id: &str, folder: Option<usize>) {
        for (i, f) in self.0.iter_mut().enumerate() {
            if Some(i) == folder {
                f.taken_out.retain(|x| x != id);
                if !f.put_in.iter().any(|x| x == id) {
                    f.put_in.push(id.to_string());
                }
            } else {
                f.take_out(id);
            }
        }
    }

    /// Drag a folder to before the one that is number `to` now.
    pub fn reorder(&mut self, from: usize, to: usize) {
        if from < self.0.len() && to != from && to != from + 1 {
            let f = self.0.remove(from);
            self.0.insert(if to > from { to - 1 } else { to }.min(self.0.len()), f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORD: (&str, Option<Category>) = (r"c:\word.lnk", Some(Category::Office));
    const TOOL: (&str, Option<Category>) = (r"c:\tool.lnk", None);

    fn places(f: &Folders, app: (&str, Option<Category>)) -> Vec<Option<usize>> {
        std::iter::once(None).chain((0..f.0.len()).map(Some)).filter(|p| f.shows_id(*p, app.0, app.1)).collect()
    }

    #[test]
    fn putting_and_taking() {
        let mut f = Folders::default();
        assert_eq!(places(&f, WORD), [Some(0)]);
        assert_eq!(places(&f, TOOL), [None]);
        let own = f.add("  Moje\tgry ").unwrap();
        assert_eq!(f.0[own].name, "Moje gry");
        assert_eq!(f.add(" \n"), None);
        f.put(WORD.0, Some(own));
        f.put(TOOL.0, Some(own));
        assert_eq!(places(&f, WORD), [Some(own)]);
        assert_eq!(places(&f, TOOL), [Some(own)]);
        f.put(WORD.0, None);
        assert_eq!(places(&f, WORD), [None]);
        f.put(WORD.0, Some(0));
        assert_eq!(places(&f, WORD), [Some(0)]);
        // A folder that is gone leaves its programs at home.
        f.remove(own);
        assert_eq!(places(&f, TOOL), [None]);
    }

    #[test]
    fn written_and_read() {
        let mut f = Folders::default();
        f.add("Zażółć");
        f.put(WORD.0, Some(3));
        f.reorder(3, 0);
        assert_eq!(f.0[0].name, "Zażółć");
        f.reorder(0, 3);
        assert_eq!(f.0[2].name, "Zażółć");
        assert_eq!(Folders::read(&f.write()), Some(f.clone()));
        f.reorder(2, 3);
        assert_eq!(f.0[2].name, "Zażółć");
        assert_eq!(Folders::read("rubbish"), None);
        f.0.clear();
        assert_eq!(Folders::read(&f.write()), Some(f));
    }
}

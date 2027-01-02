//! One folder view: its listing (read on a worker thread), selection, history,
//! and where each item is on screen. A tab holds one, or two in split view.

use crate::config::{Config, ViewMode};
use crate::fsops::{self, Entry};
use crate::ui::FileItem;
use slint::VecModel;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

/// How long opening a folder may hold up the window. Nearly every folder is
/// read faster than this and shows at once; a slow one (network drive, a disk
/// waking up, tens of thousands of files) carries on in the background.
const LOAD_WAIT: Duration = Duration::from_millis(40);

/// A folder listing from the worker thread.
struct Loaded {
    seq: u64,
    entries: Result<Vec<Entry>, String>,
    space: Option<(u64, u64)>,
}

/// Where the items of a view go (logical pixels, from the top left of the list).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub cols: usize,
    pub cell_w: f32,
    pub cell_h: f32,
    pub icon: f32,
    /// Details view: the width of the Name column.
    pub name_w: f32,
}

const GAP: f32 = 2.0;
/// Room for the scroll bar.
const BAR: f32 = 14.0;

impl Grid {
    pub fn new(view: ViewMode, icon_size: f32, width: f32) -> Grid {
        let avail = (width - BAR).max(50.0);
        match view {
            ViewMode::Details => Grid { cols: 1, cell_w: avail, cell_h: 24.0, icon: 18.0, name_w: (avail - 90.0 - 140.0 - 140.0).max(160.0) },
            ViewMode::Compact => {
                let icon = (icon_size * 0.45).clamp(16.0, 48.0).round();
                let w = 230.0_f32.min(avail);
                let cols = (((avail + GAP) / (w + GAP)).floor() as usize).max(1);
                Grid { cols, cell_w: w, cell_h: icon + 8.0, icon, name_w: 0.0 }
            }
            ViewMode::Icons => {
                let icon = icon_size.round();
                let w = (icon + 44.0).max(96.0);
                let cols = (((avail + GAP) / (w + GAP)).floor() as usize).max(1);
                let cell_w = ((avail - GAP * (cols as f32 - 1.0)) / cols as f32).floor();
                Grid { cols, cell_w, cell_h: icon + 50.0, icon, name_w: 0.0 }
            }
        }
    }

    pub fn row_h(&self) -> f32 {
        self.cell_h + GAP
    }

    /// Left and top of item `i`, before scrolling.
    pub fn place(&self, i: usize) -> (f32, f32) {
        ((i % self.cols) as f32 * (self.cell_w + GAP), (i / self.cols) as f32 * self.row_h())
    }

    pub fn height(&self, n: usize) -> f32 {
        n.div_ceil(self.cols) as f32 * self.row_h()
    }

    /// The item at a point of the (unscrolled) list.
    pub fn at(&self, x: f32, y: f32, n: usize) -> Option<usize> {
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (col, row) = ((x / (self.cell_w + GAP)) as usize, (y / self.row_h()) as usize);
        let i = row * self.cols + col;
        if col >= self.cols || i >= n {
            return None;
        }
        let (left, top) = self.place(i);
        (x < left + self.cell_w && y < top + self.cell_h).then_some(i)
    }

    /// The items that can be seen at this scroll position.
    pub fn visible(&self, scroll: f32, height: f32, n: usize) -> std::ops::Range<usize> {
        let first = (scroll / self.row_h()).floor().max(0.0) as usize * self.cols;
        let last = ((scroll + height) / self.row_h()).ceil().max(0.0) as usize * self.cols;
        first.min(n)..last.min(n)
    }
}

pub struct Pane {
    pub cwd: PathBuf,
    history: Vec<PathBuf>,
    hist_pos: usize,
    pub entries: Vec<Entry>,
    /// Indices into `entries`, filtered + sorted.
    pub visible: Vec<usize>,
    pub selected: HashSet<PathBuf>,
    pub anchor: Option<usize>,
    pub cursor: Option<usize>,
    pub hover: Option<usize>,
    pub filter: String,
    pub error: Option<String>,
    /// Bring this item into view at the next layout.
    pub scroll_to: Option<usize>,
    pub scroll: f32,
    pub space: Option<(u64, u64)>,
    load_tx: Sender<Loaded>,
    load_rx: Receiver<Loaded>,
    /// Number of the newest listing asked for; older answers are dropped.
    load_seq: u64,
    /// Since when the folder has been loading in the background.
    pub loading: Option<Instant>,
    /// Select this once the listing is in.
    pending_select: Option<PathBuf>,
    /// What the window shows of it: the items on screen.
    pub items: Rc<VecModel<FileItem>>,
}

impl Pane {
    pub fn new(dir: PathBuf, cfg: &Config) -> Self {
        let (load_tx, load_rx) = channel();
        let mut p = Pane {
            cwd: dir.clone(),
            history: vec![dir],
            hist_pos: 0,
            entries: Vec::new(),
            visible: Vec::new(),
            selected: HashSet::new(),
            anchor: None,
            cursor: None,
            hover: None,
            filter: String::new(),
            error: None,
            scroll_to: None,
            scroll: 0.0,
            space: None,
            load_tx,
            load_rx,
            load_seq: 0,
            loading: None,
            pending_select: None,
            items: Rc::new(VecModel::default()),
        };
        p.load(cfg, true);
        p
    }

    /// Read the folder again, keeping what is shown until the new listing is in.
    pub fn reload(&mut self, cfg: &Config) {
        self.load(cfg, false);
    }

    /// Read the folder on a worker thread. The window waits `LOAD_WAIT` for it;
    /// after that the listing arrives through `poll`. `fresh`: another folder
    /// than the one shown, so what is shown must go.
    fn load(&mut self, cfg: &Config, fresh: bool) {
        self.load_seq += 1;
        let (seq, dir, tx) = (self.load_seq, self.cwd.clone(), self.load_tx.clone());
        std::thread::spawn(move || {
            // "This PC", or a phone or the like: the shell lists it.
            if crate::device::is_device(&dir) {
                // (What is found so far is shown while the rest is read.)
                let part = tx.clone();
                let entries = crate::device::list_with(&dir, &mut |found| {
                    let _ = part.send(Loaded { seq, entries: Ok(found.to_vec()), space: None });
                    crate::pace::nudge();
                });
                let _ = tx.send(Loaded { seq, entries, space: None });
                crate::pace::nudge();
                return;
            }
            if crate::recent::is_root(&dir) {
                let _ = tx.send(Loaded { seq, entries: Ok(crate::recent::list()), space: None });
                crate::pace::nudge();
                return;
            }
            // An archive, or a folder in one.
            let inside = if dir.is_dir() { None } else { crate::inside::split(&dir) };
            let space = crate::platform::space(inside.as_ref().and_then(|i| i.0.parent()).unwrap_or(&dir));
            let entries = match inside {
                Some((archive, inner)) => crate::inside::list(&archive, &inner),
                None => fsops::list_dir(&dir).map_err(|e| e.to_string()),
            };
            let _ = tx.send(Loaded { seq, entries, space });
            crate::pace::nudge();
        });
        let deadline = Instant::now() + LOAD_WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.load_rx.recv_timeout(left) {
                Ok(l) if l.seq == self.load_seq => {
                    self.take_loaded(l, cfg);
                    return;
                }
                Ok(_) => continue,
                Err(_) => break,
            }
        }
        if fresh {
            self.entries.clear();
            self.visible.clear();
            self.error = None;
            self.space = None;
        }
        if self.loading.is_none() {
            self.loading = Some(Instant::now());
        }
    }

    /// Take a listing that finished in the background. True if there was one.
    pub fn poll(&mut self, cfg: &Config) -> bool {
        let mut newest = None;
        while let Ok(l) = self.load_rx.try_recv() {
            if l.seq == self.load_seq {
                newest = Some(l);
            }
        }
        let any = newest.is_some();
        if let Some(l) = newest {
            self.take_loaded(l, cfg);
        }
        any
    }

    fn take_loaded(&mut self, l: Loaded, cfg: &Config) {
        self.loading = None;
        match l.entries {
            Ok(v) => {
                self.entries = v;
                self.error = None;
            }
            Err(e) => {
                self.entries.clear();
                self.error = Some(e);
            }
        }
        self.space = l.space;
        self.refilter(cfg);
        let existing: HashSet<&PathBuf> = self.entries.iter().map(|e| &e.path).collect();
        self.selected.retain(|p| existing.contains(p));
        if let Some(p) = self.pending_select.take() {
            self.select_path(&p);
        }
    }

    /// Select one item and scroll to it; false if it isn't listed.
    fn select_path(&mut self, p: &Path) -> bool {
        let found = self.visible.iter().position(|&i| self.entries[i].path == p);
        if let Some(i) = found {
            self.select_only(i);
            self.scroll_to = Some(i);
        }
        found.is_some()
    }

    /// Select an item now, or as soon as the folder's listing is in.
    pub fn select_when_loaded(&mut self, p: &Path) {
        if !self.select_path(p) && self.loading.is_some() {
            self.pending_select = Some(p.to_path_buf());
        }
    }

    pub fn refilter(&mut self, cfg: &Config) {
        let f = self.filter.to_lowercase();
        let entries = &self.entries;
        let mut vis: Vec<usize> = (0..entries.len())
            .filter(|&i| {
                let e = &entries[i];
                (cfg.show_hidden || !e.hidden) && (f.is_empty() || e.name.to_lowercase().contains(&f))
            })
            .collect();
        // (The files used lately come in their order.)
        let lately = crate::recent::is_root(&self.cwd) && cfg.sort == crate::fsops::SortBy::Name;
        if !lately {
            vis.sort_by(|&a, &b| fsops::compare(&entries[a], &entries[b], cfg.sort, cfg.sort_asc, cfg.folders_first));
        }
        self.visible = vis;
        let n = self.visible.len();
        self.anchor = self.anchor.filter(|&a| a < n);
        self.cursor = self.cursor.filter(|&c| c < n);
        self.hover = None;
    }

    /// The `vi`-th item shown.
    pub fn ent(&self, vi: usize) -> &Entry {
        &self.entries[self.visible[vi]]
    }

    fn go(&mut self, p: PathBuf, cfg: &Config) {
        self.cwd = p;
        self.filter.clear();
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
        self.hover = None;
        self.scroll = 0.0;
        self.scroll_to = None;
        self.pending_select = None;
        self.load(cfg, true);
    }

    pub fn navigate(&mut self, p: PathBuf, cfg: &Config) {
        if p == self.cwd {
            return;
        }
        let prev = self.cwd.clone();
        self.history.truncate(self.hist_pos + 1);
        self.history.push(p.clone());
        self.hist_pos = self.history.len() - 1;
        self.go(p, cfg);
        // Going up: highlight the folder we came from, like Dolphin.
        self.select_when_loaded(&prev);
    }

    pub fn can_back(&self) -> bool {
        self.hist_pos > 0
    }

    pub fn can_forward(&self) -> bool {
        self.hist_pos + 1 < self.history.len()
    }

    pub fn back(&mut self, cfg: &Config) {
        if self.can_back() {
            self.hist_pos -= 1;
            self.go(self.history[self.hist_pos].clone(), cfg);
        }
    }

    pub fn forward(&mut self, cfg: &Config) {
        if self.can_forward() {
            self.hist_pos += 1;
            self.go(self.history[self.hist_pos].clone(), cfg);
        }
    }

    pub fn up(&mut self, cfg: &Config) {
        // (Above a drive is "This PC"; above that, nothing.)
        if crate::device::is_root(&self.cwd) || crate::recent::is_root(&self.cwd) {
            return;
        }
        if self.cwd.parent().is_none() && self.cwd.is_dir() {
            return self.navigate(PathBuf::from(crate::device::ROOT), cfg);
        }
        if let Some(parent) = self.cwd.parent().map(Path::to_path_buf) {
            self.navigate(parent, cfg);
        }
    }

    pub fn is_selected(&self, vi: usize) -> bool {
        self.selected.contains(&self.ent(vi).path)
    }

    pub fn select_only(&mut self, vi: usize) {
        self.selected.clear();
        let p = self.ent(vi).path.clone();
        self.selected.insert(p);
        self.anchor = Some(vi);
        self.cursor = Some(vi);
    }

    pub fn select_range(&mut self, a: usize, b: usize, keep: bool) {
        if !keep {
            self.selected.clear();
        }
        for i in a.min(b)..=a.max(b) {
            let p = self.ent(i).path.clone();
            self.selected.insert(p);
        }
    }

    pub fn click_select(&mut self, vi: usize, ctrl: bool, shift: bool) {
        if let (true, Some(a)) = (shift, self.anchor) {
            self.select_range(a, vi, ctrl);
            self.cursor = Some(vi);
        } else if ctrl {
            let p = self.ent(vi).path.clone();
            if !self.selected.remove(&p) {
                self.selected.insert(p);
            }
            self.anchor = Some(vi);
            self.cursor = Some(vi);
        } else {
            self.select_only(vi);
        }
    }

    pub fn select_all(&mut self) {
        self.selected = self.visible.iter().map(|&i| self.entries[i].path.clone()).collect();
    }

    /// Move the cursor by so many items (arrows, Page Up / Down, Home, End).
    pub fn move_cursor(&mut self, delta: i64, extend: bool) {
        let n = self.visible.len();
        if n == 0 {
            return;
        }
        let new = match self.cursor {
            None => 0,
            Some(c) => (c as i64 + delta).clamp(0, n as i64 - 1) as usize,
        };
        if extend {
            let a = self.anchor.unwrap_or(new);
            self.select_range(a, new, false);
            self.anchor = Some(a);
            self.cursor = Some(new);
        } else {
            self.select_only(new);
        }
        self.scroll_to = Some(new);
    }

    /// Jump to the first item whose name starts with `typed`.
    pub fn type_ahead(&mut self, typed: &str) {
        let n = self.visible.len();
        if n == 0 {
            return;
        }
        // The same letter again and again steps through the items that start with it.
        let mut chars = typed.chars();
        let first = chars.next();
        let repeated = typed.chars().count() > 1 && chars.all(|c| Some(c) == first);
        let (prefix, start) = match (repeated, first) {
            (true, Some(c)) => (c.to_string(), self.cursor.map_or(0, |c| c + 1)),
            _ => (typed.to_string(), 0),
        };
        let hit = (0..n).map(|k| (start + k) % n).find(|&i| self.ent(i).name.to_lowercase().starts_with(&prefix));
        if let Some(i) = hit {
            self.select_only(i);
            self.scroll_to = Some(i);
        }
    }

    /// Selected entries in display order: (path, is_dir)
    pub fn selection(&self) -> Vec<(PathBuf, bool)> {
        self.visible
            .iter()
            .map(|&i| &self.entries[i])
            .filter(|e| self.selected.contains(&e.path))
            .map(|e| (e.path.clone(), e.is_dir))
            .collect()
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selection().into_iter().map(|(p, _)| p).collect()
    }

    /// Keep the scroll position inside the list, and the wanted item in view.
    pub fn settle_scroll(&mut self, g: &Grid, height: f32) {
        let n = self.visible.len();
        if height > 0.0 {
            if let Some(i) = self.scroll_to.take().filter(|&i| i < n) {
                let top = g.place(i).1;
                if top < self.scroll {
                    self.scroll = top;
                } else if top + g.row_h() > self.scroll + height {
                    self.scroll = top + g.row_h() - height;
                }
            }
        }
        self.scroll = self.scroll.clamp(0.0, (g.height(n) - height).max(0.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_fill_the_width() {
        let g = Grid::new(ViewMode::Icons, 64.0, 1000.0);
        assert_eq!(g.cols, 8);
        assert!(g.cell_w * 8.0 + GAP * 7.0 <= 1000.0 - BAR);
        assert_eq!(g.at(5.0, 5.0, 20), Some(0));
        assert_eq!(g.at(g.cell_w + GAP + 1.0, g.row_h() + 1.0, 20), Some(9));
        // In the gap between two items, beside them, and past the last one.
        assert_eq!(g.at(g.cell_w + 1.0, 5.0, 20), None);
        assert_eq!(g.at(995.0, 5.0, 20), None);
        assert_eq!(g.at(5.0, g.row_h() * 3.0, 20), None);
        assert_eq!(g.at(-1.0, 5.0, 20), None);
    }

    #[test]
    fn only_what_is_seen() {
        let g = Grid::new(ViewMode::Details, 64.0, 800.0);
        assert_eq!(g.cols, 1);
        assert_eq!(g.visible(0.0, 260.0, 1000), 0..10);
        assert_eq!(g.visible(30.0, 260.0, 1000), 1..12);
        assert_eq!(g.visible(0.0, 260.0, 3), 0..3);
        assert_eq!(g.height(1000), 26000.0);
    }

    /// A folder of its own, so the test needs no other files.
    fn pane(names: &[&str]) -> (Pane, Config, PathBuf) {
        let dir = std::env::temp_dir().join(format!("delfin-pane-{}-{}", std::process::id(), names.len()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in names {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let cfg = Config::default();
        let mut p = Pane::new(dir.clone(), &cfg);
        while p.loading.is_some() {
            p.poll(&cfg);
        }
        (p, cfg, dir)
    }

    #[test]
    fn selecting() {
        let (mut p, _, dir) = pane(&["a.txt", "b.txt", "beta.txt", "c.txt"]);
        assert_eq!(p.visible.len(), 4);
        p.click_select(1, false, false);
        p.click_select(3, false, true);
        assert_eq!(p.selected.len(), 3);
        p.click_select(2, true, false);
        assert_eq!(p.selected_paths(), vec![dir.join("b.txt"), dir.join("c.txt")]);
        p.move_cursor(-1, false);
        assert_eq!(p.selected_paths(), vec![dir.join("b.txt")]);
        // "b" again and again: from one to the next, and round.
        p.type_ahead("bb");
        assert_eq!(p.cursor, Some(2));
        p.type_ahead("bbb");
        assert_eq!(p.cursor, Some(1));
        p.type_ahead("be");
        assert_eq!(p.cursor, Some(2));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scrolls_to_the_item() {
        let (mut p, _, dir) = pane(&["1", "2", "3", "4", "5"]);
        let g = Grid::new(ViewMode::Details, 64.0, 800.0);
        p.scroll_to = Some(4);
        p.settle_scroll(&g, 52.0);
        assert_eq!(p.scroll, 78.0);
        p.scroll_to = Some(0);
        p.settle_scroll(&g, 52.0);
        assert_eq!(p.scroll, 0.0);
        p.scroll = 1000.0;
        p.settle_scroll(&g, 52.0);
        assert_eq!(p.scroll, 78.0);
        let _ = std::fs::remove_dir_all(dir);
    }
}

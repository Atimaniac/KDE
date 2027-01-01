//! `delfin.exe --edit [file]`: a plain text editor. The file keeps its encoding
//! and its line ends. Very large files are only shown, line by line.

use crate::i18n::{tr, trf};
use crate::popup::{item, Entry};
use crate::ui::{Editor, EditorText};
use slint::{ComponentHandle, ModelRc, SharedString, Timer, VecModel};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

/// Larger files (in bytes of text) are only shown: each key would draw all of it again.
const MAX_EDIT: usize = 256 * 1024;
/// Larger ones aren't opened at all.
const MAX_OPEN: u64 = 300 << 20;

// ---------------------------------------------------------------- encodings

#[derive(Clone, Copy, PartialEq, Debug)]
enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// Windows' own for the language (1250 for Polish).
    Ansi,
}

impl Encoding {
    fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 (BOM)",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Ansi => "ANSI",
        }
    }
}

fn from_ansi(b: &[u8]) -> String {
    use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_ACP};
    unsafe {
        let n = MultiByteToWideChar(CP_ACP, 0, b.as_ptr(), b.len() as i32, std::ptr::null_mut(), 0);
        let mut w = vec![0u16; n.max(0) as usize];
        MultiByteToWideChar(CP_ACP, 0, b.as_ptr(), b.len() as i32, w.as_mut_ptr(), n);
        String::from_utf16_lossy(&w)
    }
}

/// None when a letter isn't in that encoding.
fn to_ansi(s: &str) -> Option<Vec<u8>> {
    use windows_sys::Win32::Globalization::{WideCharToMultiByte, CP_ACP, WC_NO_BEST_FIT_CHARS};
    let w: Vec<u16> = s.encode_utf16().collect();
    if w.is_empty() {
        return Some(Vec::new());
    }
    unsafe {
        let mut lost = 0i32;
        let n = WideCharToMultiByte(CP_ACP, WC_NO_BEST_FIT_CHARS, w.as_ptr(), w.len() as i32, std::ptr::null_mut(), 0, std::ptr::null(), &mut lost);
        let mut b = vec![0u8; n.max(0) as usize];
        WideCharToMultiByte(CP_ACP, WC_NO_BEST_FIT_CHARS, w.as_ptr(), w.len() as i32, b.as_mut_ptr(), n, std::ptr::null(), &mut lost);
        (lost == 0 && n > 0).then_some(b)
    }
}

fn utf16(b: &[u8], big: bool) -> String {
    let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
    String::from_utf16_lossy(&units)
}

/// The text (its lines end with `\n`), how it was written, whether the lines
/// ended as Windows ends them, and whether it looks like text at all.
fn decode(b: &[u8]) -> (String, Encoding, bool, bool) {
    let (text, enc) = match b {
        [0xEF, 0xBB, 0xBF, rest @ ..] => (String::from_utf8_lossy(rest).into_owned(), Encoding::Utf8Bom),
        [0xFF, 0xFE, rest @ ..] => (utf16(rest, false), Encoding::Utf16Le),
        [0xFE, 0xFF, rest @ ..] => (utf16(rest, true), Encoding::Utf16Be),
        _ => match std::str::from_utf8(b) {
            Ok(s) => (s.to_string(), Encoding::Utf8),
            Err(_) => (from_ansi(b), Encoding::Ansi),
        },
    };
    let is_text = !text.contains('\0');
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    // (A new file gets Windows' line ends.)
    let windows = crlf > 0 && crlf >= lf || crlf + lf == 0;
    (text.replace("\r\n", "\n").replace('\r', "\n"), enc, windows, is_text)
}

/// For others that show a text: the text, whether it is one, and whether it is plain UTF-8 or marked as something else.
pub fn as_text(b: &[u8]) -> (String, bool, bool) {
    let (text, enc, _, is_text) = decode(b);
    (text, is_text, enc != Encoding::Ansi)
}

/// Err: the encoding has no such letters.
fn encode(s: &str, enc: Encoding, windows: bool) -> Result<Vec<u8>, ()> {
    let s = if windows { s.replace('\n', "\r\n") } else { s.to_string() };
    Ok(match enc {
        Encoding::Utf8 => s.into_bytes(),
        Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF], s.as_bytes()].concat(),
        Encoding::Utf16Le => [0xFEFFu16].into_iter().chain(s.encode_utf16()).flat_map(u16::to_le_bytes).collect(),
        Encoding::Utf16Be => [0xFEFFu16].into_iter().chain(s.encode_utf16()).flat_map(u16::to_be_bytes).collect(),
        Encoding::Ansi => to_ansi(&s).ok_or(())?,
    })
}

/// Write it beside the file first, then swap: a full disk or a crash never
/// leaves half a file. The file keeps its rights and attributes.
fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
    let e = |e: std::io::Error| e.to_string();
    if !path.exists() {
        return std::fs::write(path, bytes).map_err(e);
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".delfin-{}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    if std::fs::write(&tmp, bytes).is_ok() {
        let w = |p: &Path| crate::shell::win::wide(p.as_os_str());
        let ok = unsafe { ReplaceFileW(w(path).as_ptr(), w(&tmp).as_ptr(), std::ptr::null(), 0x2 /* REPLACEFILE_IGNORE_MERGE_ERRORS */, std::ptr::null(), std::ptr::null()) };
        if ok != 0 {
            return Ok(());
        }
    }
    let _ = std::fs::remove_file(&tmp);
    // A folder that takes no new files, or a file system without swapping.
    std::fs::write(path, bytes).map_err(e)
}

// ---------------------------------------------------------------- text

/// Where `needle` is, upper and lower case alike.
fn find_all(text: &str, needle: &str) -> Vec<(usize, usize)> {
    let low: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if low.is_empty() {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        // As many letters of the text as make up the needle.
        let (mut k, mut j) = (0, i);
        while k < low.len() && j < chars.len() {
            let mut same = true;
            for c in chars[j].1.to_lowercase() {
                same &= k < low.len() && low[k] == c;
                k += 1;
            }
            if !same {
                break;
            }
            j += 1;
            if k == low.len() {
                break;
            }
        }
        if k == low.len() && j > i && chars[j - 1].1.to_lowercase().last() == low.last().copied() && matches_at(&chars[i..j], &low) {
            out.push((chars[i].0, chars.get(j).map_or(text.len(), |c| c.0)));
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

fn matches_at(chars: &[(usize, char)], low: &[char]) -> bool {
    chars.iter().flat_map(|c| c.1.to_lowercase()).eq(low.iter().copied())
}

/// Line and column (both from 1) of a byte offset.
fn place(text: &str, at: usize) -> (usize, usize) {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let before = &text[..at];
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    (before.matches('\n').count() + 1, before[start..].chars().count() + 1)
}

/// Where a line (from 1) begins.
fn line_start(text: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    text.match_indices('\n').nth(line - 2).map_or(text.len(), |(i, _)| i + 1)
}

/// One step back or forward.
struct Change {
    at: usize,
    removed: String,
    added: String,
    /// The caret before it.
    caret: usize,
    when: Instant,
}

/// What differs between two texts: where, what went, what came.
fn change(old: &str, new: &str) -> Option<(usize, String, String)> {
    if old == new {
        return None;
    }
    let mut a = old.bytes().zip(new.bytes()).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(a) || !new.is_char_boundary(a) {
        a -= 1;
    }
    let most = old.len().min(new.len()) - a;
    let mut z = old.bytes().rev().zip(new.bytes().rev()).take(most).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(old.len() - z) || !new.is_char_boundary(new.len() - z) {
        z -= 1;
    }
    Some((a, old[a..old.len() - z].to_string(), new[a..new.len() - z].to_string()))
}

// ---------------------------------------------------------------- the window

#[derive(Clone, Copy, PartialEq)]
enum After {
    Close,
    Open,
}

struct Edit {
    ui: Editor,
    path: Option<PathBuf>,
    encoding: Encoding,
    windows_ends: bool,
    /// What the window shows, to see what an edit changed.
    text: String,
    saved: String,
    /// The file as it was when read or written.
    stamp: Option<SystemTime>,
    back: Vec<Change>,
    forward: Vec<Change>,
    lines: Vec<String>,
    hits: Vec<(usize, usize)>,
    after: Option<After>,
    /// Asked once whether to write over a file that another program changed.
    warned: bool,
    note_gen: u32,
}

#[derive(Clone)]
enum Act {
    New,
    Open,
    SaveAs,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    All,
    OpenWith,
    Encode(Encoding),
    Ends(bool),
    Zoom(i32),
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

impl Edit {
    fn dirty(&self) -> bool {
        self.text != self.saved
    }

    fn show_title(&self) {
        let name = self.path.as_deref().map(file_name).unwrap_or_else(|| tr("Untitled").to_string());
        let t: SharedString = if self.dirty() { format!("{name} •") } else { name }.into();
        if self.ui.get_file_title() != t {
            self.ui.set_file_title(t);
        }
    }

    fn show_facts(&self) {
        let ends = if self.windows_ends { "Windows (CRLF)" } else { "Unix (LF)" };
        self.ui.set_facts(format!("{} · {ends}", self.encoding.name()).into());
    }

    fn show_place(&self) {
        if self.ui.get_only_read() {
            return self.ui.set_place(trf("{} lines, only to read: the file is too large to edit", &[&self.lines.len()]).into());
        }
        let (a, b) = (self.ui.get_anchor().max(0) as usize, self.ui.get_caret().max(0) as usize);
        let (line, column) = place(&self.text, b);
        let mut t = trf("Line {}, column {}", &[&line, &column]);
        let (from, to) = (a.min(b), a.max(b).min(self.text.len()));
        if from < to && self.text.is_char_boundary(from) && self.text.is_char_boundary(to) {
            t = format!("{t}   {}", trf("{} characters selected", &[&self.text[from..to].chars().count()]));
        }
        self.ui.set_place(t.into());
    }

    fn say(&mut self, text: String) {
        self.ui.set_note(text.into());
        self.note_gen += 1;
    }

    /// Put another text in the window, as one step that can be taken back.
    fn put(&mut self, new: String, from: usize, to: usize) {
        self.record(&new, from);
        self.text = new;
        self.ui.set_text(self.text.as_str().into());
        self.ui.invoke_select(from as i32, to as i32);
        self.changed();
    }

    fn record(&mut self, new: &str, caret: usize) {
        let Some((at, removed, added)) = change(&self.text, new) else { return };
        self.forward.clear();
        // Letters typed one after another are one step.
        if let Some(last) = self.back.last_mut() {
            let goes_on = removed.is_empty() && last.removed.is_empty() && last.at + last.added.len() == at;
            if goes_on && added.chars().count() == 1 && !added.contains(['\n', ' ']) && last.when.elapsed() < Duration::from_millis(1200) {
                last.added.push_str(&added);
                last.when = Instant::now();
                return;
            }
        }
        self.back.push(Change { at, removed, added, caret, when: Instant::now() });
        if self.back.len() > 2000 {
            self.back.remove(0);
        }
    }

    fn step(&mut self, back: bool) {
        let Some(c) = (if back { self.back.pop() } else { self.forward.pop() }) else { return };
        let (go, come) = if back { (&c.added, &c.removed) } else { (&c.removed, &c.added) };
        let new = format!("{}{come}{}", &self.text[..c.at], &self.text[c.at + go.len()..]);
        let end = c.at + come.len();
        self.text = new;
        self.ui.set_text(self.text.as_str().into());
        let caret = if back && come.is_empty() { c.caret.min(end) } else { end };
        self.ui.invoke_select(caret as i32, caret as i32);
        if back {
            self.forward.push(c);
        } else {
            self.back.push(c);
        }
        self.changed();
    }

    /// The window's text was edited there.
    fn edited(&mut self) {
        let new = self.ui.get_text().to_string();
        let caret = self.ui.get_caret().max(0) as usize;
        self.record(&new, caret.saturating_sub(1));
        self.text = new;
        self.changed();
    }

    fn changed(&mut self) {
        self.show_title();
        self.show_place();
        if self.ui.get_finding() {
            self.look(false);
        }
    }

    fn load(&mut self, path: &Path) {
        let meta = std::fs::metadata(path).ok();
        if meta.as_ref().is_some_and(|m| m.len() > MAX_OPEN) {
            return self.say(tr("The file is too large").into());
        }
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            // `delfin --edit new.txt`: it is made when saved.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return self.say(trf("Cannot open {}: {}", &[&file_name(path), &e])),
        };
        let (text, encoding, windows_ends, is_text) = decode(&bytes);
        (self.encoding, self.windows_ends) = (encoding, windows_ends);
        self.path = Some(path.to_path_buf());
        self.stamp = meta.and_then(|m| m.modified().ok());
        self.back.clear();
        self.forward.clear();
        self.hits.clear();
        self.warned = false;
        // (What isn't text would be damaged by saving it.)
        let only_read = text.len() > MAX_EDIT || !is_text;
        self.ui.set_only_read(only_read);
        if only_read {
            self.lines = text.lines().map(|l| l.chars().filter(|c| *c != '\0').take(2000).collect::<String>().replace('\t', "    ")).collect();
            self.text.clear();
            self.ui.set_text("".into());
            self.ui.set_line(-1);
            let rows: Vec<SharedString> = self.lines.iter().map(|l| l.as_str().into()).collect();
            self.ui.set_lines(ModelRc::new(VecModel::from(rows)));
        } else {
            self.lines.clear();
            self.ui.set_lines(ModelRc::default());
            self.text = text;
            self.ui.set_text(self.text.as_str().into());
            self.ui.invoke_select(0, 0);
            self.ui.invoke_to_top();
        }
        self.saved = self.text.clone();
        self.show_title();
        self.show_facts();
        self.show_place();
        self.say(if is_text { String::new() } else { tr("This isn't a text file").into() });
    }

    /// True when it is on the disk now.
    fn save(&mut self, path: PathBuf) -> bool {
        // Changed by another program since? Say so; the second time means it.
        let now = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if self.path.as_ref() == Some(&path) && self.stamp.is_some() && now.is_some() && now != self.stamp && !self.warned {
            self.warned = true;
            self.say(tr("Another program changed this file. Save again to overwrite it.").into());
            return false;
        }
        let bytes = match encode(&self.text, self.encoding, self.windows_ends) {
            Ok(b) => b,
            Err(()) => {
                // Never lose letters: the file becomes UTF-8.
                self.encoding = Encoding::Utf8;
                self.show_facts();
                encode(&self.text, Encoding::Utf8, self.windows_ends).unwrap_or_default()
            }
        };
        match write(&path, &bytes) {
            Ok(()) => {
                self.stamp = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                self.path = Some(path);
                self.saved = self.text.clone();
                self.warned = false;
                self.show_title();
                self.say(tr("Saved").into());
                true
            }
            Err(e) => {
                self.say(trf("Couldn't save: {}", &[&e]));
                false
            }
        }
    }

    // ------------------------------------------------------------ finding

    /// All places where the searched text is. `:120` is a line.
    fn look(&mut self, jump: bool) {
        let needle = self.ui.get_needle().to_string();
        if let Some(n) = needle.strip_prefix(':') {
            self.hits.clear();
            self.ui.set_found("".into());
            if let (true, Ok(n)) = (jump, n.trim().parse::<usize>()) {
                self.to_line(n);
            }
            return;
        }
        self.hits = if self.ui.get_only_read() {
            let low = needle.to_lowercase();
            if low.is_empty() {
                Vec::new()
            } else {
                self.lines.iter().enumerate().filter(|(_, l)| l.to_lowercase().contains(&low)).map(|(i, _)| (i, i)).collect()
            }
        } else {
            find_all(&self.text, &needle)
        };
        self.show_found(None);
    }

    fn show_found(&self, at: Option<usize>) {
        let n = self.hits.len();
        let t = match (self.ui.get_needle().is_empty() || self.ui.get_needle().starts_with(':'), at) {
            (true, _) => String::new(),
            (_, Some(i)) => format!("{} / {n}", i + 1),
            _ => n.to_string(),
        };
        self.ui.set_found(t.into());
    }

    fn to_line(&mut self, n: usize) {
        if self.ui.get_only_read() {
            self.ui.invoke_show_line(n.clamp(1, self.lines.len().max(1)) as i32 - 1);
        } else {
            let at = line_start(&self.text, n) as i32;
            self.ui.invoke_select(at, at);
            self.ui.invoke_focus_text();
        }
    }

    fn next(&mut self, forward: bool) {
        self.look(true);
        if self.hits.is_empty() {
            return;
        }
        let read = self.ui.get_only_read();
        let (a, b) = (self.ui.get_anchor().max(0) as usize, self.ui.get_caret().max(0) as usize);
        let here = if read { self.ui.get_line().max(-1) } else { 0 };
        let i = if read {
            if forward { self.hits.iter().position(|h| h.0 as i32 > here) } else { self.hits.iter().rposition(|h| (h.0 as i32) < here) }
        } else if forward {
            self.hits.iter().position(|h| h.0 >= a.max(b))
        } else {
            self.hits.iter().rposition(|h| h.1 <= a.min(b))
        };
        // Round again from the other end.
        let i = i.unwrap_or(if forward { 0 } else { self.hits.len() - 1 });
        let (from, to) = self.hits[i];
        if read {
            self.ui.invoke_show_line(from as i32);
        } else {
            self.ui.invoke_select(from as i32, to as i32);
        }
        self.show_found(Some(i));
    }

    fn replace_one(&mut self) {
        let (a, b) = (self.ui.get_anchor().max(0) as usize, self.ui.get_caret().max(0) as usize);
        let sel = (a.min(b), a.max(b));
        self.look(false);
        if self.hits.contains(&sel) {
            let with = self.ui.get_with().to_string();
            let new = format!("{}{with}{}", &self.text[..sel.0], &self.text[sel.1..]);
            let end = sel.0 + with.len();
            self.put(new, end, end);
        }
        self.next(true);
    }

    fn replace_all(&mut self) {
        self.look(false);
        let n = self.hits.len();
        if n == 0 {
            return;
        }
        let with = self.ui.get_with().to_string();
        let mut new = String::with_capacity(self.text.len());
        let mut from = 0;
        for &(a, b) in &self.hits {
            new.push_str(&self.text[from..a]);
            new.push_str(&with);
            from = b;
        }
        new.push_str(&self.text[from..]);
        self.put(new, 0, 0);
        self.say(trf("Replaced: {}", &[&n]));
    }

    /// Tab: indent the selected lines, or put one in. Shift+Tab: take one away.
    fn tab(&mut self, back: bool) {
        let (a, b) = (self.ui.get_anchor().max(0) as usize, self.ui.get_caret().max(0) as usize);
        let (from, to) = (a.min(b), a.max(b));
        if !self.text[from..to].contains('\n') && !back {
            let new = format!("{}\t{}", &self.text[..from], &self.text[to..]);
            return self.put(new, from + 1, from + 1);
        }
        let start = self.text[..from].rfind('\n').map_or(0, |i| i + 1);
        let end = if to > from && self.text[..to].ends_with('\n') { to - 1 } else { to };
        let lines: Vec<String> = self.text[start..end]
            .split('\n')
            .map(|l| {
                if !back {
                    return if l.is_empty() { String::new() } else { format!("\t{l}") };
                }
                if let Some(r) = l.strip_prefix('\t') {
                    return r.to_string();
                }
                l[l.len() - l.trim_start_matches(' ').len().max(l.len().saturating_sub(4))..].to_string()
            })
            .collect();
        let block = lines.join("\n");
        let new = format!("{}{block}{}", &self.text[..start], &self.text[end..]);
        self.put(new, start, start + block.len());
    }
}

fn filters() -> Vec<(&'static str, &'static str)> {
    vec![(tr("Text files"), "*.txt;*.md;*.log;*.ini;*.cfg;*.json;*.csv"), (tr("All files"), "*.*")]
}

fn remember(f: impl FnOnce(&mut crate::config::Config)) {
    let mut c = crate::config::Config::load();
    f(&mut c);
    c.save();
}

pub fn run(path: Option<PathBuf>) -> Result<(), slint::PlatformError> {
    let ui = Editor::new()?;
    ui.set_texts(EditorText {
        new: tr("New (Ctrl+N)").into(),
        open: tr("Open… (Ctrl+O)").into(),
        save: tr("Save (Ctrl+S)").into(),
        find: tr("Find and replace (Ctrl+F)").into(),
        wrap: tr("Wrap long lines").into(),
        menu: tr("More").into(),
        find_hint: tr("Find (:120 goes to a line)").into(),
        replace_hint: tr("Replace with").into(),
        replace: tr("Replace").into(),
        replace_all: tr("All").into(),
        ask_heading: tr("Save the changes?").into(),
        ask_text: tr("They are lost otherwise.").into(),
        ask_save: tr("Save").into(),
        ask_discard: tr("Don't save").into(),
        ask_cancel: tr("Cancel").into(),
    });
    let cfg = crate::config::Config::load();
    ui.set_wrap(cfg.edit_wrap);
    ui.set_size(cfg.edit_size);
    let edit = Rc::new(RefCell::new(Edit {
        ui: ui.clone_strong(),
        path: None,
        encoding: Encoding::Utf8,
        windows_ends: true,
        text: String::new(),
        saved: String::new(),
        stamp: None,
        back: Vec::new(),
        forward: Vec::new(),
        lines: Vec::new(),
        hits: Vec::new(),
        after: None,
        warned: false,
        note_gen: 0,
    }));
    edit.borrow().show_title();
    edit.borrow().show_facts();
    edit.borrow().show_place();
    if let Some(p) = path {
        edit.borrow_mut().load(&std::path::absolute(&p).unwrap_or(p));
    }

    let owner = |ui: &Editor| crate::ui::own_window(ui.get_file_title().as_str()).unwrap_or(0);

    macro_rules! on {
        ($name:ident, |$e:ident $(, $arg:ident)*| $body:expr) => {{
            let edit = edit.clone();
            ui.$name(move |$($arg),*| {
                #[allow(unused_mut)]
                let Ok(mut $e) = edit.try_borrow_mut() else { return };
                $body;
            });
        }};
    }
    on!(on_edited, |e| e.edited());
    on!(on_moved, |e| e.show_place());
    on!(on_find_changed, |e| e.look(false));
    on!(on_find_next, |e, forward| e.next(forward));
    on!(on_replace_one, |e| e.replace_one());
    on!(on_replace_all, |e| e.replace_all());
    on!(on_step, |e, back| e.step(back));
    on!(on_tab, |e, back| e.tab(back));
    on!(on_wrap_changed, |e| {
        let on = e.ui.get_wrap();
        remember(|c| c.edit_wrap = on)
    });
    on!(on_goto_line, |e| {
        e.ui.invoke_open_goto()
    });
    on!(on_zoom, |e, by| {
        let size = if by == 0 { crate::config::Config::default().edit_size } else { (e.ui.get_size() + by as f32 * 1.5).clamp(9.0, 48.0) };
        e.ui.set_size(size);
        remember(|c| c.edit_size = size)
    });
    ui.on_new(|| spawn(None));

    // Saving and opening ask for a file name: nothing may stay borrowed.
    let save: Rc<dyn Fn(bool) -> bool> = {
        let edit = edit.clone();
        Rc::new(move |other_name| {
            if edit.borrow().ui.get_only_read() {
                return true;
            }
            let have = edit.borrow().path.clone();
            let path = match have.clone().filter(|_| !other_name) {
                Some(p) => p,
                None => {
                    let h = owner(&edit.borrow().ui);
                    let name = have.as_deref().map(file_name).unwrap_or_else(|| format!("{}.txt", tr("Untitled")));
                    let dir = have.as_deref().and_then(Path::parent).map(Path::to_path_buf).or_else(dirs::document_dir);
                    let Some(p) = crate::pick::save_file(h, dir.as_deref(), &name, &filters()) else { return false };
                    // "All files" adds no ending; a plain name is a text file.
                    if p.extension().is_none() { p.with_extension("txt") } else { p }
                }
            };
            let done = edit.borrow_mut().save(path);
            done
        })
    };
    let open: Rc<dyn Fn()> = {
        let edit = edit.clone();
        Rc::new(move || {
            let h = owner(&edit.borrow().ui);
            let dir = edit.borrow().path.as_deref().and_then(Path::parent).map(Path::to_path_buf);
            if let Some(p) = crate::pick::open_file(h, dir.as_deref(), &filters()) {
                edit.borrow_mut().load(&p);
            }
        })
    };
    // What waits for the answer to "save the changes?".
    let go_on: Rc<dyn Fn(After)> = {
        let (edit, open) = (edit.clone(), open.clone());
        Rc::new(move |a| match a {
            After::Close => {
                let ui = edit.borrow().ui.clone_strong();
                let _ = ui.hide();
            }
            After::Open => open(),
        })
    };
    let first_ask: Rc<dyn Fn(After)> = {
        let (edit, go_on) = (edit.clone(), go_on.clone());
        Rc::new(move |a| {
            if edit.borrow().dirty() {
                let mut e = edit.borrow_mut();
                e.after = Some(a);
                e.ui.set_asking(true);
            } else {
                go_on(a);
            }
        })
    };
    let later = |f: Box<dyn FnOnce()>| Timer::single_shot(Duration::from_millis(10), f);

    let s = save.clone();
    ui.on_save(move |other| {
        let s = s.clone();
        later(Box::new(move || {
            s(other);
        }));
    });
    let a = first_ask.clone();
    ui.on_open(move || {
        let a = a.clone();
        later(Box::new(move || a(After::Open)));
    });
    {
        let (edit, save, go_on) = (edit.clone(), save.clone(), go_on.clone());
        ui.on_answered(move |what| {
            let (edit, save, go_on) = (edit.clone(), save.clone(), go_on.clone());
            edit.borrow().ui.set_asking(false);
            let Some(after) = edit.borrow_mut().after.take().filter(|_| what != 2) else {
                return edit.borrow().ui.invoke_focus_text();
            };
            later(Box::new(move || {
                if what == 1 || save(false) {
                    go_on(after);
                }
            }));
        });
    }
    {
        let (edit, save, ask) = (edit.clone(), save.clone(), first_ask.clone());
        ui.on_menu(move || {
            let (edit, save, ask) = (edit.clone(), save.clone(), ask.clone());
            later(Box::new(move || {
                let (h, entries) = {
                    let e = edit.borrow();
                    let check = crate::popup::check;
                    let edits = !e.ui.get_only_read();
                    let mut v = vec![item(tr("New window"), "Ctrl+N", Act::New), item(tr("Open…"), "Ctrl+O", Act::Open)];
                    if edits {
                        v.push(item(tr("Save as…"), "Ctrl+Shift+S", Act::SaveAs));
                    }
                    if e.path.is_some() {
                        v.push(item(tr("Open With…"), "", Act::OpenWith));
                    }
                    if edits {
                        v.push(Entry::Line);
                        v.push(item(tr("Undo"), "Ctrl+Z", Act::Undo));
                        v.push(item(tr("Redo"), "Ctrl+Y", Act::Redo));
                        v.push(Entry::Line);
                        v.push(item(tr("Cut"), "Ctrl+X", Act::Cut));
                        v.push(item(tr("Copy"), "Ctrl+C", Act::Copy));
                        v.push(item(tr("Paste"), "Ctrl+V", Act::Paste));
                        v.push(item(tr("Select All"), "Ctrl+A", Act::All));
                        v.push(Entry::Line);
                        let all = [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be, Encoding::Ansi];
                        v.push(Entry::Sub(tr("Save with encoding").into(), all.iter().map(|&c| check(c.name(), "", c == e.encoding, Act::Encode(c))).collect()));
                        v.push(Entry::Sub(
                            tr("Line ends").into(),
                            vec![check("Windows (CRLF)", "", e.windows_ends, Act::Ends(true)), check("Unix (LF)", "", !e.windows_ends, Act::Ends(false))],
                        ));
                    }
                    v.push(Entry::Line);
                    v.push(item(tr("Larger text"), "Ctrl++", Act::Zoom(1)));
                    v.push(item(tr("Smaller text"), "Ctrl+-", Act::Zoom(-1)));
                    (owner(&e.ui), v)
                };
                let Some(act) = crate::popup::show(h, entries) else { return };
                let ui = edit.borrow().ui.clone_strong();
                match act {
                    Act::New => spawn(None),
                    Act::Open => ask(After::Open),
                    Act::SaveAs => {
                        save(true);
                    }
                    Act::OpenWith => {
                        let p = edit.borrow().path.clone();
                        if let Some(p) = p {
                            crate::shellops::open_with(&p);
                        }
                    }
                    Act::Undo => edit.borrow_mut().step(true),
                    Act::Redo => edit.borrow_mut().step(false),
                    Act::Cut => ui.invoke_cut(),
                    Act::Copy => ui.invoke_copy(),
                    Act::Paste => ui.invoke_paste(),
                    Act::All => ui.invoke_select_all(),
                    Act::Encode(c) => {
                        let mut e = edit.borrow_mut();
                        e.encoding = c;
                        e.show_facts();
                        e.say(tr("The file changes when you save it").into());
                    }
                    Act::Ends(w) => {
                        let mut e = edit.borrow_mut();
                        e.windows_ends = w;
                        e.show_facts();
                        e.say(tr("The file changes when you save it").into());
                    }
                    Act::Zoom(by) => ui.invoke_zoom(by),
                }
            }));
        });
    }
    {
        let (edit, ask) = (edit.clone(), first_ask.clone());
        ui.window().on_close_requested(move || {
            let dirty = edit.try_borrow().is_ok_and(|e| e.dirty());
            if !dirty {
                return slint::CloseRequestResponse::HideWindow;
            }
            let ask = ask.clone();
            later(Box::new(move || ask(After::Close)));
            slint::CloseRequestResponse::KeepWindowShown
        });
    }

    let title = ui.get_file_title().to_string();
    ui.window().set_size(slint::LogicalSize::new(820.0, 600.0));
    crate::ui::centre(ui.window(), 820.0, 600.0);
    crate::glass::dress(&ui);
    ui.show()?;
    crate::ui::own_title_bar(&ui, &title);
    ui.invoke_focus_text();
    slint::run_event_loop()
}

/// Another window of the editor.
pub fn spawn(path: Option<&Path>) {
    if let Ok(exe) = std::env::current_exe() {
        let mut c = std::process::Command::new(exe);
        c.arg("--edit");
        if let Some(p) = path {
            c.arg(p);
        }
        let _ = c.spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_come_back() {
        for enc in [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be] {
            for windows in [true, false] {
                let b = encode("zażółć\ngęślą 😀\n", enc, windows).unwrap();
                let (t, e, w, text) = decode(&b);
                assert_eq!((t.as_str(), e, w, text), ("zażółć\ngęślą 😀\n", enc, windows, true));
            }
        }
        // What Windows' old encoding can't hold is said, not replaced.
        assert!(encode("😀", Encoding::Ansi, true).is_err());
        assert_eq!(encode("abc\n", Encoding::Ansi, true).unwrap(), b"abc\r\n");
        assert!(!decode(b"MZ\0\0\x01").3);
    }

    #[test]
    fn finding() {
        assert_eq!(find_all("Ala ma ALA", "ala"), [(0, 3), (7, 10)]);
        assert_eq!(find_all("aaaa", "aa"), [(0, 2), (2, 4)]);
        assert_eq!(find_all("Żółw żółw", "ŻÓŁW").len(), 2);
        assert_eq!(find_all("abc", ""), []);
        assert_eq!(find_all("abc", "abcd"), []);
    }

    #[test]
    fn places() {
        let t = "ą1\nb\n";
        assert_eq!(place(t, 0), (1, 1));
        assert_eq!(place(t, 3), (1, 3));
        assert_eq!(place(t, t.len()), (3, 1));
        assert_eq!((line_start(t, 1), line_start(t, 2), line_start(t, 99)), (0, 4, t.len()));
    }

    #[test]
    fn changes() {
        assert_eq!(change("abc", "abXc"), Some((2, "".into(), "X".into())));
        assert_eq!(change("aa", "aaa"), Some((2, "".into(), "a".into())));
        assert_eq!(change("ąb", "ćb"), Some((0, "ą".into(), "ć".into())));
        assert_eq!(change("x", "x"), None);
    }

    #[test]
    fn writing_keeps_the_file_whole() {
        let p = std::env::temp_dir().join(format!("delfin-edit-{}.txt", std::process::id()));
        write(&p, b"one").unwrap();
        write(&p, b"two").unwrap();
        let got = std::fs::read(&p).unwrap();
        let left = std::fs::read_dir(p.parent().unwrap()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(&format!("{}.txt.delfin-", std::process::id())));
        let _ = std::fs::remove_file(&p);
        assert_eq!(got, b"two");
        assert!(!left);
    }
}

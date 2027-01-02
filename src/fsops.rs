//! Directory listing, sorting and file operations.

use std::cmp::Ordering;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortBy {
    Name,
    Size,
    Modified,
    Type,
}

#[derive(Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
    pub ext: String,
    /// Said about it beside its name ("12 GB free of 64 GB" of a drive).
    pub note: String,
}

pub fn list_dir(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for item in fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        let path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        let Ok(md) = item.metadata() else { continue };
        let mut is_dir = md.is_dir();
        if md.file_type().is_symlink() {
            if let Ok(target) = fs::metadata(&path) {
                is_dir = target.is_dir();
            }
        }
        let hidden = is_hidden(&name, &md);
        let ext = if is_dir {
            String::new()
        } else {
            path.extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };
        out.push(Entry {
            name,
            path,
            is_dir,
            size: if is_dir { 0 } else { md.len() },
            modified: md.modified().ok(),
            hidden,
            ext,
            note: String::new(),
        });
    }
    Ok(out)
}

#[cfg(windows)]
fn is_hidden(name: &str, md: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    md.file_attributes() & (HIDDEN | SYSTEM) != 0 || name.starts_with('.')
}

#[cfg(not(windows))]
fn is_hidden(name: &str, _md: &fs::Metadata) -> bool {
    name.starts_with('.')
}

/// "file2" < "file10", case-insensitive.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(&c) = ai.peek() {
                    if c.is_ascii_digit() {
                        na.push(c);
                        ai.next();
                    } else {
                        break;
                    }
                }
                let mut nb = String::new();
                while let Some(&c) = bi.peek() {
                    if c.is_ascii_digit() {
                        nb.push(c);
                        bi.next();
                    } else {
                        break;
                    }
                }
                let ta = na.trim_start_matches('0');
                let tb = nb.trim_start_matches('0');
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

pub fn compare(a: &Entry, b: &Entry, by: SortBy, asc: bool, folders_first: bool) -> Ordering {
    if folders_first && a.is_dir != b.is_dir {
        return if a.is_dir {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let name = || natural_cmp(&a.name, &b.name);
    let o = match by {
        SortBy::Name => name(),
        SortBy::Size => a.size.cmp(&b.size).then_with(name),
        SortBy::Modified => a.modified.cmp(&b.modified).then_with(name),
        SortBy::Type => a.ext.cmp(&b.ext).then_with(name),
    };
    if asc {
        o
    } else {
        o.reverse()
    }
}

pub fn fmt_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

pub fn fmt_time(t: Option<SystemTime>) -> String {
    match t {
        Some(t) => chrono::DateTime::<chrono::Local>::from(t)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => String::new(),
    }
}

/// `dir/name`, or `dir/name (2).ext` etc. if it already exists.
pub fn unique_dest(dir: &Path, name: &OsStr) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let p = Path::new(name);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut i = 2u32;
    loop {
        let candidate = dir.join(format!("{stem} ({i}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
        i += 1;
    }
}

/// How far the copying and moving of this window has come, for the bar at
/// the bottom of it. (Each window is a program of its own.)
pub mod progress {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Mutex;

    static TOTAL: AtomicU64 = AtomicU64::new(0);
    static DONE: AtomicU64 = AtomicU64::new(0);
    static STOP: AtomicBool = AtomicBool::new(false);
    /// The numbers are steps of the shell's work, not bytes (a copy from or to a phone).
    static STEPS: AtomicBool = AtomicBool::new(false);
    static NAME: Mutex<String> = Mutex::new(String::new());

    /// So many bytes more are going to be copied.
    pub fn expect(bytes: u64) {
        TOTAL.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn add(bytes: u64) {
        DONE.fetch_add(bytes, Ordering::Relaxed);
    }

    /// The shell says how far its copying is: so many steps of so many.
    pub fn steps(done: u64, total: u64) {
        STEPS.store(true, Ordering::Relaxed);
        DONE.store(done, Ordering::Relaxed);
        TOTAL.store(total.max(1), Ordering::Relaxed);
    }

    /// The numbers are bytes.
    pub fn in_bytes() -> bool {
        !STEPS.load(Ordering::Relaxed)
    }

    pub fn file(name: &str) {
        *NAME.lock().unwrap_or_else(|p| p.into_inner()) = name.to_string();
    }

    /// Bytes copied, bytes in all, the file being copied. `None`: nothing is being copied.
    pub fn now() -> Option<(u64, u64, String)> {
        let total = TOTAL.load(Ordering::Relaxed);
        (total > 0).then(|| (DONE.load(Ordering::Relaxed).min(total), total, NAME.lock().unwrap_or_else(|p| p.into_inner()).clone()))
    }

    /// The user wants it to end: the file being copied is given up, no more are begun.
    pub fn stop() {
        STOP.store(true, Ordering::Relaxed);
    }

    pub fn stopped() -> bool {
        STOP.load(Ordering::Relaxed)
    }

    /// All of it is over.
    pub fn clear() {
        TOTAL.store(0, Ordering::Relaxed);
        DONE.store(0, Ordering::Relaxed);
        STOP.store(false, Ordering::Relaxed);
        STEPS.store(false, Ordering::Relaxed);
        NAME.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }
}

pub fn stopped_error() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, crate::i18n::tr("Stopped"))
}

/// Copy one file as Windows does (with its times and attributes), saying how far it is.
#[cfg(windows)]
pub fn copy_file(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::CopyFileExW;
    // Called by Windows now and then with the bytes of this file copied so far.
    unsafe extern "system" fn step(_total: i64, copied: i64, _: i64, _: i64, _: u32, _: u32, _: *mut std::ffi::c_void, _: *mut std::ffi::c_void, data: *const std::ffi::c_void) -> u32 {
        let seen = &mut *(data as *mut i64);
        progress::add((copied - *seen).max(0) as u64);
        *seen = copied;
        if progress::stopped() { 1 /* PROGRESS_CANCEL */ } else { 0 /* PROGRESS_CONTINUE */ }
    }
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(Some(0)).collect() };
    progress::file(&src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let mut seen = 0i64;
    let ok = unsafe { CopyFileExW(wide(src).as_ptr(), wide(dst).as_ptr(), Some(step), &mut seen as *mut i64 as *const _, std::ptr::null_mut(), 0) };
    if ok != 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    // (Given up half way: Windows has taken the half file away.)
    if progress::stopped() { Err(stopped_error()) } else { Err(e) }
}

#[cfg(not(windows))]
pub fn copy_file(src: &Path, dst: &Path) -> io::Result<()> {
    let n = fs::copy(src, dst)?;
    progress::add(n);
    Ok(())
}

pub fn copy_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    crate::fast::copy(&crate::fast::walk(src)?, dst)
}

pub fn remove_path(p: &Path) -> io::Result<()> {
    if fs::symlink_metadata(p)?.is_dir() {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

/// Copy or move `paths` into `dest`. Runs on a worker thread.
pub fn paste(paths: &[PathBuf], dest: &Path, cut: bool) -> Result<String, String> {
    // Everything that is copied, listed first: how much it is, for the bar
    // (a move on the same drive copies nothing).
    let mut trees: Vec<Option<Vec<crate::fast::Item>>> = Vec::new();
    for src in paths {
        if dest.starts_with(src) {
            return Err(format!("Cannot paste a folder into itself: {}", src.display()));
        }
        let same_drive = src.components().next() == dest.components().next();
        let tree = if cut && same_drive { None } else { Some(crate::fast::walk(src).map_err(|e| format!("{}: {e}", src.display()))?) };
        progress::expect(tree.iter().flatten().map(|i| i.size).sum());
        trees.push(tree);
    }
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut all = Ok(());
    for (src, tree) in paths.iter().zip(trees) {
        let Some(name) = src.file_name() else {
            continue;
        };
        if cut && src.parent() == Some(dest) {
            continue; // moving into the same folder = no-op
        }
        let target = unique_dest(dest, name);
        let r = match tree {
            // (Also where a folder stands for another drive: then it is copied.)
            _ if cut && fs::rename(src, &target).is_ok() => Ok(()),
            tree => tree.map_or_else(|| crate::fast::walk(src), Ok).and_then(|t| {
                crate::fast::copy(&t, &target)?;
                if cut { crate::fast::remove_copied(&t) } else { Ok(()) }
            }),
        };
        if let Err(e) = r {
            all = Err(e.to_string());
            break;
        }
        done.push((src.clone(), target));
    }
    // (What was done before it went wrong can be taken back, too.)
    let n = done.len();
    #[cfg(windows)]
    crate::undo::note(if cut { crate::undo::Done::Moved(done) } else { crate::undo::Done::Made(done.into_iter().map(|d| d.1).collect()) });
    all?;
    Ok(crate::i18n::trf(if cut { "Moved: {}" } else { "Copied: {}" }, &[&n]))
}

pub fn delete_permanently(paths: &[PathBuf]) -> Result<String, String> {
    for p in paths {
        remove_path(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(crate::i18n::trf("Deleted {} item(s)", &[&paths.len()]))
}

#[cfg(test)]
mod paste_tests {
    use super::*;

    #[test]
    fn copying_and_moving() {
        let d = std::env::temp_dir().join(format!("delfin-paste-{}", std::process::id()));
        let (from, to) = (d.join("from"), d.join("to"));
        fs::create_dir_all(from.join("a").join("b")).unwrap();
        fs::create_dir_all(&to).unwrap();
        for i in 0..40 {
            fs::write(from.join("a").join("b").join(format!("{i}.txt")), i.to_string()).unwrap();
        }
        fs::write(from.join("one.txt"), "1").unwrap();
        let picked = [from.join("a"), from.join("one.txt")];
        paste(&picked, &to, false).unwrap();
        paste(&picked, &to, false).unwrap(); // again: under free names
        for name in ["a", "a (2)"] {
            assert_eq!(fs::read_to_string(to.join(name).join("b").join("39.txt")).unwrap(), "39");
        }
        assert_eq!(fs::read_to_string(to.join("one (2).txt")).unwrap(), "1");
        assert!(paste(&[from.clone()], &from.join("a"), false).is_err(), "into itself");
        paste(&picked, &to, true).unwrap();
        assert!(!from.join("a").exists() && !from.join("one.txt").exists() && to.join("a (3)").join("b").join("0.txt").exists());
        let _ = fs::remove_dir_all(&d);
    }
}

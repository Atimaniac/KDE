//! Copying and packing many files at once.
//!
//! Small files are mostly waiting: for the disk to open one, for Windows (and
//! its virus scanner) to close it. Several threads wait at the same time, so
//! thousands of small files are done in a fraction of the time. On a disk that
//! turns they would only chase its head about: there it is one at a time.
//! (The idea, and when not to do it, is from WinRust, github.com/HuhDept/WinRust;
//! the code is Delfin's own.)

use crate::fsops::{self, progress};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

/// A file or folder below what was picked.
pub struct Item {
    pub path: PathBuf,
    /// Where it is, seen from the folder the picked things are in.
    pub name: PathBuf,
    pub dir: bool,
    pub size: u64,
    modified: Option<SystemTime>,
}

/// Everything in `p` (itself first, a folder before what is in it).
pub fn walk(p: &Path) -> io::Result<Vec<Item>> {
    let name = PathBuf::from(p.file_name().unwrap_or_default());
    let md = fs::symlink_metadata(p)?;
    let mut out = vec![Item { path: p.to_path_buf(), name, dir: md.is_dir(), size: if md.is_dir() { 0 } else { md.len() }, modified: md.modified().ok() }];
    let mut next = 0;
    while next < out.len() {
        if out[next].dir {
            if progress::stopped() {
                return Err(fsops::stopped_error());
            }
            let (path, name) = (out[next].path.clone(), out[next].name.clone());
            for e in fs::read_dir(&path)? {
                let e = e?;
                // (On Windows this comes with the list: no question per file.)
                let md = e.metadata()?;
                let dir = md.is_dir();
                out.push(Item { path: e.path(), name: name.join(e.file_name()), dir, size: if dir { 0 } else { md.len() }, modified: md.modified().ok() });
            }
        }
        next += 1;
    }
    Ok(out)
}

/// Does reading back and forth cost this drive time (a disk that turns)?
/// `None`: it doesn't say (the network, some USB sticks).
#[cfg(windows)]
fn turns(p: &Path) -> Option<bool> {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    let Some(Component::Prefix(prefix)) = p.components().next() else { return None };
    let letter = match prefix.kind() {
        Prefix::Disk(l) | Prefix::VerbatimDisk(l) => l as char,
        _ => return None,
    };
    let name: Vec<u16> = format!(r"\\.\{letter}:").encode_utf16().chain(Some(0)).collect();
    unsafe {
        // (No access asked for: that much anyone may know.)
        let h = CreateFileW(name.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        // STORAGE_PROPERTY_QUERY: StorageDeviceSeekPenaltyProperty, PropertyStandardQuery
        let query: [u32; 3] = [7, 0, 0];
        // DEVICE_SEEK_PENALTY_DESCRIPTOR: version, size, yes or no
        let mut answer = [0u32; 3];
        let mut n = 0;
        let ok = DeviceIoControl(h, 0x002D_1400 /* IOCTL_STORAGE_QUERY_PROPERTY */, query.as_ptr() as _, 12, answer.as_mut_ptr() as _, 12, &mut n, std::ptr::null_mut());
        CloseHandle(h);
        (ok != 0 && n >= 9).then_some(answer[2] & 0xff != 0)
    }
}

#[cfg(not(windows))]
fn turns(_: &Path) -> Option<bool> {
    Some(false)
}

fn cores() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get())
}

/// How many files at once between these places.
fn at_once(places: &[&Path], cores: usize) -> usize {
    threads(places.iter().map(|p| turns(p)), cores)
}

fn threads(turning: impl Iterator<Item = Option<bool>>, cores: usize) -> usize {
    turning
        .map(|t| match t {
            Some(true) => 1,
            Some(false) => cores.clamp(2, 8),
            None => 2,
        })
        .min()
        .unwrap_or(1)
}

/// Do `work` for every number below `n` on so many threads. The first error
/// ends it: nothing new is begun after one.
fn each(n: usize, threads: usize, work: impl Fn(usize) -> io::Result<()> + Sync) -> io::Result<()> {
    let (next, over) = (AtomicUsize::new(0), AtomicBool::new(false));
    let error = Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..threads.clamp(1, n.max(1)) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= n || over.load(Ordering::Relaxed) {
                    return;
                }
                if let Err(e) = work(i) {
                    over.store(true, Ordering::Relaxed);
                    error.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert(e);
                }
            });
        }
    });
    match error.into_inner().unwrap_or_else(|p| p.into_inner()) {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn named(e: io::Error, p: &Path) -> io::Error {
    if e.kind() == io::ErrorKind::Interrupted {
        return e; // stopped by the user
    }
    io::Error::new(e.kind(), format!("{}: {e}", p.display()))
}

/// Where an item of the tree goes when its top goes to `dst`.
fn target(item: &Item, dst: &Path) -> PathBuf {
    let below: PathBuf = item.name.components().skip(1).collect();
    if below.as_os_str().is_empty() { dst.to_path_buf() } else { dst.join(below) }
}

/// Copy a tree that was walked; its top becomes `dst`.
pub fn copy(items: &[Item], dst: &Path) -> io::Result<()> {
    let Some(top) = items.first() else { return Ok(()) };
    for d in items.iter().filter(|i| i.dir) {
        fs::create_dir_all(target(d, dst)).map_err(|e| named(e, &d.path))?;
    }
    let files: Vec<&Item> = items.iter().filter(|i| !i.dir).collect();
    let threads = if files.len() < 2 { 1 } else { at_once(&[&top.path, dst], cores()) };
    each(files.len(), threads, |i| {
        if progress::stopped() {
            return Err(fsops::stopped_error());
        }
        fsops::copy_file(&files[i].path, &target(files[i], dst)).map_err(|e| named(e, &files[i].path))
    })
}

/// After a copy to another drive: take away what was copied, and only that.
/// What came or changed meanwhile stays where it was, and is an error.
pub fn remove_copied(items: &[Item]) -> io::Result<()> {
    let mut kept = None;
    for i in items.iter().rev() {
        let r = if i.dir {
            fs::remove_dir(&i.path)
        } else {
            match fs::symlink_metadata(&i.path) {
                Ok(md) if md.len() == i.size && md.modified().ok() == i.modified => fs::remove_file(&i.path),
                Ok(_) => Err(io::Error::other(crate::i18n::tr("It changed while it was being moved"))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            }
        };
        if let Err(e) = r {
            // (The first one says why; the folders above it only aren't empty.)
            kept.get_or_insert(named(e, &i.path));
        }
    }
    kept.map_or(Ok(()), Err)
}

// ---------------------------------------------------------------- zip

/// Files up to this size are packed in memory, several at a time.
const SMALL: u64 = 16 << 20;
/// So much goes into one piece of work.
const PIECE: u64 = 4 << 20;

/// Packed already: trying again only takes time.
const PACKED: &[&str] = &[
    "zip", "7z", "rar", "gz", "xz", "bz2", "zst", "jpg", "jpeg", "png", "webp", "gif", "heic", "avif", "mp4", "mkv", "webm", "mov", "avi", "mp3", "m4a", "aac", "ogg", "opus", "flac", "docx", "xlsx",
    "pptx", "odt", "epub", "jar", "apk", "msi", "cab",
];

fn options(i: &Item) -> zip::write::SimpleFileOptions {
    use chrono::{Datelike, Timelike};
    let ext = i.path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let method = if PACKED.contains(&ext.as_str()) { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated };
    let time = i.modified.and_then(|t| {
        let t: chrono::DateTime<chrono::Local> = t.into();
        zip::DateTime::from_date_and_time(u16::try_from(t.year()).ok()?, t.month() as u8, t.day() as u8, t.hour() as u8, t.minute() as u8, t.second().min(59) as u8).ok()
    });
    // (The sizes have four more bytes each from 4 GB on.)
    zip::write::SimpleFileOptions::default().compression_method(method).large_file(i.size >= 0xFFF0_0000).last_modified_time(time.unwrap_or_default())
}

fn zip_error(e: zip::result::ZipError) -> io::Error {
    match e {
        zip::result::ZipError::Io(e) => e,
        e => io::Error::other(e.to_string()),
    }
}

/// Put one file into an archive, a megabyte at a time.
fn put<W: Write + io::Seek>(w: &mut zip::ZipWriter<W>, i: &Item, buf: &mut [u8]) -> io::Result<()> {
    let name = i.name.to_string_lossy().replace('\\', "/");
    progress::file(&i.path.file_name().unwrap_or_default().to_string_lossy());
    let mut f = fs::File::open(&i.path)?;
    w.start_file(name, options(i)).map_err(zip_error)?;
    loop {
        if progress::stopped() {
            return Err(fsops::stopped_error());
        }
        let n = f.read(buf)?;
        if n == 0 {
            return Ok(());
        }
        w.write_all(&buf[..n])?;
        progress::add(n as u64);
    }
}

/// Small files next to each other, up to `PIECE` together.
fn pieces(files: &[&Item]) -> Vec<std::ops::Range<usize>> {
    let (mut out, mut start, mut size) = (Vec::new(), 0, 0);
    for (n, f) in files.iter().enumerate() {
        if n > start && size + f.size > PIECE {
            out.push(start..n);
            (start, size) = (n, 0);
        }
        size += f.size;
    }
    if start < files.len() {
        out.push(start..files.len());
    }
    out
}

/// Pack files and folders into a new zip file.
pub fn zip(paths: &[PathBuf], to: &Path) -> io::Result<()> {
    let mut items = Vec::new();
    for p in paths {
        items.extend(walk(p).map_err(|e| named(e, p))?);
    }
    progress::expect(items.iter().map(|i| i.size).sum());
    let mut out = zip::ZipWriter::new(io::BufWriter::with_capacity(1 << 20, fs::File::create(to)?));
    for d in items.iter().filter(|i| i.dir) {
        out.add_directory(d.name.to_string_lossy().replace('\\', "/"), options(d)).map_err(zip_error)?;
    }
    let (small, large): (Vec<&Item>, Vec<&Item>) = items.iter().filter(|i| !i.dir).partition(|i| i.size <= SMALL);
    let pieces = pieces(&small);
    // Every piece becomes an archive in memory; those are joined as they are.
    let out = Mutex::new(out);
    // (A disk that turns reads for one or two; the packing is what takes time.)
    let threads = match items.first().and_then(|i| turns(&i.path)) {
        Some(true) => 2.min(cores()),
        _ => cores(),
    };
    each(pieces.len(), threads, |n| {
        let mut w = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let mut buf = vec![0; 256 << 10];
        for i in &small[pieces[n].clone()] {
            put(&mut w, i, &mut buf).map_err(|e| named(e, &i.path))?;
        }
        let done = w.finish_into_readable().map_err(zip_error)?;
        out.lock().unwrap_or_else(|p| p.into_inner()).merge_archive(done).map_err(zip_error)
    })?;
    let mut out = out.into_inner().unwrap_or_else(|p| p.into_inner());
    let mut buf = vec![0; 1 << 20];
    for i in large {
        put(&mut out, i, &mut buf).map_err(|e| named(e, &i.path))?;
    }
    out.finish().map_err(zip_error)?.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("delfin-fast-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// `n` files of different sizes in a few folders, and an empty folder.
    fn tree(d: &Path, n: usize) -> PathBuf {
        let top = d.join("źródło");
        fs::create_dir_all(top.join("pusty")).unwrap();
        for i in 0..n {
            let sub = top.join(format!("f{}", i % 7)).join("ż");
            fs::create_dir_all(&sub).unwrap();
            fs::write(sub.join(format!("{i}.txt")), format!("plik {i} ").repeat(i % 50 * 20)).unwrap();
        }
        top
    }

    fn contents(top: &Path) -> Vec<(PathBuf, bool, Vec<u8>)> {
        let mut v: Vec<_> = walk(top).unwrap().iter().map(|i| (i.name.components().skip(1).collect(), i.dir, if i.dir { Vec::new() } else { fs::read(&i.path).unwrap() })).collect();
        v.sort();
        v
    }

    #[test]
    fn a_copy_is_the_same() {
        let d = folder("copy");
        let src = tree(&d, 300);
        let items = walk(&src).unwrap();
        copy(&items, &d.join("kopia")).unwrap();
        assert_eq!(contents(&src), contents(&d.join("kopia")));
        // One file, under another name.
        let one = src.join("f1").join("ż").join("1.txt");
        copy(&walk(&one).unwrap(), &d.join("inna.txt")).unwrap();
        assert_eq!(fs::read(&one).unwrap(), fs::read(d.join("inna.txt")).unwrap());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn only_what_was_copied_goes() {
        let d = folder("move");
        let src = tree(&d, 20);
        let items = walk(&src).unwrap();
        fs::write(src.join("f1").join("nowy.txt"), "przyszedł później").unwrap();
        fs::write(src.join("f2").join("ż").join("2.txt"), "zmieniony później, inny rozmiar").unwrap();
        assert!(remove_copied(&items).is_err());
        let left: Vec<String> = walk(&src).unwrap().iter().filter(|i| !i.dir).map(|i| i.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(left.contains(&"nowy.txt".to_string()) && left.contains(&"2.txt".to_string()));
        remove_copied(&walk(&src).unwrap()).unwrap();
        assert!(!src.exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_zip_gives_the_same_back() {
        let d = folder("zip");
        let src = tree(&d, 300);
        fs::write(src.join("duży.bin"), vec![7u8; SMALL as usize + 5]).unwrap();
        fs::write(src.join("zdjęcie.JPG"), vec![9u8; 5000]).unwrap();
        zip(&[src.clone()], &d.join("a.zip")).unwrap();
        let mut z = zip::ZipArchive::new(fs::File::open(d.join("a.zip")).unwrap()).unwrap();
        assert_eq!(z.by_name("źródło/zdjęcie.JPG").unwrap().compression(), zip::CompressionMethod::Stored);
        z.extract(d.join("out")).unwrap();
        assert_eq!(contents(&src), contents(&d.join("out").join("źródło")));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_first_error_ends_it() {
        let seen = AtomicUsize::new(0);
        let r = each(1000, 4, |i| {
            seen.fetch_add(1, Ordering::Relaxed);
            if i == 10 { Err(io::Error::other("x")) } else { Ok(()) }
        });
        assert_eq!(r.unwrap_err().to_string(), "x");
        each(0, 4, |_| unreachable!()).unwrap();
        let all = AtomicUsize::new(0);
        each(1000, 4, |_| { all.fetch_add(1, Ordering::Relaxed); Ok(()) }).unwrap();
        assert_eq!(all.into_inner(), 1000);
    }

    #[test]
    fn one_at_a_time_where_a_disk_turns() {
        assert_eq!(threads([Some(false), Some(false)].into_iter(), 16), 8);
        assert_eq!(threads([Some(false), Some(true)].into_iter(), 16), 1);
        assert_eq!(threads([Some(false), None].into_iter(), 16), 2);
    }

    /// `cargo test --release bench_many_files -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_many_files() {
        let d = folder("bench");
        let top = d.join("src");
        for i in 0..5000 {
            let sub = top.join(format!("f{}", i % 50));
            fs::create_dir_all(&sub).unwrap();
            fs::write(sub.join(format!("{i}.txt")), format!("line {} of file {i}\n", i * 7919).repeat(1200)).unwrap();
        }
        let items = walk(&top).unwrap();
        let time = |what: &str, f: &dyn Fn()| {
            let t = std::time::Instant::now();
            f();
            println!("{what}: {:.2} s", t.elapsed().as_secs_f32());
        };
        println!("{} cores, {} files at once", cores(), at_once(&[&top, &d], cores()));
        let files: Vec<&Item> = items.iter().filter(|i| !i.dir).collect();
        for n in [1, 2, 4, 8] {
            let dst = d.join(format!("copy{n}"));
            items.iter().filter(|i| i.dir).for_each(|i| fs::create_dir_all(target(i, &dst)).unwrap());
            time(&format!("copy, {n} at once"), &|| each(files.len(), n, |i| fsops::copy_file(&files[i].path, &target(files[i], &dst))).unwrap());
        }
        time("zip", &|| zip(&[top.clone()], &d.join("a.zip")).unwrap());
        let tar = PathBuf::from(std::env::var("SystemRoot").unwrap_or_default()).join("System32").join("tar.exe");
        if tar.exists() {
            time("tar.exe", &|| assert!(std::process::Command::new(&tar).current_dir(&d).args(["-a", "-cf", "b.zip", "src"]).status().unwrap().success()));
        }
        let _ = fs::remove_dir_all(&d);
    }
}

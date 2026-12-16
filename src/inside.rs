//! Archives shown as folders: `C:\x\photos.zip\holiday` is the folder
//! `holiday` inside the archive. Only to look at and to take files out of;
//! what is opened or copied is unpacked to a temporary folder first.
//!
//! Zip files are read here. The others with 7-Zip when it is installed, else
//! with the tar.exe of Windows (which doesn't tell sizes).

use crate::archive::{is_archive, seven_zip};
use crate::fsops::Entry;
use crate::i18n::tr;
use std::collections::{BTreeMap, HashSet};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq)]
struct Item {
    /// With `/`, without one at the end.
    path: String,
    dir: bool,
    size: u64,
    modified: Option<SystemTime>,
}

/// The archive in this path, and the folder inside it ("" = its top).
pub fn split(p: &Path) -> Option<(PathBuf, String)> {
    let archive = p.ancestors().find(|a| is_archive(a))?;
    let inner = p.strip_prefix(archive).ok()?;
    let parts: Vec<String> = inner.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    Some((archive.to_path_buf(), parts.join("/")))
}

/// Is the place shown there only to look at?
pub fn is_inside(p: &Path) -> bool {
    split(p).is_some()
}

// ---------------------------------------------------------------- the list of its files

type Known = (PathBuf, Option<SystemTime>, Arc<Vec<Item>>);
static LAST: Mutex<Option<Known>> = Mutex::new(None);

/// Everything in the archive; kept, as each folder of it asks again.
fn index(archive: &Path) -> Result<Arc<Vec<Item>>, String> {
    let stamp = std::fs::metadata(archive).and_then(|m| m.modified()).ok();
    if let Some((p, t, items)) = &*LAST.lock().unwrap_or_else(|p| p.into_inner()) {
        if p == archive && *t == stamp {
            return Ok(items.clone());
        }
    }
    let items = Arc::new(complete(read(archive)?));
    *LAST.lock().unwrap_or_else(|p| p.into_inner()) = Some((archive.to_path_buf(), stamp, items.clone()));
    Ok(items)
}

fn is_zip(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

fn read(archive: &Path) -> Result<Vec<Item>, String> {
    let zip = is_zip(archive).then(|| read_zip(archive));
    match zip {
        Some(Ok(v)) => Ok(v),
        // Something about it is unusual: the others may know better.
        _ => match seven_zip() {
            Some(dir) => read_7z(&dir.join("7z.exe"), archive),
            None => read_tar(archive),
        }
        .map_err(|e| zip.and_then(Result::err).unwrap_or(e)),
    }
}

/// A clean inner path, or None for one that leads out of the archive.
fn clean(name: &str) -> Option<String> {
    let parts: Vec<&str> = name.split(['/', '\\']).filter(|s| !s.is_empty() && *s != ".").collect();
    (!parts.is_empty() && !parts.iter().any(|s| *s == ".." || s.contains(':'))).then(|| parts.join("/"))
}

fn read_zip(archive: &Path) -> Result<Vec<Item>, String> {
    let file = std::io::BufReader::new(std::fs::File::open(archive).map_err(|e| e.to_string())?);
    let mut z = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for i in 0..z.len() {
        let f = z.by_index_raw(i).map_err(|e| e.to_string())?;
        let Some(path) = clean(f.name()) else { continue };
        let modified = f.last_modified().and_then(|t| local(t.year() as i32, t.month() as u32, t.day() as u32, t.hour() as u32, t.minute() as u32, t.second() as u32));
        out.push(Item { path, dir: f.is_dir(), size: f.size(), modified });
    }
    Ok(out)
}

fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> Option<SystemTime> {
    use chrono::TimeZone;
    chrono::Local.with_ymd_and_hms(y, mo, d, h, mi, s).earliest().map(SystemTime::from)
}

fn output(cmd: &mut Command) -> Result<Vec<u8>, String> {
    let out = cmd.creation_flags(CREATE_NO_WINDOW).stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())?;
    if out.status.success() || out.status.code() == Some(1) {
        return Ok(out.stdout);
    }
    let err = String::from_utf8_lossy(&out.stderr).lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or_default().to_string();
    if err.to_lowercase().contains("password") {
        return Err(tr("It is protected with a password: use Extract on the archive itself").into());
    }
    Err(if err.is_empty() { tr("The archive could not be processed").into() } else { err })
}

/// 7-Zip's list in blocks of "Path = …", "Size = …".
fn read_7z(exe: &Path, archive: &Path) -> Result<Vec<Item>, String> {
    // (-p: an empty password, so that it fails instead of asking for one.)
    let out = output(Command::new(exe).args(["l", "-slt", "-ba", "-sccUTF-8", "-p"]).arg("--").arg(archive))?;
    Ok(parse_7z(&String::from_utf8_lossy(&out), archive))
}

fn parse_7z(text: &str, archive: &Path) -> Vec<Item> {
    let mut out = Vec::new();
    for block in text.replace("\r\n", "\n").split("\n\n") {
        let get = |k: &str| block.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(" = "));
        // A single packed file (x.gz) may not know its name.
        let name = get("Path").map(str::to_string).or_else(|| (get("Size").is_some()).then(|| crate::archive::base_name(archive)));
        let Some(path) = name.and_then(|n| clean(&n)) else { continue };
        let dir = get("Folder") == Some("+") || get("Attributes").is_some_and(|a| a.starts_with('D'));
        let modified = get("Modified").and_then(|t| {
            let n: Vec<u32> = t.get(..19)?.split([' ', '-', ':']).map(|x| x.parse().ok()).collect::<Option<_>>()?;
            (n.len() == 6).then(|| local(n[0] as i32, n[1], n[2], n[3], n[4], n[5]))?
        });
        out.push(Item { path, dir, size: get("Size").and_then(|s| s.parse().ok()).unwrap_or(0), modified });
    }
    out
}

fn tar() -> PathBuf {
    PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\tar.exe")
}

fn read_tar(archive: &Path) -> Result<Vec<Item>, String> {
    let out = output(Command::new(tar()).arg("-tf").arg(archive))?;
    let text = String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    Ok(text.lines().filter_map(|l| Some(Item { dir: l.ends_with('/'), path: clean(l)?, size: 0, modified: None })).collect())
}

/// Many archives name only the files: add the folders they are in.
fn complete(items: Vec<Item>) -> Vec<Item> {
    let mut all: BTreeMap<String, Item> = BTreeMap::new();
    for i in items {
        let mut up = i.path.as_str();
        while let Some((dir, _)) = up.rsplit_once('/') {
            all.entry(dir.to_string()).or_insert_with(|| Item { path: dir.to_string(), dir: true, size: 0, modified: None }).dir = true;
            up = dir;
        }
        match all.get_mut(&i.path) {
            // (Known already as the folder of another: now with its date.)
            Some(have) => {
                have.modified = i.modified.or(have.modified);
                have.dir |= i.dir;
            }
            None => {
                all.insert(i.path.clone(), i);
            }
        }
    }
    all.into_values().collect()
}

/// What is in a folder of the archive.
pub fn list(archive: &Path, inner: &str) -> Result<Vec<Entry>, String> {
    let items = index(archive)?;
    if !inner.is_empty() && !items.iter().any(|i| i.dir && i.path.eq_ignore_ascii_case(inner)) {
        return Err(tr("This folder isn't in the archive").into());
    }
    let base = if inner.is_empty() { archive.to_path_buf() } else { archive.join(inner.replace('/', "\\")) };
    Ok(items
        .iter()
        .filter_map(|i| {
            let (dir, name) = i.path.rsplit_once('/').unwrap_or(("", &i.path));
            dir.eq_ignore_ascii_case(inner).then(|| Entry {
                name: name.to_string(),
                path: base.join(name),
                is_dir: i.dir,
                size: i.size,
                modified: i.modified,
                hidden: name.starts_with('.'),
                ext: if i.dir { String::new() } else { Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() },
            
                note: String::new(),
            })
        })
        .collect())
}

/// Does this place exist and can it be shown as a folder?
pub fn is_folder(p: &Path) -> bool {
    split(p).is_some_and(|(a, inner)| inner.is_empty() || index(&a).is_ok_and(|v| v.iter().any(|i| i.dir && i.path.eq_ignore_ascii_case(&inner))))
}

// ---------------------------------------------------------------- taking files out

fn temp_root() -> PathBuf {
    std::env::temp_dir().join("delfin-archive")
}

/// Files unpacked to be opened or copied are thrown away a day later.
pub fn clean_up() {
    for e in std::fs::read_dir(temp_root()).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|d| d > Duration::from_secs(24 * 3600)));
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Unpack these (paths as they are shown, all of one archive) to a new temporary
/// folder; their places there.
pub fn take_out(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let dest = temp_root().join(format!("{stamp}-{}-{n}", std::process::id()));
    take_out_to(paths, &dest)
}

/// The same into a folder of the user's choice. Files that are there already stay.
pub fn take_out_to(paths: &[PathBuf], dest: &Path) -> Result<Vec<PathBuf>, String> {
    let all: Vec<(PathBuf, String)> = paths.iter().filter_map(|p| split(p)).collect();
    let Some((archive, _)) = all.first().cloned() else { return Err(tr("Nothing selected").into()) };
    let wanted: Vec<String> = all.into_iter().filter(|(a, i)| *a == archive && !i.is_empty()).map(|(_, i)| i).collect();
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let items = index(&archive)?;
    // Unpacked beside it first: in the archive they are in folders, here at the top.
    let work = dest.join(format!(".delfin-{}", std::process::id()));
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let done = unpack(&archive, &items, &wanted, &work).and_then(|_| {
        wanted
            .iter()
            .map(|w| {
                let from = work.join(w.replace('/', "\\"));
                let name = from.file_name().unwrap_or_default().to_os_string();
                let to = crate::fsops::unique_dest(dest, &name);
                std::fs::rename(&from, &to).map(|_| to).map_err(|e| e.to_string())
            })
            .collect()
    });
    let _ = std::fs::remove_dir_all(&work);
    done
}

fn unpack(archive: &Path, items: &[Item], wanted: &[String], work: &Path) -> Result<(), String> {
    let is_in = |p: &str| wanted.iter().any(|w| p == w || p.strip_prefix(w.as_str()).is_some_and(|r| r.starts_with('/')));
    if is_zip(archive) {
        match unpack_zip(archive, &is_in, work) {
            Err(_) if seven_zip().is_some() => {}
            r => return r,
        }
    }
    let files: HashSet<&str> = items.iter().filter(|i| !i.dir && is_in(&i.path)).map(|i| i.path.as_str()).collect();
    // Names in a file, not on the command line: there may be thousands.
    let list = work.with_extension("list");
    let folders: Vec<&str> = items.iter().filter(|i| i.dir && is_in(&i.path)).map(|i| i.path.as_str()).collect();
    for f in &folders {
        let _ = std::fs::create_dir_all(work.join(f.replace('/', "\\")));
    }
    if files.is_empty() {
        return Ok(());
    }
    let r = match seven_zip() {
        Some(dir) => {
            let names: String = files.iter().map(|f| format!("{}\n", f.replace('/', "\\"))).collect();
            let mut o = std::ffi::OsString::from("-o");
            o.push(work);
            let mut l = std::ffi::OsString::from("-i@");
            l.push(&list);
            std::fs::write(&list, names).map_err(|e| e.to_string())?;
            // -spd: names are names, not patterns.
            output(Command::new(dir.join("7z.exe")).args(["x", "-y", "-p", "-spd", "-scsUTF-8"]).arg(o).arg(l).arg("--").arg(archive))
        }
        None => {
            // tar takes patterns: what could be one is escaped.
            let names: String = files.iter().map(|f| format!("{}\n", f.replace('\\', "\\\\").replace('*', "\\*").replace('?', "\\?").replace('[', "\\["))).collect();
            std::fs::write(&list, names).map_err(|e| e.to_string())?;
            output(Command::new(tar()).arg("-xf").arg(archive).arg("-C").arg(work).arg("-T").arg(&list))
        }
    };
    let _ = std::fs::remove_file(&list);
    r?;
    // A password it doesn't have leaves empty files or none.
    if files.iter().any(|f| !work.join(f.replace('/', "\\")).exists()) && files.len() == 1 {
        return Err(tr("The archive could not be processed").into());
    }
    Ok(())
}

fn unpack_zip(archive: &Path, is_in: &dyn Fn(&str) -> bool, work: &Path) -> Result<(), String> {
    let file = std::io::BufReader::new(std::fs::File::open(archive).map_err(|e| e.to_string())?);
    let mut z = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for i in 0..z.len() {
        let Some(path) = clean(z.by_index_raw(i).map_err(|e| e.to_string())?.name()).filter(|p| is_in(p)) else { continue };
        let mut f = z.by_index(i).map_err(|e| e.to_string())?;
        let to = work.join(path.replace('/', "\\"));
        if f.is_dir() {
            std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let mut out = std::fs::File::create(&to).map_err(|e| e.to_string())?;
        std::io::copy(&mut f, &mut out).map_err(|e| e.to_string())?;
        if let Some(t) = f.last_modified().and_then(|t| local(t.year() as i32, t.month() as u32, t.day() as u32, t.hour() as u32, t.minute() as u32, t.second() as u32)) {
            let _ = out.set_modified(t);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(clean("a/b/"), Some("a/b".into()));
        assert_eq!(clean(r".\a\b"), Some("a/b".into()));
        assert_eq!(clean("../x"), None);
        assert_eq!(clean(r"C:\x"), None);
        assert_eq!(clean("/"), None);
    }

    #[test]
    fn folders_nobody_named() {
        let f = |p: &str, dir| Item { path: p.into(), dir, size: 1, modified: None };
        let v = complete(vec![f("a/b/c.txt", false), f("a", true), f("z.txt", false)]);
        let got: Vec<(&str, bool)> = v.iter().map(|i| (i.path.as_str(), i.dir)).collect();
        assert_eq!(got, [("a", true), ("a/b", true), ("a/b/c.txt", false), ("z.txt", false)]);
    }

    #[test]
    fn list_of_7zip() {
        let t = "Path = ą\\b.txt\r\nFolder = -\r\nSize = 12\r\nModified = 2026-01-02 03:04:05.1234567\r\nAttributes = A\r\n\r\nPath = ą\r\nFolder = +\r\nSize = 0\r\n\r\n";
        let v = parse_7z(t, Path::new("x.7z"));
        assert_eq!((v[0].path.as_str(), v[0].dir, v[0].size, v[0].modified.is_some()), ("ą/b.txt", false, 12, true));
        assert!(v[1].dir);
    }

    /// Make an archive, look into it and take things out, for each way of reading.
    #[test]
    fn look_and_take() {
        let root = std::env::temp_dir().join(format!("delfin-inside-{}", std::process::id()));
        let src = root.join("src");
        std::fs::create_dir_all(src.join("folder ż").join("deep")).unwrap();
        std::fs::write(src.join("plik ą.txt"), "hello").unwrap();
        std::fs::write(src.join("folder ż").join("deep").join("b [1].txt"), "inner").unwrap();
        let items = vec![src.join("plik ą.txt"), src.join("folder ż")];
        let kinds: &[&str] = if seven_zip().is_some() { &["zip", "7z"] } else { &["zip"] };
        for ext in kinds {
            let arc = root.join(format!("test.{ext}"));
            crate::archive::compress(&items, &arc).unwrap();
            let names = |inner: &str| {
                let mut v: Vec<String> = list(&arc, inner).unwrap().iter().map(|e| format!("{}{}", e.name, if e.is_dir { "/" } else { "" })).collect();
                v.sort();
                v
            };
            assert_eq!(names(""), ["folder ż/", "plik ą.txt"], "{ext}");
            assert_eq!(names("folder ż/deep"), ["b [1].txt"], "{ext}");
            assert!(list(&arc, "nowhere").is_err());
            assert_eq!(split(&arc.join("folder ż").join("deep")), Some((arc.clone(), "folder ż/deep".into())));
            assert!(is_folder(&arc) && is_folder(&arc.join("folder ż")) && !is_folder(&arc.join("plik ą.txt")));

            let dest = root.join(format!("out-{ext}"));
            let got = take_out_to(&[arc.join("plik ą.txt"), arc.join("folder ż")], &dest).unwrap();
            assert_eq!(std::fs::read_to_string(&got[0]).unwrap(), "hello", "{ext}");
            assert_eq!(std::fs::read_to_string(got[1].join("deep").join("b [1].txt")).unwrap(), "inner", "{ext}");
            let one = take_out_to(&[arc.join("folder ż").join("deep").join("b [1].txt")], &dest).unwrap();
            assert_eq!(one[0], dest.join("b [1].txt"), "{ext}");
            // Nothing is written over, nothing is left behind.
            let again = take_out_to(&[arc.join("plik ą.txt")], &dest).unwrap();
            assert_ne!(again[0], got[0]);
            assert!(!std::fs::read_dir(&dest).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".delfin")));
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}

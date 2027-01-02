//! Taking back what was done to files: Ctrl+Z. Each window remembers its own.
//! Nothing is ever lost by it: copies go to the Recycle Bin, and nothing that
//! has come to an old place meanwhile is written over.

use crate::i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq)]
pub enum Done {
    /// From there, to there. (Renaming is that, too.)
    Moved(Vec<(PathBuf, PathBuf)>),
    /// What is new: copies, folders, shortcuts, archives.
    Made(Vec<PathBuf>),
    /// Into the Recycle Bin, and when.
    Binned(Vec<PathBuf>, SystemTime),
}

static LOG: Mutex<Vec<Done>> = Mutex::new(Vec::new());
const MOST: usize = 50;

fn log() -> std::sync::MutexGuard<'static, Vec<Done>> {
    LOG.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn note(d: Done) {
    if matches!(&d, Done::Moved(v) if v.is_empty()) || matches!(&d, Done::Made(v) | Done::Binned(v, _) if v.is_empty()) {
        return;
    }
    let mut l = log();
    if l.len() == MOST {
        l.remove(0);
    }
    l.push(d);
}

/// What the next Ctrl+Z takes back, for a menu.
pub fn next() -> Option<String> {
    let one = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Some(match log().last()? {
        Done::Moved(v) => match v.as_slice() {
            [(a, b)] if a.parent() == b.parent() => trf("Undo: rename {}", &[&one(b)]),
            [(_, b)] => trf("Undo: move {}", &[&one(b)]),
            v => trf("Undo: move {} items", &[&v.len()]),
        },
        Done::Made(v) if v.len() == 1 => trf("Undo: new {}", &[&one(&v[0])]),
        Done::Made(v) => trf("Undo: {} new items", &[&v.len()]),
        Done::Binned(v, _) if v.len() == 1 => trf("Undo: delete {}", &[&one(&v[0])]),
        Done::Binned(v, _) => trf("Undo: delete {} items", &[&v.len()]),
    })
}

/// Take the last thing back. (It can take a while: not on the thread of a window.)
pub fn undo() -> Result<String, String> {
    let Some(d) = log().pop() else { return Err(tr("There is nothing to undo").into()) };
    take_back(&d).inspect_err(|_| log().push(d))
}

fn take_back(d: &Done) -> Result<String, String> {
    match d {
        Done::Moved(v) => {
            // (All of them or none: looked at first.)
            for (from, to) in v {
                if !to.exists() {
                    return Err(trf("{} isn't there any more", &[&to.display()]));
                }
                let only_case = from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();
                if from.exists() && !only_case {
                    return Err(trf("There is another {} again", &[&from.display()]));
                }
            }
            for (from, to) in v.iter().rev() {
                back(to, from).map_err(|e| format!("{}: {e}", to.display()))?;
            }
            Ok(tr("Everything is where it was").into())
        }
        Done::Made(v) => {
            let there: Vec<&PathBuf> = v.iter().filter(|p| std::fs::symlink_metadata(p).is_ok()).collect();
            if there.is_empty() {
                return Err(tr("It isn't there any more").into());
            }
            trash::delete_all(there).map_err(|e| e.to_string())?;
            Ok(tr("What was new is in the Recycle Bin").into())
        }
        Done::Binned(v, when) => restore(v, *when),
    }
}

/// Another drive: copied, and then taken away there.
fn back(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let tree = crate::fast::walk(from)?;
    crate::fast::copy(&tree, to)?;
    crate::fast::remove_copied(&tree)
}

fn restore(v: &[PathBuf], when: SystemTime) -> Result<String, String> {
    let same = |a: &Path, b: &Path| a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
    let after = when.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) - 5;
    let all = trash::os_limited::list().map_err(|e| e.to_string())?;
    // (The same name may be in there from before: the newest of each.)
    let mut found = Vec::new();
    for p in v {
        if let Some(i) = all.iter().filter(|i| i.time_deleted >= after && same(&i.original_path(), p)).max_by_key(|i| i.time_deleted) {
            found.push(i.clone());
        }
    }
    if found.is_empty() {
        return Err(tr("It isn't in the Recycle Bin any more").into());
    }
    let n = found.len();
    trash::os_limited::restore_all(found).map_err(|e| match e {
        trash::Error::RestoreCollision { path, .. } => trf("Can't restore: {} already exists", &[&path.display()]),
        e => trf("Can't restore: {}", &[&e]),
    })?;
    Ok(trf("Restored {} item(s)", &[&n]))
}

/// Into the bin, so that it can be taken back.
pub fn bin(paths: &[PathBuf]) -> Result<(), String> {
    let when = SystemTime::now();
    trash::delete_all(paths).map_err(|e| e.to_string())?;
    note(Done::Binned(paths.to_vec(), when));
    Ok(())
}

// ------------------------------------------------------------------ checksums

pub const KINDS: [&str; 4] = ["SHA-256", "SHA-1", "MD5", "SHA-512"];

/// Of a file, as people write it.
pub fn checksum(p: &Path, kind: &str) -> std::io::Result<String> {
    use std::io::Read;
    use windows_sys::Win32::Security::Cryptography::*;
    let name = crate::shell::win::wide(&kind.replace("SHA-", "SHA"));
    let mut file = std::fs::File::open(p)?;
    unsafe {
        let (mut alg, mut hash) = (std::mem::zeroed(), std::mem::zeroed());
        let bad = |what: i32| std::io::Error::other(format!("{kind}: {what:#x}"));
        let r = BCryptOpenAlgorithmProvider(&mut alg, name.as_ptr(), std::ptr::null(), 0);
        if r < 0 {
            return Err(bad(r));
        }
        let r = BCryptCreateHash(alg, &mut hash, std::ptr::null_mut(), 0, std::ptr::null(), 0, 0);
        let out = if r < 0 {
            Err(bad(r))
        } else {
            let mut buf = vec![0u8; 1 << 20];
            let read = loop {
                match file.read(&mut buf) {
                    Ok(0) => break Ok(()),
                    Ok(n) => {
                        BCryptHashData(hash, buf.as_ptr(), n as u32, 0);
                    }
                    Err(e) => break Err(e),
                }
            };
            let mut sum = vec![0u8; match kind { "MD5" => 16, "SHA-1" => 20, "SHA-512" => 64, _ => 32 }];
            let r = BCryptFinishHash(hash, sum.as_mut_ptr(), sum.len() as u32, 0);
            BCryptDestroyHash(hash);
            read.and_then(|()| if r < 0 { Err(bad(r)) } else { Ok(sum.iter().map(|b| format!("{b:02x}")).collect()) })
        };
        BCryptCloseAlgorithmProvider(alg, 0);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let d = std::env::temp_dir().join(format!("delfin-undo-{}", std::process::id()));
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("x.txt"), "1").unwrap();
        // ---- moved, back
        crate::fsops::paste(&[a.join("x.txt")], &b, true).unwrap();
        assert!(!a.join("x.txt").exists() && b.join("x.txt").exists());
        assert!(next().is_some());
        undo().unwrap();
        assert!(a.join("x.txt").exists() && !b.join("x.txt").exists());
        // ---- something else is in its old place: nothing is written over, and it can be tried again
        crate::fsops::paste(&[a.join("x.txt")], &b, true).unwrap();
        std::fs::write(a.join("x.txt"), "2").unwrap();
        assert!(undo().is_err());
        assert_eq!(std::fs::read_to_string(b.join("x.txt")).unwrap(), "1");
        std::fs::remove_file(a.join("x.txt")).unwrap();
        undo().unwrap();
        assert_eq!(std::fs::read_to_string(a.join("x.txt")).unwrap(), "1");
        // ---- copied: the copy goes, the original stays
        crate::fsops::paste(&[a.join("x.txt")], &b, false).unwrap();
        if undo().is_ok() {
            assert!(!b.join("x.txt").exists());
        }
        assert!(a.join("x.txt").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn checksums() {
        let p = std::env::temp_dir().join(format!("delfin-sum-{}", std::process::id()));
        std::fs::write(&p, "abc").unwrap();
        assert_eq!(checksum(&p, "SHA-256").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(checksum(&p, "MD5").unwrap(), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(checksum(&p, "SHA-1").unwrap(), "a9993e364706816aba3e25717850c26c9cd0d89d");
        let _ = std::fs::remove_file(p);
    }
}

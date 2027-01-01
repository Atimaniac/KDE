//! Finding files on the whole PC while typing.
//!
//! A small Windows service (`service.rs`, this program started with
//! `--index-service`) reads the names of all files from the tables of the NTFS
//! drives, keeps them in memory (`index.rs`) and follows the change journal.
//! The launcher asks it over a pipe. It is installed from Settings, with
//! administrator rights, and runs from Program Files: where the user's own
//! programs can write, nothing may run that has more rights than they do.

pub mod index;
pub mod service;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

pub const PIPE: &str = r"\\.\pipe\DelfinFileSearch";
/// Counted up when the service and the program would no longer understand each
/// other, or when the service got better: Settings then offers to renew it.
pub const VERSION: u32 = 1;
/// The longest question.
pub const LONGEST: usize = 600;

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub path: PathBuf,
    pub folder: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub version: u32,
    pub files: u64,
    /// All drives have been read.
    pub ready: bool,
}

/// One question, one answer. Blocks for a moment: not for the thread of a window.
fn ask(question: &str) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Pipes::{SetNamedPipeHandleState, WaitNamedPipeW, PIPE_READMODE_MESSAGE};
    let wide: Vec<u16> = PIPE.encode_utf16().chain(Some(0)).collect();
    let mut pipe = None;
    for _ in 0..3 {
        // (Exactly the rights the service gives: the usual ones would ask for more.)
        match std::fs::OpenOptions::new().access_mode(service::CLIENT_RIGHTS).open(PIPE) {
            Ok(p) => {
                pipe = Some(p);
                break;
            }
            Err(e) if e.raw_os_error() == Some(231) => unsafe {
                // All are busy.
                WaitNamedPipeW(wide.as_ptr(), 300);
            },
            Err(_) => return None,
        }
    }
    let mut pipe = pipe?;
    // Someone else may have taken the name: only the service gets to know what is typed.
    if !service::is_ours(pipe.as_raw_handle() as _) {
        return None;
    }
    let mode = PIPE_READMODE_MESSAGE;
    unsafe { SetNamedPipeHandleState(pipe.as_raw_handle() as _, &mode, std::ptr::null(), std::ptr::null()) };
    let mut end = question.len().min(LONGEST);
    while !question.is_char_boundary(end) {
        end -= 1;
    }
    pipe.write_all(&question.as_bytes()[..end]).ok()?;
    let mut answer = Vec::new();
    let mut part = [0u8; 16 * 1024];
    while answer.len() < 1 << 20 {
        match pipe.read(&mut part) {
            Ok(0) => break,
            Ok(n) => answer.extend_from_slice(&part[..n]),
            // The rest of a long answer follows / the service hung up: that was all.
            Err(e) if e.raw_os_error() == Some(234) => answer.extend_from_slice(&part),
            Err(_) => break,
        }
    }
    (!answer.is_empty()).then_some(answer)
}

type Pixels = (usize, usize, Vec<u8>);
pub type Row = (File, Option<Pixels>);

/// Asks on a thread of its own while someone types; only the newest question counts.
pub struct Seeker {
    questions: Sender<String>,
    answers: Receiver<(String, Vec<Row>, bool)>,
}

/// So many files at most.
const ROWS: usize = 20;

impl Seeker {
    pub fn start() -> Seeker {
        let (questions, asked) = channel::<String>();
        let (tell, answers) = channel();
        std::thread::spawn(move || {
            unsafe { windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0x2) };
            let mut icons: HashMap<PathBuf, Option<Pixels>> = HashMap::new();
            let mut next = asked.recv().ok();
            while let Some(mut q) = next.take() {
                q = asked.try_iter().last().unwrap_or(q);
                let mut rows: Vec<Row> = find(&q).into_iter().take(ROWS).map(|f| (icons.get(&f.path).cloned().flatten(), f)).map(|(i, f)| (f, i)).collect();
                let missing = rows.iter().any(|r| !icons.contains_key(&r.0.path));
                if tell.send((q.clone(), rows.clone(), !missing)).is_err() {
                    return;
                }
                if missing {
                    if icons.len() > 500 {
                        icons.clear();
                    }
                    for r in &mut rows {
                        // Typed on: these icons aren't needed any more.
                        if let Ok(q) = asked.try_recv() {
                            next = Some(q);
                            break;
                        }
                        r.1 = icons.entry(r.0.path.clone()).or_insert_with(|| crate::shell::win::file_icon_rgba(&r.0.path, true)).clone();
                    }
                    if next.is_none() && tell.send((q, rows, true)).is_err() {
                        return;
                    }
                }
                if next.is_none() {
                    next = asked.recv().ok();
                }
            }
        });
        Seeker { questions, answers }
    }

    pub fn ask(&self, query: &str) {
        let _ = self.questions.send(query.to_string());
    }

    /// The newest answer: the question, the files, whether that was all.
    pub fn answer(&self) -> Option<(String, Vec<Row>, bool)> {
        self.answers.try_iter().last()
    }
}

/// What the running service says about itself.
pub fn info() -> Option<Info> {
    read_info(&ask("\0")?)
}

/// The files and folders with these words in their names, best first.
pub fn find(query: &str) -> Vec<File> {
    if index::words(query).is_empty() {
        return Vec::new();
    }
    ask(query).map(|a| read_files(&a)).unwrap_or_default()
}

fn write_info(i: &Info) -> Vec<u8> {
    format!("I{} {} {}", i.version, i.files, i.ready as u8).into_bytes()
}

fn read_info(b: &[u8]) -> Option<Info> {
    let mut parts = std::str::from_utf8(b).ok()?.strip_prefix('I')?.split(' ');
    Some(Info { version: parts.next()?.parse().ok()?, files: parts.next()?.parse().ok()?, ready: parts.next()? == "1" })
}

fn write_files(list: &[(String, bool)]) -> Vec<u8> {
    let mut b = vec![b'F'];
    for (path, folder) in list {
        b.push(if *folder { b'd' } else { b'f' });
        b.extend_from_slice(path.as_bytes());
        b.push(0);
    }
    b
}

fn read_files(b: &[u8]) -> Vec<File> {
    let Some(b) = b.strip_prefix(b"F") else { return Vec::new() };
    b.split(|c| *c == 0)
        .filter(|p| p.len() > 1)
        .filter_map(|p| Some(File { folder: p[0] == b'd', path: PathBuf::from(std::str::from_utf8(&p[1..]).ok()?) }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        let i = Info { version: 3, files: 1_234_567, ready: true };
        assert_eq!(read_info(&write_info(&i)), Some(i));
        assert_eq!(read_info(b"F"), None);
        let f = [(r"C:\Zdjęcia".to_string(), true), (r"D:\a b.txt".to_string(), false)];
        let r = read_files(&write_files(&f));
        assert_eq!(r, [File { path: r"C:\Zdjęcia".into(), folder: true }, File { path: r"D:\a b.txt".into(), folder: false }]);
        assert!(read_files(&write_files(&[])).is_empty() && read_files(b"").is_empty());
    }
}

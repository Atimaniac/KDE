//! A program behind a terminal: Windows' pseudo console (`CreatePseudoConsole`),
//! with threads that read from it and write to it.

use super::vt::Term;
use std::ffi::c_void;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows_sys::Win32::System::Console::{ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::*;

/// Still running.
pub const RUNS: u32 = u32::MAX;

pub struct Pty {
    pub term: Arc<Mutex<Term>>,
    console: HPCON,
    process: isize,
    to: Option<Sender<Vec<u8>>>,
    /// How it ended.
    pub code: Arc<AtomicU32>,
    /// Something to draw that nobody was told about yet.
    fresh: Arc<AtomicBool>,
}

fn size(w: usize, h: usize) -> COORD {
    COORD { X: w.clamp(1, 999) as i16, Y: h.clamp(1, 999) as i16 }
}

/// What a pipe end of ours is kept in.
struct End(isize);

impl Drop for End {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0 as HANDLE) };
    }
}

impl Pty {
    /// Start a command line. `wake` is called (from another thread) when there is something new to see.
    pub fn start(command: &str, folder: Option<&Path>, w: usize, h: usize, wake: impl Fn() + Send + Sync + 'static) -> Result<Pty, String> {
        let wake = Arc::new(wake);
        let last = || std::io::Error::last_os_error().to_string();
        unsafe {
            let (mut in_r, mut in_w, mut out_r, mut out_w): (HANDLE, HANDLE, HANDLE, HANDLE) = (null_mut(), null_mut(), null_mut(), null_mut());
            if CreatePipe(&mut in_r, &mut in_w, null(), 0) == 0 {
                return Err(last());
            }
            let (in_r, in_w) = (End(in_r as isize), End(in_w as isize));
            if CreatePipe(&mut out_r, &mut out_w, null(), 0) == 0 {
                return Err(last());
            }
            let (out_r, out_w) = (End(out_r as isize), End(out_w as isize));
            let mut console: HPCON = 0;
            let hr = CreatePseudoConsole(size(w, h), in_r.0 as HANDLE, out_w.0 as HANDLE, 0, &mut console);
            if hr < 0 {
                return Err(format!("CreatePseudoConsole: {hr:#x}"));
            }
            // (It has its own by now.)
            drop((in_r, out_w));

            let mut need = 0usize;
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut need);
            let mut room = vec![0u64; need.div_ceil(8)];
            let list = room.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
            let mut si: STARTUPINFOEXW = std::mem::zeroed();
            si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            // (With none given: so that it doesn't take over those of this program.)
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.lpAttributeList = list;
            let ok = InitializeProcThreadAttributeList(list, 1, 0, &mut need) != 0
                && UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, console as *const c_void, std::mem::size_of::<HPCON>(), null_mut(), null()) != 0;
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let mut line = crate::shell::win::wide(command);
            let dir = folder.filter(|f| f.is_dir()).map(|f| crate::shell::win::wide(f.as_os_str()));
            let env = environment();
            let ok = ok
                && CreateProcessW(
                    null(),
                    line.as_mut_ptr(),
                    null(),
                    null(),
                    0,
                    EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                    env.as_ptr() as *const c_void,
                    dir.as_ref().map_or(null(), |d| d.as_ptr()),
                    &si.StartupInfo,
                    &mut pi,
                ) != 0;
            let error = last();
            DeleteProcThreadAttributeList(list);
            if !ok {
                close(console);
                return Err(error);
            }
            CloseHandle(pi.hThread);

            let term = Arc::new(Mutex::new(Term::new(w, h)));
            let (code, fresh) = (Arc::new(AtomicU32::new(RUNS)), Arc::new(AtomicBool::new(false)));
            let (to, from_us) = channel::<Vec<u8>>();
            // ---- writing (a program that doesn't read must not stop the window)
            std::thread::spawn(move || {
                let end = in_w;
                for b in from_us {
                    let mut at = 0;
                    while at < b.len() {
                        let mut n = 0;
                        if WriteFile(end.0 as HANDLE, b[at..].as_ptr(), (b.len() - at) as u32, &mut n, null_mut()) == 0 {
                            return;
                        }
                        at += n as usize;
                    }
                }
            });
            // ---- reading
            let (t, f, back, tell) = (term.clone(), fresh.clone(), to.clone(), wake.clone());
            std::thread::spawn(move || {
                let end = out_r;
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let mut n = 0;
                    if ReadFile(end.0 as HANDLE, buf.as_mut_ptr(), buf.len() as u32, &mut n, null_mut()) == 0 || n == 0 {
                        return;
                    }
                    let answers = {
                        let mut t = t.lock().unwrap_or_else(|p| p.into_inner());
                        t.feed(&buf[..n as usize]);
                        std::mem::take(&mut t.answers)
                    };
                    if !answers.is_empty() {
                        let _ = back.send(answers);
                    }
                    if !f.swap(true, Ordering::AcqRel) {
                        tell();
                    }
                }
            });
            // ---- its end
            let (c, process) = (code.clone(), pi.hProcess as isize);
            std::thread::spawn(move || {
                if WaitForSingleObject(process as HANDLE, INFINITE) == WAIT_OBJECT_0 {
                    let mut n = 0;
                    GetExitCodeProcess(process as HANDLE, &mut n);
                    // (Its last words are still on their way.)
                    std::thread::sleep(std::time::Duration::from_millis(60));
                    c.store(n.min(RUNS - 1), Ordering::Release);
                    wake();
                }
            });
            Ok(Pty { term, console, process, to: Some(to), code, fresh })
        }
    }

    pub fn send(&self, b: Vec<u8>) {
        if let Some(to) = self.to.as_ref().filter(|_| !b.is_empty()) {
            let _ = to.send(b);
        }
    }

    /// Before drawing: what comes from now on is new again.
    pub fn seen(&self) {
        self.fresh.store(false, Ordering::Release);
    }

    pub fn ended(&self) -> Option<u32> {
        Some(self.code.load(Ordering::Acquire)).filter(|c| *c != RUNS)
    }

    /// (`places`: see `Term::resize`.)
    pub fn resize(&self, w: usize, h: usize, places: &mut [(usize, usize)]) {
        let mut t = self.term.lock().unwrap_or_else(|p| p.into_inner());
        if (t.w, t.h) != (w, h) {
            t.resize(w, h, places);
            drop(t);
            unsafe { ResizePseudoConsole(self.console, size(w, h)) };
        }
    }
}

/// (It waits until all it has written was read: not on the thread of the window.)
fn close(console: HPCON) {
    std::thread::spawn(move || unsafe { ClosePseudoConsole(console) });
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.to = None;
        // The programs in it are told to end, as when a console window is closed.
        close(self.console);
        let process = self.process;
        std::thread::spawn(move || unsafe {
            if WaitForSingleObject(process as HANDLE, 3000) != WAIT_OBJECT_0 {
                TerminateProcess(process as HANDLE, 1);
                WaitForSingleObject(process as HANDLE, 1000);
            }
            // (The thread that waits for its end has it until now.)
            std::thread::sleep(std::time::Duration::from_millis(200));
            CloseHandle(process as HANDLE);
        });
    }
}

/// What the programs learn of the terminal.
fn environment() -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let ours = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "Delfin")];
    let mut out = Vec::new();
    let mut vars: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().filter(|(k, _)| !ours.iter().any(|o| k.eq_ignore_ascii_case(o.0)) && !k.eq_ignore_ascii_case("WT_SESSION")).collect();
    vars.extend(ours.map(|(k, v)| (k.into(), v.into())));
    vars.sort_by_key(|v| v.0.to_string_lossy().to_uppercase());
    for (k, v) in vars {
        out.extend(k.encode_wide());
        out.push(b'=' as u16);
        out.extend(v.encode_wide());
        out.push(0);
    }
    out.push(0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // (`CON`: Wine gives the first program of a pseudo console no handles.)
    #[test]
    fn a_command_runs_and_ends() {
        let p = Pty::start("cmd.exe /c echo delfin-works >CON", None, 60, 10, || {}).unwrap();
        for _ in 0..200 {
            if p.ended().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let t = p.term.lock().unwrap();
        let all: Vec<String> = (0..t.len()).filter_map(|i| t.line(i).map(|l| l.text())).collect();
        assert_eq!(p.ended(), Some(0), "{all:?}");
        assert!(all.iter().any(|l| l.contains("delfin-works")), "{all:?}");
    }

    #[test]
    fn what_is_typed_arrives() {
        let p = Pty::start("cmd.exe /c cmd.exe <CON >CON", None, 80, 20, || {}).unwrap();
        p.send(b"set /a 6*7\rexit 3\r".to_vec());
        for _ in 0..200 {
            if p.ended().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let t = p.term.lock().unwrap();
        let all: Vec<String> = (0..t.len()).filter_map(|i| t.line(i).map(|l| l.text())).collect();
        assert_eq!(p.ended(), Some(3), "{all:?}");
        assert!(all.iter().any(|l| l.starts_with("42")), "{all:?}");
        assert!(Pty::start("no-such-program-at-all.exe", None, 10, 5, || {}).is_err());
    }
}

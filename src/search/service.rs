//! The service: reads the drives, follows their changes and answers.

use super::index::{records, Hit, Index};
use super::{write_files, write_info, Info, LONGEST, PIPE, VERSION};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, LocalFree, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Ioctl::*;
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::IO::DeviceIoControl;

const NAME: &str = "DelfinFileSearch";
const EXE: &str = "delfin-search.exe";
/// Most rows of an answer.
const MOST: usize = 40;
/// Reading, writing and nothing else: who may also make further ends of the
/// pipe (FILE_CREATE_PIPE_INSTANCE) could answer in the service's place.
pub const CLIENT_RIGHTS: u32 = 0x0012_019B;
/// The system and administrators everything, people at this PC the above.
const WHO: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;IU)";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

struct Handle(HANDLE);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

// ---------------------------------------------------------------- the drives

struct Drive {
    letter: char,
    names: Index,
    /// The open root folder: others are opened by number from here.
    root: Option<Handle>,
}

type Drives = Arc<RwLock<Vec<Drive>>>;

fn open(path: &str, access: u32, flags: u32) -> Option<Handle> {
    let p = wide(path);
    let h = unsafe { CreateFileW(p.as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, null(), OPEN_EXISTING, flags, null_mut()) };
    (h != INVALID_HANDLE_VALUE && !h.is_null()).then_some(Handle(h))
}

/// The letters of built-in NTFS drives.
fn ntfs_drives() -> Vec<char> {
    const FIXED: u32 = 3;
    let all = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(i, _)| all & (1 << i) != 0)
        .map(|(_, c)| c)
        .filter(|c| {
            let root = wide(&format!("{c}:\\"));
            let mut fs = [0u16; 32];
            unsafe {
                GetDriveTypeW(root.as_ptr()) == FIXED
                    && GetVolumeInformationW(root.as_ptr(), null_mut(), 0, null_mut(), null_mut(), null_mut(), fs.as_mut_ptr(), fs.len() as u32) != 0
            }
            .then(|| String::from_utf16_lossy(&fs).starts_with("NTFS"))
            .unwrap_or(false)
        })
        .collect()
}

/// One question to a drive's file system; how much it answered.
unsafe fn ioctl<I>(h: &Handle, code: u32, input: &I, out: *mut c_void, size: usize) -> Result<usize, u32> {
    let mut got = 0u32;
    let ok = DeviceIoControl(h.0, code, input as *const I as *const c_void, std::mem::size_of::<I>() as u32, out, size as u32, &mut got, null_mut());
    if ok == 0 { Err(GetLastError()) } else { Ok(got as usize) }
}

fn journal(h: &Handle) -> Result<USN_JOURNAL_DATA_V0, u32> {
    unsafe {
        let mut j: USN_JOURNAL_DATA_V0 = std::mem::zeroed();
        let size = std::mem::size_of_val(&j);
        let mut ask = || ioctl(h, FSCTL_QUERY_USN_JOURNAL, &(), &mut j as *mut _ as *mut c_void, size);
        if let Err(e) = ask() {
            // 1179: there is none yet (Windows keeps one on its own drive only).
            if e != 1179 {
                return Err(e);
            }
            let new = CREATE_USN_JOURNAL_DATA { MaximumSize: 32 << 20, AllocationDelta: 4 << 20 };
            ioctl(h, FSCTL_CREATE_USN_JOURNAL, &new, null_mut(), 0)?;
            ask()?;
        }
        Ok(j)
    }
}

// (The answers start with a number of eight bytes: aligned for it.)
fn buffer() -> Vec<u64> {
    vec![0u64; 32 * 1024]
}

fn bytes(b: &[u64], n: usize) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.as_ptr() as *const u8, n.min(b.len() * 8)) }
}

fn read_all(h: &Handle) -> Result<Index, u32> {
    let mut names = Index::default();
    let mut b = buffer();
    let mut from = MFT_ENUM_DATA_V0 { StartFileReferenceNumber: 0, LowUsn: 0, HighUsn: i64::MAX };
    loop {
        let n = match unsafe { ioctl(h, FSCTL_ENUM_USN_DATA, &from, b.as_mut_ptr() as *mut c_void, b.len() * 8) } {
            Ok(n) => n,
            Err(38) => break, // the end
            Err(e) => return Err(e),
        };
        if n <= 8 || b[0] == from.StartFileReferenceNumber {
            break;
        }
        for r in records(&bytes(&b, n)[8..]) {
            names.apply(&super::index::Record { reason: 0, ..r });
        }
        from.StartFileReferenceNumber = b[0];
    }
    names.shrink();
    Ok(names)
}

/// Read a drive, then follow what changes on it, until it is gone.
fn watch(letter: char, drives: &Drives) -> Result<(), u32> {
    let h = open(&format!(r"\\.\{letter}:"), FILE_GENERIC_READ, 0).ok_or_else(|| unsafe { GetLastError() })?;
    // From here on changes are written down, so none gets lost while reading.
    let j = journal(&h)?;
    let names = read_all(&h)?;
    let root = open(&format!("{letter}:\\"), FILE_READ_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS);
    {
        let mut all = drives.write().unwrap_or_else(|p| p.into_inner());
        all.retain(|d| d.letter != letter);
        all.push(Drive { letter, names, root });
    }
    let mut next = READ_USN_JOURNAL_DATA_V0 {
        StartUsn: j.NextUsn,
        // Made, deleted, renamed, hidden.
        ReasonMask: 0x100 | 0x200 | 0x1000 | 0x2000 | 0x8000,
        ReturnOnlyOnClose: 0,
        Timeout: 0,
        // Sleeps in there until something happens.
        BytesToWaitFor: 1,
        UsnJournalID: j.UsnJournalID,
    };
    let mut b = buffer();
    loop {
        let n = unsafe { ioctl(&h, FSCTL_READ_USN_JOURNAL, &next, b.as_mut_ptr() as *mut c_void, b.len() * 8) }?;
        if n < 8 {
            return Err(0);
        }
        next.StartUsn = b[0] as i64;
        let changes = records(&bytes(&b, n)[8..]);
        if !changes.is_empty() {
            let mut all = drives.write().unwrap_or_else(|p| p.into_inner());
            if let Some(d) = all.iter_mut().find(|d| d.letter == letter) {
                changes.iter().for_each(|r| d.names.apply(r));
            }
        }
        // Many changes in one go instead of waking up for each. (Not when more is waiting.)
        if n < b.len() * 4 {
            std::thread::sleep(Duration::from_millis(700));
        }
    }
}

/// Keep all drives read: new ones, and again when something went wrong.
fn read_drives(drives: Drives, ready: Arc<std::sync::atomic::AtomicBool>) {
    let mut busy: HashMap<char, std::thread::JoinHandle<()>> = HashMap::new();
    let mut first = true;
    loop {
        busy.retain(|_, t| !t.is_finished());
        for letter in ntfs_drives() {
            busy.entry(letter).or_insert_with(|| {
                let drives = drives.clone();
                std::thread::spawn(move || {
                    let _ = watch(letter, &drives);
                    drives.write().unwrap_or_else(|p| p.into_inner()).retain(|d| d.letter != letter);
                })
            });
        }
        if first {
            // Until each has been read or given up.
            for _ in 0..1200 {
                let done = drives.read().unwrap_or_else(|p| p.into_inner()).len();
                if done >= busy.values().filter(|t| !t.is_finished()).count() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            ready.store(true, std::sync::atomic::Ordering::Relaxed);
            first = false;
        }
        std::thread::sleep(Duration::from_secs(20));
    }
}

// ---------------------------------------------------------------- answering

/// May the one who asks look into this folder? Runs with their rights.
/// Opened by its number: a path could lead elsewhere for them than for us.
fn may_list(root: &Handle, folder: u64) -> bool {
    unsafe {
        let mut id: FILE_ID_DESCRIPTOR = std::mem::zeroed();
        id.dwSize = std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32;
        id.Type = FileIdType;
        id.Anonymous.FileId = folder as i64;
        let h = OpenFileById(root.0, &id, FILE_LIST_DIRECTORY, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, null(), FILE_FLAG_BACKUP_SEMANTICS);
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            return false;
        }
        CloseHandle(h);
        true
    }
}

/// The best files of all drives that `may` lets through.
fn answer(drives: &[Drive], query: &str, may: impl Fn(&Drive, u64) -> bool) -> Vec<(String, bool)> {
    let mut hits: Vec<(Hit, &Drive)> = drives.iter().flat_map(|d| d.names.find(query, 400).into_iter().map(move |h| (h, d))).collect();
    hits.sort_by(|a, b| b.0.score.cmp(&a.0.score));
    let mut known: HashMap<(char, u64), bool> = HashMap::new();
    let mut out = Vec::new();
    for (h, d) in hits {
        let Some(folder) = d.names.folder_id(h.id) else { continue };
        if !*known.entry((d.letter, folder)).or_insert_with(|| may(d, folder)) {
            continue;
        }
        let Some(path) = d.names.path(h.id) else { continue };
        out.push((format!("{}:{path}", d.letter), d.names.is_folder(h.id)));
        if out.len() == MOST {
            break;
        }
    }
    out
}

/// One who has connected: read the question, answer it.
fn serve(pipe: &Handle, drives: &Drives, ready: bool, checked: bool) {
    let mut q = [0u8; LONGEST];
    let mut n = 0u32;
    if unsafe { ReadFile(pipe.0, q.as_mut_ptr(), q.len() as u32, &mut n, null_mut()) } == 0 {
        return;
    }
    let Ok(query) = std::str::from_utf8(&q[..n as usize]) else { return };
    let drives = drives.read().unwrap_or_else(|p| p.into_inner());
    let reply = if query == "\0" {
        write_info(&Info { version: VERSION, files: drives.iter().map(|d| d.names.len() as u64).sum(), ready })
    } else if !checked {
        write_files(&answer(&drives, query, |_, _| true))
    } else {
        // Nobody learns the names of files they couldn't see themselves.
        if unsafe { ImpersonateNamedPipeClient(pipe.0) } == 0 {
            return;
        }
        let list = answer(&drives, query, |d, f| d.root.as_ref().is_some_and(|r| may_list(r, f)));
        if unsafe { windows_sys::Win32::Security::RevertToSelf() } == 0 {
            std::process::exit(1);
        }
        write_files(&list)
    };
    drop(drives);
    unsafe {
        let mut n = 0u32;
        WriteFile(pipe.0, reply.as_ptr(), reply.len() as u32, &mut n, null_mut());
        FlushFileBuffers(pipe.0);
    }
}

fn answer_all(drives: Drives, ready: Arc<std::sync::atomic::AtomicBool>, checked: bool) -> Option<()> {
    use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    let (name, who) = (wide(PIPE), wide(WHO));
    unsafe {
        let mut sd = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(who.as_ptr(), SDDL_REVISION_1, &mut sd, null_mut()) == 0 {
            return None;
        }
        let rights = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
        let make = |first: u32| {
            let h = CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | first,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                16,
                64 * 1024,
                1024,
                0,
                &rights,
            );
            (h != INVALID_HANDLE_VALUE).then_some(Handle(h))
        };
        // The first end: fails if someone else has the name.
        let mut pipes = vec![make(FILE_FLAG_FIRST_PIPE_INSTANCE)?];
        pipes.extend((1..4).filter_map(|_| make(0)));
        LocalFree(sd);
        let threads: Vec<_> = pipes
            .into_iter()
            .map(|p| {
                let (drives, ready) = (drives.clone(), ready.clone());
                std::thread::spawn(move || loop {
                    // (535: they were faster than this line.)
                    if ConnectNamedPipe(p.0, null_mut()) != 0 || GetLastError() == 535 {
                        serve(&p, &drives, ready.load(std::sync::atomic::Ordering::Relaxed), checked);
                    } else {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    DisconnectNamedPipe(p.0);
                })
            })
            .collect();
        threads.into_iter().for_each(|t| drop(t.join()));
    }
    Some(())
}

// ---------------------------------------------------------------- as a service

static STATUS: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

fn tell(state: u32, code: u32) {
    let s = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
        dwWin32ExitCode: code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: 0,
    };
    unsafe { SetServiceStatus(STATUS.load(std::sync::atomic::Ordering::Relaxed) as _, &s) };
}

unsafe extern "system" fn control(what: u32, _: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    match what {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            // Nothing to save: everything is read again at the next start.
            tell(SERVICE_STOPPED, 0);
            std::process::exit(0);
        }
        SERVICE_CONTROL_INTERROGATE => 0,
        _ => 120,
    }
}

unsafe extern "system" fn service_main(_: u32, _: *mut windows_sys::core::PWSTR) {
    let h = RegisterServiceCtrlHandlerExW(wide(NAME).as_ptr(), Some(control), null());
    if h.is_null() {
        return;
    }
    STATUS.store(h as isize, std::sync::atomic::Ordering::Relaxed);
    tell(SERVICE_RUNNING, 0);
    let (drives, ready) = (Drives::default(), Arc::<std::sync::atomic::AtomicBool>::default());
    let (d, r) = (drives.clone(), ready.clone());
    std::thread::spawn(move || read_drives(d, r));
    answer_all(drives, ready, true);
    // Only gets here without its pipe.
    tell(SERVICE_STOPPED, 231);
}

/// `--index-service`: started by Windows.
pub fn run() -> i32 {
    let mut name = wide(NAME);
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW { lpServiceName: null_mut(), lpServiceProc: None },
    ];
    unsafe { (StartServiceCtrlDispatcherW(table.as_ptr()) == 0) as i32 }
}

/// `--index-try <folder>` (test builds only): answers about one folder, without being a service.
#[cfg(debug_assertions)]
pub fn run_try(folder: &str) -> i32 {
    fn walk(x: &mut Index, dir: &std::path::Path, parent: u64, next: &mut u64) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            *next += 1;
            let (id, folder) = (*next, e.file_type().is_ok_and(|t| t.is_dir()));
            x.set(id, parent, &e.file_name().to_string_lossy(), folder, false);
            if folder {
                walk(x, &e.path(), id, next);
            }
        }
    }
    let mut names = Index::default();
    walk(&mut names, std::path::Path::new(folder), super::index::ROOT as u64, &mut 100);
    println!("{} names", names.len());
    let drives: Drives = Arc::new(RwLock::new(vec![Drive { letter: folder.chars().next().unwrap_or('C'), names, root: None }]));
    answer_all(drives, Arc::new(true.into()), false).is_none() as i32
}

// ---------------------------------------------------------------- is it there?

struct Sc(SC_HANDLE);
impl Drop for Sc {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager(access: u32) -> Option<Sc> {
    let h = unsafe { OpenSCManagerW(null(), null(), access) };
    (!h.is_null()).then_some(Sc(h))
}

fn service(m: &Sc, access: u32) -> Option<Sc> {
    let h = unsafe { OpenServiceW(m.0, wide(NAME).as_ptr(), access) };
    (!h.is_null()).then_some(Sc(h))
}

fn status(s: &Sc) -> Option<SERVICE_STATUS_PROCESS> {
    unsafe {
        let mut st: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let mut need = 0;
        let size = std::mem::size_of_val(&st) as u32;
        (QueryServiceStatusEx(s.0, SC_STATUS_PROCESS_INFO, &mut st as *mut _ as *mut u8, size, &mut need) != 0).then_some(st)
    }
}

pub fn installed() -> bool {
    if cfg!(debug_assertions) && std::env::var_os("DELFIN_TRY").is_some() {
        return true;
    }
    manager(SC_MANAGER_CONNECT).and_then(|m| service(&m, SERVICE_QUERY_STATUS)).is_some()
}

/// Is the other end of this pipe the service?
pub fn is_ours(pipe: HANDLE) -> bool {
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) } == 0 {
        return cfg!(debug_assertions);
    }
    let runs = manager(SC_MANAGER_CONNECT).and_then(|m| service(&m, SERVICE_QUERY_STATUS)).and_then(|s| status(&s));
    match runs {
        Some(s) => s.dwProcessId == pid && pid != 0,
        None => cfg!(debug_assertions),
    }
}

// ---------------------------------------------------------------- install, with administrator rights

/// `C:\Program Files\Delfin Search`. (Asked from Windows: a variable could say anything.)
fn home() -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath};
    unsafe {
        let mut p = null_mut();
        let ok = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, null_mut(), &mut p) >= 0 && !p.is_null();
        let s = if ok {
            let n = (0..).take_while(|i| *p.add(*i) != 0).count();
            Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)))
        } else {
            None
        };
        CoTaskMemFree(p as *const c_void);
        Some(PathBuf::from(s?).join("Delfin Search"))
    }
}

fn stop(s: &Sc) -> bool {
    unsafe {
        let mut st: SERVICE_STATUS = std::mem::zeroed();
        ControlService(s.0, SERVICE_CONTROL_STOP, &mut st);
    }
    for _ in 0..100 {
        if status(s).is_some_and(|s| s.dwCurrentState == SERVICE_STOPPED) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Put the service in (or renew it) and start it.
pub fn install() -> Option<()> {
    let m = manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    const RIGHTS: u32 = SERVICE_QUERY_STATUS | SERVICE_START | SERVICE_STOP | SERVICE_CHANGE_CONFIG;
    let old = service(&m, RIGHTS);
    if let Some(s) = &old {
        if !stop(s) {
            return None;
        }
    }
    let dir = home()?;
    std::fs::create_dir_all(&dir).ok()?;
    let exe = dir.join(EXE);
    let me = std::env::current_exe().ok()?;
    // (The process may take a moment to let go of its file.)
    (0..30).find_map(|i| {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
        std::fs::copy(&me, &exe).ok()
    })?;
    let line = wide(&format!("\"{}\" --index-service", exe.display()));
    let shown = wide("Delfin File Search");
    unsafe {
        let s = match old {
            Some(s) => {
                let ok = ChangeServiceConfigW(s.0, SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL, line.as_ptr(), null(), null_mut(), null(), null(), null(), shown.as_ptr());
                (ok != 0).then_some(s)?
            }
            None => {
                let h = CreateServiceW(m.0, wide(NAME).as_ptr(), shown.as_ptr(), RIGHTS, SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL, line.as_ptr(), null(), null_mut(), null(), null(), null());
                (!h.is_null()).then_some(Sc(h))?
            }
        };
        let mut text = wide("Keeps the names of files on this PC ready for the search of Delfin.");
        let about = SERVICE_DESCRIPTIONW { lpDescription: text.as_mut_ptr() };
        ChangeServiceConfig2W(s.0, SERVICE_CONFIG_DESCRIPTION, &about as *const _ as *const c_void);
        // Only the rights it needs, of all that the system account has.
        let mut needs: Vec<u16> = "SeChangeNotifyPrivilege\0SeImpersonatePrivilege\0SeManageVolumePrivilege\0\0".encode_utf16().collect();
        let needs = SERVICE_REQUIRED_PRIVILEGES_INFOW { pmszRequiredPrivileges: needs.as_mut_ptr() };
        ChangeServiceConfig2W(s.0, SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, &needs as *const _ as *const c_void);
        // Once more after a crash.
        let mut again = [SC_ACTION { Type: SC_ACTION_RESTART, Delay: 5000 }, SC_ACTION { Type: SC_ACTION_NONE, Delay: 0 }];
        let fails = SERVICE_FAILURE_ACTIONSW { dwResetPeriod: 86_400, lpRebootMsg: null_mut(), lpCommand: null_mut(), cActions: 2, lpsaActions: again.as_mut_ptr() };
        ChangeServiceConfig2W(s.0, SERVICE_CONFIG_FAILURE_ACTIONS, &fails as *const _ as *const c_void);
        (StartServiceW(s.0, 0, null()) != 0).then_some(())
    }
}

pub fn remove() -> Option<()> {
    let m = manager(SC_MANAGER_CONNECT)?;
    if let Some(s) = service(&m, SERVICE_QUERY_STATUS | SERVICE_STOP | 0x1_0000 /* DELETE */) {
        stop(&s);
        if unsafe { DeleteService(s.0) } == 0 {
            return None;
        }
    }
    if let Some(dir) = home() {
        for i in 0..30 {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(100));
            }
            if std::fs::remove_file(dir.join(EXE)).is_ok() || !dir.join(EXE).exists() {
                break;
            }
        }
        let _ = std::fs::remove_dir(&dir);
    }
    Some(())
}

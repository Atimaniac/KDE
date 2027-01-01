//! What is plugged in and can be unplugged: USB drives, memory cards, phones,
//! cameras. Kept up to date on a thread of its own (asking a phone takes
//! time), with the one longer job there is: bringing the photos of a phone
//! over. Ejecting is `usb`, reading a phone `device`.

use super::usb;
use crate::device;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq, Debug)]
pub struct Phone {
    pub name: String,
    /// Under `::PC`.
    pub path: PathBuf,
    /// Locked, or only charging: it shows nothing.
    pub locked: bool,
    pub free: u64,
    pub total: u64,
    /// In percent.
    pub battery: Option<u32>,
}

#[derive(Clone, PartialEq)]
pub struct Usb {
    pub drive: usb::Drive,
    pub free: u64,
    pub total: u64,
}

impl Usb {
    pub fn name(&self) -> String {
        if self.drive.label.is_empty() { format!("{}:", self.drive.letter) } else { format!("{} ({}:)", self.drive.label, self.drive.letter) }
    }

    pub fn root(&self) -> PathBuf {
        PathBuf::from(format!("{}:\\", self.drive.letter))
    }
}

/// Photos on their way.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub phone: String,
    pub done: usize,
    /// None: still counting.
    pub total: Option<usize>,
    pub file: String,
}

#[derive(Clone, Default)]
pub struct Devices {
    pub usb: Vec<Usb>,
    pub phones: Vec<Phone>,
    pub job: Option<Job>,
}

static NOW: Mutex<Devices> = Mutex::new(Devices { usb: Vec::new(), phones: Vec::new(), job: None });
/// To be told to the person: title and text.
static NEWS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
/// Somebody looks at the list: phones are asked again now and then.
pub static WATCHED: AtomicBool = AtomicBool::new(false);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn now() -> Devices {
    #[cfg(debug_assertions)]
    if std::env::var_os("DELFIN_SAMPLE").is_some() {
        return sample();
    }
    lock(&NOW).clone()
}

pub fn news() -> Vec<(String, String)> {
    std::mem::take(&mut *lock(&NEWS))
}

fn tell(title: &str, text: &str) {
    lock(&NEWS).push((title.into(), text.into()));
}

fn usb_now() -> Vec<Usb> {
    usb::drives()
        .into_iter()
        .map(|drive| {
            let (free, total) = crate::platform::space(Path::new(&format!("{}:\\", drive.letter))).unwrap_or((0, 0));
            Usb { drive, free, total }
        })
        .collect()
}

fn phones_now() -> Vec<Phone> {
    device::portable()
        .into_iter()
        .map(|(name, path)| {
            let stores = device::list(&path).unwrap_or_default();
            let (free, total) = stores.iter().filter_map(|s| device::room(&s.path)).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
            Phone { battery: device::battery(&path), locked: stores.is_empty(), name, path, free, total }
        })
        .collect()
}

pub fn start() {
    let _ = std::thread::Builder::new().name("delfin-devices".into()).spawn(|| {
        let mut first = true;
        let mut mask = 0;
        let mut asked: Option<Instant> = None;
        // (Windows says more than once that something changed, and too early.)
        let mut again: Option<Instant> = None;
        loop {
            let m = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
            if usb::CHANGED.swap(false, Ordering::Relaxed) || m != mask {
                mask = m;
                again = Some(Instant::now() + Duration::from_secs(4));
                asked = None;
            }
            if again.is_some_and(|t| Instant::now() > t) {
                again = None;
                asked = None;
            }
            let every = if WATCHED.load(Ordering::Relaxed) { 5 } else { 60 };
            if asked.is_none_or(|t| t.elapsed() > Duration::from_secs(every)) {
                asked = Some(Instant::now());
                let drives = usb_now();
                let old = lock(&NOW).clone();
                // (While photos are on their way the phone has enough to do.)
                let phones = if old.job.is_some() { old.phones.clone() } else { phones_now() };
                if !first {
                    for d in drives.iter().filter(|d| !old.usb.iter().any(|o| o.drive.letter == d.drive.letter)) {
                        tell(&d.name(), &crate::i18n::trf("Plugged in. {} free of {}", &[&crate::fsops::fmt_size(d.free), &crate::fsops::fmt_size(d.total)]));
                    }
                    for p in phones.iter().filter(|p| !old.phones.iter().any(|o| o.name == p.name)) {
                        tell(&p.name, crate::i18n::tr(if p.locked { "Plugged in. To see its files, unlock it and allow file transfer." } else { "Plugged in. Its files and photos are behind the devices icon on the panel." }));
                    }
                }
                let mut n = lock(&NOW);
                (n.usb, n.phones) = (drives, phones);
                drop(n);
                first = false;
            }
            std::thread::sleep(Duration::from_millis(700));
        }
    });
}

/// After a drive was ejected.
pub fn look_again() {
    usb::CHANGED.store(true, Ordering::Relaxed);
}

// ---------------------------------------------------------------- photos

fn hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// The files below a folder of a phone, each with the folders it is in from there on.
fn all_files(dir: &Path, below: &Path, out: &mut Vec<(PathBuf, PathBuf, u64)>, depth: usize) {
    for e in device::list(dir).unwrap_or_default().into_iter().filter(|e| !hidden(&e.name)) {
        if crate::fsops::progress::stopped() {
            return;
        }
        if e.is_dir {
            if depth < 6 {
                all_files(&e.path, &below.join(&e.name), out, depth + 1);
            }
        } else {
            out.push((e.path, below.to_path_buf(), e.size));
        }
    }
}

/// A name that can be a folder's.
fn folder_name(s: &str) -> String {
    let n: String = s.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
    let n = n.trim().trim_end_matches('.').to_string();
    if n.is_empty() { crate::i18n::tr("Phone").to_string() } else { n }
}

/// What isn't there yet, by the folder it goes to.
fn missing(files: Vec<(PathBuf, PathBuf, u64)>, dest: &Path) -> Vec<(PathBuf, Vec<PathBuf>)> {
    let mut out: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for (from, below, size) in files {
        let to = dest.join(below);
        let there = from.file_name().and_then(|n| std::fs::metadata(to.join(n)).ok()).is_some_and(|m| m.len() > 0 && (size == 0 || m.len() == size));
        if there {
            continue;
        }
        match out.iter_mut().find(|o| o.0 == to) {
            Some(o) => o.1.push(from),
            None => out.push((to, vec![from])),
        }
    }
    out
}

/// The pictures and videos of the camera to Pictures\<phone>, those that aren't there yet.
pub fn bring_photos(phone: &Phone) {
    {
        let mut n = lock(&NOW);
        if n.job.is_some() {
            return;
        }
        n.job = Some(Job { phone: phone.name.clone(), done: 0, total: None, file: String::new() });
    }
    let phone = phone.clone();
    let _ = std::thread::Builder::new().name("delfin-photos".into()).spawn(move || {
        crate::fsops::progress::clear();
        let r = bring(&phone);
        let stopped = crate::fsops::progress::stopped();
        crate::fsops::progress::clear();
        lock(&NOW).job = None;
        use crate::i18n::{tr, trf};
        match r {
            _ if stopped => tell(&phone.name, tr("Copying was stopped")),
            Ok(0) => tell(&phone.name, tr("No new photos: all of them are in Pictures already.")),
            Ok(n) => tell(&phone.name, &trf("{} photos and videos copied to Pictures.", &[&n])),
            Err(e) => tell(&phone.name, &trf("Photos couldn't be copied: {}", &[&e])),
        }
    });
}

fn bring(phone: &Phone) -> Result<usize, String> {
    let dest = dirs::picture_dir().ok_or("?")?.join(folder_name(&phone.name));
    let mut files = Vec::new();
    for store in device::list(&phone.path)?.into_iter().filter(|e| e.is_dir) {
        for d in device::list(&store.path)?.into_iter().filter(|e| e.is_dir && e.name.eq_ignore_ascii_case("DCIM")) {
            all_files(&d.path, Path::new(""), &mut files, 0);
        }
    }
    let todo = missing(files, &dest);
    let total: usize = todo.iter().map(|t| t.1.len()).sum();
    let mut done = 0;
    for (to, list) in todo {
        // (A few at a time: then it can be stopped, and one knows how far it is.)
        for some in list.chunks(5) {
            if crate::fsops::progress::stopped() {
                return Ok(done);
            }
            if let Some(j) = &mut lock(&NOW).job {
                (j.done, j.total) = (done, Some(total));
                j.file = some[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            }
            device::copy_to(some, &to)?;
            done += some.len();
        }
    }
    Ok(done)
}

pub fn stop_photos() {
    crate::fsops::progress::stop();
}

#[cfg(debug_assertions)]
fn sample() -> Devices {
    let gb = 1u64 << 30;
    Devices {
        usb: vec![Usb { drive: usb::Drive { letter: 'E', label: "PENDRIVE".into(), devinst: 0 }, free: 21 * gb, total: 58 * gb }],
        phones: vec![
            Phone { name: "Galaxy S25 Ultra".into(), path: PathBuf::from("::PC\\Galaxy S25 Ultra"), locked: false, free: 180 * gb, total: 476 * gb, battery: Some(83) },
            Phone { name: "Pixel 7".into(), path: PathBuf::from("::PC\\Pixel 7"), locked: true, free: 0, total: 0, battery: None },
        ],
        job: Some(Job { phone: "Galaxy S25 Ultra".into(), done: 120, total: Some(340), file: "20270101_120000.jpg".into() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_missing() {
        let dest = std::env::temp_dir().join(format!("delfin-photos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(dest.join("Camera")).unwrap();
        std::fs::write(dest.join("Camera").join("a.jpg"), b"12345").unwrap();
        std::fs::write(dest.join("Camera").join("half.jpg"), b"1").unwrap();
        let f = |n: &str, below: &str, size| (PathBuf::from(format!("::PC\\S25\\Phone\\DCIM\\{below}\\{n}")), PathBuf::from(below), size);
        let m = missing(vec![f("a.jpg", "Camera", 5), f("half.jpg", "Camera", 9), f("b.jpg", "Camera", 7), f("s.png", "Screenshots", 3)], &dest);
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].1.len(), m[1].0.clone()), (2, dest.join("Screenshots")));
        let _ = std::fs::remove_dir_all(&dest);
    }

    #[test]
    fn folder_names() {
        assert_eq!(folder_name("Ann's <S25>: blue."), "Ann's _S25__ blue");
        assert!(!folder_name("...").is_empty());
    }
}

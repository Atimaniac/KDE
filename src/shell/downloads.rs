//! What the browsers are downloading: how far each file is, how fast, when it
//! will be there. Two sources: the unfinished file, which grows, and the
//! browser's own list, which knows how large it will be and what it is called
//! (Chrome, Edge, Brave, Vivaldi, Opera; Firefox keeps that to itself, its
//! share comes from what it tells the taskbar: see `taskbar`).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Running,
    /// Nothing came for a while: paused, or the network is gone.
    Waiting,
    Done,
}

#[derive(Clone, Debug)]
pub struct Download {
    /// The unfinished file.
    partial: PathBuf,
    /// Where it will be.
    pub target: PathBuf,
    pub name: String,
    pub got: u64,
    pub total: Option<u64>,
    /// Bytes a second, evened out.
    pub speed: f64,
    pub state: State,
    /// The file name of the browser's program.
    pub browser: &'static str,
    grew: Instant,
    seen: Instant,
}

impl Download {
    pub fn part(&self) -> Option<f32> {
        self.total.filter(|t| *t > 0).map(|t| (self.got as f64 / t as f64).clamp(0.0, 1.0) as f32)
    }

    pub fn seconds_left(&self) -> Option<u64> {
        let left = self.total?.saturating_sub(self.got);
        (self.speed > 1.0 && self.state == State::Running).then(|| (left as f64 / self.speed).ceil() as u64)
    }

    /// The next look: so much of it is there now.
    fn grown(&mut self, got: u64, now: Instant) {
        let dt = now.duration_since(self.seen).as_secs_f64();
        self.seen = now;
        if got != self.got {
            self.grew = now;
        }
        if dt > 0.0 {
            let fresh = got.saturating_sub(self.got) as f64 / dt;
            self.speed = if self.speed == 0.0 { fresh } else { self.speed * 0.7 + fresh * 0.3 };
        }
        self.got = got;
        self.state = if now.duration_since(self.grew) > Duration::from_secs(8) { State::Waiting } else { State::Running };
        if self.state == State::Waiting {
            self.speed = 0.0;
        }
    }
}

static LIST: Mutex<Vec<Download>> = Mutex::new(Vec::new());
/// Finished since the shell last asked.
static NEWS: Mutex<Vec<Download>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Running ones first, then the finished, the newest first.
pub fn list() -> Vec<Download> {
    #[cfg(debug_assertions)]
    if std::env::var_os("DELFIN_SAMPLE").is_some() {
        return sample();
    }
    let mut l = lock(&LIST).clone();
    l.sort_by_key(|d| (d.state == State::Done, std::cmp::Reverse(d.grew)));
    l
}

pub fn news() -> Vec<Download> {
    std::mem::take(&mut *lock(&NEWS))
}

/// Forget the finished ones.
pub fn clear() {
    lock(&LIST).retain(|d| d.state != State::Done);
}

/// All of them together: how much is there (None: nobody says how large they are).
pub fn overall(l: &[Download]) -> Option<f32> {
    let (got, total) = l.iter().filter(|d| d.state != State::Done).filter_map(|d| Some((d.got, d.total?))).fold((0u64, 0u64), |a, b| (a.0 + b.0, a.1 + b.1));
    (total > 0).then(|| (got as f64 / total as f64).clamp(0.0, 1.0) as f32)
}

/// What a file is called that isn't finished yet, without that ending.
fn unfinished(name: &str) -> Option<&str> {
    const ENDINGS: [&str; 7] = [".crdownload", ".part", ".partial", ".opdownload", ".download", ".!ut", ".!qb"];
    let low = name.to_lowercase();
    ENDINGS.iter().find(|e| low.len() > e.len() && low.ends_with(**e)).and_then(|e| name.get(..name.len() - e.len()))
}

/// Firefox puts something of its own between the name and the ending: "film.Xy12_-Ab.mp4.part".
fn plain_name(stem: &str) -> String {
    let parts: Vec<&str> = stem.split('.').collect();
    if parts.len() >= 3 {
        let odd = parts[parts.len() - 2];
        if odd.len() == 8 && odd.chars().all(|c| c.is_ascii_alphanumeric() || "-_+".contains(c)) && odd.chars().any(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
            return [&parts[..parts.len() - 2].join("."), parts[parts.len() - 1]].join(".");
        }
    }
    stem.to_string()
}

/// A download in the list of a browser.
#[derive(Clone, Debug, PartialEq)]
struct Known {
    partial: PathBuf,
    target: PathBuf,
    total: Option<u64>,
    browser: &'static str,
}

/// The lists of the browsers that are there.
fn histories() -> Vec<(PathBuf, &'static str)> {
    let (Some(local), Some(roaming)) = (dirs::data_local_dir(), dirs::config_dir()) else { return Vec::new() };
    let mut out = Vec::new();
    for (root, exe) in [
        (local.join(r"Google\Chrome\User Data"), "chrome.exe"),
        (local.join(r"Microsoft\Edge\User Data"), "msedge.exe"),
        (local.join(r"BraveSoftware\Brave-Browser\User Data"), "brave.exe"),
        (local.join(r"Vivaldi\User Data"), "vivaldi.exe"),
        (local.join(r"Chromium\User Data"), "chrome.exe"),
        (roaming.join(r"Opera Software\Opera Stable"), "opera.exe"),
        (roaming.join(r"Opera Software\Opera GX Stable"), "opera.exe"),
    ] {
        let mut profiles = vec![root.join("History")];
        profiles.extend(std::fs::read_dir(&root).into_iter().flatten().flatten().filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n == "Default" || n.starts_with("Profile ")
        }).map(|e| e.path().join("History")));
        out.extend(profiles.into_iter().filter(|p| p.is_file()).map(|p| (p, exe)));
    }
    out
}

/// What a browser says it is downloading. (It keeps the file to itself while it
/// runs: it is read as it lies on the disk, and a torn read is tried again later.)
fn known(history: &Path, browser: &'static str) -> Option<Vec<Known>> {
    use rusqlite::{Connection, OpenFlags};
    let uri = format!("file:{}?immutable=1", history.to_string_lossy().replace('\\', "/").replace('%', "%25").replace('?', "%3f").replace('#', "%23").replacen("", "/", 1));
    let db = Connection::open_with_flags(uri, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
    // (0: in progress. An interrupted one that goes on is in progress again.)
    let mut q = db.prepare("SELECT current_path, target_path, total_bytes FROM downloads WHERE state = 0 ORDER BY id DESC LIMIT 50").ok()?;
    let rows = q
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))
        .ok()?
        .flatten()
        .map(|(partial, target, total)| Known { partial: partial.into(), target: target.into(), total: u64::try_from(total).ok().filter(|t| *t > 0), browser })
        .collect();
    Some(rows)
}

/// Unfinished files of a folder.
fn partials(dir: &Path) -> Vec<(PathBuf, String)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            Some((e.path(), plain_name(unfinished(&name)?)))
        })
        .collect()
}

/// One look: what there is now, from what there was.
fn look(old: Vec<Download>, dir: Option<&Path>, listed: &[Known], now: Instant) -> (Vec<Download>, Vec<Download>) {
    let mut there: Vec<(PathBuf, String)> = dir.map(partials).unwrap_or_default();
    for k in listed {
        if !there.iter().any(|t| t.0 == k.partial) && k.partial.is_file() {
            there.push((k.partial.clone(), String::new()));
        }
    }
    let (mut out, mut news) = (Vec::new(), Vec::new());
    for (partial, guess) in there {
        // (Asked by name: a folder's list is behind while a file is being written.)
        let Ok(m) = std::fs::metadata(&partial) else { continue };
        let before = old.iter().find(|d| d.partial == partial && d.state != State::Done);
        // One that was given up long ago and never deleted.
        if before.is_none() && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|e| e > Duration::from_secs(120))) {
            continue;
        }
        let mut d = before.cloned().unwrap_or_else(|| Download {
            target: partial.with_file_name(&guess),
            name: guess,
            partial: partial.clone(),
            got: m.len(),
            total: None,
            speed: 0.0,
            state: State::Running,
            browser: if partial.extension().is_some_and(|e| e.eq_ignore_ascii_case("part")) { "firefox.exe" } else { "" },
            grew: now,
            seen: now,
        });
        if before.is_some() {
            d.grown(m.len(), now);
        }
        if let Some(k) = listed.iter().find(|k| k.partial == partial) {
            d.total = k.total.or(d.total);
            d.browser = k.browser;
            d.target = k.target.clone();
            d.name = k.target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(d.name);
        }
        out.push(d);
    }
    for mut d in old {
        if d.state == State::Done {
            out.push(d);
        } else if !d.partial.exists() {
            // Finished, or given up: is there what it was to become? (As large as it was, at least.)
            if let Some(len) = std::fs::metadata(&d.target).ok().map(|m| m.len()).filter(|l| *l > 0 && *l >= d.got) {
                d.state = State::Done;
                d.got = len;
                d.total = Some(len);
                d.speed = 0.0;
                d.grew = now;
                news.push(d.clone());
                out.push(d);
            }
        }
    }
    (out, news)
}

pub fn start() {
    let _ = std::thread::Builder::new().name("delfin-downloads".into()).spawn(|| {
        let dir = dirs::download_dir();
        let mut times: Vec<(PathBuf, Option<std::time::SystemTime>, Vec<Known>)> = Vec::new();
        let mut places: (Vec<(PathBuf, &'static str)>, Option<Instant>) = (Vec::new(), None);
        loop {
            // New browsers and profiles are rare.
            if places.1.is_none_or(|t| t.elapsed() > Duration::from_secs(120)) {
                places = (histories(), Some(Instant::now()));
            }
            for (p, exe) in &places.0 {
                let time = std::fs::metadata(p).and_then(|m| m.modified()).ok();
                let i = times.iter().position(|t| t.0 == *p).unwrap_or_else(|| {
                    times.push((p.clone(), None, Vec::new()));
                    times.len() - 1
                });
                if times[i].1 != time {
                    if let Some(k) = known(p, exe) {
                        times[i].1 = time;
                        times[i].2 = k;
                    }
                }
            }
            let listed: Vec<Known> = times.iter().flat_map(|t| t.2.clone()).collect();
            let old = lock(&LIST).clone();
            let (new, news) = look(old, dir.as_deref(), &listed, Instant::now());
            let busy = new.iter().any(|d| d.state != State::Done);
            {
                let mut l = lock(&LIST);
                // (Cleared by hand meanwhile: what was finished stays away.)
                let kept: Vec<PathBuf> = l.iter().filter(|d| d.state == State::Done).map(|d| d.target.clone()).collect();
                *l = new.into_iter().filter(|d| d.state != State::Done || kept.contains(&d.target) || news.iter().any(|n| n.target == d.target)).collect();
                // The last twenty.
                while l.len() > 20 && l.iter().any(|d| d.state == State::Done) {
                    let oldest = l.iter().enumerate().filter(|d| d.1.state == State::Done).min_by_key(|d| d.1.grew).map(|d| d.0);
                    l.remove(oldest.unwrap_or(0));
                }
            }
            lock(&NEWS).extend(news);
            std::thread::sleep(Duration::from_millis(if busy { 1000 } else { 2500 }));
        }
    });
}

#[cfg(debug_assertions)]
fn sample() -> Vec<Download> {
    let now = Instant::now();
    let mb = 1024 * 1024;
    let d = |name: &str, got: u64, total: Option<u64>, speed: f64, state| Download { partial: PathBuf::new(), target: PathBuf::from(name), name: name.into(), got, total, speed, state, browser: "notepad.exe", grew: now, seen: now };
    vec![
        d("pop-os_24.04_amd64_nvidia.iso", 1480 * mb, Some(2900 * mb), 11.5 * mb as f64, State::Running),
        d("film.mkv", 312 * mb, None, 2.1 * mb as f64, State::Running),
        d("sterownik.zip", 88 * mb, Some(88 * mb), 0.0, State::Done),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(unfinished("film.mkv.crdownload"), Some("film.mkv"));
        assert_eq!(unfinished(".part"), None);
        assert_eq!(unfinished("partytura.pdf"), None);
        assert_eq!(unfinished("Żółw.zip.PART"), Some("Żółw.zip"));
        assert_eq!(plain_name("film.Xy12_-Ab.mp4"), "film.mp4");
        assert_eq!(plain_name("raport.koncowy.pdf"), "raport.koncowy.pdf");
        assert_eq!(plain_name("archive.tar.gz"), "archive.tar.gz");
    }

    #[test]
    fn from_the_first_byte_to_the_last() {
        let dir = std::env::temp_dir().join(format!("delfin-downloads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (partial, target) = (dir.join("Unconfirmed 123.crdownload"), dir.join("gra.zip"));
        let listed = [Known { partial: partial.clone(), target: target.clone(), total: Some(4000), browser: "chrome.exe" }];
        let t = Instant::now();
        std::fs::write(&partial, vec![0u8; 1000]).unwrap();
        let (l, _) = look(Vec::new(), Some(&dir), &listed, t);
        assert_eq!((l.len(), l[0].name.as_str(), l[0].part()), (1, "gra.zip", Some(0.25)));
        std::fs::write(&partial, vec![0u8; 2000]).unwrap();
        let (l, _) = look(l, Some(&dir), &listed, t + Duration::from_secs(1));
        assert_eq!((l[0].got, l[0].speed, l[0].seconds_left()), (2000, 1000.0, Some(2)));
        assert_eq!(overall(&l), Some(0.5));
        // It stands still.
        let (l, _) = look(l, Some(&dir), &listed, t + Duration::from_secs(20));
        assert_eq!((l[0].state, l[0].seconds_left()), (State::Waiting, None));
        // There.
        std::fs::write(&partial, vec![0u8; 4000]).unwrap();
        std::fs::rename(&partial, &target).unwrap();
        let (l, news) = look(l, Some(&dir), &[], t + Duration::from_secs(21));
        assert_eq!((l.len(), l[0].state, news.len()), (1, State::Done, 1));
        let (l, news) = look(l, Some(&dir), &[], t + Duration::from_secs(22));
        assert_eq!((l.len(), news.len()), (1, 0), "told once");
        // Given up: gone without a trace.
        std::fs::write(dir.join("x.bin.part"), b"12345").unwrap();
        let (l, _) = look(l, Some(&dir), &[], t + Duration::from_secs(23));
        assert_eq!(l.len(), 2);
        std::fs::remove_file(dir.join("x.bin.part")).unwrap();
        let (l, news) = look(l, Some(&dir), &[], t + Duration::from_secs(24));
        assert_eq!((l.len(), news.len()), (1, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_browsers_list() {
        let f = std::env::temp_dir().join(format!("delfin history {}", std::process::id()));
        let _ = std::fs::remove_file(&f);
        {
            let db = rusqlite::Connection::open(&f).unwrap();
            db.execute_batch("CREATE TABLE downloads (id INTEGER PRIMARY KEY, current_path TEXT, target_path TEXT, total_bytes INTEGER, state INTEGER);
                INSERT INTO downloads VALUES (1,'C:\\d\\a.crdownload','C:\\d\\a.zip',500,0),(2,'C:\\d\\b.zip','C:\\d\\b.zip',7,1),(3,'C:\\d\\c.crdownload','C:\\d\\c',0,0);").unwrap();
        }
        let k = known(&f, "chrome.exe").unwrap();
        assert_eq!(k.len(), 2);
        assert_eq!((k[0].total, k[1].total), (None, Some(500)));
        let _ = std::fs::remove_file(&f);
    }
}

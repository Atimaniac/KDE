//! Where the time of the shell's steps goes (test builds, `DELFIN_LAPS=1`): every ten seconds to stderr.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Instant;

thread_local!(static ALL: RefCell<(Option<Instant>, Option<Instant>, BTreeMap<&'static str, (u32, f64, f64)>)> = const { RefCell::new((None, None, BTreeMap::new())) });

/// How long after the start of the program (`DELFIN_LAPS=a file that is there`, in every build).
pub fn since_start(what: &str) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::{SystemInformation::GetSystemTimePreciseAsFileTime, Threading::{GetCurrentProcess, GetProcessTimes}};
    if std::env::var_os("DELFIN_LAPS").is_none() {
        return;
    }
    unsafe {
        let mut t: [FILETIME; 5] = std::mem::zeroed();
        let [a, b, c, d, now] = &mut t;
        GetProcessTimes(GetCurrentProcess(), a, b, c, d);
        GetSystemTimePreciseAsFileTime(now);
        let n = |f: &FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        let text = format!("START {what}: {:.1} ms\n", (n(now) - n(a)) as f64 / 10_000.0);
        let to = std::env::var_os("DELFIN_LAPS").and_then(|f| std::fs::OpenOptions::new().append(true).open(f).ok());
        let _ = to.map(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
    }
}

/// What was done since the last call.
pub fn lap(name: &'static str) {
    if !cfg!(debug_assertions) {
        return;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("DELFIN_LAPS").is_some()) {
        return;
    }
    ALL.with(|a| {
        let a = &mut *a.borrow_mut();
        let now = Instant::now();
        if let Some(t) = a.0.filter(|_| !name.is_empty()) {
            let ms = (now - t).as_secs_f64() * 1000.0;
            let e = a.2.entry(name).or_default();
            (e.0, e.1, e.2) = (e.0 + 1, e.1 + ms, e.2.max(ms));
        }
        if a.1.get_or_insert(now).elapsed().as_secs() >= 10 {
            a.1 = Some(now);
            let mut v: Vec<_> = std::mem::take(&mut a.2).into_iter().collect();
            v.sort_by(|x, y| y.1 .1.total_cmp(&x.1 .1));
            eprintln!("LAPS {:.1} ms", v.iter().map(|x| x.1 .1).sum::<f64>());
            v.iter().for_each(|(n, (k, sum, max))| eprintln!("LAP {n:<14} {k:>4} x  {sum:8.2} ms, worst {max:6.2}"));
        }
        a.0 = Some(Instant::now());
    });
}

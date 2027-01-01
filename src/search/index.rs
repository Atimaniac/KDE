//! The names of all files of one drive, in memory, and looking for words in them.
//!
//! NTFS numbers its files, so an entry is found by its number and knows the
//! number of its folder: paths are put together only for what is shown.

use memchr::memmem::Finder;

/// The number of the root folder on every NTFS drive.
pub const ROOT: u32 = 5;
/// Larger than any real drive: what would only eat memory.
const MOST: u64 = 200_000_000;

const USED: u8 = 1;
const FOLDER: u8 = 2;
/// The insides of Windows, of programs and of caches: shown after the user's own files.
const NOISE: u8 = 4;
const HIDDEN: u8 = 8;

#[derive(Clone, Copy, Default)]
struct Entry {
    parent: u32,
    /// Where the name for comparing starts; the one to show follows, if it differs.
    at: u32,
    plain: u16,
    shown: u16,
    /// NTFS uses numbers again: how many times this one was.
    seq: u16,
    flags: u8,
}

#[derive(Default)]
pub struct Index {
    entries: Vec<Entry>,
    names: Vec<u8>,
    garbage: usize,
    count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub score: i32,
    pub id: u32,
}

/// How a name is compared: small letters, Polish ones without their marks.
pub fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c.to_ascii_lowercase());
            continue;
        }
        for c in c.to_lowercase() {
            out.push(match c {
                'ą' => 'a',
                'ć' => 'c',
                'ę' => 'e',
                'ł' => 'l',
                'ń' => 'n',
                'ó' => 'o',
                'ś' => 's',
                'ź' | 'ż' => 'z',
                c => c,
            });
        }
    }
    out
}

fn is_noise(plain: &str, parent: u32) -> bool {
    match plain {
        "$recycle.bin" | "appdata" | "node_modules" | ".git" | "__pycache__" | ".cargo" | ".rustup" | ".vscode" | ".gradle" | ".nuget" => true,
        "windows" | "program files" | "program files (x86)" | "programdata" | "system volume information" | "recovery" | "windows.old" | "$windows.~bt" => parent == ROOT,
        _ => false,
    }
}

impl Index {
    pub fn len(&self) -> usize {
        self.count
    }

    /// A new file, or a new name or folder of one. `id`: number and sequence as NTFS gives them.
    pub fn set(&mut self, id: u64, parent: u64, name: &str, folder: bool, hidden: bool) {
        let (n, p) = (id & 0xFFFF_FFFF_FFFF, parent & 0xFFFF_FFFF_FFFF);
        if n > MOST || p > MOST || name.is_empty() {
            return;
        }
        let (n, parent) = (n as usize, p as u32);
        if n as u32 == ROOT {
            return;
        }
        self.remove(id);
        let easy = plain(name);
        let differs = easy != name;
        let bytes = easy.len() + if differs { name.len() } else { 0 };
        if self.names.len() + bytes > u32::MAX as usize || easy.len() > u16::MAX as usize || name.len() > u16::MAX as usize {
            return;
        }
        if n >= self.entries.len() {
            self.entries.resize(n + 1, Entry::default());
        }
        let at = self.names.len() as u32;
        self.names.extend_from_slice(easy.as_bytes());
        if differs {
            self.names.extend_from_slice(name.as_bytes());
        }
        let noise = folder && is_noise(&easy, parent);
        self.entries[n] = Entry {
            parent,
            at,
            plain: easy.len() as u16,
            shown: if differs { name.len() as u16 } else { 0 },
            seq: (id >> 48) as u16,
            flags: USED | if folder { FOLDER } else { 0 } | if noise { NOISE } else { 0 } | if hidden { HIDDEN } else { 0 },
        };
        self.count += 1;
    }

    pub fn remove(&mut self, id: u64) {
        let n = (id & 0xFFFF_FFFF_FFFF) as usize;
        let Some(e) = self.entries.get_mut(n).filter(|e| e.flags & USED != 0) else { return };
        self.garbage += e.plain as usize + e.shown as usize;
        *e = Entry::default();
        self.count -= 1;
        if self.garbage > 4 << 20 && self.garbage > self.names.len() / 3 {
            self.pack();
        }
    }

    /// Throw the names out that nothing uses any more.
    fn pack(&mut self) {
        let mut names = Vec::with_capacity(self.names.len() - self.garbage);
        for e in self.entries.iter_mut().filter(|e| e.flags & USED != 0) {
            let from = e.at as usize;
            e.at = names.len() as u32;
            names.extend_from_slice(&self.names[from..from + e.plain as usize + e.shown as usize]);
        }
        self.names = names;
        self.garbage = 0;
    }

    /// After reading a whole drive.
    pub fn shrink(&mut self) {
        self.entries.shrink_to_fit();
        self.names.shrink_to_fit();
    }

    fn entry(&self, n: u32) -> Option<&Entry> {
        self.entries.get(n as usize).filter(|e| e.flags & USED != 0)
    }

    fn compared(&self, e: &Entry) -> &[u8] {
        &self.names[e.at as usize..e.at as usize + e.plain as usize]
    }

    pub fn name(&self, n: u32) -> Option<&str> {
        let e = self.entry(n)?;
        let (from, len) = if e.shown == 0 { (e.at as usize, e.plain) } else { (e.at as usize + e.plain as usize, e.shown) };
        std::str::from_utf8(&self.names[from..from + len as usize]).ok()
    }

    pub fn is_folder(&self, n: u32) -> bool {
        self.entry(n).is_some_and(|e| e.flags & FOLDER != 0)
    }

    /// The folder something is in, as NTFS names it (number and sequence).
    pub fn folder_id(&self, n: u32) -> Option<u64> {
        let p = self.entry(n)?.parent;
        if p == ROOT {
            return Some(ROOT as u64 | (ROOT as u64) << 48);
        }
        Some(p as u64 | (self.entry(p)?.seq as u64) << 48)
    }

    /// `\Users\Ala\notes.txt`; none when a folder on the way isn't known.
    pub fn path(&self, n: u32) -> Option<String> {
        let mut parts = Vec::new();
        let mut at = n;
        while at != ROOT {
            parts.push(self.name(at)?);
            at = self.entry(at)?.parent;
            if parts.len() > 400 {
                return None;
            }
        }
        let mut s = String::with_capacity(parts.iter().map(|p| p.len() + 1).sum());
        for p in parts.iter().rev() {
            s.push('\\');
            s.push_str(p);
        }
        Some(s)
    }

    /// In the insides of Windows and the like, or hidden.
    fn in_noise(&self, n: u32) -> bool {
        let mut at = n;
        for _ in 0..400 {
            let Some(e) = self.entry(at) else { return true };
            if e.flags & (NOISE | HIDDEN) != 0 {
                return true;
            }
            if e.parent == ROOT {
                return false;
            }
            at = e.parent;
        }
        true
    }

    /// The best `most` names that have every word of the query, best first.
    pub fn find(&self, query: &str, most: usize) -> Vec<Hit> {
        let words = words(query);
        if words.is_empty() || most == 0 {
            return Vec::new();
        }
        let threads = if self.entries.len() > 150_000 { std::thread::available_parallelism().map_or(1, |n| n.get()).min(4) } else { 1 };
        let size = self.entries.len().div_ceil(threads).max(1);
        let mut all: Vec<Hit> = if threads == 1 {
            self.scan(0, self.entries.len(), &words, most)
        } else {
            std::thread::scope(|s| {
                let jobs: Vec<_> = (0..threads)
                    .map(|i| {
                        let words = &words;
                        s.spawn(move || self.scan(i * size, ((i + 1) * size).min(self.entries.len()), words, most))
                    })
                    .collect();
                jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
            })
        };
        order(&mut all);
        all.truncate(most);
        all
    }

    fn scan(&self, from: usize, to: usize, words: &[String], most: usize) -> Vec<Hit> {
        // The longest word is the rarest one.
        let mut sorted: Vec<&String> = words.iter().collect();
        sorted.sort_by_key(|w| std::cmp::Reverse(w.len()));
        let finders: Vec<Finder> = sorted.iter().map(|w| Finder::new(w.as_bytes())).collect();
        let whole = words.join(" ");
        let first = &words[0];
        let mut best: Vec<Hit> = Vec::new();
        let mut least = i32::MIN;
        for n in from..to.min(self.entries.len()) {
            let e = &self.entries[n];
            if e.flags & USED == 0 || (e.plain as usize) < sorted[0].len() {
                continue;
            }
            let name = self.compared(e);
            if !finders.iter().all(|f| f.find(name).is_some()) {
                continue;
            }
            let mut score = score(name, &whole, first) + if e.flags & FOLDER != 0 { 40 } else { 0 };
            if score <= least {
                continue;
            }
            if self.in_noise(n as u32) {
                score -= 5000;
                if score <= least {
                    continue;
                }
            }
            best.push(Hit { score, id: n as u32 });
            if best.len() >= most * 2 + 64 {
                order(&mut best);
                best.truncate(most);
                least = best.last().map_or(i32::MIN, |h| h.score);
            }
        }
        order(&mut best);
        best.truncate(most);
        best
    }
}

fn order(v: &mut [Hit]) {
    v.sort_by(|a, b| b.score.cmp(&a.score).then(a.id.cmp(&b.id)));
}

/// The words a name must have (`*.pdf` is the word `.pdf`).
pub fn words(query: &str) -> Vec<String> {
    plain(query).split(|c: char| c.is_whitespace() || matches!(c, '*' | '?' | '"')).filter(|w| !w.is_empty()).take(8).map(str::to_string).collect()
}

/// The whole name, the name without its ending, its beginning, a word in it, anywhere.
fn score(name: &[u8], whole: &str, first: &str) -> i32 {
    let w = whole.as_bytes();
    let kind = if name == w {
        4
    } else if name.starts_with(w) && name.get(w.len()) == Some(&b'.') {
        3
    } else if name.starts_with(w) || name.starts_with(first.as_bytes()) {
        2
    } else {
        let f = first.as_bytes();
        let at_word = name.windows(f.len()).enumerate().any(|(i, x)| x == f && i > 0 && !name[i - 1].is_ascii_alphanumeric() && name[i - 1] < 128);
        at_word as i32
    };
    kind * 1000 - name.len().min(250) as i32 * 2
}

// ---------------------------------------------------------------- what Windows says about a drive

/// One record of the change journal or of the table of files.
#[derive(Debug, PartialEq)]
pub struct Record {
    pub id: u64,
    pub parent: u64,
    pub reason: u32,
    pub attributes: u32,
    pub name: Option<String>,
}

const DELETED: u32 = 0x200;
const FOLDER_ATTRIBUTE: u32 = 0x10;
const HIDDEN_ATTRIBUTE: u32 = 0x2;
const OLD_NAME: u32 = 0x1000;
const NEW_NAME: u32 = 0x2000;
const LINK_CHANGE: u32 = 0x1_0000;

/// The records (USN_RECORD_V2) in an answer, after its first eight bytes.
pub fn records(mut b: &[u8]) -> Vec<Record> {
    let mut out = Vec::new();
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let u64_at = |b: &[u8], i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    while b.len() >= 60 {
        let len = u32_at(b, 0) as usize;
        if len < 60 || len > b.len() {
            break;
        }
        let r = &b[..len];
        b = &b[len..];
        if u16_at(r, 4) != 2 {
            continue;
        }
        let (size, from) = (u16_at(r, 56) as usize, u16_at(r, 58) as usize);
        let name = r.get(from..from + size).and_then(|n| {
            let wide: Vec<u16> = n.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16(&wide).ok().filter(|s| !s.contains('\0'))
        });
        out.push(Record { id: u64_at(r, 8), parent: u64_at(r, 16), reason: u32_at(r, 40), attributes: u32_at(r, 52), name });
    }
    out
}

impl Index {
    pub fn apply(&mut self, r: &Record) {
        if r.reason & DELETED != 0 {
            self.remove(r.id);
        } else if (r.reason & OLD_NAME != 0 && r.reason & NEW_NAME == 0) || r.reason & LINK_CHANGE != 0 {
            // (The new name has a record of its own; a second name of a file isn't listed.)
        } else if let Some(name) = &r.name {
            self.set(r.id, r.parent, name, r.attributes & FOLDER_ATTRIBUTE != 0, r.attributes & HIDDEN_ATTRIBUTE != 0);
        } else {
            self.remove(r.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> u64 {
        n | 1 << 48
    }

    fn sample() -> Index {
        let mut x = Index::default();
        let root = 5 | 5 << 48;
        x.set(id(30), root, "Users", true, false);
        x.set(id(31), id(30), "Ala", true, false);
        x.set(id(32), id(31), "Zdjęcia Łeba.PDF", false, false);
        x.set(id(33), id(31), "raport", true, false);
        x.set(id(34), id(33), "Raport roczny 2026.docx", false, false);
        x.set(id(35), id(33), "stary raport.docx", false, false);
        x.set(id(40), root, "Windows", true, false);
        x.set(id(41), id(40), "raport", false, false);
        x
    }

    fn names(x: &Index, q: &str) -> Vec<String> {
        x.find(q, 10).iter().map(|h| x.path(h.id).unwrap()).collect()
    }

    #[test]
    fn finds_and_orders() {
        let x = sample();
        assert_eq!(names(&x, "RAPORT"), [r"\Users\Ala\raport", r"\Users\Ala\raport\Raport roczny 2026.docx", r"\Users\Ala\raport\stary raport.docx", r"\Windows\raport"]);
        assert_eq!(names(&x, "zdjecia leba"), [r"\Users\Ala\Zdjęcia Łeba.PDF"]);
        assert_eq!(names(&x, "łeba *.pdf"), [r"\Users\Ala\Zdjęcia Łeba.PDF"]);
        assert!(names(&x, "raport pdf").is_empty() && names(&x, "  ").is_empty() && names(&x, "*").is_empty());
        assert_eq!(x.find("raport", 2).len(), 2);
    }

    #[test]
    fn follows_changes() {
        let mut x = sample();
        // The folder gets another name: what is in it moves along.
        x.apply(&Record { id: id(33), parent: id(30), reason: OLD_NAME, attributes: 0x10, name: Some("raport".into()) });
        x.apply(&Record { id: id(33), parent: id(30), reason: NEW_NAME, attributes: 0x10, name: Some("Archiwum".into()) });
        assert_eq!(names(&x, "roczny"), [r"\Users\Archiwum\Raport roczny 2026.docx"]);
        x.apply(&Record { id: id(34), parent: id(33), reason: DELETED | 0x100, attributes: 0, name: Some("Raport roczny 2026.docx".into()) });
        assert!(names(&x, "roczny").is_empty());
        // What is left of a folder that is gone isn't shown with half a path.
        x.remove(id(33));
        assert_eq!(x.find("stary", 5).iter().filter_map(|h| x.path(h.id)).count(), 0);
        assert_eq!(x.len(), 6);
        assert_eq!(x.folder_id(32), Some(id(31)));
        assert_eq!(x.folder_id(30), Some(5 | 5 << 48));
    }

    #[test]
    fn packing_keeps_names() {
        let mut x = Index::default();
        for round in 0..6 {
            for n in 0..40_000u64 {
                x.set(id(100 + n), 5, &format!("Plik numer {n} w rundzie {round}.txt"), false, false);
            }
        }
        assert_eq!(x.len(), 40_000);
        assert!(x.names.len() < 9 << 20, "{}", x.names.len());
        assert_eq!(x.name(139), Some("Plik numer 39 w rundzie 5.txt"));
    }

    fn record(name: &str) -> Vec<u8> {
        let n: Vec<u8> = name.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        let len = (60 + n.len()).next_multiple_of(8);
        let mut r = vec![0u8; len];
        r[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        r[4] = 2;
        r[8..16].copy_from_slice(&id(77).to_le_bytes());
        r[16..24].copy_from_slice(&id(30).to_le_bytes());
        r[40..44].copy_from_slice(&0x100u32.to_le_bytes());
        r[52..56].copy_from_slice(&0x20u32.to_le_bytes());
        r[56..58].copy_from_slice(&(n.len() as u16).to_le_bytes());
        r[58] = 60;
        r[60..60 + n.len()].copy_from_slice(&n);
        r
    }

    #[test]
    fn reads_records() {
        let mut b = record("żółw.txt");
        b.extend(record("b"));
        let r = records(&b);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0], Record { id: id(77), parent: id(30), reason: 0x100, attributes: 0x20, name: Some("żółw.txt".into()) });
        // Broken ones end the reading instead of the program.
        for cut in 0..b.len() {
            records(&b[..cut]);
        }
        b[56] = 255;
        b[57] = 255;
        assert_eq!(records(&b)[0].name, None);
        b[0..4].fill(255);
        assert!(records(&b).is_empty());
    }

    /// `cargo test --release bench_names -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_names() {
        let mut x = Index::default();
        let t = std::time::Instant::now();
        for n in 0..1_000_000u64 {
            let p = if n < 1000 { 5 } else { id(100 + n % 1000) };
            x.set(id(100 + n), p, &format!("Plik_{}_{:x}.{}", n, n.wrapping_mul(0x9E3779B97F4A7C15), ["dll", "txt", "png", "docx"][n as usize % 4]), n < 1000, false);
        }
        println!("built in {:?}, {} MB", t.elapsed(), (x.names.len() + x.entries.len() * std::mem::size_of::<Entry>()) >> 20);
        for q in ["a", "plik", "docx 999", "9999", "nothing at all"] {
            let t = std::time::Instant::now();
            let n = x.find(q, 200).len();
            println!("{q:>15}: {n} in {:?}", t.elapsed());
        }
    }
}

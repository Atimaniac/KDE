//! The Compose key of Linux: that key, then two or three others, make a letter
//! that isn't on the keyboard: `Compose ' e` é, `Compose - - -` —, `Compose = e` €.

/// Signs by what they look like. (Two keys work in either order.)
const SIGNS: &[(&str, &str)] = &[
    ("oc", "©"), ("OC", "©"), ("or", "®"), ("OR", "®"), ("tm", "™"), ("TM", "™"), ("so", "§"), ("p!", "¶"), ("P!", "¶"),
    ("--.", "–"), ("---", "—"), ("..", "…"), ("<<", "«"), (">>", "»"), (",\"", "„"), (">\"", "”"), ("<\"", "“"), ("<'", "‘"), (">'", "’"), (",'", "‚"),
    ("=e", "€"), ("=c", "€"), ("=C", "€"), ("=E", "€"), ("-l", "£"), ("-L", "£"), ("=y", "¥"), ("=Y", "¥"), ("|c", "¢"), ("/c", "¢"),
    ("ss", "ß"), ("ae", "æ"), ("AE", "Æ"), ("oe", "œ"), ("OE", "Œ"), ("/o", "ø"), ("/O", "Ø"), ("/l", "ł"), ("/L", "Ł"), ("/d", "đ"), ("/D", "Đ"), ("dh", "ð"), ("DH", "Ð"), ("th", "þ"), ("TH", "Þ"),
    ("oa", "å"), ("oA", "Å"), ("ou", "ů"), ("oU", "Ů"), (".i", "ı"), ("mu", "µ"),
    ("12", "½"), ("14", "¼"), ("34", "¾"), ("13", "⅓"), ("23", "⅔"), ("oo", "°"), ("+-", "±"), ("xx", "×"), (":-", "÷"), ("/=", "≠"), ("<=", "≤"), (">=", "≥"), ("88", "∞"), ("%o", "‰"), ("~~", "≈"),
    ("^0", "⁰"), ("^1", "¹"), ("^2", "²"), ("^3", "³"), ("^4", "⁴"), ("_1", "₁"), ("_2", "₂"), ("_3", "₃"),
    ("->", "→"), ("<-", "←"), ("|^", "↑"), ("|v", "↓"), ("!!", "¡"), ("??", "¿"), ("<3", "♥"), (":)", "☺"), ("ok", "✓"), ("OK", "✔"), ("no", "№"), ("No", "№"), ("**", "•"), ("  ", "\u{a0}"),
];

/// A mark over or under a letter: its key, and the mark by itself.
const MARKS: [(char, char); 10] = [
    ('\'', '\u{301}'), ('`', '\u{300}'), ('^', '\u{302}'), ('"', '\u{308}'), ('~', '\u{303}'),
    (',', '\u{327}'), (';', '\u{328}'), ('<', '\u{30C}'), ('.', '\u{307}'), ('-', '\u{304}'),
];

#[derive(Debug, PartialEq)]
pub enum Made {
    /// Nothing yet: more keys have to follow.
    More,
    Sign(String),
    /// Nothing begins like that.
    Nothing,
}

/// Letter and mark as one, if there is such a letter.
fn joined(letter: char, mark: char) -> Option<String> {
    use windows_sys::Win32::Globalization::{NormalizationC, NormalizeString};
    if !letter.is_alphabetic() {
        return None;
    }
    let from: Vec<u16> = format!("{letter}{mark}").encode_utf16().collect();
    let mut to = [0u16; 16];
    let n = unsafe { NormalizeString(NormalizationC, from.as_ptr(), from.len() as i32, to.as_mut_ptr(), 16) };
    let s = String::from_utf16_lossy(to.get(..n.max(0) as usize)?);
    (s.chars().count() == 1).then_some(s)
}

pub fn make(keys: &str) -> Made {
    let back: String = keys.chars().rev().collect();
    let two = keys.chars().count() == 2;
    if let Some(s) = SIGNS.iter().find(|s| s.0 == keys || two && s.0 == back) {
        return Made::Sign(s.1.into());
    }
    if two {
        let (a, b) = (keys.chars().next().unwrap_or(' '), back.chars().next().unwrap_or(' '));
        for (x, y) in [(a, b), (b, a)] {
            if let Some(s) = MARKS.iter().find(|m| m.0 == x).and_then(|m| joined(y, m.1)) {
                return Made::Sign(s);
            }
        }
    }
    let begins = SIGNS.iter().any(|s| s.0.starts_with(keys));
    // (One key can always begin something: a letter that gets a mark, a mark, a sign.)
    if begins || keys.chars().count() < 2 { Made::More } else { Made::Nothing }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_signs() {
        let is = |k: &str, s: &str| assert_eq!(make(k), Made::Sign(s.into()), "{k}");
        for (k, s) in [("'e", "é"), ("e'", "é"), ("\"u", "ü"), (";a", "ą"), (",c", "ç"), ("<s", "š"), (".z", "ż"), ("~n", "ñ"), ("l/", "ł"), ("=e", "€"), ("e=", "€"), ("---", "—"), ("->", "→"), ("oc", "©")] {
            is(k, s);
        }
        assert_eq!(make("-"), Made::More);
        assert_eq!(make("--"), Made::More);
        assert_eq!(make("qq"), Made::Nothing);
        assert_eq!(make("--x"), Made::Nothing);
        // None of them hides a longer one.
        for (k, _) in SIGNS {
            assert!((1..k.chars().count()).all(|n| make(&k.chars().take(n).collect::<String>()) == Made::More), "{k}");
        }
    }
}

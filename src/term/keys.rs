//! What keys and the mouse say to a program in a terminal.

use super::vt::Mouse;

#[derive(Clone, Copy, Default, Debug)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Mods {
    /// As xterm counts them: 1 for none.
    fn number(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }
}

/// `text`: what Slint calls the key (signs of its own for arrows and the like).
/// None: nothing for the program.
pub fn bytes(text: &str, m: Mods, app: bool) -> Option<Vec<u8>> {
    use slint::platform::Key;
    let c = text.chars().next()?;
    let is = |k: Key| char::from(k) == c;
    let n = m.number();
    // Arrows, Home, End: `ESC [ A`, `ESC O A` in the application mode, `ESC [ 1 ; 5 A` with others held.
    for (k, last) in [(Key::UpArrow, 'A'), (Key::DownArrow, 'B'), (Key::RightArrow, 'C'), (Key::LeftArrow, 'D'), (Key::Home, 'H'), (Key::End, 'F')] {
        if is(k) {
            return Some(if n > 1 { format!("\x1b[1;{n}{last}") } else if app { format!("\x1bO{last}") } else { format!("\x1b[{last}") }.into_bytes());
        }
    }
    for (k, code) in [(Key::Insert, 2), (Key::Delete, 3), (Key::PageUp, 5), (Key::PageDown, 6), (Key::F5, 15), (Key::F6, 17), (Key::F7, 18), (Key::F8, 19), (Key::F9, 20), (Key::F10, 21), (Key::F11, 23), (Key::F12, 24)] {
        if is(k) {
            return Some(if n > 1 { format!("\x1b[{code};{n}~") } else { format!("\x1b[{code}~") }.into_bytes());
        }
    }
    for (k, last) in [(Key::F1, 'P'), (Key::F2, 'Q'), (Key::F3, 'R'), (Key::F4, 'S')] {
        if is(k) {
            return Some(if n > 1 { format!("\x1b[1;{n}{last}") } else { format!("\x1bO{last}") }.into_bytes());
        }
    }
    let alt = |b: Vec<u8>| if m.alt && !m.ctrl { [vec![0x1b], b].concat() } else { b };
    if is(Key::Return) {
        return Some(alt(b"\r".to_vec()));
    }
    if is(Key::Backspace) {
        return Some(alt(vec![if m.ctrl { 0x08 } else { 0x7f }]));
    }
    if is(Key::Backtab) || is(Key::Tab) && m.shift {
        return Some(b"\x1b[Z".to_vec());
    }
    if is(Key::Tab) {
        return Some(b"\t".to_vec());
    }
    if is(Key::Escape) {
        return Some(b"\x1b".to_vec());
    }
    // (Other keys that write nothing have signs of their own there.)
    if ('\u{f700}'..='\u{f8ff}').contains(&c) || c.is_control() {
        return None;
    }
    // AltGr comes as Ctrl and Alt together: what it writes is a letter.
    if m.ctrl && !m.alt {
        let low = c.to_ascii_lowercase();
        return match low {
            'a'..='z' => Some(vec![low as u8 - b'a' + 1]),
            '@' | ' ' | '2' => Some(vec![0]),
            '[' | '3' => Some(vec![0x1b]),
            '\\' | '4' => Some(vec![0x1c]),
            ']' | '5' => Some(vec![0x1d]),
            '^' | '6' => Some(vec![0x1e]),
            '_' | '-' | '7' | '/' => Some(vec![0x1f]),
            '8' => Some(vec![0x7f]),
            _ => Some(text.as_bytes().to_vec()),
        };
    }
    Some(alt(text.as_bytes().to_vec()))
}

/// Text from the clipboard. (Line ends as Enter; nothing in it may end the brackets.)
pub fn pasted(s: &str, brackets: bool) -> Vec<u8> {
    let s = s.replace("\r\n", "\r").replace('\n', "\r");
    if brackets { format!("\x1b[200~{}\x1b[201~", s.replace('\x1b', "")).into_bytes() } else { s.into_bytes() }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Did {
    Down,
    Up,
    /// Moved, with a button held or without.
    Drag,
    Move,
    WheelUp,
    WheelDown,
}

/// `button`: 0 left, 1 middle, 2 right. None: the program doesn't want to know.
pub fn mouse(did: Did, button: u8, x: usize, y: usize, m: Mods, wants: Mouse, sgr: bool) -> Option<Vec<u8>> {
    let told = match did {
        Did::Drag => matches!(wants, Mouse::Drags | Mouse::Moves),
        Did::Move => wants == Mouse::Moves,
        _ => wants != Mouse::Nothing,
    };
    if !told {
        return None;
    }
    let code = match did {
        Did::Down => button,
        Did::Up => if sgr { button } else { 3 },
        Did::Drag => 32 + button,
        Did::Move => 35,
        Did::WheelUp => 64,
        Did::WheelDown => 65,
    } + 4 * m.shift as u8 + 8 * m.alt as u8 + 16 * m.ctrl as u8;
    Some(if sgr {
        format!("\x1b[<{code};{};{}{}", x + 1, y + 1, if did == Did::Up { 'm' } else { 'M' }).into_bytes()
    } else {
        vec![0x1b, b'[', b'M', 32 + code, (33 + x).min(255) as u8, (33 + y).min(255) as u8]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::platform::Key;

    #[test]
    fn keys() {
        let none = Mods::default();
        let ctrl = Mods { ctrl: true, ..none };
        let b = |t: &str, m, app| bytes(t, m, app).map(|b| String::from_utf8_lossy(&b).into_owned());
        let k = |k: Key| String::from(char::from(k));
        assert_eq!(b("a", none, false).unwrap(), "a");
        assert_eq!(b("ż", Mods { ctrl: true, alt: true, ..none }, false).unwrap(), "ż", "AltGr");
        assert_eq!(b("x", Mods { alt: true, ..none }, false).unwrap(), "\x1bx");
        assert_eq!(b("c", ctrl, false).unwrap(), "\x03");
        assert_eq!(b("C", ctrl, false).unwrap(), "\x03");
        assert_eq!(b(&k(Key::UpArrow), none, false).unwrap(), "\x1b[A");
        assert_eq!(b(&k(Key::UpArrow), none, true).unwrap(), "\x1bOA");
        assert_eq!(b(&k(Key::LeftArrow), ctrl, true).unwrap(), "\x1b[1;5D");
        assert_eq!(b(&k(Key::Return), none, false).unwrap(), "\r");
        assert_eq!(b(&k(Key::Backspace), none, false).unwrap(), "\x7f");
        assert_eq!(b(&k(Key::Delete), none, false).unwrap(), "\x1b[3~");
        assert_eq!(b(&k(Key::F5), none, false).unwrap(), "\x1b[15~");
        assert_eq!(b(&k(Key::Backtab), Mods { shift: true, ..none }, false).unwrap(), "\x1b[Z");
        assert_eq!((b(&k(Key::Shift), none, false), b(&k(Key::Control), ctrl, false), b("", none, false)), (None, None, None));
    }

    #[test]
    fn mouse_and_paste() {
        let m = |d, w, s| mouse(d, 0, 4, 2, Mods::default(), w, s).map(|b| String::from_utf8_lossy(&b).into_owned());
        assert_eq!(m(Did::Down, Mouse::Clicks, true).unwrap(), "\x1b[<0;5;3M");
        assert_eq!(m(Did::Up, Mouse::Clicks, true).unwrap(), "\x1b[<0;5;3m");
        assert_eq!(m(Did::Down, Mouse::Clicks, false).unwrap(), "\x1b[M %#");
        assert_eq!((m(Did::Drag, Mouse::Clicks, true), m(Did::Down, Mouse::Nothing, true)), (None, None));
        assert_eq!(pasted("a\r\nb\n\x1b[201~", true), b"\x1b[200~a\rb\r[201~\x1b[201~");
        assert_eq!(pasted("a\nb", false), b"a\rb");
    }
}

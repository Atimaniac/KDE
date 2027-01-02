//! What a terminal holds: the screen, what scrolled off it, and the codes that
//! programs write to change it (those of xterm, as Windows' console passes them on).

use super::reflow::{reflow, Mark};
use std::collections::VecDeque;
use unicode_width::UnicodeWidthChar;

/// Lines that are kept after they left the screen.
const HISTORY: usize = 10_000;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Ink {
    #[default]
    Usual,
    /// One of the 16 of the theme, or of xterm's 256.
    Number(u8),
    /// (Three bytes, not one number: a cell is a third smaller, and there are a million of them.)
    Rgb([u8; 3]),
}

pub const BOLD: u8 = 1;
pub const DIM: u8 = 2;
pub const ITALIC: u8 = 4;
pub const UNDER: u8 = 8;
pub const INVERSE: u8 = 16;
pub const HIDDEN: u8 = 32;
pub const STRUCK: u8 = 64;
/// The right half of a wide sign.
pub const TAIL: u8 = 128;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cell {
    pub c: char,
    /// An accent or the like over it ('\0': none).
    pub mark: char,
    pub fg: Ink,
    pub bg: Ink,
    pub look: u8,
}

impl Default for Cell {
    fn default() -> Self {
        Cell { c: ' ', mark: '\0', fg: Ink::Usual, bg: Ink::Usual, look: 0 }
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Line {
    pub cells: Vec<Cell>,
    /// It goes on in the next one: no line end when it is copied.
    pub goes_on: bool,
}

impl Line {
    fn blank(w: usize, bg: Ink) -> Line {
        Line { cells: vec![Cell { bg, ..Cell::default() }; w], goes_on: false }
    }

    /// Its text, without the empty end.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for c in self.cells.iter().filter(|c| c.look & TAIL == 0) {
            s.push(c.c);
            if c.mark != '\0' {
                s.push(c.mark);
            }
        }
        s.truncate(s.trim_end_matches(' ').len());
        s
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    Block,
    Under,
    Bar,
}

/// What the program wants to hear of the mouse.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Mouse {
    #[default]
    Nothing,
    Clicks,
    Drags,
    Moves,
}

#[derive(Clone, Copy, Default, Debug)]
struct Pen {
    x: usize,
    y: usize,
    fg: Ink,
    bg: Ink,
    look: u8,
    /// Something was written in the last column: the next sign begins a new line.
    full: bool,
    /// Which of the two sets of signs is drawn with lines (G0, G1), and the one in use.
    lines: [bool; 2],
    set: usize,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Text,
    Esc,
    /// `ESC (` and the like: one more sign.
    Charset(u8),
    Csi,
    Osc,
    /// A string that is skipped (DCS, APC, PM).
    Skip,
    /// An ESC within a string: `\` ends it.
    OscEsc,
    SkipEsc,
}

pub struct Term {
    pub w: usize,
    pub h: usize,
    screen: Vec<Line>,
    /// The screen of full-screen programs, or the ordinary one meanwhile.
    other: Vec<Line>,
    pub alt: bool,
    pub history: VecDeque<Line>,
    /// How many lines ever left the history: lines keep a number for good.
    pub dropped: usize,
    pen: Pen,
    kept: [Pen; 2],
    top: usize,
    bottom: usize,
    tabs: Vec<bool>,
    state: State,
    params: Vec<u32>,
    /// Which of them came after a `:`.
    subs: Vec<bool>,
    private: u8,
    between: u8,
    text: Vec<u8>,
    utf8: Vec<u8>,
    // ---- what programs switch
    pub shape: Shape,
    pub shown: bool,
    pub app_keys: bool,
    pub bracketed: bool,
    pub focus: bool,
    pub mouse: Mouse,
    pub sgr_mouse: bool,
    wraps: bool,
    insert: bool,
    origin: bool,
    pub title: String,
    pub folder: String,
    pub bell: bool,
    /// What the program asked and is told.
    pub answers: Vec<u8>,
    last: char,
}

impl Term {
    pub fn new(w: usize, h: usize) -> Term {
        let (w, h) = (w.max(2), h.max(1));
        let blank = vec![Line::blank(w, Ink::Usual); h];
        Term {
            w,
            h,
            screen: blank.clone(),
            other: blank,
            alt: false,
            history: VecDeque::new(),
            dropped: 0,
            pen: Pen::default(),
            kept: [Pen::default(); 2],
            top: 0,
            bottom: h - 1,
            tabs: stops(w),
            state: State::Text,
            params: Vec::new(),
            subs: Vec::new(),
            private: 0,
            between: 0,
            text: Vec::new(),
            utf8: Vec::new(),
            shape: Shape::Block,
            shown: true,
            app_keys: false,
            bracketed: false,
            focus: false,
            mouse: Mouse::Nothing,
            sgr_mouse: false,
            wraps: true,
            insert: false,
            origin: false,
            title: String::new(),
            folder: String::new(),
            bell: false,
            answers: Vec::new(),
            last: ' ',
        }
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.pen.x.min(self.w - 1), self.pen.y)
    }

    /// Lines in all: the history and the screen.
    pub fn len(&self) -> usize {
        self.past() + self.h
    }

    /// (A full-screen program has no history.)
    pub fn past(&self) -> usize {
        if self.alt { 0 } else { self.history.len() }
    }

    /// Counted from the oldest.
    pub fn line(&self, i: usize) -> Option<&Line> {
        let past = self.past();
        if i < past { self.history.get(i) } else { self.screen.get(i - past) }
    }

    /// Another size. `places` are (line, column), with the numbers lines keep;
    /// afterwards they are where their signs went.
    pub fn resize(&mut self, w: usize, h: usize, places: &mut [(usize, usize)]) {
        let (w, h) = (w.max(2), h.max(1));
        if (w, h) == (self.w, self.h) {
            return;
        }
        // ---- what full-screen programs draw: they draw it again
        let alt = if self.alt { &mut self.screen } else { &mut self.other };
        if self.alt {
            let over = (self.pen.y + 1).saturating_sub(h);
            alt.drain(..over);
            self.pen.y -= over;
            self.pen.full = false;
        }
        alt.resize(h, Line::blank(w, Ink::Usual));
        for l in alt.iter_mut().filter(|l| l.cells.len() < w) {
            // (Narrower: what no longer fits is kept, for when there is room again.)
            l.cells.resize(w, Cell::default());
        }
        // ---- the ordinary screen and its history. Each by itself: the console behind
        // it has no history, and the first line of its screen is the first of ours.
        let (screen, pen) = if self.alt { (&mut self.other, &mut self.kept[0]) } else { (&mut self.screen, &mut self.pen) };
        let mut rows = std::mem::take(screen);
        let used = rows.iter().rposition(|l| l.goes_on || l.cells.iter().any(|c| *c != Cell::default())).map_or(0, |i| i + 1);
        pen.y = pen.y.min(rows.len() - 1);
        rows.truncate(used.max(pen.y + 1));
        let (was, base) = (self.history.len(), self.dropped);
        let mut cursor = [Mark::new(pen.y, pen.x + pen.full as usize, true)];
        // (A full-screen program's lines have numbers of their own.)
        let marked = if self.alt { &mut [][..] } else { places };
        let index = |p: &(usize, usize)| p.0.saturating_sub(base);
        let mut old: Vec<Mark> = marked.iter().map(|p| Mark::new(if index(p) < was { index(p) } else { usize::MAX }, p.1, false)).collect();
        let mut new: Vec<Mark> = marked.iter().map(|p| Mark::new(index(p).checked_sub(was).unwrap_or(usize::MAX), p.1, false)).collect();
        if w != self.w {
            self.history = reflow(std::mem::take(&mut self.history), w, &mut old).into();
            new.push(cursor[0]);
            rows = reflow(rows, w, &mut new);
            cursor[0] = new.pop().unwrap_or(cursor[0]);
        }
        let past = self.history.len();
        for (p, (o, n)) in marked.iter_mut().zip(old.iter().zip(&new)) {
            *p = if o.line != usize::MAX { (base + o.line, o.x) } else { (base + past + n.line.min(rows.len() + h), n.x) };
        }
        pen.full = cursor[0].x >= w;
        (pen.x, pen.y) = (cursor[0].x.min(w - 1), cursor[0].line);
        // ---- what doesn't fit goes up, as long as the cursor stays in sight
        let over = rows.len().saturating_sub(h).min(pen.y);
        pen.y -= over;
        let rest = rows.split_off(over);
        *screen = rest;
        screen.resize(h, Line::default());
        for l in screen.iter_mut() {
            l.cells.resize(w, Cell::default());
        }
        rows.into_iter().for_each(|l| self.remember(l));
        while self.history.len() > HISTORY {
            self.history.pop_front();
            self.dropped += 1;
        }
        (self.w, self.h, self.top, self.bottom) = (w, h, 0, h - 1);
        self.kept.iter_mut().for_each(|k| (k.x, k.y) = (k.x.min(w - 1), k.y.min(h - 1)));
        self.tabs = stops(w);
    }

    fn remember(&mut self, mut l: Line) {
        // (Its empty end isn't kept: ten thousand lines would be thirty megabytes of nothing.)
        if !l.goes_on {
            let n = l.cells.iter().rposition(|c| *c != Cell::default()).map_or(0, |i| i + 1);
            l.cells.truncate(n);
            l.cells.shrink_to_fit();
        }
        if self.history.len() == HISTORY {
            self.history.pop_front();
            self.dropped += 1;
        }
        self.history.push_back(l);
    }

    /// Nothing but the line with the cursor stays.
    pub fn forget(&mut self) {
        self.dropped += self.history.len();
        self.history.clear();
    }

    // ------------------------------------------------------------ reading

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
    }

    fn byte(&mut self, b: u8) {
        match self.state {
            State::Text if b >= 0x80 || !self.utf8.is_empty() => return self.letter(b),
            State::Osc => {
                match b {
                    7 => self.end_osc(),
                    0x1b => self.state = State::OscEsc,
                    _ if self.text.len() < 4096 => self.text.push(b),
                    _ => {}
                }
                return;
            }
            State::OscEsc => {
                self.end_osc();
                if b != b'\\' {
                    self.state = State::Esc;
                    self.byte(b);
                }
                return;
            }
            State::Skip => {
                if b == 0x1b {
                    self.state = State::SkipEsc;
                }
                return;
            }
            State::SkipEsc => {
                self.state = if b == b'\\' { State::Text } else { State::Skip };
                return;
            }
            _ => {}
        }
        match b {
            0x1b => {
                self.state = State::Esc;
                return;
            }
            0x18 | 0x1a => {
                self.state = State::Text;
                return;
            }
            0..=0x1f => return self.control(b),
            _ => {}
        }
        match self.state {
            State::Text => {
                if b != 0x7f {
                    self.put(b as char);
                }
            }
            State::Esc => self.escape(b),
            State::Charset(which) => {
                if let Some(k) = [b'(', b')'].iter().position(|c| *c == which) {
                    self.pen.lines[k] = b == b'0';
                }
                self.state = State::Text;
            }
            State::Csi => match b {
                b'0'..=b'9' => {
                    if self.params.is_empty() {
                        self.params.push(0);
                        self.subs.push(false);
                    }
                    if let Some(p) = self.params.last_mut() {
                        *p = p.saturating_mul(10).saturating_add((b - b'0') as u32).min(65535);
                    }
                }
                b';' | b':' => {
                    if self.params.is_empty() {
                        self.params.push(0);
                        self.subs.push(false);
                    }
                    if self.params.len() < 32 {
                        self.params.push(0);
                        self.subs.push(b == b':');
                    }
                }
                b'<'..=b'?' => self.private = b,
                b' '..=b'/' => self.between = b,
                0x40..=0x7e => {
                    self.state = State::Text;
                    self.csi(b);
                }
                _ => self.state = State::Text,
            },
            _ => {}
        }
    }

    /// Letters beyond ASCII come in several bytes.
    fn letter(&mut self, b: u8) {
        if b < 0x80 || b >= 0xc0 {
            if !self.utf8.is_empty() {
                // (The one before was never finished.)
                self.utf8.clear();
                self.put(char::REPLACEMENT_CHARACTER);
            }
            if b < 0x80 {
                return self.byte(b);
            }
        }
        self.utf8.push(b);
        let need = match self.utf8[0] {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        if self.utf8.len() >= need {
            let c = std::str::from_utf8(&self.utf8).ok().and_then(|s| s.chars().next());
            self.utf8.clear();
            self.put(c.unwrap_or(char::REPLACEMENT_CHARACTER));
        }
    }

    fn control(&mut self, b: u8) {
        match b {
            7 => self.bell = true,
            8 => {
                self.pen.x = self.pen.x.min(self.w - 1).saturating_sub(1);
                self.pen.full = false;
            }
            9 => self.tab(1),
            10..=12 => self.down(),
            13 => {
                self.pen.x = 0;
                self.pen.full = false;
            }
            14 => self.pen.set = 1,
            15 => self.pen.set = 0,
            _ => {}
        }
    }

    fn escape(&mut self, b: u8) {
        self.state = State::Text;
        match b {
            b'[' => {
                self.params.clear();
                self.subs.clear();
                (self.private, self.between) = (0, 0);
                self.state = State::Csi;
            }
            b']' => {
                self.text.clear();
                self.state = State::Osc;
            }
            b'P' | b'X' | b'^' | b'_' => self.state = State::Skip,
            b'(' | b')' | b'*' | b'+' | b'#' | b'%' => self.state = State::Charset(b),
            b'7' => self.keep(),
            b'8' => self.restore(),
            b'D' => self.down(),
            b'E' => {
                self.pen.x = 0;
                self.down();
            }
            b'M' => {
                self.pen.full = false;
                if self.pen.y == self.top { self.scroll_down(self.top, 1) } else { self.go(self.pen.x, self.pen.y.saturating_sub(1)) }
            }
            b'H' => {
                if let Some(t) = self.tabs.get_mut(self.pen.x) {
                    *t = true;
                }
            }
            b'c' => {
                let (w, h, history, dropped) = (self.w, self.h, std::mem::take(&mut self.history), self.dropped);
                *self = Term { history, dropped, ..Term::new(w, h) };
            }
            _ => {}
        }
    }

    fn end_osc(&mut self) {
        self.state = State::Text;
        let s = String::from_utf8_lossy(&self.text).into_owned();
        let Some((n, rest)) = s.split_once(';') else { return };
        let clean = |s: &str| s.chars().filter(|c| !c.is_control()).take(200).collect::<String>();
        match n {
            "0" | "2" => self.title = clean(rest),
            // The folder the shell is in: `file://pc/C:/x`, or ConEmu's `9;9;C:\x`.
            "7" => {
                let p = rest.strip_prefix("file://").and_then(|r| r.find('/').map(|i| &r[i..])).unwrap_or(rest);
                self.folder = clean(&unescape(p.strip_prefix('/').filter(|p| p.as_bytes().get(1) == Some(&b':')).unwrap_or(p)));
            }
            "9" => {
                if let Some(p) = rest.strip_prefix("9;") {
                    self.folder = clean(p.trim_matches('"'));
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ writing

    fn put(&mut self, c: char) {
        let c = if self.pen.lines[self.pen.set] { drawn(c) } else { c };
        let wide = match c.width() {
            None => return,
            Some(0) => {
                // Over the sign before.
                let x = if self.pen.full { self.pen.x } else { self.pen.x.saturating_sub(1) };
                let cells = &mut self.screen[self.pen.y].cells;
                let x = if cells[x].look & TAIL != 0 { x.saturating_sub(1) } else { x };
                if cells[x].mark == '\0' {
                    cells[x].mark = c;
                }
                return;
            }
            Some(n) => n,
        };
        self.last = c;
        if self.pen.full || self.pen.x + wide > self.w {
            if self.wraps {
                self.screen[self.pen.y].goes_on = true;
                self.pen.x = 0;
                self.down();
            } else {
                self.pen.x = self.w - wide;
            }
            self.pen.full = false;
        }
        let (x, y) = (self.pen.x, self.pen.y);
        let cell = Cell { c, mark: '\0', fg: self.pen.fg, bg: self.pen.bg, look: self.pen.look };
        let cells = &mut self.screen[y].cells;
        if self.insert {
            for _ in 0..wide {
                cells.insert(x, Cell::default());
                cells.pop();
            }
        }
        // (Half of a wide sign that is written over: the other half goes too.)
        if cells[x].look & TAIL != 0 && x > 0 {
            cells[x - 1].c = ' ';
        }
        if let Some(n) = cells.get_mut(x + wide).filter(|n| n.look & TAIL != 0) {
            *n = Cell { bg: n.bg, ..Cell::default() };
        }
        cells[x] = cell;
        if wide == 2 {
            cells[x + 1] = Cell { c: ' ', look: cell.look | TAIL, ..cell };
        }
        if x + wide >= self.w {
            // (Whether it goes on is known with the next sign.)
            self.screen[y].goes_on = false;
            self.pen.x = self.w - 1;
            self.pen.full = true;
        } else {
            self.pen.x = x + wide;
        }
    }

    fn go(&mut self, x: usize, y: usize) {
        (self.pen.x, self.pen.y, self.pen.full) = (x.min(self.w - 1), y.min(self.h - 1), false);
    }

    fn down(&mut self) {
        if self.pen.y == self.bottom {
            self.scroll_up(self.top, 1);
        } else if self.pen.y + 1 < self.h {
            self.pen.y += 1;
        }
        self.pen.full = false;
    }

    /// The lines from `from` to the end of the scrolled part move up.
    fn scroll_up(&mut self, from: usize, n: usize) {
        for _ in 0..n.min(self.bottom + 1 - from) {
            let l = self.screen.remove(from);
            if from == 0 && !self.alt {
                self.remember(l);
            }
            self.screen.insert(self.bottom, Line::blank(self.w, self.pen.bg));
        }
    }

    fn scroll_down(&mut self, from: usize, n: usize) {
        for _ in 0..n.min(self.bottom + 1 - from) {
            self.screen.remove(self.bottom);
            self.screen.insert(from, Line::blank(self.w, self.pen.bg));
        }
    }

    fn tab(&mut self, by: i32) {
        for _ in 0..by.unsigned_abs().min(self.w as u32) {
            let x = self.pen.x;
            let to = if by > 0 { (x + 1..self.w).find(|i| self.tabs[*i]).unwrap_or(self.w - 1) } else { (0..x).rev().find(|i| self.tabs[*i]).unwrap_or(0) };
            self.go(to, self.pen.y);
        }
    }

    fn wipe(&mut self, y: usize, from: usize, to: usize) {
        let bg = self.pen.bg;
        if let Some(l) = self.screen.get_mut(y) {
            for c in l.cells.iter_mut().take(to).skip(from) {
                *c = Cell { bg, ..Cell::default() };
            }
            if to >= self.w {
                l.goes_on = false;
                l.cells.truncate(self.w);
            }
        }
    }

    fn keep(&mut self) {
        self.kept[self.alt as usize] = self.pen;
    }

    fn restore(&mut self) {
        self.pen = self.kept[self.alt as usize];
        self.pen.y = self.pen.y.min(self.h - 1);
        self.pen.x = self.pen.x.min(self.w - 1);
    }

    fn swap(&mut self, alt: bool, wipe: bool) {
        if alt != self.alt {
            std::mem::swap(&mut self.screen, &mut self.other);
            self.alt = alt;
        }
        if wipe && alt {
            self.screen = vec![Line::blank(self.w, Ink::Usual); self.h];
        }
        (self.top, self.bottom) = (0, self.h - 1);
    }

    /// A parameter; what is missing or 0 counts as `or`.
    fn p(&self, i: usize, or: usize) -> usize {
        self.params.get(i).map_or(or, |v| if *v == 0 { or } else { *v as usize })
    }

    fn csi(&mut self, b: u8) {
        let (x, y) = (self.pen.x, self.pen.y);
        let one = self.p(0, 1);
        match (self.private, self.between, b) {
            (0, 0, b'A') => self.go(x, y.saturating_sub(one).max(if y >= self.top { self.top } else { 0 })),
            (0, 0, b'B' | b'e') => self.go(x, (y + one).min(if y <= self.bottom { self.bottom } else { self.h - 1 })),
            (0, 0, b'C' | b'a') => self.go(x + one, y),
            (0, 0, b'D') => self.go(x.saturating_sub(one), y),
            (0, 0, b'E') => self.go(0, y + one),
            (0, 0, b'F') => self.go(0, y.saturating_sub(one)),
            (0, 0, b'G' | b'`') => self.go(one - 1, y),
            (0, 0, b'd') => self.go(x, one - 1 + if self.origin { self.top } else { 0 }),
            (0, 0, b'H' | b'f') => {
                let first = if self.origin { self.top } else { 0 };
                self.go(self.p(1, 1) - 1, one - 1 + first);
            }
            (0, 0, b'I') => self.tab(one as i32),
            (0, 0, b'Z') => self.tab(-(one as i32)),
            (_, 0, b'J') => match self.p(0, 0) {
                0 => {
                    self.wipe(y, x, self.w);
                    (y + 1..self.h).for_each(|y| self.wipe(y, 0, self.w));
                }
                1 => {
                    (0..y).for_each(|y| self.wipe(y, 0, self.w));
                    self.wipe(y, 0, x + 1);
                }
                2 => (0..self.h).for_each(|y| self.wipe(y, 0, self.w)),
                3 => self.forget(),
                _ => {}
            },
            (_, 0, b'K') => match self.p(0, 0) {
                0 => self.wipe(y, x, self.w),
                1 => self.wipe(y, 0, x + 1),
                2 => self.wipe(y, 0, self.w),
                _ => {}
            },
            (0, 0, b'L') if (self.top..=self.bottom).contains(&y) => self.scroll_down(y, one),
            (0, 0, b'M') if (self.top..=self.bottom).contains(&y) => {
                // (What is deleted isn't history.)
                let alt = std::mem::replace(&mut self.alt, true);
                self.scroll_up(y, one);
                self.alt = alt;
            }
            (0, 0, b'S') => self.scroll_up(self.top, one),
            (0, 0, b'T') => self.scroll_down(self.top, one),
            (0, 0, b'P') => {
                let bg = self.pen.bg;
                let cells = &mut self.screen[y].cells;
                cells.truncate(self.w);
                let n = one.min(cells.len() - x);
                cells.drain(x..x + n);
                cells.resize(self.w, Cell { bg, ..Cell::default() });
            }
            (0, 0, b'@') => {
                let bg = self.pen.bg;
                let cells = &mut self.screen[y].cells;
                for _ in 0..one.min(self.w - x) {
                    cells.insert(x, Cell { bg, ..Cell::default() });
                }
                cells.truncate(self.w);
            }
            (0, 0, b'X') => self.wipe(y, x, (x + one).min(self.w)),
            (0, 0, b'b') => {
                let c = self.last;
                (0..one.min(self.w * self.h)).for_each(|_| self.put(c));
            }
            (0, 0, b'g') => match self.p(0, 0) {
                0 => {
                    if let Some(t) = self.tabs.get_mut(x) {
                        *t = false;
                    }
                }
                _ => self.tabs.iter_mut().for_each(|t| *t = false),
            },
            (0, 0, b'r') => {
                let (a, b) = (one - 1, self.p(1, self.h).min(self.h) - 1);
                if a < b {
                    (self.top, self.bottom) = (a, b);
                    self.go(0, if self.origin { a } else { 0 });
                }
            }
            (0, 0, b's') => self.keep(),
            (0, 0, b'u') => self.restore(),
            (0, 0, b'm') => self.sgr(),
            (0, 0, b'n') => match self.p(0, 0) {
                5 => self.answers.extend(b"\x1b[0n"),
                6 => self.answers.extend(format!("\x1b[{};{}R", y + 1, x + 1).bytes()),
                _ => {}
            },
            // Who are you? A VT220 with colours.
            (0, 0, b'c') => self.answers.extend(b"\x1b[?62;22c"),
            (b'>', 0, b'c') => self.answers.extend(b"\x1b[>0;10;1c"),
            (0, b' ', b'q') => {
                self.shape = match self.p(0, 0) {
                    0..=2 => Shape::Block,
                    3 | 4 => Shape::Under,
                    _ => Shape::Bar,
                };
            }
            (0, b'!', b'p') => {
                (self.top, self.bottom, self.wraps, self.insert, self.origin, self.shown, self.app_keys) = (0, self.h - 1, true, false, false, true, false);
                self.pen = Pen { x, y, ..Pen::default() };
            }
            (b'?', b'$', b'p') => {
                let n = self.p(0, 0);
                self.answers.extend(format!("\x1b[?{n};0$y").bytes());
            }
            (0, 0, b'h' | b'l') if self.p(0, 0) == 4 => self.insert = b == b'h',
            (b'?', 0, b'h' | b'l') => {
                for n in self.params.clone() {
                    self.switch(n, b == b'h');
                }
            }
            _ => {}
        }
    }

    fn switch(&mut self, n: u32, on: bool) {
        let mouse = |m| if on { m } else { Mouse::Nothing };
        match n {
            1 => self.app_keys = on,
            6 => {
                self.origin = on;
                self.go(0, if on { self.top } else { 0 });
            }
            7 => self.wraps = on,
            25 => {
                self.shown = on;
            }
            9 | 1000 => self.mouse = mouse(Mouse::Clicks),
            1002 => self.mouse = mouse(Mouse::Drags),
            1003 => self.mouse = mouse(Mouse::Moves),
            1004 => self.focus = on,
            1006 => self.sgr_mouse = on,
            47 | 1047 => self.swap(on, true),
            1048 => if on { self.keep() } else { self.restore() },
            1049 => {
                if on {
                    self.keep();
                    self.swap(true, true);
                } else {
                    self.swap(false, false);
                    self.restore();
                }
            }
            2004 => self.bracketed = on,
            _ => {}
        }
    }

    fn sgr(&mut self) {
        if self.params.is_empty() {
            self.params.push(0);
            self.subs.push(false);
        }
        let (v, subs) = (std::mem::take(&mut self.params), std::mem::take(&mut self.subs));
        let mut i = 0;
        while i < v.len() {
            let pen = &mut self.pen;
            match v[i] {
                0 => (pen.fg, pen.bg, pen.look) = (Ink::Usual, Ink::Usual, 0),
                1 => pen.look |= BOLD,
                2 => pen.look |= DIM,
                3 => pen.look |= ITALIC,
                4 => {
                    // (`4:0` is none, `4:3` a wavy one: drawn straight.)
                    let sub = subs.get(i + 1).copied().unwrap_or(false);
                    if sub && v[i + 1] == 0 { pen.look &= !UNDER } else { pen.look |= UNDER }
                }
                7 => pen.look |= INVERSE,
                8 => pen.look |= HIDDEN,
                9 => pen.look |= STRUCK,
                21 => pen.look |= UNDER,
                22 => pen.look &= !(BOLD | DIM),
                23 => pen.look &= !ITALIC,
                24 => pen.look &= !UNDER,
                27 => pen.look &= !INVERSE,
                28 => pen.look &= !HIDDEN,
                29 => pen.look &= !STRUCK,
                n @ 30..=37 => pen.fg = Ink::Number(n as u8 - 30),
                n @ 90..=97 => pen.fg = Ink::Number(n as u8 - 82),
                n @ 40..=47 => pen.bg = Ink::Number(n as u8 - 40),
                n @ 100..=107 => pen.bg = Ink::Number(n as u8 - 92),
                39 => pen.fg = Ink::Usual,
                49 => pen.bg = Ink::Usual,
                n @ (38 | 48 | 58) => {
                    let (ink, used) = colour(&v[i + 1..], &subs[i + 1..]);
                    match (n, ink) {
                        (38, Some(c)) => pen.fg = c,
                        (48, Some(c)) => pen.bg = c,
                        _ => {}
                    }
                    i += used;
                }
                _ => {}
            }
            i += 1;
            // What belongs to the one before and wasn't understood.
            while subs.get(i).copied().unwrap_or(false) {
                i += 1;
            }
        }
    }
}

/// What comes after 38 or 48: `5;n`, `2;r;g;b` or `2::r:g:b`. Also how many numbers that were.
fn colour(v: &[u32], subs: &[bool]) -> (Option<Ink>, usize) {
    let byte = |n: u32| n.min(255);
    match v.first() {
        Some(5) => (v.get(1).map(|n| Ink::Number(byte(*n) as u8)), 2),
        Some(2) => {
            // (With colons there may be the number of a colour space first.)
            let from = if subs.get(1) == Some(&true) && subs.iter().skip(1).take_while(|s| **s).count() >= 4 { 2 } else { 1 };
            let c = v.get(from..from + 3).map(|c| Ink::Rgb([c[0], c[1], c[2]].map(|n| byte(n) as u8)));
            (c, from + 3)
        }
        _ => (None, 0),
    }
}

fn stops(w: usize) -> Vec<bool> {
    (0..w).map(|i| i % 8 == 0).collect()
}

/// `%20` and the like.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let code = (b[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(code.unwrap_or(b[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The line drawing signs of a VT100.
fn drawn(c: char) -> char {
    match c {
        'j' => '┘', 'k' => '┐', 'l' => '┌', 'm' => '└', 'n' => '┼', 'q' => '─', 't' => '├', 'u' => '┤', 'v' => '┴', 'w' => '┬', 'x' => '│',
        'a' => '▒', '`' => '◆', 'f' => '°', 'g' => '±', 'o' => '⎺', 's' => '⎽', 'y' => '≤', 'z' => '≥', '{' => 'π', '|' => '≠', '}' => '£', '~' => '·',
        c => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(w: usize, h: usize, s: &str) -> Term {
        let mut t = Term::new(w, h);
        t.feed(s.as_bytes());
        t
    }

    fn rows(t: &Term) -> Vec<String> {
        t.screen.iter().map(Line::text).collect()
    }

    #[test]
    fn writes_and_wraps() {
        let t = term(5, 3, "abcdefg\r\nżółw");
        assert_eq!(rows(&t), ["abcde", "fg", "żółw"]);
        assert!(t.screen[0].goes_on && !t.screen[1].goes_on);
        assert_eq!(t.cursor(), (4, 2));
        // Exactly full: no empty line comes of it.
        let t = term(5, 3, "abcde\r\nx");
        assert_eq!(rows(&t), ["abcde", "x", ""]);
    }

    #[test]
    fn history() {
        let mut t = term(10, 2, "1\r\n2\r\n3\r\n4");
        assert_eq!((rows(&t), t.history.len()), (vec!["3".to_string(), "4".to_string()], 2));
        assert_eq!((0..4).map(|i| t.line(i).unwrap().text()).collect::<String>(), "1234");
        // A full-screen program: its own screen, no history; then all is as before.
        t.feed(b"\x1b[?1049h\x1b[Hx\r\ny\r\nz");
        assert_eq!((t.past(), rows(&t)), (0, vec!["y".to_string(), "z".to_string()]));
        t.feed(b"\x1b[?1049l");
        assert_eq!((rows(&t), t.cursor(), t.past()), (vec!["3".to_string(), "4".to_string()], (1, 1), 2));
        t.feed(b"\x1b[3J");
        assert_eq!((t.past(), t.dropped), (0, 2));
        let t = term(200, 1, "abc\r\n\x1b[41m \x1b[m\r\n");
        assert_eq!((t.history[0].cells.len(), t.history[1].cells.len()), (3, 1), "only what is in it");
    }

    #[test]
    fn moves_and_wipes() {
        let mut t = term(6, 3, "aaaaaa\r\nbbbbbb\r\ncccccc");
        t.feed(b"\x1b[2;3H\x1b[K\x1b[1;2H\x1b[2P\x1b[3;1H\x1b[2@x");
        assert_eq!(rows(&t), ["aaaa", "bb", "x cccc"]);
        t.feed(b"\x1b[2;1H\x1b[M");
        assert_eq!(rows(&t), ["aaaa", "x cccc", ""]);
        t.feed(b"\x1b[1;1H\x1b[L\x1b[J\x1b[2;3H\x1b[1J");
        assert_eq!(rows(&t), ["", "", ""]);
        assert_eq!(t.past(), 0, "deleted lines aren't history");
        // Out of range everywhere.
        t.feed(b"\x1b[999;999H\x1b[999A\x1b[999C\x1b[999X\x1b[999P\x1b[999@\x1b[999L\x1b[999M\x1b[999S\x1b[999T\x1b[0;0r\x1b[9;2r");
        assert_eq!((t.screen.len(), t.screen.iter().all(|l| l.cells.len() == 6)), (3, true));
    }

    #[test]
    fn scrolled_part() {
        let mut t = term(4, 4, "1\r\n2\r\n3\r\n4\x1b[2;3r\x1b[3;1H\n");
        assert_eq!(rows(&t), ["1", "3", "", "4"]);
        t.feed(b"\x1b[2;1H\x1bM");
        assert_eq!(rows(&t), ["1", "", "3", "4"]);
        assert_eq!(t.past(), 0);
    }

    #[test]
    fn colours() {
        let t = term(20, 1, "\x1b[1;31ma\x1b[38;5;200mb\x1b[38;2;1;2;3mc\x1b[48:2::4:5:6md\x1b[0;4:3me\x1b[24;7mf\x1b[mg\x1b[97;102mh");
        let c = &t.screen[0].cells;
        assert_eq!((c[0].fg, c[0].look), (Ink::Number(1), BOLD));
        assert_eq!((c[1].fg, c[2].fg), (Ink::Number(200), Ink::Rgb([1, 2, 3])));
        assert_eq!((c[3].bg, c[3].look), (Ink::Rgb([4, 5, 6]), BOLD));
        assert_eq!((c[4].look, c[5].look, c[4].bg), (UNDER, INVERSE, Ink::Usual));
        assert_eq!(c[6], Cell { c: 'g', ..Cell::default() });
        assert_eq!((c[7].fg, c[7].bg), (Ink::Number(15), Ink::Number(10)));
    }

    #[test]
    fn wide_signs() {
        let mut t = term(5, 2, "a漢b");
        assert_eq!((t.screen[0].text(), t.cursor().0), ("a漢b".to_string(), 4));
        assert!(t.screen[0].cells[2].look & TAIL != 0);
        t.feed("\x1b[1;3Hx".as_bytes());
        assert_eq!(t.screen[0].text(), "a xb", "half of it gone: all of it");
        let t = term(3, 2, "ab漢");
        assert_eq!(rows(&t), ["ab", "漢"], "no half at the edge");
        let t = term(5, 1, "e\u{301}x");
        assert_eq!((t.screen[0].text(), t.cursor().0), ("e\u{301}x".to_string(), 2));
    }

    #[test]
    fn answers_and_titles() {
        let mut t = term(9, 3, "ab\x1b[6n\x1b[c\x1b]0;Moje okno\x07\x1b]9;9;\"C:\\Dane\"\x1b\\\x1b]7;file://pc/C:/Moje%20pliki\x07");
        assert_eq!(String::from_utf8_lossy(&t.answers), "\x1b[1;3R\x1b[?62;22c");
        assert_eq!((t.title.as_str(), t.folder.as_str()), ("Moje okno", "C:/Moje pliki"));
        t.feed(b"\x1bPskipped\x1b\\x\x1b[?2004h\x1b[?1002;1006h\x1b[5 q");
        assert_eq!((t.screen[0].text().as_str(), t.bracketed, t.mouse, t.sgr_mouse, t.shape), ("abx", true, Mouse::Drags, true, Shape::Bar));
    }

    #[test]
    fn other_sizes() {
        let mut t = term(6, 4, "1\r\n2\r\n3\r\nabcdef");
        // Narrower: the line is broken anew, and the cursor stays behind its last sign.
        let mut p = [(3, 5), (1, 0)];
        t.resize(4, 2, &mut p);
        assert_eq!((rows(&t), t.past(), t.cursor()), (vec!["abcd".to_string(), "ef".to_string()], 3, (2, 1)));
        assert_eq!(p, [(4, 1), (1, 0)]);
        t.feed(b"g");
        t.resize(9, 3, &mut p);
        assert_eq!((rows(&t), t.past(), t.cursor()), (vec!["abcdefg".to_string(), String::new(), String::new()], 3, (7, 0)));
        assert_eq!(p[0], (3, 5));
        t.resize(0, 0, &mut []);
        t.feed("漢x\n\n".as_bytes());
        // Exactly full, then wider: it goes on where it was.
        let mut u = term(3, 2, "abc");
        u.resize(6, 2, &mut []);
        u.feed(b"d");
        assert_eq!(rows(&u), ["abcd", ""]);
        // A line that is half in the history comes together again when all of it is there.
        let mut v = term(4, 2, "abcdefghij\r\nx");
        v.resize(8, 2, &mut []);
        v.feed(b"\r\ny\r\nz");
        v.resize(12, 2, &mut []);
        assert_eq!(v.history.iter().map(Line::text).collect::<Vec<_>>(), ["abcdefghij", "x"]);
    }

    /// Behind a full-screen program the ordinary screen gets the new size too.
    #[test]
    fn other_sizes_behind() {
        let mut t = term(6, 3, "abcdefgh\r\n$ \x1b[?1049h\x1b[Hfull");
        t.resize(4, 3, &mut [(0, 0)]);
        assert_eq!((rows(&t)[0].as_str(), t.cursor()), ("full", (3, 0)));
        t.feed(b"\x1b[?1049lls");
        assert_eq!(rows(&t), ["abcd", "efgh", "$ ls"]);
    }

    #[test]
    #[ignore = "a measurement"]
    fn speed_of_sizes() {
        let mut t = Term::new(120, 30);
        for i in 0..12_000 {
            t.feed(format!("{}\r\n", "słowo ".repeat(i % 40)).as_bytes());
        }
        for w in [119, 80, 121, 60] {
            let now = std::time::Instant::now();
            t.resize(w, 30, &mut []);
            println!("to {w}: {:.1} ms, {} lines", now.elapsed().as_secs_f64() * 1000.0, t.history.len());
        }
    }

    /// Nothing that a program writes may stop the terminal.
    #[test]
    fn any_bytes() {
        let mut seed = 0x1234_5678u32;
        let mut t = Term::new(7, 4);
        let usual = b"\x1b[;:?0123456789ABCDHJKLMPSTXZ@hlmrsu()#78]\\\x07\n\r\t\x08\xc5\xbc\xe6\xbc\xa2\xffq !$";
        for i in 0..400_000 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            t.feed(&[if seed & 7 == 0 { seed as u8 >> 3 } else { usual[(seed >> 8) as usize % usual.len()] }]);
            if i % 5000 == 0 {
                let mut p = [(t.dropped + (seed >> 20) as usize % 9, 3), (usize::MAX, 0)];
                t.resize((seed >> 4) as usize % 20, (seed >> 12) as usize % 9, &mut p);
                assert!(t.history.iter().all(|l| l.cells.len() <= t.w) && t.pen.y < t.h && t.pen.x < t.w);
            }
            if t.answers.len() > 1000 {
                t.answers.clear();
            }
        }
        assert!(t.screen.len() == t.h && t.screen.iter().all(|l| l.cells.len() >= t.w));
    }
}

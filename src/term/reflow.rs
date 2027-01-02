//! Another width: lines that were broken at the old edge are put together and
//! broken at the new one.

use super::vt::{Cell, Ink, Line, INVERSE, STRUCK, TAIL, UNDER};

/// A place that has to stay on its sign: (line, column), both counted from 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub line: usize,
    pub x: usize,
    /// There is a place for it even after the end of the text (the cursor).
    pub firm: bool,
    done: bool,
}

impl Mark {
    pub fn new(line: usize, x: usize, firm: bool) -> Mark {
        Mark { line, x, firm, done: false }
    }
}

fn seen(c: &Cell) -> bool {
    c.c != ' ' || c.mark != '\0' || c.look & (TAIL | UNDER | INVERSE | STRUCK) != 0
}

/// These lines, `w` wide. The marks are numbered like the lines; those outside stay.
/// (A last line that goes on in something that isn't here still does.)
pub fn reflow(lines: impl IntoIterator<Item = Line>, w: usize, marks: &mut [Mark]) -> Vec<Line> {
    marks.iter_mut().for_each(|m| m.done = false);
    let mut lines = lines.into_iter().enumerate().peekable();
    let mut out: Vec<Line> = Vec::with_capacity(lines.size_hint().0);
    while let Some((first, line)) = lines.next() {
        let Line { mut cells, mut goes_on } = line;
        // ---- most of them: they fit, and they are one
        if !goes_on && cells.len() <= w {
            for m in marks.iter_mut().filter(|m| !m.done && m.line == first) {
                (m.line, m.x, m.done) = (out.len(), m.x.min(w), true);
            }
            out.push(Line { cells, goes_on });
            continue;
        }
        // ---- what belongs together
        let mut places: Vec<(usize, usize)> = Vec::new(); // (mark, sign of the whole)
        let mut note = |n: usize, before: usize| places.extend(marks.iter().enumerate().filter(|(_, m)| !m.done && m.line == n).map(|(i, m)| (i, before + m.x)));
        note(first, 0);
        while goes_on {
            let Some((n, next)) = lines.next() else { break };
            // (A wide sign didn't fit: the gap it left isn't part of the text.)
            if next.cells.get(1).is_some_and(|c| c.look & TAIL != 0) && cells.last() == Some(&Cell::default()) {
                cells.pop();
            }
            note(n, cells.len());
            cells.extend(next.cells);
            goes_on = next.goes_on;
        }
        // ---- its empty end is not text; a colour that fills it goes on filling
        let mut fill = Cell::default();
        if !goes_on {
            let n = cells.iter().rposition(seen).map_or(0, |i| i + 1);
            if n < cells.len() {
                fill.bg = cells[cells.len() - 1].bg;
                cells.truncate(n);
            }
            if let Some(n) = places.iter().filter(|p| marks[p.0].firm).map(|p| p.1).max().filter(|n| *n > cells.len()) {
                cells.resize(n, fill);
            }
        }
        // ---- broken anew
        let (mut from, len) = (0, cells.len());
        loop {
            let mut to = (from + w).min(len);
            if to < len && to > from + 1 && cells[to].look & TAIL != 0 {
                to -= 1;
            }
            let last = to == len;
            for (i, at) in places.iter().filter(|p| p.1 >= from && (p.1 < to || last)) {
                let m = &mut marks[*i];
                if !m.done {
                    (m.line, m.x, m.done) = (out.len(), (at - from).min(w), true);
                }
            }
            let mut row = cells[from..to].to_vec();
            if !last {
                row.resize(w, Cell::default());
            } else if !goes_on && fill.bg != Ink::Usual {
                row.resize(w, fill);
            }
            out.push(Line { cells: row, goes_on: !last || goes_on });
            if last {
                break;
            }
            from = to;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(s: &str, goes_on: bool) -> Line {
        Line { cells: s.chars().map(|c| if c == '_' { Cell { look: TAIL, ..Cell::default() } } else { Cell { c, ..Cell::default() } }).collect(), goes_on }
    }

    fn texts(l: &[Line]) -> Vec<(String, bool)> {
        l.iter().map(|l| (l.text(), l.goes_on)).collect()
    }

    #[test]
    fn there_and_back() {
        let old = vec![line("abcdef", true), line("gh", false), line("", false), line("xy", false)];
        let mut m = [Mark::new(0, 4, false), Mark::new(1, 1, false), Mark::new(3, 6, true), Mark::new(9, 1, false)];
        let new = reflow(old.clone(), 3, &mut m);
        assert_eq!(texts(&new), [("abc".into(), true), ("def".into(), true), ("gh".into(), false), (String::new(), false), ("xy".into(), false)]);
        assert_eq!(m.map(|m| (m.line, m.x)), [(1, 1), (2, 1), (4, 3), (9, 1)]);
        assert_eq!(reflow(new, 6, &mut m[..2]), old);
        assert_eq!((m[0].line, m[0].x, m[1].line, m[1].x), (0, 4, 1, 1));
    }

    #[test]
    fn wide_signs_stay_whole() {
        let new = reflow([line("a漢_字_b", false)], 4, &mut []);
        assert_eq!(texts(&new), [("a漢".into(), true), ("字b".into(), false)]);
        assert_eq!(texts(&reflow(new, 9, &mut [])), [("a漢字b".into(), false)]);
    }

    #[test]
    fn ends() {
        // What goes on elsewhere still does, with the spaces at its end.
        assert_eq!(texts(&reflow([line("abcd  ", true)], 4, &mut [])), [("abcd".into(), true), (String::new(), true)]);
        // A coloured line stays one line and stays coloured.
        let red = Cell { bg: Ink::Number(1), ..Cell::default() };
        let l = Line { cells: vec![red; 8], goes_on: false };
        let new = reflow([l], 3, &mut []);
        assert_eq!((new.len(), new[0].cells.as_slice()), (1, &[red; 3][..]));
    }
}

//! Choosing text in a terminal, looking for it, and the links in it. Lines are
//! counted from the first one there ever was, so that they keep their number.

use super::vt::{Line, Term, TAIL};

pub type At = (usize, usize);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum By {
    Sign,
    Word,
    Line,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Chosen {
    pub from: At,
    pub to: At,
    pub by: By,
}

fn line(t: &Term, n: usize) -> Option<&Line> {
    t.line(n.checked_sub(t.dropped)?)
}

fn of_word(c: char) -> bool {
    !c.is_whitespace() && !",│`|:\"'()[]{}<>".contains(c)
}

impl Chosen {
    /// From the first to after the last.
    pub fn range(&self, t: &Term) -> (At, At) {
        let (mut a, mut b) = if self.from <= self.to { (self.from, self.to) } else { (self.to, self.from) };
        match self.by {
            By::Sign => {}
            By::Word => {
                let grow = |at: At| -> (usize, usize) {
                    let Some(l) = line(t, at.0) else { return (at.1, at.1) };
                    let Some(c) = l.cells.get(at.1) else { return (at.1, at.1) };
                    let like = |x: usize| l.cells.get(x).is_some_and(|o| o.look & TAIL != 0 || of_word(o.c) == of_word(c.c) && (of_word(c.c) || o.c == c.c));
                    let from = (0..at.1).rev().take_while(|x| like(*x)).last().unwrap_or(at.1);
                    (from, (at.1..l.cells.len()).take_while(|x| like(*x)).last().unwrap_or(at.1) + 1)
                };
                (a.1, b.1) = (grow(a).0, grow(b).1);
            }
            By::Line => {
                // (All of a line that goes on in the next.)
                while a.0 > t.dropped && line(t, a.0 - 1).is_some_and(|l| l.goes_on) {
                    a.0 -= 1;
                }
                while line(t, b.0).is_some_and(|l| l.goes_on) {
                    b.0 += 1;
                }
                (a.1, b) = (0, (b.0 + 1, 0));
            }
        }
        (a, b)
    }

    pub fn text(&self, t: &Term) -> String {
        let (a, b) = self.range(t);
        let mut out = String::new();
        for n in a.0.max(t.dropped)..=b.0 {
            let Some(l) = line(t, n) else { break };
            let from = if n == a.0 { a.1.min(l.cells.len()) } else { 0 };
            let to = if n == b.0 { b.1.min(l.cells.len()) } else { l.cells.len() };
            let part = Line { cells: l.cells[from..to.max(from)].to_vec(), goes_on: false };
            if l.goes_on && n < b.0 {
                // Its empty end belongs to it.
                part.cells.iter().filter(|c| c.look & TAIL == 0).for_each(|c| {
                    out.push(c.c);
                    out.extend((c.mark != '\0').then_some(c.mark));
                });
            } else {
                out += &part.text();
                if n < b.0 {
                    out += "\r\n";
                }
            }
        }
        if self.by == By::Line {
            out.truncate(out.trim_end_matches(['\r', '\n']).len());
        }
        out
    }
}

/// A line with what it goes on in: its signs, and where each of them is.
fn whole(t: &Term, mut n: usize) -> (Vec<char>, Vec<At>, usize) {
    let (mut signs, mut places) = (Vec::new(), Vec::new());
    while let Some(l) = line(t, n) {
        for (x, c) in l.cells.iter().enumerate().filter(|(_, c)| c.look & TAIL == 0) {
            signs.push(c.c);
            places.push((n, x));
        }
        n += 1;
        if !l.goes_on {
            break;
        }
    }
    (signs, places, n)
}

/// Everywhere it is written: the first sign and the last, oldest first.
pub fn find(t: &Term, what: &str) -> Vec<(At, At)> {
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let what: Vec<char> = what.chars().map(low).collect();
    let mut out = Vec::new();
    if what.is_empty() {
        return out;
    }
    let mut n = t.dropped;
    let end = t.dropped + t.len();
    while n < end {
        let (signs, places, next) = whole(t, n);
        let mut i = 0;
        while i + what.len() <= signs.len() {
            if signs[i..i + what.len()].iter().zip(&what).all(|(a, b)| low(*a) == *b) {
                out.push((places[i], places[i + what.len() - 1]));
                i += what.len();
            } else {
                i += 1;
            }
        }
        n = next.max(n + 1);
    }
    out
}

/// The address at a place: what it is, its first sign and its last.
pub fn link(t: &Term, at: At) -> Option<(String, At, At)> {
    let mut n = at.0;
    line(t, n)?;
    while n > t.dropped && line(t, n - 1).is_some_and(|l| l.goes_on) {
        n -= 1;
    }
    let (signs, places, _) = whole(t, n);
    let here = places.iter().rposition(|p| *p <= at)?;
    let starts = |i: usize, s: &str| s.chars().enumerate().all(|(k, c)| signs.get(i + k).is_some_and(|o| o.eq_ignore_ascii_case(&c)));
    let from = (0..=here).rev().find(|i| starts(*i, "https://") || starts(*i, "http://") || starts(*i, "mailto:"))?;
    let mut to = from + signs[from..].iter().take_while(|c| !c.is_whitespace() && !c.is_control() && !"<>\"'`|│".contains(**c)).count();
    // What ends the sentence isn't part of it; a bracket is when it was opened in it.
    while to > from {
        let c = signs[to - 1];
        let open = |a: char, b: char| signs[from..to].iter().filter(|o| **o == a).count() < signs[from..to].iter().filter(|o| **o == b).count();
        if ".,;:!?".contains(c) || c == ')' && open('(', ')') || c == ']' && open('[', ']') {
            to -= 1;
        } else {
            break;
        }
    }
    (here < to).then(|| (signs[from..to].iter().collect(), places[from], places[to - 1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(w: usize, s: &str) -> Term {
        let mut t = Term::new(w, 4);
        t.feed(s.as_bytes());
        t
    }

    #[test]
    fn chosen_text() {
        let t = term(10, "ls -l foo.txt\r\n漢字 b   \r\nend");
        let c = |from, to, by| Chosen { from, to, by }.text(&t);
        assert_eq!(c((0, 3), (1, 1), By::Sign), "-l foo.t", "a line that goes on has no end");
        assert_eq!(c((1, 1), (0, 3), By::Sign), "-l foo.t");
        assert_eq!(c((1, 0), (2, 2), By::Sign), "txt\r\n漢".replace("txt", "txt"));
        assert_eq!(c((0, 7), (0, 7), By::Word), "foo.");
        assert_eq!(c((2, 0), (2, 0), By::Word), "漢字");
        assert_eq!(c((1, 0), (1, 0), By::Line), "ls -l foo.txt");
        assert_eq!(c((9, 0), (12, 4), By::Sign), "");
    }

    #[test]
    fn finding() {
        let t = term(6, "abcabc\r\nxxabCabc\r\nŻÓŁW żółw");
        assert_eq!(find(&t, "ABC"), [((0, 0), (0, 2)), ((0, 3), (0, 5)), ((1, 2), (1, 4)), ((1, 5), (2, 1))]);
        assert_eq!(find(&t, "żółw").len(), 2);
        assert!(find(&t, "").is_empty() && find(&t, "nothing").is_empty());
    }

    #[test]
    fn links() {
        let t = term(12, "(see https://a.b/c_(d)). x\r\nhttp://q");
        let l = link(&t, (1, 3)).unwrap();
        assert_eq!((l.0.as_str(), l.1, l.2), ("https://a.b/c_(d)", (0, 5), (1, 9)));
        assert!(link(&t, (0, 1)).is_none() && link(&t, (1, 11)).is_none() && link(&t, (30, 0)).is_none());
        assert_eq!(link(&t, (t.dropped + 3, 2)).or(link(&t, (3, 2))).map(|l| l.0), Some("http://q".into()));
    }
}

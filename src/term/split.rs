//! How a tab is divided among its terminals.

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    One(u32),
    /// Side by side or one over the other, and the part that the first has.
    Two { beside: bool, part: f32, a: Box<Node>, b: Box<Node> },
}

pub type Rect = [i32; 4];

/// A line between two: where it is, and the way to its node (false: the first of the two).
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub way: Vec<bool>,
    pub beside: bool,
    pub at: Rect,
    /// What the two share.
    pub of: Rect,
}

impl Node {
    pub fn all(&self) -> Vec<u32> {
        match self {
            Node::One(n) => vec![*n],
            Node::Two { a, b, .. } => [a.all(), b.all()].concat(),
        }
    }

    pub fn place(&self, r: Rect, gap: i32) -> (Vec<(u32, Rect)>, Vec<Bar>) {
        let (mut panes, mut bars) = (Vec::new(), Vec::new());
        self.put(r, gap, &mut Vec::new(), &mut panes, &mut bars);
        (panes, bars)
    }

    fn put(&self, r: Rect, gap: i32, way: &mut Vec<bool>, panes: &mut Vec<(u32, Rect)>, bars: &mut Vec<Bar>) {
        match self {
            Node::One(n) => panes.push((*n, r)),
            Node::Two { beside, part, a, b } => {
                let k = if *beside { 2 } else { 3 };
                let room = (r[k] - gap).max(0);
                let first = (room as f32 * part).round() as i32;
                let (mut ra, mut rb, mut bar) = (r, r, r);
                ra[k] = first;
                bar[k - 2] += first;
                bar[k] = gap;
                rb[k - 2] += first + gap;
                rb[k] = room - first;
                bars.push(Bar { way: way.clone(), beside: *beside, at: bar, of: r });
                for (second, n, r) in [(false, a, ra), (true, b, rb)] {
                    way.push(second);
                    n.put(r, gap, way, panes, bars);
                    way.pop();
                }
            }
        }
    }

    /// Put `new` beside or under `old`.
    pub fn split(&mut self, old: u32, new: u32, beside: bool) -> bool {
        match self {
            Node::One(n) if *n == old => {
                *self = Node::Two { beside, part: 0.5, a: Box::new(Node::One(old)), b: Box::new(Node::One(new)) };
                true
            }
            Node::One(_) => false,
            Node::Two { a, b, .. } => a.split(old, new, beside) || b.split(old, new, beside),
        }
    }

    /// Without this one; None when nothing is left. Its neighbour gets the room.
    pub fn without(self, gone: u32) -> Option<Node> {
        match self {
            Node::One(n) => (n != gone).then_some(Node::One(n)),
            Node::Two { beside, part, a, b } => match (a.without(gone), b.without(gone)) {
                (Some(a), Some(b)) => Some(Node::Two { beside, part, a: Box::new(a), b: Box::new(b) }),
                (one, other) => one.or(other),
            },
        }
    }

    pub fn set_part(&mut self, way: &[bool], to: f32) {
        if let Node::Two { part, a, b, .. } = self {
            match way.split_first() {
                None => *part = to.clamp(0.08, 0.92),
                Some((second, rest)) => if *second { b.set_part(rest, to) } else { a.set_part(rest, to) },
            }
        }
    }
}

/// The one next to `from` that way (-1, 0, 1).
pub fn next_to(panes: &[(u32, Rect)], from: u32, dx: i32, dy: i32) -> Option<u32> {
    let r = panes.iter().find(|p| p.0 == from)?.1;
    let mid = |r: Rect| (r[0] + r[2] / 2, r[1] + r[3] / 2);
    let (x, y) = mid(r);
    panes
        .iter()
        .filter(|p| p.0 != from)
        .filter(|(_, o)| {
            let over = |a: i32, al: i32, b: i32, bl: i32| a < b + bl && b < a + al;
            if dx != 0 { (mid(*o).0 - x) * dx > 0 && over(r[1], r[3], o[1], o[3]) } else { (mid(*o).1 - y) * dy > 0 && over(r[0], r[2], o[0], o[2]) }
        })
        .min_by_key(|(_, o)| {
            let (a, b) = mid(*o);
            (a - x).abs() + (b - y).abs()
        })
        .map(|p| p.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divided_and_joined() {
        let mut n = Node::One(1);
        assert!(n.split(1, 2, true) && n.split(2, 3, false) && !n.split(9, 4, true));
        assert_eq!(n.all(), [1, 2, 3]);
        let (p, b) = n.place([0, 0, 101, 51], 1);
        assert_eq!(p, [(1, [0, 0, 50, 51]), (2, [51, 0, 50, 25]), (3, [51, 26, 50, 25])]);
        assert_eq!((b.len(), b[0].at, b[1].at, b[1].way.clone()), (2, [50, 0, 1, 51], [51, 25, 50, 1], vec![true]));
        assert_eq!((next_to(&p, 1, 1, 0), next_to(&p, 3, 0, -1), next_to(&p, 3, -1, 0), next_to(&p, 1, -1, 0), next_to(&p, 1, 0, 1)), (Some(2), Some(2), Some(1), None, None));
        n.set_part(&[true], 2.0);
        assert!(matches!(&n, Node::Two { b, .. } if matches!(**b, Node::Two { part, .. } if part == 0.92)));
        let n = n.without(2).unwrap();
        assert_eq!(n.all(), [1, 3]);
        assert_eq!(n.without(1).unwrap(), Node::One(3));
        assert_eq!(Node::One(3).without(3), None);
    }
}

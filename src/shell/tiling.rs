//! Automatic tiling, as in COSMIC: the windows of a desktop share the screen,
//! each new one takes half of the window in front.
//!
//! COSMIC draws the windows itself; here they are ordinary Windows windows
//! that are told where to go. The rules are the same: a window is split along
//! its longer side, the gap is 8 pixels (4 on each side between neighbours),
//! and everything moves for 200 ms, easing in and out.
//!
//! The first half of this file is arithmetic on trees and rectangles (tested
//! below); the second half moves windows.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Left, top, right, bottom.
pub type Rect = [i32; 4];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Node {
    Window(isize),
    /// Two halves: `beside` each other or above each other, and the part of
    /// the first one (0..1).
    Split { beside: bool, part: f32, two: Box<[Node; 2]> },
}

fn width(r: Rect) -> i32 {
    r[2] - r[0]
}

fn height(r: Rect) -> i32 {
    r[3] - r[1]
}

fn split(r: Rect, beside: bool, part: f32) -> [Rect; 2] {
    if beside {
        let m = r[0] + (width(r) as f32 * part).round() as i32;
        [[r[0], r[1], m, r[3]], [m, r[1], r[2], r[3]]]
    } else {
        let m = r[1] + (height(r) as f32 * part).round() as i32;
        [[r[0], r[1], r[2], m], [r[0], m, r[2], r[3]]]
    }
}

impl Node {
    pub fn windows(&self) -> Vec<isize> {
        match self {
            Node::Window(h) => vec![*h],
            Node::Split { two, .. } => two.iter().flat_map(|n| n.windows()).collect(),
        }
    }

    /// Where each window goes, without gaps.
    fn cells(&self, r: Rect, out: &mut Vec<(isize, Rect)>) {
        match self {
            Node::Window(h) => out.push((*h, r)),
            Node::Split { beside, part, two } => {
                let [a, b] = split(r, *beside, *part);
                two[0].cells(a, out);
                two[1].cells(b, out);
            }
        }
    }

    /// Where each window goes: the whole gap at the edges of the screen, half
    /// of it on each side between two windows.
    pub fn layout(&self, r: Rect, gap: i32) -> Vec<(isize, Rect)> {
        let mut out = Vec::new();
        self.cells(r, &mut out);
        for (_, c) in out.iter_mut() {
            let g = |edge: bool| if edge { gap } else { gap / 2 };
            *c = [c[0] + g(c[0] == r[0]), c[1] + g(c[1] == r[1]), c[2] - g(c[2] == r[2]), c[3] - g(c[3] == r[3])];
        }
        out
    }

    fn find(&mut self, h: isize) -> Option<&mut Node> {
        match self {
            Node::Window(w) if *w == h => Some(self),
            Node::Window(_) => None,
            Node::Split { two, .. } => {
                let [a, b] = two.as_mut();
                a.find(h).or_else(|| b.find(h))
            }
        }
    }

    /// Put `new` next to `at`, on that side of it. False when `at` isn't here.
    pub fn insert(&mut self, at: isize, new: isize, side: Dir) -> bool {
        let Some(n) = self.find(at) else { return false };
        let (old, new) = (Node::Window(at), Node::Window(new));
        let two = if matches!(side, Dir::Left | Dir::Up) { [new, old] } else { [old, new] };
        *n = Node::Split { beside: matches!(side, Dir::Left | Dir::Right), part: 0.5, two: Box::new(two) };
        true
    }

    /// Without the window; its neighbour takes the room.
    pub fn without(self, h: isize) -> Option<Node> {
        match self {
            Node::Window(w) => (w != h).then_some(Node::Window(w)),
            Node::Split { beside, part, two } => {
                let [a, b] = *two;
                match (a.without(h), b.without(h)) {
                    (Some(a), Some(b)) => Some(Node::Split { beside, part, two: Box::new([a, b]) }),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    /// Another window in the place of this one.
    pub fn replace(&mut self, old: isize, new: isize) {
        if let Some(n) = self.find(old) {
            *n = Node::Window(new);
        }
    }

    pub fn swap(&mut self, a: isize, b: isize) {
        match self {
            Node::Window(w) if *w == a => *w = b,
            Node::Window(w) if *w == b => *w = a,
            Node::Window(_) => {}
            Node::Split { two, .. } => two.iter_mut().for_each(|n| n.swap(a, b)),
        }
    }

    /// Beside each other <-> above each other, for the pair the window is in.
    pub fn turn(&mut self, h: isize) {
        if let Node::Split { beside, two, .. } = self {
            if two.iter().any(|n| *n == Node::Window(h)) {
                *beside = !*beside;
            } else {
                two.iter_mut().for_each(|n| n.turn(h));
            }
        }
    }

    /// The user gave the window another size: move the lines between it and
    /// its neighbours. `r` is what this part covers, `want` the window's new
    /// place without gaps.
    pub fn resize(&mut self, r: Rect, h: isize, want: Rect) {
        let Node::Split { beside, part, two } = self else { return };
        let first = two[0].windows().contains(&h);
        if !first && !two[1].windows().contains(&h) {
            return;
        }
        let [a, b] = split(r, *beside, *part);
        let old = if first { a } else { b };
        let mut now = Vec::new();
        two[if first { 0 } else { 1 }].cells(old, &mut now);
        // Only the edge that lies on this line says something about it.
        let (near, far) = if *beside { (0, 2) } else { (1, 3) };
        let edge = if first { far } else { near };
        let on_line = now.iter().any(|(w, c)| *w == h && c[edge] == old[edge]);
        let size = (r[far] - r[near]).max(1);
        if on_line {
            *part = ((want[edge] - r[near]) as f32 / size as f32).clamp(0.1, 0.9);
        }
        let [a, b] = split(r, *beside, *part);
        two[if first { 0 } else { 1 }].resize(if first { a } else { b }, h, want);
    }
}

/// The window on that side of `h`: the nearest one it shares an edge with.
pub fn neighbour(cells: &[(isize, Rect)], h: isize, dir: Dir) -> Option<isize> {
    let c = cells.iter().find(|x| x.0 == h)?.1;
    let overlap = |a: (i32, i32), b: (i32, i32)| a.1.min(b.1) - a.0.max(b.0);
    cells
        .iter()
        .filter(|x| x.0 != h)
        .filter_map(|&(w, o)| {
            let (away, shared) = match dir {
                Dir::Left => (c[0] - o[2], overlap((c[1], c[3]), (o[1], o[3]))),
                Dir::Right => (o[0] - c[2], overlap((c[1], c[3]), (o[1], o[3]))),
                Dir::Up => (c[1] - o[3], overlap((c[0], c[2]), (o[0], o[2]))),
                Dir::Down => (o[1] - c[3], overlap((c[0], c[2]), (o[0], o[2]))),
            };
            (away >= 0 && shared > 0).then_some((away, -shared, w))
        })
        .min()
        .map(|x| x.2)
}

/// Which side of a window the pointer is nearest to; None in its middle.
pub fn side(r: Rect, x: i32, y: i32) -> Option<Dir> {
    let (fx, fy) = ((x - r[0]) as f32 / width(r).max(1) as f32, (y - r[1]) as f32 / height(r).max(1) as f32);
    let (d, near) = [(fx, Dir::Left), (1.0 - fx, Dir::Right), (fy, Dir::Up), (1.0 - fy, Dir::Down)].into_iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
    (d < 0.3).then_some(near)
}

/// COSMIC's curve: slow, fast, slow.
pub fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

// ---------------------------------------------------------------- stacks

/// Windows that share one place, with tabs above them (Win+S). The tree and
/// the rest only know the one that shows.
#[derive(Clone, PartialEq, Debug)]
pub struct Stack {
    pub windows: Vec<isize>,
    pub active: usize,
}

impl Stack {
    pub fn front(&self) -> isize {
        self.windows[self.active]
    }

    /// After the one that shows; then it is the one that shows.
    fn add(&mut self, h: isize) {
        self.active += 1;
        self.windows.insert(self.active, h);
    }

    /// The last window can't be taken out (the stack ends instead).
    fn take(&mut self, h: isize) {
        let Some(i) = self.windows.iter().position(|w| *w == h) else { return };
        if self.windows.len() > 1 {
            self.windows.remove(i);
            if self.active > i || self.active == self.windows.len() {
                self.active -= 1;
            }
        }
    }

    /// The tab beside the one that shows.
    fn beside(&self, d: Dir) -> Option<usize> {
        match d {
            Dir::Left => self.active.checked_sub(1),
            Dir::Right => Some(self.active + 1).filter(|i| *i < self.windows.len()),
            _ => None,
        }
    }

    /// Put a tab elsewhere in the row.
    fn shift(&mut self, from: usize, to: usize) {
        if from < self.windows.len() {
            let front = self.front();
            let h = self.windows.remove(from);
            self.windows.insert(to.min(self.windows.len()), h);
            self.active = self.windows.iter().position(|w| *w == front).unwrap_or(0);
        }
    }
}

/// The height of the tabs, in logical pixels.
pub const TAB: f32 = 24.0;

// ---------------------------------------------------------------- the windows

/// Around tiled windows (logical pixels; a setting).
pub static GAP: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(8);

fn gap_px() -> f32 {
    GAP.load(std::sync::atomic::Ordering::Relaxed) as f32
}
/// What COSMIC's panel and dock take: left, top, right, bottom (logical pixels).
pub static INSETS: Mutex<[f32; 4]> = Mutex::new([0.0; 4]);
const MOVE: Duration = Duration::from_millis(200);

/// What a window of the desktop is, as the shell lists it.
#[derive(Clone, Copy)]
pub struct Seen {
    pub hwnd: isize,
    pub minimized: bool,
    pub monitor: isize,
}

/// A window the user dragged or resized, when it was let go.
static DROPPED: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// The windows in a tree now: snapping leaves them alone.
static TILED: Mutex<Vec<isize>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn is_tiled(h: isize) -> bool {
    lock(&TILED).contains(&h)
}

/// From the window-event hook: the user let go of a tiled window.
pub fn dropped(h: isize) {
    lock(&DROPPED).push(h);
    super::win::WINDOWS_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub struct Tiler {
    /// Of new workspaces, and of those where it was chosen.
    pub new_desks: bool,
    desks: HashMap<usize, bool>,
    seen_desks: HashSet<usize>,
    /// One tree per virtual desktop and monitor.
    trees: HashMap<(usize, isize), Node>,
    /// Taken out with Win+G.
    floating: HashSet<isize>,
    /// Programs whose windows are never tiled, and which windows are of those.
    always: std::collections::BTreeSet<String>,
    exempt: HashMap<isize, bool>,
    /// Where each window was before (to put it back).
    before: HashMap<isize, Rect>,
    /// Where each window was last sent.
    sent: HashMap<isize, Rect>,
    pub stacks: Vec<Stack>,
    /// Seen before (a new window joins the stack in front).
    known: HashSet<isize>,
    mover: Option<Sender<Vec<(isize, Rect)>>>,
}

impl Tiler {
    pub fn new() -> Self {
        Tiler { new_desks: false, desks: HashMap::new(), seen_desks: HashSet::new(), trees: HashMap::new(), floating: HashSet::new(), always: Default::default(), exempt: HashMap::new(), before: HashMap::new(), sent: HashMap::new(), stacks: Vec::new(), known: HashSet::new(), mover: None }
    }

    /// Programs whose windows stay as they are.
    pub fn set_always(&mut self, programs: std::collections::BTreeSet<String>) {
        if self.always != programs {
            self.always = programs;
            self.exempt.clear();
        }
    }

    fn find_exempt(&mut self, windows: &[Seen]) {
        self.exempt.retain(|h, _| sys::alive(*h));
        if self.always.is_empty() {
            return;
        }
        for w in windows {
            let always = &self.always;
            self.exempt.entry(w.hwnd).or_insert_with(|| program(w.hwnd).is_some_and(|p| always.contains(&p)));
        }
    }

    /// On every workspace, and on new ones.
    pub fn set_all(&mut self, on: bool) {
        self.new_desks = on;
        self.desks.clear();
        if !on {
            self.release(None);
            self.floating.clear();
        }
    }

    pub fn is_on(&self, desk: usize) -> bool {
        self.desks.get(&desk).copied().unwrap_or(self.new_desks)
    }

    /// On one workspace. Off: its windows go back to where they were.
    pub fn set(&mut self, desk: usize, on: bool) {
        if on == self.is_on(desk) {
            return;
        }
        self.desks.insert(desk, on);
        if !on {
            self.release(Some(desk));
        }
    }

    /// Of new workspaces; those there are stay as they are.
    pub fn set_new(&mut self, on: bool) {
        for d in self.seen_desks.clone() {
            let now = self.is_on(d);
            self.desks.insert(d, now);
        }
        self.new_desks = on;
    }

    fn release(&mut self, desk: Option<usize>) {
        let mut free: Vec<isize> = Vec::new();
        self.trees.retain(|(d, _), t| {
            let out = desk.is_none_or(|x| x == *d);
            if out {
                free.extend(t.windows());
            }
            !out
        });
        *lock(&TILED) = self.trees.values().flat_map(Node::windows).collect();
        let mut moves = Vec::new();
        for h in free {
            self.sent.remove(&h);
            if let Some(r) = self.before.remove(&h).filter(|_| sys::alive(h)) {
                moves.extend(self.with_tabs(h, r));
            }
        }
        self.send(moves);
    }

    fn send(&mut self, moves: Vec<(isize, Rect)>) {
        if !moves.is_empty() {
            let _ = self.mover.get_or_insert_with(sys::start_mover).send(moves);
        }
    }

    // ---- stacks

    fn stack_of(&self, h: isize) -> Option<usize> {
        self.stacks.iter().position(|s| s.windows.contains(&h))
    }

    /// The windows that go wherever this one goes, itself among them.
    pub fn group(&self, h: isize) -> Vec<isize> {
        self.stack_of(h).map_or_else(|| vec![h], |i| self.stacks[i].windows.clone())
    }

    /// Is it behind another window of its stack?
    pub fn is_behind(&self, h: isize) -> bool {
        self.stack_of(h).is_some_and(|i| self.stacks[i].front() != h)
    }

    /// Where the windows of a place go: all of a stack to the same, below the tabs.
    fn with_tabs(&self, h: isize, mut r: Rect) -> Vec<(isize, Rect)> {
        match self.stack_of(h) {
            None => vec![(h, r)],
            Some(i) => {
                r[1] += (TAB * sys::scale(sys::monitor(h))).round() as i32;
                self.stacks[i].windows.iter().map(|w| (*w, r)).collect()
            }
        }
    }

    /// One window takes over everything from another.
    fn hand_over(&mut self, old: isize, new: isize) {
        if old == new {
            return;
        }
        self.trees.values_mut().for_each(|t| t.replace(old, new));
        if self.floating.remove(&old) {
            self.floating.insert(new);
        }
        if let Some(r) = self.before.get(&old).copied() {
            self.before.entry(new).or_insert(r);
        }
    }

    /// Show this window of its stack.
    pub fn show_tab(&mut self, h: isize) {
        let Some(i) = self.stack_of(h) else { return };
        let old = self.stacks[i].front();
        self.stacks[i].active = self.stacks[i].windows.iter().position(|w| *w == h).unwrap_or(0);
        self.hand_over(old, h);
    }

    fn in_tree(&self, h: isize) -> bool {
        self.trees.values().any(|t| t.windows().contains(&h))
    }

    /// Put `h` (and what is stacked with it) into the place of `at`.
    pub fn stack_onto(&mut self, at: isize, h: isize) {
        if self.group(at).contains(&h) {
            return;
        }
        let joining = self.group(h);
        if let Some(i) = self.stack_of(h) {
            self.stacks.remove(i);
        }
        // Out of its own place first.
        for w in &joining {
            for (k, t) in std::mem::take(&mut self.trees) {
                if let Some(t) = t.without(*w) {
                    self.trees.insert(k, t);
                }
            }
            self.sent.remove(w);
            self.floating.remove(w);
        }
        let had_tabs = self.stack_of(at).is_some();
        let i = self.stack_of(at).unwrap_or_else(|| {
            self.stacks.push(Stack { windows: vec![at], active: 0 });
            self.sent.remove(&at);
            self.stacks.len() - 1
        });
        let old = self.stacks[i].front();
        joining.iter().for_each(|w| self.stacks[i].add(*w));
        self.hand_over(old, self.stacks[i].front());
        self.show_tab(h);
        if !self.in_tree(h) {
            // Where the stack is, which may just have got its tabs.
            let r = sys::visible(old);
            let moves = if had_tabs { self.stacks[i].windows.iter().map(|w| (*w, r)).collect() } else { self.with_tabs(h, r) };
            self.send(moves);
        }
    }

    /// Win+S: a stack of this window, or an end to the one it is in.
    pub fn toggle_stack(&mut self, desk: usize, h: isize) {
        let Some(i) = self.stack_of(h) else {
            self.stacks.push(Stack { windows: vec![h], active: 0 });
            self.sent.remove(&h);
            if self.in_tree(h) {
                self.arrange(desk);
            } else {
                // (With the tabs below the panel.)
                let mut r = sys::visible(h);
                r[1] = r[1].max(sys::work_area(sys::monitor(h))[1]);
                let moves = self.with_tabs(h, r);
                self.send(moves);
            }
            return;
        };
        let s = self.stacks.remove(i);
        let front = s.front();
        for w in &s.windows {
            self.sent.remove(w);
        }
        if self.in_tree(front) {
            // They share the place, in their order.
            let mut at = front;
            let k = s.active;
            for w in s.windows[..k].iter().rev() {
                self.divide(desk, at, *w, true);
                at = *w;
            }
            at = front;
            for w in &s.windows[k + 1..] {
                self.divide(desk, at, *w, false);
                at = *w;
            }
            self.arrange(desk);
        } else {
            let (r, scale) = (sys::visible(front), sys::scale(sys::monitor(front)));
            let px = |v: f32| (v * scale).round() as i32;
            let moves = s.windows.iter().enumerate().map(|(n, w)| {
                let d = (n as i32 - s.active as i32) * px(32.0);
                (*w, [r[0] + d, r[1] - px(TAB) + d, r[2] + d, r[3] + d])
            });
            self.send(moves.collect());
        }
    }

    /// Give half of the place of `at` to `new`.
    fn divide(&mut self, desk: usize, at: isize, new: isize, first: bool) {
        let Some((m, t)) = self.tree_of(desk, at) else { return };
        let r = t.layout(sys::work_area(m), 0).into_iter().find(|x| x.0 == at).map_or([0, 0, 2, 1], |x| x.1);
        let side = match (width(r) > height(r), first) {
            (true, false) => Dir::Right,
            (true, true) => Dir::Left,
            (false, false) => Dir::Down,
            (false, true) => Dir::Up,
        };
        t.insert(at, new, side);
    }

    /// A window leaves its stack, to this side of it (or to where the pointer is).
    pub fn leave_stack(&mut self, desk: usize, h: isize, side: Option<Dir>) {
        let Some(i) = self.stack_of(h).filter(|i| self.stacks[*i].windows.len() > 1) else { return };
        let was = self.stacks[i].front();
        self.stacks[i].take(h);
        let now = self.stacks[i].front();
        self.hand_over(was, now);
        self.sent.remove(&h);
        if self.in_tree(now) {
            match side {
                Some(d) => {
                    if let Some((_, t)) = self.tree_of(desk, now) {
                        t.insert(now, h, d);
                    }
                }
                None => self.divide(desk, now, h, false),
            }
            self.arrange(desk);
        } else {
            let (r, p) = (sys::visible(now), sys::pointer());
            let d = (40.0 * sys::scale(sys::monitor(now))) as i32;
            let (x, y) = if side.is_none() { (p[0] - d, p[1] - d / 3) } else { (r[0] + d, r[1] + d) };
            self.send(vec![(h, [x, y, x + width(r), y + height(r)])]);
        }
        sys::to_front(h);
    }

    pub fn shift_tab(&mut self, h: isize, to: usize) {
        if let Some(i) = self.stack_of(h) {
            let from = self.stacks[i].windows.iter().position(|w| *w == h).unwrap_or(0);
            self.stacks[i].shift(from, to);
        }
    }

    /// Windows that closed, came to the front, or were minimised.
    fn tidy_stacks(&mut self, windows: &[Seen], new_front: isize) {
        for i in (0..self.stacks.len()).rev() {
            let old = self.stacks[i].front();
            let gone: Vec<isize> = self.stacks[i].windows.iter().copied().filter(|h| !sys::alive(*h)).collect();
            if gone.len() == self.stacks[i].windows.len() {
                self.stacks.remove(i);
                continue;
            }
            gone.iter().for_each(|h| self.stacks[i].take(*h));
            let s = &mut self.stacks[i];
            if let Some(k) = s.windows.iter().position(|h| *h == new_front) {
                s.active = k;
            }
            let now = s.front();
            let all = s.windows.clone();
            self.hand_over(old, now);
            if gone.contains(&old) && sys::shown(now) {
                sys::to_front(now);
            }
            // Minimised and brought back together.
            let small = |h: isize| windows.iter().find(|w| w.hwnd == h).map(|w| w.minimized);
            for h in all.iter().filter(|h| **h != now) {
                match (small(now), small(*h)) {
                    (Some(true), Some(false)) => sys::minimize(*h),
                    (Some(false), Some(true)) => sys::restore_behind(*h, now),
                    _ => {}
                }
            }
        }
    }

    /// Let the tabs know their windows (they follow them on a thread of their own).
    fn tell_followers(&self) {
        super::hint::set_stacks(self.stacks.iter().map(|s| (s.front(), s.windows.clone())).collect());
    }

    /// The windows as they are now. `front` is the one that was in front.
    pub fn update(&mut self, desk: usize, windows: &[Seen], front: isize) {
        let now = sys::in_front();
        self.tidy_stacks(windows, now);
        let first_look = self.known.is_empty();
        for w in windows {
            if self.known.insert(w.hwnd) && !first_look && !w.minimized && sys::tileable(w.hwnd) {
                // A new window opens in the stack that was in front.
                if let Some(i) = self.stack_of(front).filter(|i| sys::monitor(self.stacks[*i].front()) == w.monitor && self.stack_of(w.hwnd).is_none()) {
                    let at = self.stacks[i].front();
                    self.before.entry(w.hwnd).or_insert_with(|| sys::visible(w.hwnd));
                    self.stack_onto(at, w.hwnd);
                }
            }
        }
        self.known.retain(|h| sys::alive(*h));
        // Dropped onto the tabs of a stack.
        let dropped: Vec<isize> = lock(&DROPPED).drain(..).collect();
        for h in &dropped {
            let p = sys::pointer();
            let onto = self.stacks.iter().filter(|s| !s.windows.contains(h)).map(Stack::front).find(|f| {
                let (r, t) = (sys::visible(*f), (TAB * sys::scale(sys::monitor(*f))).round() as i32);
                sys::shown(*f) && p[0] >= r[0] && p[0] < r[2] && p[1] >= r[1] - t && p[1] < r[1]
            });
            if let Some(f) = onto {
                self.stack_onto(f, *h);
            }
        }
        self.tell_followers();
        self.seen_desks.insert(desk);
        if !self.is_on(desk) {
            return;
        }
        self.find_exempt(windows);
        let fits = |w: &Seen| !w.minimized && !self.exempt.get(&w.hwnd).copied().unwrap_or(false) && !self.floating.contains(&w.hwnd) && !self.is_behind(w.hwnd) && sys::tileable(w.hwnd);
        let here: Vec<Seen> = windows.iter().copied().filter(fits).collect();
        // A maximised window fills the screen; the others keep their places under it.
        for h in dropped {
            self.let_go(desk, h);
        }
        // Gone, minimised, or on another monitor now.
        for ((d, m), tree) in std::mem::take(&mut self.trees) {
            let mut left = Some(tree);
            if d == desk {
                for h in left.as_ref().map(Node::windows).unwrap_or_default() {
                    if !here.iter().any(|w| w.hwnd == h && w.monitor == m) {
                        left = left.and_then(|t| t.without(h));
                        self.sent.remove(&h);
                    }
                }
            } else {
                for h in left.as_ref().map(Node::windows).unwrap_or_default() {
                    if !sys::alive(h) {
                        left = left.and_then(|t| t.without(h));
                    }
                }
            }
            if let Some(t) = left {
                self.trees.insert((d, m), t);
            }
        }
        for w in &here {
            let key = (desk, w.monitor);
            if self.trees.get(&key).is_some_and(|t| t.windows().contains(&w.hwnd)) {
                continue;
            }
            self.before.entry(w.hwnd).or_insert_with(|| sys::visible(w.hwnd));
            let area = sys::work_area(w.monitor);
            match self.trees.get_mut(&key) {
                None => {
                    self.trees.insert(key, Node::Window(w.hwnd));
                }
                Some(t) => {
                    // Next to the window in front, or the last one.
                    let all = t.windows();
                    let at = if all.contains(&front) && front != w.hwnd { front } else { all[all.len() - 1] };
                    let r = t.layout(area, 0).into_iter().find(|x| x.0 == at).map_or(area, |x| x.1);
                    t.insert(at, w.hwnd, if width(r) > height(r) { Dir::Right } else { Dir::Down });
                }
            }
        }
        self.before.retain(|h, _| sys::alive(*h));
        self.arrange(desk);
    }

    fn arrange(&mut self, desk: usize) {
        let mut moves = Vec::new();
        for ((_, m), t) in self.trees.iter().filter(|((d, _), _)| *d == desk) {
            let gap = (gap_px() * sys::scale(*m)).round() as i32;
            for (h, r) in t.layout(sys::work_area(*m), gap) {
                if sys::maximized(h) {
                    continue;
                }
                if self.sent.get(&h) != Some(&r) {
                    self.sent.insert(h, r);
                    moves.extend(self.with_tabs(h, r));
                }
            }
        }
        *lock(&TILED) = self.trees.values().flat_map(Node::windows).collect();
        self.send(moves);
        self.tell_followers();
    }

    fn tree_of(&mut self, desk: usize, h: isize) -> Option<(isize, &mut Node)> {
        self.trees.iter_mut().find(|((d, _), t)| *d == desk && t.windows().contains(&h)).map(|((_, m), t)| (*m, t))
    }

    /// A tiled window was dragged or resized by hand.
    fn let_go(&mut self, desk: usize, h: isize) {
        let (now, pointer) = (sys::visible(h), sys::pointer());
        let Some(mut sent) = self.sent.remove(&h) else { return };
        if let Some(below) = self.with_tabs(h, sent).first() {
            sent = below.1;
        }
        let Some((m, tree)) = self.tree_of(desk, h) else { return };
        let area = sys::work_area(m);
        let gap = (gap_px() * sys::scale(m)).round() as i32;
        let same_size = (width(now) - width(sent)).abs() <= 2 && (height(now) - height(sent)).abs() <= 2;
        if !same_size {
            let cell = tree.layout(area, 0).into_iter().find(|x| x.0 == h).map_or(sent, |x| x.1);
            // Only the edges that moved.
            let want = std::array::from_fn(|i| if (now[i] - sent[i]).abs() > 2 { cell[i] + now[i] - sent[i] } else { cell[i] });
            tree.resize(area, h, want);
            return;
        }
        let under = tree.layout(area, gap).into_iter().find(|(w, r)| *w != h && pointer[0] >= r[0] && pointer[0] < r[2] && pointer[1] >= r[1] && pointer[1] < r[3]);
        let Some((other, r)) = under else { return };
        match side(r, pointer[0], pointer[1]) {
            // Onto its middle: they become a stack.
            None => self.stack_onto(other, h),
            Some(d) => {
                if let Some(mut t) = tree.clone().without(h) {
                    t.insert(other, h, d);
                    *tree = t;
                }
            }
        }
    }

    /// The window next to `h` on that side: first within its stack.
    pub fn next_to(&mut self, desk: usize, h: isize, dir: Dir) -> Option<isize> {
        if let Some(s) = self.stack_of(h).map(|i| &self.stacks[i]) {
            if let Some(k) = s.beside(dir) {
                return Some(s.windows[k]);
            }
        }
        let (m, t) = self.tree_of(desk, h)?;
        neighbour(&t.layout(sys::work_area(m), 0), h, dir)
    }

    pub fn move_window(&mut self, desk: usize, h: isize, dir: Dir) -> bool {
        // In a stack: along its tabs, and out of it at their ends.
        if let Some(i) = self.stack_of(h) {
            if let Some(k) = self.stacks[i].beside(dir) {
                self.shift_tab(h, k);
                self.tell_followers();
                return true;
            }
            if self.stacks[i].windows.len() > 1 {
                self.leave_stack(desk, h, Some(dir));
                return true;
            }
        }
        let Some((m, t)) = self.tree_of(desk, h) else { return false };
        let Some(other) = neighbour(&t.layout(sys::work_area(m), 0), h, dir) else { return false };
        if self.stack_of(other).is_some() && self.stack_of(h).is_none() {
            self.stack_onto(other, h);
        } else if let Some((_, t)) = self.tree_of(desk, h) {
            t.swap(h, other);
        }
        self.arrange(desk);
        true
    }

    /// Two windows change places.
    pub fn swap(&mut self, desk: usize, a: isize, b: isize) {
        let front = |s: &Self, h| s.stack_of(h).map_or(h, |i| s.stacks[i].front());
        let (a, b) = (front(self, a), front(self, b));
        if let Some((_, t)) = self.tree_of(desk, a).filter(|(_, t)| a != b && t.windows().contains(&b)) {
            t.swap(a, b);
            self.arrange(desk);
        }
    }

    /// Move one edge of a window by so many pixels (right and down count up).
    pub fn push_edge(&mut self, desk: usize, h: isize, edge: Dir, by: i32) {
        let h = self.stack_of(h).map_or(h, |i| self.stacks[i].front());
        let k = match edge {
            Dir::Left => 0,
            Dir::Up => 1,
            Dir::Right => 2,
            Dir::Down => 3,
        };
        if let Some((m, t)) = self.tree_of(desk, h) {
            let area = sys::work_area(m);
            let Some(mut want) = t.layout(area, 0).into_iter().find(|x| x.0 == h).map(|x| x.1) else { return };
            want[k] += by;
            t.resize(area, h, want);
            self.arrange(desk);
        } else if !sys::maximized(h) {
            let mut r = sys::visible(h);
            r[k] += by;
            if width(r) >= 160 && height(r) >= 80 {
                self.send(self.group(h).into_iter().map(|w| (w, r)).collect());
            }
        }
    }

    pub fn turn(&mut self, desk: usize, h: isize) {
        if let Some((_, t)) = self.tree_of(desk, h) {
            t.turn(h);
        }
        self.arrange(desk);
    }

    pub fn in_stack(&self, h: isize) -> bool {
        self.stack_of(h).is_some()
    }

    /// Out of the tiling, or back in.
    pub fn set_floating(&mut self, h: isize, on: bool) {
        if self.floating.contains(&h) != on {
            self.float(h);
        }
    }

    /// Take a window out of the tiling, or back in (at the next update).
    pub fn float(&mut self, h: isize) {
        if !self.floating.remove(&h) {
            self.floating.insert(h);
            self.sent.remove(&h);
            if let Some(r) = self.before.remove(&h) {
                let moves = self.with_tabs(h, r);
                self.send(moves);
            }
        }
    }
}

/// The file name of a window's program, in lower case.
pub fn program(h: isize) -> Option<String> {
    Some(super::win::window_exe(h)?.file_name()?.to_string_lossy().to_lowercase())
}

/// The window without its invisible resize borders.
pub fn visible(h: isize) -> Rect {
    sys::visible(h)
}

mod sys {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DwmFlush, DwmGetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub fn alive(h: isize) -> bool {
        unsafe { IsWindow(h as HWND) != 0 }
    }

    pub fn monitor(h: isize) -> isize {
        unsafe { windows_sys::Win32::Graphics::Gdi::MonitorFromWindow(h as HWND, 2 /* the nearest */) as isize }
    }

    pub fn in_front() -> isize {
        unsafe { GetAncestor(GetForegroundWindow(), GA_ROOTOWNER) as isize }
    }

    pub fn shown(h: isize) -> bool {
        unsafe { IsWindowVisible(h as HWND) != 0 && IsIconic(h as HWND) == 0 }
    }

    pub fn to_front(h: isize) {
        super::super::win::switch_to(h);
    }

    pub fn minimize(h: isize) {
        unsafe { ShowWindowAsync(h as HWND, SW_SHOWMINNOACTIVE) };
    }

    /// Back on the screen, behind that one.
    pub fn restore_behind(h: isize, front: isize) {
        unsafe {
            ShowWindowAsync(h as HWND, SW_SHOWNOACTIVATE);
            SetWindowPos(h as HWND, front as HWND, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
        }
    }

    pub fn maximized(h: isize) -> bool {
        unsafe { IsZoomed(h as HWND) != 0 }
    }

    /// An ordinary window that can have any size.
    pub fn tileable(h: isize) -> bool {
        unsafe {
            let style = GetWindowLongW(h as HWND, GWL_STYLE) as u32;
            let ex = GetWindowLongW(h as HWND, GWL_EXSTYLE) as u32;
            IsWindowVisible(h as HWND) != 0 && style & WS_THICKFRAME != 0 && style & WS_CHILD == 0 && ex & (WS_EX_TOOLWINDOW | WS_EX_TOPMOST) == 0
        }
    }

    pub fn pointer() -> [i32; 2] {
        let mut p = POINT { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut p) };
        [p.x, p.y]
    }

    /// The monitor without the panel and the dock. (Beside Explorer, Windows
    /// keeps no room for them: they are taken off here too.)
    pub fn work_area(monitor: isize) -> Rect {
        unsafe {
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(monitor as _, &mut mi);
            let (m, w) = (mi.rcMonitor, mi.rcWork);
            let inset = *lock(&INSETS);
            let [left, top, right, bottom] = inset.map(|v| (v * scale(monitor)).round() as i32);
            [w.left.max(m.left + left), w.top.max(m.top + top), w.right.min(m.right - right), w.bottom.min(m.bottom - bottom)]
        }
    }

    /// (The shell says it for the monitors of its panels.)
    pub fn scale(monitor: isize) -> f32 {
        lock(&super::SCALES).iter().find(|s| s.0 == monitor).map_or(1.0, |s| s.1)
    }

    /// The window without its invisible resize borders.
    pub fn visible(h: isize) -> Rect {
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            if DwmGetWindowAttribute(h as HWND, 9 /* EXTENDED_FRAME_BOUNDS */, &mut r as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32) != 0 {
                GetWindowRect(h as HWND, &mut r);
            }
            [r.left, r.top, r.right, r.bottom]
        }
    }

    struct Moving {
        h: isize,
        from: Rect,
        to: Rect,
        /// How far the real window reaches beyond what one sees.
        extra: Rect,
        start: Instant,
    }

    unsafe fn put(m: &Moving, r: Rect) {
        let r = [r[0] - m.extra[0], r[1] - m.extra[1], r[2] + m.extra[2], r[3] + m.extra[3]];
        // (Asked without waiting: a busy program must not hold up the others.)
        SetWindowPos(m.h as HWND, null_mut(), r[0], r[1], width(r), height(r), SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }

    /// Moves windows, a step for every picture Windows shows, on a thread of
    /// its own. A window sent elsewhere on its way turns from where it is.
    pub fn start_mover() -> Sender<Vec<(isize, Rect)>> {
        let (tx, rx): (_, Receiver<Vec<(isize, Rect)>>) = channel();
        std::thread::Builder::new()
            .name("delfin-tiling".into())
            .spawn(move || unsafe {
                let mut moving: Vec<Moving> = Vec::new();
                loop {
                    let mut orders = Vec::new();
                    if moving.is_empty() {
                        match rx.recv() {
                            Ok(o) => orders.push(o),
                            Err(_) => return,
                        }
                    }
                    orders.extend(rx.try_iter());
                    for (h, to) in orders.into_iter().flatten() {
                        if !alive(h) {
                            continue;
                        }
                        if maximized(h) {
                            ShowWindowAsync(h as HWND, SW_RESTORE);
                        }
                        let from = visible(h);
                        let mut w: RECT = std::mem::zeroed();
                        GetWindowRect(h as HWND, &mut w);
                        let extra = [from[0] - w.left, from[1] - w.top, w.right - from[2], w.bottom - from[3]];
                        moving.retain(|m| m.h != h);
                        moving.push(Moving { h, from, to, extra, start: Instant::now() });
                    }
                    for m in &moving {
                        let t = ease_in_out((m.start.elapsed().as_secs_f32() / MOVE.as_secs_f32()).min(1.0));
                        put(m, std::array::from_fn(|i| m.from[i] + ((m.to[i] - m.from[i]) as f32 * t).round() as i32));
                    }
                    super::super::hint::nudge();
                    moving.retain(|m| m.start.elapsed() < MOVE && alive(m.h));
                    let waited = Instant::now();
                    if DwmFlush() != 0 || waited.elapsed() < Duration::from_millis(1) {
                        std::thread::sleep(Duration::from_millis(7));
                    }
                }
            })
            .ok();
        tx
    }
}

/// How large the monitors show things: (monitor, scale). Set by the panels.
pub static SCALES: Mutex<Vec<(isize, f32)>> = Mutex::new(Vec::new());

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = [0, 32, 1920, 1012];

    fn three() -> Node {
        // 1 | 2 over 3
        let mut t = Node::Window(1);
        assert!(t.insert(1, 2, Dir::Right));
        assert!(t.insert(2, 3, Dir::Down));
        t
    }

    #[test]
    fn gaps_are_even() {
        let l = three().layout(SCREEN, 8);
        assert_eq!(l[0], (1, [8, 40, 956, 1004]));
        assert_eq!(l[1], (2, [964, 40, 1912, 518]));
        assert_eq!(l[2], (3, [964, 526, 1912, 1004]));
        // 8 pixels between every two windows and to the edges.
        assert_eq!(l[1].1[0] - l[0].1[2], 8);
        assert_eq!(l[2].1[1] - l[1].1[3], 8);
    }

    #[test]
    fn closing_gives_the_room_back() {
        let t = three().without(2).unwrap();
        assert_eq!(t.layout(SCREEN, 0), vec![(1, [0, 32, 960, 1012]), (3, [960, 32, 1920, 1012])]);
        assert_eq!(t.without(1).unwrap().without(3), None);
    }

    #[test]
    fn neighbours() {
        let l = three().layout(SCREEN, 0);
        assert_eq!(neighbour(&l, 1, Dir::Right), Some(2));
        assert_eq!(neighbour(&l, 3, Dir::Up), Some(2));
        assert_eq!(neighbour(&l, 3, Dir::Left), Some(1));
        assert_eq!(neighbour(&l, 1, Dir::Left), None);
    }

    #[test]
    fn turning_and_swapping() {
        let mut t = three();
        t.turn(3);
        assert_eq!(t.layout(SCREEN, 0)[2], (3, [1440, 32, 1920, 1012]));
        t.swap(1, 3);
        assert_eq!(t.windows(), vec![3, 2, 1]);
    }

    #[test]
    fn resizing_moves_the_shared_line() {
        let mut t = three();
        // Window 3 pulled up and to the left.
        t.resize(SCREEN, 3, [768, 326, 1920, 1012]);
        let l = t.layout(SCREEN, 0);
        assert_eq!(l[0].1, [0, 32, 768, 1012]);
        assert_eq!(l[1].1, [768, 32, 1920, 326]);
        assert_eq!(l[2].1, [768, 326, 1920, 1012]);
        // The edge of the screen stays where it is.
        t.resize(SCREEN, 3, [768, 326, 1500, 900]);
        assert_eq!(t.layout(SCREEN, 0)[2].1, [768, 326, 1920, 1012]);
    }

    #[test]
    fn stacks() {
        let mut s = Stack { windows: vec![1], active: 0 };
        s.add(2);
        s.add(3);
        assert_eq!((s.windows.clone(), s.front()), (vec![1, 2, 3], 3));
        assert_eq!((s.beside(Dir::Left), s.beside(Dir::Right), s.beside(Dir::Up)), (Some(1), None, None));
        s.active = 0;
        s.add(4);
        assert_eq!((s.windows.clone(), s.front()), (vec![1, 4, 2, 3], 4));
        s.shift(1, 3);
        assert_eq!((s.windows.clone(), s.front()), (vec![1, 2, 3, 4], 4));
        // Taking one out leaves the same one showing, or its neighbour.
        s.take(1);
        assert_eq!((s.windows.clone(), s.front()), (vec![2, 3, 4], 4));
        s.take(4);
        assert_eq!(s.front(), 3);
        s.active = 0;
        s.take(2);
        assert_eq!(s.front(), 3);
        s.take(3);
        assert_eq!(s.windows, [3], "the last one stays");
        let mut t = three();
        t.replace(2, 9);
        assert_eq!(t.windows(), [1, 9, 3]);
    }

    #[test]
    fn dropping() {
        let r = [0, 0, 100, 100];
        assert_eq!(side(r, 5, 50), Some(Dir::Left));
        assert_eq!(side(r, 50, 95), Some(Dir::Down));
        assert_eq!(side(r, 50, 50), None);
    }

    #[test]
    fn easing() {
        assert_eq!(ease_in_out(0.0), 0.0);
        assert_eq!(ease_in_out(0.5), 0.5);
        assert_eq!(ease_in_out(1.0), 1.0);
        assert!(ease_in_out(0.25) < 0.1);
    }
}

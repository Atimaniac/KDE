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

// ---------------------------------------------------------------- the windows

pub const GAP: f32 = 8.0;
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
    pub on: bool,
    /// One tree per virtual desktop and monitor.
    trees: HashMap<(usize, isize), Node>,
    /// Taken out with Win+G.
    floating: HashSet<isize>,
    /// Where each window was before (to put it back).
    before: HashMap<isize, Rect>,
    /// Where each window was last sent.
    sent: HashMap<isize, Rect>,
    mover: Option<Sender<Vec<(isize, Rect)>>>,
}

impl Tiler {
    pub fn new() -> Self {
        Tiler { on: false, trees: HashMap::new(), floating: HashSet::new(), before: HashMap::new(), sent: HashMap::new(), mover: None }
    }

    /// Turn it on or off. Off: every window goes back to where it was.
    pub fn set(&mut self, on: bool) {
        if on == self.on {
            return;
        }
        self.on = on;
        if !on {
            self.trees.clear();
            self.sent.clear();
            self.floating.clear();
            lock(&TILED).clear();
            let back: Vec<_> = self.before.drain().filter(|(h, _)| sys::alive(*h)).collect();
            self.send(back);
        }
    }

    fn send(&mut self, moves: Vec<(isize, Rect)>) {
        if !moves.is_empty() {
            let _ = self.mover.get_or_insert_with(sys::start_mover).send(moves);
        }
    }

    /// The windows as they are now. `front` is the one that was in front.
    pub fn update(&mut self, desk: usize, windows: &[Seen], front: isize) {
        if !self.on {
            return;
        }
        let fits = |w: &Seen| !w.minimized && !self.floating.contains(&w.hwnd) && sys::tileable(w.hwnd);
        let here: Vec<Seen> = windows.iter().copied().filter(fits).collect();
        // A maximised window fills the screen; the others keep their places under it.
        for h in lock(&DROPPED).drain(..).collect::<Vec<_>>() {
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
            let gap = (GAP * sys::scale(*m)).round() as i32;
            for (h, r) in t.layout(sys::work_area(*m), gap) {
                if sys::maximized(h) {
                    continue;
                }
                if self.sent.get(&h) != Some(&r) {
                    self.sent.insert(h, r);
                    moves.push((h, r));
                }
            }
        }
        *lock(&TILED) = self.trees.values().flat_map(Node::windows).collect();
        self.send(moves);
    }

    fn tree_of(&mut self, desk: usize, h: isize) -> Option<(isize, &mut Node)> {
        self.trees.iter_mut().find(|((d, _), t)| *d == desk && t.windows().contains(&h)).map(|((_, m), t)| (*m, t))
    }

    /// A tiled window was dragged or resized by hand.
    fn let_go(&mut self, desk: usize, h: isize) {
        let (now, pointer) = (sys::visible(h), sys::pointer());
        let Some(sent) = self.sent.remove(&h) else { return };
        let Some((m, tree)) = self.tree_of(desk, h) else { return };
        let area = sys::work_area(m);
        let gap = (GAP * sys::scale(m)).round() as i32;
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
            None => tree.swap(h, other),
            Some(d) => {
                if let Some(mut t) = tree.clone().without(h) {
                    t.insert(other, h, d);
                    *tree = t;
                }
            }
        }
    }

    /// The window next to `h` on that side.
    pub fn next_to(&mut self, desk: usize, h: isize, dir: Dir) -> Option<isize> {
        let (m, t) = self.tree_of(desk, h)?;
        neighbour(&t.layout(sys::work_area(m), 0), h, dir)
    }

    pub fn move_window(&mut self, desk: usize, h: isize, dir: Dir) -> bool {
        let Some(other) = self.next_to(desk, h, dir) else { return false };
        if let Some((_, t)) = self.tree_of(desk, h) {
            t.swap(h, other);
        }
        self.arrange(desk);
        true
    }

    pub fn turn(&mut self, desk: usize, h: isize) {
        if let Some((_, t)) = self.tree_of(desk, h) {
            t.turn(h);
        }
        self.arrange(desk);
    }

    /// Take a window out of the tiling, or back in (at the next update).
    pub fn float(&mut self, h: isize) {
        if !self.floating.remove(&h) {
            self.floating.insert(h);
            self.sent.remove(&h);
            if let Some(r) = self.before.remove(&h) {
                self.send(vec![(h, r)]);
            }
        }
    }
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

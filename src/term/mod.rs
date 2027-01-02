//! `delfin.exe --term [-d folder] [command…]`: a terminal as COSMIC's, with
//! tabs, divided windows and the colours of the theme.

mod draw;
mod keys;
pub(crate) mod prefs;
mod pty;
mod reflow;
mod select;
pub(crate) mod shells;
mod split;
mod vt;

use crate::i18n::{tr, trf};
use crate::popup::{check, item, Entry};
use crate::ui::{list, TermBar, TermPane, TermText, Terminal};
use draw::{Canvas, Colours, Font, View};
use keys::{Did, Mods};
use pty::Pty;
use select::{By, Chosen};
use shells::Shell;
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, VecModel};
use prefs::{Do, Prefs};
use split::{Bar, Node, Rect};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// At most this often is anything drawn.
const FRAME: Duration = Duration::from_millis(15);

struct Pane {
    pty: Pty,
    canvas: Canvas,
    shell: Shell,
    started: Instant,
    /// The line at the top while an older part is read; None: the end is followed.
    top: Option<usize>,
    chosen: Option<Chosen>,
    /// The mouse chooses text; or a button is held that the program was told of.
    drags: bool,
    told: Option<u8>,
    /// The last press: when, where, how many in a row.
    press: (Instant, select::At, u8),
    last_cell: (usize, usize),
    link: Option<(String, select::At, select::At)>,
    was_alt: bool,
    /// Its program ended at once with an error: it stays to be read.
    held: bool,
    /// Wheel steps not used yet.
    rest: f32,
    /// Of a profile with colours of its own.
    colours: Option<Colours>,
}

struct Tab {
    root: Node,
    focus: u32,
    /// Only the one in use is shown.
    whole: bool,
}

struct App {
    ui: Terminal,
    hwnd: isize,
    tabs: Vec<Tab>,
    tab: usize,
    panes: HashMap<u32, Pane>,
    next: u32,
    shells: Vec<Shell>,
    prefs: Prefs,
    /// When its file was written.
    read: Option<std::time::SystemTime>,
    schemes: Vec<prefs::Scheme>,
    font: Font,
    /// The name, size and scale it was made with.
    made: (String, f32, f32),
    size: f32,
    colours: Colours,
    active: bool,
    rows: Rc<VecModel<TermPane>>,
    bars: Vec<Bar>,
    names: Rc<VecModel<SharedString>>,
    hits: Vec<(select::At, select::At)>,
    hit: usize,
    drawn: Instant,
    due: bool,
}

thread_local! {
    static APP: RefCell<Option<Rc<RefCell<App>>>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    let a = APP.with(|a| a.borrow().clone())?;
    let mut a = a.try_borrow_mut().ok()?;
    Some(f(&mut a))
}

/// Draw soon, but not more often than `FRAME`.
fn wake() {
    let wait = with(|a| {
        if a.due {
            return None;
        }
        a.due = true;
        Some(FRAME.saturating_sub(a.drawn.elapsed()))
    });
    match wait {
        Some(Some(t)) => Timer::single_shot(t, frame),
        Some(None) => {}
        // In use just now (a menu is open, say): again in a moment.
        None => Timer::single_shot(FRAME, wake),
    }
}

fn frame() {
    if with(App::frame).is_none() {
        Timer::single_shot(FRAME, frame);
    }
}

fn lock(t: &std::sync::Mutex<vt::Term>) -> std::sync::MutexGuard<'_, vt::Term> {
    t.lock().unwrap_or_else(|p| p.into_inner())
}

enum Act {
    Copy,
    Paste,
    All,
    Find,
    Split(bool),
    Tab(Option<Shell>),
    Window,
    Forget,
    Whole,
    /// In the light (0) or dark (1) mode these colours.
    Scheme(usize, String),
    Settings,
    ClosePane,
    Zoom(i32),
    Usual(String),
    Link(String),
}

impl App {
    fn scale(&self) -> f32 {
        self.ui.window().scale_factor()
    }

    fn focus(&self) -> u32 {
        self.tabs.get(self.tab).map_or(0, |t| t.focus)
    }

    fn pane(&mut self) -> Option<&mut Pane> {
        let n = self.focus();
        self.panes.get_mut(&n)
    }

    /// The edge around the text, and the line between two panes.
    fn edge(&self) -> i32 {
        (8.0 * self.scale()).round() as i32
    }

    fn gap(&self) -> i32 {
        (5.0 * self.scale()).round() as i32
    }

    fn area(&self) -> Rect {
        let s = self.scale();
        [0, 0, (self.ui.get_area_width() * s).round() as i32, (self.ui.get_area_height() * s).round() as i32]
    }

    /// Columns and rows that fit.
    fn fits(&self, r: Rect) -> (usize, usize) {
        let e = 2 * self.edge();
        (((r[2] - e).max(0) as usize / self.font.w).max(2), ((r[3] - e).max(0) as usize / self.font.h).max(1))
    }

    // ------------------------------------------------------------ panes

    fn start(&mut self, shell: &Shell, folder: Option<&Path>, size: (usize, usize)) -> Option<u32> {
        let wake = || {
            let _ = slint::invoke_from_event_loop(wake);
        };
        match Pty::start(&shell.command, folder, size.0, size.1, wake) {
            Ok(pty) => {
                self.next += 1;
                let canvas = Canvas::new(size.0 * self.font.w, size.1 * self.font.h);
                let colours = self.scheme(&shell.scheme);
                let now = Instant::now();
                self.panes.insert(
                    self.next,
                    Pane { pty, canvas, shell: shell.clone(), started: now, top: None, chosen: None, drags: false, told: None, press: (now, (0, 0), 0), last_cell: (0, 0), link: None, was_alt: false, held: false, rest: 0.0, colours },
                );
                Some(self.next)
            }
            Err(e) => {
                let text = trf("{} can't be started: {}", &[&shell.name, &e]);
                Timer::single_shot(Duration::from_millis(1), move || crate::platform::message(tr("Terminal"), &text));
                None
            }
        }
    }

    /// The folder that the one in use is in, as far as it says so.
    fn folder(&mut self) -> Option<PathBuf> {
        let p = self.pane()?;
        let f = PathBuf::from(lock(&p.pty.term).folder.replace('/', "\\"));
        (f.is_absolute() && f.is_dir()).then_some(f)
    }

    /// The colours of a scheme with this name.
    fn scheme(&self, name: &str) -> Option<Colours> {
        let s = self.schemes.iter().find(|s| s.name == name)?;
        Some(Colours::with(&crate::config::Config::load().palette(), s))
    }

    fn usual(&self) -> Shell {
        shells::usual(&self.shells, &crate::config::Config::load().term_shell)
    }

    fn add_tab(&mut self, shell: Option<Shell>, folder: Option<PathBuf>) -> bool {
        let shell = shell.unwrap_or_else(|| self.usual());
        let folder = folder.or_else(|| shell.folder.clone()).or_else(|| self.folder()).or_else(dirs::home_dir);
        let size = self.fits(self.area());
        let Some(n) = self.start(&shell, folder.as_deref(), size) else { return false };
        let at = if self.tabs.is_empty() { 0 } else { self.tab + 1 };
        self.tabs.insert(at, Tab { root: Node::One(n), focus: n, whole: false });
        self.go_to(at);
        true
    }

    fn split(&mut self, beside: bool) {
        let old = self.focus();
        let Some(shell) = self.panes.get(&old).map(|p| p.shell.clone()) else { return };
        let folder = self.folder().or_else(|| shell.folder.clone()).or_else(dirs::home_dir);
        let Some(r) = self.placed().0.into_iter().find(|p| p.0 == old).map(|p| p.1) else { return };
        let half = if beside { [0, 0, (r[2] - self.gap()) / 2, r[3]] } else { [0, 0, r[2], (r[3] - self.gap()) / 2] };
        // (No use when nothing could be read in it.)
        if half[2] < 2 * self.edge() + 8 * self.font.w as i32 || half[3] < 2 * self.edge() + 2 * self.font.h as i32 {
            return;
        }
        let size = self.fits(half);
        let Some(n) = self.start(&shell, folder.as_deref(), size) else { return };
        let t = &mut self.tabs[self.tab];
        t.root.split(old, n, beside);
        t.whole = false;
        self.set_focus(n);
        self.lay_out();
    }

    fn placed(&self) -> (Vec<(u32, Rect)>, Vec<Bar>) {
        self.tabs.get(self.tab).map_or_else(Default::default, |t| if t.whole { (vec![(t.focus, self.area())], Vec::new()) } else { t.root.place(self.area(), self.gap()) })
    }

    fn go_to(&mut self, tab: usize) {
        let old = self.focus();
        self.tab = tab.min(self.tabs.len().saturating_sub(1));
        let new = self.focus();
        self.told_focus(old, new);
        self.hits.clear();
        self.lay_out();
        if self.ui.get_finding() {
            self.look();
        }
    }

    fn set_focus(&mut self, n: u32) {
        let old = self.focus();
        if old != n {
            let whole = self.tabs.get(self.tab).is_some_and(|t| t.whole);
            if whole {
                Timer::single_shot(Duration::ZERO, || {
                    with(App::lay_out);
                });
            }
            if let Some(t) = self.tabs.get_mut(self.tab) {
                t.focus = n;
            }
            self.told_focus(old, n);
            if self.ui.get_finding() {
                self.look();
            }
            wake_later();
        }
    }

    /// Programs that asked for it hear when they are in use.
    fn told_focus(&self, old: u32, new: u32) {
        for (n, s) in [(old, "\x1b[O"), (new, "\x1b[I")] {
            if let Some(p) = self.panes.get(&n).filter(|_| self.active && old != new) {
                if lock(&p.pty.term).focus {
                    p.pty.send(s.as_bytes().to_vec());
                }
            }
        }
    }

    fn close_pane(&mut self, n: u32) {
        let Some(i) = self.tabs.iter().position(|t| t.root.all().contains(&n)) else { return };
        let Tab { root, focus, .. } = self.tabs.remove(i);
        self.panes.remove(&n);
        match root.without(n) {
            Some(root) => {
                let focus = if focus == n { root.all()[0] } else { focus };
                self.tabs.insert(i, Tab { root, focus, whole: false });
                self.go_to(self.tab);
            }
            None => self.tab_gone(i),
        }
    }

    fn close_tab(&mut self, i: usize) {
        if i < self.tabs.len() {
            for n in self.tabs.remove(i).root.all() {
                self.panes.remove(&n);
            }
            self.tab_gone(i);
        }
    }

    fn tab_gone(&mut self, i: usize) {
        if self.tabs.is_empty() {
            let _ = self.ui.hide();
            return;
        }
        let to = if i < self.tab { self.tab - 1 } else { self.tab };
        self.go_to(to);
    }

    /// Everything gets its place and size, and is drawn.
    fn lay_out(&mut self) {
        let (name, size, scale) = (crate::config::Config::load().mono_name().to_string(), self.size, self.scale());
        if self.made != (name.clone(), size, scale) {
            self.font = Font::new(&name, size * scale);
            self.made = (name, size, scale);
            self.panes.values_mut().for_each(|p| p.canvas.forget());
        }
        if self.area()[2] <= 0 || self.area()[3] <= 0 {
            return;
        }
        let (panes, bars) = self.placed();
        for (n, r) in &panes {
            let (w, h) = self.fits(*r);
            let (pw, ph) = (w * self.font.w, h * self.font.h);
            let Some(p) = self.panes.get_mut(n) else { continue };
            // (What is chosen and where it was scrolled to go along.)
            let (c, top) = (p.chosen, p.top);
            let mut places = [c.map_or((0, 0), |c| c.from), c.map_or((0, 0), |c| c.to), (top.unwrap_or(0), 0)];
            p.pty.resize(w, h, &mut places);
            if let Some(c) = &mut p.chosen {
                (c.from, c.to) = (places[0], places[1]);
            }
            p.top = top.map(|_| places[2].0);
            p.link = None;
            if (p.canvas.w, p.canvas.h) != (pw, ph) {
                p.canvas = Canvas::new(pw, ph);
            }
        }
        let s = self.scale();
        self.ui.set_bars(list(bars.iter().map(|b| TermBar { x: b.at[0] as f32 / s, y: b.at[1] as f32 / s, w: b.at[2] as f32 / s, h: b.at[3] as f32 / s, beside: b.beside }).collect()));
        self.bars = bars;
        // (What was found is elsewhere, too.)
        if !self.hits.is_empty() {
            let what = self.ui.get_needle().to_string();
            self.hits = self.pane().map(|p| select::find(&lock(&p.pty.term), &what)).unwrap_or_default();
            self.hit = self.hit.min(self.hits.len().saturating_sub(1));
        }
        // (Rows that stay keep their mouse areas: a button held over them isn't lost.)
        let rows: Vec<TermPane> = panes.iter().map(|(n, r)| self.row(*n, *r)).collect();
        while self.rows.row_count() > rows.len() {
            self.rows.remove(self.rows.row_count() - 1);
        }
        for (i, r) in rows.into_iter().enumerate() {
            if i < self.rows.row_count() { self.rows.set_row_data(i, r) } else { self.rows.push(r) }
        }
        self.show_names();
    }

    /// A pane for the window, drawn.
    fn row(&mut self, n: u32, r: Rect) -> TermPane {
        let (s, e) = (self.scale(), self.edge());
        let on = self.focus() == n;
        let active = on && self.active;
        let finding = on && self.ui.get_finding();
        let mut row = TermPane { id: n as i32, x: r[0] as f32 / s, y: r[1] as f32 / s, w: r[2] as f32 / s, h: r[3] as f32 / s, inner_x: e as f32 / s, inner_y: e as f32 / s, on, ..TermPane::default() };
        let Some(p) = self.panes.get_mut(&n) else { return row };
        p.pty.seen();
        let t = lock(&p.pty.term);
        if t.alt != p.was_alt {
            (p.was_alt, p.top, p.chosen, p.link) = (t.alt, None, None, None);
        }
        let past = t.past();
        let top = p.top.map_or(past, |a| a.saturating_sub(t.dropped).min(past));
        if top == past {
            p.top = None;
        }
        let range = p.chosen.map(|c| c.range(&t)).filter(|r| r.0 < r.1);
        let (hits, hit, link, base) = (&self.hits, self.hit, &p.link, t.dropped);
        // Those on the screen only.
        let (first, last) = (base + top, base + top + t.h);
        let near: Vec<(usize, &(select::At, select::At))> = if finding { hits.iter().enumerate().filter(|(_, h)| h.1 .0 >= first && h.0 .0 < last).collect() } else { Vec::new() };
        let view = View {
            top,
            chosen: &|l, x| range.is_some_and(|(a, b)| (l + base, x) >= a && (l + base, x) < b),
            found: &|l, x| near.iter().find(|(_, h)| (l + base, x) >= h.0 && (l + base, x) <= h.1).map_or(0, |(i, _)| if *i == hit { 2 } else { 1 }),
            link: &|l, x| link.as_ref().is_some_and(|k| (l + base, x) >= k.1 && (l + base, x) <= k.2),
            active,
        };
        p.canvas.draw(&t, &self.font, p.colours.as_ref().unwrap_or(&self.colours), &view);
        row.picture = p.canvas.image();
        row.inner_w = p.canvas.w as f32 / s;
        row.inner_h = p.canvas.h as f32 / s;
        row.hand = p.link.is_some();
        if let Some(b) = p.colours.as_ref().map(|c| c.bg) {
            row.paper = slint::Color::from_rgb_u8((b >> 16) as u8, (b >> 8) as u8, b as u8);
        }
        if past > 0 {
            row.bar_at = top as f32 / past as f32;
            row.bar_long = t.h as f32 / t.len() as f32;
        }
        row
    }

    fn frame(&mut self) {
        (self.due, self.drawn) = (false, Instant::now());
        // ---- programs that ended
        let ended: Vec<(u32, u32)> = self.panes.iter().filter(|(_, p)| !p.held).filter_map(|(n, p)| Some((*n, p.pty.ended()?))).collect();
        for (n, code) in ended {
            let Some(p) = self.panes.get_mut(&n) else { continue };
            if p.shell.hold || code != 0 && p.started.elapsed() < Duration::from_secs(3) {
                p.held = true;
                let said = if code == 0 { tr("Ended. Enter closes it.").to_string() } else { trf("Ended with error {}. Enter closes it.", &[&format!("{code:#x}")]) };
                lock(&p.pty.term).feed(format!("\x1b[0m\r\n\x1b[7m {said} \x1b[0m\x1b[?25l").as_bytes());
            } else {
                self.close_pane(n);
            }
        }
        if self.tabs.is_empty() {
            return;
        }
        if self.scale() != self.made.2 {
            self.lay_out();
            return;
        }
        let (panes, _) = self.placed();
        let here: Vec<u32> = panes.iter().map(|p| p.0).collect();
        for (i, (n, r)) in panes.into_iter().enumerate() {
            if i < self.rows.row_count() {
                let row = self.row(n, r);
                // (Nothing new to see: the window isn't drawn again.)
                if self.rows.row_data(i).as_ref() != Some(&row) {
                    self.rows.set_row_data(i, row);
                }
            }
        }
        // Those that aren't seen: nothing to draw, but what comes next is told again.
        let mut rang = false;
        for (n, p) in &self.panes {
            if !here.contains(n) {
                p.pty.seen();
            }
            rang |= std::mem::take(&mut lock(&p.pty.term).bell);
        }
        if rang && !self.active && self.hwnd != 0 {
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::FlashWindow(self.hwnd as _, 1) };
        }
        self.show_names();
    }

    fn show_names(&mut self) {
        let names: Vec<SharedString> = self
            .tabs
            .iter()
            .map(|t| {
                let Some(p) = self.panes.get(&t.focus) else { return SharedString::default() };
                let said = lock(&p.pty.term).title.trim().to_string();
                // (Windows names it after the program's file until it says something itself.)
                let file = said.is_empty() || said.to_lowercase().ends_with(".exe");
                if file { p.shell.name.as_str().into() } else { said.into() }
            })
            .collect();
        let title = names.get(self.tab).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| tr("Terminal").into());
        if self.ui.get_window_title() != title && self.hwnd != 0 {
            self.ui.set_window_title(title);
        }
        crate::ui::sync_rows(&self.names, names);
        if self.ui.get_tab() != self.tab as i32 {
            self.ui.set_tab(self.tab as i32);
        }
    }

    /// The window is in use again: were its settings changed meanwhile?
    fn read_again(&mut self) {
        let t = prefs::changed();
        if t != self.read {
            self.read = t;
            self.shells = shells::all();
            self.restyle();
        }
    }

    fn restyle(&mut self) {
        let cfg = crate::config::Config::load();
        (self.prefs, self.schemes) = (Prefs::load(), prefs::schemes());
        let c = self.scheme(&self.prefs.schemes[cfg.dark as usize]).unwrap_or_else(|| Colours::new(&cfg.palette()));
        if c != self.colours {
            self.colours = c;
            self.panes.values_mut().for_each(|p| p.canvas.forget());
        }
        let b = self.colours.bg;
        self.ui.set_paper(slint::Color::from_rgb_u8((b >> 16) as u8, (b >> 8) as u8, b as u8));
        self.lay_out();
    }

    fn zoom(&mut self, by: i32) {
        self.size = if by == 0 { crate::config::Config::default().term_size } else { (self.size + by as f32).clamp(8.0, 48.0) };
        let mut c = crate::config::Config::load();
        c.term_size = self.size;
        c.save();
        self.lay_out();
    }

    // ------------------------------------------------------------ keys

    fn run(&mut self, d: Do) {
        let n = self.tabs.len().max(1);
        match d {
            Do::Copy => self.copy(),
            Do::Paste => self.paste(),
            Do::All => self.all(),
            Do::Find => self.open_find(),
            Do::Right => self.split(true),
            Do::Down => self.split(false),
            Do::Tab => drop(self.add_tab(None, None)),
            Do::Window => self.window(),
            Do::Close => self.close_pane(self.focus()),
            Do::Larger => self.zoom(1),
            Do::Smaller => self.zoom(-1),
            Do::Usual => self.zoom(0),
            Do::Next => self.go_to((self.tab + 1) % n),
            Do::Previous => self.go_to((self.tab + n - 1) % n),
            Do::Go(x, y) => {
                // (Also from the only one shown: then the next one is.)
                let Some(t) = self.tabs.get(self.tab) else { return };
                let all = t.root.place(self.area(), self.gap()).0;
                if let Some(n) = split::next_to(&all, self.focus(), x, y) {
                    self.set_focus(n);
                }
            }
            Do::Shift(by) => {
                let to = self.tab as i32 + by;
                if to >= 0 && (to as usize) < self.tabs.len() {
                    self.tabs.swap(self.tab, to as usize);
                    self.tab = to as usize;
                    self.show_names();
                }
            }
            Do::Page(by) => {
                let page = self.pane().map_or(1, |p| lock(&p.pty.term).h as i32 - 1).max(1);
                self.scroll(self.focus(), by * page);
            }
            Do::Whole => {
                if let Some(t) = self.tabs.get_mut(self.tab) {
                    t.whole = !t.whole && t.root.all().len() > 1;
                }
                self.lay_out();
            }
            Do::Full => {
                if self.hwnd != 0 {
                    crate::shell::win::toggle_full_screen(self.hwnd);
                }
            }
        }
    }

    fn key(&mut self, text: &str, m: Mods) {
        use slint::platform::Key;
        let c = text.chars().next().unwrap_or_default();
        let is = |k: Key| char::from(k) == c;
        let low = c.to_lowercase().next().unwrap_or(c);
        // (AltGr comes as Ctrl and Alt together: that is a letter.)
        if !(m.ctrl && m.alt && !is(Key::LeftArrow) && !c.is_control() && !('\u{f700}'..='\u{f8ff}').contains(&c)) {
            if let Some(d) = prefs::chord(text, m.ctrl, m.shift, m.alt).and_then(|k| self.prefs.does(k)) {
                return self.run(d);
            }
        }
        if m.ctrl && !m.alt && !m.shift && ('1'..='9').contains(&c) {
            let i = c as usize - '1' as usize;
            if i < self.tabs.len() {
                return self.go_to(i);
            }
        }
        let Some(p) = self.pane() else { return };
        if p.held {
            if is(Key::Return) || is(Key::Escape) {
                self.close_pane(self.focus());
            }
            return;
        }
        // (A letter that only AltGr writes isn't "Alt and that letter".)
        let m = if m.alt && !m.ctrl && !c.is_ascii() && !('\u{f700}'..='\u{f8ff}').contains(&c) { Mods { alt: false, ..m } } else { m };
        // Ctrl+C copies what is chosen, and only then; else it stops the program.
        if m.ctrl && !m.alt && !m.shift && low == 'c' && p.chosen.is_some() {
            return self.copy();
        }
        let app = lock(&p.pty.term).app_keys;
        if let Some(b) = keys::bytes(text, m, app) {
            p.pty.send(b);
            if p.top.take().is_some() | p.chosen.take().is_some() {
                wake_later();
            }
        }
    }

    fn copy(&mut self) {
        let Some(p) = self.pane() else { return };
        let Some(c) = p.chosen.take() else { return };
        let s = c.text(&lock(&p.pty.term));
        if !s.is_empty() {
            crate::shellops::set_text(&s);
        }
        wake_later();
    }

    fn paste(&mut self) {
        let Some(s) = crate::shellops::get_text().filter(|s| !s.is_empty()) else { return };
        let Some(p) = self.pane().filter(|p| !p.held) else { return };
        let brackets = lock(&p.pty.term).bracketed;
        p.pty.send(keys::pasted(&s, brackets));
        (p.top, p.chosen) = (None, None);
        wake_later();
    }

    fn all(&mut self) {
        let Some(p) = self.pane() else { return };
        let t = lock(&p.pty.term);
        p.chosen = Some(Chosen { from: (t.dropped, 0), to: (t.dropped + t.past() + t.cursor().1, t.w), by: By::Sign });
        drop(t);
        wake_later();
    }

    fn window(&mut self) {
        let f = self.folder();
        spawn(f.as_deref());
    }

    // ------------------------------------------------------------ the mouse

    fn scroll(&mut self, n: u32, by: i32) {
        let Some(p) = self.panes.get_mut(&n) else { return };
        let t = lock(&p.pty.term);
        let past = t.past();
        let now = p.top.map_or(past, |a| a.saturating_sub(t.dropped).min(past));
        let to = (now as i64 + by as i64).clamp(0, past as i64) as usize;
        p.top = (to < past).then_some(to + t.dropped);
        drop(t);
        if to != now {
            wake_later();
        }
    }

    fn scroll_to(&mut self, n: u32, part: f32) {
        let Some(p) = self.panes.get_mut(&n) else { return };
        let t = lock(&p.pty.term);
        let to = (t.past() as f32 * part.clamp(0.0, 1.0)).round() as usize;
        p.top = (to < t.past()).then_some(to + t.dropped);
        drop(t);
        wake_later();
    }

    fn wheel(&mut self, n: u32, dy: f32, x: f32, y: f32, m: Mods) {
        if m.ctrl {
            return self.zoom(if dy > 0.0 { 1 } else { -1 });
        }
        let cell = (self.font.w as f32 / self.scale(), self.font.h as f32 / self.scale());
        let Some(p) = self.panes.get_mut(&n) else { return };
        // A notch is three lines.
        p.rest += dy / 20.0;
        let lines = p.rest.trunc();
        p.rest -= lines;
        if lines == 0.0 {
            return;
        }
        let up = lines > 0.0;
        let t = lock(&p.pty.term);
        let (cx, cy) = (((x / cell.0).max(0.0) as usize).min(t.w - 1), ((y / cell.1).max(0.0) as usize).min(t.h - 1));
        let did = if up { Did::WheelUp } else { Did::WheelDown };
        let out = (!m.shift).then(|| keys::mouse(did, 0, cx, cy, m, t.mouse, t.sgr_mouse)).flatten();
        if let Some(b) = out {
            drop(t);
            p.pty.send(b.repeat((lines.abs() as usize / 3).max(1)));
        } else if t.alt {
            // A full-screen program that knows no mouse: as if with the arrows.
            let b = match (t.app_keys, up) {
                (true, true) => "\x1bOA",
                (true, false) => "\x1bOB",
                (false, true) => "\x1b[A",
                (false, false) => "\x1b[B",
            };
            drop(t);
            p.pty.send(b.repeat(lines.abs() as usize).into_bytes());
        } else {
            drop(t);
            self.scroll(n, -lines as i32);
        }
    }

    /// True: the menu is wanted.
    fn mouse(&mut self, n: u32, kind: i32, button: i32, x: f32, y: f32, m: Mods) -> bool {
        let cell = (self.font.w as f32 / self.scale(), self.font.h as f32 / self.scale());
        if kind == 0 {
            self.ui.invoke_focus_text();
            self.set_focus(n);
        }
        let Some(p) = self.panes.get_mut(&n) else { return false };
        let t = lock(&p.pty.term);
        let (cx, cy) = (((x / cell.0).max(0.0) as usize).min(t.w - 1), ((y / cell.1).max(0.0) as usize).min(t.h - 1));
        // ---- a program that wants the mouse (Shift keeps it from it)
        let wants = t.mouse != vt::Mouse::Nothing && !m.shift && !p.drags;
        if wants || p.told.is_some() && kind != 0 {
            let did = match kind {
                0 => Did::Down,
                1 => Did::Up,
                _ if p.told.is_some() => Did::Drag,
                _ => Did::Move,
            };
            let b = if kind == 2 { p.told.unwrap_or(3) } else { button.clamp(0, 3) as u8 };
            if kind == 2 && p.last_cell == (cx, cy) {
                return false;
            }
            p.last_cell = (cx, cy);
            let out = keys::mouse(did, b, cx, cy, m, t.mouse, t.sgr_mouse);
            drop(t);
            match kind {
                0 => p.told = Some(b),
                1 => p.told = None,
                _ => {}
            }
            p.pty.send(out.unwrap_or_default());
            return false;
        }
        let past = t.past();
        let top = p.top.map_or(past, |a| a.saturating_sub(t.dropped).min(past));
        let at = (t.dropped + top + cy, cx);
        // Between two signs: what is chosen ends there.
        let edge = (at.0, ((x / cell.0).max(0.0).round() as usize).min(t.w));
        match (kind, button) {
            (0, 0) => {
                let link = if m.ctrl { select::link(&t, at) } else { None };
                drop(t);
                if let Some((url, ..)) = link {
                    crate::shell::win::shell_open(&url);
                    return false;
                }
                let again = p.press.0.elapsed() < Duration::from_millis(450) && p.press.1 == at;
                let times = if again { p.press.2 % 3 + 1 } else { 1 };
                p.press = (Instant::now(), at, times);
                p.drags = true;
                p.chosen = match (times, p.chosen) {
                    (1, Some(c)) if m.shift => Some(Chosen { to: edge, ..c }),
                    (1, _) => Some(Chosen { from: edge, to: edge, by: By::Sign }),
                    (n, _) => Some(Chosen { from: at, to: at, by: if n == 2 { By::Word } else { By::Line } }),
                };
                wake_later();
            }
            (0, 1) => {
                drop(t);
                self.paste();
            }
            (0, 2) => return true,
            (1, 0) => {
                p.drags = false;
                // (A click chooses nothing.)
                p.chosen = p.chosen.filter(|c| {
                    let (a, b) = c.range(&t);
                    a < b
                });
            }
            (2, _) if p.drags => {
                // Beyond the edge: on with it.
                let by = if y < 0.0 { -1 } else if y > t.h as f32 * cell.1 { 1 } else { 0 };
                let to = match p.chosen.map(|c| c.by) {
                    Some(By::Sign) | None => edge,
                    _ => at,
                };
                if let Some(c) = p.chosen.as_mut().filter(|c| c.to != to) {
                    c.to = to;
                    wake_later();
                }
                drop(t);
                if by != 0 {
                    self.scroll(n, by);
                }
            }
            (2, _) => {
                let link = if m.ctrl { select::link(&t, at) } else { None };
                if p.link != link {
                    p.link = link;
                    wake_later();
                }
            }
            _ => {}
        }
        false
    }

    // ------------------------------------------------------------ finding

    fn open_find(&mut self) {
        self.ui.set_finding(true);
        // What is chosen is looked for.
        if let Some(p) = self.pane() {
            let s = p.chosen.map(|c| c.text(&lock(&p.pty.term))).filter(|s| !s.is_empty() && !s.contains('\n'));
            if let Some(s) = s {
                self.ui.set_needle(s.into());
            }
        }
        self.ui.invoke_focus_find();
        self.look();
    }

    fn look(&mut self) {
        let what = self.ui.get_needle().to_string();
        self.hits = self.pane().map(|p| select::find(&lock(&p.pty.term), &what)).unwrap_or_default();
        self.hit = self.hits.len().saturating_sub(1);
        self.show_hit();
    }

    fn find_next(&mut self, older: bool) {
        // (There may be more by now.)
        let what = self.ui.get_needle().to_string();
        let old = self.hits.get(self.hit).copied();
        self.hits = self.pane().map(|p| select::find(&lock(&p.pty.term), &what)).unwrap_or_default();
        let n = self.hits.len();
        if n > 0 {
            let now = old.and_then(|o| self.hits.iter().position(|h| *h == o)).unwrap_or(n - 1);
            self.hit = if older { (now + n - 1) % n } else { (now + 1) % n };
        }
        self.show_hit();
    }

    fn show_hit(&mut self) {
        let n = self.hits.len();
        let said = if self.ui.get_needle().is_empty() { String::new() } else if n == 0 { tr("Nothing found").into() } else { trf("{} of {}", &[&(self.hit + 1), &n]) };
        self.ui.set_found(said.into());
        if let (Some(h), Some(p)) = (self.hits.get(self.hit).copied(), self.pane()) {
            let t = lock(&p.pty.term);
            let past = t.past();
            let top = p.top.map_or(past, |a| a.saturating_sub(t.dropped).min(past));
            let line = h.0 .0.saturating_sub(t.dropped);
            if line < top || line >= top + t.h {
                let to = line.saturating_sub(t.h / 2).min(past);
                p.top = (to < past).then_some(to + t.dropped);
            }
        }
        wake_later();
    }

    fn close_find(&mut self) {
        self.ui.set_finding(false);
        self.hits.clear();
        self.ui.invoke_focus_text();
        wake_later();
    }

    // ------------------------------------------------------------ the menu

    fn entries(&mut self, at: Option<String>) -> Vec<Entry<Act>> {
        let usual = self.usual();
        let several = self.panes.len() > 1;
        let chosen = self.pane().is_some_and(|p| p.chosen.is_some());
        let prefs = self.prefs.clone();
        let keys = |d: Do| prefs.shown(d);
        let mut v = Vec::new();
        if let Some(l) = at {
            v.extend([item(tr("Open link"), "Ctrl+Click", Act::Link(l)), Entry::Line]);
        }
        if chosen {
            v.push(item(tr("Copy"), &keys(Do::Copy), Act::Copy));
        }
        v.push(item(tr("Paste"), &keys(Do::Paste), Act::Paste));
        v.push(item(tr("Select All"), &keys(Do::All), Act::All));
        v.push(item(tr("Find…"), &keys(Do::Find), Act::Find));
        v.push(Entry::Line);
        v.push(item(tr("Split to the right"), &keys(Do::Right), Act::Split(true)));
        v.push(item(tr("Split downwards"), &keys(Do::Down), Act::Split(false)));
        if several {
            v.push(item(tr("Only this pane, or all of them"), &keys(Do::Whole), Act::Whole));
            v.push(item(tr("Close"), &keys(Do::Close), Act::ClosePane));
        }
        v.push(Entry::Line);
        v.push(item(tr("New tab"), &keys(Do::Tab), Act::Tab(None)));
        if self.shells.len() > 1 {
            v.push(Entry::Sub(tr("New tab with").into(), self.shells.iter().map(|s| item(&s.name, "", Act::Tab(Some(s.clone())))).collect()));
            v.push(Entry::Sub(tr("Usually start").into(), self.shells.iter().map(|s| check(&s.name, "", *s == usual, Act::Usual(if s.own { format!("profile:{}", s.name) } else { s.command.clone() }))).collect()));
        }
        v.push(item(tr("New window"), &keys(Do::Window), Act::Window));
        v.push(Entry::Line);
        {
            let dark = crate::config::Config::load().dark as usize;
            let now = self.prefs.schemes[dark].clone();
            let mut all = vec![check(tr("Of the theme"), "", now.is_empty(), Act::Scheme(dark, String::new()))];
            all.extend(self.schemes.iter().map(|s| check(&s.name, "", s.name == now, Act::Scheme(dark, s.name.clone()))));
            v.push(Entry::Sub(tr("Colours").into(), all));
        }
        v.push(item(tr("Larger text"), &keys(Do::Larger), Act::Zoom(1)));
        v.push(item(tr("Smaller text"), &keys(Do::Smaller), Act::Zoom(-1)));
        v.push(item(tr("Clear the history"), "", Act::Forget));
        v.push(Entry::Line);
        v.push(item(tr("Profiles, colours and keys…"), "", Act::Settings));
        v
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::Copy => self.copy(),
            Act::Paste => self.paste(),
            Act::All => self.all(),
            Act::Find => self.open_find(),
            Act::Split(beside) => self.split(beside),
            Act::Tab(s) => {
                self.add_tab(s, None);
            }
            Act::Window => self.window(),
            Act::ClosePane => self.close_pane(self.focus()),
            Act::Zoom(by) => self.zoom(by),
            Act::Link(l) => crate::shell::win::shell_open(&l),
            Act::Usual(s) => {
                let mut c = crate::config::Config::load();
                c.term_shell = s;
                c.save();
            }
            Act::Whole => self.run(Do::Whole),
            Act::Scheme(dark, name) => {
                Prefs::change(|p| p.schemes[dark] = name);
                self.restyle();
            }
            Act::Settings => {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).args(["--settings", "terminal"]).spawn();
                }
            }
            Act::Forget => {
                if let Some(p) = self.pane() {
                    lock(&p.pty.term).forget();
                    (p.top, p.chosen) = (None, None);
                }
                wake_later();
            }
        }
    }
}

/// (From within the app: it is in use until that is over.)
fn wake_later() {
    Timer::single_shot(Duration::ZERO, wake);
}

/// The menu at the mouse. Nothing may be in use while it is open.
fn menu(link: Option<String>) {
    Timer::single_shot(Duration::from_millis(10), move || {
        let Some((h, entries)) = with(|a| (a.hwnd, a.entries(link))) else { return };
        if let Some(act) = crate::popup::show(h, entries) {
            with(|a| a.act(act));
        }
    });
}

fn mods(ctrl: bool, shift: bool, alt: bool) -> Mods {
    Mods { shift, ctrl, alt }
}

pub fn run(folder: Option<PathBuf>, command: Option<String>) -> Result<(), slint::PlatformError> {
    // The Command Prompt says with each prompt where it is (a new tab begins there).
    if std::env::var_os("PROMPT").is_none_or(|p| p == "$P$G") {
        std::env::set_var("PROMPT", "$E]9;9;$P$E\\$P$G");
    }
    let ui = Terminal::new()?;
    ui.set_texts(TermText {
        new_tab: tr("New tab").into(),
        close_tab: tr("Close tab").into(),
        split: tr("Split to the right").into(),
        find: tr("Find…").into(),
        menu: tr("More").into(),
        find_hint: tr("Find").into(),
    });
    let cfg = crate::config::Config::load();
    let (rows, names) = (Rc::new(VecModel::<TermPane>::default()), Rc::new(VecModel::<SharedString>::default()));
    ui.set_panes(ModelRc::from(rows.clone()));
    ui.set_tabs(ModelRc::from(names.clone()));
    let title = tr("Terminal");
    ui.set_window_title(title.into());
    let app = Rc::new(RefCell::new(App {
        ui: ui.clone_strong(),
        hwnd: 0,
        tabs: Vec::new(),
        tab: 0,
        panes: HashMap::new(),
        next: 0,
        shells: shells::all(),
        prefs: Prefs::load(),
        read: prefs::changed(),
        schemes: prefs::schemes(),
        font: Font::new(cfg.mono_name(), cfg.term_size),
        made: (cfg.mono_name().to_string(), cfg.term_size, 1.0),
        size: cfg.term_size,
        colours: Colours::new(&cfg.palette()),
        active: true,
        rows,
        bars: Vec::new(),
        names,
        hits: Vec::new(),
        hit: 0,
        drawn: Instant::now(),
        due: false,
    }));
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));

    // (Slint calls some of these while the app changes something: then a moment later.)
    fn soon(f: impl FnOnce(&mut App) + 'static) {
        Timer::single_shot(Duration::ZERO, move || {
            with(f);
        });
    }
    ui.on_resized(|| soon(App::lay_out));
    ui.on_restyled(|| soon(App::restyle));
    ui.on_focused(|on| {
        soon(move |a| {
            // (The keys went to the search field: the window is still in use.)
            let on = on || a.ui.get_finding() && a.hwnd == crate::shell::win::foreground();
            if a.active != on {
                let n = a.focus();
                a.active = true;
                if on { a.told_focus(0, n) } else { a.told_focus(n, 0) }
                a.active = on;
                if on {
                    a.read_again();
                }
                wake_later();
            }
        })
    });
    ui.on_key(|t, c, s, al| {
        with(|a| a.key(&t, mods(c, s, al)));
    });
    ui.on_mouse(|n, kind, button, x, y, c, s, al| {
        let wanted = with(|a| {
            let m = mods(c, s, al);
            a.mouse(n as u32, kind, button, x, y, m).then(|| {
                let cell = (a.font.w as f32 / a.scale(), a.font.h as f32 / a.scale());
                let p = a.panes.get(&(n as u32))?;
                let t = lock(&p.pty.term);
                let top = p.top.unwrap_or(t.dropped + t.past());
                select::link(&t, (top + (y / cell.1).max(0.0) as usize, (x / cell.0).max(0.0) as usize)).map(|l| l.0)
            })
        });
        if let Some(Some(link)) = wanted {
            menu(link);
        }
    });
    ui.on_wheel(|n, dy, x, y, c, s, al| {
        with(|a| a.wheel(n as u32, dy, x, y, mods(c, s, al)));
    });
    ui.on_scrolled(|n, to| {
        with(|a| a.scroll_to(n as u32, to));
    });
    ui.on_bar_moved(|i, x, y| {
        soon(move |a| {
            let s = a.scale();
            let Some(b) = a.bars.get(i as usize).cloned() else { return };
            let part = if b.beside { (x * s - b.of[0] as f32) / b.of[2] as f32 } else { (y * s - b.of[1] as f32) / b.of[3] as f32 };
            if let Some(t) = a.tabs.get_mut(a.tab) {
                t.root.set_part(&b.way, part);
            }
            a.lay_out();
        })
    });
    ui.on_tab_picked(|i| soon(move |a| a.go_to(i as usize)));
    ui.on_tab_closed(|i| soon(move |a| a.close_tab(i as usize)));
    ui.on_tab_added(|| {
        soon(|a| {
            a.add_tab(None, None);
        })
    });
    ui.on_split(|| soon(|a| a.split(true)));
    ui.on_menu(|| menu(None));
    ui.on_find_changed(|| soon(App::look));
    ui.on_find_next(|older| soon(move |a| a.find_next(older)));
    ui.on_find_closed(|| soon(App::close_find));

    ui.window().set_size(slint::LogicalSize::new(820.0, 560.0));
    crate::ui::centre(ui.window(), 820.0, 560.0);
    crate::glass::dress(&ui);
    ui.show()?;
    {
        let mut a = app.borrow_mut();
        a.restyle();
        let shell = command.map(|c| Shell::new(c.split_whitespace().next().unwrap_or("").trim_matches('"').rsplit('\\').next().unwrap_or(""), &c));
        if !a.add_tab(shell, folder) && !a.add_tab(Some(Shell::new(tr("Command Prompt"), "cmd.exe")), None) {
            return Ok(());
        }
    }
    crate::ui::own_title_bar(&ui, title);
    find_window(title, 0);
    ui.invoke_focus_text();
    let end = slint::run_event_loop();
    APP.with(|a| a.borrow_mut().take());
    // The programs are told to end; they get a moment for it.
    drop((app, ui));
    std::thread::sleep(Duration::from_millis(400));
    end
}

/// Windows' number for the window; from then on its title may change.
fn find_window(title: &'static str, tries: u32) {
    Timer::single_shot(Duration::from_millis(120), move || match crate::ui::own_window(title) {
        Some(h) => {
            with(|a| a.hwnd = h);
            wake();
        }
        None if tries < 40 => find_window(title, tries + 1),
        None => {}
    });
}

/// Another window.
pub fn spawn(folder: Option<&Path>) {
    if let Ok(exe) = std::env::current_exe() {
        let mut c = std::process::Command::new(exe);
        c.arg("--term");
        if let Some(f) = folder {
            c.arg("-d").arg(f);
        }
        let _ = c.spawn();
    }
}

/// What came after `--term`: the folder, the command.
pub fn asked(args: &[String]) -> (Option<PathBuf>, Option<String>) {
    let (folder, rest) = match args {
        [d, f, rest @ ..] if d == "-d" => (Some(PathBuf::from(f.trim_end_matches('"'))), rest),
        _ => (None, args),
    };
    (folder, (!rest.is_empty()).then(|| shells::joined(rest)))
}

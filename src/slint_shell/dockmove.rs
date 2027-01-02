//! What moves on the dock: icons that come, go and change places, those that
//! hop because their program starts or calls, and everything that is dragged
//! to it: apps from the library, files and programs from any window.

use super::{cosmic, slot_id, Slot, State, TaskItem};
use crate::shell::carry::Carry;
use crate::shell::startmenu::Launch;
use crate::shell::{own, pins, win};
use slint::{ComponentHandle, Model, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- starting and calling

/// What was started just now, and when.
static STARTED: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
/// Windows that call (they flash), since when.
static CALLS: Mutex<Vec<(isize, Instant)>> = Mutex::new(Vec::new());

/// So long does an icon hop for a program that shows no window.
const START: Duration = Duration::from_secs(8);
const HOPS: Duration = Duration::from_millis(2100);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn name_of(l: &Launch) -> String {
    match l {
        Launch::Path(p) => p.to_string_lossy().to_lowercase(),
        Launch::Cmd(c) => c.to_lowercase(),
    }
}

/// A program is being started.
pub fn started(l: &Launch) {
    let mut s = lock(&STARTED);
    let n = name_of(l);
    s.retain(|x| x.0 != n && x.1.elapsed() < START);
    s.push((n, Instant::now()));
    drop(s);
    win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
}

/// A window flashes: it wants to be looked at. (Said again and again while it does.)
pub fn calls(h: isize) {
    let mut c = lock(&CALLS);
    if !c.iter().any(|x| x.0 == h) {
        c.push((h, Instant::now()));
    }
}

/// A window came: whatever was started is there (who knows which of them it was).
pub fn window_came() {
    lock(&STARTED).retain(|x| x.1.elapsed() < Duration::from_millis(300));
}

/// How it is with an icon: 0 as usual, 1 its program starts, 2 a window calls (it hops), 3 it has called.
pub(super) fn mood(s: &State, slot: &Slot, front: isize) -> i32 {
    let windows = match slot {
        Slot::Pin { windows, .. } | Slot::App(windows) => windows,
    };
    let mut c = lock(&CALLS);
    c.retain(|x| x.0 != front && win::is_window(x.0));
    if let Some(since) = c.iter().filter(|x| windows.contains(&x.0)).map(|x| x.1.elapsed()).min() {
        return if since < HOPS { 2 } else { 3 };
    }
    drop(c);
    match slot {
        Slot::Pin { index, windows } if windows.is_empty() => {
            let n = s.pins.get(*index).map(|p| name_of(&p.target));
            lock(&STARTED).iter().any(|x| Some(&x.0) == n.as_ref() && x.1.elapsed() < START) as i32
        }
        _ => 0,
    }
}

/// Something hops: it has to be told when that is over.
pub fn lively() -> bool {
    lock(&STARTED).iter().any(|x| x.1.elapsed() < START + Duration::from_millis(500)) || lock(&CALLS).iter().any(|x| x.1.elapsed() < HOPS + Duration::from_millis(500))
}

// ---------------------------------------------------------------- the same icon in another place

/// What an icon is, whatever place it has and whether or not it has a window.
pub(super) fn key(s: &State, slot: &Slot) -> String {
    match slot {
        Slot::Pin { index, .. } => s.pins.get(*index).map_or_else(String::new, |p| format!("pin {}", name_of(&p.target))),
        Slot::App(w) => format!("window {}", w.first().copied().unwrap_or(0)),
    }
}

/// One step of turning the old list into the new one.
#[derive(Debug, PartialEq, Clone)]
pub enum Edit {
    Gone(usize),
    New(usize),
}

/// What is taken out and what is put in, one after the other, so that everything
/// else stays itself (and slides to its new place instead of being made anew).
pub fn edits(old: &[String], new: &[String]) -> Vec<Edit> {
    let (mut now, mut out) = (old.to_vec(), Vec::new());
    for (i, k) in new.iter().enumerate() {
        while now.get(i).is_some_and(|x| x != k && (!new[i..].contains(x) || now.get(i + 1) == Some(k))) {
            now.remove(i);
            out.push(Edit::Gone(i));
        }
        if now.get(i) != Some(k) {
            if let Some(was) = now[i.min(now.len())..].iter().position(|x| x == k) {
                now.remove(i + was);
                out.push(Edit::Gone(i + was));
            }
            now.insert(i, k.clone());
            out.push(Edit::New(i));
        }
    }
    while now.len() > new.len() {
        now.pop();
        out.push(Edit::Gone(now.len()));
    }
    out
}

/// The icons of a dock become these.
pub(super) fn show(model: &VecModel<TaskItem>, dock: Option<&cosmic::Dock>, old: &[String], new: &[String], items: Vec<TaskItem>) {
    if model.row_count() != old.len() {
        return model.set_vec(items);
    }
    let mut now = old.to_vec();
    for e in edits(old, new) {
        match e {
            Edit::Gone(i) => {
                let (item, was) = (model.remove(i), now.remove(i));
                // (Only what is really gone fades; the rest went elsewhere.)
                if let Some(d) = dock.filter(|_| !new.contains(&was)) {
                    d.ui.set_gone(item);
                    d.ui.set_gone_at(i as i32);
                    d.ui.invoke_vanish();
                }
            }
            Edit::New(i) => {
                now.insert(i, new[i].clone());
                model.insert(i, items[i].clone());
            }
        }
    }
    for (i, item) in items.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&item) {
            model.set_row_data(i, item);
        }
    }
}

// ---------------------------------------------------------------- carrying

struct Load {
    carry: Option<Carry>,
    /// Goes along with the pointer.
    timer: Timer,
    /// It may be put on the dock (it isn't from there).
    comes: bool,
}

thread_local! {
    static LOAD: RefCell<Option<Load>> = const { RefCell::new(None) };
}

fn state() -> Option<Rc<RefCell<State>>> {
    super::FOR_FOREGROUND.with(|w| w.borrow().upgrade())
}

/// The pointer has hold of this from now on.
pub fn pick_up(icon: &slint::Image, size: f32, comes: bool) {
    let scale = state().and_then(|s| s.try_borrow().ok()?.panels.first().map(|p| p.ui.window().scale_factor())).unwrap_or(1.0);
    let mut carry = Carry::new(icon, (size * scale).round() as i32);
    if let Some(c) = &mut carry {
        c.to(super::cursor(), 215);
    }
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(12), follow);
    LOAD.with(|l| *l.borrow_mut() = Some(Load { carry, timer, comes }));
}

fn follow() {
    let at = super::cursor();
    let comes = LOAD.with(|l| {
        let mut l = l.borrow_mut();
        let Some(l) = l.as_mut() else { return false };
        if let Some(c) = &mut l.carry {
            c.to(at, 215);
        }
        l.comes
    });
    if comes {
        if let Some(st) = state() {
            if let Ok(mut s) = st.try_borrow_mut() {
                let to = s.panels.first().and_then(|p| p.dock.as_ref()).and_then(|d| d.spot(at)).map(|p| p.between);
                room(&mut s, to);
            }
        }
    }
}

/// Let go: the place on the dock it was let go at.
pub fn put_down() -> Option<usize> {
    let was = LOAD.with(|l| l.borrow_mut().take());
    if let Some(w) = &was {
        w.timer.stop();
    }
    let st = state()?;
    let mut s = st.try_borrow_mut().ok()?;
    let to = s.panels.first().and_then(|p| p.dock.as_ref()).and_then(|d| d.spot(super::cursor())).map(|p| p.between);
    room(&mut s, None);
    to.filter(|_| was.is_some_and(|w| w.comes))
}

/// The icons of the first dock make room before this one (None: no more).
fn room(s: &mut State, to: Option<usize>) {
    let to = to.map_or(-1, |t| t as i32);
    let Some(d) = s.panels.first().and_then(|p| p.dock.as_ref()) else { return };
    if d.ui.get_coming() != to {
        d.ui.set_coming(to);
        cosmic::step(s);
    }
}

/// On the dock for good, in this place. One that is there already moves.
pub(super) fn pin(s: &mut State, pin: pins::Pin, to: usize) {
    let mut to = to.min(s.pins.len());
    if let Some(was) = s.pins.iter().position(|p| p.same_target(&pin.target)) {
        s.pins.remove(was);
        to -= (was < to) as usize;
    }
    s.pins.insert(to, pin);
    save(s);
}

fn save(s: &mut State) {
    pins::save(&s.pins);
    s.pins_loaded = false;
    win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
}

/// Pulled off the dock: it stays only as long as it has windows.
pub(super) fn unpin(s: &mut State, panel: usize, id: i32) {
    let slot = s.panels.get(panel).and_then(|p| p.slots.iter().find(|x| slot_id(x) == id).cloned());
    if let Some(Slot::Pin { index, .. }) = slot.filter(|_| panel == 0) {
        if index < s.pins.len() {
            s.pins.remove(index);
            save(s);
        }
    }
}

// ---------------------------------------------------------------- from other windows

/// A pin for a file, a program, a folder.
pub fn pin_for(p: &Path) -> pins::Pin {
    let whole = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
    let plain = p.extension().is_some_and(|e| ["exe", "lnk", "url", "appref-ms"].iter().any(|x| e.eq_ignore_ascii_case(x)));
    let name = if plain { p.file_stem().map_or(whole.clone(), |n| n.to_string_lossy().into_owned()) } else { whole };
    pins::Pin::new(name, Launch::Path(p.to_path_buf()))
}

fn is_program(p: &Path) -> bool {
    p.extension().is_some_and(|e| ["exe", "lnk", "url", "appref-ms", "bat", "cmd"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The program of an icon that files can be handed to.
fn opener(s: &State, task: usize) -> Option<std::process::Command> {
    let exe = match s.panels.first()?.slots.get(task)? {
        Slot::Pin { index, .. } => s.pins.get(*index)?.exe.clone()?,
        Slot::App(w) => s.win_exe.get(w.first()?)?.clone(),
    };
    // (Store apps and the like have no file that could be started.)
    let (p, me) = (PathBuf::from(&exe), std::env::current_exe().ok()?);
    if own::of_exe(&exe).is_some_and(|o| o.cmd == "delfin --edit") {
        let mut c = std::process::Command::new(me);
        c.arg("--edit");
        return Some(c);
    }
    let real = p.is_absolute() && !super::is_host(&p) && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    (real && !me.to_string_lossy().eq_ignore_ascii_case(&exe)).then(|| std::process::Command::new(p))
}

/// What a drop there would do.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Would {
    Nothing,
    Pin(usize),
    Open(usize),
}

/// Something that is dragged here: what it starts, and its name where it has one of its own.
#[derive(Clone, PartialEq, Debug)]
pub struct Given {
    what: Launch,
    name: Option<String>,
}

impl Given {
    fn file(p: impl Into<PathBuf>) -> Given {
        Given { what: Launch::Path(p.into()), name: None }
    }

    /// An entry of the folder of all apps, by its full name there. (One of the
    /// Store has no file; the others may have one or not.)
    fn app(full: &str, name: Option<String>) -> Option<Given> {
        const APPS: &str = "::{4234d49b-0245-4df3-b780-3893943456e1}\\";
        let id = full.get(..APPS.len()).filter(|s| s.eq_ignore_ascii_case(APPS)).map(|_| &full[APPS.len()..]).filter(|s| !s.is_empty())?;
        Some(Given { what: Launch::Path(format!("shell:AppsFolder\\{id}").into()), name })
    }

    /// A link; `title` is what the browser calls it.
    fn link(url: &str, title: Option<&str>) -> Option<Given> {
        let url = url.trim();
        let rest = ["https://", "http://"].iter().find_map(|s| url.get(..s.len()).filter(|u| u.eq_ignore_ascii_case(s)).map(|_| &url[s.len()..]))?;
        if url.len() > 2000 || url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"') {
            return None;
        }
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default().rsplit('@').next().unwrap_or_default();
        let host = host.strip_prefix("www.").unwrap_or(host);
        let title = title.map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty() && !t.contains("://"));
        (!host.is_empty()).then(|| Given { what: Launch::Cmd(format!("http{}://{rest}", if url.as_bytes()[4] == b':' { "" } else { "s" })), name: title.or(Some(host.into())) })
    }

    fn is_link(&self) -> bool {
        matches!(&self.what, Launch::Cmd(_))
    }

    /// It is put on the dock, not handed to another program.
    fn is_program(&self) -> bool {
        match &self.what {
            Launch::Path(p) => is_program(p) || p.to_string_lossy().starts_with("shell:"),
            Launch::Cmd(_) => false,
        }
    }

    fn pin(&self) -> pins::Pin {
        let mut pin = match &self.what {
            Launch::Path(p) => pin_for(p),
            l => pins::Pin::new(String::new(), l.clone()),
        };
        if let Some(n) = &self.name {
            pin.name = n.chars().filter(|c| !c.is_control()).take(80).collect();
        }
        pin
    }
}

fn would(s: &State, at: (i32, i32), what: &[Given]) -> Would {
    let Some(spot) = s.panels.first().and_then(|p| p.dock.as_ref()).and_then(|d| d.spot(at)).filter(|_| !what.is_empty()) else { return Would::Nothing };
    match spot.over {
        // On an icon: with that program. (A program itself is put on the dock.)
        Some(i) if !what.iter().any(Given::is_program) && opener(s, i).is_some_and(|c| !what[0].is_link() || crate::shell::tabs::has_tabs(&c.get_program().to_string_lossy())) => Would::Open(i),
        _ => Would::Pin(spot.between),
    }
}

mod ole {
    use super::*;
    use windows::core::{implement, w, Ref, Result as WinResult, PCWSTR};
    use windows::Win32::Foundation::{HWND, POINT, POINTL};
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IDataObject, CLSCTX_INPROC_SERVER, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    use windows::Win32::System::Ole::*;
    use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
    use windows::Win32::UI::Shell::{CLSID_DragDropHelper, IDropTargetHelper, IShellItemArray, SHCreateShellItemArrayFromDataObject, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY};
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    #[derive(Default)]
    struct Inner {
        what: Vec<Given>,
        helper: Option<IDropTargetHelper>,
        /// Over this icon since then: its window comes to the front.
        rests: Option<(usize, Instant, bool)>,
    }

    #[implement(IDropTarget)]
    struct Target {
        hwnd: HWND,
        state: RefCell<Inner>,
    }

    /// The bytes of one form of what is dragged.
    fn bytes(d: &IDataObject, format: u16) -> Option<Vec<u8>> {
        let f = FORMATETC { cfFormat: format, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        unsafe {
            let mut m = d.GetData(&f).ok()?;
            let out = (m.tymed == TYMED_HGLOBAL.0 as u32).then(|| {
                let h = m.u.hGlobal;
                let (p, n) = (GlobalLock(h) as *const u8, GlobalSize(h).min(1 << 20));
                let v = (!p.is_null()).then(|| std::slice::from_raw_parts(p, n).to_vec());
                let _ = GlobalUnlock(h);
                v
            });
            ReleaseStgMedium(&mut m);
            out.flatten()
        }
    }

    fn named(name: PCWSTR) -> u16 {
        unsafe { RegisterClipboardFormatW(name) as u16 }
    }

    pub fn wide_text(b: &[u8]) -> String {
        let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        String::from_utf16_lossy(&u)
    }

    pub fn plain_text(b: &[u8]) -> String {
        String::from_utf8_lossy(b.split(|c| *c == 0).next().unwrap_or_default()).into_owned()
    }

    /// A link out of a browser. Chrome and Edge say its name as that of the file
    /// it would become, Firefox in a form of its own ("address, new line, name").
    fn link(d: &IDataObject) -> Option<Given> {
        let moz = bytes(d, named(w!("text/x-moz-url"))).map(|b| wide_text(&b)).unwrap_or_default();
        let (moz_url, moz_name) = moz.split_once('\n').unwrap_or((&moz, ""));
        // (How many, then for each 72 bytes of other things and the name.)
        let file = bytes(d, named(w!("FileGroupDescriptorW"))).filter(|b| b.len() > 76).map(|b| wide_text(&b[76..b.len().min(76 + 520)]));
        let file = file.as_deref().and_then(|f| f.strip_suffix(".url").or(f.strip_suffix(".URL")));
        let title = Some(moz_name).filter(|n| !n.trim().is_empty()).or(file);
        let wide = bytes(d, named(w!("UniformResourceLocatorW"))).map(|b| wide_text(&b));
        let url = wide.or_else(|| bytes(d, named(w!("UniformResourceLocator"))).map(|b| plain_text(&b))).or_else(|| (!moz_url.is_empty()).then(|| moz_url.to_string()));
        // (Chosen text that is an address, too.)
        let url = url.or_else(|| bytes(d, CF_UNICODETEXT.0).map(|b| wide_text(&b)))?;
        Given::link(&url, title)
    }

    pub fn given(d: &IDataObject) -> Vec<Given> {
        let mut all = items(d);
        if all.is_empty() {
            all = files(d);
        }
        if all.is_empty() { link(d).into_iter().collect() } else { all }
    }

    /// The plain list of files, from programs that know nothing of the shell.
    fn files(d: &IDataObject) -> Vec<Given> {
        let Some(b) = bytes(d, CF_HDROP.0).filter(|b| b.len() > 20) else { return Vec::new() };
        // (Where the names begin; whether they have two bytes a sign.)
        let at = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
        if b[16] == 0 || at < 20 || at > b.len() {
            return Vec::new();
        }
        let u: Vec<u16> = b[at..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        u.split(|c| *c == 0).take_while(|n| !n.is_empty()).take(200).map(|n| Given::file(String::from_utf16_lossy(n))).collect()
    }

    fn items(d: &IDataObject) -> Vec<Given> {
        unsafe {
            let Ok(all) = SHCreateShellItemArrayFromDataObject::<_, IShellItemArray>(d) else { return Vec::new() };
            (0..all.GetCount().unwrap_or(0).min(200))
                .filter_map(|i| {
                    let item = all.GetItemAt(i).ok()?;
                    let name = |kind| {
                        let n = item.GetDisplayName(kind).ok()?;
                        let s = n.to_string().ok();
                        CoTaskMemFree(Some(n.0 as *const _));
                        s
                    };
                    // (An app has no file there, but a name in the shell.)
                    name(SIGDN_FILESYSPATH).map(Given::file).or_else(|| Given::app(&name(SIGDN_DESKTOPABSOLUTEPARSING)?, name(SIGDN_NORMALDISPLAY)))
                })
                .collect()
        }
    }

    /// Never "move": the one it comes from would delete it.
    fn effect(w: Would, offered: DROPEFFECT) -> DROPEFFECT {
        let wanted = match w {
            Would::Nothing => return DROPEFFECT_NONE,
            Would::Pin(_) => [DROPEFFECT_LINK, DROPEFFECT_COPY],
            Would::Open(_) => [DROPEFFECT_COPY, DROPEFFECT_LINK],
        };
        wanted.into_iter().find(|e| offered.0 & e.0 != 0).unwrap_or(DROPEFFECT_NONE)
    }

    impl Target {
        fn look(&self, at: &POINTL, offered: DROPEFFECT) -> DROPEFFECT {
            let mut inner = self.state.borrow_mut();
            let Some(st) = state() else { return DROPEFFECT_NONE };
            let Ok(mut s) = st.try_borrow_mut() else { return DROPEFFECT_NONE };
            let w = would(&s, (at.x, at.y), &inner.what);
            let e = effect(w, offered);
            let (to, on) = match w {
                _ if e == DROPEFFECT_NONE => (None, -1),
                Would::Pin(i) => (Some(i), -1),
                Would::Open(i) => (None, i as i32),
                Would::Nothing => (None, -1),
            };
            if let Some(d) = s.panels.first().and_then(|p| p.dock.as_ref()) {
                if d.ui.get_target() != on {
                    d.ui.set_target(on);
                }
            }
            room(&mut s, to);
            // ---- resting on a program that runs: its window comes, to drop it there
            let over = s.panels.first().and_then(|p| p.dock.as_ref()).and_then(|d| d.spot((at.x, at.y))).and_then(|p| p.over);
            match (over, &mut inner.rests) {
                (Some(i), Some((was, since, done))) if i == *was => {
                    if !*done && since.elapsed() > Duration::from_millis(900) {
                        *done = true;
                        if let Some(Slot::Pin { windows, .. } | Slot::App(windows)) = s.panels[0].slots.get(i) {
                            if let Some(&h) = windows.first() {
                                win::activate(h);
                            }
                        }
                    }
                }
                (Some(i), r) => *r = Some((i, Instant::now(), false)),
                (None, r) => *r = None,
            }
            e
        }

        fn over(&self) {
            if let Some(st) = state() {
                if let Ok(mut s) = st.try_borrow_mut() {
                    if let Some(d) = s.panels.first().and_then(|p| p.dock.as_ref()) {
                        d.ui.set_target(-1);
                    }
                    room(&mut s, None);
                }
            }
            self.state.borrow_mut().rests = None;
        }
    }

    impl IDropTarget_Impl for Target_Impl {
        fn DragEnter(&self, data: Ref<'_, IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> WinResult<()> {
            let d = data.cloned();
            {
                let mut i = self.state.borrow_mut();
                i.what = d.as_ref().map(given).unwrap_or_default();
                if i.helper.is_none() {
                    i.helper = unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok() };
                }
            }
            unsafe {
                *effect = self.look(pt, *effect);
                let h = self.state.borrow().helper.clone();
                if let (Some(h), Some(d)) = (h, d) {
                    let _ = h.DragEnter(self.hwnd, &d, &POINT { x: pt.x, y: pt.y }, *effect);
                }
            }
            Ok(())
        }

        fn DragOver(&self, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> WinResult<()> {
            unsafe {
                *effect = self.look(pt, *effect);
                let h = self.state.borrow().helper.clone();
                if let Some(h) = h {
                    let _ = h.DragOver(&POINT { x: pt.x, y: pt.y }, *effect);
                }
            }
            Ok(())
        }

        fn DragLeave(&self) -> WinResult<()> {
            self.over();
            let h = self.state.borrow().helper.clone();
            if let Some(h) = h {
                unsafe {
                    let _ = h.DragLeave();
                }
            }
            Ok(())
        }

        fn Drop(&self, data: Ref<'_, IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> WinResult<()> {
            let offered = unsafe { *effect };
            let what = std::mem::take(&mut self.state.borrow_mut().what);
            let done = state().and_then(|st| {
                let mut s = st.try_borrow_mut().ok()?;
                Some(dropped(&mut s, (pt.x, pt.y), what))
            });
            self.over();
            unsafe {
                *effect = done.map_or(DROPEFFECT_NONE, |w| self::effect(w, offered));
                let h = self.state.borrow().helper.clone();
                if let (Some(h), Some(d)) = (h, data.cloned()) {
                    let _ = h.Drop(&d, &POINT { x: pt.x, y: pt.y }, *effect);
                }
            }
            Ok(())
        }
    }

    /// The dock takes what is dragged onto it.
    pub fn register(h: isize) {
        let hwnd = HWND(h as _);
        unsafe {
            let _ = OleInitialize(None);
            let _ = RevokeDragDrop(hwnd);
            let t: IDropTarget = Target { hwnd, state: RefCell::new(Inner::default()) }.into();
            if let Err(e) = RegisterDragDrop(hwnd, &t) {
                crate::shell::shell_log(&format!("the dock takes no files: {e}"));
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::core::{BOOL, HRESULT};
        use windows::Win32::Foundation::{DV_E_FORMATETC, E_NOTIMPL, S_OK};
        use windows::Win32::System::Com::{IAdviseSink, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, STGMEDIUM, STGMEDIUM_0};
        use windows::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};

        /// What a browser drags, as far as it matters here.
        #[implement(IDataObject)]
        struct Fake(Vec<(u16, Vec<u8>)>);

        impl IDataObject_Impl for Fake_Impl {
            fn GetData(&self, f: *const FORMATETC) -> WinResult<STGMEDIUM> {
                let b = self.0.iter().find(|x| x.0 == unsafe { (*f).cfFormat }).ok_or(DV_E_FORMATETC)?;
                unsafe {
                    let h = GlobalAlloc(GMEM_MOVEABLE, b.1.len())?;
                    std::ptr::copy_nonoverlapping(b.1.as_ptr(), GlobalLock(h) as *mut u8, b.1.len());
                    let _ = GlobalUnlock(h);
                    Ok(STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: h }, pUnkForRelease: std::mem::ManuallyDrop::new(None) })
                }
            }
            fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> WinResult<()> {
                Err(E_NOTIMPL.into())
            }
            fn QueryGetData(&self, f: *const FORMATETC) -> HRESULT {
                if self.0.iter().any(|x| x.0 == unsafe { (*f).cfFormat }) { S_OK } else { DV_E_FORMATETC }
            }
            fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, _: *mut FORMATETC) -> HRESULT {
                E_NOTIMPL
            }
            fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> WinResult<()> {
                Err(E_NOTIMPL.into())
            }
            fn EnumFormatEtc(&self, _: u32) -> WinResult<IEnumFORMATETC> {
                Err(E_NOTIMPL.into())
            }
            fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<'_, IAdviseSink>) -> WinResult<u32> {
                Err(E_NOTIMPL.into())
            }
            fn DUnadvise(&self, _: u32) -> WinResult<()> {
                Err(E_NOTIMPL.into())
            }
            fn EnumDAdvise(&self) -> WinResult<IEnumSTATDATA> {
                Err(E_NOTIMPL.into())
            }
        }

        #[test]
        fn out_of_browsers() {
            let _ = unsafe { OleInitialize(None) };
            let wide = |s: &str| s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
            let of = |v: Vec<(u16, Vec<u8>)>| given(&IDataObject::from(Fake(v))).into_iter().map(|g| (g.pin().name, g.is_link())).collect::<Vec<_>>();
            let url = named(w!("UniformResourceLocatorW"));
            let mut file = vec![0u8; 76];
            file[0] = 1;
            file.extend(wide("Żółta strona.url"));
            file.resize(596, 0);
            // Chrome, Edge
            assert_eq!(of(vec![(url, wide("https://example.com/a")), (named(w!("FileGroupDescriptorW")), file), (CF_UNICODETEXT.0, wide("https://example.com/a"))]), [("Żółta strona".to_string(), true)]);
            // Firefox
            assert_eq!(of(vec![(named(w!("text/x-moz-url")), wide("https://example.com/b\nTytuł"))]), [("Tytuł".to_string(), true)]);
            assert_eq!(of(vec![(named(w!("UniformResourceLocator")), b"https://www.example.com\0".to_vec())]), [("example.com".to_string(), true)]);
            assert!(of(vec![(CF_UNICODETEXT.0, wide("some words"))]).is_empty() && of(vec![]).is_empty());
            // A file: that, not the address that comes along.
            let mut drop = vec![0u8; 20];
            (drop[0], drop[16]) = (20, 1);
            drop.extend(wide(r"C:\windows\win.ini").into_iter().chain([0, 0]));
            assert_eq!(of(vec![(CF_HDROP.0, drop), (url, wide("file:///C:/windows/win.ini"))]), [("win.ini".to_string(), false)]);
        }

        #[test]
        fn nothing_is_moved() {
            let all = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
            assert_eq!((effect(Would::Pin(0), all), effect(Would::Open(0), all)), (DROPEFFECT_LINK, DROPEFFECT_COPY));
            assert_eq!((effect(Would::Pin(0), DROPEFFECT_MOVE), effect(Would::Nothing, all)), (DROPEFFECT_NONE, DROPEFFECT_NONE));
        }
    }
}

pub use ole::register;

/// Files were dropped on the dock.
fn dropped(s: &mut State, at: (i32, i32), what: Vec<Given>) -> Would {
    let w = would(s, at, &what);
    match w {
        Would::Nothing => {}
        Would::Pin(to) => {
            // (A whole selection at once would fill the dock.)
            for (i, p) in what.iter().take(8).enumerate() {
                pin(s, p.pin(), to + i);
            }
        }
        Would::Open(i) => {
            if let Some(mut c) = opener(s, i) {
                let what = what.iter().map(|g| match &g.what {
                    Launch::Path(p) => p.as_os_str().to_owned(),
                    Launch::Cmd(c) => c.into(),
                });
                let _ = c.args(what).spawn();
            }
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(old: &str, new: &str) -> (Vec<Edit>, usize) {
        let k = |s: &str| s.chars().map(String::from).collect::<Vec<_>>();
        let (old, new) = (k(old), k(new));
        let e = edits(&old, &new);
        // Done one after the other, they must lead there.
        let mut now = old;
        for x in &e {
            match x {
                Edit::Gone(i) => drop(now.remove(*i)),
                Edit::New(i) => now.insert(*i, new[*i].clone()),
            }
        }
        assert_eq!(now, new);
        let n = e.len();
        (e, n)
    }

    #[test]
    fn as_few_as_it_takes() {
        assert_eq!(after("abc", "abc").1, 0);
        assert_eq!(after("abc", "abcd").0, [Edit::New(3)]);
        assert_eq!(after("abc", "xabc").0, [Edit::New(0)]);
        assert_eq!(after("abcd", "acd").0, [Edit::Gone(1)]);
        assert_eq!(after("abcd", "abc").0, [Edit::Gone(3)]);
        // One that is dragged elsewhere: out and in again, nothing else.
        assert_eq!(after("abcd", "bcda").1, 2);
        assert_eq!(after("abcd", "dabc").1, 2);
        assert_eq!(after("", "ab").1, 2);
        assert_eq!(after("ab", "").1, 2);
        after("abcdef", "fxcbya");
    }

    #[test]
    fn links_and_apps() {
        let l = |u: &str, t: Option<&str>| Given::link(u, t).map(|g| (g.pin().name, g.what));
        assert_eq!(l("HTTPS://www.Example.com/a?b=1", None), Some(("Example.com".into(), Launch::Cmd("https://www.Example.com/a?b=1".into()))));
        assert_eq!(l("http://a.pl", Some(" Moja\t strona ")).unwrap().0, "Moja strona");
        assert_eq!(l("https://a.pl/x", Some("https://a.pl/x")).unwrap().0, "a.pl", "an address is no name");
        for bad in ["file:///c:/x.exe", "javascript:alert(1)", "https://", "https://a b", "some text", "", "https://a\" --x", "żółć"] {
            assert_eq!(l(bad, None), None, "{bad}");
        }
        let a = |s: &str| Given::app(s, Some("Claude".into())).map(|g| g.what);
        assert_eq!(a(r"::{4234D49B-0245-4DF3-B780-3893943456E1}\Claude_pzs8!Claude"), Some(Launch::Path(r"shell:AppsFolder\Claude_pzs8!Claude".into())));
        assert_eq!(a(r"::{4234d49b-0245-4df3-b780-3893943456e1}\{6D809377}\Notepad++\notepad++.exe"), Some(Launch::Path(r"shell:AppsFolder\{6D809377}\Notepad++\notepad++.exe".into())));
        assert_eq!((a("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), a("")), (None, None));
        let g = Given::app(r"::{4234d49b-0245-4df3-b780-3893943456e1}\X!Y", Some("Claude".into())).unwrap();
        assert!(g.is_program() && g.pin().name == "Claude");
    }

    #[test]
    fn names_of_pins() {
        let n = |p: &str| pin_for(Path::new(p)).name;
        assert_eq!((n(r"C:\x\Gimp 3.exe").as_str(), n(r"C:\x\notes.v2.txt").as_str(), n(r"C:\").as_str()), ("Gimp 3", "notes.v2.txt", r"C:\"));
        assert!(is_program(Path::new("a.LNK")) && !is_program(Path::new("a.txt")));
    }
}

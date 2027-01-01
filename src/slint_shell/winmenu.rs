//! COSMIC's menu of a window: Alt+Space, a right click with the Windows key
//! held, or on a tab of a stack.

use super::{cosmic, vdesk, State};
use crate::i18n::tr;
use crate::popup::{check, item, Entry};
use crate::shell::{tiling, win};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongW, IsZoomed, PostMessageW, GWL_STYLE, SC_MOVE, SC_SIZE, WM_SYSCOMMAND, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_THICKFRAME};

#[derive(Clone, Copy)]
enum Act {
    Stack,
    Unstack,
    Minimize,
    Maximize,
    FullScreen,
    Float,
    /// All windows of its program, also later.
    NeverTile,
    Screenshot,
    Move,
    /// Windows' number of the edge.
    Resize(u32),
    Desk(usize),
    Sticky,
    Close,
    CloseAll,
}

/// `h`: 0 for the window in front. `pointer`: where the pointer is, not at the window's corner.
pub fn open(state: &Rc<RefCell<State>>, h: isize, pointer: bool) {
    let h = if h == 0 { win::foreground() } else { h };
    let (entries, owner) = {
        let Ok(s) = state.try_borrow() else { return };
        if h == 0 || win::pid_of(h) == s.own_pid || !win::task_windows(s.own_pid).iter().any(|w| w.hwnd == h) {
            return;
        }
        let Some(owner) = s.panels.first().map(|p| p.hwnd).filter(|o| *o != 0) else { return };
        (entries(&s, h), owner)
    };
    let at = (!pointer).then(|| tiling::visible(h)).map(|r| (r[0], r[1]));
    let picked = crate::popup::show_at(owner, entries, at);
    // (The menu took the keyboard.)
    win::switch_to(h);
    if let (Some(a), Ok(mut s)) = (picked, state.try_borrow_mut()) {
        act(&mut s, h, a);
        win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
    }
}

fn entries(s: &State, h: isize) -> Vec<Entry<Act>> {
    let style = unsafe { GetWindowLongW(h as _, GWL_STYLE) } as u32;
    let desk = s.desks.current;
    let group = s.tiler.group(h);
    let stacked = s.tiler.in_stack(h);
    let sticky = s.desks.is_sticky(h);
    let sizes = style & WS_THICKFRAME != 0;
    let mut e = Vec::new();
    e.push(if stacked { item(tr("Unstack windows"), "Win+S", Act::Unstack) } else { item(tr("Create window stack"), "Win+S", Act::Stack) });
    e.push(Entry::Line);
    if style & WS_MINIMIZEBOX != 0 {
        e.push(item(tr("Minimize"), "", Act::Minimize));
    }
    if style & WS_MAXIMIZEBOX != 0 {
        e.push(check(tr("Maximize"), "Win+M", unsafe { IsZoomed(h as _) } != 0, Act::Maximize));
    }
    e.push(item(tr("Full screen"), "Win+F11", Act::FullScreen));
    if s.tiler.is_on(desk) && !sticky {
        e.push(check(tr("Float window"), "Win+G", !tiling::is_tiled(h), Act::Float));
    }
    if let Some(p) = tiling::program(h).filter(|_| s.tiler.is_on(desk)) {
        e.push(check(tr("Never tile this program"), "", s.look.float.contains(&p), Act::NeverTile));
    }
    e.push(Entry::Line);
    e.push(item(tr("Take screenshot"), "", Act::Screenshot));
    e.push(Entry::Line);
    e.push(item(tr("Move"), "", Act::Move));
    if sizes {
        let edges = [("Top", 3), ("Left", 1), ("Right", 2), ("Bottom", 6)];
        e.push(Entry::Sub(tr("Resize").into(), edges.iter().map(|(n, k)| item(tr(n), "", Act::Resize(*k))).collect()));
    }
    if vdesk::active() && !sticky {
        let i = s.desks.index();
        if i > 0 {
            e.push(item(tr("Move to previous workspace"), "Ctrl+Win+Shift+↑", Act::Desk(i - 1)));
        }
        if i + 1 < s.desks.count() {
            e.push(item(tr("Move to next workspace"), "Ctrl+Win+Shift+↓", Act::Desk(i + 1)));
        }
    }
    e.push(Entry::Line);
    if vdesk::active() {
        e.push(check(tr("On all workspaces"), "", sticky, Act::Sticky));
    }
    e.push(Entry::Line);
    e.push(if group.len() > 1 { item(tr("Close all windows"), "", Act::CloseAll) } else { item(tr("Close"), "Win+Q", Act::Close) });
    e
}

fn act(s: &mut State, h: isize, a: Act) {
    let desk = s.desks.current;
    let system = |w: usize| unsafe {
        PostMessageW(h as _, WM_SYSCOMMAND, w, 0);
    };
    match a {
        Act::Stack | Act::Unstack => {
            s.tiler.toggle_stack(desk, h);
            super::stackbars::sync(s);
        }
        Act::Minimize => win::minimize(h),
        Act::Maximize => win::toggle_maximized(h),
        Act::FullScreen => win::toggle_full_screen(h),
        Act::Float => s.tiler.float(h),
        Act::NeverTile => {
            let Some(p) = tiling::program(h) else { return };
            let mut c = crate::shell::panelcfg::PanelCfg::load();
            if !c.float.remove(&p) {
                c.float.insert(p);
            }
            c.save();
            s.look.float = c.float.clone();
            s.tiler.set_always(c.float);
        }
        Act::Screenshot => {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).args(["--screenshot", "--window", &h.to_string()]).spawn();
            }
        }
        Act::Move => system(SC_MOVE as usize),
        Act::Resize(edge) => system(SC_SIZE as usize + edge as usize),
        Act::Desk(to) => s.desks.take(&cosmic::group(s, h), to),
        Act::Sticky => {
            let on = !s.desks.is_sticky(h);
            for w in cosmic::group(s, h) {
                s.desks.set_sticky(w, on);
                s.tiler.set_floating(w, on);
                win::set_topmost(w, on);
            }
        }
        Act::Close => win::close(h),
        Act::CloseAll => cosmic::group(s, h).into_iter().for_each(win::close),
    }
}

//! With the Windows key held, the left button moves the window under the
//! pointer and the right one resizes it from the nearest edges, wherever in
//! the window it is pressed (COSMIC's look).
//!
//! A hook sees every movement of the mouse, which costs time: it is only
//! there while the key is held.

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

struct Drag {
    h: HWND,
    from: POINT,
    rect: RECT,
    /// Of left, top, right, bottom: which follow the pointer.
    edges: [bool; 4],
    button: u32,
    moved: bool,
}

thread_local! {
    static HOOK: RefCell<HHOOK> = const { RefCell::new(null_mut()) };
    static DRAG: RefCell<Option<Drag>> = const { RefCell::new(None) };
}

/// From the keyboard hook (its thread, which has the message loop a hook
/// needs): the Windows key went down, or up.
pub fn key(down: bool) {
    HOOK.with(|hook| unsafe {
        let mut hook = hook.borrow_mut();
        if down && hook.is_null() {
            use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
            *hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), GetModuleHandleW(null()), 0);
        } else if !down && !hook.is_null() && DRAG.with(|d| d.borrow().is_none()) {
            UnhookWindowsHookEx(*hook);
            *hook = null_mut();
        }
    });
}

/// Which edges go along: those of the corner or side the pointer is nearest to.
fn edges(r: &RECT, p: &POINT) -> [bool; 4] {
    let third = |v: i32, from: i32, to: i32| ((v - from) * 3 / (to - from).max(1)).clamp(0, 2);
    let (x, y) = (third(p.x, r.left, r.right), third(p.y, r.top, r.bottom));
    if (x, y) == (1, 1) {
        // The middle: the corner on that side.
        let (left, top) = (p.x < (r.left + r.right) / 2, p.y < (r.top + r.bottom) / 2);
        return [left, top, !left, !top];
    }
    [x == 0, y == 0, x == 2, y == 2]
}

unsafe fn grab(p: POINT, button: u32) -> Option<Drag> {
    let h = super::deco::belongs_to(GetAncestor(WindowFromPoint(p), GA_ROOT) as isize) as HWND;
    if h.is_null() || super::win::pid_of(h as isize) == std::process::id() || IsZoomed(h) != 0 {
        return None;
    }
    let style = GetWindowLongW(h, GWL_STYLE) as u32;
    let sizes = button == WM_RBUTTONDOWN;
    // (Not the desktop or a full-screen game; and only sizes what has sizes.)
    if style & WS_CAPTION != WS_CAPTION && style & WS_THICKFRAME == 0 || sizes && style & WS_THICKFRAME == 0 {
        return None;
    }
    let mut rect: RECT = std::mem::zeroed();
    GetWindowRect(h, &mut rect);
    Some(Drag { h, from: p, rect, edges: if sizes { edges(&rect, &p) } else { [true; 4] }, button, moved: false })
}

unsafe extern "system" fn mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let msg = wp as u32;
    if code == 0 {
        let p = (*(lp as *const MSLLHOOKSTRUCT)).pt;
        let taken = DRAG.with(|d| {
            let Ok(mut d) = d.try_borrow_mut() else { return false };
            match (msg, d.as_mut()) {
                (WM_LBUTTONDOWN | WM_RBUTTONDOWN, None) => {
                    *d = grab(p, msg);
                    if let Some(g) = d.as_ref() {
                        super::win::win_key_used();
                        // (Not from here: every movement of the mouse waits for this.)
                        super::win::mask_alt_menu();
                        super::win::hook_send(super::win::Hotkey::Raise(g.h as isize));
                    }
                    d.is_some()
                }
                (WM_MOUSEMOVE, Some(g)) => {
                    let (dx, dy) = (p.x - g.from.x, p.y - g.from.y);
                    g.moved |= dx.abs() + dy.abs() > 3;
                    if g.moved {
                        let e = |i: usize, by: i32| if g.edges[i] { by } else { 0 };
                        let (x, y) = (g.rect.left + e(0, dx), g.rect.top + e(1, dy));
                        let (w, h) = ((g.rect.right + e(2, dx) - x).max(120), (g.rect.bottom + e(3, dy) - y).max(60));
                        SetWindowPos(g.h, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
                    }
                    false // the pointer itself moves on
                }
                (WM_MOUSEWHEEL, None) => {
                    super::win::win_key_used();
                    let by = (*(lp as *const MSLLHOOKSTRUCT)).mouseData as i32 >> 16;
                    super::win::hook_send(super::win::Hotkey::Zoom(by.signum()));
                    true
                }
                (WM_LBUTTONUP, Some(g)) if g.button == WM_LBUTTONDOWN => ended(&mut d),
                (WM_RBUTTONUP, Some(g)) if g.button == WM_RBUTTONDOWN => ended(&mut d),
                _ => false,
            }
        });
        if taken {
            return 1;
        }
    }
    CallNextHookEx(null_mut(), code, wp, lp)
}

fn ended(d: &mut Option<Drag>) -> bool {
    if let Some(g) = d.take() {
        if g.moved {
            // Back into the tiling, if it was in it.
            super::tiling::dropped(g.h as isize);
        } else if g.button == WM_RBUTTONDOWN {
            super::win::hook_send(super::win::Hotkey::WindowMenu(g.h as isize));
        }
    }
    if !super::win::win_key_down() {
        // (Let go of before the button. Not from within the hook.)
        unsafe { PostThreadMessageW(windows_sys::Win32::System::Threading::GetCurrentThreadId(), super::win::UNHOOK_MOUSE, 0, 0) };
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_edges() {
        let r = RECT { left: 100, top: 100, right: 400, bottom: 400 };
        let at = |x, y| edges(&r, &POINT { x, y });
        assert_eq!(at(110, 110), [true, true, false, false]);
        assert_eq!(at(390, 250), [false, false, true, false]);
        assert_eq!(at(250, 390), [false, false, false, true]);
        assert_eq!(at(260, 240), [false, true, true, false]);
    }
}

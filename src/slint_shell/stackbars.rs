//! The tabs above stacked windows (COSMIC's Win+S). Which windows are stacked
//! is known to `shell::tiling`; `shell::hint` keeps the tabs with them.

use super::{CosmicTabs, State, TabItem};
use crate::popup::item;
use crate::i18n::tr;
use crate::shell::{hint, win};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::rc::Rc;
use std::sync::atomic::Ordering;

pub struct Bar {
    ui: CosmicTabs,
    title: String,
    hwnd: isize,
    tabs: Rc<VecModel<TabItem>>,
    /// What the tabs were last made from.
    shown: Vec<(isize, String, bool)>,
}

fn with_state(f: impl FnOnce(&mut State)) {
    let Some(state) = super::FOR_FOREGROUND.with(|w| w.borrow().upgrade()) else { return };
    if let Ok(mut s) = state.try_borrow_mut() {
        f(&mut s);
    };
    win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
}

/// The window behind tab `i` of bar `n`.
fn window_of(s: &State, n: usize, i: i32) -> Option<isize> {
    s.tiler.stacks.get(n)?.windows.get(i.max(0) as usize).copied()
}

impl Bar {
    fn new(n: usize) -> Result<Bar, slint::PlatformError> {
        let ui = CosmicTabs::new()?;
        let title = format!("Delfin Tabs (Slint) {}", n + 1);
        ui.set_tabs_title(title.as_str().into());
        let tabs = Rc::new(VecModel::<TabItem>::default());
        ui.set_tabs(ModelRc::from(tabs.clone()));
        ui.on_picked(move |i| {
            with_state(|s| {
                if let Some(h) = window_of(s, n, i) {
                    s.tiler.show_tab(h);
                    win::switch_to(h);
                    sync(s);
                }
            })
        });
        ui.on_closed(move |i| with_state(|s| window_of(s, n, i).into_iter().for_each(win::close)));
        ui.on_grabbed(move || {
            with_state(|s| {
                let Some(h) = s.tiler.stacks.get(n).map(|x| x.front()) else { return };
                win::switch_to(h);
                // As if its own title bar had been pressed.
                unsafe {
                    use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
                    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_SYSCOMMAND};
                    ReleaseCapture();
                    PostMessageW(h as _, WM_SYSCOMMAND, 0xF012 /* SC_MOVE by its title */, 0);
                }
            })
        });
        ui.on_dropped(move |i, to, out| {
            with_state(|s| {
                let Some(h) = window_of(s, n, i) else { return };
                let desk = s.desks.current;
                if out {
                    s.tiler.leave_stack(desk, h, None);
                } else {
                    s.tiler.shift_tab(h, to.max(0) as usize);
                }
                sync(s);
            })
        });
        ui.on_menu(move |i| {
            // The menu waits for a choice: nothing may stay borrowed.
            slint::Timer::single_shot(std::time::Duration::from_millis(10), move || menu(n, i));
        });
        crate::glass::dress(&ui);
        ui.window().on_close_requested(|| slint::CloseRequestResponse::KeepWindowShown);
        let w = ui.window();
        w.set_position(slint::PhysicalPosition::new(-30000, -30000));
        w.set_size(slint::LogicalSize::new(400.0, 32.0));
        ui.show()?;
        Ok(Bar { ui, title, hwnd: 0, tabs, shown: Vec::new() })
    }
}

#[derive(Clone, Copy)]
enum Act {
    Out,
    End,
    Close,
    CloseAll,
}

fn menu(n: usize, i: i32) {
    let mut at = None;
    with_state(|s| at = s.stack_bars.get(n).map(|b| b.hwnd).zip(s.tiler.stacks.get(n).map(|x| (x.front(), window_of(s, n, i), x.windows.clone()))));
    let Some((owner, (front, tab, all))) = at else { return };
    let mut entries = Vec::new();
    if i >= 0 {
        if all.len() > 1 {
            entries.push(item(tr("Take out of the stack"), "", Act::Out));
        }
        entries.push(item(tr("Close window"), "", Act::Close));
    }
    entries.push(item(tr("Unstack"), "Win+S", Act::End));
    if all.len() > 1 {
        entries.push(item(tr("Close all windows"), "", Act::CloseAll));
    }
    let Some(act) = crate::popup::show(owner, entries) else { return };
    let h = tab.filter(|_| i >= 0).unwrap_or(front);
    with_state(|s| {
        let desk = s.desks.current;
        match act {
            Act::Out => s.tiler.leave_stack(desk, h, None),
            Act::End => s.tiler.toggle_stack(desk, front),
            Act::Close => win::close(h),
            Act::CloseAll => all.iter().for_each(|h| win::close(*h)),
        }
        sync(s);
    });
}

/// As many bars as stacks, each with the tabs of its windows.
pub fn sync(s: &mut State) {
    while s.stack_bars.len() > s.tiler.stacks.len() {
        if let Some(b) = s.stack_bars.pop() {
            let _ = b.ui.hide();
        }
    }
    while s.stack_bars.len() < s.tiler.stacks.len() {
        match Bar::new(s.stack_bars.len()) {
            Ok(b) => s.stack_bars.push(b),
            Err(_) => return,
        }
    }
    let front = win::foreground();
    let round = crate::shell::hint::corner() > 0.0;
    for (b, k) in s.stack_bars.iter_mut().zip(&s.tiler.stacks) {
        if b.hwnd == 0 || !win::is_window(b.hwnd) {
            b.hwnd = win::find_window(&b.title).filter(|&h| win::pid_of(h) == s.own_pid).unwrap_or(0);
            if b.hwnd != 0 {
                super::tool_window(b.hwnd, true);
                super::cosmic::bare(b.hwnd, [-30000, -30000, 400, 32]);
            }
        }
        let now: Vec<(isize, String, bool)> =
            k.windows.iter().map(|h| (*h, win::window_title(*h), s.win_icons.get(h).is_some_and(|i| i.1.is_some()))).collect();
        if now != b.shown {
            let rows: Vec<TabItem> = now
                .iter()
                .map(|(h, title, _)| {
                    let icon = s.win_icons.get(h).and_then(|i| i.1.clone());
                    TabItem { title: title.into(), has_icon: icon.is_some(), icon: icon.unwrap_or_default() }
                })
                .collect();
            if b.tabs.row_count() == rows.len() {
                rows.into_iter().enumerate().for_each(|(i, r)| b.tabs.set_row_data(i, r));
            } else {
                b.tabs.set_vec(rows);
            }
            b.shown = now;
        }
        b.ui.set_active(k.active as i32);
        b.ui.set_front(k.windows.contains(&front));
        b.ui.set_rounded(round);
    }
    hint::set_stacks(s.tiler.stacks.iter().map(|k| (k.front(), k.windows.clone())).collect());
    hint::set_tabs(&s.stack_bars.iter().map(|b| b.hwnd).collect::<Vec<_>>());
    if !s.stack_bars.is_empty() {
        hint::nudge();
    }
}

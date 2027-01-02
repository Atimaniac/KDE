//! COSMIC's view of the workspaces: along the left edge every workspace with
//! its windows, beside it the windows of the one that is shown, with live
//! pictures. Click to go there, drag a window onto a workspace to move it.
//!
//! The pictures of the large windows are drawn by Windows (DWM thumbnails,
//! laid on top of this window). A window on another workspace is hidden and
//! has none: for those the small pictures in `State::shots` are used.

use super::flyouts::Fly;
use super::{vdesk, CosmicWorkspaces, DeskItem, DeskWindow, Monitor, State, ViewItem};
use crate::i18n::trf;
use crate::shell::{tiling, win};
use slint::{ComponentHandle, Image, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

/// Above a picture: the title (40) and the gap to it (2).
const HEAD: f32 = 42.0;
const SPACE: f32 = 16.0;
/// The bar of the workspaces with what is around it: 8 + 8 + 240 + 8 + 8.
const SIDE: f32 = 272.0;
const TITLE: &str = "Delfin COSMIC Workspaces (Slint)";

pub struct View {
    ui: CosmicWorkspaces,
    fly: Fly,
    state: std::rc::Weak<RefCell<State>>,
    windows: Vec<isize>,
    /// Of each window: where its picture is (logical pixels) and the DWM thumbnail.
    places: Vec<[f32; 4]>,
    thumbs: Vec<Option<isize>>,
    items: Rc<VecModel<ViewItem>>,
    desks: Rc<VecModel<DeskItem>>,
    monitor: Option<Monitor>,
    scale: f32,
    /// What was last shown, to notice changes.
    seen: Vec<(isize, String, bool)>,
    paper: Option<Image>,
    /// What it was made from: another wallpaper needs another one.
    paper_of: Option<crate::frost::Source>,
    paper_from: Option<std::sync::mpsc::Receiver<crate::shell::shots::Picture>>,
    dragged: Option<usize>,
}

/// Where the pictures go in an area of this size: in one row or two, as large
/// as they get, never larger than the windows. Left, top, width, height.
fn place(sizes: &[(f32, f32)], w: f32, h: f32) -> Vec<[f32; 4]> {
    let scale = |row: &[(f32, f32)], h: f32| {
        let wide: f32 = row.iter().map(|s| s.0).sum();
        let high = row.iter().map(|s| s.1).fold(1.0, f32::max);
        ((w - SPACE * (row.len().max(1) - 1) as f32) / wide.max(1.0)).min((h - HEAD) / high).clamp(0.01, 1.0)
    };
    let row = |row: &[(f32, f32)], top: f32, h: f32| -> Vec<[f32; 4]> {
        let k = scale(row, h);
        let wide: f32 = row.iter().map(|s| s.0 * k).sum::<f32>() + SPACE * (row.len().max(1) - 1) as f32;
        let mut x = (w - wide).max(0.0) / 2.0;
        row.iter()
            .map(|s| {
                let (pw, ph) = (s.0 * k, s.1 * k);
                let at = [x, top + (h - HEAD - ph) / 2.0 + HEAD, pw, ph];
                x += pw + SPACE;
                at
            })
            .collect()
    };
    let half = (h - SPACE) / 2.0;
    let best = (1..sizes.len()).map(|i| (i, scale(&sizes[..i], half).min(scale(&sizes[i..], half)))).max_by(|a, b| a.1.total_cmp(&b.1));
    match best {
        Some((i, k)) if k > scale(sizes, h) => {
            let mut all = row(&sizes[..i], 0.0, half);
            all.extend(row(&sizes[i..], half + SPACE, half));
            all
        }
        _ => row(sizes, 0.0, h),
    }
}

thread_local! {
    static VIEW: RefCell<Option<Rc<RefCell<View>>>> = const { RefCell::new(None) };
}

fn view() -> Option<Rc<RefCell<View>>> {
    VIEW.with(|v| v.borrow().clone())
}

pub fn is_open() -> bool {
    view().is_some_and(|v| v.try_borrow().map_or(true, |v| v.fly.open))
}

pub fn close() {
    if let Some(v) = view() {
        if let Ok(mut v) = v.try_borrow_mut() {
            v.close();
        }
    }
}

/// Win+W, the button on the panel.
pub fn toggle(state: &Rc<RefCell<State>>) {
    let v = match view() {
        Some(v) => v,
        None => match make(state) {
            Ok(v) => v,
            Err(e) => return crate::shell::shell_log(&format!("workspaces: {e}")),
        },
    };
    let mut v = v.borrow_mut();
    if v.fly.open {
        v.close();
    } else if let Ok(mut s) = state.try_borrow_mut() {
        v.open(&mut s);
    }
}

/// Four times a second.
pub fn tick(s: &mut State) {
    let Some(v) = view() else { return };
    let Ok(mut v) = v.try_borrow_mut() else { return };
    if !v.fly.open {
        return;
    }
    if v.fly.lost_focus() {
        return v.close();
    }
    raise_panels(s);
    if let Some(p) = v.paper_from.as_ref().and_then(|r| r.try_recv().ok()) {
        v.paper = super::image_from_rgba(p.0, p.1, &p.2);
        v.paper_from = None;
        v.ui.set_paper(v.paper.clone().unwrap_or_default());
    }
    if v.dragged.is_none() && v.look(s) != v.seen {
        v.fill(s);
    }
}

/// The panel and the dock stay above it.
fn raise_panels(s: &State) {
    for p in s.panels.iter() {
        for h in [p.hwnd, p.dock.as_ref().map_or(0, |d| d.hwnd)].into_iter().filter(|h| *h != 0) {
            win::panel_on_top(h);
        }
    }
}

fn make(state: &Rc<RefCell<State>>) -> Result<Rc<RefCell<View>>, slint::PlatformError> {
    let ui = CosmicWorkspaces::new()?;
    crate::glass::dress(&ui);
    let (items, desks) = (Rc::new(VecModel::default()), Rc::new(VecModel::default()));
    ui.set_windows(ModelRc::from(items.clone()));
    ui.set_desks(ModelRc::from(desks.clone()));
    let v = Rc::new(RefCell::new(View {
        ui,
        fly: Fly::new(TITLE),
        state: Rc::downgrade(state),
        windows: Vec::new(),
        places: Vec::new(),
        thumbs: Vec::new(),
        items,
        desks,
        monitor: None,
        scale: 1.0,
        seen: Vec::new(),
        paper: None,
        paper_of: None,
        paper_from: None,
        dragged: None,
    }));
    let b = v.borrow();
    macro_rules! on {
        ($name:ident, |$x:ident, $s:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = Rc::downgrade(&v);
            b.ui.$name(move |$($arg),*| {
                let Some(x) = weak.upgrade() else { return };
                #[allow(unused_mut)]
                let Ok(mut $x) = x.try_borrow_mut() else { return };
                let Some(s) = $x.state.upgrade() else { return };
                #[allow(unused_mut)]
                let Ok(mut $s) = s.try_borrow_mut() else { return };
                $body;
                win::WINDOWS_DIRTY.store(true, Ordering::Relaxed);
            });
        }};
    }
    on!(on_close_requested, |x, _s| x.close());
    on!(on_desk_picked, |x, s, i| {
        if i as usize == s.desks.index() || !vdesk::active() {
            x.close();
        } else {
            x.go(&mut s, i as usize);
        }
    });
    on!(on_desk_pinned, |x, s, i| {
        let n = s.desks.toggle_pinned(i.max(0) as usize);
        let mut c = crate::shell::panelcfg::PanelCfg::load();
        c.pinned = n as u8;
        c.save();
        s.look.pinned = n as u8;
        x.fill(&mut s);
    });
    on!(on_scrolled, |x, s, by| {
        if vdesk::active() {
            let to = (s.desks.index() as i32 - by).rem_euclid(s.desks.count() as i32) as usize;
            x.go(&mut s, to);
        }
    });
    {
        let weak = Rc::downgrade(&v);
        b.ui.on_typed(move |t| {
            let what = crate::shell::panelcfg::PanelCfg::load().typing;
            if what == 2 {
                return;
            }
            if let Some(Ok(mut x)) = weak.upgrade().as_ref().map(|x| x.try_borrow_mut()) {
                x.close();
            }
            super::keys::search(t.to_string(), what == 1);
        });
    }
    on!(on_picked, |x, s, i| {
        if let Some(&h) = x.windows.get(i as usize) {
            x.close();
            s.tiler.show_tab(h);
            win::switch_to(h);
        }
    });
    on!(on_closed, |x, _s, i| {
        if let Some(&h) = x.windows.get(i as usize) {
            win::close(h);
        }
    });
    on!(on_dragging, |x, _s, i, px, py| x.drag(i as usize, px, py));
    on!(on_dropped, |x, s, i, to| {
        x.dragged = None;
        if let (Some(&h), true) = (x.windows.get(i as usize), to >= 0 && to as usize != s.desks.index() && vdesk::active()) {
            for w in s.tiler.group(h) {
                s.desks.move_window(w, to as usize, false);
            }
        }
        x.fill(&mut s);
    });
    drop(b);
    VIEW.with(|x| *x.borrow_mut() = Some(v.clone()));
    Ok(v)
}

fn rect_on(h: isize, m: &Monitor) -> [f32; 4] {
    // (A minimised window: where it was.)
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, IsIconic, WINDOWPLACEMENT};
    let r = unsafe {
        let mut p: WINDOWPLACEMENT = std::mem::zeroed();
        p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        if IsIconic(h as _) != 0 && GetWindowPlacement(h as _, &mut p) != 0 {
            let r = p.rcNormalPosition;
            [r.left, r.top, r.right, r.bottom]
        } else {
            tiling::visible(h)
        }
    };
    let (w, hh) = ((m.rect[2] - m.rect[0]).max(1) as f32, (m.rect[3] - m.rect[1]).max(1) as f32);
    [(r[0] - m.rect[0]) as f32 / w, (r[1] - m.rect[1]) as f32 / hh, (r[2] - r[0]) as f32 / w, (r[3] - r[1]) as f32 / hh]
}

impl View {
    fn look(&self, s: &State) -> Vec<(isize, String, bool)> {
        win::task_windows(s.own_pid).into_iter().filter(|w| !s.desks.is_hidden(w.hwnd)).map(|w| (w.hwnd, w.title, w.minimized)).collect()
    }

    fn open(&mut self, s: &mut State) {
        let Some((m, scale)) = s.panels.first().map(|p| (p.monitor, p.ui.window().scale_factor())) else { return };
        self.monitor = Some(m);
        self.scale = scale;
        let now = crate::frost::source_at((m.rect[0] + m.rect[2]) / 2, (m.rect[1] + m.rect[3]) / 2);
        if self.paper_of.as_ref() != Some(&now) {
            self.paper_of = Some(now);
            let (tx, rx) = std::sync::mpsc::channel();
            let rect = m.rect;
            std::thread::spawn(move || {
                let _ = tx.send(crate::wall::draw(rect));
            });
            self.paper_from = Some(rx);
        }
        // The panel and the dock as they are now, for the small pictures.
        let bars: Vec<DeskWindow> = s
            .panels
            .first()
            .into_iter()
            .flat_map(|p| [Some((p.hwnd, p.ui.window())), p.dock.as_ref().map(|d| (d.hwnd, d.ui.window()))])
            .flatten()
            .filter_map(|(h, w)| {
                let r = win::rect_of(h)?;
                let (mw, mh) = ((m.rect[2] - m.rect[0]) as f32, (m.rect[3] - m.rect[1]) as f32);
                let on = r[0] >= m.rect[0] && r[1] >= m.rect[1] && r[2] <= m.rect[2] && r[3] <= m.rect[3]; // (not hidden)
                let picture = slint::Image::from_rgba8(w.take_snapshot().ok().filter(|_| on)?);
                Some(DeskWindow { x: (r[0] - m.rect[0]) as f32 / mw, y: (r[1] - m.rect[1]) as f32 / mh, w: (r[2] - r[0]) as f32 / mw, h: (r[3] - r[1]) as f32 / mh, has_picture: true, picture })
            })
            .collect();
        self.ui.set_bars(crate::ui::list(bars));
        self.dragged = None;
        let w = self.ui.window();
        w.set_position(slint::PhysicalPosition::new(m.rect[0], m.rect[1]));
        w.set_size(slint::PhysicalSize::new((m.rect[2] - m.rect[0]) as u32, (m.rect[3] - m.rect[1]) as u32));
        crate::shell::motion::cross(Some(m.rect), || ());
        let _ = self.ui.show();
        self.fly.shown_at_once();
        if self.fly.hwnd != 0 {
            super::cosmic::bare(self.fly.hwnd, [m.rect[0], m.rect[1], m.rect[2] - m.rect[0], m.rect[3] - m.rect[1]]);
        }
        self.fill(s);
        raise_panels(s);
        self.ui.invoke_focus_keys();
    }

    fn close(&mut self) {
        if let Some(r) = win::rect_of(self.fly.hwnd).filter(|_| self.fly.open) {
            crate::shell::motion::cross(Some(r), || ());
        }
        for t in self.thumbs.drain(..).flatten() {
            win::thumb_unregister(t);
        }
        if self.fly.open {
            self.fly.closing_at_once();
            let _ = self.ui.hide();
        }
        self.windows.clear();
        self.seen.clear();
        self.items.set_vec(Vec::new());
    }

    fn go(&mut self, s: &mut State, to: usize) {
        // (Under this window nobody sees them slide.)
        s.desks.go(to, false);
        // (Switching brings one of its windows to the front.)
        if self.fly.hwnd != 0 {
            win::switch_to(self.fly.hwnd);
        }
        self.fly.shown_at = std::time::Instant::now();
        self.fill(s);
    }

    fn fill(&mut self, s: &mut State) {
        let Some(m) = self.monitor else { return };
        self.seen = self.look(s);
        self.windows = self.seen.iter().map(|w| w.0).collect();
        // ---- the workspaces
        let now = s.desks.index();
        let count = if vdesk::active() { s.desks.count() } else { 1 };
        let front_to_back = win::all_windows();
        let desks: Vec<DeskItem> = (0..count)
            .map(|i| {
                let on: Vec<isize> = if i == now || count == 1 { self.windows.clone() } else { s.desks.on(i) };
                let mut list: Vec<isize> = front_to_back.iter().copied().filter(|h| on.contains(h)).collect();
                list.reverse();
                let windows = list
                    .into_iter()
                    .filter(|h| unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(*h as _) } == 0)
                    .map(|h| {
                        let r = rect_on(h, &m);
                        let shot = s.shots.get(&h).cloned();
                        DeskWindow { x: r[0], y: r[1], w: r[2], h: r[3], has_picture: shot.is_some(), picture: shot.unwrap_or_default() }
                    })
                    .collect();
                DeskItem { pinned: s.desks.is_pinned(i), name: trf("Workspace {}", &[&(i + 1)]).into(), windows: crate::ui::list(windows) }
            })
            .collect();
        self.desks.set_vec(desks);
        self.ui.set_current(now as i32);
        self.ui.set_can_pin(vdesk::active());
        self.ui.set_shape((m.rect[3] - m.rect[1]) as f32 / (m.rect[2] - m.rect[0]).max(1) as f32);
        // ---- the windows of this one
        let k = self.scale;
        let [left, top, right, bottom] = super::cosmic::layout().taken();
        self.ui.set_inset_left(left);
        self.ui.set_inset_top(top);
        self.ui.set_inset_right(right);
        self.ui.set_inset_bottom(bottom);
        let (w, h) = ((m.rect[2] - m.rect[0]) as f32 / k, (m.rect[3] - m.rect[1]) as f32 / k);
        // 12 to the bar on the left, and 12 all around.
        let area = [left + SIDE + 24.0, top + 12.0, w - right - 12.0, h - bottom - 12.0];
        let sizes: Vec<(f32, f32)> = self.windows.iter().map(|x| rect_on(*x, &m)).map(|r| ((r[2] * w).max(40.0), (r[3] * h).max(30.0))).collect();
        self.places = place(&sizes, area[2] - area[0], area[3] - area[1]).into_iter().map(|p| [p[0] + area[0], p[1] + area[1], p[2], p[3]]).collect();
        for t in self.thumbs.drain(..).flatten() {
            win::thumb_unregister(t);
        }
        let active = s.last_fg;
        let rows: Vec<ViewItem> = self
            .seen
            .iter()
            .zip(&self.places)
            .map(|(x, p)| {
                let icon = s.icon_of(x.0);
                let shot = s.shots.get(&x.0).cloned();
                ViewItem {
                    x: p[0],
                    y: p[1],
                    w: p[2],
                    h: p[3],
                    title: x.1.as_str().into(),
                    has_icon: icon.is_some(),
                    icon: icon.unwrap_or_default(),
                    has_picture: shot.is_some(),
                    picture: shot.unwrap_or_default(),
                    active: x.0 == active,
                }
            })
            .collect();
        if self.items.row_count() == rows.len() {
            rows.into_iter().enumerate().for_each(|(i, r)| self.items.set_row_data(i, r));
        } else {
            self.items.set_vec(rows);
        }
        let live: Vec<Option<isize>> = self
            .seen
            .iter()
            .zip(&self.places)
            .map(|(x, p)| {
                let id = (self.fly.hwnd != 0 && !x.2).then(|| win::thumb_register(self.fly.hwnd, x.0)).flatten()?;
                win::thumb_update(id, self.pixels(*p), 255, true);
                Some(id)
            })
            .collect();
        self.thumbs = live;
    }

    fn pixels(&self, p: [f32; 4]) -> [i32; 4] {
        let px = |v: f32| (v * self.scale).round() as i32;
        [px(p[0]), px(p[1]), px(p[0] + p[2]), px(p[1] + p[3])]
    }

    /// The picture goes along with the pointer, smaller. (Windows draws it on
    /// top of everything here: that is how one sees what is being dragged.)
    fn drag(&mut self, i: usize, x: f32, y: f32) {
        self.dragged = Some(i);
        let (Some(Some(id)), Some(p)) = (self.thumbs.get(i).copied(), self.places.get(i)) else { return };
        let k = (224.0 / p[2].max(1.0)).min(1.0);
        let (w, h) = (p[2] * k, p[3] * k);
        win::thumb_update(id, self.pixels([x - w / 2.0, y - h / 2.0, w, h]), 200, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inside(all: &[[f32; 4]], w: f32, h: f32) {
        for (i, a) in all.iter().enumerate() {
            assert!(a[0] >= -0.01 && a[1] >= HEAD - 0.01 && a[0] + a[2] <= w + 0.01 && a[1] + a[3] <= h + 0.01, "{a:?}");
            for b in &all[..i] {
                let apart = a[0] >= b[0] + b[2] + SPACE - 0.01 || b[0] >= a[0] + a[2] + SPACE - 0.01 || a[1] - HEAD >= b[1] + b[3] - 0.01 || b[1] - HEAD >= a[1] + a[3] - 0.01;
                assert!(apart, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn pictures_fit_and_stay_apart() {
        assert!(place(&[], 1600.0, 900.0).is_empty());
        // A small window isn't enlarged, and is in the middle.
        assert_eq!(place(&[(400.0, 300.0)], 1600.0, 900.0), [[600.0, 321.0, 400.0, 300.0]]);
        for n in 1..12 {
            let sizes: Vec<(f32, f32)> = (0..n).map(|i| (600.0 + 150.0 * (i % 4) as f32, 900.0 - 130.0 * (i % 5) as f32)).collect();
            let all = place(&sizes, 1600.0, 900.0);
            assert_eq!(all.len(), n);
            inside(&all, 1600.0, 900.0);
            // Nothing is out of shape.
            for (a, s) in all.iter().zip(&sizes) {
                assert!((a[2] / a[3] - s.0 / s.1).abs() < 0.01);
            }
        }
        // Many of them: two rows.
        let all = place(&[(1900.0, 1000.0); 4], 1600.0, 900.0);
        assert!(all[0][1] < all[3][1]);
    }
}

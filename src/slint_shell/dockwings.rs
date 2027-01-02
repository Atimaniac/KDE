//! The applets of COSMIC's panel on the dock, before its programs and after
//! them. Each takes the room of an icon (the workspaces and the notification
//! area that of several), so they also fit a dock that stands at a side.
//!
//! They show what the panel of the same monitor was told, and what is clicked
//! here is passed on to it: there is one place that knows what an applet does.

use super::{cosmic, CosmicDock, DockCell, Panel, State, LOOK_CHANGED};
use crate::i18n::tr;
use crate::shell::panelcfg::{PanelCfg, APPLETS};
use crate::shell::tray;
use slint::{ComponentHandle, Model, SharedString};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;

thread_local! {
    /// While the panel does what was clicked on the dock: pop-ups open there.
    static ASKS: Cell<bool> = const { Cell::new(false) };
}

/// Is it the dock that asks for a pop-up?
pub fn asks() -> bool {
    ASKS.with(|a| a.get())
}

// ------------------------------------------------------------------ what they show

fn cells(ui: &Panel, names: &[String]) -> Vec<DockCell> {
    let mut out = Vec::new();
    let status = ui.get_status(); // (Only the first panel has one.)
    for name in names {
        let called = APPLETS.iter().find(|a| a.0 == name).map_or("", |a| tr(a.1));
        let blank = DockCell { name: name.into(), tip: called.into(), part: -1.0, ..Default::default() };
        let sign = |sign: &str, tip: SharedString| DockCell { sign: sign.into(), tip, ..blank.clone() };
        match name.as_str() {
            "Launcher" => out.push(DockCell { tip: tr("Launcher").into(), ..blank }),
            "Workspaces" => out.push(DockCell { tip: tr("Workspaces").into(), ..blank }),
            "Apps" => out.push(DockCell { tip: tr("Applications").into(), ..blank }),
            "Numbers" => {
                let now = ui.get_number();
                out.extend(ui.get_numbers().iter().enumerate().map(|(i, t)| DockCell { id: i as i32, text: t.clone(), on: i as i32 == now, ..blank.clone() }));
            }
            "Time" => {
                let long = ui.get_clock_long();
                let (day, time) = long.rsplit_once(", ").unwrap_or(("", &long));
                out.push(DockCell { text: time.into(), sub: day.into(), tip: long.clone(), ..blank });
            }
            "Input" if !ui.get_kbd().is_empty() => out.push(DockCell { text: ui.get_kbd(), tip: ui.get_kbd_name(), ..blank }),
            "Tray" if status => {
                if ui.get_tray_more() || ui.get_tray_open() {
                    // (Where the others come from: see `acted`.)
                    out.push(DockCell { id: ARROW, text: if ui.get_tray_open() { "‹" } else { "›" }.into(), tip: tr("Hidden icons").into(), ..blank.clone() });
                }
                out.extend(ui.get_tray().iter().map(|t| DockCell { id: t.id, image: t.icon, has_image: true, tip: if t.own_tip { "".into() } else { t.tip }, ..blank.clone() }));
            }
            _ if !status => {}
            "Access" => out.push(sign("Access", blank.tip.clone())),
            "Keys" => out.push(sign("Keyboard", blank.tip.clone())),
            "Downloads" if ui.get_downloads() => out.push(DockCell { part: ui.get_loading(), ..sign("Download", ui.get_downloads_text()) }),
            "Devices" if ui.get_devices() => out.push(sign("Drive", ui.get_devices_text())),
            "Tiling" => out.push(sign(if ui.get_tiling() { "TilingOn" } else { "TilingOff" }, blank.tip.clone())),
            "Sound" if ui.get_volume() >= 0 => {
                let v = ui.get_volume();
                out.push(sign(super::applets::speaker_sign(v, ui.get_muted()), format!("{called}: {v}%").into()));
            }
            "Bluetooth" if ui.get_radio() > 0 => out.push(sign(if ui.get_radio() == 2 { "Bluetooth" } else { "BluetoothOff" }, blank.tip.clone())),
            "Network" => {
                let s = match ui.get_net_kind() {
                    1 => "Wired",
                    2 => super::applets::wifi_sign(ui.get_net_signal().max(0) as u32),
                    _ => "Offline",
                };
                out.push(sign(s, Some(ui.get_net_name()).filter(|n| !n.is_empty()).unwrap_or(blank.tip.clone())));
            }
            "Battery" if !ui.get_battery_sign().is_empty() => out.push(sign(&ui.get_battery_sign(), blank.tip.clone())),
            "Bell" => out.push(sign(if ui.get_dnd() { "BellOff" } else if ui.get_unread() > 0 { "BellNew" } else { "Bell" }, blank.tip.clone())),
            "Power" => out.push(sign("Shutdown", blank.tip.clone())),
            _ => {}
        }
    }
    out
}

/// The arrow of the notification area among its icons (programs count from 0 up, hidden windows from -1 down).
const ARROW: i32 = i32::MIN;

/// Four times a second. (Only what changed is drawn.)
pub fn show(s: &State) {
    for p in &s.panels {
        let Some(d) = &p.dock else { continue };
        for (model, names) in d.wings.iter().zip(&s.look.dock_wings) {
            crate::ui::sync_rows(model, cells(&p.ui, names));
        }
    }
}

// ------------------------------------------------------------------ what they do

pub fn wire(dock: &CosmicDock, panel: &Panel, index: usize, state: &Rc<RefCell<State>>) {
    let (weak, st) = (panel.as_weak(), state.clone());
    dock.on_applet(move |name, id, what| {
        if let Some(p) = weak.upgrade() {
            ASKS.with(|a| a.set(true));
            acted(&p, &st, &name, id, what);
            ASKS.with(|a| a.set(false));
        }
    });
    let st = state.clone();
    dock.on_panel_right(move || menu(&st, ""));
    // Programs put their menu where their icon is, and want to know when the pointer comes.
    let (weak, st) = (dock.as_weak(), state.clone());
    dock.on_applet_over(move |name, id, at, on| {
        let (Some(d), Ok(s)) = (weak.upgrade(), st.try_borrow()) else { return };
        if name != "Tray" || id < 0 {
            return;
        }
        let Some(ic) = s.tray_rows.get(id as usize) else { return };
        let r = on_dock(&d, at);
        tray::set_icon_rect(ic.hwnd, ic.uid, r);
        tray::click(ic, if on { tray::Click::Hover } else { tray::Click::Leave }, ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2));
    });
    // Dragging: to another place, also to the other side of the programs.
    let (weak, st) = (dock.as_weak(), state.clone());
    let find = Rc::new(move |x: f32| -> Option<(Place, f32)> {
        let (d, s) = (weak.upgrade()?, st.try_borrow().ok()?);
        let dock = s.panels.get(index)?.dock.as_ref()?;
        let names = |k: usize| -> Vec<String> { dock.wings[k].iter().map(|c: DockCell| c.name.to_string()).collect() };
        let (step, start) = (d.get_step().max(1.0), d.get_start());
        let (head, tail, middle) = (names(0), names(1), d.get_tasks().row_count() + d.get_minis().row_count());
        let (place, at) = place(&head, &tail, middle, (x - start) / step);
        Some((place, start + at as f32 * step))
    });
    let f = find.clone();
    dock.on_applet_dragged(move |_, x| f(x).map_or(-100.0, |p| p.1));
    dock.on_applet_dropped(move |name, x| {
        if x < 0.0 {
            return;
        }
        let Some(((wing, before), _)) = find(x) else { return };
        let mut c = PanelCfg::load();
        c.dock_before(&name, wing, before.as_deref());
        c.save();
        LOOK_CHANGED.store(true, Ordering::Relaxed);
    });
}

/// The side, and before which applet (None: at its end).
type Place = (usize, Option<String>);

/// Where something dropped `at` steps from the start of the dock goes, and how many steps from there the line is.
/// `head`, `tail`: the applets, one name for each place they take; `middle`: how many programs are between them.
fn place(head: &[String], tail: &[String], middle: usize, at: f32) -> (Place, usize) {
    let first = head.len() + middle;
    let wing = (at > head.len() as f32 + middle as f32 / 2.0) as usize;
    let (list, from) = if wing == 0 { (head, 0) } else { (tail, first) };
    let mut i = ((at - from as f32).round().max(0.0) as usize).min(list.len());
    // (Not in the middle of one that takes several.)
    while i > 0 && i < list.len() && list[i] == list[i - 1] {
        i -= 1;
    }
    ((wing, list.get(i).cloned()), from + i)
}

/// The screen rectangle of an applet that begins there.
fn on_dock(d: &CosmicDock, at: f32) -> [i32; 4] {
    let (k, pos, size) = (d.window().scale_factor(), d.window().position(), d.window().size());
    let (from, to) = ((at * k).round() as i32, ((at + d.get_step()) * k).round() as i32);
    if matches!(cosmic::layout().dock.side, 1 | 2) {
        [pos.x, pos.y + from, pos.x + size.width as i32, pos.y + to]
    } else {
        [pos.x + from, pos.y, pos.x + to, pos.y + size.height as i32]
    }
}

/// (The menu waits for a choice: after the callback, with nothing borrowed.)
fn menu(state: &Rc<RefCell<State>>, name: &str) {
    let (st, name) = (state.clone(), name.to_string());
    super::applets::close();
    slint::Timer::single_shot(Duration::from_millis(10), move || cosmic::configure(&st, &name, true));
}

fn acted(p: &Panel, state: &Rc<RefCell<State>>, name: &str, id: i32, what: i32) {
    match (name, what) {
        ("Tray", 0) if id == ARROW => p.invoke_tray_toggle(),
        ("Tray", 1) if id == ARROW => p.invoke_tray_choose(),
        ("Tray", 0..=3) if id != ARROW => p.invoke_tray_click(id, what),
        ("Numbers", 4 | 5) => p.invoke_number_wheel(if what == 4 { 1 } else { -1 }),
        ("Sound", 3) => p.invoke_volume_middle(),
        ("Sound", 4 | 5) => p.invoke_volume_wheel(if what == 4 { 1 } else { -1 }),
        ("Tray", _) => {}
        (_, 1) => menu(state, name),
        (_, 0) => match name {
            "Launcher" => p.invoke_launcher(),
            "Workspaces" => p.invoke_workspaces(),
            "Apps" => p.invoke_apps(),
            "Numbers" => p.invoke_number_left(id),
            "Time" => p.invoke_clock_left(),
            "Input" => p.invoke_kbd_left(),
            "Access" => p.invoke_access_left(),
            "Keys" => p.invoke_keys_left(),
            "Downloads" => p.invoke_downloads_left(),
            "Devices" => p.invoke_devices_left(),
            "Tiling" => p.invoke_tiling_left(),
            "Sound" => p.invoke_volume_left(),
            "Bluetooth" => p.invoke_bluetooth_left(),
            "Network" => p.invoke_net_left(),
            "Battery" => p.invoke_battery_left(),
            "Bell" => p.invoke_bell_left(),
            "Power" => p.invoke_power(),
            _ => {}
        },
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_it_goes() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Three buttons, five programs; the numbers of three workspaces and the sound.
        let (head, tail) = (l(&["Launcher", "Workspaces", "Apps"]), l(&["Numbers", "Numbers", "Numbers", "Sound"]));
        let at = |x: f32| place(&head, &tail, 5, x);
        assert_eq!(at(-3.0), ((0, Some("Launcher".into())), 0));
        assert_eq!(at(1.6), ((0, Some("Apps".into())), 2));
        assert_eq!(at(5.0), ((0, None), 3), "over the programs: to the nearer side");
        assert_eq!(at(6.0), ((1, Some("Numbers".into())), 8));
        assert_eq!(at(9.6), ((1, Some("Numbers".into())), 8), "never between the numbers");
        assert_eq!(at(11.2), ((1, Some("Sound".into())), 11));
        assert_eq!(at(40.0), ((1, None), 12));
        assert_eq!(place(&[], &[], 0, 0.4), ((1, None), 0));
    }
}

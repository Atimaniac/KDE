//! The quick settings flyout: shortcuts, tiles, sliders and a footer, joined
//! to the panel. Chevrons lead to pages of their own (network, sound), the
//! pencil chooses what is shown.

use super::quick::{self, QuickAction, QuickPanel};
use super::Power;
use crate::i18n::{tr, trf};
use crate::icons::{self, Tool};
use crate::theme::{on_accent, Palette};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui};
use std::time::{Duration, Instant};

pub const WIDTH: f32 = 440.0;
const PAD: f32 = 14.0;
const TILE_H: f32 = 64.0;
const GAP: f32 = 10.0;
const ROW_H: f32 = 42.0;
const FOOTER_H: f32 = 54.0;

// Bits of `QuickPanel::hidden`.
const FILES: u16 = 0;
const TERMINAL: u16 = 1;
const MONITOR: u16 = 2;
const NET: u16 = 3;
const DND: u16 = 4;
const SHOT: u16 = 5;
const BRIGHT: u16 = 6;
const VOLUME: u16 = 7;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Page {
    #[default]
    Main,
    Network,
    Sound,
    Power,
}

/// What the flyout shows but doesn't own.
pub(super) struct Status {
    pub dnd: bool,
    /// Name of the connected wired network adapter.
    pub wired: Option<String>,
    pub wifi: Option<u32>,
}

pub(super) enum Act {
    Uri(&'static str),
    Close,
    Files,
    Terminal,
    TaskManager,
    Dnd,
    Notifications,
    Screenshot,
    Lock,
    Power(Power),
    /// The choice of tiles changed: remember it.
    SaveTiles,
}

impl QuickPanel {
    fn shown(&self, bit: u16) -> bool {
        self.edit || self.hidden & (1 << bit) == 0
    }

    fn has_brightness(&self) -> bool {
        self.bright.value.lock().unwrap().is_some()
    }

    fn rows(&self, bits: &[u16], cols: usize) -> usize {
        bits.iter().filter(|b| self.shown(**b)).count().div_ceil(cols)
    }

    /// Height of the flyout in points (its pages share the main page's, but
    /// never less than a list needs).
    pub(super) fn height(&self) -> f32 {
        let mut h = PAD;
        let short = self.rows(&[FILES, TERMINAL, MONITOR], 3) as f32;
        if short > 0.0 {
            h += short * (TILE_H + GAP) + 4.0;
        }
        h += self.rows(&[NET, DND, SHOT], 2) as f32 * (TILE_H + GAP);
        let sliders = (self.has_brightness() && self.shown(BRIGHT)) as u8 + (self.vol.is_some() && self.shown(VOLUME)) as u8;
        if sliders > 0 {
            h += 8.0 + sliders as f32 * ROW_H + 6.0;
        }
        h += FOOTER_H;
        if self.page == Page::Main {
            h
        } else {
            h.max(400.0)
        }
    }

    pub(super) fn flyout(&mut self, ui: &mut Ui, pal: &Palette, st: &Status) -> Option<Act> {
        let mut act = None;
        let full = ui.max_rect();
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.page != Page::Main || self.edit {
                self.page = Page::Main;
                self.edit = false;
            } else {
                return Some(Act::Close);
            }
        }
        let area = Rect::from_min_max(full.min + vec2(PAD, PAD), full.max - vec2(PAD, 0.0));
        match self.page {
            Page::Main => self.main_page(ui, pal, st, area, &mut act),
            Page::Network => {
                let body = self.page_header(ui, pal, area, tr("Network"), "ms-settings:network", &mut act);
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(body), |ui| {
                    if let Some(name) = &st.wired {
                        ui.label(egui::RichText::new(tr("Ethernet")).strong().size(14.5));
                        ui.label(egui::RichText::new(trf("Connected: {}", &[name])).color(pal.dim));
                        ui.add_space(10.0);
                    }
                    let mut q = None;
                    self.network_ui(ui, pal, &mut q);
                    if let Some(QuickAction::Open(u)) = q {
                        act = Some(Act::Uri(u));
                    }
                });
            }
            Page::Sound => {
                let body = self.page_header(ui, pal, area, tr("Sound"), "ms-settings:sound", &mut act);
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(body), |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.sound_page(ui, pal));
                });
            }
            Page::Power => {
                let body = self.page_header(ui, pal, area, tr("Power"), "ms-settings:powersleep", &mut act);
                self.power_page(ui, pal, body, &mut act);
            }
        }
        act
    }

    // ---------------------------------------------------------------- main page

    fn main_page(&mut self, ui: &mut Ui, pal: &Palette, st: &Status, area: Rect, act: &mut Option<Act>) {
        let mut y = area.top();

        // ---- shortcuts
        let short: Vec<u16> = [FILES, TERMINAL, MONITOR].into_iter().filter(|b| self.shown(*b)).collect();
        let w = (area.width() - 2.0 * GAP) / 3.0;
        for (k, bit) in short.iter().enumerate() {
            let r = Rect::from_min_size(pos2(area.left() + k as f32 * (w + GAP), y), vec2(w, TILE_H));
            let label = match *bit {
                FILES => tr("Files"),
                TERMINAL => tr("Terminal"),
                _ => tr("System Monitor"),
            };
            let resp = ui.interact(r, ui.id().with(("shortcut", *bit)), Sense::click());
            let a = self.alpha(*bit);
            surface(ui, r, pal, false, resp.hovered(), a);
            let ir = Rect::from_center_size(pos2(r.left() + 24.0, r.center().y), vec2(24.0, 24.0));
            match *bit {
                FILES => icons::paint_folder(ui.painter(), ir, Color32::from_rgb(0xa9, 0xb6, 0xe8).gamma_multiply(a)),
                TERMINAL => paint_terminal(ui.painter(), ir, pal, a),
                _ => paint_monitor(ui.painter(), ir, pal, a),
            }
            let g = super::label_wrapped(ui, label, r.right() - ir.right() - 18.0, 13.0, pal.text.gamma_multiply(0.85 * a), 1);
            ui.painter().galley(pos2(ir.right() + 10.0, r.center().y - g.size().y / 2.0), g, pal.text);
            if resp.on_hover_text(label).clicked() && !self.edit_toggle(*bit) {
                *act = Some(match *bit {
                    FILES => Act::Files,
                    TERMINAL => Act::Terminal,
                    _ => Act::TaskManager,
                });
            }
        }
        if !short.is_empty() {
            y += TILE_H + GAP + 4.0;
        }

        // ---- tiles
        let tiles: Vec<u16> = [NET, DND, SHOT].into_iter().filter(|b| self.shown(*b)).collect();
        let w = (area.width() - GAP) / 2.0;
        let (ssid, wifi_present, radio) = {
            let s = self.wifi.state.lock().unwrap();
            (s.networks.iter().find(|n| n.connected).map(|n| n.ssid.clone()), s.present, s.radio_on)
        };
        for (k, bit) in tiles.iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(area.left() + (k % 2) as f32 * (w + GAP), y + (k / 2) as f32 * (TILE_H + GAP)),
                vec2(w, TILE_H),
            );
            let (title, sub, on, chevron): (String, String, bool, bool) = match *bit {
                NET => match (&st.wired, &ssid) {
                    // Windows calls most adapters just "Ethernet": don't say it twice.
                    (Some(n), _) if n.starts_with("Ethernet") => (n.clone(), tr("Connected").into(), true, true),
                    (Some(n), _) => (n.clone(), tr("Ethernet").into(), true, true),
                    (None, Some(s)) => (s.clone(), "Wi-Fi".into(), true, true),
                    _ if wifi_present && !radio => ("Wi-Fi".into(), tr("Off").into(), false, true),
                    _ => (tr("Network").into(), tr("Not connected").into(), false, true),
                },
                DND => (tr("Do not disturb").into(), if st.dnd { tr("On") } else { tr("Off") }.into(), st.dnd, true),
                _ => (tr("Screenshot").into(), tr("Select region").into(), false, false),
            };
            let a = self.alpha(*bit);
            let body = ui.interact(r, ui.id().with(("tile", *bit)), Sense::click());
            let chev = Rect::from_min_max(pos2(r.right() - 40.0, r.top()), r.max);
            let cr = (chevron && !self.edit).then(|| ui.interact(chev, ui.id().with(("chevron", *bit)), Sense::click()));
            surface(ui, r, pal, on, body.hovered(), a);
            if cr.as_ref().is_some_and(|c| c.hovered()) {
                let half = egui::Rounding { nw: 0.0, sw: 0.0, ne: 14.0, se: 14.0 };
                ui.painter().rect_filled(chev, half, pal.hover);
            }
            let (fg, fg2) = if on {
                (on_accent(pal.accent), on_accent(pal.accent).gamma_multiply(0.85))
            } else {
                (pal.text, pal.dim)
            };
            let (fg, fg2) = (fg.gamma_multiply(a), fg2.gamma_multiply(a));
            let ir = Rect::from_center_size(pos2(r.left() + 24.0, r.center().y), vec2(18.0, 18.0));
            match *bit {
                NET => {
                    let mut p2 = *pal;
                    p2.text = fg;
                    if on {
                        p2.accent = fg;
                        p2.border = fg.gamma_multiply(0.4);
                    }
                    quick::paint_network(ui.painter(), ir.expand(1.0), &p2, st.wifi, st.wired.is_some());
                }
                DND => super::paint_bell(ui.painter(), ir.shrink(1.0), fg, st.dnd),
                _ => paint_screen(ui.painter(), ir, fg2),
            }
            let tx = r.left() + 46.0;
            let tw = if chevron { chev.left() - 6.0 - tx } else { r.right() - 10.0 - tx };
            let g = super::label_wrapped(ui, &title, tw, 14.5, fg, 1);
            ui.painter().galley(pos2(tx, r.center().y - 1.0 - g.size().y), g, fg);
            let g = super::label_wrapped(ui, &sub, tw, 12.5, fg2, 1);
            ui.painter().galley(pos2(tx, r.center().y + 1.0), g, fg2);
            if chevron {
                ui.painter().line_segment(
                    [pos2(chev.left(), r.center().y - 14.0), pos2(chev.left(), r.center().y + 14.0)],
                    Stroke::new(1.0_f32, fg.gamma_multiply(0.3)),
                );
                paint_chevron(ui.painter(), chev.center(), fg, 1.0);
            }
            if let Some(c) = cr {
                if c.clicked() {
                    match *bit {
                        NET => self.page = Page::Network,
                        _ => *act = Some(Act::Notifications),
                    }
                }
            }
            if body.clicked() && !self.edit_toggle(*bit) {
                match *bit {
                    // A cable can't be switched off from here; Wi-Fi can.
                    NET if st.wired.is_none() && wifi_present => self.wifi.set_radio(!radio),
                    NET => self.page = Page::Network,
                    DND => *act = Some(Act::Dnd),
                    _ => *act = Some(Act::Screenshot),
                }
            }
        }
        y += tiles.len().div_ceil(2) as f32 * (TILE_H + GAP);

        // ---- sliders
        let bright = *self.bright.value.lock().unwrap();
        let vol = self.vol.as_ref().map(|v| (v.level(), v.muted()));
        let rows: Vec<(u16, f32, bool)> = [
            bright.map(|b| (BRIGHT, b as f32 / 100.0, false)),
            vol.map(|(l, m)| (VOLUME, l, m)),
        ]
        .into_iter()
        .flatten()
        .filter(|(b, _, _)| self.shown(*b))
        .collect();
        if !rows.is_empty() {
            y += 8.0;
        }
        for (bit, value, muted) in rows {
            let r = Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), ROW_H));
            let a = self.alpha(bit);
            let c = r.center().y;
            let ir = Rect::from_center_size(pos2(r.left() + 18.0, c), vec2(30.0, 30.0));
            let icon = ui.interact(ir, ui.id().with(("slider-icon", bit)), Sense::click());
            if icon.hovered() {
                ui.painter().rect_filled(ir, 8.0, pal.hover);
            }
            let ic = pal.text.gamma_multiply(0.8 * a);
            if bit == BRIGHT {
                quick::paint_sun(ui.painter(), ir.shrink(3.0), ic);
            } else {
                quick::paint_speaker(ui.painter(), ir.shrink(3.0), ic, if muted { None } else { Some(value) });
            }
            let bar = Rect::from_min_max(pos2(r.left() + 48.0, r.top()), pos2(r.right() - 90.0, r.bottom()));
            let set = slider(ui, bar, ui.id().with(("slider", bit)), value, pal, a, !self.edit);
            ui.painter().text(
                pos2(r.right() - 34.0, c),
                Align2::RIGHT_CENTER,
                format!("{:.0}", set.unwrap_or(value) * 100.0),
                FontId::proportional(15.0),
                pal.dim.gamma_multiply(a),
            );
            let cb = Rect::from_center_size(pos2(r.right() - 14.0, c), vec2(28.0, 32.0));
            let cresp = ui.interact(cb, ui.id().with(("slider-more", bit)), Sense::click());
            if cresp.hovered() {
                ui.painter().rect_filled(cb, 8.0, pal.hover);
            }
            paint_chevron(ui.painter(), cb.center(), pal.text.gamma_multiply(0.7 * a), 1.0);
            if self.edit {
                // In edit mode the whole row is one switch.
                if ui.interact(r, ui.id().with(("slider-row", bit)), Sense::click()).clicked() {
                    self.edit_toggle(bit);
                }
            } else {
                if let Some(v) = set {
                    if bit == BRIGHT {
                        self.bright.set((v * 100.0).round() as u32);
                    } else {
                        self.set_volume(v);
                    }
                }
                if icon.clicked() && bit == VOLUME {
                    self.toggle_mute();
                }
                if cresp.clicked() {
                    if bit == BRIGHT {
                        *act = Some(Act::Uri("ms-settings:display"));
                    } else {
                        self.outputs = super::audio::devices(true);
                        self.sessions = super::audio::sessions();
                        self.page = Page::Sound;
                    }
                }
            }
            y += ROW_H;
        }

        // ---- footer
        let f = Rect::from_min_max(pos2(area.left(), area.bottom() - FOOTER_H + 4.0), area.max);
        ui.painter().line_segment([f.left_top(), f.right_top()], Stroke::new(1.0_f32, pal.border));
        let c = f.center().y;
        let mut x = f.right() - 18.0;
        for (tool, tip) in [(2, tr("Power")), (1, tr("Settings")), (0, if self.edit { tr("Done") } else { tr("Choose what is shown") })] {
            let b = Rect::from_center_size(pos2(x, c), vec2(36.0, 36.0));
            let resp = ui.interact(b, ui.id().with(("footer", tool)), Sense::click());
            let lit = (tool == 0 && self.edit) || tool == 1;
            if lit {
                ui.painter().circle_filled(b.center(), 18.0, pal.header);
            }
            if resp.hovered() {
                ui.painter().circle_filled(b.center(), 18.0, pal.hover);
            }
            let col = if tool == 0 && self.edit { pal.accent } else { pal.text.gamma_multiply(0.85) };
            match tool {
                0 => paint_pencil(ui.painter(), b.center(), col),
                1 => paint_sliders(ui.painter(), b.center(), col),
                _ => icons::paint_tool(ui.painter(), b.shrink(8.0), Tool::Power, col),
            }
            if resp.on_hover_text(tip).clicked() {
                match tool {
                    0 => {
                        if self.edit {
                            *act = Some(Act::SaveTiles);
                        }
                        self.edit = !self.edit;
                    }
                    1 => *act = Some(Act::Uri("ms-settings:")),
                    _ => {
                        self.armed = None;
                        self.page = Page::Power;
                    }
                }
            }
            x -= 40.0;
        }
        let name = if self.edit {
            tr("Click what to show or hide").to_string()
        } else {
            let net = st.wired.clone().or(ssid).unwrap_or_else(|| tr("Not connected").into());
            match quick::battery() {
                Some((pct, ch)) => format!("{net}   {}", trf("Battery {}%{}", &[&pct, &if ch { tr(" (charging)") } else { "" }])),
                None => net,
            }
        };
        if !self.edit {
            let ir = Rect::from_center_size(pos2(f.left() + 14.0, c), vec2(16.0, 16.0));
            quick::paint_network(ui.painter(), ir, pal, st.wifi, st.wired.is_some());
        }
        let tx = f.left() + if self.edit { 4.0 } else { 30.0 };
        let g = super::label_wrapped(ui, &name, x - tx, 14.0, pal.dim, 1);
        ui.painter().galley(pos2(tx, c - g.size().y / 2.0), g, pal.dim);
    }

    /// Hidden items show faintly while choosing.
    fn alpha(&self, bit: u16) -> f32 {
        if self.hidden & (1 << bit) != 0 {
            0.35
        } else {
            1.0
        }
    }

    /// While choosing, a click shows or hides the item. True when it did.
    fn edit_toggle(&mut self, bit: u16) -> bool {
        if self.edit {
            self.hidden ^= 1 << bit;
        }
        self.edit
    }

    // ---------------------------------------------------------------- other pages

    /// Back arrow, title and a link to the matching Settings page. Returns the rest.
    fn page_header(&mut self, ui: &mut Ui, pal: &Palette, area: Rect, title: &str, uri: &'static str, act: &mut Option<Act>) -> Rect {
        let r = Rect::from_min_size(area.min, vec2(area.width(), 36.0));
        let back = Rect::from_min_size(r.min, vec2(36.0, 36.0));
        let resp = ui.interact(back, ui.id().with("page-back"), Sense::click());
        ui.painter().circle_filled(back.center(), 18.0, if resp.hovered() { pal.hover } else { pal.header });
        paint_chevron(ui.painter(), back.center(), pal.text, -1.0);
        if resp.on_hover_text(tr("Back")).clicked() {
            self.page = Page::Main;
        }
        ui.painter().text(pos2(back.right() + 12.0, r.center().y), Align2::LEFT_CENTER, title, FontId::proportional(16.0), pal.text);
        let gear = Rect::from_min_size(pos2(r.right() - 36.0, r.top()), vec2(36.0, 36.0));
        let resp = ui.interact(gear, ui.id().with("page-settings"), Sense::click());
        if resp.hovered() {
            ui.painter().circle_filled(gear.center(), 18.0, pal.hover);
        }
        paint_sliders(ui.painter(), gear.center(), pal.text.gamma_multiply(0.85));
        if resp.on_hover_text(tr("Settings")).clicked() {
            *act = Some(Act::Uri(uri));
        }
        Rect::from_min_max(pos2(area.left(), r.bottom() + 12.0), area.max - vec2(0.0, 10.0))
    }

    fn sound_page(&mut self, ui: &mut Ui, pal: &Palette) {
        // Where the sound goes.
        ui.label(egui::RichText::new(tr("Output")).color(pal.dim).size(12.5));
        let mut pick = None;
        for (i, d) in self.outputs.iter().enumerate() {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 38.0), Sense::click());
            surface(ui, r, pal, d.default, resp.hovered(), 1.0);
            let col = if d.default { on_accent(pal.accent) } else { pal.text };
            let g = super::label_wrapped(ui, &d.name, r.width() - 24.0, 13.5, col, 1);
            ui.painter().galley(pos2(r.left() + 12.0, r.center().y - g.size().y / 2.0), g, col);
            if resp.clicked() && !d.default {
                pick = Some(i);
            }
        }
        if let Some(i) = pick {
            super::audio::set_default(&self.outputs[i].id);
            self.outputs = super::audio::devices(true);
            self.sessions = super::audio::sessions();
            self.refresh_volume();
        }
        // Media keys.
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for (k, vk) in quick::MEDIA_KEYS.into_iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(56.0, 36.0), Sense::click());
                surface(ui, r, pal, false, resp.hovered(), 1.0);
                quick::paint_media(ui.painter(), r, k, pal.text);
                let tip = [tr("Previous"), tr("Play / Pause"), tr("Next")][k];
                if resp.on_hover_text(tip).clicked() {
                    quick::media_key(vk);
                }
            }
        });
        // Each app's own volume.
        if !self.sessions.is_empty() {
            ui.add_space(10.0);
            ui.label(egui::RichText::new(tr("Volume mixer")).color(pal.dim).size(12.5));
        }
        for s in &mut self.sessions {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 38.0), Sense::hover());
            let g = super::label_wrapped(ui, &s.name, 130.0, 13.0, pal.text, 1);
            ui.painter().galley(pos2(r.left() + 4.0, r.center().y - g.size().y / 2.0), g, pal.text);
            let bar = Rect::from_min_max(pos2(r.left() + 150.0, r.top()), pos2(r.right() - 48.0, r.bottom()));
            if let Some(v) = slider(ui, bar, ui.id().with(("app-volume", s.pid, s.system)), s.volume, pal, 1.0, true) {
                s.volume = v;
                super::audio::set_session(s.pid, s.system, Some(v), None);
            }
            ui.painter().text(
                pos2(r.right() - 4.0, r.center().y),
                Align2::RIGHT_CENTER,
                format!("{:.0}", s.volume * 100.0),
                FontId::proportional(13.0),
                pal.dim,
            );
        }
    }

    fn power_page(&mut self, ui: &mut Ui, pal: &Palette, body: Rect, act: &mut Option<Act>) {
        let items: [(Tool, &str, Option<Power>); 4] = [
            (Tool::Lock, tr("Lock"), None),
            (Tool::Logout, tr("Log Out"), Some(Power::Logout)),
            (Tool::Refresh, tr("Restart"), Some(Power::Restart)),
            (Tool::Power, tr("Shut Down"), Some(Power::Shutdown)),
        ];
        for (k, (tool, label, p)) in items.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(body.left(), body.top() + k as f32 * (54.0 + 8.0)), vec2(body.width(), 54.0));
            let resp = ui.interact(r, ui.id().with(("power", k)), Sense::click());
            surface(ui, r, pal, false, resp.hovered(), 1.0);
            // Everything but Lock needs a second click within 5 s.
            let armed = p.is_some() && self.armed.is_some_and(|(q, t)| Some(q) == p && t.elapsed() < Duration::from_secs(5));
            icons::paint_tool(ui.painter(), Rect::from_center_size(pos2(r.left() + 26.0, r.center().y), vec2(20.0, 20.0)), tool, pal.text);
            let text = if armed { format!("{label} \u{2013} {}", tr("Sure?")) } else { label.to_string() };
            ui.painter().text(
                pos2(r.left() + 50.0, r.center().y),
                Align2::LEFT_CENTER,
                text,
                FontId::proportional(14.5),
                if armed { pal.danger } else { pal.text },
            );
            if resp.clicked() {
                match p {
                    None => *act = Some(Act::Lock),
                    Some(p) if armed => *act = Some(Act::Power(p)),
                    Some(p) => {
                        self.armed = Some((p, Instant::now()));
                        ui.ctx().request_repaint_after(Duration::from_millis(5050));
                    }
                }
            }
        }
    }
}

// -------------------------------------------------------------------- drawing

/// A tile's background.
fn surface(ui: &Ui, r: Rect, pal: &Palette, on: bool, hovered: bool, alpha: f32) {
    let rounding = 14.0_f32.min(r.height() * 0.3);
    ui.painter().rect_filled(r, rounding, if on { pal.accent } else { pal.header }.gamma_multiply(alpha));
    if hovered {
        ui.painter().rect_filled(r, rounding, pal.hover);
    }
}

/// A horizontal bar with a round handle; the new value while it is moved.
fn slider(ui: &Ui, r: Rect, id: egui::Id, value: f32, pal: &Palette, alpha: f32, enabled: bool) -> Option<f32> {
    let resp = ui.interact(r, id, if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let (x0, x1) = (r.left() + 8.0, r.right() - 8.0);
    let mut v = value.clamp(0.0, 1.0);
    let mut out = None;
    if resp.dragged() || resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            v = ((p.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
            out = Some(v);
        }
    } else if enabled && resp.hovered() {
        let wheel = ui.input(|i| i.raw_scroll_delta.y);
        if wheel != 0.0 {
            v = (v + wheel.signum() * 0.02).clamp(0.0, 1.0);
            out = Some(v);
        }
    }
    let c = r.center().y;
    let x = egui::lerp(x0..=x1, v);
    let bar = |a: f32, b: f32| Rect::from_min_max(pos2(a, c - 3.5), pos2(b, c + 3.5));
    let p = ui.painter();
    p.rect_filled(bar(x0 - 4.0, x1 + 4.0), 3.5, pal.header.gamma_multiply(alpha));
    p.rect_filled(bar(x0 - 4.0, x), 3.5, pal.accent.gamma_multiply(alpha));
    p.circle_filled(pos2(x, c), 10.0, pal.window);
    p.circle_filled(pos2(x, c), if resp.hovered() || resp.dragged() { 8.0 } else { 7.0 }, pal.accent.gamma_multiply(alpha));
    out
}

/// `dir`: 1 points right, -1 left.
fn paint_chevron(p: &egui::Painter, c: Pos2, col: Color32, dir: f32) {
    p.add(Shape::line(
        vec![c + vec2(-2.5 * dir, -6.0), c + vec2(3.0 * dir, 0.0), c + vec2(-2.5 * dir, 6.0)],
        Stroke::new(1.5_f32, col),
    ));
}

/// `dir`: 1 points down, -1 up (the hidden icons arrow).
pub(super) fn paint_chevron_v(p: &egui::Painter, c: Pos2, col: Color32, dir: f32) {
    p.add(Shape::line(
        vec![c + vec2(-6.0, -3.0 * dir), c + vec2(0.0, 3.0 * dir), c + vec2(6.0, -3.0 * dir)],
        Stroke::new(1.5_f32, col),
    ));
}

fn paint_pencil(p: &egui::Painter, c: Pos2, col: Color32) {
    let st = Stroke::new(1.4_f32, col);
    p.add(Shape::closed_line(
        vec![c + vec2(-7.0, 7.0), c + vec2(-6.0, 2.5), c + vec2(3.5, -7.0), c + vec2(7.0, -3.5), c + vec2(-2.5, 6.0)],
        st,
    ));
    p.line_segment([c + vec2(1.0, -4.5), c + vec2(4.5, -1.0)], st);
}

fn paint_sliders(p: &egui::Painter, c: Pos2, col: Color32) {
    let st = Stroke::new(1.4_f32, col);
    for (dy, knob) in [(-4.0, 3.0), (4.0, -3.0)] {
        p.line_segment([c + vec2(-8.0, dy), c + vec2(8.0, dy)], st);
        p.circle_filled(c + vec2(knob, dy), 2.8, col);
    }
}

fn paint_screen(p: &egui::Painter, r: Rect, col: Color32) {
    let c = r.center();
    p.rect_filled(Rect::from_center_size(c - vec2(0.0, 2.0), vec2(18.0, 12.0)), 1.5, col);
    p.rect_filled(Rect::from_center_size(c + vec2(0.0, 5.5), vec2(4.0, 3.0)), 0.0, col);
    p.rect_filled(Rect::from_center_size(c + vec2(0.0, 7.5), vec2(10.0, 1.6)), 0.5, col);
}

fn paint_terminal(p: &egui::Painter, r: Rect, pal: &Palette, a: f32) {
    let r = r.shrink(1.0);
    p.rect_filled(r, 3.0, Color32::from_rgb(0x37, 0x47, 0x4d).gamma_multiply(a));
    p.rect_stroke(r, 3.0, Stroke::new(1.0_f32, pal.border));
    let c = r.center() - vec2(1.0, 0.0);
    p.add(Shape::line(
        vec![c + vec2(-3.0, -5.0), c + vec2(3.0, 0.0), c + vec2(-3.0, 5.0)],
        Stroke::new(1.8_f32, Color32::WHITE.gamma_multiply(a)),
    ));
}

fn paint_monitor(p: &egui::Painter, r: Rect, pal: &Palette, a: f32) {
    let r = r.shrink(1.0);
    p.rect_filled(r, 3.0, Color32::from_rgb(0x37, 0x47, 0x4d).gamma_multiply(a));
    let green = Color32::from_rgb(0x54, 0xc7, 0x7b).gamma_multiply(a);
    // The graph as convex strips between its points.
    let pts = [(0.0, 0.62), (0.25, 0.38), (0.45, 0.6), (0.65, 0.5), (0.85, 0.7), (1.0, 0.58)];
    let at = |(x, y): (f32, f32)| pos2(r.left() + x * r.width(), r.top() + y * r.height());
    for w in pts.windows(2) {
        let (q, s) = (at(w[0]), at(w[1]));
        p.add(Shape::convex_polygon(vec![q, s, pos2(s.x, r.bottom()), pos2(q.x, r.bottom())], green, Stroke::NONE));
    }
    p.rect_stroke(r, 3.0, Stroke::new(1.0_f32, pal.border));
}

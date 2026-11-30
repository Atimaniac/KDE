//! The full-screen start menu: tiles on frosted glass (pinned apps, recently
//! used, system), a grid of all apps and the search over both. An alternative
//! to the launcher window, chosen in Settings.

use super::pins::Pin;
use super::startmenu::{self, AppEntry, Launch};
use super::{MenuCmd, Power};
use crate::i18n::{tr, trf};
use crate::icons::{self, Tool};
use crate::theme::Palette;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Key, Rect, Sense, Stroke, TextureHandle, Ui};
use std::time::{Duration, Instant};

pub const TITLE: &str = "Delfin Start";

const TILE: f32 = 116.0;
const TILE_GAP: f32 = 6.0;
const CELL_H: f32 = 58.0;

/// Calm tile colours; white text reads on all of them.
const COLOURS: [(u8, u8, u8); 8] = [
    (0x5b, 0x8d, 0xb8),
    (0x5a, 0x9a, 0x8e),
    (0xa8, 0x65, 0x72),
    (0x55, 0x6f, 0x90),
    (0x7b, 0x6c, 0xa6),
    (0x9a, 0x7f, 0x4e),
    (0x63, 0x8a, 0x62),
    (0x4d, 0x64, 0x7a),
];

#[derive(Default)]
pub struct FullMenu {
    pub query: String,
    /// All apps instead of the tiles.
    all: bool,
    sel: Option<usize>,
    page: usize,
    focus: bool,
    armed: Option<(Power, Instant)>,
    /// Fading out since then (the menu is closed already).
    pub closing: Option<Instant>,
    pub opened: Option<Instant>,
    pub seen_focus: bool,
}

/// What the menu shows but doesn't own.
pub struct Data<'a> {
    pub apps: &'a [AppEntry],
    pub pins: &'a [Pin],
    pub recent: &'a [String],
}

pub enum Icon {
    Picture(TextureHandle),
    Tool(Tool),
    Folder,
    None,
}

pub enum Act {
    Launch(Launch, Option<String>),
    Menu(MenuCmd),
    Power(Power),
    Lock,
    DelfinSettings,
    Close,
}

#[derive(Clone)]
struct Item {
    name: String,
    target: Launch,
    tool: Option<Tool>,
    /// Counts as "recently used" under its name.
    app: bool,
}

impl FullMenu {
    pub fn open(&mut self) {
        self.query.clear();
        self.all = false;
        self.sel = None;
        self.page = 0;
        self.focus = true;
        self.armed = None;
        self.closing = None;
        self.opened = None;
        self.seen_focus = false;
    }

    /// The tile groups: (caption, items).
    fn groups(d: &Data) -> Vec<(&'static str, Vec<Item>)> {
        let tool_of = |t: &Launch| match t {
            Launch::Cmd(c) if c.eq_ignore_ascii_case("wt.exe") => Some(Tool::Terminal),
            Launch::Cmd(c) => d.apps.iter().find(|a| matches!(&a.target, Launch::Cmd(x) if x.eq_ignore_ascii_case(c))).and_then(|a| a.icon),
            _ => None,
        };
        let pins: Vec<Item> = d
            .pins
            .iter()
            .take(12)
            .map(|p| Item { name: p.name.clone(), target: p.target.clone(), tool: tool_of(&p.target), app: true })
            .collect();
        let recent: Vec<Item> = d
            .recent
            .iter()
            .filter_map(|n| d.apps.iter().find(|a| &a.name == n))
            .take(6)
            .map(|a| Item { name: a.name.clone(), target: a.target.clone(), tool: a.icon, app: true })
            .collect();
        let sys = |name: &str, cmd: &str, tool: Tool| Item { name: name.to_string(), target: Launch::Cmd(cmd.into()), tool: Some(tool), app: false };
        let system = vec![
            sys(tr("This PC"), "delfin", Tool::Desktop),
            sys(tr("Settings"), "ms-settings:", Tool::Gear),
            sys(tr("Task Manager"), "taskmgr.exe", Tool::Details),
            sys(tr("Device Manager"), "devmgmt.msc", Tool::Chip),
            sys(tr("Terminal"), "wt.exe", Tool::Terminal),
            sys(tr("Recycle Bin"), "shell:RecycleBinFolder", Tool::Trash),
        ];
        [(tr("Pinned"), pins), (tr("Recently Used"), recent), (tr("System"), system)]
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .collect()
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        d: &Data,
        icon: &mut dyn FnMut(&egui::Context, &Launch, Option<Tool>) -> Icon,
        menu: &dyn Fn(&str, &Launch) -> Vec<(String, MenuCmd)>,
    ) -> Vec<Act> {
        let mut acts = Vec::new();
        let full = ui.max_rect();
        // Clicking the empty glass closes the menu (everything else lies above).
        let back = ui.interact(full, ui.id().with("glass"), Sense::click());

        // ---- keys
        let (down, up, left, right, enter, esc, pgdn, pgup, wheel) = ui.input(|i| {
            (
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::PageDown),
                i.key_pressed(Key::PageUp),
                i.raw_scroll_delta.y,
            )
        });
        if esc {
            if self.query.is_empty() {
                acts.push(Act::Close);
            } else {
                self.query.clear();
                self.sel = None;
                self.page = 0;
            }
        }

        self.top_bar(ui, pal, full, &mut acts);

        // ---- search and the tiles / all apps switch
        let width = (full.width() - 160.0).clamp(300.0, 1240.0);
        let x0 = full.center().x - width / 2.0;
        let top = full.top() + (full.height() * 0.19).max(70.0);
        let sr = Rect::from_min_size(pos2(full.center().x - 190.0, top), vec2(380.0, 40.0));
        ui.painter().rect(sr, 20.0, pal.header, Stroke::new(1.0_f32, pal.border));
        icons::paint_tool(ui.painter(), Rect::from_center_size(pos2(sr.left() + 22.0, sr.center().y), vec2(18.0, 18.0)), Tool::Search, pal.dim);
        let before = self.query.clone();
        let te = ui.put(
            Rect::from_min_max(pos2(sr.left() + 40.0, sr.top() + 5.0), sr.max - vec2(16.0, 5.0)),
            egui::TextEdit::singleline(&mut self.query)
                .hint_text(tr("Search applications…"))
                .frame(false)
                .font(FontId::proportional(15.0))
                .vertical_align(egui::Align::Center),
        );
        if self.focus || !te.has_focus() && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(_)))) {
            te.request_focus();
            self.focus = false;
        }
        if self.query != before {
            self.sel = (!self.query.trim().is_empty()).then_some(0);
            self.page = 0;
        }
        let query = self.query.trim().to_string();

        let label = if self.all { tr("Tiles") } else { tr("All apps") };
        let sw = Rect::from_min_size(pos2(x0 + width - 130.0, top + 4.0), vec2(130.0, 32.0));
        let resp = ui.interact(sw, ui.id().with("switch"), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(sw, 8.0, pal.hover);
        }
        icons::paint_tool(
            ui.painter(),
            Rect::from_center_size(pos2(sw.left() + 20.0, sw.center().y), vec2(16.0, 16.0)),
            if self.all { Tool::Icons } else { Tool::Details },
            pal.text,
        );
        ui.painter().text(pos2(sw.left() + 38.0, sw.center().y), Align2::LEFT_CENTER, label, FontId::proportional(14.0), pal.text);
        if resp.clicked() {
            self.all = !self.all;
            self.query.clear();
            self.sel = None;
            self.page = 0;
            self.focus = true;
        }

        let body = Rect::from_min_max(pos2(x0, top + 66.0), pos2(x0 + width, full.bottom() - 40.0));
        let mut run: Option<Item> = None;
        let step = |cols: usize, sel: Option<usize>, n: usize| -> Option<usize> {
            if n == 0 {
                return None;
            }
            let Some(s) = sel else { return (down || up || left || right).then_some(0) };
            let mut s = s.min(n - 1);
            if down && s + cols < n {
                s += cols;
            }
            if up && s >= cols {
                s -= cols;
            }
            // In a typed search the side arrows belong to the text.
            if query.is_empty() && right && s + 1 < n {
                s += 1;
            }
            if query.is_empty() && left && s > 0 {
                s -= 1;
            }
            Some(s)
        };

        if query.is_empty() && !self.all {
            // ---------------------------------------------------- tiles
            let groups = Self::groups(d);
            let gw = 3.0 * TILE + 2.0 * TILE_GAP;
            let n: usize = groups.iter().map(|(_, v)| v.len()).sum();
            self.sel = step(3, self.sel, n);
            // Side by side, or fewer in a row on a narrow screen.
            let per_row = (((width + 48.0) / (gw + 48.0)) as usize).clamp(1, 3);
            let k = ((body.width() / gw).min(1.0)).min(1.0);
            let mut base = 0;
            let mut y = body.top();
            for row in groups.chunks(per_row) {
                let gap = if row.len() > 1 { ((width - gw * row.len() as f32) / (row.len() - 1) as f32).clamp(24.0, 90.0) } else { 0.0 };
                let total = gw * row.len() as f32 + gap * (row.len() - 1) as f32;
                let mut x = full.center().x - total * k / 2.0;
                let mut deepest = 0;
                for (caption, items) in row {
                    ui.painter().text(pos2(x + 2.0, y), Align2::LEFT_TOP, *caption, FontId::proportional(13.5), pal.text);
                    for (i, it) in items.iter().enumerate() {
                        let r = Rect::from_min_size(
                            pos2(x + (i % 3) as f32 * (TILE + TILE_GAP) * k, y + 26.0 + (i / 3) as f32 * (TILE + TILE_GAP) * k),
                            vec2(TILE * k, TILE * k),
                        );
                        let on = self.sel == Some(base + i);
                        if let Some(c) = tile(ui, r, it, on, ("tile", base + i), icon, menu) {
                            match c {
                                Click::Run => run = Some(it.clone()),
                                Click::Menu(m) => acts.push(Act::Menu(m)),
                            }
                        }
                        if on && enter {
                            run = Some(it.clone());
                        }
                    }
                    base += items.len();
                    deepest = deepest.max(items.len().div_ceil(3));
                    x += (gw + gap) * k;
                }
                y += 26.0 + deepest as f32 * (TILE + TILE_GAP) * k + 26.0;
            }
        } else {
            // ---------------------------------------------------- all apps / results
            let items: Vec<Item> = if query.is_empty() {
                d.apps.iter().map(entry).collect()
            } else {
                let mut v: Vec<Item> = startmenu::search(d.apps, &query).into_iter().map(|i| entry(&d.apps[i])).collect();
                // The last cell runs the typed text as a command.
                v.push(Item { name: trf("Run \u{201c}{}\u{201d}", &[&query]), target: Launch::Cmd(query.clone()), tool: Some(Tool::Terminal), app: false });
                v
            };
            let cols = ((body.width() / 155.0) as usize).clamp(2, 8);
            let rows = ((body.height() / CELL_H) as usize).clamp(2, 9);
            let per = cols * rows;
            let pages = items.len().div_ceil(per).max(1);
            let sel = step(cols, self.sel, items.len());
            if sel != self.sel {
                self.sel = sel;
                if let Some(s) = sel {
                    self.page = s / per;
                }
            }
            if pgdn || wheel < 0.0 {
                self.page = (self.page + 1).min(pages - 1);
                self.sel = None;
            }
            if pgup || wheel > 0.0 {
                self.page = self.page.saturating_sub(1);
                self.sel = None;
            }
            self.page = self.page.min(pages - 1);
            let cw = body.width() / cols as f32;
            for (i, it) in items.iter().enumerate().skip(self.page * per).take(per) {
                let j = i - self.page * per;
                let r = Rect::from_min_size(
                    pos2(body.left() + (j % cols) as f32 * cw, body.top() + (j / cols) as f32 * CELL_H),
                    vec2(cw - 6.0, CELL_H - 6.0),
                );
                let on = self.sel == Some(i);
                if let Some(c) = cell(ui, r, it, on, pal, ("cell", i), icon, menu) {
                    match c {
                        Click::Run => run = Some(it.clone()),
                        Click::Menu(m) => acts.push(Act::Menu(m)),
                    }
                }
                if on && enter {
                    run = Some(it.clone());
                }
            }
            // ---- pages: dots on the right
            if pages > 1 {
                let h = pages as f32 * 22.0;
                for p in 0..pages {
                    let c = pos2(body.right() + 36.0, body.top() + rows as f32 * CELL_H / 2.0 - h / 2.0 + 11.0 + p as f32 * 22.0);
                    let r = Rect::from_center_size(c, vec2(22.0, 22.0));
                    let resp = ui.interact(r, ui.id().with(("page", p)), Sense::click());
                    let (rad, col) = if p == self.page { (5.0, pal.text) } else { (4.0, pal.dim.gamma_multiply(0.6)) };
                    ui.painter().circle_filled(c, if resp.hovered() { rad + 1.0 } else { rad }, col);
                    if resp.clicked() {
                        self.page = p;
                        self.sel = None;
                    }
                }
            }
        }

        if let Some(it) = run {
            acts.push(Act::Launch(it.target, it.app.then_some(it.name)));
        } else if back.clicked() {
            acts.push(Act::Close);
        }
        acts
    }

    /// Date and time in the middle, Delfin on the left, lock and power on the right.
    fn top_bar(&mut self, ui: &mut Ui, pal: &Palette, full: Rect, acts: &mut Vec<Act>) {
        let y = full.top() + 30.0;
        let now = chrono::Local::now();
        let text = {
            use chrono::{Datelike, Timelike};
            let day = crate::i18n::weekday_name(now.weekday().num_days_from_monday());
            format!("{day}, {} {}   {:02}:{:02}", now.day(), crate::i18n::month_in_date(now.month()), now.hour(), now.minute())
        };
        ui.painter().text(pos2(full.center().x, y), Align2::CENTER_CENTER, text, FontId::proportional(15.0), pal.text);

        let r = Rect::from_center_size(pos2(full.left() + 40.0, y), vec2(40.0, 40.0));
        let resp = ui.interact(r, ui.id().with("delfin"), Sense::click());
        if resp.hovered() {
            ui.painter().circle_filled(r.center(), 20.0, pal.hover);
        }
        super::paint_logo(ui.painter(), r.center(), 11.0, pal);
        if resp.on_hover_text(tr("Delfin Settings")).clicked() {
            acts.push(Act::DelfinSettings);
        }

        let items: [(Tool, &str, Option<Power>); 4] = [
            (Tool::Power, tr("Shut Down"), Some(Power::Shutdown)),
            (Tool::Refresh, tr("Restart"), Some(Power::Restart)),
            (Tool::Logout, tr("Log Out"), Some(Power::Logout)),
            (Tool::Lock, tr("Lock"), None),
        ];
        for (k, (tool, label, p)) in items.into_iter().enumerate() {
            let r = Rect::from_center_size(pos2(full.right() - 40.0 - k as f32 * 48.0, y), vec2(40.0, 40.0));
            let resp = ui.interact(r, ui.id().with(("power", k)), Sense::click());
            let armed = p.is_some() && self.armed.is_some_and(|(q, t)| Some(q) == p && t.elapsed() < Duration::from_secs(5));
            if resp.hovered() || armed {
                ui.painter().circle_filled(r.center(), 20.0, pal.hover);
            }
            icons::paint_tool(ui.painter(), r.shrink(10.0), tool, if armed { pal.danger } else { pal.text });
            if armed {
                let t = format!("{label}: {}", tr("Sure?"));
                ui.painter().text(pos2(full.right() - 24.0, r.bottom() + 12.0), Align2::RIGHT_CENTER, t, FontId::proportional(12.5), pal.danger);
            }
            let tip = if p.is_some() { trf("{} (click twice)", &[&label]) } else { label.to_string() };
            if resp.on_hover_text(tip).clicked() {
                match p {
                    None => acts.push(Act::Lock),
                    Some(p) if armed => acts.push(Act::Power(p)),
                    Some(p) => {
                        self.armed = Some((p, Instant::now()));
                        ui.ctx().request_repaint_after(Duration::from_millis(5050));
                    }
                }
            }
        }
    }
}

fn entry(a: &AppEntry) -> Item {
    Item { name: a.name.clone(), target: a.target.clone(), tool: a.icon, app: true }
}

enum Click {
    Run,
    Menu(MenuCmd),
}

fn colour(name: &str) -> Color32 {
    let h = name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let (r, g, b) = COLOURS[(h % COLOURS.len() as u32) as usize];
    Color32::from_rgba_premultiplied(
        (r as f32 * 0.86) as u8,
        (g as f32 * 0.86) as u8,
        (b as f32 * 0.86) as u8,
        (255.0 * 0.86) as u8,
    )
}

fn paint_icon(ui: &Ui, r: Rect, i: Icon, col: Color32) {
    match i {
        Icon::Picture(t) => {
            ui.painter().image(t.id(), r, super::uv_full(), Color32::WHITE);
        }
        Icon::Tool(t) => icons::paint_tool(ui.painter(), Rect::from_center_size(r.center(), vec2(18.0, 18.0)), t, col),
        Icon::Folder => icons::paint_folder(ui.painter(), r, icons::FOLDER),
        Icon::None => {}
    }
}

fn act(resp: &egui::Response, it: &Item, menu: &dyn Fn(&str, &Launch) -> Vec<(String, MenuCmd)>) -> Option<Click> {
    let mut out = resp.clicked().then_some(Click::Run);
    if it.app {
        resp.context_menu(|ui| {
            for (label, cmd) in menu(&it.name, &it.target) {
                if ui.button(label).clicked() {
                    out = Some(Click::Menu(cmd));
                    ui.close_menu();
                }
            }
        });
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn tile(
    ui: &mut Ui,
    r: Rect,
    it: &Item,
    on: bool,
    id: (&str, usize),
    icon: &mut dyn FnMut(&egui::Context, &Launch, Option<Tool>) -> Icon,
    menu: &dyn Fn(&str, &Launch) -> Vec<(String, MenuCmd)>,
) -> Option<Click> {
    let resp = ui.interact(r, ui.id().with(id), Sense::click());
    ui.painter().rect_filled(r, 6.0, colour(&it.name));
    if resp.hovered() || on {
        ui.painter().rect_filled(r, 6.0, Color32::from_rgba_premultiplied(22, 22, 22, 22));
        ui.painter().rect_stroke(r, 6.0, Stroke::new(1.5_f32, Color32::from_white_alpha(170)));
    }
    let c = pos2(r.center().x, r.top() + r.height() * 0.37);
    ui.painter().circle_filled(c, 26.0, Color32::from_rgba_premultiplied(34, 34, 34, 34));
    let i = icon(ui.ctx(), &it.target, it.tool);
    paint_icon(ui, Rect::from_center_size(c, vec2(32.0, 32.0)), i, Color32::WHITE);
    let g = super::label_wrapped(ui, &it.name, r.width() - 10.0, 12.5, Color32::WHITE, 2);
    ui.painter().galley(pos2(r.center().x - g.size().x / 2.0, r.bottom() - 7.0 - g.size().y), g, Color32::WHITE);
    act(&resp, it, menu)
}

#[allow(clippy::too_many_arguments)]
fn cell(
    ui: &mut Ui,
    r: Rect,
    it: &Item,
    on: bool,
    pal: &Palette,
    id: (&str, usize),
    icon: &mut dyn FnMut(&egui::Context, &Launch, Option<Tool>) -> Icon,
    menu: &dyn Fn(&str, &Launch) -> Vec<(String, MenuCmd)>,
) -> Option<Click> {
    let resp = ui.interact(r, ui.id().with(id), Sense::click());
    if on {
        ui.painter().rect_filled(r, 10.0, pal.select);
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 10.0, pal.header);
    }
    let i = icon(ui.ctx(), &it.target, it.tool);
    paint_icon(ui, Rect::from_center_size(pos2(r.left() + 26.0, r.center().y), vec2(30.0, 30.0)), i, pal.text);
    let g = super::label_wrapped(ui, &it.name, r.width() - 56.0, 13.0, pal.text, 2);
    ui.painter().galley(pos2(r.left() + 48.0, r.center().y - g.size().y / 2.0), g, pal.text);
    act(&resp, it, menu)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct T {
        ctx: egui::Context,
        m: FullMenu,
        t: f64,
        apps: Vec<AppEntry>,
        pins: Vec<Pin>,
    }

    impl T {
        fn new() -> Self {
            let app = |n: &str| AppEntry { name: n.into(), folder: String::new(), target: Launch::Cmd(format!("{n}.exe")), icon: None, desc: String::new() };
            let mut t = T {
                ctx: egui::Context::default(),
                m: FullMenu::default(),
                t: 0.0,
                apps: (0..120).map(|i| app(&format!("App {i:03}"))).collect(),
                pins: vec![Pin::new("Pinned one".into(), Launch::Cmd("pinned.exe".into()))],
            };
            t.m.open();
            t.step(vec![]);
            t.step(vec![]);
            t
        }
        fn step(&mut self, ev: Vec<egui::Event>) -> Vec<Act> {
            self.t += 0.5;
            let inp = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1080.0))),
                time: Some(self.t),
                events: ev,
                focused: true,
                ..Default::default()
            };
            let mut got = Vec::new();
            let recent = vec!["App 005".to_string()];
            let (m, apps, pins) = (&mut self.m, &self.apps, &self.pins);
            let _ = self.ctx.run(inp, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |ui| {
                    let d = Data { apps, pins, recent: &recent };
                    got = m.ui(ui, &crate::theme::shell_palette(true), &d, &mut |_, _, _| Icon::None, &|_, _| Vec::new());
                });
            });
            got
        }
        fn key(&mut self, key: Key) -> Vec<Act> {
            self.step(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }])
        }
        fn click(&mut self, x: f32, y: f32) -> Vec<Act> {
            let p = pos2(x, y);
            let b = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.step(vec![egui::Event::PointerMoved(p)]);
            self.step(vec![egui::Event::PointerMoved(p)]);
            let mut a = self.step(vec![b(true)]);
            a.extend(self.step(vec![b(false)]));
            a
        }
    }

    fn launched(a: &[Act]) -> Option<(String, Option<String>)> {
        a.iter().find_map(|a| match a {
            Act::Launch(Launch::Cmd(c), n) => Some((c.clone(), n.clone())),
            _ => None,
        })
    }

    #[test]
    fn search_and_enter() {
        let mut t = T::new();
        t.step(vec![egui::Event::Text("app 017".into())]);
        assert_eq!(t.m.query, "app 017");
        let a = t.key(Key::Enter);
        assert_eq!(launched(&a), Some(("App 017.exe".into(), Some("App 017".into()))));
        // Nothing found: Enter runs the text, and it isn't remembered as an app.
        let mut t = T::new();
        t.step(vec![egui::Event::Text("cmd /k dir".into())]);
        assert_eq!(launched(&t.key(Key::Enter)), Some(("cmd /k dir".into(), None)));
    }

    #[test]
    fn arrows_on_tiles() {
        let mut t = T::new();
        assert!(t.key(Key::Enter).is_empty(), "nothing is selected at first");
        t.key(Key::ArrowDown);
        assert_eq!(launched(&t.key(Key::Enter)).unwrap().0, "pinned.exe");
        t.key(Key::ArrowRight);
        assert_eq!(launched(&t.key(Key::Enter)).unwrap().0, "App 005.exe");
    }

    #[test]
    fn escape_clears_then_closes() {
        let mut t = T::new();
        t.step(vec![egui::Event::Text("x".into())]);
        assert!(t.key(Key::Escape).is_empty());
        assert!(t.m.query.is_empty());
        assert!(t.key(Key::Escape).iter().any(|a| matches!(a, Act::Close)));
    }

    #[test]
    fn clicks() {
        // The empty glass closes.
        assert!(T::new().click(40.0, 1000.0).iter().any(|a| matches!(a, Act::Close)));
        // Shutting down needs a second click, and the click isn't "outside".
        let mut t = T::new();
        assert!(t.click(1880.0, 30.0).is_empty());
        assert!(t.click(1880.0, 30.0).iter().any(|a| matches!(a, Act::Power(Power::Shutdown))));
        assert!(T::new().click(1880.0 - 3.0 * 48.0, 30.0).iter().any(|a| matches!(a, Act::Lock)));
        // All apps, its first cell, then the next page.
        let mut t = T::new();
        let (x0, w, top) = (960.0 - 620.0, 1240.0, 1080.0 * 0.19);
        assert!(t.click(x0 + w - 60.0, top + 20.0).is_empty());
        assert_eq!(launched(&t.click(x0 + 40.0, top + 66.0 + 20.0)).unwrap().0, "App 000.exe");
        t.key(Key::PageDown);
        assert_eq!(launched(&t.click(x0 + 40.0, top + 66.0 + 20.0)).unwrap().0, "App 072.exe");
    }

    #[test]
    fn small_screen_fits() {
        // Doesn't panic or lose the search box on a small display.
        let mut m = FullMenu::default();
        m.open();
        let ctx = egui::Context::default();
        for size in [vec2(800.0, 600.0), vec2(640.0, 360.0)] {
            let inp = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)), ..Default::default() };
            let _ = ctx.run(inp, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    m.ui(ui, &crate::theme::shell_palette(true), &Data { apps: &[], pins: &[], recent: &[] }, &mut |_, _, _| Icon::None, &|_, _| Vec::new());
                });
            });
        }
    }
}

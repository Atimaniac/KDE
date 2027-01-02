//! `delfin.exe --welcome`: what one wants to choose first. The shell opens it
//! once on a new PC; everything in it is also in the settings.

use crate::config::{Config, ACCENTS};
use crate::i18n::{lang, set_lang, tr, Lang};
use crate::shell::keymap::{self, Shortcuts};
use crate::shell::panelcfg::PanelCfg;
use crate::ui::{Welcome, WelcomeText};
use slint::{ComponentHandle, SharedString};

/// The bars: (side of the panel, side of the dock).
const LAYOUTS: [(u8, u8); 3] = [(3, 0), (3, 1), (0, 0)];

fn file() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join("delfin").join("welcomed"))
}

/// Nobody has set anything here yet, and it wasn't shown.
pub fn wanted() -> bool {
    let Some(f) = file() else { return false };
    !f.exists() && ["panel.ini", "config.ini"].iter().all(|n| !f.with_file_name(n).exists())
}

/// It was seen (or there is nothing to see).
pub fn seen() {
    if let Some(f) = file().filter(|f| !f.exists()) {
        let _ = std::fs::create_dir_all(f.parent().unwrap_or(&f));
        let _ = std::fs::write(f, "1");
    }
}

fn texts() -> WelcomeText {
    let t = |s: &'static str| SharedString::from(tr(s));
    let all = |v: &[&'static str]| crate::ui::list(v.iter().map(|s| SharedString::from(tr(s))).collect());
    let keys = Shortcuts::load();
    // (With the keys that are set now.)
    let shown = [("Launcher", "launcher"), ("App library", "library"), ("Workspaces", "workspaces"), ("Tile windows automatically", "tiling"), ("Terminal", "terminal"), ("Screenshot", "screenshot"), ("Window switcher", "switcher")];
    let (mut names, mut chords) = (Vec::new(), Vec::new());
    for (title, id) in shown {
        let action = keymap::GROUPS.iter().flat_map(|g| g.1).find(|a| a.id == id);
        if let Some(k) = action.and_then(|a| keys.keys(a).first().copied()) {
            names.push(t(title));
            chords.push(SharedString::from(k.write()));
        }
    }
    WelcomeText {
        title: t("Welcome to Delfin"),
        heads: all(&["Welcome to Delfin", "Colours", "Panel and dock", "How windows behave", "Good to know"]),
        notes: all(&["The COSMIC desktop on Windows. A few questions, then it is yours.", "They change at once; the settings have more.", "Where they are. Both can be changed later, piece by piece.", "", "These keys are the quickest way."]),
        back: t("Back"),
        next: t("Next"),
        skip: t("Skip"),
        start: t("Done"),
        dark: t("Dark"),
        light: t("Light"),
        accent: t("Accent colour"),
        frost: t("Frosted glass"),
        frost_note: t("The blurred wallpaper shows through. Needs a little more of the computer"),
        layouts: all(&["Panel at the top, dock at the bottom", "Panel at the top, dock on the left", "Both at the bottom"]),
        tiling: t("Tile windows automatically"),
        tiling_note: t("Windows share the screen side by side (Win+Y)"),
        wrap: t("Workspaces go around"),
        wrap_note: t("After the last one comes the first"),
        clicks: t("Open files with one click"),
        clicks_note: t("In the file manager and on the desktop"),
        keys: crate::ui::list(names),
        chords: crate::ui::list(chords),
    }
}

fn show(ui: &Welcome) {
    let (c, p) = (Config::load(), PanelCfg::load());
    ui.set_language((lang() == Lang::Pl) as i32);
    ui.set_dark(c.dark);
    ui.set_accents(crate::ui::list(ACCENTS.iter().map(|a| if c.dark { a.1 } else { a.2 }).map(|v| slint::Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8)).collect()));
    ui.set_accent(c.accent as i32);
    ui.set_frost(c.frost);
    ui.set_layout(LAYOUTS.iter().position(|l| *l == (p.bar.side, p.dock.side)).map_or(-1, |i| i as i32));
    ui.set_tiling(p.tiling);
    ui.set_wrap(p.wrap);
    ui.set_one_click(c.one_click);
}

fn look(f: impl FnOnce(&mut Config)) {
    let mut c = Config::load();
    f(&mut c);
    c.save();
    crate::theme::notify_shell();
    crate::glass::reload();
}

fn panel(f: impl FnOnce(&mut PanelCfg)) {
    PanelCfg::change(f);
    crate::theme::notify_shell();
}

pub fn run() -> Result<(), slint::PlatformError> {
    seen();
    let ui = Welcome::new()?;
    let title = tr("Welcome to Delfin");
    ui.set_texts(texts());
    show(&ui);
    macro_rules! on {
        ($name:ident, |$v:ident| $do:expr) => {{
            let weak = ui.as_weak();
            ui.$name(move |$v| {
                $do;
                if let Some(ui) = weak.upgrade() {
                    show(&ui);
                }
            });
        }};
    }
    on!(on_dark_picked, |v| {
        look(|c| c.dark = v);
        crate::settings::sys::set_windows_light(!v)
    });
    on!(on_accent_picked, |v| look(|c| {
        c.accent = v.clamp(0, ACCENTS.len() as i32 - 1) as u8;
        c.own.iter_mut().for_each(|o| o.accent = None);
    }));
    on!(on_frost_picked, |v| look(|c| c.frost = v));
    on!(on_layout_picked, |v| panel(|p| (p.bar.side, p.dock.side) = LAYOUTS[v.clamp(0, 2) as usize]));
    on!(on_tiling_picked, |v| panel(|p| p.tiling = v));
    on!(on_wrap_picked, |v| panel(|p| p.wrap = v));
    on!(on_click_picked, |v| look(|c| c.one_click = v));
    let weak = ui.as_weak();
    ui.on_language_picked(move |v| {
        set_lang(if v == 1 { Lang::Pl } else { Lang::En });
        crate::theme::notify_shell();
        if let Some(ui) = weak.upgrade() {
            let h = crate::ui::own_window(&ui.get_texts().title);
            let mut t = texts();
            // (Its window is known by the title: that one stays.)
            if h.is_some() {
                t.title = ui.get_texts().title;
            }
            ui.set_texts(t);
            show(&ui);
        }
    });
    ui.on_done(|| drop(slint::quit_event_loop()));

    ui.window().set_size(slint::LogicalSize::new(760.0, 580.0));
    crate::ui::centre(ui.window(), 760.0, 580.0);
    crate::glass::dress(&ui);
    ui.show()?;
    crate::ui::own_title_bar(&ui, title);
    slint::run_event_loop()
}

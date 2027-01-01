//! Delfin's Properties window for a program, shortcut or any file
//! (`delfin.exe --props <path>`): General, Shortcut, Compatibility and
//! Details, like Windows' property sheet, in Delfin's own look.

mod sys;

use crate::i18n::{tr, trf};
use crate::ui::{Info, Properties, PropsText};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;
use sys::Shortcut;

/// Windows versions for "Run this program in compatibility mode for".
const MODES: [(&str, &str); 5] = [
    ("WINXPSP3", "Windows XP (Service Pack 3)"),
    ("VISTASP2", "Windows Vista (Service Pack 2)"),
    ("WIN7RTM", "Windows 7"),
    ("WIN8RTM", "Windows 8"),
    ("WIN81RTM", "Windows 8.1"),
];
const ADMIN: &str = "RUNASADMIN";
const NO_FSO: &str = "DISABLEDXMAXIMIZEDWINDOWEDMODE";
const COLOR16: &str = "16BITCOLOR";
const RES640: &str = "640X480";
/// High DPI scaling override: none, Application, System, System (Enhanced).
const DPI: [&[&str]; 4] = [&[], &["HIGHDPIAWARE"], &["DPIUNAWARE"], &["GDIDPISCALING", "DPIUNAWARE"]];

#[derive(Clone, PartialEq, Default)]
struct Compat {
    mode: Option<usize>,
    admin: bool,
    no_fso: bool,
    color16: bool,
    res640: bool,
    dpi: usize,
    /// Flags Delfin doesn't show, kept as they are.
    other: Vec<String>,
}

impl Compat {
    fn parse(flags: &[String]) -> Self {
        let has = |f: &str| flags.iter().any(|x| x == f);
        let dpi = if has("GDIDPISCALING") && has("DPIUNAWARE") {
            3
        } else if has("DPIUNAWARE") {
            2
        } else if has("HIGHDPIAWARE") {
            1
        } else {
            0
        };
        let known = |f: &str| {
            MODES.iter().any(|(m, _)| *m == f) || [ADMIN, NO_FSO, COLOR16, RES640, "HIGHDPIAWARE", "DPIUNAWARE", "GDIDPISCALING"].contains(&f)
        };
        Compat {
            mode: MODES.iter().position(|(m, _)| has(m)),
            admin: has(ADMIN),
            no_fso: has(NO_FSO),
            color16: has(COLOR16),
            res640: has(RES640),
            dpi,
            other: flags.iter().filter(|f| !known(f)).cloned().collect(),
        }
    }

    fn flags(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        if let Some(m) = self.mode {
            v.push(MODES[m].0.into());
        }
        for (on, f) in [(self.admin, ADMIN), (self.no_fso, NO_FSO), (self.color16, COLOR16), (self.res640, RES640)] {
            if on {
                v.push(f.into());
            }
        }
        v.extend(DPI[self.dpi].iter().map(|s| s.to_string()));
        v.extend(self.other.iter().cloned());
        v
    }
}

/// "Run" of a shortcut, in the order the list shows: normal, minimised, maximised.
const SHOW: [i32; 3] = [1, 7, 3];

struct Props {
    ui: Properties,
    path: PathBuf,
    /// Name as edited (without ".lnk" / ".url" for shortcuts, like Windows).
    name: String,
    orig_name: String,
    hidden_ext: Option<String>,
    attrs: u32,
    readonly: bool,
    hidden: bool,
    /// The program (the file itself, or what a shortcut points to).
    program: Option<PathBuf>,
    /// As saved, and as edited.
    link: Option<(Shortcut, Shortcut)>,
    compat: Option<(Compat, Compat)>,
}

fn display_name(p: &Path) -> String {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "lnk" || ext == "url" {
        p.file_stem()
    } else {
        p.file_name()
    }
    .map(|s| s.to_string_lossy().into_owned())
    .unwrap_or_else(|| p.display().to_string())
}

fn is_program(p: &Path) -> bool {
    p.extension().is_some_and(|e| ["exe", "com", "scr"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn when(t: std::io::Result<SystemTime>) -> String {
    t.map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%d.%m.%Y, %H:%M:%S").to_string()).unwrap_or_else(|_| "—".into())
}

fn size_text(n: u64) -> String {
    let human = if n < 1024 {
        format!("{n} B")
    } else {
        let mut v = n as f64;
        let mut unit = "B";
        for u in ["KB", "MB", "GB", "TB"] {
            if v < 1024.0 {
                break;
            }
            v /= 1024.0;
            unit = u;
        }
        format!("{v:.1} {unit}")
    };
    // 1 234 567 bytes
    let digits = n.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push('\u{202f}');
        }
        grouped.push(c);
    }
    trf("{} ({} bytes)", &[&human, &grouped])
}

fn open_folder(dir: &Path) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg(dir).spawn();
    }
}

fn infos(rows: Vec<(String, String)>) -> ModelRc<Info> {
    ModelRc::new(VecModel::from(rows.into_iter().map(|(l, v)| Info { label: l.into(), value: v.into() }).collect::<Vec<_>>()))
}

fn strings(v: &[&str]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(v.iter().map(|s| SharedString::from(*s)).collect::<Vec<_>>()))
}

impl Props {
    /// Read everything about the file and fill the window.
    fn load(ui: Properties, path: PathBuf) -> Self {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let hidden_ext = (ext == "lnk" || ext == "url").then(|| format!(".{ext}"));
        let link = (ext == "lnk").then(|| sys::read_shortcut(&path)).flatten().map(|s| (s.clone(), s));
        let program = match &link {
            Some((s, _)) if !s.target.is_empty() => Some(sys::expand(&s.target)),
            _ if is_program(&path) => Some(path.clone()),
            _ => None,
        };
        let compat = program.as_ref().filter(|p| is_program(p)).map(|p| {
            let c = Compat::parse(&sys::compat_flags(p));
            (c.clone(), c)
        });
        let attrs = sys::attributes(&path);
        let name = display_name(&path);
        let type_name = sys::type_name(&path);
        let meta = std::fs::metadata(&path).ok();
        let arch = program.as_deref().and_then(sys::architecture);
        let version = program.as_deref().map(sys::version_info).unwrap_or_default();

        // ---- header and tabs
        if let Some(img) = crate::fileicons::icon_pixels(&path, 2).and_then(|(w, h, px)| crate::slint_shell::image_from_rgba(w, h, &px)) {
            ui.set_file_icon(img);
        }
        ui.set_name(name.clone().into());
        ui.set_type_name(type_name.clone().into());
        let mut tabs = vec![(0, tr("General"))];
        if link.is_some() {
            tabs.push((1, tr("Shortcut")));
        }
        if compat.is_some() {
            tabs.push((2, tr("Compatibility")));
        }
        if !version.is_empty() || arch.is_some() {
            tabs.push((3, tr("Details")));
        }
        ui.set_tab_names(strings(&tabs.iter().map(|t| t.1).collect::<Vec<_>>()));
        ui.set_tab_pages(ModelRc::new(VecModel::from(tabs.iter().map(|t| t.0).collect::<Vec<i32>>())));

        // ---- General
        let mut file = vec![(tr("Type").to_string(), type_name)];
        if let Some(dir) = path.parent() {
            file.push((tr("Location").to_string(), dir.display().to_string()));
        }
        if let Some(m) = meta.as_ref().filter(|m| m.is_file()) {
            file.push((tr("Size").to_string(), size_text(m.len())));
        }
        if let (Some(a), true) = (arch, program.as_deref() == Some(path.as_path())) {
            let bits = if a == "x86" || a == "ARM" { tr("32-bit program") } else { tr("64-bit program") };
            file.push((tr("Program").to_string(), format!("{bits} ({a})")));
        }
        ui.set_file_rows(infos(file));
        ui.set_has_location(path.parent().is_some());
        if let Some(m) = &meta {
            ui.set_date_rows(infos(vec![
                (tr("Created").to_string(), when(m.created())),
                (tr("Modified").to_string(), when(m.modified())),
                (tr("Accessed").to_string(), when(m.accessed())),
            ]));
        }

        // ---- Details
        let mut details: Vec<(String, String)> = version.iter().map(|(k, v)| (tr(k).to_string(), v.clone())).collect();
        if let Some(a) = arch {
            details.push((tr("Architecture").to_string(), a.to_string()));
        }
        if let Some(p) = &program {
            details.push((tr("Path").to_string(), p.display().to_string()));
        }
        ui.set_detail_rows(infos(details));

        ui.set_run_names(strings(&[tr("Normal window"), tr("Minimized"), tr("Maximized")]));
        ui.set_mode_names(strings(&MODES.map(|m| m.1)));
        ui.set_dpi_names(strings(&[tr("Windows decides (default)"), tr("Application"), tr("System"), tr("System (Enhanced)")]));
        if let Some(exe) = &program {
            ui.set_compat_note(trf("These settings apply to {}", &[&exe.display()]).into());
        }

        let p = Props {
            ui,
            name: name.clone(),
            orig_name: name,
            hidden_ext,
            attrs,
            readonly: attrs & sys::READONLY != 0,
            hidden: attrs & sys::HIDDEN != 0,
            program,
            link,
            compat,
            path,
        };
        p.show_edits();
        p
    }

    /// Put what can be edited into the window (at the start, and after "Reset all").
    fn show_edits(&self) {
        let ui = &self.ui;
        ui.set_read_only(self.readonly);
        ui.set_hidden(self.hidden);
        if let Some((_, s)) = &self.link {
            ui.set_target(s.target.clone().into());
            ui.set_arguments(s.args.clone().into());
            ui.set_start_in(s.workdir.clone().into());
            ui.set_comment(s.comment.clone().into());
            ui.set_run(SHOW.iter().position(|v| *v == s.show).unwrap_or(0) as i32);
            let hk = sys::hotkey_text(s.hotkey);
            ui.set_hotkey(if hk.is_empty() { tr("None").into() } else { hk.into() });
        }
        if let Some((_, c)) = &self.compat {
            ui.set_mode_on(c.mode.is_some());
            ui.set_mode(c.mode.unwrap_or(2) as i32);
            ui.set_admin(c.admin);
            ui.set_no_fso(c.no_fso);
            ui.set_color16(c.color16);
            ui.set_res640(c.res640);
            ui.set_dpi(c.dpi as i32);
        }
        self.show_state();
    }

    /// What depends on the edits: "Apply", and the buttons about the shortcut's target.
    fn show_state(&self) {
        self.ui.set_dirty(self.dirty());
        if let Some((_, s)) = &self.link {
            let target = sys::expand(&s.target);
            self.ui.set_target_has_folder(target.parent().is_some_and(|d| d.is_dir()));
            self.ui.set_target_is_file(target.is_file());
        }
    }

    /// Something was edited in the window: take it over.
    fn read_edits(&mut self) {
        let ui = &self.ui;
        self.name = ui.get_name().to_string();
        self.readonly = ui.get_read_only();
        self.hidden = ui.get_hidden();
        if let Some((_, s)) = &mut self.link {
            s.target = ui.get_target().to_string();
            s.args = ui.get_arguments().to_string();
            s.workdir = ui.get_start_in().to_string();
            s.comment = ui.get_comment().to_string();
            s.show = SHOW[(ui.get_run().max(0) as usize).min(SHOW.len() - 1)];
        }
        if let Some((_, c)) = &mut self.compat {
            c.mode = ui.get_mode_on().then_some((ui.get_mode().max(0) as usize).min(MODES.len() - 1));
            c.admin = ui.get_admin();
            c.no_fso = ui.get_no_fso();
            c.color16 = ui.get_color16();
            c.res640 = ui.get_res640();
            c.dpi = (ui.get_dpi().max(0) as usize).min(DPI.len() - 1);
        }
        self.show_state();
    }

    fn dirty(&self) -> bool {
        self.name.trim() != self.orig_name
            || self.readonly != (self.attrs & sys::READONLY != 0)
            || self.hidden != (self.attrs & sys::HIDDEN != 0)
            || self.link.as_ref().is_some_and(|(a, b)| a != b)
            || self.compat.as_ref().is_some_and(|(a, b)| a != b)
    }

    /// Save everything that changed. Returns false (with a message) on failure.
    fn apply(&mut self) -> bool {
        let mut errors: Vec<String> = Vec::new();
        if let Some((orig, edit)) = &mut self.link {
            if orig != edit {
                if sys::write_shortcut(&self.path, edit) {
                    *orig = edit.clone();
                    if !edit.target.is_empty() {
                        self.program = Some(sys::expand(&edit.target));
                    }
                } else {
                    errors.push(tr("The shortcut could not be saved.").to_string());
                }
            }
        }
        if let (Some((orig, edit)), Some(exe)) = (&mut self.compat, &self.program) {
            if orig != edit {
                if sys::set_compat_flags(exe, &edit.flags()) {
                    *orig = edit.clone();
                } else {
                    errors.push(tr("The compatibility settings could not be saved.").to_string());
                }
            }
        }
        let want = (self.attrs & !(sys::READONLY | sys::HIDDEN))
            | if self.readonly { sys::READONLY } else { 0 }
            | if self.hidden { sys::HIDDEN } else { 0 };
        if want != self.attrs {
            if sys::set_attributes(&self.path, if want == 0 { 0x80 } else { want }) {
                self.attrs = want;
            } else {
                errors.push(tr("The attributes could not be changed.").to_string());
            }
        }
        let new_name = self.name.trim().to_string();
        if new_name != self.orig_name && !new_name.is_empty() {
            let file = format!("{new_name}{}", self.hidden_ext.as_deref().unwrap_or(""));
            let to = self.path.with_file_name(file);
            match std::fs::rename(&self.path, &to) {
                Ok(()) => {
                    self.path = to;
                    self.orig_name = new_name;
                }
                Err(e) => errors.push(trf("Could not rename: {}", &[&e])),
            }
        }
        let ok = errors.is_empty();
        self.ui.set_message(if ok { tr("Saved.").into() } else { errors.join(" ").into() });
        self.ui.set_message_is_error(!ok);
        self.show_state();
        ok
    }
}

pub fn run(path: PathBuf) -> Result<(), slint::PlatformError> {
    let ui = Properties::new()?;
    let title = trf("Properties: {}", &[&display_name(&path)]);
    ui.set_window_title(title.clone().into());
    ui.set_texts(PropsText {
        file: tr("File").into(),
        dates: tr("Dates").into(),
        attributes: tr("Attributes").into(),
        read_only: tr("Read-only").into(),
        hidden: tr("Hidden").into(),
        open_location: tr("Open file location").into(),
        shortcut: tr("Shortcut").into(),
        target: tr("Target").into(),
        arguments: tr("Arguments").into(),
        start_in: tr("Start in").into(),
        run: tr("Run").into(),
        comment: tr("Comment").into(),
        shortcut_key: tr("Shortcut key").into(),
        program_properties: tr("Properties of the program").into(),
        compat_mode: tr("Compatibility mode").into(),
        compat_mode_on: tr("Run this program in compatibility mode for:").into(),
        settings: tr("Settings").into(),
        admin: tr("Run this program as an administrator").into(),
        no_fso: tr("Disable fullscreen optimizations").into(),
        color16: tr("Reduced color mode (16-bit)").into(),
        res640: tr("Run in 640 × 480 screen resolution").into(),
        dpi: tr("High DPI scaling").into(),
        dpi_note: tr("Override high DPI scaling, performed by:").into(),
        reset: tr("Reset all").into(),
        program: tr("Program").into(),
        ok: "OK".into(),
        cancel: tr("Cancel").into(),
        apply: tr("Apply").into(),
    });
    let props = Rc::new(RefCell::new(Props::load(ui.clone_strong(), path)));

    let p = props.clone();
    ui.on_changed(move || p.borrow_mut().read_edits());
    let p = props.clone();
    ui.on_open_location(move || {
        if let Some(dir) = p.borrow().path.parent() {
            open_folder(dir);
        }
    });
    let p = props.clone();
    ui.on_open_target_location(move || {
        if let Some((_, s)) = &p.borrow().link {
            if let Some(dir) = sys::expand(&s.target).parent().filter(|d| d.is_dir()) {
                open_folder(dir);
            }
        }
    });
    let p = props.clone();
    ui.on_target_properties(move || {
        if let (Some((_, s)), Ok(exe)) = (&p.borrow().link, std::env::current_exe()) {
            let _ = std::process::Command::new(exe).arg("--props").arg(sys::expand(&s.target)).spawn();
        }
    });
    let p = props.clone();
    ui.on_reset_compat(move || {
        let mut p = p.borrow_mut();
        if let Some((_, c)) = &mut p.compat {
            *c = Compat { other: c.other.clone(), ..Default::default() };
        }
        p.show_edits();
    });
    let p = props.clone();
    ui.on_apply(move || {
        p.borrow_mut().apply();
    });
    let (p, weak) = (props.clone(), ui.as_weak());
    ui.on_ok(move || {
        let mut p = p.borrow_mut();
        if !p.dirty() || p.apply() {
            if let Some(ui) = weak.upgrade() {
                let _ = ui.hide();
            }
        }
    });
    let weak = ui.as_weak();
    ui.on_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
    });

    ui.window().set_size(slint::LogicalSize::new(500.0, 660.0));
    crate::ui::centre(ui.window(), 500.0, 620.0);
    crate::glass::dress(&ui);
    ui.show()?;
    crate::ui::own_title_bar(&ui, &title);
    slint::run_event_loop()
}

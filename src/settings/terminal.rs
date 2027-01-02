//! The terminal: profiles, colours, keys.

use super::keys::For;
use super::rows::{Ev, Rows};
use super::{ico, sys, Settings};
use crate::i18n::tr;
use crate::shell::keymap;
use crate::term::prefs::{self, Prefs, Profile, BINDS};
use crate::ui::SetRow;

#[derive(Default)]
pub struct Terminal {
    /// Names of the colour schemes there are, and of the shells.
    schemes: Vec<String>,
    shells: Vec<(String, String)>,
    prefs: Prefs,
    /// The profile being changed (its number; None: a new one), and what it is now.
    pub(super) draft: Option<(Option<usize>, Profile)>,
}

fn field(title: &str, text: &str) -> SetRow {
    SetRow { kind: 6, title: title.into(), value_text: text.into(), enabled: true, ..Default::default() }
}

impl Settings {
    pub(super) fn read_terminal(&mut self) {
        self.terminal = Terminal {
            schemes: prefs::schemes().into_iter().map(|s| s.name).collect(),
            shells: crate::term::shells::all().into_iter().map(|s| (s.name.clone(), if s.own { format!("profile:{}", s.name) } else { s.command })).collect(),
            prefs: Prefs::load(),
            draft: self.terminal.draft.take(),
        };
    }

    fn change_term(&mut self, f: impl FnOnce(&mut Prefs)) {
        Prefs::change(f);
        self.read_terminal();
    }

    /// The form opens or closes: all rows anew (a field keeps its text otherwise).
    fn edit_profile(&mut self, draft: Option<(Option<usize>, Profile)>) {
        self.terminal.draft = draft;
        self.shown = None;
    }

    pub(super) fn terminal_page(&mut self, b: &mut Rows) {
        let p = self.terminal.prefs.clone();
        let of_theme = || tr("Of the theme").to_string();
        if let Some((which, d)) = self.terminal.draft.clone() {
            b.section(if which.is_some() { tr("Change the profile") } else { tr("New profile") });
            fn put(s: &mut Settings, e: Ev, to: impl FnOnce(&mut Profile, String)) {
                if let (Ev::Text(t), Some(d)) = (e, s.terminal.draft.as_mut()) {
                    to(&mut d.1, t);
                }
            }
            b.push(field(tr("Name"), &d.name), |s, e| put(s, e, |d, t| d.name = t));
            b.push(field(tr("Command, for example: ssh me@server"), &d.command), |s, e| put(s, e, |d, t| d.command = t));
            b.push(field(tr("Folder it begins in (empty: as usual)"), &d.folder), |s, e| put(s, e, |d, t| d.folder = t));
            let names: Vec<String> = std::iter::once(of_theme()).chain(self.terminal.schemes.iter().cloned()).collect();
            let now = self.terminal.schemes.iter().position(|n| *n == d.scheme).map_or(0, |i| i + 1);
            b.choice(ico::BRUSH, tr("Colours"), "", names, now, true, |s, i| {
                let name = i.checked_sub(1).and_then(|i| s.terminal.schemes.get(i).cloned()).unwrap_or_default();
                if let Some(d) = s.terminal.draft.as_mut() {
                    d.1.scheme = name;
                }
            });
            b.switch(ico::TERMINAL, tr("Stays open when the program has ended"), "", d.hold, |s, on| {
                if let Some(d) = s.terminal.draft.as_mut() {
                    d.1.hold = on;
                }
            });
            let r = SetRow { kind: 1, control: 6, icon: ico::PLUS.into(), title: tr("Save the profile?").into(), button: tr("Save").into(), button2: tr("Cancel").into(), primary: true, enabled: true, ..Default::default() };
            b.push(r, |s, e| match e {
                Ev::Button => s.keep_profile(),
                Ev::Button2 => s.edit_profile(None),
                _ => {}
            });
            return;
        }
        b.section(tr("Profiles"));
        for (i, x) in p.profiles.iter().enumerate() {
            let r = SetRow { kind: 1, control: 6, icon: ico::TERMINAL.into(), title: x.name.as_str().into(), sub: x.command.as_str().into(), button: tr("Change").into(), button2: tr("Remove").into(), enabled: true, ..Default::default() };
            let x = x.clone();
            b.push(r, move |s, e| match e {
                Ev::Button => s.edit_profile(Some((Some(i), x.clone()))),
                Ev::Button2 => s.change_term(|p| p.profiles.retain(|o| *o != x)),
                _ => {}
            });
        }
        b.button(ico::PLUS, tr("Add a profile"), tr("A program with its own folder and colours, such as a connection to a server"), tr("Add"), true, false, |s| s.edit_profile(Some((None, Profile::default()))));
        let chosen = self.cached.look.term_shell.clone();
        let now = self.terminal.shells.iter().position(|s| s.1 == chosen).unwrap_or_else(|| self.terminal.shells.iter().position(|s| !s.1.starts_with("profile:")).unwrap_or(0));
        b.choice(ico::TERMINAL, tr("New tabs open"), "", self.terminal.shells.iter().map(|s| s.0.clone()).collect(), now, true, |s, i| {
            if let Some(c) = s.terminal.shells.get(i).map(|x| x.1.clone()) {
                s.change_look(|k| k.term_shell = c);
            }
        });

        b.section(tr("Colours"));
        for (mode, title) in [(1, "In the dark theme"), (0, "In the light theme")] {
            let names: Vec<String> = std::iter::once(of_theme()).chain(self.terminal.schemes.iter().cloned()).collect();
            let now = self.terminal.schemes.iter().position(|n| *n == p.schemes[mode]).map_or(0, |i| i + 1);
            b.choice(ico::BRUSH, tr(title), "", names, now, true, move |s, i| {
                let name = i.checked_sub(1).and_then(|i| s.terminal.schemes.get(i).cloned()).unwrap_or_default();
                s.change_term(|p| p.schemes[mode] = name);
            });
        }
        b.button(ico::PLUS, tr("Colours from a file"), tr("A scheme of COSMIC's terminal (.ron)"), tr("Choose…"), true, false, |s| {
            let Some(f) = sys::pick_file(s.hwnd, tr("Colours from a file")) else { return };
            match prefs::import(&f) {
                Ok(n) => s.say(crate::i18n::trf("“{}” was added.", &[&n]), false),
                Err(e) => s.say(e, true),
            }
            s.read_terminal();
        });

        b.section(tr("Keys"));
        for k in &BINDS {
            let waits = self.waits_for(k.id);
            let keys = p.keys(k);
            let sub = if waits {
                tr("Press the keys… (Esc: leave it)").to_string()
            } else if keys.is_empty() {
                tr("No keys").to_string()
            } else {
                keymap::write_list(&keys)
            };
            let second = if p.is_changed(k) { tr("As usual") } else { tr("No keys") };
            let r = SetRow { kind: 1, control: 6, icon: ico::KEYBOARD.into(), title: tr(k.title).into(), sub: sub.into(), button: tr("Change").into(), button2: second.into(), enabled: !waits, ..Default::default() };
            b.push(r, move |s, e| match e {
                Ev::Button => s.listen_for(For::Term(k)),
                Ev::Button2 => s.change_term(|p| if p.is_changed(k) { p.reset(k) } else { let _ = p.give(k, None); }),
                _ => {}
            });
        }
    }

    fn keep_profile(&mut self) {
        let Some((which, mut d)) = self.terminal.draft.clone() else { return };
        (d.name, d.command, d.folder) = (d.name.trim().replace(['[', ']'], ""), d.command.trim().into(), d.folder.trim().trim_matches('"').into());
        let taken = self.terminal.prefs.profiles.iter().enumerate().any(|(i, p)| Some(i) != which && p.name == d.name);
        if d.name.is_empty() || d.command.is_empty() {
            return self.say(tr("It needs a name and a command."), true);
        }
        if taken {
            return self.say(tr("There is a profile with this name already."), true);
        }
        if !d.folder.is_empty() && !std::path::Path::new(&d.folder).is_dir() {
            return self.say(tr("This folder doesn't exist."), true);
        }
        self.change_term(|p| match which.and_then(|i| p.profiles.get_mut(i)) {
            Some(x) => *x = d,
            None => p.profiles.push(d),
        });
        self.edit_profile(None);
    }
}

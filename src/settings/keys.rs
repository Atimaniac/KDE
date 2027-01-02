//! The page of COSMIC's keyboard shortcuts.

use super::rows::{Ev, Rows};
use super::{ico, Settings};
use crate::i18n::{tr, trf};
use crate::shell::keymap::{self, Chord, Shortcuts};
use crate::ui::SetRow;
use std::sync::mpsc::{Receiver, TryRecvError};

/// Which shortcut the keys that are pressed now are for.
pub(super) enum For {
    Action(&'static keymap::Action),
    Command,
    /// Of the terminal.
    Term(&'static crate::term::prefs::Bind),
}

#[derive(Default)]
pub struct Keys {
    now: Option<Shortcuts>,
    waiting: Option<(Receiver<Option<Chord>>, For)>,
    /// The command being typed.
    command: String,
}

impl Settings {
    /// A key was pressed for the shortcut that is being changed.
    pub(super) fn poll_keys(&mut self) {
        let Some((rx, _)) = &self.keys.waiting else { return };
        let heard = match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            r => r.ok().flatten(),
        };
        let Some((_, what)) = self.keys.waiting.take() else { return };
        let Some(k) = heard else { return };
        if let For::Term(b) = what {
            let mut had = None;
            crate::term::prefs::Prefs::change(|p| had = p.give(b, Some(k)));
            self.read_terminal();
            if let Some(h) = had {
                self.say(trf("{} was “{}” until now. That one lost it.", &[&k.write(), &tr(h)]), false);
            }
            return;
        }
        let command = self.keys.command.clone();
        let had = self.change_keys(|s| match what {
            For::Action(a) => s.give(a, Some(k)),
            For::Command => s.add_command(k, &command),
            For::Term(_) => None,
        });
        if matches!(what, For::Command) {
            self.keys.command.clear();
        }
        if let Some(h) = had {
            self.say(trf("{} was “{}” until now. That one lost it.", &[&k.write(), &h]), false);
        }
    }

    fn change_keys<T>(&mut self, f: impl FnOnce(&mut Shortcuts) -> T) -> T {
        let mut s = Shortcuts::load();
        let r = f(&mut s);
        if let Err(e) = s.save() {
            self.say(e.to_string(), true);
        }
        self.keys.now = Some(s);
        crate::theme::notify_shell();
        r
    }

    pub(super) fn listen_for(&mut self, what: For) {
        // (One at a time: the keys go to the one that listens.)
        if self.keys.waiting.is_none() {
            self.keys.waiting = Some((keymap::listen(), what));
        }
    }

    pub(super) fn waits_for(&self, id: &str) -> bool {
        matches!(&self.keys.waiting, Some((_, For::Term(b))) if b.id == id)
    }

    pub(super) fn shortcuts_page(&mut self, b: &mut Rows) {
        let s = self.keys.now.get_or_insert_with(Shortcuts::load).clone();
        let names = |v: Vec<&'static str>| v.into_iter().map(|n| tr(n).to_string()).collect::<Vec<_>>();
        b.choice(ico::KEYBOARD, tr("Windows key"), tr("Pressed alone"), names(keymap::SUPER.iter().map(|x| x.1).collect()), s.alone, true, |s, i| s.change_keys(|k| k.alone = i));
        b.choice(ico::KEYBOARD, "Caps Lock", tr("What the key does"), names(keymap::CAPS.iter().map(|x| x.1).collect()), s.caps, true, |s, i| s.change_keys(|k| k.caps = i));
        b.choice(ico::KEYBOARD, tr("Compose key"), tr("Then two keys make one sign: ' e é, = e €, - - - —, - > →"), names(keymap::COMPOSE.iter().map(|x| x.1).collect()), s.compose, true, |s, i| s.change_keys(|k| k.compose = i));
        let press = tr("Press the keys… (Esc: leave it)");
        for (title, actions) in keymap::GROUPS {
            b.section(tr(title));
            for a in actions {
                let waits = matches!(&self.keys.waiting, Some((_, For::Action(w))) if w.id == a.id);
                let keys = s.keys(a);
                let sub = if waits {
                    press.to_string()
                } else if keys.is_empty() {
                    tr("No keys").to_string()
                } else {
                    keymap::write_list(&keys)
                };
                let second = if s.is_changed(a) { tr("As usual") } else { tr("No keys") };
                let r = SetRow { kind: 1, control: 6, icon: ico::KEYBOARD.into(), title: tr(a.title).into(), sub: sub.into(), button: tr("Change").into(), button2: second.into(), enabled: !waits, ..Default::default() };
                b.push(r, move |s, e| match e {
                    Ev::Button => s.listen_for(For::Action(a)),
                    Ev::Button2 => s.change_keys(|k| if k.is_changed(a) { k.reset(a) } else { drop(k.give(a, None)) }),
                    _ => {}
                });
            }
        }
        b.section(tr("Your own"));
        for (k, c) in &s.commands {
            let k = *k;
            b.button(ico::START, c, &k.write(), tr("Remove"), true, false, move |s| s.change_keys(|m| m.commands.retain(|x| x.0 != k)));
        }
        let field = SetRow { kind: 6, title: tr("A program, file, folder or address").into(), value_text: self.keys.command.as_str().into(), enabled: true, ..Default::default() };
        b.push(field, |s, e| {
            if let Ev::Text(t) = e {
                s.keys.command = t;
            }
        });
        let waits = matches!(self.keys.waiting, Some((_, For::Command)));
        let ready = !self.keys.command.trim().is_empty() && !waits;
        b.button(ico::PLUS, tr("Add a shortcut"), if waits { press } else { "" }, tr("Choose the keys"), ready, true, |s| s.listen_for(For::Command));
    }

    /// Programs whose windows are never tiled.
    pub(super) fn float_rows(&self, b: &mut Rows) {
        for p in self.cached.panel.float.clone() {
            let name = p.clone();
            b.button(ico::APPS, &name, tr("Never tiled"), tr("Remove"), true, false, move |s| s.change_panel(|c| { c.float.remove(&p); }));
        }
    }
}

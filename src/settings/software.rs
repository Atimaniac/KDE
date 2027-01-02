//! The page of software: what can be updated, and finding, installing and removing programs.

use super::rows::{Ev, Rows};
use super::{ico, take, Settings, Slot};
use crate::i18n::{tr, trf};
use crate::shell::winget::{self, Do, Package};
use crate::ui::SetRow;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Software {
    there: Option<bool>,
    updates: Option<Vec<Package>>,
    found: Option<Vec<Package>>,
    /// Being asked: what is there, what was looked for.
    asked: Slot<Option<Vec<Package>>>,
    asks: bool,
    searched: Slot<Option<Vec<Package>>>,
    searches: bool,
    words: String,
    /// One after the other: Windows installs one program at a time anyway.
    jobs: VecDeque<(Do, Package)>,
    now: Option<(Do, Package)>,
    done: Arc<Mutex<Option<Result<(), String>>>>,
}

impl Settings {
    pub(super) fn software_enter(&mut self) {
        self.cached.panel = crate::shell::panelcfg::PanelCfg::load();
        if self.soft.updates.is_none() {
            self.ask_updates();
        }
    }

    fn ask_updates(&mut self) {
        if !self.soft.asks {
            self.soft.asks = true;
            self.soft.asked = super::spawn(winget::updates);
        }
    }

    pub(super) fn software_poll(&mut self) {
        if let Some(u) = take(&self.soft.asked) {
            self.soft.asks = false;
            self.soft.there = Some(u.is_some());
            self.soft.updates = Some(u.unwrap_or_default());
        }
        if let Some(f) = take(&self.soft.searched) {
            self.soft.searches = false;
            self.soft.found = Some(f.unwrap_or_default());
        }
        let done = self.soft.done.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some((r, (what, p))) = done.and_then(|r| Some((r, self.soft.now.take()?))) {
            match r {
                Ok(()) => {
                    if let Some(u) = &mut self.soft.updates {
                        u.retain(|x| x.id != p.id);
                    }
                    let said = match what {
                        Do::Install => trf("{} is installed.", &[&p.name]),
                        Do::Update => trf("{} is up to date.", &[&p.name]),
                        Do::Remove => trf("{} was removed.", &[&p.name]),
                    };
                    self.say(said, false);
                }
                Err(e) => self.say(format!("{}: {e}", p.name), true),
            }
        }
        if self.soft.now.is_none() {
            if let Some((what, p)) = self.soft.jobs.pop_front() {
                self.soft.now = Some((what, p.clone()));
                let done = self.soft.done.clone();
                std::thread::spawn(move || {
                    let r = winget::work(what, &p);
                    *done.lock().unwrap_or_else(|x| x.into_inner()) = Some(r);
                    crate::pace::nudge();
                });
            }
        }
    }

    fn queue(&mut self, what: Do, p: &Package) {
        let busy = self.soft.jobs.iter().chain(&self.soft.now).any(|j| j.1.id == p.id);
        if !busy {
            self.soft.jobs.push_back((what, p.clone()));
        }
    }

    /// What is going on with a program right now.
    fn state_of(&self, p: &Package) -> Option<String> {
        if let Some((what, _)) = self.soft.now.as_ref().filter(|n| n.1.id == p.id) {
            return Some(tr(match what { Do::Install => "Installing…", Do::Update => "Updating…", Do::Remove => "Removing…" }).to_string());
        }
        self.soft.jobs.iter().any(|j| j.1.id == p.id).then(|| tr("Waiting for its turn").to_string())
    }

    pub(super) fn software_page(&mut self, b: &mut Rows) {
        if self.soft.there == Some(false) {
            b.text(tr("winget is missing. It comes with “App Installer” from the Microsoft Store."), true);
        }
        b.section(tr("Updates"));
        match &self.soft.updates {
            None => b.text(tr("Looking for updates…"), false),
            Some(u) => {
                let all = u.clone();
                let text = if self.soft.asks { tr("Looking for updates…").to_string() } else if u.is_empty() { tr("Everything is up to date.").to_string() } else { trf("{} programs can be updated", &[&u.len()]) };
                let r = SetRow { kind: 1, control: 6, icon: ico::UPDATE.into(), title: tr("Programs").into(), sub: text.into(), button: if u.is_empty() { "".into() } else { tr("Update all").into() }, button2: tr("Look again").into(), primary: true, enabled: true, ..Default::default() };
                b.push(r, move |s, e| match e {
                    Ev::Button => all.iter().for_each(|p| s.queue(Do::Update, p)),
                    Ev::Button2 => s.ask_updates(),
                    _ => {}
                });
                for p in u.clone() {
                    let state = self.state_of(&p);
                    let sub = state.clone().unwrap_or_else(|| format!("{} → {}", p.version, p.newer));
                    b.button(ico::APPS, &p.name.clone(), &sub, tr("Update"), state.is_none(), false, move |s| s.queue(Do::Update, &p));
                }
            }
        }
        b.switch(ico::UPDATE, tr("Tell me about updates"), tr("Delfin looks once a day and shows a notification"), self.cached.panel.update_news, |s, on| s.change_panel(|p| p.update_news = on));

        b.section(tr("Find software"));
        let field = SetRow { kind: 6, title: tr("For example: vlc, firefox, 7zip").into(), value_text: self.soft.words.as_str().into(), enabled: true, ..Default::default() };
        b.push(field, |s, e| match e {
            Ev::Text(t) => s.soft.words = t,
            Ev::Enter(_) => s.look_for(),
            _ => {}
        });
        b.button(ico::GLOBE, tr("Search"), tr("Installing a program means you accept its licence"), tr("Search"), !self.soft.words.trim().is_empty() && !self.soft.searches, true, |s| s.look_for());
        if self.soft.searches {
            b.text(tr("Searching…"), false);
        } else if let Some(f) = &self.soft.found {
            if f.is_empty() {
                b.text(tr("Nothing found."), false);
            }
            for p in f.clone() {
                let state = self.state_of(&p);
                let key = format!("rm:{}", p.id);
                let sub = state.clone().unwrap_or_else(|| [p.id.as_str(), p.version.as_str(), p.source.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("  ·  "));
                let r = SetRow {
                    kind: 1,
                    control: 6,
                    icon: ico::APPS.into(),
                    title: p.name.as_str().into(),
                    sub: sub.into(),
                    button: tr("Install").into(),
                    button2: if self.is_armed(&key) { tr("Click again to uninstall").into() } else { tr("Uninstall").into() },
                    enabled: state.is_none(),
                    ..Default::default()
                };
                b.push(r, move |s, e| match e {
                    Ev::Button => s.queue(Do::Install, &p),
                    Ev::Button2 if s.confirm(&key) => s.queue(Do::Remove, &p),
                    _ => {}
                });
            }
        }
    }

    fn look_for(&mut self) {
        let w = self.soft.words.trim().to_string();
        if !w.is_empty() && !self.soft.searches {
            self.soft.searches = true;
            self.soft.searched = super::spawn(move || winget::search(&w));
        }
    }
}

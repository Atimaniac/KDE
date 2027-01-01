//! Building a page of the settings: a list of rows, and what each of them does.

use super::Settings;
use crate::ui::{Info, SetPicture, SetRow};
use slint::{Image, ModelRc, SharedString};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// What was done to a row (numbers as in `ui/settings.slint`).
pub enum Ev {
    Click,
    Switch(bool),
    Pick(usize),
    Slide(i32),
    SlideEnd(i32),
    Button,
    Button2,
    Mute,
    Text(String),
    Enter(String),
    Picture(usize),
    Copy,
    Colour(u32),
}

impl Ev {
    pub fn from(what: i32, value: i32, text: &str) -> Option<Ev> {
        let i = value.max(0) as usize;
        Some(match what {
            0 => Ev::Click,
            1 => Ev::Switch(value != 0),
            2 => Ev::Pick(i),
            3 => Ev::Slide(value),
            4 => Ev::SlideEnd(value),
            5 => Ev::Button,
            6 => Ev::Button2,
            7 => Ev::Mute,
            8 => Ev::Text(text.to_string()),
            9 => Ev::Enter(text.to_string()),
            10 => Ev::Picture(i),
            11 => Ev::Copy,
            12 => Ev::Colour(value as u32 & 0xff_ffff),
            _ => return None,
        })
    }
}

pub type Act = Rc<dyn Fn(&mut Settings, Ev)>;

/// Lists shown in rows. The same contents give the same list again, so a row
/// that didn't change isn't drawn again (and an open drop-down stays open).
#[derive(Default)]
pub struct Lists {
    words: RefCell<HashMap<Vec<String>, ModelRc<SharedString>>>,
    facts: RefCell<HashMap<Vec<(String, String)>, ModelRc<Info>>>,
    colours: RefCell<HashMap<Vec<u32>, ModelRc<slint::Color>>>,
}

pub struct Rows<'a> {
    pub rows: Vec<SetRow>,
    pub acts: Vec<Act>,
    lists: &'a Lists,
}

fn card(icon: &str, title: &str, sub: &str) -> SetRow {
    SetRow { kind: 1, icon: icon.into(), title: title.into(), sub: sub.into(), enabled: true, ..Default::default() }
}

impl<'a> Rows<'a> {
    pub fn new(lists: &'a Lists) -> Self {
        // (Pages change often enough that old lists would pile up.)
        if lists.words.borrow().len() + lists.facts.borrow().len() > 300 {
            lists.words.borrow_mut().clear();
            lists.facts.borrow_mut().clear();
        }
        Rows { rows: Vec::new(), acts: Vec::new(), lists }
    }

    pub fn push(&mut self, r: SetRow, act: impl Fn(&mut Settings, Ev) + 'static) {
        self.rows.push(r);
        self.acts.push(Rc::new(act));
    }

    fn still(&mut self, r: SetRow) {
        self.push(r, |_, _| {});
    }

    fn facts(&self, lines: Vec<(String, String)>) -> ModelRc<Info> {
        self.lists
            .facts
            .borrow_mut()
            .entry(lines)
            .or_insert_with_key(|l| crate::ui::list(l.iter().map(|(k, v)| Info { label: k.into(), value: v.into() }).collect()))
            .clone()
    }

    /// A list of colours to choose from.
    pub fn colours(&self, all: Vec<slint::Color>) -> ModelRc<slint::Color> {
        let key = all.iter().map(|c| c.as_argb_encoded()).collect();
        self.lists.colours.borrow_mut().entry(key).or_insert_with(|| crate::ui::list(all)).clone()
    }

    pub fn section(&mut self, title: &str) {
        self.still(SetRow { title: title.into(), ..Default::default() });
    }

    pub fn text(&mut self, text: &str, bad: bool) {
        self.still(SetRow { kind: 4, title: text.into(), bad, ..Default::default() });
    }

    /// A card that only says something.
    pub fn plain(&mut self, icon: &str, title: &str, sub: &str) {
        self.still(card(icon, title, sub));
    }

    /// The same with a picture instead of the icon (when there is one).
    pub fn pictured(&mut self, image: Option<Image>, icon: &str, title: &str, sub: &str) {
        self.still(with_image(card(icon, title, sub), image));
    }

    /// A card that opens another page.
    pub fn link(&mut self, icon: &str, title: &str, sub: &str, act: impl Fn(&mut Settings) + 'static) {
        self.push(SetRow { control: 1, ..card(icon, title, sub) }, move |s, _| act(s));
    }

    /// A card that opens something outside this window.
    pub fn outside(&mut self, icon: &str, title: &str, sub: &str, act: impl Fn(&mut Settings) + 'static) {
        self.push(SetRow { control: 2, ..card(icon, title, sub) }, move |s, _| act(s));
    }

    pub fn switch(&mut self, icon: &str, title: &str, sub: &str, on: bool, act: impl Fn(&mut Settings, bool) + 'static) {
        self.push(SetRow { control: 3, on, ..card(icon, title, sub) }, move |s, e| {
            if let Ev::Switch(on) = e {
                act(s, on);
            }
        });
    }

    /// One of a few: `current` is the one in use.
    #[allow(clippy::too_many_arguments)]
    pub fn choice(&mut self, icon: &str, title: &str, sub: &str, options: Vec<String>, current: usize, enabled: bool, act: impl Fn(&mut Settings, usize) + 'static) {
        let options = self.lists.words.borrow_mut().entry(options).or_insert_with_key(|o| crate::ui::list(o.iter().map(SharedString::from).collect())).clone();
        self.push(SetRow { control: 4, options, value: current as i32, enabled, ..card(icon, title, sub) }, move |s, e| {
            // Picking what is in use already changes nothing.
            if let Ev::Pick(i) = e {
                if i != current {
                    act(s, i);
                }
            }
        });
    }

    /// `act` gets the value and whether the slider was let go.
    #[allow(clippy::too_many_arguments)]
    pub fn slider(&mut self, icon: &str, title: &str, sub: &str, value: i32, range: (i32, i32), unit: &str, act: impl Fn(&mut Settings, i32, bool) + 'static) {
        let r = SetRow { control: 5, value, low: range.0, high: range.1, value_text: unit.into(), ..card(icon, title, sub) };
        self.push(r, move |s, e| match e {
            Ev::Slide(v) => act(s, v, false),
            Ev::SlideEnd(v) => act(s, v, true),
            _ => {}
        });
    }

    /// Volume: a slider with a speaker that mutes. `act` gets a new volume, or None to mute or unmute.
    pub fn volume(&mut self, image: Option<Image>, icon: &str, title: &str, sub: &str, value: i32, muted: bool, act: impl Fn(&mut Settings, Option<i32>) + 'static) {
        let r = SetRow { control: 5, value, high: 100, speaker: true, on: muted, ..card(icon, title, sub) };
        self.push(with_image(r, image), move |s, e| match e {
            Ev::Slide(v) => act(s, Some(v)),
            Ev::Mute => act(s, None),
            _ => {}
        });
    }

    /// A card with a button.
    pub fn button(&mut self, icon: &str, title: &str, sub: &str, label: &str, enabled: bool, primary: bool, act: impl Fn(&mut Settings) + 'static) {
        self.push(SetRow { control: 6, button: label.into(), enabled, primary, ..card(icon, title, sub) }, move |s, e| {
            if let Ev::Button = e {
                act(s);
            }
        });
    }

    /// Labels and values; with `copy`, a button that copies them.
    pub fn lines(&mut self, lines: Vec<(String, String)>, copy: bool) {
        let lines: Vec<(String, String)> = lines.into_iter().filter(|l| !l.1.is_empty()).collect();
        if lines.is_empty() {
            return;
        }
        let text = as_text(&lines);
        let lines = self.facts(lines);
        self.push(SetRow { kind: 2, lines, on: copy, ..Default::default() }, move |s, e| {
            if let Ev::Copy = e {
                crate::shellops::set_text(&text);
                s.say(crate::i18n::tr("Copied."), false);
            }
        });
    }

    /// Pictures with a name under each of them.
    pub fn named_pictures(&mut self, title: &str, pictures: ModelRc<SetPicture>, names: Vec<String>, act: impl Fn(&mut Settings, usize) + 'static) {
        let names = self.lists.words.borrow_mut().entry(names).or_insert_with_key(|o| crate::ui::list(o.iter().map(SharedString::from).collect())).clone();
        self.pictures(title, pictures, act);
        if let Some(r) = self.rows.last_mut() {
            r.names = names;
        }
    }

    pub fn pictures(&mut self, title: &str, pictures: ModelRc<SetPicture>, act: impl Fn(&mut Settings, usize) + 'static) {
        self.push(SetRow { kind: 5, title: title.into(), pictures, ..Default::default() }, move |s, e| {
            if let Ev::Picture(i) = e {
                act(s, i);
            }
        });
    }
}

fn with_image(r: SetRow, image: Option<Image>) -> SetRow {
    SetRow { has_image: image.is_some(), image: image.unwrap_or_default(), ..r }
}

/// For the clipboard: a line for each fact.
pub fn as_text(lines: &[(String, String)]) -> String {
    lines.iter().filter(|l| !l.1.is_empty()).map(|(k, v)| format!("{k}\t{v}\r\n")).collect()
}

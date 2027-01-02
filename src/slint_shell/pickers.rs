//! `Win+V` (the clipboard's history), `Win+P` (which screens show the picture)
//! and `Win+.` (emoji): Windows' own windows for these belong to Explorer.

use super::flyouts::{Anchor, Fly};
use super::{EmojiPicker, PickList, State};
use crate::i18n::tr;
use crate::shell::{clip, win};
use slint::{ComponentHandle, SharedString, Timer};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

const LIST_W: f32 = 420.0;
const EMOJI_W: f32 = 380.0;
const EMOJI_H: f32 = 364.0;

/// What a line of the list does.
enum Pick {
    Paste(clip::Item),
    ClearHistory,
    TurnOnHistory,
    /// One of Windows' display topologies (SDC_TOPOLOGY_…).
    Screens(u32),
}

pub struct Pickers {
    list: PickList,
    list_fly: Fly,
    picks: Vec<Pick>,
    emoji: EmojiPicker,
    emoji_fly: Fly,
    recent: Vec<&'static str>,
    shown: Vec<&'static str>,
    /// The window in front before: what is chosen goes there.
    target: isize,
}

pub fn setup() -> Result<Rc<RefCell<Pickers>>, slint::PlatformError> {
    let (list, emoji) = (PickList::new()?, EmojiPicker::new()?);
    crate::glass::dress(&list);
    crate::glass::dress(&emoji);
    emoji.set_tabs(crate::ui::list(GROUPS.iter().map(|g| SharedString::from(g.0)).collect()));
    emoji.set_names(crate::ui::list(GROUPS.iter().map(|g| SharedString::from(tr(g.1))).collect()));
    let p = Rc::new(RefCell::new(Pickers {
        list,
        list_fly: Fly::new("Delfin Pick (Slint)"),
        picks: Vec::new(),
        emoji,
        emoji_fly: Fly::new("Delfin Emoji (Slint)"),
        recent: Vec::new(),
        shown: Vec::new(),
        target: 0,
    }));
    let b = p.borrow();
    macro_rules! on {
        ($ui:ident . $name:ident, |$x:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = Rc::downgrade(&p);
            b.$ui.$name(move |$($arg),*| {
                let Some(x) = weak.upgrade() else { return };
                let Ok(mut $x) = x.try_borrow_mut() else { return };
                $body;
            });
        }};
    }
    on!(list.on_picked, |x, i| x.picked(i.max(0) as usize));
    on!(list.on_close_requested, |x| x.close());
    on!(emoji.on_close_requested, |x| x.close());
    on!(emoji.on_tab_picked, |x, i| x.show_group(i.max(0) as usize));
    on!(emoji.on_picked, |x, i| x.emoji_picked(i.max(0) as usize));
    for w in [b.list.window(), b.emoji.window()] {
        let weak = Rc::downgrade(&p);
        w.on_close_requested(move || {
            if let Some(mut x) = weak.upgrade().as_ref().and_then(|x| x.try_borrow_mut().ok()) {
                x.list_fly.open = false;
                x.emoji_fly.open = false;
            }
            slint::CloseRequestResponse::HideWindow
        });
    }
    drop(b);
    Ok(p)
}

impl Pickers {
    pub fn is_open(&self) -> bool {
        self.list_fly.open || self.emoji_fly.open
    }

    pub fn close(&mut self) {
        if self.list_fly.open {
            self.list_fly.closing(self.list.window());
            let _ = self.list.hide();
        }
        if self.emoji_fly.open {
            self.emoji_fly.closing(self.emoji.window());
            let _ = self.emoji.hide();
        }
    }

    pub fn tick(&mut self) {
        if self.list_fly.lost_focus() || self.emoji_fly.lost_focus() {
            self.close();
        }
    }

    /// False when it was open: the same key closes it.
    fn begin(&mut self, s: &State) -> bool {
        if self.list_fly.open || self.emoji_fly.open {
            self.close();
            return false;
        }
        let fg = win::foreground();
        self.target = if fg != 0 && win::pid_of(fg) != s.own_pid { fg } else { s.last_fg };
        true
    }

    fn open_list(&mut self, s: &State, heading: &str, lines: Vec<(String, Pick)>) {
        let Some(at) = Anchor::of(s, 0) else { return };
        let h = 42.0 + 34.0 * lines.len() as f32;
        self.list.set_heading(heading.into());
        self.list.set_entries(crate::ui::list(lines.iter().map(|l| SharedString::from(l.0.as_str())).collect()));
        self.list.set_selected(0);
        self.picks = lines.into_iter().map(|l| l.1).collect();
        let w = self.list.window();
        w.set_size(slint::LogicalSize::new(LIST_W, h));
        w.set_position(at.place(LIST_W, h, Some((at.monitor[0] + at.monitor[2]) / 2)));
        let _ = self.list.show();
        self.list_fly.shown(&self.list, super::flyouts::from_bar());
        self.list.invoke_focus_keys();
    }

    pub fn clipboard(&mut self, s: &State) {
        if !self.begin(s) {
            return;
        }
        let mut lines: Vec<(String, Pick)> = Vec::new();
        let heading = if !clip::enabled() {
            lines.push((tr("Turn on the clipboard history").into(), Pick::TurnOnHistory));
            tr("The clipboard history is off")
        } else {
            lines.extend(clip::items().into_iter().map(|i| (i.label(), Pick::Paste(i))));
            if lines.is_empty() {
                tr("Nothing was copied yet")
            } else {
                lines.push((tr("Clear the history").into(), Pick::ClearHistory));
                tr("Clipboard")
            }
        };
        self.open_list(s, heading, lines);
    }

    pub fn screens(&mut self, s: &State) {
        if !self.begin(s) {
            return;
        }
        let lines = [("PC screen only", 1), ("Duplicate", 2), ("Extend", 4), ("Second screen only", 8)];
        self.open_list(s, tr("Project"), lines.map(|(t, n)| (tr(t).to_string(), Pick::Screens(n))).into());
    }

    fn picked(&mut self, i: usize) {
        if i >= self.picks.len() {
            return;
        }
        let pick = self.picks.swap_remove(i);
        self.close();
        match pick {
            Pick::Paste(item) => {
                if clip::put(&item) {
                    self.into_target(clip::press_paste);
                }
            }
            Pick::ClearHistory => clip::clear(),
            Pick::TurnOnHistory => clip::enable(),
            Pick::Screens(topology) => {
                // Changing the screens takes a second or two.
                std::thread::spawn(move || unsafe {
                    use windows_sys::Win32::Devices::Display::SetDisplayConfig;
                    SetDisplayConfig(0, std::ptr::null(), 0, std::ptr::null(), 0x80 /* SDC_APPLY */ | topology);
                });
            }
        }
    }

    /// The window that was in front comes back; then `what`.
    fn into_target(&self, what: impl FnOnce() + 'static) {
        let h = self.target;
        if h == 0 || !win::is_window(h) {
            return;
        }
        win::switch_to(h);
        Timer::single_shot(Duration::from_millis(150), move || {
            // Never into another window than the one it was meant for.
            if win::foreground() == h {
                what();
            }
        });
    }

    pub fn open_emoji(&mut self, s: &State) {
        if !self.begin(s) {
            return;
        }
        let Some(at) = Anchor::of(s, 0) else { return };
        let group = if self.recent.is_empty() { 1 } else { 0 };
        self.emoji.set_tab(group as i32);
        self.emoji.set_selected(0);
        self.show_group(group);
        let w = self.emoji.window();
        w.set_size(slint::LogicalSize::new(EMOJI_W, EMOJI_H));
        w.set_position(at.place(EMOJI_W, EMOJI_H, Some((at.monitor[0] + at.monitor[2]) / 2)));
        let _ = self.emoji.show();
        self.emoji_fly.shown(&self.emoji, super::flyouts::from_bar());
        self.emoji.invoke_focus_keys();
    }

    fn show_group(&mut self, i: usize) {
        self.shown = if i == 0 { self.recent.clone() } else { GROUPS.get(i).map(|g| g.2.split_whitespace().collect()).unwrap_or_default() };
        self.emoji.set_emoji(crate::ui::list(self.shown.iter().map(|e| SharedString::from(*e)).collect()));
    }

    fn emoji_picked(&mut self, i: usize) {
        let Some(&e) = self.shown.get(i) else { return };
        self.recent.retain(|r| *r != e);
        self.recent.insert(0, e);
        self.recent.truncate(45);
        self.close();
        self.into_target(move || clip::type_text(e));
    }

    /// `--snap`: a picture of what is open.
    pub fn snapshot(&self, name: &str) {
        super::save_snapshot(if self.emoji_fly.open { self.emoji.window() } else { self.list.window() }, name);
    }
}

/// Sign, name, emoji. The first one is filled with what was used.
const GROUPS: [(&str, &str, &str); 8] = [
    ("🕘", "Recently Used", ""),
    (
        "😀",
        "Faces",
        "😀 😃 😄 😁 😆 😅 🤣 😂 🙂 🙃 😉 😊 😇 🥰 😍 🤩 😘 😗 😚 😙 😋 😛 😜 🤪 😝 🤑 🤗 🤭 🤫 🤔 🤐 🤨 😐 😑 😶 😏 😒 🙄 😬 🤥 😌 😔 😪 🤤 😴 😷 🤒 🤕 🤢 🤮 🤧 🥵 🥶 🥴 😵 🤯 🤠 🥳 😎 🤓 🧐 😕 😟 🙁 😮 😯 😲 😳 🥺 😦 😧 😨 😰 😥 😢 😭 😱 😖 😣 😞 😓 😩 😫 🥱 😤 😡 😠 🤬 😈 👿 💀 💩 🤡 👹 👺 👻 👽 👾 🤖 😺 😸 😹 😻 😼 😽 🙀 😿 😾",
    ),
    (
        "👍",
        "People",
        "👍 👎 👌 🤏 🤞 🤟 🤘 🤙 👈 👉 👆 👇 👋 🤚 🖐 ✋ 🖖 👊 ✊ 🤛 🤜 👏 🙌 👐 🤲 🤝 🙏 💅 🤳 💪 🦵 🦶 👂 👃 🧠 🦷 👀 👁 👅 👄 👶 🧒 👦 👧 🧑 👱 👨 🧔 👩 🧓 👴 👵 🙍 🙎 🙅 🙆 💁 🙋 🙇 🤦 🤷 👮 🕵 💂 👷 🤴 👸 🧙 🧛 🧜 🧝 🧟 💃 🕺 👪 👫 👣",
    ),
    (
        "💙",
        "Hearts and signs",
        "❤️ 🧡 💛 💚 💙 💜 🤎 🖤 🤍 💔 💕 💞 💓 💗 💖 💘 💝 💯 💢 💥 💫 💦 💨 💬 💭 💤 ✅ ☑️ ✔️ ❌ ❓ ❔ ❗ ❕ ⚠️ 🚫 ⛔ 🔞 ♻️ ⭐ 🌟 ✨ ⚡ 🔥 🎵 🎶 ➕ ➖ ➗ ✖️ 💲 🔴 🟠 🟡 🟢 🔵 🟣 ⚫ ⚪ 🔺 🔻 ⬆️ ➡️ ⬇️ ⬅️ ↩️ ↪️ 🔄 🔔 🔕 🆗 🆕 🆓 ▶️ ⏸️ ⏹️ ⏭️ ⏮️",
    ),
    (
        "🐱",
        "Animals and nature",
        "🐶 🐱 🐭 🐹 🐰 🦊 🐻 🐼 🐨 🐯 🦁 🐮 🐷 🐸 🐵 🙈 🙉 🙊 🐔 🐧 🐦 🐤 🦆 🦅 🦉 🦇 🐺 🐗 🐴 🦄 🐝 🐛 🦋 🐌 🐞 🐜 🕷 🐢 🐍 🦎 🐙 🦑 🦀 🐡 🐠 🐟 🐬 🐳 🦈 🐊 🐘 🦒 🐑 🐐 🐕 🐈 🐇 🦔 🌵 🎄 🌲 🌳 🌴 🌱 🌿 ☘️ 🍀 🍁 🍂 🍃 🌹 🌷 🌸 🌼 🌻 🌍 🌙 ☀️ ⛅ ☁️ 🌧 ⛈ ❄️ ⛄ 🌈 🌊",
    ),
    (
        "🍕",
        "Food and drink",
        "🍏 🍎 🍐 🍊 🍋 🍌 🍉 🍇 🍓 🍒 🍑 🥭 🍍 🥥 🥝 🍅 🥑 🍆 🥔 🥕 🌽 🌶 🥒 🥦 🍄 🥜 🍞 🥐 🥖 🥨 🧀 🥚 🍳 🥞 🥓 🥩 🍗 🍖 🌭 🍔 🍟 🍕 🥪 🌮 🌯 🥗 🍝 🍜 🍲 🍣 🍤 🍚 🍦 🍩 🍪 🎂 🍰 🧁 🍫 🍬 🍭 🍯 🥛 ☕ 🍵 🍶 🍾 🍷 🍸 🍹 🍺 🍻 🥂 🥃 🥤",
    ),
    (
        "⚽",
        "Travel and leisure",
        "⚽ 🏀 🏈 ⚾ 🎾 🏐 🎱 🏓 🏸 🥊 ⛳ 🎣 🎿 🏆 🥇 🥈 🥉 🎮 🕹 🎲 🧩 🎯 🎳 🎸 🎹 🎺 🎻 🥁 🎤 🎧 🎬 🎨 🎭 🎟 🎁 🎈 🎉 🎊 🚗 🚕 🚌 🏎 🚓 🚑 🚒 🚚 🚜 🚲 🛵 🏍 🚂 🚆 🚇 ✈️ 🚀 🛸 🚁 ⛵ 🚢 ⚓ 🏠 🏡 🏢 🏥 🏫 🏰 🗼 🗽 ⛪ 🌋 🏖 ⛺ 🌃 🌅",
    ),
    (
        "💡",
        "Objects",
        "⌚ 📱 💻 ⌨️ 🖥 🖨 🖱 💽 💾 💿 📷 🎥 📞 📺 📻 ⏰ ⌛ 🔋 🔌 💡 🔦 🕯 💸 💵 💳 💎 🔧 🔨 🛠 ⚙️ 🔩 🧲 💣 🔪 🛡 🔮 💊 💉 🧬 🔬 🔭 🧹 🧻 🚿 🛒 🔑 🚪 🛋 🛏 ✉️ 📧 📦 📜 📄 📊 📈 📉 📅 📁 📂 📰 📚 📖 🔖 🔗 📎 📐 📏 📌 📍 ✂️ 🖊 ✏️ 🔍 🔒 🔓 👓 👕 👖 👗 👟 👑 🎩 🎓 🎒 💼 💍 🏁 🚩",
    ),
];

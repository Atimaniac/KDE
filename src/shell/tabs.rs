//! The tabs of a browser window, for the previews above the taskbar.
//!
//! Browsers don't tell the taskbar about their tabs, so they are read the way
//! a screen reader does it (UI Automation): the tab strip of the window, the
//! name of each tab, which one is selected; and a tab is chosen the same way.
//! Only the browser's own controls are walked, never the page it shows (that
//! is large, and reading it makes the browser slower).
//!
//! All of it happens on a thread of its own: a browser may take a while to
//! answer, and the panel doesn't wait for it.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use windows::core::Interface;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationSelectionItemPattern, TreeScope_Children, TreeScope_Descendants,
    UIA_ControlTypePropertyId, UIA_DocumentControlTypeId, UIA_SelectionItemPatternId, UIA_TabControlTypeId, UIA_TabItemControlTypeId,
};

/// One tab of a window.
#[derive(Clone, PartialEq, Debug)]
pub struct Tab {
    pub name: String,
    pub selected: bool,
}

enum Ask {
    /// The tabs of this window.
    List(isize),
    /// Bring this tab (its place in the last list) of the window to the front.
    Select(isize, usize),
}

/// The thread that talks to the browsers.
pub struct Tabs {
    ask: Sender<Ask>,
    /// A window and its tabs, as they were asked for.
    pub answers: Receiver<(isize, Vec<Tab>)>,
}

/// Programs whose windows have tabs worth showing.
pub fn has_tabs(exe: &str) -> bool {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_ascii_lowercase();
    matches!(name.as_str(), "msedge.exe" | "chrome.exe" | "firefox.exe" | "brave.exe" | "opera.exe" | "vivaldi.exe" | "chromium.exe")
}

impl Tabs {
    pub fn start() -> Tabs {
        let (ask, asked) = channel::<Ask>();
        let (answer, answers) = channel();
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let Ok(uia) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) else { return };
            let mut known: HashMap<isize, Vec<IUIAutomationElement>> = HashMap::new();
            while let Ok(a) = asked.recv() {
                match a {
                    Ask::List(h) => {
                        let items = tab_items(&uia, h).unwrap_or_default();
                        let tabs = items
                            .iter()
                            .map(|e| Tab { name: e.CurrentName().map(|n| plain(&n.to_string())).unwrap_or_default(), selected: is_selected(e) })
                            .collect();
                        known.insert(h, items);
                        known.retain(|w, _| windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(HWND(*w as _))).as_bool());
                        if answer.send((h, tabs)).is_err() {
                            return;
                        }
                    }
                    Ask::Select(h, i) => {
                        if let Some(p) = known.get(&h).and_then(|v| v.get(i)).and_then(pattern) {
                            let _ = p.Select();
                        }
                    }
                }
            }
        });
        Tabs { ask, answers }
    }

    pub fn list(&self, hwnd: isize) {
        let _ = self.ask.send(Ask::List(hwnd));
    }

    pub fn select(&self, hwnd: isize, tab: usize) {
        let _ = self.ask.send(Ask::Select(hwnd, tab));
    }
}

/// A tab's name without what Edge adds for screen readers
/// ("… — Memory usage — 97,7 MB").
fn plain(name: &str) -> String {
    let parts: Vec<&str> = name.split(" \u{2014} ").collect();
    let sized = |p: &str| p.ends_with(" MB") || p.ends_with(" KB") || p.ends_with(" GB");
    if parts.len() >= 3 && parts.last().is_some_and(|p| sized(p) && p.starts_with(|c: char| c.is_ascii_digit())) {
        parts[..parts.len() - 2].join(" \u{2014} ")
    } else {
        name.to_string()
    }
}

fn pattern(e: &IUIAutomationElement) -> Option<IUIAutomationSelectionItemPattern> {
    unsafe { e.GetCurrentPattern(UIA_SelectionItemPatternId).ok()?.cast().ok() }
}

fn is_selected(e: &IUIAutomationElement) -> bool {
    pattern(e).is_some_and(|p| unsafe { p.CurrentIsSelected().map(|b| b.as_bool()).unwrap_or(false) })
}

/// The tab strip of the window, found level by level without going into the
/// page, and the tabs in it.
unsafe fn tab_items(uia: &IUIAutomation, hwnd: isize) -> Option<Vec<IUIAutomationElement>> {
    let root = uia.ElementFromHandle(HWND(hwnd as _)).ok()?;
    let all = uia.CreateTrueCondition().ok()?;
    let mut level = vec![root];
    let mut strip = None;
    let mut looked = 0;
    'search: for _ in 0..14 {
        let mut next = Vec::new();
        for e in &level {
            let Ok(kids) = e.FindAll(TreeScope_Children, &all) else { continue };
            for i in 0..kids.Length().unwrap_or(0) {
                let Ok(k) = kids.GetElement(i) else { continue };
                let kind = k.CurrentControlType().unwrap_or_default();
                if kind == UIA_TabControlTypeId {
                    strip = Some(k);
                    break 'search;
                }
                if kind != UIA_DocumentControlTypeId && kind != UIA_TabItemControlTypeId {
                    next.push(k);
                }
            }
            looked += 1;
            if looked > 400 {
                break 'search;
            }
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    let strip = strip?;
    let is_tab = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &windows::Win32::System::Variant::VARIANT::from(UIA_TabItemControlTypeId.0)).ok()?;
    let found = strip.FindAll(TreeScope_Descendants, &is_tab).ok()?;
    Some((0..found.Length().unwrap_or(0)).filter_map(|i| found.GetElement(i).ok()).collect())
}

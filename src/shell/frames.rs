//! The title bars and borders that Windows draws, in COSMIC's colours: for the
//! windows of every program (Windows 11; before it there is no asking for that).
//! Programs that draw their own title bars keep them.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;

const DARK: u32 = 20;
const CORNERS: u32 = 33;
const BORDER: u32 = 34;
const CAPTION: u32 = 35;
const TEXT: u32 = 36;
/// "As Windows does it."
const USUAL: u32 = 0xFFFF_FFFF;

/// How they should look. None: as Windows does it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub dark: bool,
    /// 0 round, 1 slightly round, 2 square.
    pub corners: u8,
}

/// What a window was told: (dark, corners, border, title bar, its text).
type Told = [u32; 5];

static TOLD: Mutex<Option<HashMap<isize, Told>>> = Mutex::new(None);

fn windows_light() -> bool {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .map_or(true, |v| v != 0)
}

/// 0xRRGGBB as Windows has it.
const fn bgr(c: u32) -> u32 {
    (c & 0xFF) << 16 | c & 0xFF00 | c >> 16
}

/// The colours of `ui/theme.slint`. A tiled window touches nothing: its corners are COSMIC's all the same.
fn colours(l: Look, active: bool) -> Told {
    let (bar, line, text, dim) = if l.dark { (0x1b1b1b, 0x444444, 0xe7e7e7, 0x9e9e9e) } else { (0xd7d7d7, 0xb0b0b0, 0x121212, 0x484848) };
    [l.dark as u32, [2, 3, 1][l.corners.min(2) as usize], bgr(line), bgr(bar), bgr(if active { text } else { dim })]
}

fn tell(h: isize, old: Option<&Told>, new: &Told) {
    for (i, what) in [DARK, CORNERS, BORDER, CAPTION, TEXT].into_iter().enumerate() {
        if old.is_none_or(|o| o[i] != new[i]) {
            unsafe { DwmSetWindowAttribute(h as _, what, &new[i] as *const u32 as *const c_void, 4) };
        }
    }
}

/// The colours of Windows again, for every window: after a shell that fell and
/// told nobody what it had done.
pub fn forget_all() {
    unsafe extern "system" fn each(h: windows_sys::Win32::Foundation::HWND, light: isize) -> i32 {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongW, IsWindowVisible, GWL_STYLE, WS_CAPTION};
        if IsWindowVisible(h) != 0 && GetWindowLongW(h, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION {
            tell(h as isize, None, &[(light == 0) as u32, 0, USUAL, USUAL, USUAL]);
        }
        1
    }
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows(Some(each), windows_light() as isize) };
}

/// The windows there are, and the one in front. Only what changed is told.
pub fn dress(windows: &[isize], front: isize, look: Option<Look>) {
    let mut guard = TOLD.lock().unwrap_or_else(|p| p.into_inner());
    let Some(l) = look else {
        if let Some(all) = guard.take() {
            let light = windows_light();
            for h in all.keys() {
                tell(*h, None, &[!light as u32, 0, USUAL, USUAL, USUAL]);
            }
        }
        return;
    };
    let told = guard.get_or_insert_with(HashMap::new);
    told.retain(|h, _| super::win::is_window(*h));
    for &h in windows {
        let mut new = colours(l, h == front);
        if super::deco::heads(h) {
            new[4] = new[3]; // its title is on Delfin's header bar
        }
        if told.get(&h) != Some(&new) {
            tell(h, told.get(&h), &new);
            told.insert(h, new);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_cosmic_colours() {
        assert_eq!(bgr(0x63d0df), 0xdfd063);
        let l = Look { dark: true, corners: 2 };
        let (a, b) = (colours(l, true), colours(l, false));
        assert_eq!(a[..4], b[..4]);
        assert_ne!(a[4], b[4]);
        assert_eq!(a[1], 1); // DWMWCP_DONOTROUND
    }
}

//! For the accessibility pop-up of the panel: Windows' screen reader and high contrast.

use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_GETHIGHCONTRAST, SPI_SETHIGHCONTRAST};

fn hidden(program: &str, args: &[&str]) -> Option<std::process::Output> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(program).args(args).creation_flags(0x0800_0000).output().ok()
}

pub fn reader() -> bool {
    hidden("tasklist.exe", &["/nh", "/fi", "imagename eq Narrator.exe"]).is_some_and(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains("narrator.exe"))
}

pub fn set_reader(on: bool) {
    if on {
        super::win::shell_open("narrator.exe");
    } else {
        hidden("taskkill.exe", &["/im", "Narrator.exe"]);
    }
}

fn read() -> HIGHCONTRASTW {
    unsafe {
        let mut h: HIGHCONTRASTW = std::mem::zeroed();
        h.cbSize = std::mem::size_of::<HIGHCONTRASTW>() as u32;
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, h.cbSize, &mut h as *mut _ as _, 0);
        h
    }
}

pub fn contrast() -> bool {
    read().dwFlags & HCF_HIGHCONTRASTON != 0
}

pub fn set_contrast(on: bool) {
    let mut h = read();
    h.dwFlags = if on { h.dwFlags | HCF_HIGHCONTRASTON } else { h.dwFlags & !HCF_HIGHCONTRASTON };
    unsafe { SystemParametersInfoW(SPI_SETHIGHCONTRAST, h.cbSize, &mut h as *mut _ as _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) };
}

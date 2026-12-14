//! Delfin's colour, and telling a running shell that the settings changed.
//! (The colours of the windows are in `ui/theme.slint`.)

/// Red, green, blue.
pub const ACCENT: [u8; 3] = [0x3d, 0xae, 0xe9];

/// Signalled when the shell should read its look from the settings again.
#[cfg(windows)]
pub const SHELL_EVENT: &str = r"Local\DelfinShellLook";
/// Signalled when the shell should end.
#[cfg(windows)]
pub const QUIT_EVENT: &str = r"Local\DelfinShellQuit";

#[cfg(windows)]
fn signal(event: &str) -> bool {
    use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent};
    let name: Vec<u16> = event.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let ev = OpenEventW(0x0002 /* EVENT_MODIFY_STATE */, 0, name.as_ptr());
        if ev.is_null() {
            return false;
        }
        SetEvent(ev);
        windows_sys::Win32::Foundation::CloseHandle(ev);
        true
    }
}

/// The shell's look changed (dark mode, glass, the panel): tell a running shell.
#[cfg(windows)]
pub fn notify_shell() {
    signal(SHELL_EVENT);
}

/// Ask a running shell to end. False when there is none.
#[cfg(windows)]
pub fn quit_shell() -> bool {
    signal(QUIT_EVENT)
}

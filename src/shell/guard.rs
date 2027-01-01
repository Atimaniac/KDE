//! Looks after the shell. Windows starts `delfin.exe --shell`; that one starts
//! the shell itself as a second process and waits beside it, asleep:
//!
//! * the shell crashed, or didn't answer for half a minute: it is started again;
//! * four times within two minutes: Explorer, until the next sign-in, so that
//!   nobody is left with an empty screen;
//! * Ctrl+Alt+Win+E: Explorer right away, also when the shell doesn't answer.

use super::{takeover, win};
use std::os::windows::io::AsRawHandle;
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::WindowsAndMessaging::{MsgWaitForMultipleObjects, PeekMessageW, MSG};

/// Ends of the shell that count, and the time they are counted in.
const MANY: usize = 4;
const WITHIN: Duration = Duration::from_secs(120);

/// Whether the shell fell so often that Explorer should take over.
fn too_often(falls: &mut Vec<Instant>, now: Instant) -> bool {
    falls.push(now);
    falls.retain(|t| now.duration_since(*t) < WITHIN);
    falls.len() >= MANY
}

enum End {
    Code(i32),
    Explorer,
}

pub fn run() -> i32 {
    let Ok(exe) = std::env::current_exe() else { return 1 };
    unsafe {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey;
        RegisterHotKey(std::ptr::null_mut(), 1, 0x1 | 0x2 | 0x8 | 0x4000, b'E' as u32);
    }
    let mut falls = Vec::new();
    loop {
        let alone = !win::explorer_running();
        let Ok(mut shell) = Command::new(&exe).args(["--shell", "--guarded"]).spawn() else { return 1 };
        match wait(&mut shell) {
            // It was asked to end: by an update, "Back to Explorer", or another shell runs.
            End::Code(0) => return 0,
            End::Code(c) => {
                super::shell_log(&format!("the shell ended by itself ({c:#x})"));
                if too_often(&mut falls, Instant::now()) {
                    super::shell_log("too often: Explorer until the next sign-in");
                    super::deco::undo_glass();
                    super::frames::forget_all();
                    if !win::explorer_running() {
                        takeover::explorer_for_now();
                    }
                    return 0;
                }
                if alone {
                    send_explorer_away();
                }
            }
            End::Explorer => {
                super::shell_log("Ctrl+Alt+Win+E: Explorer until the next sign-in");
                let _ = shell.kill();
                let _ = shell.wait();
                super::deco::undo_glass();
                super::frames::forget_all();
                if !win::explorer_running() {
                    takeover::explorer_for_now();
                }
                return 0;
            }
        }
    }
}

fn wait(shell: &mut Child) -> End {
    let handle = shell.as_raw_handle() as *mut std::ffi::c_void;
    let mut silent = 0;
    loop {
        unsafe {
            let r = MsgWaitForMultipleObjects(1, &handle, 0, 3000, 0x04FF /* QS_ALLINPUT */);
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, 1) != 0 {
                if msg.message == 0x0312 {
                    return End::Explorer;
                }
            }
            if r == 0 {
                return End::Code(shell.wait().ok().and_then(|s| s.code()).unwrap_or(1));
            }
            if r == 0x102 {
                silent = if hangs(shell.id()) { silent + 1 } else { 0 };
                if silent >= 10 {
                    super::shell_log("the shell didn't answer for half a minute");
                    let _ = shell.kill();
                }
            }
        }
    }
}

fn hangs(pid: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsHungAppWindow;
    win::find_window("Delfin Panel (Slint)").is_some_and(|h| win::pid_of(h) == pid && unsafe { IsHungAppWindow(h as _) } != 0)
}

/// Windows starts Explorer about a second after a shell's window went away
/// without a word. The next Delfin is on its way: that Explorer isn't needed.
fn send_explorer_away() {
    std::thread::spawn(|| {
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(200));
            let tray = win::explorer_tray();
            if tray != 0 {
                takeover::end(win::pid_of(tray));
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls() {
        let t = Instant::now();
        let s = |n| t + Duration::from_secs(n);
        let mut f = Vec::new();
        assert!(!too_often(&mut f, s(0)) && !too_often(&mut f, s(1)) && !too_often(&mut f, s(2)));
        assert!(too_often(&mut f, s(3)));
        // Now and then is no reason to give up.
        let mut f = Vec::new();
        assert!((0..20).all(|i| !too_often(&mut f, s(i * 60))));
    }
}

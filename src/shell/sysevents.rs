//! Session, power and display events for the shell: screen locked and
//! unlocked, remote desktop connected, sleep and wake, screens added,
//! removed or resized, the work area changed.
//!
//! A hidden top-level window on its own thread receives them (broadcasts
//! such as WM_DISPLAYCHANGE skip message-only windows) and raises flags the
//! UI picks up on its next tick.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, TranslateMessage, MSG, WNDCLASSW,
};

/// Screens or resolution changed: place the panels again.
pub const DISPLAY: u32 = 1;
/// Back from sleep or hibernation: refresh everything (clock, network, tray).
pub const RESUMED: u32 = 2;
/// Session changed (unlocked, remote desktop connected / disconnected).
pub const SESSION: u32 = 4;
/// Work area or a system setting changed (another app bar, taskbar settings).
pub const SETTINGS: u32 = 8;

static EVENTS: AtomicU32 = AtomicU32::new(0);
static LOCKED: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);

/// Events since the last call (bit set of the constants above).
pub fn take() -> u32 {
    EVENTS.swap(0, Ordering::Relaxed)
}

/// The screen is locked (or the session is disconnected): nobody sees the
/// panel, so it can stop polling.
pub fn locked() -> bool {
    LOCKED.load(Ordering::Relaxed)
}

fn raise(bit: u32) {
    EVENTS.fetch_or(bit, Ordering::Relaxed);
    super::win::pulse();
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        0x007E /* WM_DISPLAYCHANGE */ | 0x02E0 /* WM_DPICHANGED */ => raise(DISPLAY),
        0x001A /* WM_SETTINGCHANGE */ => {
            // SPI_SETWORKAREA, or a named setting (theme, policy)
            raise(SETTINGS);
            if wparam == 0x002F {
                raise(DISPLAY);
            }
        }
        0x0218 /* WM_POWERBROADCAST */ => match wparam {
            0x0004 /* PBT_APMSUSPEND */ => LOCKED.store(true, Ordering::Relaxed),
            0x0007 /* PBT_APMRESUMESUSPEND */ | 0x0012 /* PBT_APMRESUMEAUTOMATIC */ => {
                LOCKED.store(false, Ordering::Relaxed);
                raise(RESUMED | DISPLAY);
            }
            _ => {}
        },
        0x02B1 /* WM_WTSSESSION_CHANGE */ => match wparam {
            0x7 /* WTS_SESSION_LOCK */ | 0x2 /* WTS_CONSOLE_DISCONNECT */ | 0x4 /* WTS_REMOTE_DISCONNECT */ => {
                LOCKED.store(true, Ordering::Relaxed);
            }
            0x8 /* WTS_SESSION_UNLOCK */ | 0x1 /* WTS_CONSOLE_CONNECT */ | 0x3 /* WTS_REMOTE_CONNECT */ => {
                LOCKED.store(false, Ordering::Relaxed);
                // A remote session often comes with another resolution.
                raise(SESSION | DISPLAY);
            }
            _ => {}
        },
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Start listening (once per process).
pub fn start() {
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::Builder::new()
        .name("delfin-sysevents".into())
        .spawn(|| unsafe {
            let class = super::win::wide("DelfinSysEvents");
            let hinst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc);
            // A real (never shown) top-level window: broadcasts reach it.
            let hwnd = CreateWindowExW(
                0x0000_0080, // WS_EX_TOOLWINDOW
                class.as_ptr(),
                std::ptr::null(),
                0x8000_0000, // WS_POPUP
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return;
            }
            windows_sys::Win32::System::RemoteDesktop::WTSRegisterSessionNotification(hwnd, 0 /* NOTIFY_FOR_THIS_SESSION */);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .ok();
}

//! Windows says when a device comes or goes: nobody has to ask the disks (and
//! wake those that sleep) every few seconds.

use std::ffi::c_void;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;

pub struct Plugs {
    told: Receiver<()>,
    /// Windows does tell.
    works: bool,
    mask: u32,
    /// After a change once more: it is told before everything is ready.
    again: u32,
    rounds: u32,
}

unsafe extern "system" fn said(_: HCMNOTIFICATION, to: *const c_void, _: CM_NOTIFY_ACTION, _: *const CM_NOTIFY_EVENT_DATA, _: u32) -> u32 {
    // SAFETY: made below, never freed (the notification stays for as long as the program).
    let _ = unsafe { &*(to as *const Sender<()>) }.send(());
    0
}

pub fn letters() -> u32 {
    unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() }
}

impl Plugs {
    pub fn new() -> Plugs {
        let (tx, told) = channel::<()>();
        let works = unsafe {
            let mut f: CM_NOTIFY_FILTER = std::mem::zeroed();
            f.cbSize = std::mem::size_of::<CM_NOTIFY_FILTER>() as u32;
            f.Flags = CM_NOTIFY_FILTER_FLAG_ALL_INTERFACE_CLASSES;
            f.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE;
            let mut h: HCMNOTIFICATION = std::mem::zeroed();
            let to: &'static Sender<()> = Box::leak(Box::new(tx));
            CM_Register_Notification(&f, to as *const Sender<()> as *const c_void, Some(said), &mut h) == CR_SUCCESS
        };
        Plugs { told, works, mask: letters(), again: 0, rounds: 0 }
    }

    /// Wait for at most `t`; has something changed (or may it have, where Windows doesn't tell)?
    pub fn wait(&mut self, t: Duration) -> bool {
        let mut new = self.told.recv_timeout(t).is_ok();
        if new {
            // (Many at once, for one thing plugged in.)
            std::thread::sleep(Duration::from_millis(400));
            while self.told.try_recv().is_ok() {}
        }
        // Drives of the network, and those that were given another letter.
        let m = letters();
        new |= std::mem::replace(&mut self.mask, m) != m;
        self.rounds = self.rounds.wrapping_add(1);
        if new {
            self.again = 2;
            return true;
        }
        if self.again > 0 {
            self.again -= 1;
            return true;
        }
        !self.works && self.rounds.is_multiple_of(4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_and_looks_twice() {
        let mut p = Plugs::new();
        p.works = true;
        while p.told.try_recv().is_ok() {}
        assert!(!p.wait(Duration::from_millis(5)));
        p.mask ^= 1 << 25;
        assert_eq!([(); 4].map(|_| p.wait(Duration::from_millis(5))), [true, true, true, false]);
    }
}

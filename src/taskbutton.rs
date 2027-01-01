//! The button of this window on the taskbar shows how far its copying is
//! (Explorer's taskbar and Delfin's own).

use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList, TBPF_NOPROGRESS, TBPF_NORMAL};

#[derive(Default)]
pub struct TaskButton {
    list: Option<ITaskbarList3>,
    /// In percent; None: nothing.
    shown: Option<u64>,
}

impl TaskButton {
    pub fn show(&mut self, part: Option<f32>) {
        let now = part.map(|p| (p.clamp(0.0, 1.0) * 100.0) as u64);
        if now == self.shown {
            return;
        }
        self.shown = now;
        unsafe {
            if self.list.is_none() {
                self.list = CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_ALL).ok().filter(|l| l.HrInit().is_ok());
            }
            let Some(l) = &self.list else { return };
            let h = windows::Win32::Foundation::HWND(crate::dragdrop::main_window() as _);
            let _ = match now {
                Some(p) => l.SetProgressState(h, TBPF_NORMAL).and_then(|_| l.SetProgressValue(h, p, 100)),
                None => l.SetProgressState(h, TBPF_NOPROGRESS),
            };
        }
    }
}

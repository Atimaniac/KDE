//! A picture that follows the pointer, also between windows: an app on its way
//! from the library to the dock, an icon pulled off the dock.

use super::anim::{empty, ghost_window, Painter, Shot};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, ShowWindow, SW_SHOWNOACTIVATE};

pub struct Carry {
    shot: Shot,
    painter: Painter,
    ghost: isize,
}

impl Carry {
    /// `size`: in pixels of the screen.
    pub fn new(icon: &slint::Image, size: i32) -> Option<Carry> {
        let b = icon.to_rgba8()?;
        let from = image::RgbaImage::from_raw(b.width(), b.height(), b.as_bytes().to_vec())?;
        let to = image::imageops::thumbnail(&from, size.max(8) as u32, size.max(8) as u32);
        unsafe {
            let shot = empty(size.max(8), size.max(8))?;
            let px = std::slice::from_raw_parts_mut(shot.bits as *mut u32, (shot.w * shot.h) as usize);
            for (t, p) in px.iter_mut().zip(to.pixels()) {
                let a = p.0[3] as u32;
                let k = |c: u8| (c as u32 * a + 127) / 255;
                *t = a << 24 | k(p.0[0]) << 16 | k(p.0[1]) << 8 | k(p.0[2]);
            }
            let ghost = ghost_window(RECT { left: 0, top: 0, right: shot.w, bottom: shot.h });
            (!ghost.is_null()).then(|| Carry { shot, painter: Painter::new(ghost), ghost: ghost as isize })
        }
    }

    /// Its middle goes there.
    pub fn to(&mut self, (x, y): (i32, i32), alpha: u8) {
        let (w, h) = (self.shot.w, self.shot.h);
        let (l, t) = (x - w / 2, y - h / 2);
        unsafe {
            self.painter.present(&self.shot, RECT { left: l, top: t, right: l + w, bottom: t + h }, alpha);
            ShowWindow(self.ghost as _, SW_SHOWNOACTIVATE);
        }
    }
}

impl Drop for Carry {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.ghost as _) };
    }
}

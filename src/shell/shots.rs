//! Small pictures of windows and of the whole screen, for the dock (a
//! minimised window has no picture of its own any more) and for the
//! workspaces that aren't shown. They stay in memory.

use std::ffi::c_void;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Width, height, RGBA.
pub type Picture = (usize, usize, Vec<u8>);

/// `w` x `h` made to fit into `most` x `most`, never larger.
pub fn fit(w: i32, h: i32, most: i32) -> (i32, i32) {
    let long = w.max(h).max(1);
    if long <= most {
        return (w.max(1), h.max(1));
    }
    (((w as i64 * most as i64 / long as i64) as i32).max(1), ((h as i64 * most as i64 / long as i64) as i32).max(1))
}

/// What the screen shows there, made smaller. (A copy of what is drawn
/// already: nobody has to draw anything for it.)
pub fn of_screen(r: [i32; 4], most: i32) -> Option<Picture> {
    let (w, h) = (r[2] - r[0], r[3] - r[1]);
    if w < 8 || h < 8 {
        return None;
    }
    let (tw, th) = fit(w, h, most);
    unsafe {
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return None;
        }
        let dc = CreateCompatibleDC(screen);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = tw;
        bi.bmiHeader.biHeight = -th;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut bits: *mut c_void = null_mut();
        let bmp = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let mut out = None;
        if !bmp.is_null() && !bits.is_null() {
            let old = SelectObject(dc, bmp);
            SetStretchBltMode(dc, HALFTONE);
            SetBrushOrgEx(dc, 0, 0, null_mut());
            if StretchBlt(dc, 0, 0, tw, th, screen, r[0], r[1], w, h, SRCCOPY) != 0 {
                GdiFlush();
                let px = std::slice::from_raw_parts(bits as *const u8, (tw * th * 4) as usize);
                out = Some((tw as usize, th as usize, px.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], 255]).collect()));
            }
            SelectObject(dc, old);
            DeleteObject(bmp);
        }
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
        out
    }
}

/// The window in front, as it looks on the screen.
pub fn of_front(h: isize, most: i32) -> Option<Picture> {
    unsafe {
        if GetForegroundWindow() != h as HWND || IsIconic(h as HWND) != 0 || IsWindowVisible(h as HWND) == 0 {
            return None;
        }
    }
    let r = super::tiling::visible(h);
    // (What sticks out of the screen has no picture.)
    let (x, y) = unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN)) };
    let (w, hh) = unsafe { (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)) };
    of_screen([r[0].max(x), r[1].max(y), r[2].min(x + w), r[3].min(y + hh)], most)
}

#[cfg(test)]
mod tests {
    #[test]
    fn fits() {
        assert_eq!(super::fit(1920, 1080, 160), (160, 90));
        assert_eq!(super::fit(600, 1200, 160), (80, 160));
        assert_eq!(super::fit(100, 50, 160), (100, 50));
        assert_eq!(super::fit(5000, 3, 160), (160, 1));
    }
}

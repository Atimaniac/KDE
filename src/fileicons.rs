//! Real Windows icons for files that carry their own: programs (.exe),
//! shortcuts (.lnk, .url), icon files (.ico) and a few more. Everything else
//! gets Delfin's own drawn icons (`files::look`).

use std::path::Path;

/// Extensions whose icon is stored in the file itself.
pub fn has_own_icon(ext: &str) -> bool {
    matches!(ext, "exe" | "lnk" | "url" | "ico" | "msi" | "appref-ms" | "cpl" | "scr" | "cur")
}

type Pixels = (usize, usize, Vec<u8>);

/// The file's icon as Windows shows it; tier 0 = 16 px, 1 = 32 px, 2 = 48 px.
#[cfg(windows)]
fn load(path: &Path, tier: u8) -> Option<Pixels> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Controls::ImageList_GetIcon;
    use windows_sys::Win32::UI::Shell::{SHGetFileInfoW, SHGetImageList, SHFILEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyIcon;
    const IID_IIMAGELIST: windows_sys::core::GUID = windows_sys::core::GUID::from_u128(0x46eb5926_582e_4017_9fdf_e8998daa0950);
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let mut info: SHFILEINFOW = std::mem::zeroed();
        if SHGetFileInfoW(w.as_ptr(), 0, &mut info, std::mem::size_of::<SHFILEINFOW>() as u32, 0x4000 /* SHGFI_SYSICONINDEX */) == 0 {
            return None;
        }
        let mut list: *mut std::ffi::c_void = std::ptr::null_mut();
        let which = match tier { 0 => 1 /* SHIL_SMALL */, 1 => 0 /* SHIL_LARGE */, _ => 2 /* SHIL_EXTRALARGE */ };
        if SHGetImageList(which, &IID_IIMAGELIST, &mut list) < 0 || list.is_null() {
            return None;
        }
        let icon = ImageList_GetIcon(list as isize, info.iIcon, 0x1 /* ILD_TRANSPARENT */);
        if icon.is_null() {
            return None;
        }
        let px = crate::shell::win::icon_rgba(icon as isize);
        DestroyIcon(icon);
        px
    }
}

#[cfg(not(windows))]
fn load(_path: &Path, _tier: u8) -> Option<Pixels> {
    None
}

/// A file's icon, read now (it takes a moment): tier 0 = 16 px, 1 = 32 px, 2 = 48 px.
pub fn icon_pixels(path: &Path, tier: u8) -> Option<(usize, usize, Vec<u8>)> {
    load(path, tier)
}

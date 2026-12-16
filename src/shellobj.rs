//! Shell objects for files: item ID lists and the COM objects the shell
//! hands out for a set of files (drag data, drop targets, context menus).
//! Shared by drag and drop (`dragdrop.rs`) and the native menu (`nativemenu.rs`).

use std::path::{Path, PathBuf};
use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{ILFindLastID, ILFree, IShellFolder, SHBindToParent, SHGetDesktopFolder, SHParseDisplayName};

/// An absolute item ID list, freed when dropped.
pub struct Pidl(pub *mut ITEMIDLIST);

impl Drop for Pidl {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { ILFree(Some(self.0)) };
        }
    }
}

pub fn pidl(path: &Path) -> Option<Pidl> {
    let mut p: *mut ITEMIDLIST = std::ptr::null_mut();
    // (On a phone or the like: by the name the shell knows it under.)
    let name = if crate::device::is_device(path) { HSTRING::from(crate::device::shell_name(path)?) } else { HSTRING::from(path.as_os_str()) };
    unsafe { SHParseDisplayName(&name, None, &mut p, 0, None).ok()? };
    (!p.is_null()).then_some(Pidl(p))
}

/// A shell object (`IDataObject`, `IDropTarget`, `IContextMenu`, …) for these
/// items. They must share one folder; items from elsewhere are left out.
pub fn ui_object<T: Interface>(hwnd: HWND, paths: &[PathBuf]) -> Option<T> {
    let first = paths.first()?;
    let parent_dir = first.parent().map(Path::to_path_buf);
    let pidls: Vec<Pidl> = paths
        .iter()
        .filter(|p| p.parent().map(Path::to_path_buf) == parent_dir)
        .filter_map(|p| pidl(p))
        .collect();
    let head = pidls.first()?;
    unsafe {
        let folder: IShellFolder = SHBindToParent(head.0, None).ok()?;
        let children: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| ILFindLastID(p.0) as *const ITEMIDLIST).collect();
        folder.GetUIObjectOf(hwnd, &children, None).ok()
    }
}

/// The shell folder object of a directory.
pub fn folder(dir: &Path) -> Option<IShellFolder> {
    let p = pidl(dir)?;
    unsafe {
        let desktop = SHGetDesktopFolder().ok()?;
        // The desktop itself has an empty ID list and can't be bound to.
        if (*p.0).mkid.cb == 0 {
            return Some(desktop);
        }
        desktop.BindToObject(p.0, None).ok()
    }
}

/// A view object of a directory (its background context menu, its drop target).
pub fn folder_view_object<T: Interface>(hwnd: HWND, dir: &Path) -> Option<T> {
    unsafe { folder(dir)?.CreateViewObject(hwnd).ok() }
}

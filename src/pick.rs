//! Windows' own windows for choosing a file. They wait for an answer: call them
//! with nothing borrowed.

use std::path::{Path, PathBuf};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FileOpenDialog, FileSaveDialog, IFileDialog, IShellItem, SHCreateItemFromParsingName, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};

/// `filters`: what is shown, and the patterns (`*.txt;*.md`).
fn ask(save: bool, folders: bool, owner: isize, folder: Option<&Path>, name: &str, filters: &[(&str, &str)]) -> Option<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let d: IFileDialog = CoCreateInstance(if save { &FileSaveDialog } else { &FileOpenDialog }, None, CLSCTX_INPROC_SERVER).ok()?;
        let texts: Vec<(HSTRING, HSTRING)> = filters.iter().map(|f| (HSTRING::from(f.0), HSTRING::from(f.1))).collect();
        let specs: Vec<COMDLG_FILTERSPEC> = texts.iter().map(|t| COMDLG_FILTERSPEC { pszName: PCWSTR(t.0.as_ptr()), pszSpec: PCWSTR(t.1.as_ptr()) }).collect();
        if !specs.is_empty() {
            d.SetFileTypes(&specs).ok()?;
        }
        if let Ok(o) = d.GetOptions() {
            let _ = d.SetOptions(o | FOS_FORCEFILESYSTEM | if folders { FOS_PICKFOLDERS } else { Default::default() });
        }
        if let Some(f) = folder {
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(f), None) {
                let _ = d.SetFolder(&item);
            }
        }
        if !name.is_empty() {
            let _ = d.SetFileName(&HSTRING::from(name));
        }
        // (An error is also what "Cancel" comes back as.)
        d.Show(Some(HWND(owner as *mut _))).ok()?;
        let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = p.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(p.0 as *const _));
        path
    }
}

pub fn open_file(owner: isize, folder: Option<&Path>, filters: &[(&str, &str)]) -> Option<PathBuf> {
    ask(false, false, owner, folder, "", filters)
}

pub fn open_folder(owner: isize, folder: Option<&Path>) -> Option<PathBuf> {
    ask(false, true, owner, folder, "", &[])
}

pub fn save_file(owner: isize, folder: Option<&Path>, name: &str, filters: &[(&str, &str)]) -> Option<PathBuf> {
    ask(true, false, owner, folder, name, filters)
}

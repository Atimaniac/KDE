//! "This PC" and what has no drive letter: phones, cameras and players that
//! are plugged in. `::PC` is the list of drives and devices; `::PC\Galaxy
//! S22\Phone\DCIM` is a folder on a phone, named as Windows shows it.
//!
//! Such a device is no part of the file system: Windows' shell reads it (as
//! Explorer does), one folder at a time. Files are copied from it and to it by
//! the shell too, which shows its own progress window; what is opened is
//! copied to a temporary folder first.

use crate::fsops::Entry;
use crate::i18n::tr;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use windows::core::{implement, Interface, Ref, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Storage::EnhancedStorage::{PKEY_DateModified, PKEY_Size};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
use windows::Win32::System::SystemServices::{SFGAO_FILESYSTEM, SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FileOperation, IEnumShellItems, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem, IShellItem2,
    SHCreateItemFromParsingName, FOF_NOCONFIRMMKDIR, FOF_SILENT,
    SIGDN, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEEDITING,
};

/// The list of drives and devices.
pub const ROOT: &str = "::PC";
/// "This PC", as the shell knows it.
const THIS_PC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";

/// The shell's own name of everything that was listed: shown path (lower case) -> (shell name, a folder).
static KNOWN: Mutex<Option<HashMap<String, (String, bool)>>> = Mutex::new(None);

fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

fn remember(p: &Path, shell_name: &str, folder: bool) {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key(p), (shell_name.to_string(), folder));
}

fn known(p: &Path) -> Option<(String, bool)> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&key(p)).cloned()
}

/// `::PC` or something in it.
pub fn is_device(p: &Path) -> bool {
    let s = p.to_string_lossy();
    // (`get`: any text can come here, cut anywhere it need not be a letter's edge.)
    s.eq_ignore_ascii_case(ROOT) || s.get(..ROOT.len()).is_some_and(|head| head.eq_ignore_ascii_case(ROOT)) && s[ROOT.len()..].starts_with(['\\', '/'])
}

pub fn is_root(p: &Path) -> bool {
    p.to_string_lossy().eq_ignore_ascii_case(ROOT)
}

/// A folder there (a device, or a folder on one)?
pub fn is_folder(p: &Path) -> bool {
    is_root(p) || is_device(p) && (known(p).is_some_and(|k| k.1) || item_of(p).is_some_and(|i| is_folder_item(&i)))
}

fn com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn name_of(item: &IShellItem, kind: SIGDN) -> Option<String> {
    unsafe {
        let p = item.GetDisplayName(kind).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty())
    }
}

fn is_folder_item(item: &IShellItem) -> bool {
    unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM).is_ok_and(|a| a.contains(SFGAO_FOLDER) && !a.contains(SFGAO_STREAM)) }
}

fn children(item: &IShellItem) -> Result<Vec<IShellItem>, String> {
    unsafe {
        let list: IEnumShellItems = item.BindToHandler(None, &BHID_EnumItems).map_err(|e| e.message())?;
        let mut out = Vec::new();
        loop {
            let mut one = [None];
            let mut got = 0u32;
            if list.Next(&mut one, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            if let Some(i) = one[0].take() {
                out.push(i);
            }
        }
        Ok(out)
    }
}

fn from_shell_name(name: &str) -> Option<IShellItem> {
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(name), None).ok() }
}

/// The name an item is listed under: with its extension, whatever Explorer is set to show.
fn shown_name(item: &IShellItem, device: bool) -> Option<String> {
    if device {
        name_of(item, SIGDN_NORMALDISPLAY)
    } else {
        name_of(item, SIGDN_PARENTRELATIVEEDITING).or_else(|| name_of(item, SIGDN_NORMALDISPLAY))
    }
    // (A name can't hold these here: it is one step of a path.)
    .map(|n| n.replace(['\\', '/'], "_"))
}

/// The shell's item for a path under `::PC` (asking the device, folder by
/// folder, for what wasn't listed yet).
fn item_of(p: &Path) -> Option<IShellItem> {
    com();
    if is_root(p) {
        return from_shell_name(THIS_PC);
    }
    if let Some(item) = known(p).and_then(|(name, _)| from_shell_name(&name)) {
        return Some(item);
    }
    let parent = item_of(p.parent()?)?;
    let wanted = p.file_name()?.to_string_lossy().to_lowercase();
    let devices = is_root(p.parent()?);
    children(&parent).ok()?.into_iter().find(|c| shown_name(c, devices).is_some_and(|n| n.to_lowercase() == wanted))
}

/// The name the shell knows something under `::PC` by (to drag it, or drop onto it).
pub fn shell_name(p: &Path) -> Option<String> {
    if let Some((name, _)) = known(p) {
        return Some(name);
    }
    name_of(&item_of(p)?, SIGDN_DESKTOPABSOLUTEPARSING)
}

fn size_text(bytes: u64) -> String {
    crate::fsops::fmt_size(bytes)
}

/// What `::PC` or a folder on a device holds.
pub fn list(dir: &Path) -> Result<Vec<Entry>, String> {
    list_with(dir, &mut |_| {})
}

/// The same; `so_far` is told now and then what was found until then (a
/// phone takes minutes to name the thousands of pictures of a folder).
pub fn list_with(dir: &Path, so_far: &mut dyn FnMut(&[Entry])) -> Result<Vec<Entry>, String> {
    com();
    let mut told = std::time::Instant::now();
    let mut out = Vec::new();
    if is_root(dir) {
        // The drives, as the places on the left show them.
        for d in crate::platform::drives() {
            let note = if d.total > 0 { crate::i18n::trf("{} free of {}", &[&size_text(d.free), &size_text(d.total)]) } else { String::new() };
            out.push(Entry { name: d.label, path: d.root, is_dir: true, size: d.total, modified: None, hidden: false, ext: String::new(), note });
        }
    }
    let item = item_of(dir).ok_or_else(|| tr("The device isn't there any more").to_string())?;
    let found: IEnumShellItems = unsafe { item.BindToHandler(None, &BHID_EnumItems).map_err(|e| e.message())? };
    loop {
        let mut one = [None];
        let mut got = 0u32;
        if unsafe { found.Next(&mut one, Some(&mut got)) }.is_err() || got == 0 {
            break;
        }
        let Some(c) = one[0].take() else { continue };
        if told.elapsed() >= Duration::from_millis(700) && !out.is_empty() {
            told = std::time::Instant::now();
            so_far(&out);
        }
        let attributes = unsafe { c.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM | SFGAO_FILESYSTEM).unwrap_or_default() };
        // On "This PC": only what has no drive letter (the drives are above,
        // the user's folders are among the places).
        if is_root(dir) && attributes.contains(SFGAO_FILESYSTEM) {
            continue;
        }
        let Some(name) = shown_name(&c, is_root(dir)) else { continue };
        let Some(shell_name) = name_of(&c, SIGDN_DESKTOPABSOLUTEPARSING) else { continue };
        let is_dir = attributes.contains(SFGAO_FOLDER) && !attributes.contains(SFGAO_STREAM);
        let path = dir.join(&name);
        remember(&path, &shell_name, is_dir);
        let (mut size, mut modified) = (0u64, None);
        if !is_dir {
            if let Ok(more) = c.cast::<IShellItem2>() {
                unsafe {
                    size = more.GetUInt64(&PKEY_Size).unwrap_or(0);
                    if let Ok(t) = more.GetFileTime(&PKEY_DateModified) {
                        // 100 ns since 1601 -> since 1970.
                        let ticks = (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
                        modified = ticks.checked_sub(116_444_736_000_000_000).map(|n| SystemTime::UNIX_EPOCH + Duration::from_nanos(n * 100));
                    }
                }
            }
        }
        let ext = if is_dir { String::new() } else { Path::new(&name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() };
        let note = if is_root(dir) { tr("Portable device").to_string() } else { String::new() };
        out.push(Entry { name, path, is_dir, size, modified, hidden: false, ext, note });
    }
    Ok(out)
}

/// Phones and other devices without a drive letter: (name, path under `::PC`).
pub fn portable() -> Vec<(String, PathBuf)> {
    list(Path::new(ROOT)).map(|v| v.into_iter().filter(|e| is_device(&e.path)).map(|e| (e.name, e.path)).collect()).unwrap_or_default()
}

/// (free, in all) of a storage of a phone.
pub fn room(p: &Path) -> Option<(u64, u64)> {
    use windows::Win32::Storage::EnhancedStorage::{PKEY_Capacity, PKEY_FreeSpace};
    let i = item_of(p)?.cast::<IShellItem2>().ok()?;
    unsafe { Some((i.GetUInt64(&PKEY_FreeSpace).ok()?, i.GetUInt64(&PKEY_Capacity).ok().filter(|t| *t > 0)?)) }
}

/// How full the battery of a phone is, in percent.
pub fn battery(p: &Path) -> Option<u32> {
    use windows::Win32::Devices::PortableDevices::*;
    com();
    // The shell's name of it is "::{This PC}\\\?\usb#vid_…": the device's own name is the end.
    let name = shell_name(p)?;
    let id = HSTRING::from(&name[name.find(r"\\?\")?..]);
    unsafe {
        let client: IPortableDeviceValues = CoCreateInstance(&PortableDeviceValues, None, CLSCTX_ALL).ok()?;
        client.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, 0x8000_0000 /* GENERIC_READ */).ok()?;
        let d: IPortableDevice = CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_ALL).ok()?;
        d.Open(&id, &client).ok()?;
        let keys: IPortableDeviceKeyCollection = CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_ALL).ok()?;
        keys.Add(&WPD_DEVICE_POWER_LEVEL).ok()?;
        let values = d.Content().ok()?.Properties().ok()?.GetValues(windows::core::w!("DEVICE"), &keys).ok();
        let level = values.and_then(|v| v.GetUnsignedIntegerValue(&WPD_DEVICE_POWER_LEVEL).ok());
        let _ = d.Close();
        level.filter(|l| *l <= 100)
    }
}

// ---------------------------------------------------------------- copying

/// Hears from the shell how far its copying is, for the bar at the bottom of
/// the window; and tells it to go no further when the user stopped it.
#[implement(IFileOperationProgressSink)]
struct Listener;

type Done = windows::core::Result<()>;

fn go_on() -> Done {
    if crate::fsops::progress::stopped() {
        Err(windows::core::Error::from(windows::Win32::Foundation::E_ABORT))
    } else {
        Ok(())
    }
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for Listener_Impl {
    fn StartOperations(&self) -> Done {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> Done {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        Ok(())
    }
    fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Done {
        Ok(())
    }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        go_on()
    }
    fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Done {
        Ok(())
    }
    fn PreCopyItem(&self, _: u32, item: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        if let Some(name) = item.as_ref().and_then(|i| name_of(i, SIGDN_PARENTRELATIVEEDITING).or_else(|| name_of(i, SIGDN_NORMALDISPLAY))) {
            crate::fsops::progress::file(&name);
        }
        go_on()
    }
    fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Done {
        Ok(())
    }
    fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> Done {
        go_on()
    }
    fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, _: HRESULT, _: Ref<IShellItem>) -> Done {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        Ok(())
    }
    fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> Done {
        Ok(())
    }
    fn UpdateProgress(&self, total: u32, so_far: u32) -> Done {
        crate::fsops::progress::steps(so_far as u64, total as u64);
        Ok(())
    }
    fn ResetTimer(&self) -> Done {
        Ok(())
    }
    fn PauseTimer(&self) -> Done {
        Ok(())
    }
    fn ResumeTimer(&self) -> Done {
        Ok(())
    }
}

fn operation() -> Result<IFileOperation, String> {
    com();
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(|e| e.message())?;
        // Without Windows' own progress window: the bar at the bottom of ours
        // shows it. (It still asks its own questions and says what went wrong.)
        op.SetOperationFlags(FOF_NOCONFIRMMKDIR | FOF_SILENT).map_err(|e| e.message())?;
        let listener: IFileOperationProgressSink = Listener.into();
        let _ = op.Advise(&listener);
        Ok(op)
    }
}

fn any_item(p: &Path) -> Result<IShellItem, String> {
    let found = if is_device(p) { item_of(p) } else { from_shell_name(&p.to_string_lossy()) };
    found.ok_or_else(|| crate::i18n::trf("Not found: {}", &[&p.display()]))
}

/// Copy files and folders, of which either the sources or the destination
/// (or both) are on a device, into the folder `dest`.
pub fn copy_to(paths: &[PathBuf], dest: &Path) -> Result<String, String> {
    if is_root(dest) {
        return Err(tr("Nothing can be put here").into());
    }
    if !is_device(dest) {
        std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    }
    let op = operation()?;
    let folder = any_item(dest)?;
    unsafe {
        for p in paths {
            op.CopyItem(&any_item(p)?, &folder, PCWSTR::null(), None).map_err(|e| e.message())?;
        }
        op.PerformOperations().map_err(|e| e.message())?;
        if op.GetAnyOperationsAborted().is_ok_and(|a| a.as_bool()) {
            return Err(tr("Copying was stopped").into());
        }
    }
    Ok(format!("{}: {}", tr("Copied"), paths.len()))
}

/// Delete from a device (there is no bin there).
pub fn delete(paths: &[PathBuf]) -> Result<String, String> {
    let op = operation()?;
    unsafe {
        for p in paths {
            op.DeleteItem(&any_item(p)?, None).map_err(|e| e.message())?;
        }
        op.PerformOperations().map_err(|e| e.message())?;
    }
    Ok(format!("{}: {}", tr("Deleted"), paths.len()))
}

fn temp_root() -> PathBuf {
    std::env::temp_dir().join("delfin-device")
}

/// Copies made to open files are thrown away a day later.
pub fn clean_up() {
    for e in std::fs::read_dir(temp_root()).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|d| d > Duration::from_secs(24 * 3600)));
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Copy these to a new temporary folder; where they are there.
pub fn take_out(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let dest = temp_root().join(format!("{stamp}-{}-{n}", std::process::id()));
    copy_to(paths, &dest)?;
    Ok(paths.iter().filter_map(|p| p.file_name()).map(|name| dest.join(name)).filter(|p| p.exists()).collect())
}

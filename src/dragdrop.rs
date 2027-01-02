//! Drag and drop between Delfin and the rest of Windows, the way Explorer does it.
//!
//! * Out: dragging items hands the shell's own data object to `SHDoDragDrop`,
//!   so they can be dropped on Explorer, the desktop, a mail, a browser…
//! * In: Delfin's window gets an `IDropTarget` that forwards everything to the
//!   shell's drop target of what is under the pointer: a folder item, a
//!   program (drop to open with it), an archive, or else the folder shown.
//!   So copy / move / link, the right-drag menu, Shift / Ctrl / Alt and files
//!   dragged out of mail or browsers behave exactly as in Explorer.
//!
//! The window tells this module where its folders and items are (`set_zones`).

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;
use windows::core::{implement, Ref, Result as WinResult};
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::{CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, RevokeDragDrop, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK,
    DROPEFFECT_MOVE, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{CLSID_DragDropHelper, IDropTargetHelper, SHDoDragDrop};

/// One place things can be dropped: an item, or a pane (its folder).
struct Zone {
    /// In the window, in logical pixels: left, top, right, bottom.
    rect: [f32; 4],
    path: PathBuf,
    item: bool,
}

struct Zones {
    /// Screen pixels per logical pixel.
    scale: f32,
    list: Vec<Zone>,
}

static ZONES: Mutex<Zones> = Mutex::new(Zones { scale: 1.0, list: Vec::new() });

/// Set when something was dropped on us: the panes reload.
static DROPPED: AtomicBool = AtomicBool::new(false);

/// What the window shows now, and where: each pane, then its items
/// (rectangle in logical pixels, path, is an item).
pub fn set_zones(scale: f32, list: Vec<([f32; 4], PathBuf, bool)>) {
    let mut z = ZONES.lock().unwrap_or_else(|p| p.into_inner());
    z.scale = scale;
    z.list = list.into_iter().map(|(rect, path, item)| Zone { rect, path, item }).collect();
}

/// What is under this screen point: (path, is an item).
fn zone_at(x: i32, y: i32) -> Option<(PathBuf, bool)> {
    let mut pt = windows_sys::Win32::Foundation::POINT { x, y };
    unsafe {
        windows_sys::Win32::Graphics::Gdi::ScreenToClient(main_window() as _, &mut pt);
    }
    let z = ZONES.lock().unwrap_or_else(|p| p.into_inner());
    let (x, y) = (pt.x as f32 / z.scale, pt.y as f32 / z.scale);
    let inside = |r: &[f32; 4]| x >= r[0] && x < r[2] && y >= r[1] && y < r[3];
    // Items come after their pane, so look from the end.
    z.list.iter().rev().find(|zone| inside(&zone.rect)).map(|zone| (zone.path.clone(), zone.item))
}

/// Something was dropped on us since the last call (reload the folders).
pub fn take_dropped() -> bool {
    DROPPED.swap(false, Ordering::Relaxed)
}

// ---------------------------------------------------------------- window

static MAIN: AtomicIsize = AtomicIsize::new(0);

/// Delfin's main window (the visible top-level window of this UI thread).
pub fn main_window() -> isize {
    let cached = MAIN.load(Ordering::Relaxed);
    if cached != 0 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(cached as _) } != 0 {
        return cached;
    }
    unsafe extern "system" fn cb(h: windows_sys::Win32::Foundation::HWND, l: isize) -> i32 {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindow, IsWindowVisible, GW_OWNER};
        if IsWindowVisible(h) != 0 && GetWindow(h, GW_OWNER).is_null() {
            *(l as *mut isize) = h as isize;
            return 0;
        }
        1
    }
    let mut found: isize = 0;
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::EnumThreadWindows(
            windows_sys::Win32::System::Threading::GetCurrentThreadId(),
            Some(cb),
            &mut found as *mut isize as isize,
        );
    }
    MAIN.store(found, Ordering::Relaxed);
    found
}

// ---------------------------------------------------------------- dragging out

/// Drag these items (all from one folder) out of Delfin. Returns once they
/// were dropped somewhere or the drag was cancelled.
pub fn drag_out(paths: &[PathBuf]) -> bool {
    let hwnd = HWND(main_window() as _);
    let Some(data) = crate::shellobj::ui_object::<IDataObject>(hwnd, paths) else { return false };
    let r = unsafe { SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK) };
    // (Wine has no source of its own to give: for trying it out there.)
    #[cfg(debug_assertions)]
    let r = if r.is_err() { trial::drag(&data) } else { r };
    // The drag loop ate the button release; give it back so the window
    // doesn't think the button is still down.
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, PostMessageW};
        let mut pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        windows_sys::Win32::Graphics::Gdi::ScreenToClient(hwnd.0 as _, &mut pt);
        let lp = ((pt.y as u16 as u32) << 16 | pt.x as u16 as u32) as isize;
        PostMessageW(hwnd.0 as _, 0x0202 /* WM_LBUTTONUP */, 0, lp);
    }
    DROPPED.store(true, Ordering::Relaxed); // a move takes items away from here
    r.is_ok()
}

#[cfg(debug_assertions)]
mod trial {
    use windows::core::{implement, Result, BOOL, HRESULT};
    use windows::Win32::Foundation::{DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, S_OK};
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{DoDragDrop, IDropSource, IDropSource_Impl, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
    use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};

    #[implement(IDropSource)]
    struct Source;

    impl IDropSource_Impl for Source_Impl {
        fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
            if escape.as_bool() {
                DRAGDROP_S_CANCEL
            } else if keys.0 & MK_LBUTTON.0 == 0 {
                DRAGDROP_S_DROP
            } else {
                S_OK
            }
        }

        fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
            DRAGDROP_S_USEDEFAULTCURSORS
        }
    }

    pub fn drag(data: &IDataObject) -> Result<DROPEFFECT> {
        let (source, mut e): (IDropSource, _) = (Source.into(), DROPEFFECT::default());
        unsafe { DoDragDrop(data, &source, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK, &mut e) }.ok().map(|_| e)
    }
}

// ---------------------------------------------------------------- dropping in

#[implement(IDropTarget)]
struct Target {
    hwnd: HWND,
    state: RefCell<Inner>,
}

#[derive(Default)]
struct Inner {
    data: Option<IDataObject>,
    /// The shell's drop target under the pointer, and what it is.
    current: Option<(PathBuf, IDropTarget)>,
    helper: Option<IDropTargetHelper>,
}

impl Target {
    /// The shell's drop target for this screen point (changes as the pointer moves).
    fn retarget(&self, inner: &mut Inner, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> WinResult<bool> {
        let want = zone_at(pt.x, pt.y);
        let same = match (&inner.current, &want) {
            (Some((a, _)), Some((b, _))) => a == b,
            (None, None) => true,
            _ => false,
        };
        if same {
            return Ok(false);
        }
        if let Some((_, old)) = inner.current.take() {
            unsafe {
                let _ = old.DragLeave();
            }
        }
        let Some((path, item)) = want else { return Ok(true) };
        let target: Option<IDropTarget> = if item {
            // A folder, a program, an archive… or nothing for plain files:
            // then the folder shown takes it.
            crate::shellobj::ui_object(self.hwnd, std::slice::from_ref(&path)).or_else(|| {
                path.parent().and_then(|d| crate::shellobj::folder_view_object(self.hwnd, d))
            })
        } else {
            crate::shellobj::folder_view_object(self.hwnd, &path)
        };
        if let (Some(t), Some(data)) = (target, inner.data.clone()) {
            unsafe {
                t.DragEnter(&data, keys, *pt, effect)?;
            }
            inner.current = Some((path, t));
        }
        Ok(true)
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<'_, IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> WinResult<()> {
        let mut inner = self.state.borrow_mut();
        inner.data = data.cloned();
        inner.current = None;
        if inner.helper.is_none() {
            inner.helper = unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok() };
        }
        let offered = unsafe { *effect };
        if let (Some(h), Some(d)) = (&inner.helper, &inner.data) {
            unsafe {
                let _ = h.DragEnter(self.hwnd, d, &POINT { x: pt.x, y: pt.y }, offered);
            }
        }
        let entered = self.retarget(&mut inner, keys, pt, effect)?;
        if !entered || inner.current.is_none() {
            unsafe { *effect = if inner.current.is_some() { *effect } else { DROPEFFECT_NONE } };
        }
        Ok(())
    }

    fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> WinResult<()> {
        let mut inner = self.state.borrow_mut();
        let offered = unsafe { *effect };
        let entered = self.retarget(&mut inner, keys, pt, effect)?;
        match &inner.current {
            Some((_, t)) if !entered => unsafe { t.DragOver(keys, *pt, effect)? },
            Some(_) => {}
            None => unsafe { *effect = DROPEFFECT_NONE },
        }
        if let Some(h) = &inner.helper {
            unsafe {
                let _ = h.DragOver(&POINT { x: pt.x, y: pt.y }, if inner.current.is_some() { *effect } else { DROPEFFECT_NONE });
            }
        }
        let _ = offered;
        Ok(())
    }

    fn DragLeave(&self) -> WinResult<()> {
        let mut inner = self.state.borrow_mut();
        if let Some((_, t)) = inner.current.take() {
            unsafe {
                let _ = t.DragLeave();
            }
        }
        if let Some(h) = &inner.helper {
            unsafe {
                let _ = h.DragLeave();
            }
        }
        inner.data = None;
        Ok(())
    }

    fn Drop(&self, data: Ref<'_, IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> WinResult<()> {
        let mut inner = self.state.borrow_mut();
        if let Some(d) = data.cloned() {
            inner.data = Some(d);
        }
        self.retarget(&mut inner, keys, pt, effect)?;
        if let Some(h) = &inner.helper {
            if let Some(d) = &inner.data {
                unsafe {
                    let _ = h.Drop(d, &POINT { x: pt.x, y: pt.y }, *effect);
                }
            }
        }
        let result = match (inner.current.take(), inner.data.take()) {
            (Some((_, t)), Some(d)) => unsafe { t.Drop(&d, keys, *pt, effect) },
            _ => {
                unsafe { *effect = DROPEFFECT_NONE };
                Ok(())
            }
        };
        DROPPED.store(true, Ordering::Relaxed);
        result
    }
}

/// Make Delfin's main window a drop target (call on the UI thread, once the
/// window exists). Returns false if it isn't there yet.
pub fn register() -> bool {
    let h = main_window();
    if h == 0 {
        return false;
    }
    let hwnd = HWND(h as _);
    unsafe {
        let _ = OleInitialize(None);
        let _ = RevokeDragDrop(hwnd);
        let target: IDropTarget = Target { hwnd, state: RefCell::new(Inner::default()) }.into();
        RegisterDragDrop(hwnd, &target).is_ok()
    }
}

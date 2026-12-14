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
//! The UI tells this module, every frame, where items are on screen (`Zones`).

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
    /// Screen pixels: left, top, right, bottom.
    rect: [i32; 4],
    path: PathBuf,
    item: bool,
}

struct Zones {
    /// Client area origin on screen and pixels per egui point, for this frame.
    origin: (i32, i32),
    ppp: f32,
    list: Vec<Zone>,
}

static ZONES: Mutex<Zones> = Mutex::new(Zones { origin: (0, 0), ppp: 1.0, list: Vec::new() });

/// Set when something was dropped on us: the panes reload.
static DROPPED: AtomicBool = AtomicBool::new(false);

/// Start a frame's zones: where the window's client area is, and its scale.
pub fn begin_frame(hwnd: isize, pixels_per_point: f32) {
    let mut pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    unsafe {
        windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd as _, &mut pt);
    }
    let mut z = ZONES.lock().unwrap_or_else(|p| p.into_inner());
    z.origin = (pt.x, pt.y);
    z.ppp = pixels_per_point;
    z.list.clear();
}

/// Remember that `rect` (egui points) shows `path`. Panes first, then their items.
pub fn add_zone(rect: eframe::egui::Rect, path: PathBuf, item: bool) {
    let mut z = ZONES.lock().unwrap_or_else(|p| p.into_inner());
    let (ox, oy, s) = (z.origin.0 as f32, z.origin.1 as f32, z.ppp);
    let r = [
        (ox + rect.left() * s) as i32,
        (oy + rect.top() * s) as i32,
        (ox + rect.right() * s) as i32,
        (oy + rect.bottom() * s) as i32,
    ];
    z.list.push(Zone { rect: r, path, item });
}

/// What is under this screen point: (path, is an item).
fn zone_at(x: i32, y: i32) -> Option<(PathBuf, bool)> {
    let z = ZONES.lock().unwrap_or_else(|p| p.into_inner());
    let inside = |r: &[i32; 4]| x >= r[0] && x < r[2] && y >= r[1] && y < r[3];
    // Items were added after their pane, so look from the end.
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
                path.parent().and_then(|d| crate::shellobj::folder_view_object(self.hwnd, d)).map(|t| t)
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

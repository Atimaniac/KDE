//! The desktop: the wallpaper and the icons of the Desktop folders.
//!
//! A plain Win32 window drawn with GDI on its own thread, not a Slint one:
//! it must lie at the very bottom, behind every window, and keeps no picture of
//! the whole screen besides the one it shows. The wallpaper is decoded once (on another
//! thread) into a screen-sized GDI bitmap, fitted like Windows does it (fill,
//! fit, stretch, tile, centre, span), the icons come from the system image
//! list, and the window is only drawn when something changed. (Windows' own
//! PaintDesktop draws nothing without Explorer.) What the user picks goes
//! to the shell as a [`DeskAction`].

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::mpsc::Sender;
use std::time::SystemTime;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const TITLE: &str = "Delfin Desktop";

/// What the user asked for on the desktop; carried out by the shell.
pub enum DeskAction {
    Open(PathBuf, bool),
    ShowInDelfin(PathBuf),
    Terminal(PathBuf),
    Trash(PathBuf),
    Pin(String, PathBuf),
    Unpin(PathBuf),
    Props(PathBuf),
    Uri(&'static str),
}

/// The two icons that aren't files of the Desktop folders.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sys {
    ThisPc,
    Bin,
}

impl Sys {
    /// The shell's name of the object (also its key in the positions file).
    fn shell_name(self) -> &'static str {
        match self {
            Sys::ThisPc => "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
            Sys::Bin => "::{645FF040-5081-101B-9F08-00AA002F954E}",
        }
    }
}

struct Item {
    name: String,
    path: PathBuf,
    is_dir: bool,
    icon: isize,
    system: Option<Sys>,
}

/// A selection rectangle: from where the button went down to the pointer.
struct Band {
    from: (i32, i32),
    to: (i32, i32),
    /// What was selected before (kept with Ctrl or Shift held).
    base: BTreeSet<usize>,
}

/// An icon being dragged to another place.
struct Drag {
    index: usize,
    /// The pointer inside the icon's cell when the drag began.
    off: (i32, i32),
    /// The pointer now.
    at: (i32, i32),
}

struct State {
    tx: Sender<DeskAction>,
    items: Vec<Item>,
    /// The grid cell (column, row) of each item.
    cells: Vec<(i32, i32)>,
    /// Where the user put the icons, by path (lower case): kept in a file.
    saved: std::collections::HashMap<String, (i32, i32)>,
    /// The left button went down on this item, here.
    press: Option<(usize, i32, i32)>,
    drag: Option<Drag>,
    /// A rectangle being drawn with the mouse: what it touches is selected.
    band: Option<Band>,
    /// The button went down on one of several selected icons: if it comes up
    /// without a drag, only that one stays selected (as in Windows).
    collapse: Option<usize>,
    /// Columns and rows the cells were given for.
    grid: (usize, usize),
    mtimes: Vec<Option<SystemTime>>,
    /// The selected items.
    sel: BTreeSet<usize>,
    /// Where Shift+click and the arrow keys start from.
    anchor: Option<usize>,
    hover: Option<usize>,
    tracking: bool,
    font: HFONT,
    /// Pixels per point (the screen's scale).
    scale: f32,
    accent: u32,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Start the desktop window on its own thread.
pub fn start(tx: Sender<DeskAction>, dark: bool) {
    std::thread::Builder::new()
        .name("delfin-desktop".into())
        .spawn(move || unsafe { run(tx, dark) })
        .ok();
}

unsafe fn run(tx: Sender<DeskAction>, dark: bool) {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    windows_sys::Win32::System::Com::CoInitializeEx(null(), 0x2);
    dark_menus(dark);
    let inst = GetModuleHandleW(null());
    let class = wide("DelfinDesktop");
    let wc = WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(wndproc),
        hInstance: inst,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        lpszClassName: class.as_ptr(),
        ..std::mem::zeroed()
    };
    RegisterClassW(&wc);
    let dc = GetDC(null_mut());
    let scale = GetDeviceCaps(dc, 90 /* LOGPIXELSY */) as f32 / 96.0;
    ReleaseDC(null_mut(), dc);
    let cfg = crate::config::Config::load();
    let font_name = wide(if cfg.font.is_empty() { "Segoe UI" } else { &cfg.font });
    let font = CreateFontW(
        -(12.0 * scale).round() as i32,
        0, 0, 0, 400, 0, 0, 0, 1 /* DEFAULT_CHARSET */, 0, 0, 5 /* CLEARTYPE_QUALITY */, 0,
        font_name.as_ptr(),
    );
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            tx,
            items: Vec::new(),
            cells: Vec::new(),
            saved: load_positions(),
            press: None,
            drag: None,
            band: None,
            collapse: None,
            grid: (0, 0),
            mtimes: Vec::new(),
            sel: BTreeSet::new(),
            anchor: None,
            hover: None,
            tracking: false,
            font,
            scale,
            accent: accent(),
        })
    });
    reload(true);
    let title = wide(TITLE);
    let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        class.as_ptr(),
        title.as_ptr(),
        WS_POPUP | WS_VISIBLE,
        0,
        0,
        w,
        h,
        null_mut(),
        null_mut(),
        inst,
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    SetWindowPos(hwnd, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    super::win::set_shell_window(hwnd as isize);
    cover_monitors(hwnd);
    load_wallpapers(hwnd);
    // New, renamed or deleted files on the desktop (checked cheaply).
    SetTimer(hwnd, 1, 3000, None);
    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

/// Where the desktop belongs: under everything, but above the empty desktop
/// window of the program that runs the Store apps (see `takeover`).
/// None: it is there.
unsafe fn lowest(hwnd: HWND) -> Option<HWND> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindow, GW_HWNDPREV};
    let theirs = GetShellWindow();
    if theirs.is_null() || theirs == hwnd {
        return Some(HWND_BOTTOM);
    }
    let above = GetWindow(theirs, GW_HWNDPREV);
    (above != hwnd).then_some(if above.is_null() { null_mut() /* HWND_TOP */ } else { above })
}

/// Dark context menus to match the dark theme (uxtheme's unnamed exports).
pub(crate) unsafe fn dark_menus(dark: bool) {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let lib = LoadLibraryW(wide("uxtheme.dll").as_ptr());
    if lib.is_null() {
        return;
    }
    if let Some(f) = GetProcAddress(lib, 135 as *const u8) {
        let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
        set_mode(if dark { 2 } else { 3 }); // ForceDark / ForceLight
    }
    if let Some(f) = GetProcAddress(lib, 136 as *const u8) {
        let flush: unsafe extern "system" fn() = std::mem::transmute(f);
        flush();
    }
}

fn desktop_dirs() -> Vec<PathBuf> {
    let mut d = Vec::new();
    if let Some(p) = dirs::desktop_dir() {
        d.push(p);
    }
    if let Ok(p) = std::env::var("PUBLIC") {
        // "Desktop" on disk in every language.
        d.push(PathBuf::from(p).join("Desktop"));
    }
    d
}

/// Read the Desktop folders again if they changed. True when they did.
fn reload(force: bool) -> bool {
    let dirs = desktop_dirs();
    let mtimes: Vec<Option<SystemTime>> = dirs.iter().map(|d| std::fs::metadata(d).and_then(|m| m.modified()).ok()).collect();
    let same = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.mtimes == mtimes));
    if same && !force {
        return false;
    }
    let mut found: Vec<(String, PathBuf, bool)> = Vec::new();
    for d in &dirs {
        let Ok(list) = crate::fsops::list_dir(d) else { continue };
        for e in list {
            if e.hidden {
                continue;
            }
            let name = if matches!(e.ext.as_str(), "lnk" | "url") {
                e.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(e.name)
            } else {
                e.name
            };
            found.push((name, e.path, e.is_dir));
        }
    }
    found.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| crate::fsops::natural_cmp(&a.0, &b.0)));
    let size = STATE.with(|s| s.borrow().as_ref().map(|st| (48.0 * st.scale).round() as i32).unwrap_or(48));
    // This PC and the Recycle Bin first, as on a new Windows desktop.
    let mut items: Vec<Item> = [(Sys::ThisPc, "This PC"), (Sys::Bin, "Recycle Bin")]
        .into_iter()
        .map(|(sys, name)| Item {
            name: crate::i18n::tr(name).to_string(),
            path: PathBuf::from(sys.shell_name()),
            is_dir: true,
            icon: unsafe { load_shell_icon(sys.shell_name(), size) },
            system: Some(sys),
        })
        .collect();
    items.extend(found.into_iter().map(|(name, path, is_dir)| {
        let icon = unsafe { load_icon(&path, size) };
        Item { name, path, is_dir, icon, system: None }
    }));
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            let sel_paths: Vec<PathBuf> = st.sel.iter().filter_map(|&i| st.items.get(i)).map(|i| i.path.clone()).collect();
            for it in st.items.drain(..) {
                if it.icon != 0 {
                    unsafe { DestroyIcon(it.icon as HICON) };
                }
            }
            st.sel = items.iter().enumerate().filter(|(_, i)| sel_paths.contains(&i.path)).map(|(n, _)| n).collect();
            st.anchor = None;
            st.band = None;
            st.collapse = None;
            st.hover = None;
            st.press = None;
            st.drag = None;
            st.items = items;
            st.mtimes = mtimes;
            arrange(st);
        }
    });
    true
}

// ------------------------------------------------------------------ positions

fn key_of(it: &Item) -> String {
    it.path.to_string_lossy().to_lowercase()
}

fn positions_file() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join("delfin").join("desktop-icons.txt"))
}

/// One line per icon the user placed: column, row, path (tab-separated).
fn load_positions() -> std::collections::HashMap<String, (i32, i32)> {
    let text = positions_file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, '\t');
            let (c, r, key) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?);
            Some((key.to_string(), (c, r)))
        })
        .collect()
}

/// Remember where every icon is now (after one was moved, none moves by
/// itself any more, as in Windows without auto arrange).
fn save_positions(st: &mut State) {
    st.saved = st.items.iter().zip(&st.cells).map(|(it, &cell)| (key_of(it), cell)).collect();
    let Some(f) = positions_file() else { return };
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let text: String = st.items.iter().zip(&st.cells).map(|(it, (c, r))| format!("{c}\t{r}\t{}\n", key_of(it))).collect();
    let _ = crate::config::write_whole(&f, text.as_bytes());
}

/// Give every item a cell: its remembered one when that is on the screen and
/// free, else the first free one going down the columns from the left.
fn arrange(st: &mut State) {
    let l = layout(st);
    let (cols, rows) = (l.cols as i32, l.rows as i32);
    let mut used: std::collections::HashSet<(i32, i32)> = std::collections::HashSet::new();
    let mut cells: Vec<Option<(i32, i32)>> = st
        .items
        .iter()
        .map(|it| {
            let &(c, r) = st.saved.get(&key_of(it))?;
            (c >= 0 && r >= 0 && c < cols && r < rows && used.insert((c, r))).then_some((c, r))
        })
        .collect();
    // (Past the last column when the screen is full: off screen, but still listed.)
    let mut free = (0..).flat_map(|c| (0..rows).map(move |r| (c, r)));
    for cell in cells.iter_mut().filter(|c| c.is_none()) {
        *cell = free.by_ref().find(|c| !used.contains(c));
        if let Some(c) = cell {
            used.insert(*c);
        }
    }
    st.cells = cells.into_iter().map(|c| c.unwrap_or((0, 0))).collect();
    st.grid = (l.cols, l.rows);
}

/// The file's icon from the system image list (48 px, or 256 px for big screens).
unsafe fn load_icon(path: &std::path::Path, size: i32) -> isize {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW};
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut info: SHFILEINFOW = std::mem::zeroed();
    if SHGetFileInfoW(w.as_ptr(), 0, &mut info, std::mem::size_of::<SHFILEINFOW>() as u32, 0x4000) == 0 {
        return 0;
    }
    icon_at(info.iIcon, size)
}

/// The icon of a shell object that isn't a file ("::{CLSID}": This PC, the Recycle Bin).
unsafe fn load_shell_icon(name: &str, size: i32) -> isize {
    use windows_sys::Win32::UI::Shell::{ILFree, SHGetFileInfoW, SHParseDisplayName, SHFILEINFOW};
    let w = wide(name);
    let mut pidl = null_mut();
    if SHParseDisplayName(w.as_ptr(), null_mut(), &mut pidl, 0, null_mut()) < 0 || pidl.is_null() {
        return 0;
    }
    let mut info: SHFILEINFOW = std::mem::zeroed();
    // SHGFI_SYSICONINDEX | SHGFI_PIDL
    let ok = SHGetFileInfoW(pidl as *const u16, 0, &mut info, std::mem::size_of::<SHFILEINFOW>() as u32, 0x4000 | 0x8);
    ILFree(pidl);
    if ok == 0 {
        return 0;
    }
    icon_at(info.iIcon, size)
}

/// Icon number `index` of the system image list, as an icon of our own.
unsafe fn icon_at(index: i32, size: i32) -> isize {
    use windows_sys::Win32::UI::Controls::ImageList_GetIcon;
    use windows_sys::Win32::UI::Shell::SHGetImageList;
    const IID_IIMAGELIST: windows_sys::core::GUID = windows_sys::core::GUID::from_u128(0x46eb5926_582e_4017_9fdf_e8998daa0950);
    let which = if size > 48 { 4 /* SHIL_JUMBO */ } else { 2 /* SHIL_EXTRALARGE */ };
    let mut list: *mut c_void = null_mut();
    if SHGetImageList(which, &IID_IIMAGELIST, &mut list) < 0 || list.is_null() {
        return 0;
    }
    ImageList_GetIcon(list as isize, index, 0x1) as isize
}

// ------------------------------------------------------------------ layout

struct Layout {
    cell_w: i32,
    cell_h: i32,
    left: i32,
    top: i32,
    rows: usize,
    cols: usize,
    icon: i32,
}

fn layout(st: &State) -> Layout {
    let s = st.scale;
    let cell_w = (96.0 * s).round() as i32;
    let cell_h = (100.0 * s).round() as i32;
    // The work area: icons never go under the panel.
    let mut wa: RECT = unsafe { std::mem::zeroed() };
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut c_void, 0) };
    let margin = (10.0 * s) as i32;
    let rows = (((wa.bottom - wa.top - 2 * margin) / cell_h).max(1)) as usize;
    let cols = (((wa.right - wa.left - 2 * margin) / cell_w).max(1)) as usize;
    Layout { cell_w, cell_h, left: wa.left + margin, top: wa.top + margin, rows, cols, icon: (48.0 * s).round() as i32 }
}

/// The screen rectangle of a grid cell (column, row).
fn rect_of(l: &Layout, (col, row): (i32, i32)) -> RECT {
    let x = l.left + col * l.cell_w;
    let y = l.top + row * l.cell_h;
    RECT { left: x, top: y, right: x + l.cell_w, bottom: y + l.cell_h }
}

/// Where item `i` is.
fn cell_rect(st: &State, l: &Layout, i: usize) -> RECT {
    rect_of(l, st.cells.get(i).copied().unwrap_or((0, 0)))
}

/// The cell under a point (the nearest one on the screen).
fn cell_at(l: &Layout, x: i32, y: i32) -> (i32, i32) {
    (((x - l.left) / l.cell_w).clamp(0, l.cols as i32 - 1), ((y - l.top) / l.cell_h).clamp(0, l.rows as i32 - 1))
}

/// The dragged icon's rectangle, where the pointer holds it.
fn drag_rect(l: &Layout, d: &Drag) -> RECT {
    let (x, y) = (d.at.0 - d.off.0, d.at.1 - d.off.1);
    RECT { left: x, top: y, right: x + l.cell_w, bottom: y + l.cell_h }
}

fn hit(st: &State, x: i32, y: i32) -> Option<usize> {
    let l = layout(st);
    (0..st.items.len()).find(|&i| {
        let r = cell_rect(st, &l, i);
        x >= r.left && x < r.right && y >= r.top && y < r.bottom
    })
}

// ------------------------------------------------------------------ drawing

/// A translucent rectangle (selection, hover).
unsafe fn fill_alpha(dc: HDC, r: &RECT, color: u32, alpha: u8) {
    let mut bits: *mut c_void = null_mut();
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = 1;
    bi.bmiHeader.biHeight = 1;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        return;
    }
    // BGRA, not premultiplied (SourceConstantAlpha does the blending).
    let (r_, g, b) = (color & 0xff, (color >> 8) & 0xff, (color >> 16) & 0xff);
    *(bits as *mut u32) = b | (g << 8) | (r_ << 16) | 0xff00_0000;
    let src = CreateCompatibleDC(dc);
    let old = SelectObject(src, bmp);
    let bf = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: 0 };
    AlphaBlend(dc, r.left, r.top, r.right - r.left, r.bottom - r.top, src, 0, 0, 1, 1, bf);
    SelectObject(src, old);
    DeleteDC(src);
    DeleteObject(bmp);
}

/// One icon with its label in the cell `r`.
unsafe fn draw_item(mem: HDC, st: &State, l: &Layout, it: &Item, r: &RECT, selected: bool, hovered: bool) {
    // The whole name shows only for a single selected icon: with several,
    // the long names would run over each other.
    let whole = selected && st.sel.len() == 1;
    if selected {
        fill_alpha(mem, r, st.accent, 90);
        let pen = CreatePen(PS_SOLID, 1, st.accent);
        let old_pen = SelectObject(mem, pen);
        let old_brush = SelectObject(mem, GetStockObject(NULL_BRUSH));
        Rectangle(mem, r.left, r.top, r.right, r.bottom);
        SelectObject(mem, old_brush);
        SelectObject(mem, old_pen);
        DeleteObject(pen);
    } else if hovered {
        fill_alpha(mem, r, 0xffffff, 30);
    }
    let ix = r.left + (l.cell_w - l.icon) / 2;
    let iy = r.top + (6.0 * st.scale) as i32;
    if it.icon != 0 {
        DrawIconEx(mem, ix, iy, it.icon as HICON, l.icon, l.icon, 0, null_mut(), DI_NORMAL);
    }
    // Label: two lines (all of it when selected), with a shadow.
    let mut text: Vec<u16> = it.name.encode_utf16().collect();
    let pad = (4.0 * st.scale) as i32;
    let ty = iy + l.icon + (4.0 * st.scale) as i32;
    let bottom = if whole { r.bottom + l.cell_h } else { r.bottom - pad };
    let flags = DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX | if whole { 0 } else { DT_END_ELLIPSIS };
    for (dx, color) in [(1, 0x000000u32), (0, 0xffffff)] {
        let mut tr = RECT { left: r.left + pad + dx, top: ty + dx, right: r.right - pad + dx, bottom: bottom + dx };
        SetTextColor(mem, color);
        DrawTextW(mem, text.as_mut_ptr(), text.len() as i32, &mut tr, flags);
    }
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    // Only the part that changed (an icon under the pointer, not the whole
    // screen), drawn off screen first: no flicker.
    let pr = ps.rcPaint;
    let (pw, ph) = (pr.right - pr.left, pr.bottom - pr.top);
    if pw <= 0 || ph <= 0 {
        EndPaint(hwnd, &ps);
        return;
    }
    let mem = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, pw, ph);
    let old_bmp = SelectObject(mem, bmp);
    SetViewportOrgEx(mem, -pr.left, -pr.top, null_mut());
    draw_wallpaper(hwnd, mem, &rc);
    STATE.with(|s| {
        let s = s.borrow();
        let Some(st) = s.as_ref() else { return };
        let l = layout(st);
        let old_font = SelectObject(mem, st.font);
        SetBkMode(mem, TRANSPARENT as i32);
        let dragged = dragged_items(st);
        for (i, it) in st.items.iter().enumerate() {
            let r = cell_rect(st, &l, i);
            if dragged.contains(&i) || r.bottom < ps.rcPaint.top || r.top > ps.rcPaint.bottom || r.right < ps.rcPaint.left || r.left > ps.rcPaint.right {
                continue;
            }
            draw_item(mem, st, &l, it, &r, st.sel.contains(&i), st.hover == Some(i));
        }
        // On top of the others, where the pointer holds them: the grabbed
        // icon under the pointer, the rest of the selection in step with it.
        if let Some(d) = &st.drag {
            let grabbed = cell_rect(st, &l, d.index);
            let held = drag_rect(&l, d);
            let (dx, dy) = (held.left - grabbed.left, held.top - grabbed.top);
            for &i in &dragged {
                if let Some(it) = st.items.get(i) {
                    let c = cell_rect(st, &l, i);
                    let r = RECT { left: c.left + dx, top: c.top + dy, right: c.right + dx, bottom: c.bottom + dy };
                    draw_item(mem, st, &l, it, &r, false, true);
                }
            }
        }
        // The selection rectangle.
        if let Some(b) = &st.band {
            let r = band_rect(b);
            if r.right > r.left && r.bottom > r.top {
                fill_alpha(mem, &r, st.accent, 60);
                let pen = CreatePen(PS_SOLID, 1, st.accent);
                let old_pen = SelectObject(mem, pen);
                let old_brush = SelectObject(mem, GetStockObject(NULL_BRUSH));
                Rectangle(mem, r.left, r.top, r.right, r.bottom);
                SelectObject(mem, old_brush);
                SelectObject(mem, old_pen);
                DeleteObject(pen);
            }
        }
        SelectObject(mem, old_font);
    });
    BitBlt(hdc, pr.left, pr.top, pw, ph, mem, pr.left, pr.top, SRCCOPY);
    SelectObject(mem, old_bmp);
    DeleteObject(bmp);
    DeleteDC(mem);
    EndPaint(hwnd, &ps);
}

// ------------------------------------------------------------------ input

fn send(a: DeskAction) {
    STATE.with(|s| {
        if let Some(st) = s.borrow().as_ref() {
            let _ = st.tx.send(a);
        }
    });
}

fn item(i: usize) -> Option<(PathBuf, bool, String)> {
    STATE.with(|s| s.borrow().as_ref().and_then(|st| st.items.get(i).map(|it| (it.path.clone(), it.is_dir, it.name.clone()))))
}

fn system_of(i: usize) -> Option<Sys> {
    STATE.with(|s| s.borrow().as_ref().and_then(|st| st.items.get(i).and_then(|it| it.system)))
}

/// The selected files and folders (not This PC or the Recycle Bin): path, is a folder, name.
fn selected_files() -> Vec<(PathBuf, bool, String)> {
    STATE.with(|s| {
        s.borrow()
            .as_ref()
            .map(|st| st.sel.iter().filter_map(|&i| st.items.get(i)).filter(|it| it.system.is_none()).map(|it| (it.path.clone(), it.is_dir, it.name.clone())).collect())
            .unwrap_or_default()
    })
}

fn selected() -> Vec<usize> {
    STATE.with(|s| s.borrow().as_ref().map(|st| st.sel.iter().copied().collect()).unwrap_or_default())
}

/// What a drag moves: the whole selection when the grabbed icon is part of it.
fn dragged_items(st: &State) -> Vec<usize> {
    match &st.drag {
        Some(d) if st.sel.contains(&d.index) => st.sel.iter().copied().collect(),
        Some(d) => vec![d.index],
        None => Vec::new(),
    }
}

fn band_rect(b: &Band) -> RECT {
    RECT { left: b.from.0.min(b.to.0), top: b.from.1.min(b.to.1), right: b.from.0.max(b.to.0), bottom: b.from.1.max(b.to.1) }
}

/// Select what the rectangle touches (the icon and its name, not the empty
/// edge of a cell), on top of what was selected before it began.
fn apply_band(st: &mut State) {
    let Some(b) = &st.band else { return };
    let r = band_rect(b);
    let l = layout(st);
    let inset = (10.0 * st.scale) as i32;
    let mut sel = b.base.clone();
    for i in 0..st.items.len() {
        let c = cell_rect(st, &l, i);
        if c.left + inset < r.right && c.right - inset > r.left && c.top + inset < r.bottom && c.bottom - inset > r.top {
            sel.insert(i);
        }
    }
    st.sel = sel;
}

/// The items from `a` to `b` in the order the desktop is read: down each
/// column, column after column (what Shift+click selects).
fn range(st: &State, a: usize, b: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..st.items.len()).collect();
    order.sort_by_key(|&i| st.cells.get(i).copied().unwrap_or((0, 0)));
    let (Some(pa), Some(pb)) = (order.iter().position(|&i| i == a), order.iter().position(|&i| i == b)) else { return vec![b] };
    order[pa.min(pb)..=pa.max(pb)].to_vec()
}

/// The icon next to `from` in a direction (for the arrow keys): in the same
/// column for up and down; for left and right the nearest column that has
/// one, and in it the icon nearest to the same row.
fn neighbour(st: &State, from: usize, dx: i32, dy: i32) -> Option<usize> {
    let &(col, row) = st.cells.get(from)?;
    let others = st.cells.iter().enumerate().filter(|&(i, _)| i != from);
    if dy != 0 {
        others.filter(|(_, c)| c.0 == col && (c.1 - row) * dy > 0).min_by_key(|(_, c)| (c.1 - row).abs()).map(|(i, _)| i)
    } else {
        others.filter(|(_, c)| (c.0 - col) * dx > 0).min_by_key(|(_, c)| ((c.0 - col).abs(), (c.1 - row).abs())).map(|(i, _)| i)
    }
}

/// Put the dragged icons where they were dropped: each moves by as many
/// cells as the grabbed one did; one whose cell is taken (or off the screen)
/// lands on the nearest free cell.
fn drop_dragged(st: &mut State, d: &Drag) {
    let l = layout(st);
    let r = drag_rect(&l, d);
    // The cell under the middle of the grabbed icon, not under the pointer's tip.
    let target = cell_at(&l, (r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let Some(&from) = st.cells.get(d.index) else { return };
    let delta = (target.0 - from.0, target.1 - from.1);
    if delta == (0, 0) {
        return;
    }
    let mut moving = dragged_items(st);
    // (`st.drag` was taken by the caller: the grabbed icon moves in any case.)
    if !moving.contains(&d.index) {
        moving = if st.sel.contains(&d.index) { st.sel.iter().copied().collect() } else { vec![d.index] };
    }
    let (cols, rows) = (l.cols as i32, l.rows as i32);
    let mut taken: std::collections::HashSet<(i32, i32)> = st.cells.iter().enumerate().filter(|(i, _)| !moving.contains(i)).map(|(_, c)| *c).collect();
    // The grabbed one first: it gets the cell it was dropped on.
    moving.sort_by_key(|&i| i != d.index);
    for i in moving {
        let c = st.cells[i];
        let want = ((c.0 + delta.0).clamp(0, cols - 1), (c.1 + delta.1).clamp(0, rows - 1));
        let place = if taken.contains(&want) {
            (0..cols)
                .flat_map(|c| (0..rows).map(move |r| (c, r)))
                .filter(|c| !taken.contains(c))
                .min_by_key(|c| (c.0 - want.0).pow(2) + (c.1 - want.1).pow(2))
                .unwrap_or(want)
        } else {
            want
        };
        taken.insert(place);
        st.cells[i] = place;
    }
    save_positions(st);
}

fn open(i: usize) {
    match system_of(i) {
        // The file manager: the drives are in its side bar.
        Some(Sys::ThisPc) => send(DeskAction::Uri("delfin")),
        Some(Sys::Bin) => send(DeskAction::Uri("shell:RecycleBinFolder")),
        None => {
            if let Some((p, dir, _)) = item(i) {
                send(DeskAction::Open(p, dir));
            }
        }
    }
}

/// The short menu of This PC and of the Recycle Bin.
unsafe fn system_menu(hwnd: HWND, i: usize, sys: Sys) {
    use crate::i18n::tr;
    let m = CreatePopupMenu();
    let add = |id: usize, text: &str| {
        let w = wide(text);
        AppendMenuW(m, MF_STRING, id, w.as_ptr());
    };
    add(1, tr("Open"));
    AppendMenuW(m, MF_SEPARATOR, 0, null());
    match sys {
        Sys::ThisPc => add(2, tr("Properties")),
        Sys::Bin => add(3, tr("Empty Recycle Bin")),
    }
    let mut pt: POINT = std::mem::zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
    DestroyMenu(m);
    match cmd {
        1 => open(i),
        2 => send(DeskAction::Uri("ms-settings:about")),
        3 => {
            // Windows asks before it empties the bin.
            windows_sys::Win32::UI::Shell::SHEmptyRecycleBinW(hwnd, null(), 0);
            reload(true);
            InvalidateRect(hwnd, null(), 0);
        }
        _ => {}
    }
}

/// The menu of several selected items: what can be done to all of them.
unsafe fn group_menu(hwnd: HWND) {
    use crate::i18n::tr;
    let files = selected_files();
    let paths: Vec<PathBuf> = files.iter().map(|f| f.0.clone()).collect();
    let m = CreatePopupMenu();
    let add = |id: usize, text: &str| {
        let w = wide(text);
        AppendMenuW(m, MF_STRING, id, w.as_ptr());
    };
    add(1, tr("Open"));
    if !paths.is_empty() {
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        add(22, tr("Cut"));
        add(23, tr("Copy"));
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        let pack = crate::archive::pack_name(&paths);
        add(9, &crate::i18n::trf("Add to \"{}\"", &[&format!("{pack}.zip")]));
        if crate::archive::seven_zip().is_some() {
            add(15, &crate::i18n::trf("Add to \"{}\"", &[&format!("{pack}.7z")]));
        }
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        add(5, tr("Move to Trash"));
    }
    let mut pt: POINT = std::mem::zeroed();
    GetCursorPos(&mut pt);
    // Needed so the menu closes when you click elsewhere.
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null()) as usize;
    DestroyMenu(m);
    match cmd {
        1 => {
            for i in selected() {
                open(i);
            }
        }
        5 => {
            for p in paths {
                send(DeskAction::Trash(p));
            }
        }
        9 | 15 => pack_job(paths, cmd == 15),
        22 | 23 => {
            crate::shellops::set_files(&paths, cmd == 22);
        }
        _ => {}
    }
}

/// Pack several desktop items into one archive next to them, in the background.
fn pack_job(paths: Vec<PathBuf>, seven_zip: bool) {
    use crate::archive;
    std::thread::spawn(move || {
        let Some(dir) = paths.first().and_then(|p| p.parent()).map(Path::to_path_buf) else { return };
        let target = archive::unique(&dir, &archive::pack_name(&paths), if seven_zip { "7z" } else { "zip" });
        match archive::compress(&paths, &target) {
            Err(e) if e != crate::i18n::tr("Cancelled") => {
                let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                crate::platform::message("Delfin", &crate::i18n::trf("Cannot process {}: {}", &[&name, &e]))
            }
            _ => {}
        }
        refresh();
    });
}

unsafe fn menu(hwnd: HWND, i: Option<usize>) {
    use crate::i18n::tr;
    if let Some((i, sys)) = i.and_then(|i| system_of(i).map(|s| (i, s))) {
        return system_menu(hwnd, i, sys);
    }
    let m = CreatePopupMenu();
    let add = |id: usize, text: &str| {
        let w = wide(text);
        AppendMenuW(m, MF_STRING, id, w.as_ptr());
    };
    let sep = || {
        AppendMenuW(m, MF_SEPARATOR, 0, null());
    };
    let target = i.and_then(item);
    let mut pinned = false;
    match &target {
        Some((p, dir, _)) => {
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            add(1, tr("Open"));
            if *dir {
                add(3, tr("Open Terminal Here"));
            } else {
                add(20, tr("Open With…"));
                if crate::shellops::can_run_as_admin(&ext) {
                    add(21, tr("Run as administrator"));
                }
                add(2, tr("Show in Delfin"));
            }
            if !*dir && ["exe", "lnk", "url", "appref-ms"].contains(&ext.as_str()) {
                pinned = super::pins::is_pinned(p);
                add(4, if pinned { tr("Remove from the dock") } else { tr("Add to the dock") });
            }
            sep();
            add(22, tr("Cut"));
            add(23, tr("Copy"));
            if *dir && crate::shellops::has_files() {
                add(24, tr("Paste Into Folder"));
            }
            add(25, tr("Copy Location"));
            sep();
            if crate::archive::is_archive(p) {
                add(7, tr("Extract Here"));
                add(8, &crate::i18n::trf("Extract to \"{}\\\"", &[&crate::archive::base_name(p)]));
            }
            let pack = crate::archive::pack_name(std::slice::from_ref(p));
            add(9, &crate::i18n::trf("Add to \"{}\"", &[&format!("{pack}.zip")]));
            if crate::archive::seven_zip().is_some() {
                add(15, &crate::i18n::trf("Add to \"{}\"", &[&format!("{pack}.7z")]));
            }
            sep();
            add(26, tr("Create Shortcut"));
            add(27, tr("Rename…"));
            add(5, tr("Move to Trash"));
            sep();
            add(6, tr("Properties"));
        }
        None => {
            add(30, tr("Create New Folder"));
            add(31, tr("New Text Document"));
            let w = wide(tr("Paste"));
            let grey = if crate::shellops::has_files() { 0 } else { MF_GRAYED };
            AppendMenuW(m, MF_STRING | grey, 32, w.as_ptr());
            sep();
            add(10, tr("Open Desktop Folder"));
            add(11, tr("Open Terminal Here"));
            add(12, tr("Refresh"));
            sep();
            add(13, tr("Change Wallpaper…"));
            add(14, tr("Display Settings…"));
        }
    }
    let mut pt: POINT = std::mem::zeroed();
    GetCursorPos(&mut pt);
    // Needed so the menu closes when you click elsewhere.
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null()) as usize;
    DestroyMenu(m);
    let desktop = dirs::desktop_dir();
    match (cmd, target) {
        (1, Some((p, dir, _))) => send(DeskAction::Open(p, dir)),
        (2, Some((p, _, _))) => send(DeskAction::ShowInDelfin(p)),
        (3, Some((p, _, _))) => send(DeskAction::Terminal(p)),
        (4, Some((p, _, name))) => send(if pinned { DeskAction::Unpin(p) } else { DeskAction::Pin(name, p) }),
        (5, Some((p, _, _))) => send(DeskAction::Trash(p)),
        (6, Some((p, _, _))) => send(DeskAction::Props(p)),
        (7 | 8 | 9 | 15, Some((p, _, _))) => archive_job(cmd, p),
        (20, Some((p, _, _))) => crate::shellops::open_with(&p),
        (21, Some((p, _, _))) => crate::shellops::run_as_admin(&p),
        (22 | 23, Some((p, _, _))) => {
            crate::shellops::set_files(&[p], cmd == 22);
        }
        (24, Some((p, _, _))) => paste_job(p),
        (25, Some((p, _, _))) => {
            crate::shellops::set_text(&p.display().to_string());
        }
        (26, Some((p, _, _))) => shortcut_job(p),
        (27, Some((p, _, _))) => crate::shellops::rename_window(&p),
        (30 | 31, _) => {
            if let Some(d) = desktop {
                let made = if cmd == 30 { crate::shellops::new_folder(&d) } else { crate::shellops::new_text_file(&d) };
                match made {
                    Ok(p) => {
                        reload(true);
                        InvalidateRect(hwnd, null(), 0);
                        // Straight to its name, like in Windows.
                        crate::shellops::rename_window(&p);
                    }
                    Err(e) => crate::platform::message("Delfin", &e.to_string()),
                }
            }
        }
        (32, _) => {
            if let Some(d) = desktop {
                paste_job(d);
            }
        }
        (10, _) => {
            if let Some(d) = desktop {
                send(DeskAction::Open(d, true));
            }
        }
        (11, _) => {
            if let Some(d) = desktop {
                send(DeskAction::Terminal(d));
            }
        }
        (12, _) => {
            reload(true);
            InvalidateRect(hwnd, null(), 0);
        }
        (13, _) => send(DeskAction::Uri("ms-settings:personalization-background")),
        (14, _) => send(DeskAction::Uri("ms-settings:display")),
        _ => {}
    }
}

/// Paste the clipboard's files into `dest` in the background (cut files move).
fn paste_job(dest: PathBuf) {
    std::thread::spawn(move || {
        let Some((paths, cut)) = crate::shellops::get_files() else { return };
        if cut {
            crate::shellops::clear_clipboard();
        }
        if let Err(e) = crate::fsops::paste(&paths, &dest, cut) {
            crate::platform::message("Delfin", &crate::i18n::trf("Cannot paste: {}", &[&e]));
        }
        refresh();
    });
}

/// A shortcut to a desktop item, next to it (PowerShell does it: not instant).
fn shortcut_job(p: PathBuf) {
    std::thread::spawn(move || {
        let Some(dir) = p.parent().map(Path::to_path_buf) else { return };
        if let Err(e) = crate::shellops::create_shortcut(&p, &dir) {
            crate::platform::message("Delfin", &crate::i18n::trf("Cannot create shortcut: {}", &[&e]));
        }
        refresh();
    });
}

/// Unpack (7 here, 8 into a folder) or pack (9 zip, 15 7z) a desktop item in the
/// background; the desktop picks the result up on its next folder check.
fn archive_job(cmd: usize, p: PathBuf) {
    use crate::archive;
    std::thread::spawn(move || {
        let Some(dir) = p.parent().map(Path::to_path_buf) else { return };
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let res = match cmd {
            7 => archive::extract(&p, &dir),
            8 => archive::extract(&p, &archive::unique(&dir, &archive::base_name(&p), "")),
            _ => {
                let paths = [p.clone()];
                let target = archive::unique(&dir, &archive::pack_name(&paths), if cmd == 15 { "7z" } else { "zip" });
                archive::compress(&paths, &target)
            }
        };
        match res {
            Err(e) if e != crate::i18n::tr("Cancelled") => {
                crate::platform::message("Delfin", &crate::i18n::trf("Cannot process {}: {}", &[&name, &e]))
            }
            _ => {}
        }
    });
}

/// Change the selection and draw the desktop again.
fn select(hwnd: HWND, f: impl FnOnce(&mut State)) {
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            f(st);
        }
    });
    unsafe { InvalidateRect(hwnd, null(), 0) };
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let x = (lp & 0xffff) as i16 as i32;
    let y = ((lp >> 16) & 0xffff) as i16 as i32;
    let at = |x: i32, y: i32| STATE.with(|s| s.borrow().as_ref().and_then(|st| hit(st, x, y)));
    match msg {
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        // Always at the very bottom, even when clicked.
        WM_WINDOWPOSCHANGING => {
            let wp = &mut *(lp as *mut WINDOWPOS);
            match lowest(hwnd) {
                Some(after) => {
                    wp.hwndInsertAfter = after;
                    wp.flags &= !SWP_NOZORDER;
                }
                None => wp.flags |= SWP_NOZORDER,
            }
            0
        }
        WM_MOUSEACTIVATE => MA_ACTIVATE as LRESULT,
        WM_LBUTTONDOWN => {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(hwnd);
            let i = at(x, y);
            let (ctrl, shift) = (crate::shellops::key_down(0x11), crate::shellops::key_down(0x10));
            select(hwnd, |st| {
                st.press = None;
                st.collapse = None;
                st.band = None;
                match i {
                    Some(i) => {
                        match (st.anchor, shift, ctrl) {
                            // Shift: everything from where the selection began to here.
                            (Some(a), true, _) => {
                                let r = range(st, a, i);
                                if !ctrl {
                                    st.sel.clear();
                                }
                                st.sel.extend(r);
                            }
                            // Ctrl: this one more, or this one no more.
                            (_, false, true) => {
                                if !st.sel.remove(&i) {
                                    st.sel.insert(i);
                                }
                                st.anchor = Some(i);
                            }
                            _ => {
                                if st.sel.contains(&i) {
                                    // One of several: they may be dragged together.
                                    st.collapse = Some(i);
                                } else {
                                    st.sel.clear();
                                    st.sel.insert(i);
                                }
                                st.anchor = Some(i);
                            }
                        }
                        // The button may go on to drag it (and the rest of the selection).
                        if st.sel.contains(&i) {
                            st.press = Some((i, x, y));
                        }
                    }
                    // On the wallpaper: a selection rectangle begins.
                    None => {
                        let base = if ctrl || shift { st.sel.clone() } else { BTreeSet::new() };
                        st.sel = base.clone();
                        st.band = Some(Band { from: (x, y), to: (x, y), base });
                    }
                }
            });
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd);
            0
        }
        WM_LBUTTONUP => {
            let redraw = STATE.with(|s| {
                let mut s = s.borrow_mut();
                let Some(st) = s.as_mut() else { return false };
                st.press = None;
                if st.band.take().is_some() {
                    return true;
                }
                if let Some(d) = st.drag.take() {
                    st.collapse = None;
                    drop_dragged(st, &d);
                    return true;
                }
                // A click on one of several selected icons that didn't become a drag.
                if let Some(i) = st.collapse.take() {
                    st.sel.clear();
                    st.sel.insert(i);
                    return true;
                }
                false
            });
            windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            if redraw {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        // Something took the mouse away in the middle of a drag: the icons go back.
        WM_CAPTURECHANGED => {
            let was = STATE.with(|s| {
                let mut s = s.borrow_mut();
                let Some(st) = s.as_mut() else { return false };
                st.press = None;
                st.collapse = None;
                let band = st.band.take().is_some();
                st.drag.take().is_some() || band
            });
            if was {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_LBUTTONDBLCLK => {
            if let Some(i) = at(x, y) {
                open(i);
            }
            0
        }
        WM_RBUTTONUP => {
            let i = at(x, y);
            // On a selected icon the selection stays (the menu is for all of
            // it); on another icon it becomes that one; on the wallpaper, nothing.
            select(hwnd, |st| match i {
                Some(i) if st.sel.contains(&i) => {}
                Some(i) => {
                    st.sel.clear();
                    st.sel.insert(i);
                    st.anchor = Some(i);
                }
                None => st.sel.clear(),
            });
            UpdateWindow(hwnd);
            if i.is_some() && selected().len() > 1 {
                group_menu(hwnd);
            } else {
                menu(hwnd, i);
            }
            0
        }
        WM_MOUSEMOVE if wp & 0x0001 /* MK_LBUTTON */ != 0 && STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.press.is_some() || st.drag.is_some() || st.band.is_some())) => {
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                let Some(st) = s.as_mut() else { return };
                let l = layout(st);
                // A selection rectangle follows the pointer.
                if let Some(b) = st.band.as_mut() {
                    let old = band_rect(b);
                    b.to = (x, y);
                    let new = band_rect(b);
                    apply_band(st);
                    // What may look different: both rectangles, and the icons they touch.
                    let r = RECT {
                        left: old.left.min(new.left) - l.cell_w,
                        top: old.top.min(new.top) - l.cell_h,
                        right: old.right.max(new.right) + l.cell_w,
                        bottom: old.bottom.max(new.bottom) + l.cell_h,
                    };
                    InvalidateRect(hwnd, &r, 0);
                    return;
                }
                if st.drag.is_none() {
                    let Some((i, px, py)) = st.press else { return };
                    // A few pixels of slack: a click is not a drag.
                    let slack = (5.0 * st.scale) as i32;
                    if (x - px).abs() < slack && (y - py).abs() < slack {
                        return;
                    }
                    let r = cell_rect(st, &l, i);
                    st.hover = None;
                    st.collapse = None;
                    st.drag = Some(Drag { index: i, off: (px - r.left, py - r.top), at: (px, py) });
                    // (The icons leave their cells: all of it once.)
                    InvalidateRect(hwnd, null(), 0);
                }
                let several = dragged_items(st).len() > 1;
                if let Some(d) = st.drag.as_mut() {
                    let old = drag_rect(&l, d);
                    d.at = (x, y);
                    let new = drag_rect(&l, d);
                    if several {
                        // Icons all over the screen move: all of it.
                        InvalidateRect(hwnd, null(), 0);
                    } else {
                        // The label of a neighbour may reach into these: a little more.
                        for r in [old, new] {
                            let r = RECT { left: r.left - 2, top: r.top - 2, right: r.right + 2, bottom: r.bottom + 2 };
                            InvalidateRect(hwnd, &r, 0);
                        }
                    }
                }
            });
            0
        }
        WM_MOUSEMOVE => {
            let h = at(x, y);
            let (changed, track) = STATE.with(|s| {
                let mut s = s.borrow_mut();
                let Some(st) = s.as_mut() else { return (false, false) };
                let c = st.hover != h;
                let old = st.hover;
                st.hover = h;
                let t = !st.tracking;
                st.tracking = true;
                if c {
                    // Just the icon left and the one under the pointer.
                    let l = layout(st);
                    for i in [old, h].into_iter().flatten() {
                        let r = cell_rect(st, &l, i);
                        InvalidateRect(hwnd, &r, 0);
                    }
                }
                (false, t)
            });
            if track {
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut t);
            }
            if changed {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        0x02A3 /* WM_MOUSELEAVE */ => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if let Some(i) = st.hover.take() {
                        let r = cell_rect(st, &layout(st), i);
                        InvalidateRect(hwnd, &r, 0);
                    }
                    st.tracking = false;
                }
            });
            0
        }
        WM_KEYDOWN => {
            let (ctrl, shift) = (crate::shellops::key_down(0x11), crate::shellops::key_down(0x10));
            match wp as u16 {
                0x0D /* Enter */ => {
                    for i in selected() {
                        open(i);
                    }
                }
                0x2E /* Delete */ => {
                    for (p, _, _) in selected_files() {
                        send(DeskAction::Trash(p));
                    }
                }
                0x74 /* F5 */ => {
                    reload(true);
                    InvalidateRect(hwnd, null(), 0);
                }
                0x71 /* F2 */ => {
                    // One name at a time.
                    if let [(p, _, _)] = selected_files().as_slice() {
                        crate::shellops::rename_window(p);
                    }
                }
                // Ctrl+A: everything on the desktop.
                0x41 if ctrl => select(hwnd, |st| st.sel = (0..st.items.len()).collect()),
                // Ctrl+C, Ctrl+X, Ctrl+V: the same file clipboard as everywhere else.
                0x43 | 0x58 if ctrl => {
                    let paths: Vec<PathBuf> = selected_files().into_iter().map(|f| f.0).collect();
                    if !paths.is_empty() {
                        crate::shellops::set_files(&paths, wp as u16 == 0x58);
                    }
                }
                0x5A if ctrl => {
                    std::thread::spawn(|| {
                        if crate::undo::next().is_some() {
                            if let Err(e) = crate::undo::undo() {
                                crate::platform::message("Delfin", &e);
                            }
                            refresh();
                        }
                    });
                }
                0x56 if ctrl => {
                    if let Some(d) = dirs::desktop_dir() {
                        paste_job(d);
                    }
                }
                // Arrows: the icon next to the last one picked (Shift adds it to the selection).
                0x25..=0x28 => {
                    let (dx, dy) = match wp as u16 {
                        0x25 => (-1, 0),
                        0x26 => (0, -1),
                        0x27 => (1, 0),
                        _ => (0, 1),
                    };
                    select(hwnd, |st| {
                        let from = st.anchor.filter(|a| *a < st.items.len()).or_else(|| st.sel.iter().next().copied());
                        let next = match from {
                            Some(f) => neighbour(st, f, dx, dy),
                            // Nothing picked yet: the first icon.
                            None => (0..st.items.len()).min_by_key(|&i| st.cells.get(i).copied().unwrap_or((0, 0))),
                        };
                        if let Some(n) = next {
                            if !shift {
                                st.sel.clear();
                            }
                            st.sel.insert(n);
                            st.anchor = Some(n);
                        }
                    });
                }
                // Home, End: the first and the last icon.
                0x24 | 0x23 => select(hwnd, |st| {
                    let mut order: Vec<usize> = (0..st.items.len()).collect();
                    order.sort_by_key(|&i| st.cells.get(i).copied().unwrap_or((0, 0)));
                    if let Some(&n) = if wp as u16 == 0x24 { order.first() } else { order.last() } {
                        match (st.anchor, shift) {
                            (Some(a), true) => st.sel.extend(range(st, a, n)),
                            _ => {
                                st.sel.clear();
                                st.sel.insert(n);
                                st.anchor = Some(n);
                            }
                        }
                    }
                }),
                0x1B /* Esc */ => select(hwnd, |st| {
                    st.sel.clear();
                    st.anchor = None;
                    st.band = None;
                    st.drag = None;
                    st.press = None;
                    st.collapse = None;
                }),
                _ => {}
            }
            0
        }
        WM_TIMER => {
            if lowest(hwnd).is_some_and(|a| a != HWND_BOTTOM) {
                SetWindowPos(hwnd, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            if reload(false) {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        // New wallpaper (or its fit, or the desktop colour) or screen size.
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
            let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            // wParam 0 comes with a change written to the registry (fit, colour).
            let wallpaper = msg == WM_DISPLAYCHANGE || matches!(wp as u32, SPI_SETDESKWALLPAPER | 0);
            if wallpaper {
                SetWindowPos(hwnd, HWND_BOTTOM, 0, 0, w, h, SWP_NOACTIVATE);
                cover_monitors(hwnd);
                load_wallpapers(hwnd);
            }
            // Another work area (the panel came) or screen: other rows and columns.
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    let l = layout(st);
                    if (l.cols, l.rows) != st.grid {
                        arrange(st);
                    }
                }
            });
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_WALLPAPER => {
            take_wallpapers();
            0
        }
        // The shell deleted or created something: look again soon.
        WM_USER => {
            let colour = accent();
            let other = STATE.with(|s| s.borrow_mut().as_mut().is_some_and(|st| std::mem::replace(&mut st.accent, colour) != colour));
            if reload(false) || other {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        // A device came or went (USB drives on the panel).
        0x0219 /* WM_DEVICECHANGE */ => {
            super::usb::CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
            1
        }
        WM_CLOSE => 0, // the desktop is never closed by others
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Ask the desktop to look at its folders again (after the shell changed them).
pub fn refresh() {
    let title = wide(TITLE);
    let class = wide("DelfinDesktop");
    unsafe {
        let h = FindWindowW(class.as_ptr(), title.as_ptr());
        if !h.is_null() {
            PostMessageW(h, WM_USER, 0, 0);
        }
    }
}

// ------------------------------------------------------------------ wallpaper

/// The wallpaper of each window fitted to its monitor, ready to draw (BGRA, top-down).
type Ready = (isize, i32, i32, Vec<u8>);
static WALLPAPER: std::sync::Mutex<Vec<Ready>> = std::sync::Mutex::new(Vec::new());
const WM_WALLPAPER: u32 = WM_APP + 1;

/// The windows that show a wallpaper, and where: the desktop, and one on each other monitor.
static SHOWN: std::sync::Mutex<Vec<(isize, [i32; 4])>> = std::sync::Mutex::new(Vec::new());

/// The one that shows the wallpaper at this place.
pub fn at(x: i32, y: i32) -> Option<isize> {
    SHOWN.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|(_, r)| x >= r[0] && x < r[2] && y >= r[1] && y < r[3]).map(|w| w.0)
}

/// As a GDI bitmap: memory DC, bitmap, old bitmap, width, height.
type Wall = (HDC, HBITMAP, HGDIOBJ, i32, i32);

thread_local! {
    static WALL: RefCell<std::collections::HashMap<isize, Wall>> = RefCell::new(std::collections::HashMap::new());
}

/// A window on every monitor but the main one, for its wallpaper: the desktop
/// with the icons is on the main one only. Called again when monitors change.
unsafe fn cover_monitors(main: HWND) {
    let inst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null());
    let class = wide("DelfinDesktopBack");
    let wc = WNDCLASSW { lpfnWndProc: Some(back_proc), hInstance: inst, hCursor: LoadCursorW(null_mut(), IDC_ARROW), lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
    RegisterClassW(&wc); // (fails when it is there already)
    let all = crate::wall::monitors();
    let before = SHOWN.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let mut now = Vec::new();
    for m in all.iter().filter(|m| !m.primary) {
        let [x, y, r, b] = m.rect;
        let kept = before.iter().find(|w| w.0 != main as isize && w.1 == m.rect).map(|w| w.0 as HWND);
        let h = kept.unwrap_or_else(|| {
            CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), null(), WS_POPUP | WS_VISIBLE, x, y, r - x, b - y, null_mut(), null_mut(), inst, null())
        });
        if !h.is_null() {
            SetWindowPos(h, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            now.push((h as isize, m.rect));
        }
    }
    if let Some(m) = all.iter().find(|m| m.primary) {
        now.push((main as isize, m.rect));
    }
    *SHOWN.lock().unwrap_or_else(|p| p.into_inner()) = now.clone();
    for w in before.iter().filter(|w| w.0 != main as isize && !now.contains(w)) {
        drop_wall(WALL.with(|k| k.borrow_mut().remove(&w.0)));
        DestroyWindow(w.0 as HWND);
    }
}

unsafe extern "system" fn back_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(h, &mut rc);
            draw_wallpaper(h, dc, &rc);
            EndPaint(h, &ps);
            0
        }
        WM_WINDOWPOSCHANGING => {
            let p = &mut *(lp as *mut WINDOWPOS);
            p.hwndInsertAfter = lowest(h).unwrap_or(HWND_BOTTOM);
            p.flags &= !SWP_NOZORDER;
            0
        }
        WM_RBUTTONUP => {
            let main = FindWindowW(wide("DelfinDesktop").as_ptr(), wide(TITLE).as_ptr());
            if !main.is_null() {
                menu(main, None);
            }
            0
        }
        WM_CLOSE => 0,
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

/// Decode the wallpapers and fit them to their monitors, on another thread.
fn load_wallpapers(main: HWND) {
    let main = main as isize;
    let list = SHOWN.lock().unwrap_or_else(|p| p.into_inner()).clone();
    std::thread::spawn(move || {
        for (h, r) in list {
            let (w, hh, mut px) = crate::wall::draw(r);
            // RGBA → BGRA for GDI.
            for p in px.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            let mut ready = WALLPAPER.lock().unwrap_or_else(|p| p.into_inner());
            ready.retain(|x| x.0 != h);
            ready.push((h, w as i32, hh as i32, px));
            drop(ready);
            unsafe { PostMessageW(main as HWND, WM_WALLPAPER, 0, 0) };
        }
    });
}

unsafe fn drop_wall(w: Option<Wall>) {
    if let Some((dc, bmp, old, _, _)) = w {
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
    }
}

/// Turn the decoded pictures into bitmaps the windows draw from.
unsafe fn take_wallpapers() {
    let ready = std::mem::take(&mut *WALLPAPER.lock().unwrap_or_else(|p| p.into_inner()));
    for (h, w, hh, px) in ready {
        let hwnd = h as HWND;
        if IsWindow(hwnd) == 0 {
            continue;
        }
        let screen = GetDC(hwnd);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -hh; // top-down
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        // A device bitmap: the copy lives with the display driver, not in the
        // process, and drawing it is a plain BitBlt.
        let bmp = CreateCompatibleBitmap(screen, w, hh);
        SetDIBits(screen, bmp, 0, hh as u32, px.as_ptr() as *const c_void, &bi, DIB_RGB_COLORS);
        let dc = CreateCompatibleDC(screen);
        let old = SelectObject(dc, bmp);
        ReleaseDC(hwnd, screen);
        drop_wall(WALL.with(|k| k.borrow_mut().insert(h, (dc, bmp, old, w, hh))));
        InvalidateRect(hwnd, null(), 0);
    }
}

/// Draw the wallpaper (or black until it is ready).
unsafe fn draw_wallpaper(hwnd: HWND, dc: HDC, rc: &RECT) {
    let wall = WALL.with(|k| k.borrow().get(&(hwnd as isize)).copied());
    match wall {
        Some((wdc, _, _, w, h)) => {
            BitBlt(dc, 0, 0, w.min(rc.right), h.min(rc.bottom), wdc, 0, 0, SRCCOPY);
        }
        None => {
            FillRect(dc, rc, GetStockObject(BLACK_BRUSH) as HBRUSH);
        }
    }
}

/// The accent colour as GDI has it.
fn accent() -> u32 {
    let c = crate::config::Config::load().accent_colour();
    (c & 255) << 16 | c & 0xff00 | c >> 16
}

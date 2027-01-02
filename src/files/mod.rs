//! The file manager (`delfin.exe [folder or file]`): tabs, places, one or two
//! folder views, details of the selection, and everything done to files.
//!
//! `pane` holds a folder view's contents and geometry, `look` its icons; this
//! is the window around them. The window (`ui/files.slint`) only draws what
//! `refresh` gives it and reports keys and the mouse.

mod look;
mod pane;
mod preview;

use crate::config::{Config, ViewMode};
use crate::fsops::{self, SortBy};
use crate::i18n::{tr, trf};
use crate::platform::{self, Drive};
use crate::popup::{self, check, item, Entry};
use crate::ui::{FileItem, FileManager, FilesText, Info, PaneData, PlaceRow};
use crate::{dragdrop, filetypes, nativemenu, shellops};
use look::Icons;
use pane::{Grid, Pane};
use slint::platform::Key;
use slint::{ComponentHandle, ModelRc, SharedString, Timer, VecModel};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

struct Tab {
    panes: Vec<Pane>,
    active: usize,
}

struct Clip {
    paths: Vec<PathBuf>,
    cut: bool,
}

/// What the box in the middle of the window is asking.
enum Dialog {
    Rename(PathBuf),
    NewFolder(PathBuf),
    Delete(Vec<PathBuf>),
    Shell(bool),
    About,
}

#[derive(Clone)]
enum Action {
    OpenSelected,
    NewTab(PathBuf),
    Copy,
    Cut,
    Paste,
    Rename,
    Trash,
    Delete,
    NewFolder,
    CopyPath,
    Terminal(PathBuf),
    /// The folder of a file, with the file selected.
    Location(PathBuf),
    /// Files used lately: take the selected ones off the list, all of them, have that place at all.
    Forget,
    ForgetAll,
    ToggleRecent,
    AddPlace(PathBuf),
    RemovePlace(PathBuf),
    ToggleHidden,
    ToggleFoldersFirst,
    TogglePlaces,
    ToggleInfo,
    Refresh,
    SelectAll,
    FolderHandler(bool),
    /// Unpack the selected archives: here (true) or each into its own folder.
    Extract(bool),
    Undo,
    /// Copy or (true) move the selection to a folder that is chosen.
    SendTo(bool),
    Checksum(PathBuf, &'static str),
    OneClick,
    /// Pack the selection into an archive of this type ("zip", "7z").
    Compress(&'static str),
    OpenIn7Zip(PathBuf),
    OpenWith(PathBuf),
    RunAsAdmin(PathBuf),
    /// Open a file in Delfin's text editor.
    EditText(PathBuf),
    NewWindow(PathBuf),
    /// Paste the clipboard's files into this folder.
    PasteInto(PathBuf),
    Duplicate,
    CopyName,
    /// A shortcut to each selected item: on the desktop (true) or right here.
    Shortcut(bool),
    Wallpaper(PathBuf),
    NewTextFile,
    View(ViewMode),
    /// Sort by this column, in this direction.
    Sort(SortBy, bool),
    Props(PathBuf),
    /// On (true) or off the Delfin panel.
    Pin(PathBuf, bool),
    ShellDialog(bool),
    About,
    /// This PC › Properties: Delfin's Settings at System › About.
    PcProperties,
    Modal(Modal),
}

/// Things with a message loop of their own (menus, dragging): done after the
/// callback that asked for them, when nothing is borrowed any more.
#[derive(Clone)]
enum Modal {
    ItemMenu,
    BackgroundMenu,
    MainMenu,
    PlaceMenu(usize),
    /// Drag these items out to another program (Windows' drag and drop).
    DragOut(Vec<PathBuf>),
    /// Choose a folder for the selection to be copied or (true) moved to.
    SendTo(bool),
    /// Explorer's full right-click menu of the selection ("Show more options").
    Native,
    /// Explorer's right-click menu of this folder's empty space.
    NativeBackground(PathBuf),
}

/// A row of the places panel.
enum Place {
    Section,
    /// A folder; the user's own can be removed.
    Folder(PathBuf, bool),
    Computer,
    Recent,
}

/// The left button is down on an item.
struct Press {
    pane: usize,
    item: usize,
    at: (f32, f32),
    /// The item was selected already: a plain click selects only it, but not
    /// before the button is up (it may go on to drag the whole selection).
    select_on_release: bool,
}

type JobResult = Result<String, String>;

struct Files {
    button: RefCell<crate::taskbutton::TaskButton>,
    ui: FileManager,
    cfg: Config,
    saved_cfg: Config,
    /// As `cfg` was on the last tick: it is saved once it stops changing.
    last_cfg: Config,
    tabs: Vec<Tab>,
    cur: usize,
    icons: Icons,
    known_places: Vec<(&'static str, PathBuf)>,
    drives: Vec<Drive>,
    /// Phones and the like: (name, path under "This PC"); told by a thread that watches what is plugged in.
    devices: Vec<(String, PathBuf)>,
    plug_rx: std::sync::mpsc::Receiver<Vec<(String, PathBuf)>>,
    /// Copying: bytes a second, when and at how many bytes it was last worked
    /// out, and when the bar was last drawn.
    speed: Option<u64>,
    speed_at: Option<(Instant, u64)>,
    shown_at: Instant,
    clip: Option<Clip>,
    dialog: Option<Dialog>,
    tx: Sender<JobResult>,
    rx: Receiver<JobResult>,
    jobs: usize,
    toast: Option<(String, Instant, bool)>,
    dnd_ready: bool,
    /// Reload once more after a drop: big copies are still running.
    reload_later: Option<Instant>,
    /// When the settings were last looked at, and how old they were.
    look_at: Instant,
    look_time: Option<std::time::SystemTime>,
    /// Letters typed to jump to a file, and when the last one came.
    typed: String,
    typed_at: Option<Instant>,
    /// Where the list of each view is in the window: left, top, width, height.
    areas: [[f32; 4]; 2],
    location_width: f32,
    press: Option<Press>,
    /// The last click: when, where, on what. A second one opens it.
    last_click: Option<(Instant, usize, PathBuf)>,
    modal: Option<Modal>,
    modal_open: bool,
    crumbs: Vec<PathBuf>,
    places: Vec<Place>,
    m_tabs: Rc<VecModel<SharedString>>,
    m_crumbs: Rc<VecModel<SharedString>>,
    m_places: Rc<VecModel<PlaceRow>>,
    m_panes: Rc<VecModel<PaneData>>,
    m_info: Rc<VecModel<Info>>,
    previews: preview::Previews,
}

const SORTS: [(SortBy, &str); 4] = [(SortBy::Name, "Name"), (SortBy::Size, "Size"), (SortBy::Modified, "Modified"), (SortBy::Type, "Type")];
const VIEWS: [(ViewMode, &str); 3] = [(ViewMode::Icons, "Icons"), (ViewMode::Compact, "Compact"), (ViewMode::Details, "Details")];

fn known_places() -> Vec<(&'static str, PathBuf)> {
    let candidates = [
        (tr("Home"), dirs::home_dir()),
        (tr("Desktop"), dirs::desktop_dir()),
        (tr("Documents"), dirs::document_dir()),
        (tr("Downloads"), dirs::download_dir()),
        (tr("Music"), dirs::audio_dir()),
        (tr("Pictures"), dirs::picture_dir()),
        (tr("Videos"), dirs::video_dir()),
    ];
    let mut v: Vec<(&'static str, PathBuf)> = Vec::new();
    for (name, path) in candidates {
        if let Some(p) = path.filter(|p| p.is_dir()) {
            if !v.iter().any(|(_, q)| *q == p) {
                v.push((name, p));
            }
        }
    }
    v
}

/// A thread that looks every few seconds which drives and devices there are,
/// and says so when that changed (and once at the start). It ends with the window.
fn watch_plugs() -> std::sync::mpsc::Receiver<Vec<(String, PathBuf)>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut last: Option<(Vec<PathBuf>, Vec<(String, PathBuf)>)> = None;
        let mut plugs = crate::plug::Plugs::new();
        loop {
            let drives: Vec<PathBuf> = platform::drives().into_iter().map(|d| d.root).collect();
            let now = (drives, crate::device::portable());
            if last.as_ref() != Some(&now) {
                if tx.send(now.1.clone()).is_err() {
                    return;
                }
                last = Some(now);
                crate::pace::nudge();
            }
            while !plugs.wait(Duration::from_secs(3)) {}
        }
    });
    rx
}

fn display_name(p: &Path) -> String {
    if crate::device::is_root(p) {
        return tr("This PC").to_string();
    }
    if crate::recent::is_root(p) {
        return tr("Recent").to_string();
    }
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

fn joined(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\r\n")
}

/// Path → breadcrumb segments (label, full path).
fn crumbs(p: &Path) -> Vec<(String, PathBuf)> {
    if crate::recent::is_root(p) {
        return vec![(tr("Recent").to_string(), p.to_path_buf())];
    }
    use std::path::Component;
    let mut acc = PathBuf::new();
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for c in p.components() {
        acc.push(c.as_os_str());
        match c {
            Component::Prefix(pre) => out.push((pre.as_os_str().to_string_lossy().into_owned(), acc.clone())),
            Component::RootDir => match out.last_mut() {
                Some(last) => last.1 = acc.clone(),
                None => out.push(("/".into(), acc.clone())),
            },
            Component::Normal(n) => out.push((n.to_string_lossy().into_owned(), acc.clone())),
            _ => {}
        }
    }
    match out.first_mut() {
        Some(first) if crate::device::is_root(&first.1) => first.0 = tr("This PC").to_string(),
        // Above a drive: the list of them.
        Some(_) if !crate::device::is_device(p) => out.insert(0, (tr("This PC").to_string(), PathBuf::from(crate::device::ROOT))),
        _ => {}
    }
    out
}

/// The last crumbs that fit in `width`; "…" (the folder above them) in front if some don't.
fn fitting_crumbs(mut parts: Vec<(String, PathBuf)>, width: f32) -> Vec<(String, PathBuf)> {
    let need = |s: &str| s.chars().count() as f32 * 7.5 + 30.0;
    let avail = width - 60.0;
    let mut start = parts.len();
    let mut total = 0.0;
    while start > 0 {
        total += need(&parts[start - 1].0);
        if total > avail && start < parts.len() {
            break;
        }
        start -= 1;
    }
    if start > 0 {
        parts.drain(..start - 1);
        parts[0].0 = "…".into();
    }
    parts
}

/// A name a file can have on Windows.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
}

fn cursor_pos() -> (i32, i32) {
    let mut pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

fn strings(v: &[&'static str]) -> ModelRc<SharedString> {
    crate::ui::list(v.iter().map(|s| SharedString::from(tr(s))).collect())
}

impl Files {
    fn pane(&self) -> &Pane {
        let t = &self.tabs[self.cur];
        &t.panes[t.active]
    }

    fn with_pane<R>(&mut self, f: impl FnOnce(&mut Pane, &Config) -> R) -> R {
        let t = &mut self.tabs[self.cur];
        f(&mut t.panes[t.active], &self.cfg)
    }

    fn each_pane(&mut self, f: impl Fn(&mut Pane, &Config)) {
        for t in &mut self.tabs {
            for p in &mut t.panes {
                f(p, &self.cfg);
            }
        }
    }

    fn reload_all(&mut self) {
        self.each_pane(|p, c| p.reload(c));
    }

    fn refilter_all(&mut self) {
        self.each_pane(|p, c| p.refilter(c));
    }

    fn info(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now(), false));
    }

    fn err(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now(), true));
    }

    fn navigate(&mut self, p: PathBuf) {
        self.with_pane(|pane, c| pane.navigate(p, c));
    }

    fn new_tab(&mut self, p: PathBuf) {
        self.tabs.push(Tab { panes: vec![Pane::new(p, &self.cfg)], active: 0 });
        self.cur = self.tabs.len() - 1;
    }

    fn close_tab(&mut self, i: usize) {
        if self.tabs.len() <= 1 || i >= self.tabs.len() {
            return;
        }
        self.tabs.remove(i);
        if i < self.cur || self.cur >= self.tabs.len() {
            self.cur = self.cur.saturating_sub(1);
        }
    }

    fn toggle_split(&mut self) {
        let t = &mut self.tabs[self.cur];
        if t.panes.len() > 1 {
            let keep = t.panes.remove(t.active);
            t.panes = vec![keep];
            t.active = 0;
        } else {
            let cwd = t.panes[0].cwd.clone();
            t.panes.push(Pane::new(cwd, &self.cfg));
            t.active = 1;
        }
        self.press = None;
    }

    /// Run a slow file operation on a worker thread; the result becomes a message.
    fn spawn(&mut self, f: impl FnOnce() -> JobResult + Send + 'static) {
        self.jobs += 1;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f());
            crate::pace::nudge();
        });
    }

    /// Whether there is something to paste: files, or (copied in any Delfin
    /// window) the paths of files on a phone, which travel as text.
    fn can_paste(&self) -> bool {
        self.clip.is_some()
            || shellops::has_files()
            || shellops::get_text().is_some_and(|t| {
                t.lines().any(|l| {
                    let p = PathBuf::from(l.trim().trim_matches('"'));
                    crate::device::is_device(&p) && !crate::device::is_root(&p)
                })
            })
    }

    /// Paste the files on the Windows clipboard (from Delfin, the desktop,
    /// Explorer or any other program) into `dest`; cut files are moved.
    fn paste_into(&mut self, dest: PathBuf) {
        let (paths, cut) = match (shellops::get_files(), &self.clip) {
            (Some(files), _) => files,
            (None, Some(c)) => (c.paths.clone(), c.cut),
            (None, None) => {
                // Paths copied as text (e.g. Explorer's "Copy as path").
                let text = shellops::get_text().unwrap_or_default();
                let paths: Vec<PathBuf> = text
                    .lines()
                    .map(|l| PathBuf::from(l.trim().trim_matches('"')))
                    .filter(|p| p.is_absolute() && p.exists() || crate::device::is_device(p) && !crate::device::is_root(p))
                    .collect();
                (paths, false)
            }
        };
        if paths.is_empty() {
            return;
        }
        // From or to a phone or the like: the shell copies (never moves).
        if crate::device::is_device(&dest) || paths.iter().any(|p| crate::device::is_device(p)) {
            return self.spawn(move || crate::device::copy_to(&paths, &dest));
        }
        if cut {
            self.clip = None;
            shellops::clear_clipboard();
        }
        self.spawn(move || fsops::paste(&paths, &dest, cut));
    }

    fn go_to_typed(&mut self, typed: &str) {
        let mut s = typed.trim().trim_matches('"').to_string();
        if let (Some(rest), Some(h)) = (s.strip_prefix('~'), dirs::home_dir()) {
            s = format!("{}{}", h.display(), rest);
        }
        let p = PathBuf::from(&s);
        if p.is_dir() || crate::inside::is_folder(&p) || crate::device::is_folder(&p) {
            self.navigate(p);
        } else if p.is_file() {
            self.open(p, false);
        } else {
            self.err(trf("Location not found: {}", &[&s]));
        }
    }

    fn open(&mut self, p: PathBuf, is_dir: bool) {
        if is_dir {
            return self.navigate(p);
        }
        if crate::archive::is_archive(&p) && crate::viewers::browse_archives() {
            return self.navigate(p);
        }
        if crate::device::is_device(&p) {
            // On a phone or the like: a copy of it is opened.
            self.spawn(move || {
                let got = crate::device::take_out(&[p])?;
                let Some(f) = got.first() else { return Ok(String::new()) };
                if !crate::viewers::open(f) {
                    platform::open(f)?;
                }
                Ok(tr("Opened a copy: changes to it don't go to the device").to_string())
            });
            return;
        }
        if !p.exists() && crate::inside::is_inside(&p) {
            // In an archive: a copy of it is opened.
            self.spawn(move || {
                let got = crate::inside::take_out(&[p])?;
                let Some(f) = got.first() else { return Ok(String::new()) };
                if !crate::viewers::open(f) {
                    platform::open(f)?;
                }
                Ok(tr("Opened a copy: changes to it don't go into the archive").to_string())
            });
            return;
        }
        if self.cfg.recent {
            crate::recent::add(&p);
        }
        if !crate::viewers::open(&p) {
            if let Err(e) = platform::open(&p) {
                self.err(e);
            }
        }
    }

    /// Is an archive shown?
    fn in_archive(&self) -> bool {
        let cwd = &self.pane().cwd;
        !cwd.is_dir() && crate::inside::is_inside(cwd)
    }

    // ------------------------------------------------------------- actions

    fn apply(&mut self, a: Action) {
        if crate::device::is_device(&self.pane().cwd) {
            let on_root = crate::device::is_root(&self.pane().cwd);
            // (Drives listed on "This PC" are ordinary folders.)
            let sel: Vec<PathBuf> = self.pane().selected_paths();
            let devices_only = sel.iter().all(|p| crate::device::is_device(p));
            match &a {
                Action::Copy if !sel.is_empty() && !on_root => {
                    // On the Windows clipboard as text (other programs can't take files
                    // from a device's path): another Delfin window pastes from it.
                    shellops::set_text(&joined(&sel));
                    let n = sel.len();
                    self.clip = None;
                    return self.info(format!("{}: {n}", tr("Copied")));
                }
                Action::Trash | Action::Delete if !sel.is_empty() && !on_root && devices_only => {
                    // (Windows asks whether to: there is no bin on a device.)
                    return self.spawn(move || crate::device::delete(&sel));
                }
                Action::Copy
                | Action::Cut
                | Action::Rename
                | Action::Trash
                | Action::Delete
                | Action::NewFolder
                | Action::NewTextFile
                | Action::Duplicate
                | Action::Shortcut(_)
                | Action::Wallpaper(_)
                | Action::Compress(_)
                | Action::SendTo(_)
                | Action::Checksum(..)
                | Action::Pin(..)
                | Action::RunAsAdmin(_)
                | Action::OpenWith(_)
                | Action::EditText(_)
                | Action::Extract(_)
                | Action::Terminal(_)
                | Action::Props(_) => {
                    return self.err(tr("That can't be done here. Copy the files to the computer first."));
                }
                Action::Paste | Action::PasteInto(_) if on_root => {
                    return self.err(tr("Nothing can be put here"));
                }
                _ => {}
            }
        }
        // The files used lately are only a list: what happens to a file there happens to the file itself.
        if crate::recent::is_root(&self.pane().cwd) && matches!(a, Action::Paste | Action::NewFolder | Action::NewTextFile | Action::Duplicate | Action::Shortcut(false) | Action::Compress(_) | Action::Extract(_) | Action::AddPlace(_)) {
            return self.err(tr("Nothing can be put here"));
        }
        if self.in_archive() {
            match &a {
                Action::Copy => {
                    let paths = self.pane().selected_paths();
                    if !paths.is_empty() {
                        self.clip = None;
                        self.spawn(move || {
                            let got = crate::inside::take_out(&paths)?;
                            shellops::set_files(&got, false);
                            Ok(format!("{}: {}", tr("Copied"), got.len()))
                        });
                    }
                    return;
                }
                Action::Extract(all) => {
                    let cwd = self.pane().cwd.clone();
                    let paths = if *all { Vec::new() } else { self.pane().selected_paths() };
                    let Some((archive, _)) = crate::inside::split(&cwd) else { return };
                    let dir = archive.parent().map(Path::to_path_buf).unwrap_or_default();
                    let dest = crate::archive::unique(&dir, &crate::archive::base_name(&archive), "");
                    self.spawn(move || {
                        if paths.is_empty() {
                            crate::archive::extract(&archive, &dest)?;
                        } else {
                            crate::inside::take_out_to(&paths, &dest)?;
                        }
                        Ok(trf("Extracted {}", &[&dest.display()]))
                    });
                    return;
                }
                Action::Terminal(_) => {
                    if let Some(d) = crate::inside::split(&self.pane().cwd).and_then(|i| i.0.parent().map(Path::to_path_buf)) {
                        let _ = platform::open_terminal(&d);
                    }
                    return;
                }
                Action::Cut
                | Action::Paste
                | Action::PasteInto(_)
                | Action::Rename
                | Action::Trash
                | Action::Delete
                | Action::NewFolder
                | Action::NewTextFile
                | Action::Duplicate
                | Action::Shortcut(_)
                | Action::Wallpaper(_)
                | Action::Compress(_)
                | Action::SendTo(_)
                | Action::Checksum(..)
                | Action::Pin(..)
                | Action::RunAsAdmin(_)
                | Action::OpenWith(_)
                | Action::EditText(_)
                | Action::Props(_)
                | Action::Modal(_)
                    if !matches!(a, Action::Modal(Modal::ItemMenu | Modal::BackgroundMenu)) =>
                {
                    return self.err(tr("An archive can't be changed here. Extract it first."));
                }
                _ => {}
            }
        }
        match a {
            Action::OpenSelected => {
                // The first folder here, the others in new tabs behind it.
                let mut first_dir = true;
                for (p, is_dir) in self.pane().selection() {
                    if is_dir && !first_dir {
                        let keep = self.cur;
                        self.new_tab(p);
                        self.cur = keep;
                    } else {
                        first_dir &= !is_dir;
                        self.open(p, is_dir);
                    }
                }
            }
            Action::NewTab(p) => self.new_tab(p),
            Action::Copy | Action::Cut => {
                let cut = matches!(a, Action::Cut);
                let paths = self.pane().selected_paths();
                if paths.is_empty() {
                    return;
                }
                // On the Windows clipboard as files: for Explorer, the desktop and
                // other Delfin windows.
                if !shellops::set_files(&paths, cut) {
                    shellops::set_text(&joined(&paths));
                }
                let n = paths.len();
                self.clip = Some(Clip { paths, cut });
                self.info(format!("{}: {n}", if cut { tr("Cut") } else { tr("Copied") }));
            }
            Action::Paste => self.paste_into(self.pane().cwd.clone()),
            Action::PasteInto(dir) => self.paste_into(dir),
            Action::Rename => {
                if let [path] = self.pane().selected_paths().as_slice() {
                    self.ask(Dialog::Rename(path.clone()));
                }
            }
            Action::Trash => {
                let sel = self.pane().selected_paths();
                if !sel.is_empty() {
                    let n = sel.len();
                    self.spawn(move || crate::undo::bin(&sel).map(|_| trf("Moved {} item(s) to Trash", &[&n])));
                }
            }
            Action::Delete => {
                let paths = self.pane().selected_paths();
                if !paths.is_empty() {
                    self.ask(Dialog::Delete(paths));
                }
            }
            Action::Undo => {
                if crate::undo::next().is_some() {
                    self.spawn(crate::undo::undo);
                } else {
                    self.info(tr("There is nothing to undo"));
                }
            }
            Action::SendTo(cut) => self.modal = Some(Modal::SendTo(cut)),
            Action::Checksum(p, kind) => {
                // (Is it the one that was copied from a page?)
                let other = shellops::get_text().map(|t| t.trim().to_lowercase()).filter(|t| t.len() >= 32 && t.len() <= 128 && t.chars().all(|c| c.is_ascii_hexdigit()));
                self.info(tr("Working…"));
                self.spawn(move || {
                    let sum = crate::undo::checksum(&p, kind).map_err(|e| e.to_string())?;
                    Ok(match other {
                        Some(o) if o.len() == sum.len() && o == sum => trf("{}: the same as on the clipboard", &[&kind]),
                        Some(o) if o.len() == sum.len() => trf("{}: NOT the one on the clipboard", &[&kind]),
                        _ => {
                            shellops::set_text(&sum);
                            trf("{} copied: {}", &[&kind, &sum])
                        }
                    })
                });
            }
            Action::OneClick => self.cfg.one_click = !self.cfg.one_click,
            Action::NewFolder => self.ask(Dialog::NewFolder(self.pane().cwd.clone())),
            Action::CopyPath => {
                let sel = self.pane().selected_paths();
                let text = if sel.is_empty() { self.pane().cwd.display().to_string() } else { joined(&sel) };
                shellops::set_text(&text);
                self.info(tr("Location copied"));
            }
            Action::CopyName => {
                let names: Vec<String> = self.pane().selected_paths().iter().map(|p| display_name(p)).collect();
                if !names.is_empty() {
                    shellops::set_text(&names.join("\r\n"));
                    self.info(tr("Name copied"));
                }
            }
            Action::Terminal(p) => {
                if let Err(e) = platform::open_terminal(&p) {
                    self.err(e);
                }
            }
            Action::Location(p) => {
                if let Some(d) = p.parent() {
                    self.navigate(d.to_path_buf());
                    self.with_pane(|q, _| q.select_when_loaded(&p));
                }
            }
            Action::Forget => {
                let sel = self.pane().selected_paths();
                self.spawn(move || {
                    crate::recent::forget(&sel);
                    Ok(tr("Taken off the list").to_string())
                });
            }
            Action::ForgetAll => self.spawn(|| {
                crate::recent::forget_all();
                Ok(tr("The list is empty now").to_string())
            }),
            Action::ToggleRecent => {
                self.cfg.recent = !self.cfg.recent;
                if !self.cfg.recent && crate::recent::is_root(&self.pane().cwd) {
                    self.navigate(dirs::home_dir().unwrap_or_else(|| PathBuf::from(crate::device::ROOT)));
                }
            }
            Action::AddPlace(p) => {
                if !self.cfg.places.contains(&p) && !self.known_places.iter().any(|(_, q)| *q == p) {
                    self.cfg.places.push(p);
                }
            }
            Action::RemovePlace(p) => self.cfg.places.retain(|q| *q != p),
            Action::ToggleHidden => {
                self.cfg.show_hidden = !self.cfg.show_hidden;
                self.refilter_all();
            }
            Action::ToggleFoldersFirst => {
                self.cfg.folders_first = !self.cfg.folders_first;
                self.refilter_all();
            }
            Action::TogglePlaces => self.cfg.places_panel = !self.cfg.places_panel,
            Action::ToggleInfo => self.cfg.info_panel = !self.cfg.info_panel,
            Action::Refresh => {
                self.reload_all();
                self.drives = platform::drives();
            }
            Action::SelectAll => self.with_pane(|p, _| p.select_all()),
            Action::FolderHandler(on) => match platform::set_folder_handler(on) {
                Ok(()) if on => self.info(tr("Folders now open in Delfin")),
                Ok(()) => self.info(tr("Folders open in Windows Explorer again")),
                Err(e) => self.err(e),
            },
            Action::OpenWith(p) => shellops::open_with(&p),
            Action::RunAsAdmin(p) => shellops::run_as_admin(&p),
            Action::EditText(p) => {
                if let Err(e) = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--edit").arg(&p).spawn()) {
                    self.err(trf("Cannot open {}: {}", &[&p.display(), &e]));
                }
            }
            Action::NewWindow(p) => shellops::new_window(&p),
            Action::Duplicate => {
                let paths = self.pane().selected_paths();
                if !paths.is_empty() {
                    self.spawn(move || shellops::duplicate(&paths));
                }
            }
            Action::Shortcut(on_desktop) => {
                let paths = self.pane().selected_paths();
                let dir = if on_desktop { dirs::desktop_dir() } else { Some(self.pane().cwd.clone()) };
                if let (false, Some(dir)) = (paths.is_empty(), dir) {
                    self.spawn(move || {
                        for p in &paths {
                            let made = shellops::create_shortcut(p, &dir).map_err(|e| trf("Cannot create shortcut: {}", &[&e]))?;
                            crate::undo::note(crate::undo::Done::Made(vec![made]));
                        }
                        Ok(tr("Shortcut created").to_string())
                    });
                }
            }
            Action::Wallpaper(p) => {
                if shellops::set_wallpaper(&p) {
                    self.info(tr("Wallpaper changed"));
                } else {
                    self.err(tr("The wallpaper could not be changed"));
                }
            }
            Action::NewTextFile => match shellops::new_text_file(&self.pane().cwd) {
                Ok(path) => {
                    crate::undo::note(crate::undo::Done::Made(vec![path.clone()]));
                    self.reload_all();
                    self.with_pane(|p, _| p.select_when_loaded(&path));
                    // Straight to its name, like in Windows.
                    self.ask(Dialog::Rename(path));
                }
                Err(e) => self.err(trf("Cannot create file: {}", &[&e])),
            },
            Action::View(v) => self.cfg.view = v,
            Action::Sort(by, asc) => {
                self.cfg.sort = by;
                self.cfg.sort_asc = asc;
                self.refilter_all();
            }
            Action::Props(p) => shellops::properties(&p),
            Action::Pin(p, on) => {
                use crate::shell::pins;
                if on {
                    let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    pins::pin_path(&name, &p);
                } else {
                    pins::unpin_path(&p);
                }
            }
            Action::Extract(here) => {
                let cwd = self.pane().cwd.clone();
                for a in self.pane().selected_paths().into_iter().filter(|p| crate::archive::is_archive(p)) {
                    let dest = if here { cwd.clone() } else { crate::archive::unique(&cwd, &crate::archive::base_name(&a), "") };
                    let name = display_name(&a);
                    self.spawn(move || {
                        crate::archive::extract(&a, &dest)
                            .map(|_| trf("Extracted {}", &[&name]))
                            .map_err(|e| trf("Cannot extract {}: {}", &[&name, &e]))
                    });
                }
            }
            Action::Compress(ext) => {
                let paths = self.pane().selected_paths();
                if !paths.is_empty() {
                    let target = crate::archive::unique(&self.pane().cwd, &crate::archive::pack_name(&paths), ext);
                    let name = display_name(&target);
                    self.spawn(move || {
                        crate::archive::compress(&paths, &target)
                            .map(|_| {
                                crate::undo::note(crate::undo::Done::Made(vec![target.clone()]));
                                trf("Created {}", &[&name])
                            })
                            .map_err(|e| trf("Cannot create {}: {}", &[&name, &e]))
                    });
                }
            }
            Action::OpenIn7Zip(p) => {
                if let Err(e) = crate::archive::open_in_7zip(&p) {
                    self.err(e);
                }
            }
            Action::ShellDialog(install) => self.ask(Dialog::Shell(install)),
            Action::About => self.ask(Dialog::About),
            Action::PcProperties => {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).args(["--settings", "about"]).spawn();
                }
            }
            Action::Modal(m) => self.modal = Some(m),
        }
    }

    // ------------------------------------------------------------- the box

    fn ask(&mut self, d: Dialog) {
        let ui = &self.ui;
        // The text of the field, and how much of it is selected (bytes).
        let mut field: Option<(String, usize)> = None;
        let (title, text, yes, no) = match &d {
            Dialog::Rename(path) => {
                let name = display_name(path);
                let stem = if path.is_dir() { name.len() } else { Path::new(&name).file_stem().map_or(name.len(), |s| s.to_string_lossy().len()) };
                field = Some((name.clone(), stem));
                (tr("Rename"), trf("New name for \u{201c}{}\u{201d}:", &[&name]), tr("Rename"), tr("Cancel"))
            }
            Dialog::NewFolder(dir) => {
                let name = tr("New Folder").to_string();
                field = Some((name.clone(), name.len()));
                (tr("Create New Folder"), trf("Create new folder in {}:", &[&dir.display()]), "OK", tr("Cancel"))
            }
            Dialog::Delete(paths) => {
                let mut text = trf("Permanently delete {} item(s)? This cannot be undone.", &[&paths.len()]);
                for p in paths.iter().take(6) {
                    text += &format!("\n  • {}", display_name(p));
                }
                if paths.len() > 6 {
                    text += &format!("\n{}", trf("  … and {} more", &[&(paths.len() - 6)]));
                }
                (tr("Delete Permanently"), text, tr("Delete"), tr("Cancel"))
            }
            Dialog::Shell(true) => (
                tr("Use Delfin as Windows Shell"),
                [
                    tr("Delfin will replace explorer.exe for your user account: a panel with the launcher and your windows, the desktop, and Delfin as the folder window."),
                    tr("It takes effect after you sign out and sign back in. No admin rights needed."),
                    tr("To go back: Launcher → Back to Explorer. In an emergency: Ctrl+Alt+Del → Task Manager → Run new task → explorer.exe, then run delfin.exe --uninstall-shell."),
                ]
                .join("\n\n"),
                tr("Use Delfin as shell"),
                tr("Cancel"),
            ),
            Dialog::Shell(false) => (
                tr("Restore Windows Explorer"),
                tr("Windows Explorer will be your shell again after you sign out and back in.").to_string(),
                tr("Restore Explorer"),
                tr("Cancel"),
            ),
            Dialog::About => (tr("About Delfin"), format!("Delfin {}\n{}", crate::update::CURRENT, tr("The COSMIC desktop and a file manager for Windows.")), tr("Close"), ""),
        };
        ui.set_box_title(title.into());
        ui.set_box_text(text.into());
        ui.set_box_yes(yes.into());
        ui.set_box_no(no.into());
        ui.set_box_danger(matches!(d, Dialog::Delete(_)));
        ui.set_box_has_field(field.is_some());
        if let Some((text, select)) = field {
            ui.set_box_field(text.into());
            ui.invoke_focus_box(select as i32);
        }
        self.dialog = Some(d);
    }

    fn answered(&mut self, yes: bool) {
        self.ui.set_box_title("".into());
        self.ui.invoke_focus_files();
        let Some(d) = self.dialog.take().filter(|_| yes) else { return };
        let name = self.ui.get_box_field().trim().to_string();
        match d {
            Dialog::Rename(path) => {
                let new = path.with_file_name(&name);
                if !valid_name(&name) {
                    return self.err(tr("Invalid name"));
                }
                if new == path {
                    return;
                }
                let only_case = new.to_string_lossy().to_lowercase() == path.to_string_lossy().to_lowercase();
                if new.exists() && !only_case {
                    return self.err(tr("An item with that name already exists"));
                }
                match std::fs::rename(&path, &new) {
                    Ok(()) => {
                        crate::undo::note(crate::undo::Done::Moved(vec![(path.clone(), new.clone())]));
                        self.reload_all();
                        self.with_pane(|p, _| p.select_when_loaded(&new));
                    }
                    Err(e) => self.err(trf("Rename failed: {}", &[&e])),
                }
            }
            Dialog::NewFolder(dir) => {
                if !valid_name(&name) {
                    return self.err(tr("Invalid name"));
                }
                let target = dir.join(&name);
                match std::fs::create_dir(&target) {
                    Ok(()) => {
                        crate::undo::note(crate::undo::Done::Made(vec![target.clone()]));
                        self.reload_all();
                        self.with_pane(|p, _| p.select_when_loaded(&target));
                    }
                    Err(e) => self.err(trf("Cannot create folder: {}", &[&e])),
                }
            }
            Dialog::Delete(paths) => self.spawn(move || fsops::delete_permanently(&paths)),
            Dialog::Shell(install) => {
                match if install { platform::install_shell() } else { platform::uninstall_shell() } {
                    Ok(_) if install => self.info(tr("Delfin set as shell. Sign out and back in.")),
                    Ok(_) => self.info(tr("Explorer restored.")),
                    Err(e) => self.err(e),
                }
            }
            Dialog::About => {}
        }
    }

    // ------------------------------------------------------------- keyboard

    /// A key went down. `anywhere`: before a text field gets it, so only keys
    /// that mean the same while typing. True when it was used.
    fn key(&mut self, text: &str, ctrl: bool, shift: bool, alt: bool, anywhere: bool) -> bool {
        let Some(c) = text.chars().next() else { return false };
        let is = |k: Key| c == char::from(k);
        let letter = |l: char| ctrl && !alt && c.to_lowercase().eq([l]);
        if anywhere {
            if is(Key::F3) {
                self.toggle_split();
            } else if is(Key::F9) {
                self.apply(Action::TogglePlaces);
            } else if is(Key::F11) {
                self.apply(Action::ToggleInfo);
            } else if letter('t') {
                self.new_tab(self.pane().cwd.clone());
            } else if letter('w') {
                self.close_tab(self.cur);
            } else if ctrl && is(Key::PageDown) {
                self.cur = (self.cur + 1) % self.tabs.len();
            } else if ctrl && is(Key::PageUp) {
                self.cur = (self.cur + self.tabs.len() - 1) % self.tabs.len();
            } else if letter('l') {
                self.edit_location();
            } else if letter('f') {
                self.ui.invoke_focus_filter();
            } else {
                return false;
            }
            return true;
        }

        let cwd = self.pane().cwd.clone();
        if alt {
            if is(Key::LeftArrow) {
                self.with_pane(|p, c| p.back(c));
            } else if is(Key::RightArrow) {
                self.with_pane(|p, c| p.forward(c));
            } else if is(Key::UpArrow) {
                self.with_pane(|p, c| p.up(c));
            } else if is(Key::Home) {
                self.go_home();
            } else if is(Key::Return) {
                if let Some(p) = self.pane().selected_paths().into_iter().next() {
                    self.apply(Action::Props(p));
                }
            } else {
                return false;
            }
            return true;
        }
        if ctrl {
            let a = match c.to_ascii_lowercase() {
                'n' if shift => Action::NewFolder,
                'h' => Action::ToggleHidden,
                'a' => Action::SelectAll,
                'c' => Action::Copy,
                'x' => Action::Cut,
                'v' => Action::Paste,
                'd' => Action::Duplicate,
                'z' if !shift => Action::Undo,
                '1' => Action::View(ViewMode::Icons),
                '2' => Action::View(ViewMode::Compact),
                '3' => Action::View(ViewMode::Details),
                _ => return false,
            };
            self.apply(a);
            return true;
        }

        let grid = self.grid(self.tabs[self.cur].active);
        let per_row = grid.cols as i64;
        let page = per_row * ((self.area(self.tabs[self.cur].active)[3] / grid.row_h()) as i64).max(1);
        let all = i64::MAX / 4;
        let step = if is(Key::LeftArrow) {
            Some(-1)
        } else if is(Key::RightArrow) {
            Some(1)
        } else if is(Key::UpArrow) {
            Some(-per_row)
        } else if is(Key::DownArrow) {
            Some(per_row)
        } else if is(Key::PageUp) {
            Some(-page)
        } else if is(Key::PageDown) {
            Some(page)
        } else if is(Key::Home) {
            Some(-all)
        } else if is(Key::End) {
            Some(all)
        } else {
            None
        };
        if let Some(step) = step {
            self.with_pane(|p, _| p.move_cursor(step, shift));
        } else if is(Key::Backspace) {
            self.with_pane(|p, c| p.up(c));
        } else if is(Key::F5) {
            self.apply(Action::Refresh);
        } else if is(Key::F2) {
            self.apply(Action::Rename);
        } else if is(Key::F4) {
            self.apply(Action::Terminal(cwd));
        } else if is(Key::F10) && shift {
            self.modal = Some(if self.pane().selected.is_empty() { Modal::NativeBackground(cwd) } else { Modal::Native });
        } else if is(Key::Menu) {
            self.modal = Some(if self.pane().selected.is_empty() { Modal::BackgroundMenu } else { Modal::ItemMenu });
        } else if is(Key::Delete) {
            self.apply(if shift { Action::Delete } else { Action::Trash });
        } else if is(Key::Return) {
            self.apply(Action::OpenSelected);
        } else if is(Key::Escape) {
            self.with_pane(|p, c| {
                if !p.filter.is_empty() {
                    p.filter.clear();
                    p.refilter(c);
                }
                p.selected.clear();
            });
        } else if !c.is_control() && !('\u{e000}'..='\u{f8ff}').contains(&c) {
            // Letters jump to the file that starts with them.
            if self.typed_at.is_none_or(|t| t.elapsed() > Duration::from_millis(1000)) {
                self.typed.clear();
                if c == ' ' {
                    return false;
                }
            }
            self.typed_at = Some(Instant::now());
            self.typed += &text.to_lowercase();
            let typed = self.typed.clone();
            self.with_pane(|p, _| p.type_ahead(&typed));
        } else {
            return false;
        }
        true
    }

    fn edit_location(&mut self) {
        self.ui.set_location(self.pane().cwd.display().to_string().into());
        self.ui.invoke_focus_location();
    }

    fn go_home(&mut self) {
        if let Some(h) = dirs::home_dir() {
            self.navigate(h);
        }
    }

    // ------------------------------------------------------------- mouse

    fn area(&self, pane: usize) -> [f32; 4] {
        self.areas[pane.min(1)]
    }

    fn grid(&self, pane: usize) -> Grid {
        let mut g = Grid::new(self.cfg.view, self.cfg.icon_size, self.area(pane)[2]);
        g.cell_h += crate::config::AIR[self.cfg.density as usize];
        g
    }

    /// The mouse over folder view `i`: `what` and `button` as in `ui/files.slint`.
    fn mouse(&mut self, i: usize, what: i32, button: i32, x: f32, y: f32, ctrl: bool, shift: bool) {
        if i >= self.tabs[self.cur].panes.len() {
            return;
        }
        let grid = self.grid(i);
        let [_, _, w, h] = self.area(i);
        let p = &mut self.tabs[self.cur].panes[i];
        let inside = x >= 0.0 && y >= 0.0 && x < w && y < h;
        let under = if inside { grid.at(x, y + p.scroll, p.visible.len()) } else { None };
        match (what, button) {
            // Away from the list.
            (3, _) => p.hover = None,
            (2, _) => {
                p.hover = under;
                let Some(press) = self.press.as_ref().filter(|q| q.pane == i) else { return };
                if (x - press.at.0).abs() < 6.0 && (y - press.at.1).abs() < 6.0 {
                    return;
                }
                // Dragging an item: Windows' drag and drop, so it can go anywhere.
                let item = press.item;
                self.press = None;
                self.last_click = None;
                let p = &mut self.tabs[self.cur].panes[i];
                if item < p.visible.len() && !p.is_selected(item) {
                    p.select_only(item);
                }
                let paths = p.selected_paths();
                if !paths.is_empty() {
                    self.modal = Some(Modal::DragOut(paths));
                }
            }
            (0, 3) => p.back(&self.cfg),
            (0, 4) => p.forward(&self.cfg),
            (0, _) => {
                self.tabs[self.cur].active = i;
                let p = &mut self.tabs[self.cur].panes[i];
                let Some(vi) = under else {
                    if button <= 1 {
                        p.selected.clear();
                        p.anchor = None;
                        self.last_click = None;
                    }
                    return;
                };
                let (path, is_dir) = (p.ent(vi).path.clone(), p.ent(vi).is_dir);
                match button {
                    0 => {
                        let twice = Duration::from_millis(unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u64);
                        let again = self.last_click.take().is_some_and(|(t, pane, last)| t.elapsed() < twice && pane == i && last == path);
                        if again && !ctrl && !shift {
                            self.press = None;
                            return self.open(path, is_dir);
                        }
                        let selected = p.is_selected(vi);
                        let later = selected && !ctrl && !shift;
                        if !later {
                            p.click_select(vi, ctrl, shift);
                        }
                        self.last_click = Some((Instant::now(), i, path));
                        self.press = Some(Press { pane: i, item: vi, at: (x, y), select_on_release: later });
                    }
                    1 => {
                        if !p.is_selected(vi) {
                            p.select_only(vi);
                        }
                    }
                    2 if is_dir => self.new_tab(path),
                    _ => {}
                }
            }
            // The menu opens when the button is up: it would take the release, and
            // the window would think the button is still down.
            (1, 1) if inside => {
                self.modal = Some(match (under, shift) {
                    (Some(_), false) => Modal::ItemMenu,
                    // Shift + right-click: Explorer's full menu at once (as on Windows 11).
                    (Some(_), true) => Modal::Native,
                    (None, false) => Modal::BackgroundMenu,
                    (None, true) => Modal::NativeBackground(p.cwd.clone()),
                });
            }
            (1, 0) => {
                if let Some(press) = self.press.take() {
                    let p = &mut self.tabs[self.cur].panes[i];
                    if press.select_on_release && press.pane == i && press.item < p.visible.len() {
                        p.select_only(press.item);
                    }
                    // (Ctrl and Shift only choose, as ever.)
                    if self.cfg.one_click && !ctrl && !shift && press.pane == i && press.item < p.visible.len() {
                        let (path, is_dir) = (p.ent(press.item).path.clone(), p.ent(press.item).is_dir);
                        self.last_click = None;
                        return self.open(path, is_dir);
                    }
                }
            }
            _ => {}
        }
    }

    fn wheel(&mut self, i: usize, delta: f32, ctrl: bool) {
        if ctrl {
            let step = if delta > 0.0 { 1.1 } else { 1.0 / 1.1 };
            self.cfg.icon_size = (self.cfg.icon_size * step).clamp(24.0, 160.0);
        } else if let Some(p) = self.tabs[self.cur].panes.get_mut(i) {
            p.scroll -= delta;
        }
    }

    // ------------------------------------------------------------- menus

    /// The right-click menu of a file or folder (or of the whole selection).
    fn item_menu(&self) -> Vec<Entry<Action>> {
        let p = self.pane();
        let sel = p.selection();
        let Some((path, is_dir)) = sel.first().cloned() else { return Vec::new() };
        let one = sel.len() == 1;
        if self.in_archive() {
            let mut v = vec![item(tr("Open"), "Enter", Action::OpenSelected)];
            if is_dir && one {
                v.push(item(tr("Open in New Tab"), tr("Middle click"), Action::NewTab(path.clone())));
            }
            v.push(Entry::Line);
            v.push(item(tr("Copy"), "Ctrl+C", Action::Copy));
            v.push(item(tr("Extract the selected"), "", Action::Extract(false)));
            v.push(Entry::Line);
            v.push(item(tr("Copy Name"), "", Action::CopyName));
            return v;
        }
        let lately = crate::recent::is_root(&p.cwd);
        let ext = if is_dir { String::new() } else { path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() };
        let mut v = vec![item(tr("Open"), "Enter", Action::OpenSelected)];
        if is_dir && one {
            v.push(item(tr("Open in New Tab"), tr("Middle click"), Action::NewTab(path.clone())));
            v.push(item(tr("Open in New Window"), "", Action::NewWindow(path.clone())));
            v.push(item(tr("Open Terminal Here"), "", Action::Terminal(path.clone())));
        }
        if lately && one {
            v.push(item(tr("Open file location"), "", Action::Location(path.clone())));
        }
        if !is_dir && one {
            v.push(item(tr("Open With…"), "", Action::OpenWith(path.clone())));
            if shellops::can_run_as_admin(&ext) {
                v.push(item(tr("Run as administrator"), "", Action::RunAsAdmin(path.clone())));
            }
            if shellops::is_text(&ext) {
                v.push(item(tr("Edit as text"), "", Action::EditText(path.clone())));
            }
            if shellops::can_be_wallpaper(&ext) {
                v.push(item(tr("Set as Wallpaper"), "", Action::Wallpaper(path.clone())));
            }
        }
        if lately {
            v.push(Entry::Line);
            v.push(item(tr("Take off this list"), "", Action::Forget));
            v.push(Entry::Line);
            v.push(item(tr("Copy"), "Ctrl+C", Action::Copy));
            v.push(Entry::Sub(tr("Copy to Clipboard").into(), vec![item(tr("Copy Location"), "", Action::CopyPath), item(tr("Copy Name"), "", Action::CopyName)]));
            if one {
                v.push(Entry::Line);
                v.push(item(tr("Properties"), "Alt+Enter", Action::Props(path)));
            }
            return v;
        }
        v.push(Entry::Line);
        v.push(item(tr("Cut"), "Ctrl+X", Action::Cut));
        v.push(item(tr("Copy"), "Ctrl+C", Action::Copy));
        if is_dir && one && (self.can_paste()) {
            v.push(item(tr("Paste Into Folder"), "", Action::PasteInto(path.clone())));
        }
        v.push(item(tr("Copy to…"), "", Action::SendTo(false)));
        v.push(item(tr("Move to…"), "", Action::SendTo(true)));
        v.push(item(tr("Duplicate"), "Ctrl+D", Action::Duplicate));
        v.push(Entry::Sub(tr("Copy to Clipboard").into(), vec![item(tr("Copy Location"), "", Action::CopyPath), item(tr("Copy Name"), "", Action::CopyName)]));

        // Archives: unpack them, pack anything.
        use crate::archive;
        let seven = archive::seven_zip().is_some();
        v.push(Entry::Line);
        if archive::is_archive(&path) {
            v.push(item(tr("Extract Here"), "", Action::Extract(true)));
            v.push(item(&trf("Extract to \"{}\\\"", &[&archive::base_name(&path)]), "", Action::Extract(false)));
            if seven {
                v.push(item(tr("Open in 7-Zip"), "", Action::OpenIn7Zip(path.clone())));
            }
        }
        let paths: Vec<PathBuf> = sel.iter().map(|s| s.0.clone()).collect();
        let pack = archive::pack_name(&paths);
        v.push(item(&trf("Add to \"{}\"", &[&format!("{pack}.zip")]), "", Action::Compress("zip")));
        if seven {
            v.push(item(&trf("Add to \"{}\"", &[&format!("{pack}.7z")]), "", Action::Compress("7z")));
        }

        v.push(Entry::Line);
        if one {
            v.push(item(tr("Rename…"), "F2", Action::Rename));
        }
        v.push(item(tr("Move to Trash"), "Del", Action::Trash));
        v.push(item(tr("Delete"), "Shift+Del", Action::Delete));
        v.push(Entry::Line);
        v.push(Entry::Sub(
            tr("Create Shortcut").into(),
            vec![item(tr("On the Desktop"), "", Action::Shortcut(true)), item(tr("Here"), "", Action::Shortcut(false))],
        ));
        if is_dir && one {
            v.push(item(tr("Add to Places"), "", Action::AddPlace(path.clone())));
        }
        if !is_dir && one {
            v.push(Entry::Sub(tr("Checksum").into(), crate::undo::KINDS.iter().map(|k| item(k, "", Action::Checksum(path.clone(), k))).collect()));
        }
        if one && ["exe", "lnk", "url", "appref-ms"].contains(&ext.as_str()) {
            // Programs and shortcuts can go on the Delfin panel.
            let pinned = crate::shell::pins::is_pinned(&path);
            v.push(item(if pinned { tr("Remove from the dock") } else { tr("Add to the dock") }, "", Action::Pin(path.clone(), !pinned)));
        }
        if !self.cfg.info_panel {
            v.push(item(tr("Information Panel"), "F11", Action::ToggleInfo));
        }
        if one {
            v.push(item(tr("Properties"), "Alt+Enter", Action::Props(path)));
        }
        v.push(Entry::Line);
        v.push(item(tr("Show more options"), "Shift+F10", Action::Modal(Modal::Native)));
        v
    }

    fn sort_entries(&self) -> Vec<Entry<Action>> {
        let (by, asc) = (self.cfg.sort, self.cfg.sort_asc);
        let mut v: Vec<Entry<Action>> = SORTS.iter().map(|&(k, name)| check(tr(name), "", by == k, Action::Sort(k, asc))).collect();
        v.push(Entry::Line);
        v.push(check(tr("Ascending"), "", asc, Action::Sort(by, true)));
        v.push(check(tr("Descending"), "", !asc, Action::Sort(by, false)));
        v
    }

    /// The right-click menu of the folder itself (empty space between the items).
    fn background_menu(&self) -> Vec<Entry<Action>> {
        let cwd = self.pane().cwd.clone();
        let paste = match item(tr("Paste"), "Ctrl+V", Action::Paste) {
            Entry::Item { text, act, checked, .. } => Entry::Item { text, act, checked, enabled: self.can_paste() },
            e => e,
        };
        let views = VIEWS.iter().map(|&(m, name)| check(tr(name), "", self.cfg.view == m, Action::View(m))).collect();
        if crate::recent::is_root(&cwd) {
            return vec![
                Entry::Sub(tr("View Mode").into(), views),
                item(tr("Refresh"), "F5", Action::Refresh),
                Entry::Line,
                item(tr("Empty this list"), "", Action::ForgetAll),
                item(tr("Don't show recent files"), "", Action::ToggleRecent),
            ];
        }
        if self.in_archive() {
            return vec![
                item(tr("Extract everything"), "", Action::Extract(true)),
                Entry::Line,
                Entry::Sub(tr("View Mode").into(), views),
                Entry::Sub(tr("Sort By").into(), self.sort_entries()),
                Entry::Line,
                item(tr("Select All"), "Ctrl+A", Action::SelectAll),
                item(tr("Refresh"), "F5", Action::Refresh),
            ];
        }
        vec![
            Entry::Sub(tr("Create New").into(), vec![item(tr("Folder…"), "Ctrl+Shift+N", Action::NewFolder), item(tr("Text Document"), "", Action::NewTextFile)]),
            paste,
            self.undo_entry(),
            Entry::Line,
            Entry::Sub(tr("View Mode").into(), views),
            Entry::Sub(tr("Sort By").into(), self.sort_entries()),
            check(tr("Show Hidden Files"), "Ctrl+H", self.cfg.show_hidden, Action::ToggleHidden),
            Entry::Line,
            item(tr("Open Terminal Here"), "F4", Action::Terminal(cwd.clone())),
            item(tr("Open in New Window"), "", Action::NewWindow(cwd.clone())),
            item(tr("Copy Location"), "", Action::CopyPath),
            item(tr("Add to Places"), "", Action::AddPlace(cwd.clone())),
            Entry::Line,
            item(tr("Select All"), "Ctrl+A", Action::SelectAll),
            item(tr("Refresh"), "F5", Action::Refresh),
            item(tr("Properties"), "", Action::Props(cwd.clone())),
            item(tr("Show more options"), "", Action::Modal(Modal::NativeBackground(cwd))),
        ]
    }

    fn undo_entry(&self) -> Entry<Action> {
        let next = crate::undo::next();
        let text = next.clone().unwrap_or_else(|| tr("Undo").to_string());
        match item(&text, "Ctrl+Z", Action::Undo) {
            Entry::Item { text, act, checked, .. } => Entry::Item { text, act, checked, enabled: next.is_some() },
            e => e,
        }
    }

    fn main_menu(&self) -> Vec<Entry<Action>> {
        let cwd = self.pane().cwd.clone();
        let handler = platform::folder_handler_set();
        let installed = platform::shell_installed();
        let shell = if installed { tr("Restore Windows Explorer as shell…") } else { tr("Use Delfin as Windows shell…") };
        vec![
            item(tr("New Tab"), "Ctrl+T", Action::NewTab(cwd.clone())),
            item(tr("New Folder…"), "Ctrl+Shift+N", Action::NewFolder),
            item(tr("Open Terminal Here"), "F4", Action::Terminal(cwd.clone())),
            item(tr("Add Folder to Places"), "", Action::AddPlace(cwd)),
            item(tr("Refresh"), "F5", Action::Refresh),
            self.undo_entry(),
            Entry::Line,
            check(tr("One click opens"), "", self.cfg.one_click, Action::OneClick),
            check(tr("Show Hidden Files"), "Ctrl+H", self.cfg.show_hidden, Action::ToggleHidden),
            check(tr("Folders first"), "", self.cfg.folders_first, Action::ToggleFoldersFirst),
            check(tr("Places panel"), "F9", self.cfg.places_panel, Action::TogglePlaces),
            check(tr("Information Panel"), "F11", self.cfg.info_panel, Action::ToggleInfo),
            check(tr("Recent files"), "", self.cfg.recent, Action::ToggleRecent),
            Entry::Sub(tr("Sort By").into(), self.sort_entries()),
            Entry::Line,
            check(tr("Open folders in Delfin by default"), "", handler, Action::FolderHandler(!handler)),
            item(shell, "", Action::ShellDialog(!installed)),
            Entry::Line,
            item(tr("About Delfin"), "", Action::About),
        ]
    }

    fn place_menu(&self, i: usize) -> Vec<Entry<Action>> {
        match self.places.get(i) {
            Some(Place::Folder(p, own)) => {
                let mut v = vec![item(tr("Open in New Tab"), tr("Middle click"), Action::NewTab(p.clone()))];
                if *own {
                    v.push(item(tr("Remove from Places"), "", Action::RemovePlace(p.clone())));
                }
                v
            }
            Some(Place::Computer) => vec![item(tr("Properties"), "", Action::PcProperties)],
            Some(Place::Recent) => vec![item(tr("Empty this list"), "", Action::ForgetAll), item(tr("Don't show recent files"), "", Action::ToggleRecent)],
            _ => Vec::new(),
        }
    }

    fn place_clicked(&mut self, i: usize, button: i32) {
        match (self.places.get(i), button) {
            (Some(Place::Section) | None, _) => {}
            (_, 1) => self.modal = Some(Modal::PlaceMenu(i)),
            (Some(Place::Folder(p, _)), 2) => self.new_tab(p.clone()),
            (Some(Place::Folder(p, _)), _) => self.navigate(p.clone()),
            (Some(Place::Recent), 2) => self.new_tab(PathBuf::from(crate::recent::ROOT)),
            (Some(Place::Recent), _) => self.navigate(PathBuf::from(crate::recent::ROOT)),
            (Some(Place::Computer), 2) => self.new_tab(PathBuf::from(crate::device::ROOT)),
            (Some(Place::Computer), _) => self.navigate(PathBuf::from(crate::device::ROOT)),
        }
    }

    // ------------------------------------------------------------- showing

    /// Something goes on that is looked at often.
    fn busy(&self) -> bool {
        self.jobs > 0 || self.cfg != self.saved_cfg || !self.dnd_ready || self.tabs[self.cur].panes.iter().any(|p| p.loading.is_some())
    }

    /// Every 60 ms (four times a second while nothing goes on): what finished on other threads, and what runs out with time.
    /// True when something to show changed.
    fn tick(&mut self) -> bool {
        let mut changed = self.icons.poll();
        // Other icons or another accent colour, chosen in Settings meanwhile.
        if self.look_at.elapsed() >= Duration::from_secs(1) {
            self.look_at = Instant::now();
            let time = crate::frost::config_time();
            if std::mem::replace(&mut self.look_time, time) != time {
                let c = Config::load();
                if (c.icons, c.accent_colour()) != (self.icons.set, self.icons.accent) {
                    self.icons = Icons::new(c.icons, c.accent_colour());
                    (self.cfg.icons, self.cfg.accent, self.cfg.own, self.cfg.dark) = (c.icons, c.accent, c.own, c.dark);
                    changed = true;
                }
            }
        }
        match self.previews.poll() {
            Some(preview::Inside::Text(t)) => self.ui.set_info_text(t.into()),
            Some(preview::Inside::Picture(w, h, px)) => {
                if let Some(i) = crate::slint_shell::image_from_rgba(w, h, &px) {
                    self.ui.set_info_picture(i);
                    self.ui.set_info_has_picture(true);
                }
            }
            _ => {}
        }
        // A drive or a phone was plugged in or taken away.
        let mut plugged = false;
        while let Ok(devices) = self.plug_rx.try_recv() {
            self.devices = devices;
            plugged = true;
        }
        if plugged {
            self.drives = platform::drives();
            for t in &mut self.tabs {
                for p in &mut t.panes {
                    if crate::device::is_root(&p.cwd) {
                        p.reload(&self.cfg);
                    }
                }
            }
            changed = true;
        }
        for p in &mut self.tabs[self.cur].panes {
            changed |= p.poll(&self.cfg);
            // "Loading…" comes a moment after the folder was opened.
            changed |= p.loading.is_some();
        }
        let mut done = false;
        while let Ok(r) = self.rx.try_recv() {
            self.jobs = self.jobs.saturating_sub(1);
            done = true;
            match r {
                Ok(m) => self.info(m),
                Err(e) => self.err(e),
            }
        }
        if done {
            self.reload_all();
            self.drives = platform::drives();
        }
        if self.jobs == 0 {
            if fsops::progress::now().is_some() {
                fsops::progress::clear();
                changed = true;
            }
            self.speed = None;
            self.speed_at = None;
        } else if let Some((bytes, ..)) = fsops::progress::now() {
            // The bar moves about three times a second; the speed is over the last second.
            if self.shown_at.elapsed() >= Duration::from_millis(300) {
                self.shown_at = Instant::now();
                changed = true;
            }
            match self.speed_at {
                Some((at, then)) if at.elapsed() >= Duration::from_secs(1) => {
                    self.speed = fsops::progress::in_bytes().then(|| (bytes.saturating_sub(then) as f64 / at.elapsed().as_secs_f64()) as u64);
                    self.speed_at = Some((Instant::now(), bytes));
                }
                None => self.speed_at = Some((Instant::now(), bytes)),
                _ => {}
            }
        }
        if !self.dnd_ready {
            self.dnd_ready = dragdrop::register();
        }
        if dragdrop::take_dropped() {
            self.reload_all();
            self.reload_later = Some(Instant::now());
            done = true;
        }
        if self.reload_later.is_some_and(|t| t.elapsed() > Duration::from_millis(1500)) {
            self.reload_later = None;
            self.reload_all();
            done = true;
        }
        if self.toast.as_ref().is_some_and(|(_, t, _)| t.elapsed() > Duration::from_secs(5)) {
            self.toast = None;
            changed = true;
        }
        // "Cut" items stay dimmed only while they are still on the clipboard.
        if self.clip.is_some() && !shellops::has_files() {
            self.clip = None;
            changed = true;
        }
        // Saved when it has settled (the zoom slider gives many values).
        if self.cfg != self.saved_cfg && self.cfg == self.last_cfg {
            self.cfg.save_view();
            self.saved_cfg = self.cfg.clone();
        }
        self.last_cfg = self.cfg.clone();
        changed || done
    }

    /// Show everything as it is now. Lists change in place, and only where
    /// something differs, so this can be called after every event.
    fn refresh(&mut self) {
        use crate::ui::sync_rows;
        let ui = self.ui.clone_strong();
        let cwd = self.pane().cwd.clone();
        ui.set_window_title(format!("{} — Delfin", display_name(&cwd)).into());
        ui.set_can_back(self.pane().can_back());
        ui.set_can_forward(self.pane().can_forward());
        ui.set_can_up(cwd.parent().is_some());
        if ui.get_filter().as_str() != self.pane().filter {
            ui.set_filter(self.pane().filter.as_str().into());
        }
        ui.set_view(VIEWS.iter().position(|v| v.0 == self.cfg.view).unwrap_or(0) as i32);
        ui.set_split(self.tabs[self.cur].panes.len() > 1);
        ui.set_zoom(self.cfg.icon_size);
        ui.set_show_places(self.cfg.places_panel);

        let (names, paths): (Vec<String>, Vec<PathBuf>) = fitting_crumbs(crumbs(&cwd), self.location_width).into_iter().unzip();
        self.crumbs = paths;
        sync_rows(&self.m_crumbs, names.into_iter().map(SharedString::from).collect());

        sync_rows(&self.m_tabs, self.tabs.iter().map(|t| SharedString::from(display_name(&t.panes[t.active].cwd))).collect());
        ui.set_tab(self.cur as i32);

        self.show_places(&cwd);
        self.show_panes();
        self.show_info();
        self.show_status();
    }

    fn show_places(&mut self, cwd: &Path) {
        let mut rows: Vec<(Place, PlaceRow)> = Vec::new();
        let section = |name: &'static str| (Place::Section, PlaceRow { section: true, label: tr(name).into(), ..Default::default() });
        let icons = &self.icons;
        let folder = |name: &str, p: &PathBuf, own: bool| {
            (Place::Folder(p.clone(), own), PlaceRow { label: name.into(), icon: icons.folder(p), active: p == cwd, ..Default::default() })
        };
        rows.push(section("Places"));
        if self.cfg.recent {
            rows.push((Place::Recent, PlaceRow { label: tr("Recent").into(), icon: Icons::recent(), active: crate::recent::is_root(cwd), ..Default::default() }));
        }
        rows.extend(self.known_places.iter().map(|(name, p)| folder(name, p, false)));
        rows.extend(self.cfg.places.iter().map(|p| folder(&display_name(p), p, true)));
        rows.push(section("Devices"));
        rows.push((Place::Computer, PlaceRow { label: tr("This PC").into(), icon: Icons::computer(), ..Default::default() }));
        for d in &self.drives {
            let row = PlaceRow {
                label: d.label.as_str().into(),
                icon: Icons::drive(),
                active: d.root == cwd,
                has_bar: d.total > 0,
                used: if d.total > 0 { 1.0 - d.free as f32 / d.total as f32 } else { 0.0 },
                ..Default::default()
            };
            rows.push((Place::Folder(d.root.clone(), false), row));
        }
        // Phones and the like (no drive letter).
        for (name, path) in &self.devices {
            let row = PlaceRow { label: name.as_str().into(), icon: Icons::drive(), active: cwd.starts_with(path), ..Default::default() };
            rows.push((Place::Folder(path.clone(), false), row));
        }
        let (places, rows): (Vec<Place>, Vec<PlaceRow>) = rows.into_iter().unzip();
        self.places = places;
        crate::ui::sync_rows(&self.m_places, rows);
    }

    fn show_panes(&mut self) {
        let scale = self.ui.window().scale_factor();
        let areas = self.areas;
        let (view, icon_size) = (self.cfg.view, self.cfg.icon_size);
        let tab = &mut self.tabs[self.cur];
        let split = tab.panes.len() > 1;
        let mut zones: Vec<([f32; 4], PathBuf, bool)> = Vec::new();
        let mut rows = Vec::new();
        for (i, p) in tab.panes.iter_mut().enumerate() {
            let [left, top, w, h] = areas[i.min(1)];
            let grid = Grid::new(view, icon_size, w);
            p.settle_scroll(&grid, h);
            let n = p.visible.len();
            // "This PC": drives and devices.
            let on_pc = crate::device::is_root(&p.cwd);
            if !crate::recent::is_root(&p.cwd) {
                zones.push(([left, top, left + w, top + h], p.cwd.clone(), false));
            }
            let mut items = Vec::new();
            for vi in grid.visible(p.scroll, h, n) {
                let e = p.ent(vi);
                let (x, y) = grid.place(vi);
                let y = y - p.scroll;
                zones.push(([left + x, (top + y).max(top), left + x + grid.cell_w, (top + y + grid.cell_h).min(top + h)], e.path.clone(), true));
                let details = view == ViewMode::Details;
                let cut = self.clip.as_ref().is_some_and(|c| c.cut && c.paths.contains(&e.path));
                items.push(FileItem {
                    x,
                    y,
                    w: grid.cell_w,
                    h: grid.cell_h,
                    // (A drive says how much room it has: under its name, or where sizes are.)
                    name: if details || e.note.is_empty() { e.name.as_str().into() } else { format!("{}\n{}", e.name, e.note).into() },
                    size: if details && (!e.is_dir || on_pc && e.size > 0) { fsops::fmt_size(e.size).into() } else { "".into() },
                    modified: if details { fsops::fmt_time(e.modified).into() } else { "".into() },
                    // (A drive says there how much room it has.)
                    r#type: if details && !e.note.is_empty() {
                        e.note.as_str().into()
                    } else if details {
                        filetypes::type_name(&e.ext, e.is_dir).into()
                    } else {
                        "".into()
                    },
                    icon: if on_pc { Icons::drive() } else { self.icons.of(&e.path, e.is_dir, &e.ext, grid.icon) },
                    selected: p.selected.contains(&e.path),
                    hovered: p.hover == Some(vi),
                    dim: e.hidden || cut,
                    stripe: details && vi % 2 == 1,
                });
            }
            crate::ui::sync_rows(&p.items, items);
            let note = if n > 0 {
                ""
            } else if let Some(since) = p.loading {
                // A slow folder: say so, but not for the blink of an eye.
                if since.elapsed() > Duration::from_millis(120) {
                    tr("Loading…")
                } else {
                    ""
                }
            } else if p.filter.is_empty() {
                if crate::recent::is_root(&p.cwd) { tr("No files were opened lately") } else { tr("Folder is empty") }
            } else {
                tr("No items match the filter")
            };
            rows.push(PaneData {
                items: ModelRc::from(p.items.clone()),
                icon_size: grid.icon,
                view: VIEWS.iter().position(|v| v.0 == view).unwrap_or(0) as i32,
                scroll: p.scroll,
                content_height: grid.height(n),
                note: note.into(),
                error: p.error.as_ref().map(|e| trf("Cannot open this folder:\n{}", &[e])).unwrap_or_default().into(),
                highlighted: split && i == tab.active,
                name_width: grid.name_w,
                sort: SORTS.iter().position(|s| s.0 == self.cfg.sort).unwrap_or(0) as i32,
                ascending: self.cfg.sort_asc,
            });
        }
        crate::ui::sync_rows(&self.m_panes, rows);
        dragdrop::set_zones(scale, zones);
    }

    fn show_info(&mut self) {
        self.ui.set_show_info(self.cfg.info_panel);
        if !self.cfg.info_panel {
            return;
        }
        let t = &self.tabs[self.cur];
        let p = &t.panes[t.active];
        let sel: Vec<&fsops::Entry> = p.visible.iter().map(|&i| &p.entries[i]).filter(|e| p.selected.contains(&e.path)).collect();
        // What is in it: read on another thread, taken in `tick`.
        let one = match sel.as_slice() {
            [e] if !e.is_dir && !crate::device::is_device(&e.path) && e.path.exists() => Some(e.path.clone()),
            _ => None,
        };
        if self.previews.ask(one) {
            self.ui.set_info_text("".into());
            self.ui.set_info_has_picture(false);
        }
        let mut rows: Vec<(&str, String)> = Vec::new();
        let (icon, title) = match sel.as_slice() {
            [] => {
                let nd = p.visible.iter().filter(|&&i| p.entries[i].is_dir).count();
                rows.push((tr("Type"), tr("Folder").into()));
                rows.push((tr("Contents"), trf("{} folders, {} files", &[&nd, &(p.visible.len() - nd)])));
                if !crate::recent::is_root(&p.cwd) {
                    rows.push((tr("Location"), p.cwd.display().to_string()));
                }
                (self.icons.folder(&p.cwd), display_name(&p.cwd))
            }
            [e] => {
                rows.push((tr("Type"), filetypes::type_name(&e.ext, e.is_dir)));
                if !e.is_dir {
                    rows.push((tr("Size"), trf("{} ({} bytes)", &[&fsops::fmt_size(e.size), &e.size])));
                }
                rows.push((tr("Modified"), fsops::fmt_time(e.modified)));
                rows.push((tr("Location"), e.path.parent().map(|x| x.display().to_string()).unwrap_or_default()));
                if e.hidden {
                    rows.push((tr("Attributes"), tr("Hidden").into()));
                }
                (self.icons.of(&e.path, e.is_dir, &e.ext, 112.0), e.name.clone())
            }
            [e, ..] => {
                let total: u64 = sel.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
                rows.push((tr("Total size of files"), fsops::fmt_size(total)));
                (self.icons.of(&e.path, e.is_dir, &e.ext, 112.0), trf("{} items selected", &[&sel.len()]))
            }
        };
        self.ui.set_info_icon(icon);
        self.ui.set_info_title(title.into());
        crate::ui::sync_rows(&self.m_info, rows.into_iter().map(|(k, v)| Info { label: k.into(), value: v.into() }).collect());
    }

    fn show_status(&self) {
        let ui = &self.ui;
        let p = self.pane();
        let (mut nd, mut nf, mut size) = (0, 0, 0u64);
        let (mut sn, mut ssize) = (0, 0u64);
        for &i in &p.visible {
            let e = &p.entries[i];
            if e.is_dir {
                nd += 1;
            } else {
                nf += 1;
                size += e.size;
            }
            if p.selected.contains(&e.path) {
                sn += 1;
                ssize += e.size;
            }
        }
        let status = if sn > 0 {
            trf("{} selected ({})", &[&sn, &fsops::fmt_size(ssize)])
        } else {
            trf("{} folders, {} files ({})", &[&nd, &nf, &fsops::fmt_size(size)])
        };
        ui.set_status(status.into());
        ui.set_busy(self.jobs > 0);
        // Copying: how far, how fast.
        match fsops::progress::now().filter(|_| self.jobs > 0) {
            Some((done, total, name)) => {
                let part = done as f32 / total.max(1) as f32;
                let speed = self.speed.map(|s| format!(" \u{2013} {}/s", fsops::fmt_size(s))).unwrap_or_default();
                ui.set_progress(part);
                self.button.borrow_mut().show(Some(part));
                let text = if fsops::progress::in_bytes() {
                    format!("{name} \u{2013} {} / {} ({:.0}%){speed}", fsops::fmt_size(done), fsops::fmt_size(total), part * 100.0)
                } else {
                    // (A phone: the shell tells how far, not how many bytes.)
                    format!("{name} \u{2013} {:.0}%", part * 100.0)
                };
                ui.set_progress_text(text.into());
            }
            None => {
                ui.set_progress(-1.0);
                self.button.borrow_mut().show(None);
            }
        }
        let (msg, bad) = self.toast.as_ref().map(|(m, _, bad)| (m.as_str(), *bad)).unwrap_or_default();
        ui.set_message(msg.into());
        ui.set_message_is_error(bad);
        let space = p.space.filter(|s| s.1 > 0);
        ui.set_has_space(space.is_some());
        if let Some((free, total)) = space {
            ui.set_used(1.0 - free as f32 / total as f32);
            ui.set_free(trf("{} free", &[&fsops::fmt_size(free)]).into());
        }
    }
}

type Shared = Rc<RefCell<Files>>;

/// Do something to the file manager, show the result, then open the menu or
/// start the drag it asked for.
fn act<R: Default>(files: &Shared, f: impl FnOnce(&mut Files) -> R) -> R {
    // Busy: only when Windows calls us from inside our own call.
    let Ok(mut s) = files.try_borrow_mut() else { return R::default() };
    let r = f(&mut s);
    s.refresh();
    let Some(m) = s.modal.take().filter(|_| !s.modal_open) else { return r };
    s.modal_open = true;
    drop(s);
    let files = files.clone();
    // After the next frame, so that the selection can be seen behind the menu.
    Timer::single_shot(Duration::from_millis(20), move || run_modal(&files, m));
    r
}

fn run_modal(files: &Shared, m: Modal) {
    let owner = dragdrop::main_window();
    let picked = match m {
        Modal::ItemMenu | Modal::BackgroundMenu | Modal::MainMenu | Modal::PlaceMenu(_) => {
            let entries = {
                let s = files.borrow();
                match m {
                    Modal::ItemMenu => s.item_menu(),
                    Modal::BackgroundMenu => s.background_menu(),
                    Modal::MainMenu => s.main_menu(),
                    Modal::PlaceMenu(i) => s.place_menu(i),
                    _ => Vec::new(),
                }
            };
            popup::show(owner, entries)
        }
        Modal::DragOut(paths) => {
            dragdrop::drag_out(&paths);
            None
        }
        Modal::SendTo(cut) => {
            let (paths, from) = {
                let s = files.borrow();
                (s.pane().selected_paths(), s.pane().cwd.clone())
            };
            if let Some(to) = crate::pick::open_folder(owner, Some(&from)).filter(|to| !paths.is_empty() && !(cut && *to == from)) {
                act(files, move |s| s.spawn(move || fsops::paste(&paths, &to, cut)));
            }
            None
        }
        Modal::Native | Modal::NativeBackground(_) => {
            let out = match m {
                Modal::NativeBackground(dir) => nativemenu::show_background(owner, &dir, cursor_pos()),
                _ => {
                    let paths = files.borrow().pane().selected_paths();
                    if paths.is_empty() {
                        nativemenu::Outcome::Done
                    } else {
                        nativemenu::show_items(owner, &paths, cursor_pos())
                    }
                }
            };
            match out {
                nativemenu::Outcome::Rename => Some(Action::Rename),
                nativemenu::Outcome::Open(p) => {
                    act(files, |s| s.navigate(p));
                    None
                }
                nativemenu::Outcome::Done => {
                    act(files, |s| {
                        s.reload_all();
                        s.reload_later = Some(Instant::now());
                    });
                    None
                }
            }
        }
    };
    files.borrow_mut().modal_open = false;
    act(files, |s| {
        if let Some(a) = picked {
            s.apply(a);
        }
    });
}

pub fn run(start: Option<PathBuf>) -> Result<(), slint::PlatformError> {
    platform::init();
    let cfg = Config::load();
    // A file (from "Show in folder"): open its folder with it selected.
    // An archive opens, unless it is only to be shown in its folder.
    let showing = std::env::args().any(|a| a.to_lowercase().starts_with("/select"));
    // ("This PC", or a folder on a phone: listed by the shell.)
    let opened = |p: &Path| crate::device::is_folder(p) || !showing && !p.is_dir() && cfg.own_viewers && crate::inside::is_folder(p);
    let select = start.clone().filter(|p| p.exists() && !p.is_dir() && !opened(p));
    std::thread::spawn(crate::inside::clean_up);
    std::thread::spawn(crate::device::clean_up);
    let dir = start
        .and_then(|p| if p.is_dir() || opened(&p) { Some(p) } else { p.parent().map(Path::to_path_buf) })
        .filter(|p| p.is_dir() || opened(p))
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("C:\\"));
    let mut first = Pane::new(dir, &cfg);
    if let Some(f) = &select {
        first.select_when_loaded(f);
    }

    let ui = FileManager::new()?;
    ui.set_texts(FilesText {
        filter: tr("Filter…").into(),
        working: tr("Working…").into(),
        zoom: tr("Zoom").into(),
        columns: strings(&SORTS.map(|s| s.1)),
        tips: strings(&[
            "Back (Alt+Left)",
            "Forward (Alt+Right)",
            "Up (Alt+Up)",
            "Home (Alt+Home)",
            "Icons view (Ctrl+1)",
            "Compact view (Ctrl+2)",
            "Details view (Ctrl+3)",
            "Information panel (F11)",
            "Split view (F3)",
            "Menu",
            "Close tab (Ctrl+W)",
            "New tab (Ctrl+T)",
        ]),
    });
    let (tx, rx) = channel();
    let files: Shared = Rc::new(RefCell::new(Files {
        ui: ui.clone_strong(),
        saved_cfg: cfg.clone(),
        last_cfg: cfg.clone(),
        icons: Icons::new(cfg.icons, cfg.accent_colour()),
        cfg,
        tabs: vec![Tab { panes: vec![first], active: 0 }],
        cur: 0,
        known_places: known_places(),
        drives: platform::drives(),
        devices: Vec::new(),
        plug_rx: watch_plugs(),
        speed: None,
        speed_at: None,
        shown_at: Instant::now(),
        clip: None,
        dialog: None,
        tx,
        rx,
        jobs: 0,
        toast: None,
        dnd_ready: false,
        button: Default::default(),
        reload_later: None,
        look_at: Instant::now(),
        look_time: crate::frost::config_time(),
        typed: String::new(),
        typed_at: None,
        areas: [[0.0; 4]; 2],
        location_width: 600.0,
        press: None,
        last_click: None,
        modal: None,
        modal_open: false,
        crumbs: Vec::new(),
        places: Vec::new(),
        m_tabs: Rc::default(),
        m_crumbs: Rc::default(),
        m_places: Rc::default(),
        m_panes: Rc::default(),
        m_info: Rc::default(),
        previews: preview::Previews::default(),
    }));
    {
        let s = files.borrow();
        ui.set_tabs(ModelRc::from(s.m_tabs.clone()));
        ui.set_crumbs(ModelRc::from(s.m_crumbs.clone()));
        ui.set_places(ModelRc::from(s.m_places.clone()));
        ui.set_panes(ModelRc::from(s.m_panes.clone()));
        ui.set_info_rows(ModelRc::from(s.m_info.clone()));
    }

    let at = |i: i32| i.max(0) as usize;
    /// Connect a callback of the window to something done to the file manager.
    macro_rules! on {
        ($name:ident, |$s:ident $(, $arg:ident)*| $body:expr) => {{
            let files = files.clone();
            ui.$name(move |$($arg),*| act(&files, |$s: &mut Files| $body));
        }};
    }
    on!(on_back, |s| s.with_pane(|p, c| p.back(c)));
    on!(on_forward, |s| s.with_pane(|p, c| p.forward(c)));
    on!(on_up, |s| s.with_pane(|p, c| p.up(c)));
    on!(on_home, |s| s.go_home());
    on!(on_view_picked, |s, v| s.cfg.view = VIEWS[at(v).min(2)].0);
    on!(on_toggle_info, |s| s.apply(Action::ToggleInfo));
    on!(on_toggle_split, |s| s.toggle_split());
    on!(on_open_menu, |s| s.modal = Some(Modal::MainMenu));
    on!(on_crumb, |s, i, tab| if let Some(p) = s.crumbs.get(at(i)).cloned() {
        if tab {
            s.new_tab(p)
        } else {
            s.navigate(p)
        }
    });
    on!(on_edit_location, |s| s.edit_location());
    on!(on_location_entered, |s, t| s.go_to_typed(&t));
    on!(on_location_width, |s, w| s.location_width = w);
    on!(on_filter_edited, |s, t| s.with_pane(|p, c| {
        p.filter = t.to_string();
        p.selected.clear();
        p.anchor = None;
        p.cursor = None;
        p.scroll = 0.0;
        p.refilter(c);
    }));
    on!(on_filter_closed, |s| s.with_pane(|p, c| {
        p.filter.clear();
        p.refilter(c);
    }));
    on!(on_tab_picked, |s, i| s.cur = at(i).min(s.tabs.len() - 1));
    on!(on_tab_closed, |s, i| s.close_tab(at(i)));
    on!(on_tab_added, |s| s.new_tab(s.pane().cwd.clone()));
    on!(on_place, |s, i, button| s.place_clicked(at(i), button));
    on!(on_area, |s, i, x, y, w, h| s.areas[at(i).min(1)] = [x, y, w, h]);
    on!(on_wheel, |s, i, d, ctrl| s.wheel(at(i), d, ctrl));
    on!(on_scroll_to, |s, i, y| if let Some(p) = s.tabs[s.cur].panes.get_mut(at(i)) {
        p.scroll = y;
    });
    on!(on_sort, |s, i| {
        let by = SORTS[at(i).min(3)].0;
        let asc = s.cfg.sort != by || !s.cfg.sort_asc;
        s.apply(Action::Sort(by, asc))
    });
    on!(on_zoom_changed, |s, v| s.cfg.icon_size = v.clamp(24.0, 160.0));
    on!(on_stop_copying, |s| {
        fsops::progress::stop();
        s.info(tr("Stopping…"));
    });
    on!(on_answered, |s, yes| s.answered(yes));
    on!(on_key, |s, text, ctrl, shift, alt, anywhere| s.key(&text, ctrl, shift, alt, anywhere));
    // The mouse moves a lot: show again only when it did something.
    let f = files.clone();
    ui.on_mouse(move |i, what, button, x, y, ctrl, shift| {
        let hover = |s: &Files| s.tabs[s.cur].panes.get(at(i)).and_then(|p| p.hover);
        if what == 2 {
            let Ok(mut s) = f.try_borrow_mut() else { return };
            let before = hover(&s);
            s.mouse(at(i), what, button, x, y, ctrl, shift);
            if s.modal.is_none() && hover(&s) == before {
                return;
            }
            drop(s);
            act(&f, |_| ());
        } else {
            act(&f, |s| s.mouse(at(i), what, button, x, y, ctrl, shift));
        }
    });

    act(&files, |_| ());
    let f = files.clone();
    let tick = crate::pace::start(60, 250, move || {
        let Some((changed, busy)) = f.try_borrow_mut().ok().map(|mut s| (s.tick(), s.busy())) else { return true };
        if changed {
            act(&f, |_| ());
        }
        changed || busy
    });

    ui.window().set_size(slint::LogicalSize::new(1180.0, 740.0));
    crate::ui::centre(ui.window(), 1180.0, 740.0);
    let title = ui.get_window_title();
    crate::glass::dress(&ui);
    ui.show()?;
    crate::ui::own_title_bar(&ui, &title);
    let r = slint::run_event_loop();
    drop(tick);
    // The last change may not have settled yet.
    let s = files.borrow();
    if s.cfg != s.saved_cfg {
        s.cfg.save_view();
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crumbs_of_a_path() {
        let c = crumbs(Path::new(r"C:\Users\Ann\Music"));
        let names: Vec<&str> = c.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(names[1..], ["C:", "Users", "Ann", "Music"]);
        assert_eq!(c[1].1, Path::new(r"C:\"));
        assert_eq!(c[3].1, Path::new(r"C:\Users\Ann"));
    }

    #[test]
    fn crumbs_that_dont_fit() {
        let all = crumbs(Path::new(r"C:\Users\Ann\Music"));
        assert_eq!(fitting_crumbs(all.clone(), 2000.0), all);
        let few = fitting_crumbs(all.clone(), 220.0);
        // "…" stands for the folder above the first one shown.
        assert_eq!(few[0].0, "…");
        assert_eq!(few.last().unwrap().0, "Music");
        assert_eq!(few[1].1.parent(), Some(few[0].1.as_path()));
        // The folder itself always shows.
        assert_eq!(fitting_crumbs(all, 10.0).last().unwrap().0, "Music");
    }

    #[test]
    fn names() {
        assert!(valid_name("a b.txt"));
        assert!(!valid_name(""));
        assert!(!valid_name("a/b"));
        assert!(!valid_name("a:b"));
    }
}

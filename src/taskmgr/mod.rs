//! Delfin Task Manager (`delfin.exe --taskmgr`): processes, performance,
//! start-up apps, details and services. Can replace Windows Task Manager
//! (every start of taskmgr.exe, also Ctrl+Shift+Esc and Ctrl+Alt+Del, opens it).

pub(crate) mod sys;

use crate::i18n::{tr, trf};
use crate::ui::{Info, PerfTile, StartupRow, TableCol, TableRow, TaskManager, TmText};
use slint::{Color, ComponentHandle, Image, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sys::{fmt_bits, fmt_bytes, fmt_pct, Snapshot};

const IFEO: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";

// ------------------------------------------------------------------ replacing taskmgr.exe

/// Is Windows set to open Delfin instead of taskmgr.exe?
pub fn replaced() -> bool {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(IFEO)
        .and_then(|k| k.get_value::<String, _>("Debugger"))
        .is_ok_and(|v| v.to_lowercase().contains("delfin"))
}

fn is_admin() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

/// The exe Windows should start: the installed copy if there is one.
fn target_exe() -> PathBuf {
    let installed = crate::setup::installed_exe();
    if installed.exists() {
        installed
    } else {
        std::env::current_exe().unwrap_or(installed)
    }
}

/// `delfin.exe --replace-taskmgr on|off`. Needs administrator rights (the
/// setting lives in HKLM); without them it restarts itself elevated.
/// Works like "Replace Task Manager" in Microsoft's Process Explorer: an
/// "Image File Execution Options" debugger entry for taskmgr.exe.
pub fn replace(on: bool) -> Result<(), String> {
    if !is_admin() {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let arg = format!("--replace-taskmgr {}", if on { "on" } else { "off" });
        return if sys::run_elevated(&exe.to_string_lossy(), &arg) {
            Ok(())
        } else {
            Err(tr("Administrator rights are needed.").to_string())
        };
    }
    use winreg::enums::HKEY_LOCAL_MACHINE;
    let hklm = winreg::RegKey::predef(HKEY_LOCAL_MACHINE);
    if on {
        let (k, _) = hklm.create_subkey(IFEO).map_err(|e| e.to_string())?;
        k.set_value("Debugger", &format!("\"{}\" --taskmgr", target_exe().display()))
            .map_err(|e| e.to_string())
    } else {
        match hklm.open_subkey_with_flags(IFEO, winreg::enums::KEY_SET_VALUE) {
            Ok(k) => match k.delete_value("Debugger") {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.to_string()),
            },
            Err(_) => Ok(()),
        }
    }
}

// ------------------------------------------------------------------ state

/// The pages, numbered as in `ui/taskmgr.slint`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Processes = 0,
    Performance = 1,
    Startup = 2,
    Details = 3,
    Services = 4,
    Settings = 5,
    /// Every graph at once, and what uses the most.
    Overview = 6,
}

impl Page {
    fn from(i: i32) -> Page {
        [Page::Processes, Page::Performance, Page::Startup, Page::Details, Page::Services, Page::Settings, Page::Overview][(i.max(0) as usize).min(6)]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Col {
    Name,
    Cpu,
    Mem,
    Disk,
    Gpu,
    Pid,
    /// A column the list isn't sorted by.
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PerfItem {
    Cpu,
    Mem,
    Disk(usize),
    Net(usize),
    Gpu,
}

#[derive(Clone, PartialEq, Eq)]
enum Sel {
    Group(String),
    Pid(u32),
    Service(String),
}

/// Processes of one program, shown as one row (expandable).
struct Group {
    key: String,
    name: String,
    path: Option<PathBuf>,
    pids: Vec<u32>,
    cpu: f32,
    mem: u64,
    io: f64,
    gpu: f32,
    app: bool,
    efficiency: bool,
}

/// What an entry of the open context menu does (to the selected row).
#[derive(Clone)]
enum Act {
    End(Vec<u32>),
    EndTree(u32),
    Efficiency(Vec<u32>, bool),
    Priority(u32, u32),
    Location(PathBuf),
    Details(u32),
    Service(i32),
}

/// One device: a tile of the Performance page (and a card of the Processes page).
struct Device {
    item: PerfItem,
    title: String,
    sub: String,
    history: Vec<f32>,
    max: f32,
    ink: Color,
}

struct TaskMgr {
    ui: TaskManager,
    shared: Arc<Mutex<Snapshot>>,
    snap: Snapshot,
    seen: u64,
    page: Page,
    query: String,
    sort: (Col, bool),
    expanded: HashSet<String>,
    sel: Option<Sel>,
    perf: PerfItem,
    startup: Vec<sys::StartupItem>,
    services: Option<(Vec<sys::Service>, Instant)>,
    message: Option<Instant>,
    icons: HashMap<PathBuf, Option<Image>>,
    /// What each row of the table is (None: a heading).
    keys: Vec<Option<Sel>>,
    menu: Vec<Act>,
    columns: Rc<VecModel<TableCol>>,
    rows: Rc<VecModel<TableRow>>,
    cards: Rc<VecModel<PerfTile>>,
    tiles: Rc<VecModel<PerfTile>>,
    devices: Vec<PerfItem>,
}

/// `--page overview|performance|startup|details|services|settings` opens on that page.
fn start_page() -> Page {
    let args: Vec<String> = std::env::args().collect();
    let p = args.iter().position(|a| a == "--page").and_then(|i| args.get(i + 1)).map(|s| s.to_lowercase());
    match p.as_deref() {
        Some("overview") => Page::Overview,
        Some("performance") => Page::Performance,
        Some("startup") => Page::Startup,
        Some("details") => Page::Details,
        Some("services") => Page::Services,
        Some("settings") => Page::Settings,
        _ => Page::Processes,
    }
}

const CPU_COL: Color = Color::from_rgb_u8(0x3d, 0xae, 0xe9);
const MEM_COL: Color = Color::from_rgb_u8(0x9b, 0x59, 0xb6);
const DISK_COL: Color = Color::from_rgb_u8(0x27, 0xae, 0x60);
const NET_COL: Color = Color::from_rgb_u8(0xe9, 0x1e, 0x8c);
const GPU_COL: Color = Color::from_rgb_u8(0x1a, 0xbc, 0x9c);

/// The update speeds of the Settings page, in milliseconds (0: paused).
const SPEEDS: [u64; 4] = [500, 1000, 4000, 0];
const PRIORITIES: [u32; 5] = [0x80, 0x8000, 0x20, 0x4000, 0x40];

/// A percentage as the list shows it (one decimal), for sorting.
fn shown(v: f32) -> i64 {
    (v * 10.0).round() as i64
}

fn priority_name(p: u32) -> &'static str {
    match p {
        0x100 => tr("Realtime"),
        0x80 => tr("High"),
        0x8000 => tr("Above normal"),
        0x4000 => tr("Below normal"),
        0x40 => tr("Low"),
        0x20 => tr("Normal"),
        _ => "",
    }
}

fn uptime(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}:{:02}:{:02}", s / 86400, s / 3600 % 24, s / 60 % 60, s % 60)
}

fn disk_label(name: &str) -> String {
    // PDH names disks like "0 C: D:"
    let mut parts = name.split_whitespace();
    let n = parts.next().unwrap_or("");
    let letters: Vec<&str> = parts.collect();
    if letters.is_empty() {
        format!("{} {n}", tr("Disk"))
    } else {
        format!("{} {n} ({})", tr("Disk"), letters.join(" "))
    }
}

/// Processes of the same program share this.
fn group_key(p: &sys::Proc) -> String {
    p.path.as_ref().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_else(|| p.exe.to_lowercase())
}

/// The first disk and network stand for all of them on the Processes page.
fn has_card(d: &PerfItem) -> bool {
    !matches!(d, PerfItem::Disk(1..) | PerfItem::Net(1..))
}

fn strings(v: Vec<String>) -> ModelRc<SharedString> {
    crate::ui::list(v.into_iter().map(SharedString::from).collect())
}

/// Readings as parts of the highest one the graph shows.
fn scaled(history: &[f32], max: f32) -> ModelRc<f32> {
    crate::ui::list(history.iter().map(|v| if max > 0.0 { (v / max).clamp(0.0, 1.0) } else { 0.0 }).collect())
}

impl TaskMgr {
    fn say(&mut self, msg: &str) {
        self.ui.set_message(msg.into());
        self.message = Some(Instant::now());
    }

    fn icon(&mut self, path: &Option<PathBuf>) -> Option<Image> {
        let p = path.as_ref()?;
        self.icons
            .entry(p.clone())
            .or_insert_with(|| crate::shell::win::file_icon_rgba(p, false).and_then(|(w, h, px)| crate::slint_shell::image_from_rgba(w, h, &px)))
            .clone()
    }

    fn groups(&self) -> Vec<Group> {
        let q = self.query.trim().to_lowercase();
        let mut map: HashMap<String, Group> = HashMap::new();
        for p in &self.snap.procs {
            if p.pid == 0 {
                continue;
            }
            let name = if p.desc.is_empty() { p.exe.trim_end_matches(".exe").to_string() } else { p.desc.clone() };
            if !q.is_empty() && !name.to_lowercase().contains(&q) && !p.exe.to_lowercase().contains(&q) && p.pid.to_string() != q {
                continue;
            }
            let key = group_key(p);
            let g = map.entry(key.clone()).or_insert_with(|| Group {
                key,
                name: name.clone(),
                path: p.path.clone(),
                pids: Vec::new(),
                cpu: 0.0,
                mem: 0,
                io: 0.0,
                gpu: 0.0,
                app: false,
                efficiency: false,
            });
            g.pids.push(p.pid);
            g.cpu += p.cpu;
            g.mem += p.mem;
            g.io += p.io;
            g.gpu += p.gpu;
            g.app |= p.window.is_some();
            g.efficiency |= p.efficiency;
        }
        let mut v: Vec<Group> = map.into_values().collect();
        let (col, desc) = self.sort;
        // The map hands groups out in a different order every time, so equal
        // values (most processes sit at 0% CPU) need a fixed order too, or the
        // list reshuffles on every refresh. Values compare as they are shown.
        v.sort_by_cached_key(|g| {
            let k = match col {
                Col::Name | Col::Pid | Col::Other => 0,
                Col::Cpu => shown(g.cpu),
                Col::Mem => (g.mem / (100 * 1024)) as i64,
                Col::Disk => (g.io / 100_000.0).round() as i64,
                Col::Gpu => shown(g.gpu),
            };
            (if desc { -k } else { k }, g.name.to_lowercase(), g.key.clone())
        });
        if desc && matches!(col, Col::Name | Col::Pid) {
            v.reverse();
        }
        v
    }

    fn selected_pids(&self) -> Vec<u32> {
        match &self.sel {
            Some(Sel::Pid(p)) => vec![*p],
            Some(Sel::Group(k)) => self.snap.procs.iter().filter(|p| group_key(p) == *k).map(|p| p.pid).collect(),
            _ => Vec::new(),
        }
    }

    fn end_task(&mut self, pids: &[u32]) {
        let mut err = None;
        for &pid in pids {
            if pid <= 4 {
                continue;
            }
            if let Err(e) = sys::kill(pid) {
                err = Some(e);
            }
        }
        match err {
            Some(e) => self.say(&trf("Couldn't end the task: {}", &[&e])),
            None => self.sel = None,
        }
        self.show();
    }

    // -------------------------------------------------------------- showing

    fn set_page(&mut self, page: Page) {
        self.page = page;
        self.ui.set_page(page as i32);
        sys::WANT_GPU_TEMP.store(matches!(page, Page::Performance | Page::Overview), Relaxed);
        if page == Page::Startup {
            self.load_startup();
        }
        self.show();
    }

    /// Everything the open page shows, from the last snapshot.
    fn show(&mut self) {
        let s = &self.snap;
        self.ui.set_status(
            format!("{}: {}   {}: {}   {}: {}", tr("Processes"), s.procs.len(), tr("Threads"), s.threads, tr("Up time"), uptime(s.uptime)).into(),
        );
        self.ui.set_paused(if sys::UPDATE_MS.load(Relaxed) == 0 { tr("Updates paused").into() } else { "".into() });
        match self.page {
            Page::Processes => self.show_processes(),
            Page::Overview => self.show_overview(),
            Page::Performance => self.show_performance(),
            Page::Details => self.show_details(),
            Page::Services => self.show_services(),
            Page::Settings => self.show_settings(),
            Page::Startup => {}
        }
    }

    /// The table: its columns (what sorts by it, title, width, a number?, total) and rows.
    fn show_table(&mut self, cols: &[(Col, &str, f32, bool, String)], rows: Vec<(Option<Sel>, TableRow)>) {
        let (by, desc) = self.sort;
        let cols = cols
            .iter()
            .map(|(col, title, width, right, total)| TableCol {
                title: (*title).into(),
                width: *width,
                right: *right,
                total: total.as_str().into(),
                sort: if *col == by && by != Col::Other { 1 + desc as i32 } else { 0 },
            })
            .collect();
        crate::ui::sync_rows(&self.columns, cols);
        let (keys, rows): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        self.keys = keys;
        crate::ui::sync_rows(&self.rows, rows);
        self.ui.set_has_selection(!self.selected_pids().is_empty());
    }

    fn devices(&self) -> Vec<Device> {
        let s = &self.snap;
        let percent = |item, title: String, sub, history: &[f32], ink| Device { item, title, sub, history: history.to_vec(), max: 100.0, ink };
        let mut v = vec![
            percent(PerfItem::Cpu, "CPU".into(), format!("{:.0}%  {:.2} GHz", s.cpu, s.cpu_ghz), &s.cpu_history, CPU_COL),
            percent(
                PerfItem::Mem,
                tr("Memory").into(),
                format!("{} / {} ({:.0}%)", fmt_bytes(s.mem_used as f64), fmt_bytes(s.mem_total as f64), s.mem_percent()),
                &s.mem_history,
                MEM_COL,
            ),
        ];
        for (i, d) in s.disks.iter().enumerate() {
            v.push(percent(PerfItem::Disk(i), disk_label(&d.name), format!("{:.0}%", d.active), &d.history, DISK_COL));
        }
        for (i, n) in s.nets.iter().enumerate() {
            v.push(Device {
                item: PerfItem::Net(i),
                title: n.name.clone(),
                sub: format!("↓ {}  ↑ {}", fmt_bits(n.rx * 8.0), fmt_bits(n.tx * 8.0)),
                history: n.history.clone(),
                max: n.history.iter().copied().fold(1.0, f32::max),
                ink: NET_COL,
            });
        }
        if let Some(g) = &s.gpu {
            let temp = g.temp.map(|t| format!(" ({t} °C)")).unwrap_or_default();
            v.push(percent(PerfItem::Gpu, "GPU".into(), format!("{:.0}%{temp}", g.util), &g.history, GPU_COL));
        }
        v
    }

    fn tile(&self, d: &Device) -> PerfTile {
        PerfTile {
            title: d.title.as_str().into(),
            sub: d.sub.as_str().into(),
            values: scaled(&d.history, d.max),
            ink: d.ink,
            selected: self.perf == d.item,
        }
    }

    fn show_overview(&mut self) {
        let devices = self.devices();
        self.devices = devices.iter().map(|d| d.item).collect();
        let tiles = devices.iter().map(|d| PerfTile { selected: false, ..self.tile(d) }).collect();
        crate::ui::sync_rows(&self.tiles, tiles);
        let groups = self.groups();
        let most = |by: &dyn Fn(&Group) -> f64, said: &dyn Fn(&Group) -> String| {
            let mut v: Vec<(f64, &Group)> = groups.iter().map(|g| (by(g), g)).filter(|g| g.0 > 0.0).collect();
            v.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
            crate::ui::list(v.into_iter().take(5).map(|(_, g)| Info { label: g.name.as_str().into(), value: said(g).into() }).collect())
        };
        self.ui.set_most_cpu(most(&|g| shown(g.cpu) as f64, &|g| fmt_pct(g.cpu)));
        self.ui.set_most_memory(most(&|g| g.mem as f64, &|g| fmt_bytes(g.mem as f64)));
    }

    fn show_processes(&mut self) {
        let cards = self
            .devices()
            .iter()
            .filter(|d| has_card(&d.item))
            .map(|d| {
                let mut t = self.tile(d);
                match d.item {
                    PerfItem::Disk(_) => {
                        t.sub = format!("{}  {}", d.title, d.sub).into();
                        t.title = tr("Disk").into();
                    }
                    PerfItem::Net(_) => t.title = tr("Network").into(),
                    _ => {}
                }
                t
            })
            .collect();
        crate::ui::sync_rows(&self.cards, cards);

        let groups = self.groups();
        let mut rows: Vec<(Option<Sel>, TableRow)> = Vec::new();
        for (label, app) in [(tr("Apps"), true), (tr("Background processes"), false)] {
            let n = groups.iter().filter(|g| g.app == app).count();
            rows.push((None, TableRow { cells: strings(vec![format!("{label} ({n})")]), section: true, ..Default::default() }));
            for g in groups.iter().filter(|g| g.app == app) {
                let many = g.pids.len() > 1;
                let open = many && self.expanded.contains(&g.key);
                let icon = self.icon(&g.path);
                let name = if many { format!("{} ({})", g.name, g.pids.len()) } else { g.name.clone() };
                let sel = Sel::Group(g.key.clone());
                let mut row = self.usage_row(name, g.cpu, g.mem, g.io, g.gpu, icon.clone());
                row.arrow = if !many {
                    0
                } else if open {
                    2
                } else {
                    1
                };
                row.leaf = g.efficiency;
                row.selected = self.sel.as_ref() == Some(&sel);
                rows.push((Some(sel), row));
                if open {
                    for p in self.snap.procs.iter().filter(|p| g.pids.contains(&p.pid)) {
                        let name = p.window.clone().unwrap_or_else(|| format!("{} ({})", p.exe, p.pid));
                        let mut row = self.usage_row(name, p.cpu, p.mem, p.io, p.gpu, icon.clone());
                        row.indent = true;
                        row.leaf = p.efficiency;
                        row.selected = self.sel == Some(Sel::Pid(p.pid));
                        rows.push((Some(Sel::Pid(p.pid)), row));
                    }
                }
            }
        }
        let s = &self.snap;
        let cols = [
            (Col::Name, tr("Name"), 0.0, false, String::new()),
            (Col::Cpu, "CPU", 90.0, true, format!("{:.0}%", s.cpu)),
            (Col::Mem, tr("Memory"), 110.0, true, format!("{:.0}%", s.mem_percent())),
            (Col::Disk, tr("Disk"), 100.0, true, format!("{:.0}%", s.disks.first().map(|d| d.active).unwrap_or(0.0))),
            (Col::Gpu, "GPU", 80.0, true, format!("{:.0}%", s.gpu.as_ref().map(|g| g.util).unwrap_or(0.0))),
        ];
        self.show_table(&cols, rows);
    }

    /// A row of the Processes page: a name and four figures with their heat.
    fn usage_row(&self, name: String, cpu: f32, mem: u64, io: f64, gpu: f32, icon: Option<Image>) -> TableRow {
        let total = self.snap.mem_total;
        let mem_heat = if total > 0 { mem as f32 / total as f32 * 8.0 } else { 0.0 };
        // Every figure has at least a faint colour behind it; the name has none.
        let mut heat = vec![0.0];
        heat.extend([cpu / 25.0, mem_heat, (io / 20e6) as f32, gpu / 25.0].map(|v| v.clamp(0.001, 1.0)));
        TableRow {
            cells: strings(vec![name, fmt_pct(cpu), fmt_bytes(mem as f64), format!("{}/s", fmt_bytes(io)), fmt_pct(gpu)]),
            heat: crate::ui::list(heat),
            has_icon: icon.is_some(),
            icon: icon.unwrap_or_default(),
            ..Default::default()
        }
    }

    fn show_details(&mut self) {
        let q = self.query.trim().to_lowercase();
        let mut procs: Vec<sys::Proc> = self
            .snap
            .procs
            .iter()
            .filter(|p| q.is_empty() || p.exe.to_lowercase().contains(&q) || p.desc.to_lowercase().contains(&q) || p.pid.to_string() == q)
            .cloned()
            .collect();
        let (col, desc) = self.sort;
        // Ties broken by name and PID so equal rows keep their places.
        procs.sort_by_cached_key(|p| {
            let k = match col {
                Col::Name | Col::Other => 0,
                Col::Pid => p.pid as i64,
                Col::Cpu => shown(p.cpu),
                Col::Mem => (p.mem / (100 * 1024)) as i64,
                Col::Disk => (p.io / 100_000.0).round() as i64,
                Col::Gpu => shown(p.gpu),
            };
            (if desc { -k } else { k }, p.exe.to_lowercase(), p.pid)
        });
        if desc && col == Col::Name {
            procs.reverse();
        }
        let mut rows = Vec::with_capacity(procs.len());
        for p in procs {
            let icon = self.icon(&p.path);
            let sel = Sel::Pid(p.pid);
            let row = TableRow {
                cells: strings(vec![
                    p.exe.clone(),
                    p.pid.to_string(),
                    p.user.clone(),
                    fmt_pct(p.cpu),
                    fmt_bytes(p.mem as f64),
                    priority_name(p.priority).to_string(),
                    p.path.as_ref().map(|x| x.display().to_string()).unwrap_or_default(),
                ]),
                has_icon: icon.is_some(),
                icon: icon.unwrap_or_default(),
                leaf: p.efficiency,
                selected: self.sel.as_ref() == Some(&sel),
                ..Default::default()
            };
            rows.push((Some(sel), row));
        }
        let none = String::new;
        let cols = [
            (Col::Name, tr("Name"), 240.0, false, none()),
            (Col::Pid, "PID", 70.0, true, none()),
            (Col::Other, tr("User"), 130.0, false, none()),
            (Col::Cpu, "CPU", 70.0, true, none()),
            (Col::Mem, tr("Memory"), 100.0, true, none()),
            (Col::Other, tr("Priority"), 110.0, false, none()),
            (Col::Other, tr("Path"), 0.0, false, none()),
        ];
        self.show_table(&cols, rows);
    }

    fn selected_service(&self) -> Option<sys::Service> {
        let Some(Sel::Service(n)) = &self.sel else { return None };
        self.services.as_ref()?.0.iter().find(|s| s.name == *n).cloned()
    }

    fn show_services(&mut self) {
        if self.services.as_ref().is_none_or(|(_, t)| t.elapsed() > Duration::from_secs(3)) {
            self.services = Some((sys::services(), Instant::now()));
        }
        let q = self.query.trim().to_lowercase();
        let list = self.services.as_ref().map(|(v, _)| v.as_slice()).unwrap_or_default();
        let rows = list
            .iter()
            .filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q) || s.display.to_lowercase().contains(&q))
            .map(|sv| {
                let status = match sv.state {
                    4 => tr("Running"),
                    2 => tr("Starting"),
                    3 => tr("Stopping"),
                    7 => tr("Paused"),
                    _ => tr("Stopped"),
                };
                let sel = Sel::Service(sv.name.clone());
                let pid = if sv.pid > 0 { sv.pid.to_string() } else { String::new() };
                let row = TableRow {
                    cells: strings(vec![sv.name.clone(), pid, sv.display.clone(), status.to_string()]),
                    faded: sv.state != 4,
                    selected: self.sel.as_ref() == Some(&sel),
                    ..Default::default()
                };
                (Some(sel), row)
            })
            .collect();
        let none = String::new;
        let cols = [
            (Col::Other, tr("Name"), 240.0, false, none()),
            (Col::Other, "PID", 70.0, true, none()),
            (Col::Other, tr("Description"), 0.0, false, none()),
            (Col::Other, tr("Status"), 130.0, false, none()),
        ];
        self.show_table(&cols, rows);
        let state = self.selected_service().map(|s| s.state);
        self.ui.set_service_running(state == Some(4));
        self.ui.set_service_stopped(state == Some(1));
    }

    fn show_performance(&mut self) {
        let devices = self.devices();
        // A device that went away (a network adapter): back to the processor.
        if !devices.iter().any(|d| d.item == self.perf) {
            self.perf = PerfItem::Cpu;
        }
        let tiles = devices.iter().map(|d| self.tile(d)).collect();
        crate::ui::sync_rows(&self.tiles, tiles);
        self.devices = devices.iter().map(|d| d.item).collect();
        let Some(d) = devices.iter().find(|d| d.item == self.perf) else { return };

        let s = &self.snap;
        let rate = |v: f64| format!("{}/s", fmt_bytes(v));
        let (title, sub, label, stats): (String, String, String, Vec<(&str, String)>) = match self.perf {
            PerfItem::Cpu => (
                "CPU".into(),
                s.cpu_name.clone(),
                tr("% Utilization").into(),
                vec![
                    (tr("Utilization"), format!("{:.0}%", s.cpu)),
                    (tr("Speed"), format!("{:.2} GHz", s.cpu_ghz)),
                    (tr("Processes"), s.procs.len().to_string()),
                    (tr("Threads"), s.threads.to_string()),
                    (tr("Logical processors"), s.cpu_cores.len().to_string()),
                    (tr("Up time"), uptime(s.uptime)),
                ],
            ),
            PerfItem::Mem => (
                tr("Memory").into(),
                fmt_bytes(s.mem_total as f64),
                tr("Memory usage").into(),
                vec![
                    (tr("In use"), fmt_bytes(s.mem_used as f64)),
                    (tr("Available"), fmt_bytes(s.mem_total.saturating_sub(s.mem_used) as f64)),
                    (tr("Committed"), format!("{} / {}", fmt_bytes(s.commit_used as f64), fmt_bytes(s.commit_total as f64))),
                ],
            ),
            PerfItem::Disk(i) => {
                let k = &s.disks[i];
                (
                    d.title.clone(),
                    String::new(),
                    tr("Active time").into(),
                    vec![(tr("Active time"), format!("{:.0}%", k.active)), (tr("Read speed"), rate(k.read)), (tr("Write speed"), rate(k.write))],
                )
            }
            PerfItem::Net(i) => {
                let n = &s.nets[i];
                (
                    tr("Network").into(),
                    n.name.clone(),
                    trf("Throughput (max {})", &[&fmt_bits(d.max as f64)]),
                    vec![(tr("Receive"), fmt_bits(n.rx * 8.0)), (tr("Send"), fmt_bits(n.tx * 8.0))],
                )
            }
            PerfItem::Gpu => {
                let g = s.gpu.clone().unwrap_or_default();
                let mut stats = vec![(tr("Utilization"), format!("{:.0}%", g.util))];
                if let Some(t) = g.temp {
                    stats.push((tr("Temperature"), format!("{t} °C")));
                }
                ("GPU".into(), g.name, tr("% Utilization").into(), stats)
            }
        };
        let cores: Vec<f32> = if self.perf == PerfItem::Cpu { s.cpu_cores.iter().map(|v| v / 100.0).collect() } else { Vec::new() };
        let ui = &self.ui;
        ui.set_perf_title(title.into());
        ui.set_perf_sub(sub.into());
        ui.set_perf_label(label.into());
        ui.set_perf_values(scaled(&d.history, d.max));
        ui.set_perf_ink(d.ink);
        ui.set_perf_stats(crate::ui::list(stats.into_iter().map(|(k, v)| Info { label: k.into(), value: v.into() }).collect()));
        ui.set_cores(crate::ui::list(cores));
    }

    fn load_startup(&mut self) {
        self.startup = sys::startup_items();
        self.show_startup();
    }

    fn show_startup(&self) {
        let rows = self
            .startup
            .iter()
            .map(|it| {
                // What its button will lead to.
                let note = if it.machine { format!("{}   ·   ", tr("For all users: Windows asks for administrator rights.")) } else { String::new() };
                StartupRow { name: it.name.as_str().into(), command: format!("{note}{}", it.command).into(), enabled: it.enabled }
            })
            .collect();
        self.ui.set_startup(crate::ui::list(rows));
    }

    fn show_settings(&self) {
        let on = replaced();
        let ui = &self.ui;
        ui.set_replace_status(if on { tr("Status: Delfin replaces Windows Task Manager.") } else { tr("Status: Windows Task Manager is used.") }.into());
        ui.set_replace_button(if on { tr("Use Windows Task Manager again") } else { tr("Replace Windows Task Manager") }.into());
        let now = sys::UPDATE_MS.load(Relaxed);
        ui.set_speed(SPEEDS.iter().position(|&ms| ms == now).map(|i| i as i32).unwrap_or(-1));
    }

    // -------------------------------------------------------------- doing

    fn sort_by(&mut self, i: usize) {
        let cols: &[Col] = match self.page {
            Page::Processes => &[Col::Name, Col::Cpu, Col::Mem, Col::Disk, Col::Gpu],
            Page::Details => &[Col::Name, Col::Pid, Col::Other, Col::Cpu, Col::Mem, Col::Other, Col::Other],
            _ => &[],
        };
        let Some(&col) = cols.get(i).filter(|&&c| c != Col::Other) else { return };
        self.sort = if self.sort.0 == col { (col, !self.sort.1) } else { (col, col != Col::Name && col != Col::Pid) };
        self.show();
    }

    fn click(&mut self, i: usize) {
        let Some(Some(sel)) = self.keys.get(i).cloned() else { return };
        if self.sel.as_ref() != Some(&sel) {
            self.sel = Some(sel);
            self.show();
        }
        self.build_menu();
    }

    fn toggle_group(&mut self, i: usize) {
        let Some(Some(Sel::Group(k))) = self.keys.get(i).cloned() else { return };
        if !self.expanded.remove(&k) {
            self.expanded.insert(k);
        }
        self.show();
    }

    /// The context menu of the selected row. It holds what it acts on (PIDs, not
    /// row numbers), so rows that move while it is open don't matter.
    fn build_menu(&mut self) {
        let mut v: Vec<(String, Act)> = Vec::new();
        match self.sel.clone() {
            Some(Sel::Service(_)) => match self.selected_service().map(|s| s.state) {
                Some(4) => {
                    v.push((tr("Stop").into(), Act::Service(1)));
                    v.push((tr("Restart").into(), Act::Service(2)));
                }
                _ => v.push((tr("Start").into(), Act::Service(0))),
            },
            Some(_) => {
                let pids = self.selected_pids();
                let procs: Vec<&sys::Proc> = self.snap.procs.iter().filter(|p| pids.contains(&p.pid)).collect();
                if let Some(first) = procs.first() {
                    let efficiency = procs.iter().any(|p| p.efficiency);
                    let details = self.page == Page::Details;
                    v.push((tr("End task").into(), Act::End(pids.clone())));
                    if details {
                        v.push((tr("End process tree").into(), Act::EndTree(first.pid)));
                    }
                    let label = if efficiency { tr("Turn off efficiency mode") } else { tr("Efficiency mode") };
                    v.push((label.into(), Act::Efficiency(pids.clone(), !efficiency)));
                    if details {
                        for class in PRIORITIES {
                            let mark = if first.priority == class { "  ✓" } else { "" };
                            v.push((format!("{}: {}{mark}", tr("Set priority"), priority_name(class)), Act::Priority(first.pid, class)));
                        }
                    }
                    if let Some(p) = &first.path {
                        v.push((tr("Open file location").into(), Act::Location(p.clone())));
                    }
                    if !details {
                        v.push((tr("Go to details").into(), Act::Details(first.pid)));
                    }
                }
            }
            None => {}
        }
        let (names, acts): (Vec<String>, Vec<Act>) = v.into_iter().unzip();
        self.menu = acts;
        self.ui.set_row_menu(strings(names));
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::End(pids) => self.end_task(&pids),
            Act::EndTree(pid) => {
                let mut tree = vec![pid];
                let mut i = 0;
                while i < tree.len() {
                    let parent = tree[i];
                    let children: Vec<u32> = self.snap.procs.iter().filter(|c| c.ppid == parent && !tree.contains(&c.pid)).map(|c| c.pid).collect();
                    tree.extend(children);
                    i += 1;
                }
                tree.reverse();
                self.end_task(&tree);
            }
            Act::Efficiency(pids, on) => {
                let mut ok = true;
                for p in pids {
                    ok &= sys::set_efficiency(p, on);
                }
                if !ok {
                    self.say(tr("Windows didn't allow changing this process."));
                }
            }
            Act::Priority(pid, class) => {
                if !sys::set_priority(pid, class) {
                    self.say(tr("Windows didn't allow changing this process."));
                }
            }
            Act::Location(p) => {
                if let (Some(dir), Ok(me)) = (p.parent(), std::env::current_exe()) {
                    let _ = std::process::Command::new(me).arg(dir).spawn();
                }
            }
            Act::Details(pid) => {
                self.sel = Some(Sel::Pid(pid));
                self.set_page(Page::Details);
            }
            Act::Service(what) => self.service(what),
        }
    }

    /// 0 start, 1 stop, 2 restart the selected service; 3 opens Windows' Services.
    fn service(&mut self, what: i32) {
        if what == 3 {
            // Through the shell: the console may ask for administrator rights.
            sys::shell_open("services.msc");
            return;
        }
        let Some(name) = self.selected_service().map(|s| s.name) else { return };
        // Services need administrator rights; `net` waits until it's done.
        let args = match what {
            0 => format!("/c net start \"{name}\""),
            1 => format!("/c net stop \"{name}\""),
            _ => format!("/c net stop \"{name}\" & net start \"{name}\""),
        };
        if !sys::run_elevated("cmd.exe", &args) {
            self.say(tr("Administrator rights are needed."));
        }
        self.services = None;
        self.show();
    }

    fn toggle_startup(&mut self, i: usize) {
        let Some(it) = self.startup.get(i).cloned() else { return };
        match sys::set_startup(&it, !it.enabled) {
            Ok(()) => self.startup[i].enabled = !it.enabled,
            Err(e) => self.say(&e),
        }
        self.show_startup();
    }

    fn set_speed(&mut self, i: usize) {
        let Some(&ms) = SPEEDS.get(i) else { return };
        if sys::UPDATE_MS.swap(ms, Relaxed) != ms {
            let mut cfg = crate::config::Config::load();
            cfg.tm_update_ms = ms;
            cfg.save();
        }
        self.show();
    }

    fn refresh(&mut self) {
        self.services = None;
        if self.page == Page::Startup {
            self.load_startup();
        }
        self.show();
    }

    /// OK or Cancel in "Run new task".
    fn run_answered(&mut self, ok: bool) {
        let ui = self.ui.clone_strong();
        if !ok {
            ui.set_run_open(false);
            ui.invoke_focus_keys();
            return;
        }
        let text = ui.get_run_text();
        let cmd = text.trim();
        if cmd.is_empty() {
            return;
        }
        let started = if ui.get_run_admin() {
            sys::run_elevated("cmd.exe", &format!("/c start \"\" {cmd}"))
        } else {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("cmd.exe").raw_arg(format!("/c start \"\" {cmd}")).creation_flags(0x0800_0000).spawn().is_ok()
        };
        if started {
            ui.set_run_open(false);
            ui.invoke_focus_keys();
        } else {
            ui.set_run_error(tr("Windows couldn't start it.").into());
        }
    }

    /// Every 100 ms: a new snapshot, and the message that has been there long enough.
    fn tick(&mut self) {
        if self.message.is_some_and(|t| t.elapsed() > Duration::from_secs(8)) {
            self.message = None;
            self.ui.set_message("".into());
        }
        let n = sys::SNAPSHOTS.load(Relaxed);
        if n != self.seen && !self.ui.window().is_minimized() {
            self.seen = n;
            self.snap = self.shared.lock().unwrap_or_else(|p| p.into_inner()).clone();
            self.show();
        }
    }
}

fn texts() -> TmText {
    let t = |s: &'static str| SharedString::from(tr(s));
    let names = |v: &[&'static str]| crate::ui::list(v.iter().map(|s| SharedString::from(tr(s))).collect());
    TmText {
        title: t("Task Manager"),
        search: t("Search for a process, app or service…  (Ctrl+F)"),
        pages: names(&["Processes", "Performance", "Startup apps", "Details", "Services"]),
        settings: t("Settings"),
        overview: t("Overview"),
        most_cpu: t("Most processor time"),
        most_memory: t("Most memory"),
        end_task: t("End task"),
        run_task: t("Run new task"),
        refresh: t("Refresh"),
        startup_note: t("Programs that start when you sign in. Switching one off here works for Delfin and for Windows."),
        enabled: t("Enabled"),
        disabled: t("Disabled"),
        enable: t("Enable"),
        disable: t("Disable"),
        open_services: t("Open Services"),
        start: t("Start"),
        stop: t("Stop"),
        restart: t("Restart"),
        seconds: t("60 seconds"),
        replace_title: t("Replace Windows Task Manager"),
        replace_note: t("Ctrl+Shift+Esc, Ctrl+Alt+Del and every other way of starting taskmgr.exe open this window instead. Changing it needs administrator rights."),
        on_top: t("Always on top"),
        speed_title: t("Real-time update speed"),
        speed_note: t("How often the processes and graphs are refreshed."),
        speeds: names(&["High (every half second)", "Normal (every second)", "Low (every 4 seconds)", "Paused (no updates)"]),
        run_note: t("Type the name of a program, folder, document or website."),
        run_admin: t("Create this task with administrative privileges"),
        ok: "OK".into(),
        cancel: t("Cancel"),
    }
}

pub fn run() -> Result<(), slint::PlatformError> {
    // One window: a second start brings the open one to the front.
    let mutex = sys::wide("Local\\DelfinTaskManager");
    unsafe {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        let h = windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, mutex.as_ptr());
        if !h.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            for title in ["Task Manager", "Menedżer zadań"] {
                if let Some(w) = crate::shell::win::find_window(title) {
                    crate::shell::win::activate(w);
                }
            }
            return Ok(());
        }
    }

    let ui = TaskManager::new()?;
    let title = tr("Task Manager");
    ui.set_texts(texts());
    ui.set_version(trf("Delfin {}", &[&crate::update::CURRENT]).into());
    let (columns, rows) = (Rc::new(VecModel::<TableCol>::default()), Rc::new(VecModel::<TableRow>::default()));
    let (cards, tiles) = (Rc::new(VecModel::<PerfTile>::default()), Rc::new(VecModel::<PerfTile>::default()));
    ui.set_columns(ModelRc::from(columns.clone()));
    ui.set_rows(ModelRc::from(rows.clone()));
    ui.set_cards(ModelRc::from(cards.clone()));
    ui.set_tiles(ModelRc::from(tiles.clone()));

    sys::UPDATE_MS.store(crate::config::Config::load().tm_update_ms, Relaxed);
    let tm = Rc::new(RefCell::new(TaskMgr {
        ui: ui.clone_strong(),
        shared: sys::start(),
        snap: Snapshot::default(),
        seen: 0,
        page: Page::Processes,
        query: String::new(),
        sort: (Col::Cpu, true),
        expanded: HashSet::new(),
        sel: None,
        perf: PerfItem::Cpu,
        startup: Vec::new(),
        services: None,
        message: None,
        icons: HashMap::new(),
        keys: Vec::new(),
        menu: Vec::new(),
        columns,
        rows,
        cards,
        tiles,
        devices: Vec::new(),
    }));
    tm.borrow_mut().set_page(start_page());

    let at = |i: i32| i.max(0) as usize;
    let t = tm.clone();
    ui.on_page_picked(move |p| t.borrow_mut().set_page(Page::from(p)));
    let t = tm.clone();
    ui.on_query_edited(move |q| {
        let mut t = t.borrow_mut();
        t.query = q.to_string();
        t.show();
    });
    let t = tm.clone();
    ui.on_sort(move |i| t.borrow_mut().sort_by(at(i)));
    let t = tm.clone();
    ui.on_row_clicked(move |i| t.borrow_mut().click(at(i)));
    let t = tm.clone();
    ui.on_row_opened(move |i| t.borrow_mut().toggle_group(at(i)));
    let t = tm.clone();
    ui.on_arrow_clicked(move |i| t.borrow_mut().toggle_group(at(i)));
    let t = tm.clone();
    ui.on_menu_picked(move |_, j| {
        let mut t = t.borrow_mut();
        if let Some(a) = t.menu.get(at(j)).cloned() {
            t.act(a);
        }
    });
    let t = tm.clone();
    ui.on_end_task(move || {
        let mut t = t.borrow_mut();
        let pids = t.selected_pids();
        if !pids.is_empty() {
            t.end_task(&pids);
        }
    });
    let t = tm.clone();
    ui.on_card_clicked(move |i| {
        let mut t = t.borrow_mut();
        let card = t.devices().iter().map(|d| d.item).filter(has_card).nth(at(i));
        if let Some(d) = card {
            t.perf = d;
        }
        t.set_page(Page::Performance);
    });
    let t = tm.clone();
    ui.on_tile_clicked(move |i| {
        let mut t = t.borrow_mut();
        if let Some(&d) = t.devices.get(at(i)) {
            t.perf = d;
            if t.page == Page::Overview {
                t.set_page(Page::Performance);
            } else {
                t.show();
            }
        }
    });
    let t = tm.clone();
    ui.on_refresh(move || t.borrow_mut().refresh());
    let t = tm.clone();
    ui.on_startup_toggled(move |i| t.borrow_mut().toggle_startup(at(i)));
    let t = tm.clone();
    ui.on_service_command(move |what| t.borrow_mut().service(what));
    let t = tm.clone();
    ui.on_replace_toggled(move || {
        let mut t = t.borrow_mut();
        if let Err(e) = replace(!replaced()) {
            t.say(&e);
        }
        t.show();
    });
    let t = tm.clone();
    ui.on_speed_picked(move |i| t.borrow_mut().set_speed(at(i)));
    let weak = ui.as_weak();
    ui.on_run_asked(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_run_text("".into());
        ui.set_run_error("".into());
        ui.set_run_admin(false);
        ui.set_run_open(true);
    });
    let t = tm.clone();
    ui.on_run_answered(move |ok| t.borrow_mut().run_answered(ok));

    let t = tm.clone();
    let tick = crate::pace::start(100, 500, move || {
        if let Ok(mut t) = t.try_borrow_mut() {
            t.tick();
        }
        false
    });

    ui.window().set_size(slint::LogicalSize::new(1080.0, 720.0));
    crate::ui::centre(ui.window(), 1080.0, 720.0);
    crate::glass::dress(&ui);
    ui.show()?;
    crate::ui::own_title_bar(&ui, title);
    let r = slint::run_event_loop();
    drop(tick);
    r
}

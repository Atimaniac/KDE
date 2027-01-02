//! Delfin Device Manager (`delfin.exe --devmgr`): every device by type, with
//! its status, driver and IDs; enable, disable, uninstall and scan for
//! hardware changes. Reads SetupAPI directly, so it opens instantly (Windows'
//! own one is an MMC console that takes its time).

pub(crate) mod sys;

use crate::i18n::{tr, trf};
use crate::ui::{DevRow, DevText, DeviceManager, Info};
use slint::{ComponentHandle, Image, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sys::{Action, Device};

const TITLES: [&str; 2] = ["Device Manager", "Menedżer urządzeń"];

/// `delfin.exe --devmgr-do enable|disable|uninstall|scan "<instance id>"`:
/// what the window runs as administrator. Exit code 0 = done.
pub fn run_action(args: &[String]) -> i32 {
    let Some(action) = args.first().and_then(|a| Action::parse(a)) else { return 2 };
    let id = args.get(1).map(String::as_str).unwrap_or("");
    if sys::perform(action, id) {
        0
    } else {
        1
    }
}

// ------------------------------------------------------------------ state

/// Between the window and its worker threads.
struct Shared {
    devices: Option<Vec<Device>>,
    /// Goes up when `devices` differs from the list before.
    version: u64,
    /// Result of the last action, for the status bar.
    result: Option<(bool, String)>,
    busy: bool,
}

enum Row {
    Class { guid: u128, name: String, count: usize, problems: usize },
    Dev(usize),
}

struct DevMgr {
    ui: DeviceManager,
    model: Rc<VecModel<DevRow>>,
    shared: Arc<Mutex<Shared>>,
    /// Ask the worker for a fresh list (true = also unplugged devices).
    refresh: Sender<bool>,
    devices: Vec<Device>,
    seen_version: u64,
    rows: Vec<Row>,
    show_hidden: bool,
    query: String,
    /// Expanded device types (class GUIDs).
    open: HashSet<u128>,
    /// Types opened because they have a problem (only once each).
    auto_opened: HashSet<u128>,
    sel: Option<String>,
    icons: HashMap<u128, Option<Image>>,
    armed: Option<(String, Instant)>,
    message: Option<Instant>,
}

fn class_label(d: &Device) -> String {
    if !d.class_display.is_empty() {
        d.class_display.clone()
    } else if !d.class.is_empty() {
        d.class.clone()
    } else {
        tr("Other devices").to_string()
    }
}

/// 0 nothing, 1 a problem, 2 disabled.
fn badge(d: &Device) -> i32 {
    if d.has_problem() {
        1
    } else if d.disabled() {
        2
    } else {
        0
    }
}

fn can_toggle(d: &Device) -> bool {
    d.disabled() || (d.present && d.disableable)
}

/// Windows' own property sheet for one device (Driver tab: update, roll back…),
/// without the slow MMC console.
fn open_properties(id: &str) {
    let _ = std::process::Command::new("rundll32.exe").args(["devmgr.dll,DeviceProperties_RunDLL", "/DeviceID", id]).spawn();
}

impl DevMgr {
    fn icon(&mut self, guid: u128) -> Option<Image> {
        self.icons
            .entry(guid)
            .or_insert_with(|| sys::class_icon(guid).and_then(|(w, h, px)| crate::slint_shell::image_from_rgba(w, h, &px)))
            .clone()
    }

    fn say(&mut self, msg: &str, bad: bool) {
        self.ui.set_message(msg.into());
        self.ui.set_message_is_error(bad);
        self.message = Some(Instant::now());
    }

    fn device(&self, id: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.instance_id == id)
    }

    fn selected(&self) -> Option<Device> {
        self.sel.as_deref().and_then(|id| self.device(id)).cloned()
    }

    /// Run an action, as administrator when needed, without blocking the window.
    fn act(&mut self, action: Action, dev: Option<&Device>) {
        let id = dev.map(|d| d.instance_id.clone()).unwrap_or_default();
        let name = dev.map(|d| d.name.clone()).unwrap_or_default();
        let shared = self.shared.clone();
        let refresh = self.refresh.clone();
        let all = self.show_hidden;
        shared.lock().unwrap_or_else(|p| p.into_inner()).busy = true;
        self.ui.set_busy(true);
        std::thread::spawn(move || {
            let ok = if sys::is_admin() || action == Action::Scan { sys::perform(action, &id) } else { false };
            // Without administrator rights: ask for them and run it again.
            let ok = if ok {
                true
            } else if sys::is_admin() {
                false
            } else {
                let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                match sys::run_elevated_wait(&exe, &format!("--devmgr-do {} \"{}\"", action.arg(), id)) {
                    Some(code) => code == 0,
                    None => {
                        let mut s = shared.lock().unwrap_or_else(|p| p.into_inner());
                        s.busy = false;
                        s.result = Some((false, tr("Administrator rights are needed.").to_string()));
                        return;
                    }
                }
            };
            let msg = match (action, ok) {
                (Action::Scan, true) => tr("Scanned for hardware changes.").to_string(),
                (Action::Enable, true) => trf("Enabled: {}", &[&name]),
                (Action::Disable, true) => trf("Disabled: {}", &[&name]),
                (Action::Uninstall, true) => trf("Uninstalled: {}", &[&name]),
                (_, false) => trf("Windows refused the change: {}", &[&name]),
            };
            {
                let mut s = shared.lock().unwrap_or_else(|p| p.into_inner());
                s.busy = false;
                s.result = Some((ok, msg));
            }
            crate::pace::nudge();
            let _ = refresh.send(all);
        });
    }

    /// The rows of the tree for the devices, the search and what is open.
    fn build_rows(&mut self) {
        let devs = &self.devices;
        let q = self.query.trim().to_lowercase();
        let mut groups: BTreeMap<(String, u128), Vec<usize>> = BTreeMap::new();
        for (i, d) in devs.iter().enumerate() {
            if d.hidden && !self.show_hidden {
                continue;
            }
            let class = class_label(d);
            if !q.is_empty() {
                let hay = format!("{} {} {} {}", d.name, class, d.manufacturer, d.instance_id).to_lowercase();
                if !hay.contains(&q) {
                    continue;
                }
            }
            groups.entry((class.to_lowercase(), d.class_guid)).or_default().push(i);
        }
        let mut rows = Vec::new();
        for ((_, guid), mut list) in groups {
            list.sort_by_key(|&i| devs[i].name.to_lowercase());
            let problems = list.iter().filter(|&&i| devs[i].has_problem()).count();
            // Like Windows: a type with a broken device opens by itself.
            if problems > 0 && self.auto_opened.insert(guid) {
                self.open.insert(guid);
            }
            rows.push(Row::Class { guid, name: class_label(&devs[list[0]]), count: list.len(), problems });
            if self.open.contains(&guid) || !q.is_empty() {
                rows.extend(list.into_iter().map(Row::Dev));
            }
        }
        self.rows = rows;
    }

    /// Build the rows again and show them, the counts and the selected device.
    fn show(&mut self) {
        self.build_rows();
        let searching = !self.query.trim().is_empty();
        let mut view = Vec::with_capacity(self.rows.len());
        for i in 0..self.rows.len() {
            let row = match &self.rows[i] {
                Row::Class { guid, name, count, problems } => {
                    let (guid, name, count, problems) = (*guid, name.clone(), *count, *problems);
                    let icon = self.icon(guid);
                    DevRow {
                        is_class: true,
                        name: name.into(),
                        extra: if problems > 0 { format!("{count}  \u{26a0} {problems}") } else { count.to_string() }.into(),
                        has_icon: icon.is_some(),
                        icon: icon.unwrap_or_default(),
                        open: self.open.contains(&guid) || searching,
                        selected: false,
                        badge: (problems > 0) as i32,
                        faded: false,
                        can_toggle: false,
                    }
                }
                Row::Dev(d) => {
                    let d = self.devices[*d].clone();
                    let icon = self.icon(d.class_guid);
                    DevRow {
                        is_class: false,
                        name: d.name.clone().into(),
                        extra: "".into(),
                        has_icon: icon.is_some(),
                        icon: icon.unwrap_or_default(),
                        open: false,
                        selected: self.sel.as_deref() == Some(d.instance_id.as_str()),
                        badge: badge(&d),
                        faded: !d.present || d.disabled(),
                        can_toggle: can_toggle(&d),
                    }
                }
            };
            view.push(row);
        }
        // Same number of rows: in place, so the list keeps its scroll position.
        if self.model.row_count() == view.len() {
            for (i, r) in view.into_iter().enumerate() {
                if self.model.row_data(i).as_ref() != Some(&r) {
                    self.model.set_row_data(i, r);
                }
            }
        } else {
            self.model.set_vec(view);
        }

        let shown: Vec<&Device> = self.devices.iter().filter(|d| self.show_hidden || !d.hidden).collect();
        let problems = shown.iter().filter(|d| d.has_problem()).count();
        let disabled = shown.iter().filter(|d| d.disabled()).count();
        self.ui.set_counts(
            format!("{}: {}   {}: {}   {}: {}", tr("Devices"), shown.len(), tr("With problems"), problems, tr("Disabled devices"), disabled).into(),
        );
        self.show_selected();
    }

    fn show_selected(&mut self) {
        let ui = self.ui.clone_strong();
        let Some(d) = self.selected() else {
            ui.set_has_selection(false);
            return;
        };
        ui.set_has_selection(true);
        if let Some(icon) = self.icon(d.class_guid) {
            ui.set_sel_icon(icon);
        }
        ui.set_sel_name(d.name.clone().into());
        ui.set_sel_class(class_label(&d).into());
        // Status, coloured like the badge: 0 neutral, 1 a problem, 2 working.
        let (status, kind) = if !d.present {
            (sys::problem_text(45), 0)
        } else if d.disabled() {
            (sys::problem_text(22), 0)
        } else if d.problem != 0 {
            (sys::problem_text(d.problem), 1)
        } else {
            (sys::problem_text(0), 2)
        };
        ui.set_sel_status(status.into());
        ui.set_sel_status_kind(kind);
        ui.set_sel_badge(badge(&d));
        ui.set_sel_disabled(d.disabled());
        ui.set_sel_can_toggle(can_toggle(&d));
        ui.set_uninstall_armed(self.armed.as_ref().is_some_and(|(id, t)| id == &d.instance_id && t.elapsed() < Duration::from_secs(5)));
        let fields: Vec<Info> = fields_of(&d).into_iter().map(|(k, v)| Info { label: k.into(), value: v.into() }).collect();
        ui.set_sel_fields(ModelRc::new(VecModel::from(fields)));
    }

    fn select(&mut self, id: Option<String>) {
        if self.sel != id {
            self.sel = id;
            self.armed = None;
            self.show();
        }
    }

    fn click(&mut self, i: usize) {
        match self.rows.get(i) {
            Some(Row::Class { guid, .. }) => {
                let guid = *guid;
                if !self.open.remove(&guid) {
                    self.open.insert(guid);
                }
                self.show();
            }
            Some(Row::Dev(d)) => {
                let id = self.devices[*d].instance_id.clone();
                self.select(Some(id));
            }
            None => {}
        }
    }

    /// Up / Down move through the devices shown.
    fn step(&mut self, by: i32) {
        let visible: Vec<usize> = self.rows.iter().filter_map(|r| if let Row::Dev(i) = r { Some(*i) } else { None }).collect();
        if visible.is_empty() {
            return;
        }
        let cur = self.sel.as_ref().and_then(|id| visible.iter().position(|&i| &self.devices[i].instance_id == id));
        let next = match cur {
            None => 0,
            Some(c) if by > 0 => (c + 1).min(visible.len() - 1),
            Some(c) => c.saturating_sub(1),
        };
        let id = self.devices[visible[next]].instance_id.clone();
        self.select(Some(id));
    }

    /// Uninstalling takes two clicks within five seconds.
    fn uninstall(&mut self) {
        let Some(d) = self.selected() else { return };
        let armed = self.armed.as_ref().is_some_and(|(id, t)| id == &d.instance_id && t.elapsed() < Duration::from_secs(5));
        if armed {
            self.armed = None;
            self.act(Action::Uninstall, Some(&d));
        } else {
            self.armed = Some((d.instance_id.clone(), Instant::now()));
        }
        self.show_selected();
    }

    fn toggle(&mut self) {
        let Some(d) = self.selected() else { return };
        if d.disabled() {
            self.act(Action::Enable, Some(&d));
        } else if d.present && d.disableable {
            self.act(Action::Disable, Some(&d));
        }
    }

    /// Every 200 ms: what the worker threads did, and what runs out with time.
    fn tick(&mut self) {
        let (devices, result, busy) = {
            let mut s = self.shared.lock().unwrap_or_else(|p| p.into_inner());
            let devices = (s.version != self.seen_version).then(|| (s.version, s.devices.clone().unwrap_or_default()));
            (devices, s.result.take(), s.busy)
        };
        if self.ui.get_busy() != busy {
            self.ui.set_busy(busy);
        }
        if let Some((ok, m)) = result {
            self.say(&m, !ok);
        }
        if let Some((version, devices)) = devices {
            self.seen_version = version;
            self.devices = devices;
            self.ui.set_loading(false);
            self.show();
        }
        if self.message.is_some_and(|t| t.elapsed() > Duration::from_secs(8)) {
            self.message = None;
            self.ui.set_message("".into());
        }
        if self.armed.as_ref().is_some_and(|(_, t)| t.elapsed() >= Duration::from_secs(5)) {
            self.armed = None;
            self.ui.set_uninstall_armed(false);
        }
    }
}

/// What the details panel lists about a device.
fn fields_of(d: &Device) -> Vec<(&'static str, String)> {
    let none = || "—".to_string();
    let or = |s: &str| if s.is_empty() { none() } else { s.to_string() };
    let mut fields: Vec<(&str, String)> = vec![
        (tr("Manufacturer"), or(&d.manufacturer)),
        (tr("Location"), or(&d.location)),
        (tr("Driver provider"), or(&d.driver_provider)),
        (tr("Driver version"), or(&d.driver_version)),
        (tr("Driver date"), or(&d.driver_date)),
        (tr("Service"), or(&d.service)),
        (tr("Device instance path"), d.instance_id.clone()),
        (tr("Hardware IDs"), if d.hardware_ids.is_empty() { none() } else { d.hardware_ids.join("\n") }),
    ];
    if d.class_guid != 0 {
        fields.push((tr("Class GUID"), sys::guid_string(d.class_guid)));
    }
    fields
}

/// The thread that reads the devices: now, on request, and every few seconds
/// (plugging something in shows up by itself).
fn spawn_reader(shared: Arc<Mutex<Shared>>) -> Sender<bool> {
    let (tx, rx) = channel::<bool>();
    std::thread::Builder::new()
        .name("delfin-devices".into())
        .spawn(move || {
            let mut all = false;
            let mut last_key = 0u64;
            loop {
                let list = sys::list(all);
                // Tell the window only when something about the devices changed.
                let key = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    all.hash(&mut h);
                    for d in &list {
                        (&d.instance_id, &d.name, d.problem, d.present, &d.driver_version).hash(&mut h);
                    }
                    h.finish()
                };
                {
                    let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
                    let first = st.devices.is_none();
                    st.devices = Some(list);
                    if first || key != last_key {
                        last_key = key;
                        st.version += 1;
                        crate::pace::nudge();
                    }
                }
                match rx.recv_timeout(Duration::from_secs(4)) {
                    Ok(a) => all = a,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => break,
                }
                while let Ok(a) = rx.try_recv() {
                    all = a;
                }
            }
        })
        .ok();
    tx
}

pub fn run() -> Result<(), slint::PlatformError> {
    // One window: a second start brings the open one to the front.
    let mutex = sys::wide("Local\\DelfinDeviceManager");
    unsafe {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        let h = windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, mutex.as_ptr());
        if !h.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            for title in TITLES {
                if let Some(w) = crate::shell::win::find_window(title) {
                    crate::shell::win::activate(w);
                }
            }
            return Ok(());
        }
    }

    let ui = DeviceManager::new()?;
    let title = tr("Device Manager");
    ui.set_texts(DevText {
        title: title.into(),
        search: tr("Search for a device…  (Ctrl+F)").into(),
        scan: tr("Scan for hardware changes").into(),
        show_hidden: tr("Show hidden devices").into(),
        collapse: tr("Collapse all").into(),
        expand: tr("Expand all").into(),
        select_hint: tr("Select a device to see its details.").into(),
        enable: tr("Enable device").into(),
        disable: tr("Disable device").into(),
        uninstall: tr("Uninstall device").into(),
        uninstall_sure: tr("Sure? Click again").into(),
        properties: tr("Properties (Windows)").into(),
        updates: tr("Driver updates").into(),
        copy_path: tr("Copy device instance path").into(),
        working: tr("Working…").into(),
    });
    ui.set_loading(true);
    let model = Rc::new(VecModel::<DevRow>::default());
    ui.set_rows(ModelRc::from(model.clone()));

    let shared = Arc::new(Mutex::new(Shared { devices: None, version: 0, result: None, busy: false }));
    let refresh = spawn_reader(shared.clone());
    let dm = Rc::new(RefCell::new(DevMgr {
        ui: ui.clone_strong(),
        model,
        shared,
        refresh,
        devices: Vec::new(),
        seen_version: 0,
        rows: Vec::new(),
        show_hidden: false,
        query: String::new(),
        open: HashSet::new(),
        auto_opened: HashSet::new(),
        sel: None,
        icons: HashMap::new(),
        armed: None,
        message: None,
    }));

    let d = dm.clone();
    ui.on_query_edited(move |q| {
        let mut d = d.borrow_mut();
        d.query = q.to_string();
        d.show();
    });
    let d = dm.clone();
    ui.on_hidden_toggled(move |on| {
        let mut d = d.borrow_mut();
        d.show_hidden = on;
        let _ = d.refresh.send(on);
        d.show();
    });
    let d = dm.clone();
    ui.on_scan(move || d.borrow_mut().act(Action::Scan, None));
    let d = dm.clone();
    ui.on_collapse_all(move || {
        let mut d = d.borrow_mut();
        d.open.clear();
        d.show();
    });
    let d = dm.clone();
    ui.on_expand_all(move || {
        let mut d = d.borrow_mut();
        let all: Vec<u128> = d.devices.iter().map(|x| x.class_guid).collect();
        d.open.extend(all);
        d.show();
    });
    let d = dm.clone();
    ui.on_row_clicked(move |i| d.borrow_mut().click(i.max(0) as usize));
    let d = dm.clone();
    ui.on_row_opened(move |i| {
        let d = d.borrow();
        if let Some(Row::Dev(x)) = d.rows.get(i.max(0) as usize) {
            open_properties(&d.devices[*x].instance_id);
        }
    });
    let d = dm.clone();
    ui.on_row_action(move |i, action| {
        let mut d = d.borrow_mut();
        let Some(Row::Dev(x)) = d.rows.get(i.max(0) as usize) else { return };
        let dev = d.devices[*x].clone();
        d.select(Some(dev.instance_id.clone()));
        match action {
            0 => d.toggle(),
            // From the menu: the first of the two clicks.
            1 => {
                d.armed = Some((dev.instance_id.clone(), Instant::now()));
                d.show_selected();
            }
            2 => d.act(Action::Scan, None),
            3 => open_properties(&dev.instance_id),
            _ => {
                crate::shellops::set_text(&dev.instance_id);
                d.say(tr("Copied."), false);
            }
        }
    });
    let d = dm.clone();
    ui.on_move(move |by| d.borrow_mut().step(by));
    let d = dm.clone();
    ui.on_toggle(move || d.borrow_mut().toggle());
    let d = dm.clone();
    ui.on_uninstall(move || d.borrow_mut().uninstall());
    let d = dm.clone();
    ui.on_properties(move || {
        if let Some(id) = &d.borrow().sel {
            open_properties(id);
        }
    });
    ui.on_updates(|| {
        let _ = std::process::Command::new("cmd.exe").args(["/c", "start", "", "ms-settings:windowsupdate-optionalupdates"]).spawn();
    });
    let d = dm.clone();
    ui.on_copy_field(move |i| {
        let mut d = d.borrow_mut();
        let Some(dev) = d.selected() else { return };
        if let Some((_, v)) = fields_of(&dev).into_iter().nth(i.max(0) as usize) {
            crate::shellops::set_text(&v);
            d.say(tr("Copied."), false);
        }
    });

    let d = dm.clone();
    let tick = crate::pace::start(200, 500, move || {
        if let Ok(mut d) = d.try_borrow_mut() {
            d.tick();
        }
        false
    });

    ui.window().set_size(slint::LogicalSize::new(1040.0, 680.0));
    crate::ui::centre(ui.window(), 1040.0, 680.0);
    crate::glass::dress(&ui);
    ui.show()?;
    crate::ui::own_title_bar(&ui, title);
    let r = slint::run_event_loop();
    drop(tick);
    r
}

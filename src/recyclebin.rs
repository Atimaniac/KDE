//! `delfin.exe --recyclebin`: the Recycle Bin (Explorer's own view can't open
//! without Explorer). What was deleted, from where and when; restore it,
//! delete it for good, or empty the whole bin.

use crate::i18n::{tr, trf};
use crate::ui::{BinRow, BinText, RecycleBin};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::OsString;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use trash::TrashItem;

struct Row {
    item: TrashItem,
    name: String,
    from: String,
    when: String,
    /// Bytes for a file, None for a folder (or not known yet).
    size: Option<u64>,
}

/// From the worker threads (listing the bin and changing it take a while).
enum Msg {
    Listed(Result<Vec<Row>, String>),
    Done(Result<String, String>),
}

#[derive(Clone, Copy, PartialEq)]
enum Confirm {
    DeleteSelected,
    Empty,
}

struct Bin {
    ui: RecycleBin,
    model: Rc<VecModel<BinRow>>,
    rows: Vec<Row>,
    sel: HashSet<OsString>,
    /// The row a Shift+click extends from.
    anchor: Option<usize>,
    tx: Sender<Msg>,
    busy: bool,
    loaded: bool,
    confirm: Option<Confirm>,
}

fn list() -> Result<Vec<Row>, String> {
    let items = trash::os_limited::list().map_err(|e| e.to_string())?;
    let mut rows: Vec<Row> = items
        .into_iter()
        .map(|item| {
            let size = trash::os_limited::metadata(&item).ok().and_then(|m| m.size.size());
            let when = chrono::DateTime::from_timestamp(item.time_deleted, 0)
                .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default();
            Row { name: item.name.to_string_lossy().into_owned(), from: item.original_parent.display().to_string(), when, size, item }
        })
        .collect();
    // Most recently deleted first.
    rows.sort_by(|a, b| b.item.time_deleted.cmp(&a.item.time_deleted).then_with(|| a.name.cmp(&b.name)));
    Ok(rows)
}

fn fmt_size(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

impl Bin {
    fn reload(&mut self) {
        if self.busy {
            return;
        }
        self.set_busy(true);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Listed(list()));
            crate::pace::nudge();
        });
    }

    /// Run `f` on a worker thread, then list the bin again.
    fn job(&mut self, f: impl FnOnce() -> Result<String, String> + Send + 'static) {
        self.set_busy(true);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Done(f()));
            crate::pace::nudge();
            let _ = tx.send(Msg::Listed(list()));
            crate::pace::nudge();
        });
    }

    fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
        self.ui.set_busy(busy);
        self.show_status();
    }

    fn selected(&self) -> Vec<TrashItem> {
        self.rows.iter().filter(|r| self.sel.contains(&r.item.id)).map(|r| r.item.clone()).collect()
    }

    fn restore(&mut self) {
        let items = self.selected();
        if items.is_empty() || self.busy {
            return;
        }
        let n = items.len();
        self.job(move || {
            trash::os_limited::restore_all(items).map(|_| trf("Restored {} item(s)", &[&n])).map_err(|e| match e {
                trash::Error::RestoreCollision { path, .. } => trf("Can't restore: {} already exists", &[&path.display()]),
                e => trf("Can't restore: {}", &[&e]),
            })
        });
    }

    fn purge(&mut self, items: Vec<TrashItem>) {
        if items.is_empty() {
            return;
        }
        let n = items.len();
        self.job(move || {
            trash::os_limited::purge_all(items).map(|_| trf("Deleted {} item(s) permanently", &[&n])).map_err(|e| trf("Can't delete: {}", &[&e]))
        });
    }

    /// Deleting for good can't be undone: ask first.
    fn ask(&mut self, c: Confirm) {
        let n = if c == Confirm::Empty { self.rows.len() } else { self.sel.len() };
        if n == 0 || self.busy {
            return;
        }
        self.confirm = Some(c);
        self.ui.set_confirm_heading(if c == Confirm::Empty { tr("Empty Recycle Bin") } else { tr("Delete permanently") }.into());
        self.ui.set_confirm_text(trf("Permanently delete {} item(s)? This can't be undone.", &[&n]).into());
    }

    fn answered(&mut self, yes: bool) {
        self.ui.set_confirm_heading("".into());
        let Some(c) = self.confirm.take() else { return };
        if yes {
            let items = if c == Confirm::Empty { self.rows.iter().map(|r| r.item.clone()).collect() } else { self.selected() };
            self.purge(items);
        }
    }

    fn view_row(&self, r: &Row) -> BinRow {
        BinRow {
            name: r.name.clone().into(),
            from: r.from.clone().into(),
            when: r.when.clone().into(),
            size: match r.size {
                Some(b) => fmt_size(b),
                None => tr("Folder").to_string(),
            }
            .into(),
            selected: self.sel.contains(&r.item.id),
        }
    }

    /// The whole list again (after the bin was read).
    fn show_rows(&mut self) {
        let rows: Vec<BinRow> = self.rows.iter().map(|r| self.view_row(r)).collect();
        self.model.set_vec(rows);
        let total: u64 = self.rows.iter().filter_map(|r| r.size).sum();
        self.ui.set_summary(trf("{} items · {}", &[&self.rows.len(), &fmt_size(total)]).into());
        let mut t = self.ui.get_texts();
        t.nothing = if self.loaded { tr("The Recycle Bin is empty.") } else { tr("Loading…") }.into();
        self.ui.set_texts(t);
        self.show_selection();
    }

    /// Only the rows whose mark changed (after a click).
    fn show_selection(&mut self) {
        for (i, r) in self.rows.iter().enumerate() {
            let on = self.sel.contains(&r.item.id);
            if let Some(mut row) = self.model.row_data(i) {
                if row.selected != on {
                    row.selected = on;
                    self.model.set_row_data(i, row);
                }
            }
        }
        self.ui.set_any_selected(!self.sel.is_empty());
        self.show_status();
    }

    fn show_status(&self) {
        let text = if self.busy {
            tr("Working…").to_string()
        } else if self.sel.is_empty() {
            tr("Select items to restore them or delete them for good. Ctrl+A selects all.").to_string()
        } else {
            trf("{} selected", &[&self.sel.len()])
        };
        self.ui.set_status(text.into());
    }

    fn message(&self, text: String, error: bool) {
        self.ui.set_message(text.into());
        self.ui.set_message_is_error(error);
    }

    fn click(&mut self, i: usize, ctrl: bool, shift: bool) {
        let Some(id) = self.rows.get(i).map(|r| r.item.id.clone()) else { return };
        match (ctrl, shift, self.anchor) {
            (_, true, Some(a)) => {
                let (from, to) = (a.min(i), a.max(i));
                if !ctrl {
                    self.sel.clear();
                }
                self.sel.extend(self.rows[from..=to.min(self.rows.len() - 1)].iter().map(|r| r.item.id.clone()));
            }
            (true, _, _) => {
                if !self.sel.remove(&id) {
                    self.sel.insert(id);
                }
                self.anchor = Some(i);
            }
            _ => {
                self.sel.clear();
                self.sel.insert(id);
                self.anchor = Some(i);
            }
        }
        self.show_selection();
    }

    fn receive(&mut self, m: Msg) {
        match m {
            Msg::Listed(r) => {
                self.loaded = true;
                match r {
                    Ok(rows) => {
                        let ids: HashSet<&OsString> = rows.iter().map(|r| &r.item.id).collect();
                        self.sel.retain(|id| ids.contains(id));
                        self.rows = rows;
                        self.anchor = None;
                    }
                    Err(e) => self.message(trf("Can't read the Recycle Bin: {}", &[&e]), true),
                }
                self.set_busy(false);
                self.show_rows();
            }
            Msg::Done(Ok(m)) => self.message(m, false),
            Msg::Done(Err(e)) => self.message(e, true),
        }
    }
}

pub fn run() -> Result<(), slint::PlatformError> {
    let title = tr("Recycle Bin");
    // One window: another start brings the open one forward.
    unsafe {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        let name = crate::shell::win::wide("Local\\DelfinRecycleBin");
        let h = windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if !h.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            if let Some(w) = crate::shell::win::find_window(title) {
                crate::shell::win::activate(w);
            }
            return Ok(());
        }
    }

    let ui = RecycleBin::new()?;
    ui.set_texts(BinText {
        title: title.into(),
        restore: tr("Restore").into(),
        delete: tr("Delete permanently").into(),
        empty: tr("Empty Recycle Bin").into(),
        name: tr("Name").into(),
        location: tr("Original location").into(),
        date: tr("Date deleted").into(),
        size: tr("Size").into(),
        nothing: tr("Loading…").into(),
        confirm_yes: tr("Delete").into(),
        confirm_no: tr("Cancel").into(),
    });
    let model = Rc::new(VecModel::<BinRow>::default());
    ui.set_rows(ModelRc::from(model.clone()));

    let (tx, rx): (Sender<Msg>, Receiver<Msg>) = channel();
    let bin = Rc::new(RefCell::new(Bin {
        ui: ui.clone_strong(),
        model,
        rows: Vec::new(),
        sel: HashSet::new(),
        anchor: None,
        tx,
        busy: false,
        loaded: false,
        confirm: None,
    }));

    let b = bin.clone();
    ui.on_row_clicked(move |i, ctrl, shift| b.borrow_mut().click(i.max(0) as usize, ctrl, shift));
    let b = bin.clone();
    ui.on_row_menu(move |i| {
        // Right-click on a row that isn't selected selects just that row.
        let mut b = b.borrow_mut();
        let i = i.max(0) as usize;
        if b.rows.get(i).is_some_and(|r| !b.sel.contains(&r.item.id)) {
            b.click(i, false, false);
        }
    });
    let b = bin.clone();
    ui.on_restore(move || b.borrow_mut().restore());
    let b = bin.clone();
    ui.on_delete(move || b.borrow_mut().ask(Confirm::DeleteSelected));
    let b = bin.clone();
    ui.on_empty(move || b.borrow_mut().ask(Confirm::Empty));
    let b = bin.clone();
    ui.on_answered(move |yes| b.borrow_mut().answered(yes));
    let b = bin.clone();
    ui.on_reload(move || b.borrow_mut().reload());
    let b = bin.clone();
    ui.on_select_all(move || {
        let mut b = b.borrow_mut();
        b.sel = b.rows.iter().map(|r| r.item.id.clone()).collect();
        b.show_selection();
    });

    // What the worker threads finished.
    let b = bin.clone();
    let poll = crate::pace::start(100, 500, move || {
        while let Ok(m) = rx.try_recv() {
            b.borrow_mut().receive(m);
        }
        false
    });

    bin.borrow_mut().reload();
    ui.window().set_size(slint::LogicalSize::new(860.0, 520.0));
    crate::ui::centre(ui.window(), 860.0, 520.0);
    crate::glass::dress(&ui);
    ui.show()?;
    crate::ui::own_title_bar(&ui, title);
    let r = slint::run_event_loop();
    // (The window holds the callbacks, which hold the bin, which holds the window.)
    drop(poll);
    r
}

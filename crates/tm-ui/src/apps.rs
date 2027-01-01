//! Processes & Apps view: grouped applications and process tree with sorting and search.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use gtk::glib;
#[allow(unused_imports)]
use gtk::prelude::*;
use tm_core::{ActionError, ProcInfo};

use crate::actions::{self, KillSignal, Priority};
use crate::dialogs;
use crate::format::{self, UnitPrefs};
use crate::row::{reconcile, ProcData, Row, RowKind};
use crate::settings::ProcColumns;

/// Desired node in the process tree.
#[derive(Clone, Debug)]
struct Node {
    key: String,
    kind: RowKind,
    data: ProcData,
    children: Vec<Node>,
    app_id: Option<String>,
}

thread_local! {
    static HEAT_ENABLED: Cell<bool> = const { Cell::new(true) };
    static HEAT_MEM_TOTAL: Cell<u64> = const { Cell::new(0) };
}

thread_local! {
    static ICON_CACHE: RefCell<HashMap<String, Option<String>>> = RefCell::new(HashMap::new());
    static ICON_PENDING: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static ICON_WAITERS: RefCell<HashMap<String, Vec<glib::WeakRef<Row>>>> = RefCell::new(HashMap::new());
}

/// Resolves an app icon off the UI thread and applies it to waiting rows.
fn request_icon(row: &Row, app_id: &str) {
    if let Some(hit) = ICON_CACHE.with(|c| c.borrow().get(app_id).cloned()) {
        if let Some(icon) = hit {
            row.set_icon(icon);
        }
        return;
    }
    ICON_WAITERS.with(|w| {
        w.borrow_mut()
            .entry(app_id.to_owned())
            .or_default()
            .push(row.downgrade());
    });
    let start = ICON_PENDING.with(|p| p.borrow_mut().insert(app_id.to_owned()));
    if !start {
        return;
    }
    let id = app_id.to_owned();
    glib::spawn_future_local(async move {
        let lookup = id.clone();
        let icon = gio::spawn_blocking(move || crate::actions::app_display(&lookup, "").1)
            .await
            .ok()
            .flatten();
        ICON_CACHE.with(|c| c.borrow_mut().insert(id.clone(), icon.clone()));
        ICON_PENDING.with(|p| p.borrow_mut().remove(&id));
        let waiters = ICON_WAITERS.with(|w| w.borrow_mut().remove(&id).unwrap_or_default());
        if let Some(icon) = icon {
            for w in waiters {
                if let Some(r) = w.upgrade() {
                    r.set_icon(icon.clone());
                }
            }
        }
    });
}

/// P2 heat coloring: cell background in the device color, alpha 0 at <= 10 %,
/// linear up to 0.14 at 100 %.
fn apply_heat(label: &gtk::Label, row: &Row, cpu: bool) {
    for i in 1..=7 {
        label.remove_css_class(&format!("heat-{}-{i}", if cpu { "cpu" } else { "mem" }));
    }
    if !HEAT_ENABLED.with(Cell::get) || row.kind() == RowKind::Section {
        return;
    }
    let d = row.proc();
    let frac = if cpu {
        d.cpu.map(|c| c / 100.0)
    } else {
        let total = HEAT_MEM_TOTAL.with(Cell::get);
        (total > 0).then_some(d.mem as f64 / total as f64)
    };
    let Some(frac) = frac else { return };
    if frac <= 0.10 {
        return;
    }
    let level = (((frac.min(1.0) - 0.10) / 0.90) * 7.0)
        .ceil()
        .clamp(1.0, 7.0) as i32;
    label.add_css_class(&format!("heat-{}-{level}", if cpu { "cpu" } else { "mem" }));
}

#[allow(clippy::type_complexity)]
fn sum(procs: &[&ProcInfo]) -> (Option<f64>, u64, u64, Option<u64>, Option<f64>, Option<u64>) {
    let mut cpu: Option<f64> = None;
    let mut mem = 0;
    let mut swap = 0;
    let mut disk: Option<u64> = None;
    let mut gpu: Option<f64> = None;
    let mut gpu_mem: Option<u64> = None;
    for p in procs {
        if let Some(c) = p.cpu_pct.filter(|v| v.is_finite()) {
            cpu = Some(cpu.unwrap_or(0.0) + f64::from(c));
        }
        mem += p.mem_bytes;
        swap += p.swap_bytes;
        if let Some(d) = p.disk_bps {
            disk = Some(disk.unwrap_or(0).saturating_add(d));
        }
        if let Some(g) = p.gpu_pct.filter(|v| v.is_finite()) {
            gpu = Some(gpu.unwrap_or(0.0) + f64::from(g));
        }
        if let Some(m) = p.gpu_mem_bytes {
            gpu_mem = Some(gpu_mem.unwrap_or(0).saturating_add(m));
        }
    }
    (cpu, mem, swap, disk, gpu, gpu_mem)
}

fn leaf(prefix: &str, p: &ProcInfo, children: Vec<Node>) -> Node {
    Node {
        key: format!("{prefix}:{}", p.pid),
        kind: RowKind::Item,
        data: ProcData {
            name: p.name.clone(),
            pid: Some(p.pid),
            pids: vec![p.pid],
            user: p.user.clone(),
            cmdline: p.cmdline.clone(),
            cpu: p.cpu_pct.filter(|v| v.is_finite()).map(f64::from),
            mem: p.mem_bytes,
            swap: p.swap_bytes,
            disk: p.disk_bps,
            gpu: p.gpu_pct.filter(|v| v.is_finite()).map(f64::from),
            gpu_mem: p.gpu_mem_bytes,
            count: 1,
        },
        children,
        app_id: None,
    }
}

/// Builds a parent/child subtree within a set of processes.
fn subtree(prefix: &str, members: &[&ProcInfo], pid: i32, seen: &mut HashSet<i32>) -> Vec<Node> {
    let mut out = Vec::new();
    for p in members.iter().filter(|p| p.ppid == pid) {
        if !seen.insert(p.pid) {
            continue;
        }
        let kids = subtree(prefix, members, p.pid, seen);
        out.push(leaf(prefix, p, kids));
    }
    out
}

fn build_tree(processes: &[ProcInfo]) -> Vec<Node> {
    let pids: HashSet<i32> = processes.iter().map(|p| p.pid).collect();

    // Apps: grouped by app_id.
    let mut groups: Vec<(String, Vec<&ProcInfo>)> = Vec::new();
    for p in processes.iter().filter(|p| p.app_id.is_some()) {
        let id = p.app_id.clone().unwrap_or_default();
        match groups.iter_mut().find(|(g, _)| *g == id) {
            Some((_, list)) => list.push(p),
            None => groups.push((id, vec![p])),
        }
    }
    let mut apps = Vec::new();
    for (id, members) in groups {
        let member_pids: HashSet<i32> = members.iter().map(|p| p.pid).collect();
        let roots: Vec<&&ProcInfo> = members
            .iter()
            .filter(|p| !member_pids.contains(&p.ppid))
            .collect();
        let fallback = roots
            .first()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| members[0].name.clone());
        let (name, _icon) = crate::actions::app_display(&id, &fallback);
        let prefix = format!("app:{id}");
        let mut children = Vec::new();
        let mut seen = HashSet::new();
        for r in &roots {
            seen.insert(r.pid);
            let kids = subtree(&prefix, &members, r.pid, &mut seen);
            children.push(leaf(&prefix, r, kids));
        }
        for m in &members {
            if !seen.contains(&m.pid) {
                seen.insert(m.pid);
                children.push(leaf(&prefix, m, vec![]));
            }
        }
        let (cpu, mem, swap, disk, gpu, gpu_mem) = sum(&members);
        let count = members.len();
        apps.push(Node {
            key: prefix.clone(),
            kind: RowKind::Group,
            data: ProcData {
                name,
                pid: if count == 1 {
                    Some(members[0].pid)
                } else {
                    None
                },
                pids: members.iter().map(|p| p.pid).collect(),
                cpu,
                mem,
                swap,
                disk,
                gpu,
                gpu_mem,
                count,
                ..Default::default()
            },
            children: if count > 1 { children } else { vec![] },
            app_id: Some(id.clone()),
        });
    }

    // Processes: full tree by ppid.
    let all: Vec<&ProcInfo> = processes.iter().collect();
    let mut seen = HashSet::new();
    let mut tree = Vec::new();
    for p in processes
        .iter()
        .filter(|p| p.ppid == 0 || !pids.contains(&p.ppid) || p.ppid == p.pid)
    {
        if !seen.insert(p.pid) {
            continue;
        }
        let kids = subtree("proc", &all, p.pid, &mut seen);
        tree.push(leaf("proc", p, kids));
    }
    for p in processes {
        if !seen.contains(&p.pid) {
            seen.insert(p.pid);
            tree.push(leaf("proc", p, vec![]));
        }
    }

    vec![
        Node {
            key: "section:apps".into(),
            kind: RowKind::Section,
            data: ProcData {
                name: "Apps".into(),
                count: apps.len(),
                ..Default::default()
            },
            children: apps,
            app_id: None,
        },
        Node {
            key: "section:procs".into(),
            kind: RowKind::Section,
            data: ProcData {
                name: "Processes".into(),
                count: processes.len(),
                ..Default::default()
            },
            children: tree,
            app_id: None,
        },
    ]
}

fn cell_strings(kind: RowKind, d: &ProcData, units: UnitPrefs) -> [String; 9] {
    if kind == RowKind::Section {
        return [
            format!("{} ({})", d.name, d.count),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ];
    }
    let name = if kind == RowKind::Group && d.count > 1 {
        format!("{} ({})", d.name, d.count)
    } else {
        d.name.clone()
    };
    [
        name,
        d.pid.map(|p| p.to_string()).unwrap_or_else(|| "–".into()),
        d.cpu
            .map(|c| format::percent_whole(c as f32))
            .unwrap_or_else(|| "–".into()),
        format::bytes_with(d.mem, units.mem),
        if d.swap == 0 {
            "–".into()
        } else {
            format::bytes_with(d.swap, units.mem)
        },
        match d.disk {
            None => "–".into(),
            Some(0) => "0 B/s".into(),
            Some(v) => format::disk_rate(v),
        },
        d.gpu
            .map(|g| format::percent_whole(g as f32))
            .unwrap_or_else(|| format::NA.into()),
        d.gpu_mem
            .map(|b| format::bytes_with(b, units.mem))
            .unwrap_or_else(|| format::NA.into()),
        d.user.clone().unwrap_or_else(|| "–".into()),
    ]
}

fn apply(row: &Row, n: &Node, units: UnitPrefs) {
    row.set_proc(n.data.clone());
    let c = cell_strings(n.kind, &n.data, units);
    row.set_cells_9([
        &c[0], &c[1], &c[2], &c[3], &c[4], &c[5], &c[6], &c[7], &c[8],
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortCol {
    Name,
    Pid,
    Cpu,
    Mem,
    Swap,
    Disk,
    Gpu,
    GpuMem,
    User,
}

/// Column definitions in display order: (column, title, row property, fixed width).
const COLUMN_DEFS: [(SortCol, &str, &str, i32); 9] = [
    (SortCol::Name, "Name", "c0", 200),
    (SortCol::Pid, "PID", "c1", 72),
    (SortCol::User, "User", "c8", 104),
    (SortCol::Cpu, "CPU", "c2", 76),
    (SortCol::Mem, "Memory", "c3", 112),
    (SortCol::Swap, "Swap", "c4", 104),
    (SortCol::Disk, "Disk", "c5", 104),
    (SortCol::Gpu, "GPU", "c6", 76),
    (SortCol::GpuMem, "GPU memory", "c7", 116),
];

/// Persisted layout of the process table: order, widths and sort.
#[derive(Clone, Debug, PartialEq)]
pub struct TableState {
    pub order: Vec<String>,
    pub widths: Vec<(String, i32)>,
    pub sort: String,
    pub sort_desc: bool,
}

impl SortCol {
    pub fn key(self) -> &'static str {
        match self {
            SortCol::Name => "name",
            SortCol::Pid => "pid",
            SortCol::User => "user",
            SortCol::Cpu => "cpu",
            SortCol::Mem => "mem",
            SortCol::Swap => "swap",
            SortCol::Disk => "disk",
            SortCol::Gpu => "gpu",
            SortCol::GpuMem => "gpu_mem",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        COLUMN_DEFS
            .iter()
            .map(|(c, ..)| *c)
            .find(|c| c.key() == key)
    }

    fn visible(self, c: &ProcColumns) -> bool {
        match self {
            SortCol::Name => true,
            SortCol::Pid => c.pid,
            SortCol::User => c.user,
            SortCol::Cpu => c.cpu,
            SortCol::Mem => c.mem,
            SortCol::Swap => c.swap,
            SortCol::Disk => c.disk,
            SortCol::Gpu => c.gpu,
            SortCol::GpuMem => c.gpu_mem,
        }
    }

    fn set_visible(self, c: &mut ProcColumns, value: bool) {
        match self {
            SortCol::Name => {}
            SortCol::Pid => c.pid = value,
            SortCol::User => c.user = value,
            SortCol::Cpu => c.cpu = value,
            SortCol::Mem => c.mem = value,
            SortCol::Swap => c.swap = value,
            SortCol::Disk => c.disk = value,
            SortCol::Gpu => c.gpu = value,
            SortCol::GpuMem => c.gpu_mem = value,
        }
    }
}

/// Direction-aware option comparison that always places `None` (N/A / –) last.
pub fn cmp_opt_dir<T: PartialOrd>(a: Option<T>, b: Option<T>, desc: bool) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => {
            let ord = x.partial_cmp(&y).unwrap_or(Ordering::Equal);
            if desc {
                ord.reverse()
            } else {
                ord
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn compare(a: &ProcData, b: &ProcData, col: SortCol, desc: bool) -> Ordering {
    let primary = match col {
        SortCol::Name => {
            let o = a.name.to_lowercase().cmp(&b.name.to_lowercase());
            if desc {
                o.reverse()
            } else {
                o
            }
        }
        SortCol::Pid => cmp_opt_dir(a.pid, b.pid, desc),
        SortCol::Cpu => cmp_opt_dir(a.cpu, b.cpu, desc),
        SortCol::Mem => {
            let o = a.mem.cmp(&b.mem);
            if desc {
                o.reverse()
            } else {
                o
            }
        }
        SortCol::Swap => {
            let o = a.swap.cmp(&b.swap);
            if desc {
                o.reverse()
            } else {
                o
            }
        }
        SortCol::Disk => cmp_opt_dir(a.disk, b.disk, desc),
        SortCol::Gpu => cmp_opt_dir(a.gpu, b.gpu, desc),
        SortCol::GpuMem => cmp_opt_dir(a.gpu_mem, b.gpu_mem, desc),
        SortCol::User => {
            let key = |d: &ProcData| d.user.as_ref().map(|u| u.to_lowercase());
            cmp_opt_dir(key(a), key(b), desc)
        }
    };
    primary
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.pid.cmp(&b.pid))
}

fn sort_nodes(nodes: &mut [Node], col: SortCol, desc: bool) {
    nodes.sort_by(|a, b| compare(&a.data, &b.data, col, desc));
    for n in nodes.iter_mut() {
        sort_nodes(&mut n.children, col, desc);
    }
}

/// Updates row objects in place and reconciles child stores.
fn sync_level(
    store: &gio::ListStore,
    nodes: &[Node],
    registry: &mut HashMap<String, Row>,
    units: UnitPrefs,
) {
    let mut desired = Vec::with_capacity(nodes.len());
    for n in nodes {
        let row = registry
            .entry(n.key.clone())
            .or_insert_with(|| {
                let row = Row::new(&n.key, n.kind);
                // Create the child store before the row enters the model so the
                // TreeListModel sees it as expandable even if children arrive later.
                if n.kind != RowKind::Item || !n.children.is_empty() {
                    row.ensure_children();
                }
                row
            })
            .clone();
        apply(&row, n, units);
        if let Some(id) = &n.app_id {
            if row.app_id() != *id {
                row.set_app_id(id);
                request_icon(&row, id);
            }
        }
        if !n.children.is_empty() {
            let child_store = row.ensure_children();
            sync_level(&child_store, &n.children, registry, units);
        } else if let Some(child_store) = row.children() {
            if child_store.n_items() > 0 {
                child_store.remove_all();
            }
        }
        desired.push(row);
    }
    reconcile(store, &desired);
}

fn collect_keys(nodes: &[Node]) -> HashSet<String> {
    let mut out = HashSet::new();
    fn walk(nodes: &[Node], out: &mut HashSet<String>) {
        for n in nodes {
            out.insert(n.key.clone());
            walk(&n.children, out);
        }
    }
    walk(nodes, &mut out);
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KillMode {
    Terminate,
    Kill,
}

fn job_result(result: &str) -> &str {
    match result {
        "failed" => "failed",
        "dependency" => "dependency failed",
        "timeout" => "timed out",
        "canceled" => "canceled",
        "skipped" => "skipped",
        other => other,
    }
}

pub fn describe(e: &ActionError) -> String {
    match e {
        ActionError::PermissionDenied => "Permission denied".into(),
        ActionError::NotFound => "No longer running".into(),
        ActionError::Unsupported => "This action is not available".into(),
        ActionError::BusUnavailable(_) => "D-Bus unavailable".into(),
        ActionError::JobFailed { result } => {
            format!("Action failed ({})", job_result(result))
        }
        ActionError::Other(s) if s == "refused" => {
            "Cannot end this process (system or own process)".into()
        }
        ActionError::Other(s) => s.clone(),
    }
}

fn row_of(obj: &glib::Object) -> Option<Row> {
    if let Some(r) = obj.downcast_ref::<gtk::TreeListRow>() {
        r.item().and_downcast::<Row>()
    } else {
        obj.clone().downcast::<Row>().ok()
    }
}

/// True when the point (in view coordinates) lies on the column header row.
fn header_at(view: &gtk::ColumnView, x: f64, y: f64) -> bool {
    let mut w = view.pick(x, y, gtk::PickFlags::DEFAULT);
    while let Some(cur) = w {
        if cur.css_name() == "header" {
            return true;
        }
        if cur == *view.upcast_ref::<gtk::Widget>() {
            break;
        }
        w = cur.parent();
    }
    false
}

/// Pause indicator displayed over the process table header without resizing columns.
struct PauseHeader {
    root: gtk::Box,
    title: gtk::Label,
    line: gtk::Box,
    arrow: gtk::Image,
    target: RefCell<Option<gtk::Widget>>,
    hidden: RefCell<Option<gtk::Widget>>,
    stacked: Cell<bool>,
}

impl PauseHeader {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_can_target(false);
        root.set_visible(false);
        let title = gtk::Label::new(None);
        title.add_css_class("sort-paused-title");
        title.set_xalign(1.0);
        title.set_margin_end(12);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 3);
        line.set_valign(gtk::Align::Center);
        let label = gtk::Label::new(Some("Paused"));
        label.add_css_class("sort-paused");
        let arrow = gtk::Image::from_icon_name("pan-down-symbolic");
        arrow.add_css_class("sort-paused-arrow");
        arrow.set_pixel_size(12);
        line.append(&label);
        line.append(&arrow);
        title.set_vexpand(true);
        title.set_valign(gtk::Align::End);
        line.set_vexpand(true);
        line.set_valign(gtk::Align::Center);
        root.append(&title);
        root.append(&line);
        Self {
            root,
            title,
            line,
            arrow,
            target: RefCell::new(None),
            hidden: RefCell::new(None),
            stacked: Cell::new(false),
        }
    }
}

pub struct AppsView {
    pub root: gtk::Box,
    pub search: gtk::SearchEntry,
    root_store: gio::ListStore,
    registry: RefCell<HashMap<String, Row>>,
    selection: gtk::SingleSelection,
    empty: crate::empty::EmptyState,
    columns: Vec<(SortCol, gtk::ColumnViewColumn)>,
    view: gtk::ColumnView,
    columns_btn: glib::WeakRef<gtk::Button>,
    column_checks: RefCell<Vec<(SortCol, gtk::CheckButton)>>,
    chooser_list: RefCell<Option<gtk::Box>>,
    column_popover: gtk::Popover,
    context_popover: RefCell<Option<gtk::PopoverMenu>>,
    proc_columns: Cell<ProcColumns>,
    syncing_checks: Cell<bool>,
    #[allow(clippy::type_complexity)]
    on_columns_changed: RefCell<Option<Box<dyn Fn(ProcColumns)>>>,
    #[allow(clippy::type_complexity)]
    on_table_changed: RefCell<Option<Box<dyn Fn(TableState)>>>,
    column_order: RefCell<Vec<SortCol>>,
    applying_table: Cell<bool>,
    /// Sorting is paused while a menu is open or Ctrl is held.
    sort_paused: Cell<bool>,
    pause_header: PauseHeader,
    ctrl_held: Cell<bool>,
    menu_open: Cell<u32>,
    frozen_order: RefCell<Vec<String>>,
    sort: RefCell<(SortCol, bool)>,
    query: Rc<RefCell<String>>,
    filter: gtk::CustomFilter,
    tree: gtk::TreeListModel,
    priv_banner: gtk::Box,
    show_all_btn: gtk::Button,
    details_btn: gtk::Button,
    terminate_btn: gtk::Button,
    kill_btn: gtk::Button,
    units: Cell<UnitPrefs>,
    highlight: Cell<bool>,
    mem_total: Cell<u64>,
    summary: gtk::Label,
    toast: Box<dyn Fn(String)>,
    #[allow(clippy::type_complexity)]
    on_priv_changed: RefCell<Option<Box<dyn Fn(bool)>>>,
    window: glib::WeakRef<gtk::Window>,
    last: RefCell<Vec<ProcInfo>>,
    ticks: Cell<u64>,
    expanded_once: Cell<bool>,
}

impl AppsView {
    pub fn new(window: &impl IsA<gtk::Window>, toast: impl Fn(String) + 'static) -> Rc<Self> {
        let root_store = gio::ListStore::new::<Row>();
        let tree = gtk::TreeListModel::new(root_store.clone(), false, false, |obj| {
            let row = obj.downcast_ref::<Row>()?;
            let children = row.children()?;
            Some(children.upcast())
        });

        let query = Rc::new(RefCell::new(String::new()));
        let q = query.clone();
        let filter = gtk::CustomFilter::new(move |obj| {
            let needle = q.borrow().to_lowercase();
            if needle.is_empty() {
                return true;
            }
            let Some(tlr) = obj.downcast_ref::<gtk::TreeListRow>() else {
                return true;
            };
            let Some(row) = tlr.item().and_downcast::<Row>() else {
                return true;
            };
            if row.kind() == RowKind::Section {
                return true;
            }
            if row.c0().to_lowercase().contains(&needle) || row.c1().contains(&needle) {
                return true;
            }
            fn has_match(row: &Row, needle: &str) -> bool {
                let Some(store) = row.children() else {
                    return false;
                };
                for i in 0..store.n_items() {
                    if let Some(r) = store.item(i).and_downcast::<Row>() {
                        if r.c0().to_lowercase().contains(needle)
                            || r.c1().contains(needle)
                            || has_match(&r, needle)
                        {
                            return true;
                        }
                    }
                }
                false
            }
            if has_match(&row, &needle) {
                return true;
            }
            let mut parent = tlr.parent();
            while let Some(p) = parent {
                if let Some(r) = p.item().and_downcast::<Row>() {
                    if r.kind() != RowKind::Section && r.c0().to_lowercase().contains(&needle) {
                        return true;
                    }
                }
                parent = p.parent();
            }
            false
        });
        let filtered = gtk::FilterListModel::new(Some(tree.clone()), Some(filter.clone()));
        let selection = gtk::SingleSelection::new(Some(filtered));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);

        let view = gtk::ColumnView::new(Some(selection.clone()));
        view.add_css_class("data-view");
        view.set_show_column_separators(false);
        view.set_show_row_separators(false);

        let mut columns = Vec::new();
        for (col, title, prop, width) in COLUMN_DEFS.iter() {
            let expand = *col == SortCol::Name;
            let factory = gtk::SignalListItemFactory::new();
            let is_name = expand;
            let numeric = !expand && *col != SortCol::User;
            let is_cpu = *col == SortCol::Cpu;
            factory.connect_setup(move |_, item| {
                let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                let label = gtk::Label::new(None);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                if numeric {
                    label.set_xalign(1.0);
                    label.set_margin_end(0);
                    label.add_css_class("num");
                } else {
                    label.set_xalign(0.0);
                }
                if is_cpu {
                    label.set_tooltip_text(Some("Share of total CPU capacity"));
                }
                if is_name {
                    let cell = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                    let icon = gtk::Image::new();
                    icon.set_pixel_size(16);
                    icon.add_css_class("app-icon");
                    icon.set_visible(false);
                    cell.append(&icon);
                    cell.append(&label);
                    let expander = gtk::TreeExpander::new();
                    expander.set_child(Some(&cell));
                    item.set_child(Some(&expander));
                } else {
                    item.set_child(Some(&label));
                }
            });
            let prop = prop.to_string();
            factory.connect_bind(move |_, item| {
                let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                let Some(tlr) = item.item().and_downcast::<gtk::TreeListRow>() else {
                    return;
                };
                let Some(row) = tlr.item().and_downcast::<Row>() else {
                    return;
                };
                let label = if is_name {
                    let Some(exp) = item.child().and_downcast::<gtk::TreeExpander>() else {
                        return;
                    };
                    exp.set_list_row(Some(&tlr));
                    let Some(cell) = exp.child().and_downcast::<gtk::Box>() else {
                        return;
                    };
                    let Some(icon) = cell.first_child().and_downcast::<gtk::Image>() else {
                        return;
                    };
                    let Some(label) = icon.next_sibling().and_downcast::<gtk::Label>() else {
                        return;
                    };
                    let ib = row
                        .bind_property("icon", &icon, "visible")
                        .transform_to(|_, v: String| Some((!v.is_empty()).to_value()))
                        .sync_create()
                        .build();
                    let isrc = row
                        .bind_property("icon", &icon, "icon-name")
                        .sync_create()
                        .build();
                    unsafe {
                        item.set_data("tm-icon-binding", ib);
                        item.set_data("tm-icon-src", isrc);
                    }
                    label
                } else {
                    let Some(label) = item.child().and_downcast::<gtk::Label>() else {
                        return;
                    };
                    label
                };
                for (kind, class) in [
                    (RowKind::Section, "section-cell"),
                    (RowKind::Group, "group-cell"),
                ] {
                    if row.kind() == kind {
                        label.add_css_class(class);
                    } else {
                        label.remove_css_class(class);
                    }
                }
                if !is_cpu {
                    crate::theme::bind_tooltip(&label);
                }
                if is_cpu || prop == "c3" {
                    apply_heat(&label, &row, is_cpu);
                }
                let binding = row
                    .bind_property(&prop, &label, "label")
                    .sync_create()
                    .build();
                unsafe {
                    item.set_data("tm-binding", binding);
                }
            });
            factory.connect_unbind(|_, item| {
                let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                let binding = unsafe { item.steal_data::<glib::Binding>("tm-binding") };
                if let Some(b) = binding {
                    b.unbind();
                }
            });
            let column = gtk::ColumnViewColumn::new(Some(title), Some(factory));
            column.set_resizable(true);
            if expand {
                column.set_expand(true);
            }
            column.set_fixed_width(*width);
            // Sorter makes column headers clickable; actual sorting runs in rebuild().
            column.set_sorter(Some(&gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal)));
            view.append_column(&column);
            columns.push((*col, column));
        }

        // Quiet inline hint when other users' process metrics are hidden.
        let priv_banner = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        priv_banner.add_css_class("priv-banner");
        let priv_label = gtk::Label::new(Some("Some values for other users' processes are hidden"));
        priv_label.set_xalign(0.0);
        priv_label.set_hexpand(true);
        priv_label.add_css_class("hint");
        let show_all_btn = gtk::Button::with_label("Show all");
        show_all_btn.add_css_class("action");
        show_all_btn.set_tooltip_text(Some(
            "Request administrator permission to read other users' process metrics",
        ));
        priv_banner.append(&priv_label);
        priv_banner.append(&show_all_btn);
        priv_banner.set_visible(false);

        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&view));
        scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        let empty = crate::empty::EmptyState::new("Clear search");
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scroll));
        overlay.add_overlay(&empty.root);
        let scroll = overlay;
        crate::theme::align_numeric_headers(
            &view,
            &[1, 3, 4, 5, 6, 7, 8],
            Some((3, "Share of total CPU capacity")),
        );
        scroll.set_vexpand(true);
        scroll.set_hexpand(true);
        scroll.add_css_class("table-scroll");
        scroll.set_overflow(gtk::Overflow::Hidden);
        view.set_overflow(gtk::Overflow::Hidden);

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search apps and processes"));
        search.set_hexpand(true);

        let details_btn = gtk::Button::with_label("Details");
        details_btn.add_css_class("action");
        details_btn.set_sensitive(false);
        details_btn.set_tooltip_text(Some("Show process details"));

        let terminate_btn = gtk::Button::with_label("End");
        terminate_btn.add_css_class("action");
        let kill_btn = gtk::Button::with_label("Force end");
        kill_btn.add_css_class("action");
        kill_btn.add_css_class("danger");
        terminate_btn.set_sensitive(false);
        kill_btn.set_sensitive(false);

        let summary = gtk::Label::new(None);
        summary.set_xalign(0.0);
        summary.add_css_class("summary");
        summary.set_hexpand(true);

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        bar.add_css_class("action-bar");
        bar.append(&summary);
        bar.append(&details_btn);
        bar.append(&terminate_btn);
        bar.append(&kill_btn);

        let columns_btn = gtk::Button::with_label("Columns");
        columns_btn.add_css_class("action");
        columns_btn.set_tooltip_text(Some("Choose visible columns"));
        bar.append(&columns_btn);

        let expand_btn = gtk::Button::with_label("Expand all");
        expand_btn.add_css_class("action");
        expand_btn.set_tooltip_text(Some("Expand all groups"));
        let collapse_btn = gtk::Button::with_label("Collapse all");
        collapse_btn.add_css_class("action");
        collapse_btn.set_tooltip_text(Some("Collapse all groups"));
        bar.append(&collapse_btn);
        bar.append(&expand_btn);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("page");
        root.append(&priv_banner);
        root.append(&scroll);
        root.append(&bar);

        let wref = glib::WeakRef::new();
        wref.set(Some(&window.clone().upcast::<gtk::Window>()));

        let this = Rc::new(Self {
            root,
            search: search.clone(),
            root_store,
            registry: RefCell::new(HashMap::new()),
            selection: selection.clone(),
            empty,
            columns,
            view: view.clone(),
            columns_btn: columns_btn.downgrade(),
            column_checks: RefCell::new(Vec::new()),
            chooser_list: RefCell::new(None),
            column_popover: gtk::Popover::new(),
            context_popover: RefCell::new(None),
            proc_columns: Cell::new(ProcColumns::default()),
            syncing_checks: Cell::new(false),
            on_columns_changed: RefCell::new(None),
            on_table_changed: RefCell::new(None),
            column_order: RefCell::new(COLUMN_DEFS.iter().map(|(c, ..)| *c).collect()),
            applying_table: Cell::new(false),
            sort_paused: Cell::new(false),
            pause_header: PauseHeader::new(),
            ctrl_held: Cell::new(false),
            menu_open: Cell::new(0),
            frozen_order: RefCell::new(Vec::new()),
            sort: RefCell::new((SortCol::Mem, true)),
            query,
            filter,
            tree,
            priv_banner,
            show_all_btn: show_all_btn.clone(),
            details_btn: details_btn.clone(),
            terminate_btn: terminate_btn.clone(),
            kill_btn: kill_btn.clone(),
            units: Cell::new(UnitPrefs::default()),
            highlight: Cell::new(true),
            mem_total: Cell::new(0),
            summary,
            toast: Box::new(toast),
            on_priv_changed: RefCell::new(None),
            window: wref,
            last: RefCell::new(Vec::new()),
            ticks: Cell::new(0),
            expanded_once: Cell::new(false),
        });

        // Overlay keeps column widths and the table itself unchanged while paused.
        if let Some(overlay) = this
            .view
            .ancestor(gtk::Overlay::static_type())
            .and_downcast::<gtk::Overlay>()
        {
            overlay.add_overlay(&this.pause_header.root);
            let weak = Rc::downgrade(&this);
            overlay.connect_get_child_position(move |overlay, child| {
                let t = weak.upgrade()?;
                let ph = &t.pause_header;
                if child != ph.root.upcast_ref::<gtk::Widget>() {
                    return None;
                }
                let indicator = ph.target.borrow().clone()?;
                let bx = indicator.parent()?;
                let button = bx.parent()?;
                if ph.stacked.get() {
                    let bounds = bx.compute_bounds(overlay)?;
                    #[allow(deprecated)]
                    let alloc = button.allocation();
                    let horizontal_padding = (alloc.width() - button.width()).max(0);
                    let vertical_padding = (alloc.height() - button.height()).max(0);
                    let x = bounds.x().round() as i32 - horizontal_padding / 2;
                    let y = bounds.y().round() as i32 - vertical_padding / 2;
                    return Some(gtk::gdk::Rectangle::new(
                        x,
                        y,
                        alloc.width(),
                        alloc.height(),
                    ));
                }
                let bounds = indicator.compute_bounds(overlay)?;
                let (min_w, nat_w, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
                let width = nat_w.max(min_w);
                let (min_h, nat_h, _, _) = child.measure(gtk::Orientation::Vertical, width);
                let height = nat_h.max(min_h);
                let x = (bounds.x() + bounds.width()).round() as i32 + 4;
                let y = (bounds.y() + (bounds.height() - height as f32) / 2.0).round() as i32;
                Some(gtk::gdk::Rectangle::new(x, y, width, height))
            });
        }

        // Default sort: Memory descending.
        if let Some((_, mem)) = this.columns.iter().find(|(c, _)| *c == SortCol::Mem) {
            view.sort_by_column(Some(mem), gtk::SortType::Descending);
        }

        if let Some(sorter) = view.sorter().and_downcast::<gtk::ColumnViewSorter>() {
            let t = Rc::downgrade(&this);
            sorter.connect_changed(move |s, _| {
                let Some(t) = t.upgrade() else { return };
                let Some(col) = s.primary_sort_column() else {
                    return;
                };
                if let Some((kind, _)) = t.columns.iter().find(|(_, c)| *c == col) {
                    let mut desc = s.primary_sort_order() == gtk::SortType::Descending;
                    let (prev, _) = *t.sort.borrow();
                    let numeric = !matches!(kind, SortCol::Name | SortCol::User);
                    // Numeric columns sort descending on first click.
                    if numeric && prev != *kind && !desc && !t.applying_table.get() {
                        t.view.sort_by_column(Some(&col), gtk::SortType::Descending);
                        return;
                    }
                    desc = s.primary_sort_order() == gtk::SortType::Descending;
                    *t.sort.borrow_mut() = (*kind, desc);
                    t.sync_pause_label();
                    t.rebuild();
                    t.notify_table();
                }
            });
        }

        // Persist column widths when the user resizes a column.
        for (_, column) in &this.columns {
            let t = Rc::downgrade(&this);
            column.connect_fixed_width_notify(move |_| {
                if let Some(t) = t.upgrade() {
                    t.notify_table();
                }
            });
        }

        {
            let t = Rc::downgrade(&this);
            selection.connect_selected_item_notify(move |_| {
                if let Some(t) = t.upgrade() {
                    t.update_buttons();
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            search.connect_search_changed(move |e| {
                if let Some(t) = t.upgrade() {
                    t.set_query(&e.text());
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            this.empty.button.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.search.set_text("");
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            show_all_btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.set_privileged_reads(true);
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            details_btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.show_selected_details();
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            terminate_btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.end_selected(KillMode::Terminate);
                }
            });
        }
        // Right-click context menu on the process table.
        {
            let action_group = gio::SimpleActionGroup::new();
            let add_act = |name: &str, f: fn(&Rc<Self>)| {
                let act = gio::SimpleAction::new(name, None);
                let weak = Rc::downgrade(&this);
                act.connect_activate(move |_, _| {
                    if let Some(t) = weak.upgrade() {
                        f(&t);
                    }
                });
                action_group.add_action(&act);
            };
            add_act("details", |t| t.show_selected_details());
            add_act("end", |t| t.end_selected(KillMode::Terminate));
            add_act("kill", |t| t.end_selected(KillMode::Kill));
            add_act("open-location", |t| t.open_selected_location());
            add_act("copy-pid", |t| t.copy_selected_pid());
            add_act("copy-cmd", |t| t.copy_selected_cmdline());
            view.insert_action_group("proc", Some(&action_group));

            let menu = gio::Menu::new();
            let sec_details = gio::Menu::new();
            let details_item = gio::MenuItem::new(Some("Details"), Some("proc.details"));
            details_item.set_attribute_value("accel", Some(&"Return".to_variant()));
            sec_details.append_item(&details_item);
            menu.append_section(None, &sec_details);
            let priority_action = gio::SimpleAction::new("priority", Some(glib::VariantTy::STRING));
            {
                let weak = Rc::downgrade(&this);
                priority_action.connect_activate(move |_, param| {
                    let Some(key) = param.and_then(|p| p.str()) else {
                        return;
                    };
                    if let Some(t) = weak.upgrade() {
                        if key == "custom" {
                            t.show_custom_priority();
                        } else if let Some(p) = Priority::from_key(key) {
                            t.change_priority(p.nice());
                        }
                    }
                });
            }
            action_group.add_action(&priority_action);

            let sec_actions = gio::Menu::new();
            let end_item = gio::MenuItem::new(Some("End"), Some("proc.end"));
            end_item.set_attribute_value("accel", Some(&"Delete".to_variant()));
            sec_actions.append_item(&end_item);
            let kill_item = gio::MenuItem::new(Some("Force end"), Some("proc.kill"));
            kill_item.set_attribute_value("accel", Some(&"<Shift>Delete".to_variant()));
            sec_actions.append_item(&kill_item);
            let prio = gio::Menu::new();
            for p in Priority::ALL {
                let item = gio::MenuItem::new(Some(&p.menu_label()), None);
                item.set_action_and_target_value(
                    Some("proc.priority"),
                    Some(&p.key().to_variant()),
                );
                prio.append_item(&item);
            }
            let custom = gio::MenuItem::new(Some("Custom…"), None);
            custom.set_action_and_target_value(Some("proc.priority"), Some(&"custom".to_variant()));
            let custom_section = gio::Menu::new();
            custom_section.append_item(&custom);
            prio.append_section(None, &custom_section);
            sec_actions.append_submenu(Some("Change priority"), &prio);
            menu.append_section(None, &sec_actions);
            let sec_util = gio::Menu::new();
            sec_util.append(Some("Open file location"), Some("proc.open-location"));
            let copy_pid = gio::MenuItem::new(Some("Copy PID"), Some("proc.copy-pid"));
            copy_pid.set_attribute_value("accel", Some(&"<Control>c".to_variant()));
            sec_util.append_item(&copy_pid);
            sec_util.append(Some("Copy command line"), Some("proc.copy-cmd"));
            menu.append_section(None, &sec_util);

            let popover = gtk::PopoverMenu::from_model(Some(&menu));
            popover.set_parent(&view);
            popover.set_has_arrow(false);
            *this.context_popover.borrow_mut() = Some(popover.clone());
            let pop_destroy = popover.clone();
            view.connect_destroy(move |_| pop_destroy.unparent());

            let gesture = gtk::GestureClick::new();
            gesture.set_button(3);
            let weak = Rc::downgrade(&this);
            gesture.connect_pressed(move |_, _, x, y| {
                let Some(t) = weak.upgrade() else { return };
                if t.selected_row().is_some() {
                    popover
                        .set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                    popover.popup();
                }
            });
            view.add_controller(gesture);
            let popover_for_pause = (*this.context_popover.borrow()).clone().unwrap();
            let weak = Rc::downgrade(&this);
            popover_for_pause.connect_closed(move |_| {
                if let Some(t) = weak.upgrade() {
                    t.menu_closed();
                }
            });
            let weak = Rc::downgrade(&this);
            popover_for_pause.connect_visible_notify(move |p| {
                if p.is_visible() {
                    if let Some(t) = weak.upgrade() {
                        t.menu_opened();
                    }
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            kill_btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.end_selected(KillMode::Kill);
                }
            });
        }

        // Column chooser popover (Columns button and header right-click).
        {
            let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
            content.add_css_class("column-chooser");
            content.set_size_request(240, -1);
            let title = gtk::Label::new(Some("Columns"));
            title.set_xalign(0.0);
            title.add_css_class("graph-title");
            content.append(&title);
            let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
            list.add_css_class("column-chooser-list");
            content.append(&list);
            *this.chooser_list.borrow_mut() = Some(list);
            let reset = gtk::Button::with_label("Reset to default");
            reset.add_css_class("action");
            reset.set_margin_top(4);
            {
                let weak = Rc::downgrade(&this);
                reset.connect_clicked(move |_| {
                    if let Some(t) = weak.upgrade() {
                        t.set_columns(ProcColumns::default(), true);
                        let order: Vec<SortCol> = COLUMN_DEFS.iter().map(|(c, ..)| *c).collect();
                        *t.column_order.borrow_mut() = order.clone();
                        t.reorder_columns(&order);
                        for (kind, column) in &t.columns {
                            let width = COLUMN_DEFS
                                .iter()
                                .find(|(c, ..)| c == kind)
                                .map(|(.., w)| *w)
                                .unwrap_or(-1);
                            column.set_fixed_width(width);
                        }
                        t.notify_table();
                    }
                });
            }
            let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
            sep.set_margin_top(8);
            content.append(&sep);
            reset.add_css_class("flat");
            content.append(&reset);
            this.column_popover.set_child(Some(&content));
            this.column_popover.set_has_arrow(false);
            {
                let weak = Rc::downgrade(&this);
                this.column_popover.connect_closed(move |_| {
                    if let Some(t) = weak.upgrade() {
                        t.menu_closed();
                    }
                });
                let weak = Rc::downgrade(&this);
                this.column_popover.connect_visible_notify(move |p| {
                    if p.is_visible() {
                        if let Some(t) = weak.upgrade() {
                            t.menu_opened();
                        }
                    }
                });
            }
            this.column_popover.set_parent(&view);
            let pop_destroy = this.column_popover.clone();
            view.connect_destroy(move |_| pop_destroy.unparent());
            this.rebuild_chooser();
        }
        // Right-click on the column header opens the column chooser.
        {
            let gesture = gtk::GestureClick::new();
            gesture.set_button(3);
            gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(&this);
            let v = view.clone();
            gesture.connect_pressed(move |g, _, x, y| {
                let Some(t) = weak.upgrade() else { return };
                if header_at(&v, x, y) {
                    g.set_state(gtk::EventSequenceState::Claimed);
                    t.show_column_chooser_at(x, y);
                }
            });
            view.add_controller(gesture);
        }

        {
            let weak = Rc::downgrade(&this);
            let btn = columns_btn.clone();
            columns_btn.connect_clicked(move |_| {
                if let Some(t) = weak.upgrade() {
                    let p = &t.column_popover;
                    // Anchor the popover above the Columns button.
                    if let Some(bounds) = btn.compute_bounds(&t.view) {
                        p.set_pointing_to(Some(&gtk::gdk::Rectangle::new(
                            bounds.x() as i32,
                            bounds.y() as i32,
                            bounds.width() as i32,
                            bounds.height() as i32,
                        )));
                        p.set_position(gtk::PositionType::Top);
                    }
                    p.popup();
                }
            });
        }

        {
            let t = Rc::downgrade(&this);
            expand_btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.set_all_expanded(true);
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            collapse_btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.set_all_expanded(false);
                }
            });
        }

        this
    }

    /// Expands or collapses every row in the process tree.
    pub fn set_all_expanded(&self, expanded: bool) {
        let rows: Vec<gtk::TreeListRow> = (0..self.tree.n_items())
            .filter_map(|i| self.tree.row(i))
            .collect();
        // Expand top-down so children exist; collapse bottom-up.
        if expanded {
            for r in rows.iter() {
                if r.is_expandable() {
                    r.set_expanded(true);
                }
            }
            // Newly revealed rows may themselves be expandable.
            let rows: Vec<gtk::TreeListRow> = (0..self.tree.n_items())
                .filter_map(|i| self.tree.row(i))
                .collect();
            for r in rows.iter() {
                if r.is_expandable() {
                    r.set_expanded(true);
                }
            }
        } else {
            for r in rows.iter().rev() {
                r.set_expanded(false);
            }
        }
    }

    pub fn set_on_table_changed(&self, f: impl Fn(TableState) + 'static) {
        *self.on_table_changed.borrow_mut() = Some(Box::new(f));
    }

    pub fn table_state(&self) -> TableState {
        let (sort, desc) = *self.sort.borrow();
        TableState {
            order: self
                .column_order
                .borrow()
                .iter()
                .map(|c| c.key().to_string())
                .collect(),
            widths: self
                .columns
                .iter()
                .filter(|(_, col)| col.fixed_width() > 0)
                .map(|(kind, col)| (kind.key().to_string(), col.fixed_width()))
                .collect(),
            sort: sort.key().to_string(),
            sort_desc: desc,
        }
    }

    fn notify_table(&self) {
        if self.applying_table.get() {
            return;
        }
        if let Some(cb) = self.on_table_changed.borrow().as_ref() {
            cb(self.table_state());
        }
    }

    /// Restores order, widths and sort from settings.
    pub fn apply_table_state(self: &Rc<Self>, state: &TableState) {
        self.applying_table.set(true);
        let order: Vec<SortCol> = crate::settings::normalize_column_order(&state.order)
            .iter()
            .filter_map(|k| SortCol::from_key(k))
            .collect();
        *self.column_order.borrow_mut() = order.clone();
        self.reorder_columns(&order);
        for (key, width) in &state.widths {
            if let Some(kind) = SortCol::from_key(key) {
                if let Some((_, col)) = self.columns.iter().find(|(k, _)| *k == kind) {
                    col.set_fixed_width(*width);
                }
            }
        }
        if let Some(sort) = SortCol::from_key(&state.sort) {
            *self.sort.borrow_mut() = (sort, state.sort_desc);
            if let Some((_, col)) = self.columns.iter().find(|(k, _)| *k == sort) {
                self.view.sort_by_column(
                    Some(col),
                    if state.sort_desc {
                        gtk::SortType::Descending
                    } else {
                        gtk::SortType::Ascending
                    },
                );
            }
        }
        self.applying_table.set(false);
    }

    fn reorder_columns(&self, order: &[SortCol]) {
        for kind in order {
            if let Some((_, col)) = self.columns.iter().find(|(k, _)| k == kind) {
                self.view.remove_column(col);
                self.view.append_column(col);
            }
        }
    }

    /// Moves a column one position left (-1) or right (+1). Name stays first.
    fn menu_opened(self: &Rc<Self>) {
        self.menu_open.set(self.menu_open.get() + 1);
        self.update_pause();
    }

    fn menu_closed(self: &Rc<Self>) {
        self.menu_open.set(self.menu_open.get().saturating_sub(1));
        self.update_pause();
    }

    fn update_pause(self: &Rc<Self>) {
        let paused = self.menu_open.get() > 0 || self.ctrl_held.get();
        let changed = self.sort_paused.replace(paused) != paused;
        self.sync_pause_label();
        if changed && !paused {
            self.rebuild();
        }
    }

    /// Places the subtle pause indicator next to the current sort arrow.
    fn sync_pause_label(&self) {
        let mut target: Option<(gtk::Box, gtk::Widget)> = None;
        if self.sort_paused.get() {
            let (col, _) = *self.sort.borrow();
            let title = self
                .columns
                .iter()
                .find(|(c, _)| *c == col)
                .and_then(|(_, c)| c.title());
            if let Some(title) = title {
                let mut child = self.view.first_child();
                while let Some(h) = child {
                    if h.css_name() == "header" {
                        let mut button = h.first_child();
                        while let Some(b) = button {
                            if let Some(bx) = b.first_child().and_downcast::<gtk::Box>() {
                                let mut matches = false;
                                let mut indicator = None;
                                let mut c = bx.first_child();
                                while let Some(w) = c {
                                    if let Some(l) = w.downcast_ref::<gtk::Label>() {
                                        if !l.has_css_class("sort-paused") && l.text() == title {
                                            matches = true;
                                        }
                                    }
                                    if w.css_name() == "sort-indicator" {
                                        indicator = Some(w.clone());
                                    }
                                    c = w.next_sibling();
                                }
                                if matches {
                                    if let Some(i) = indicator {
                                        target = Some((bx, i));
                                    }
                                }
                            }
                            button = b.next_sibling();
                        }
                    }
                    child = h.next_sibling();
                }
            }
        }
        let ph = &self.pause_header;
        if let Some(old) = ph.hidden.borrow_mut().take() {
            old.set_opacity(1.0);
        }
        if let Some((bx, indicator)) = target {
            let (col, desc) = *self.sort.borrow();
            let numeric = matches!(
                col,
                SortCol::Pid
                    | SortCol::Cpu
                    | SortCol::Mem
                    | SortCol::Swap
                    | SortCol::Disk
                    | SortCol::Gpu
                    | SortCol::GpuMem
            );
            ph.stacked.set(numeric);
            ph.title.set_visible(numeric);
            ph.arrow.set_visible(numeric);
            if numeric {
                let title = self
                    .columns
                    .iter()
                    .find(|(c, _)| *c == col)
                    .and_then(|(_, c)| c.title())
                    .unwrap_or_default();
                ph.title.set_text(&title);
                ph.arrow.set_icon_name(Some(if desc {
                    "pan-down-symbolic"
                } else {
                    "pan-up-symbolic"
                }));
                ph.line.set_halign(gtk::Align::End);
                ph.root.add_css_class("sort-paused-stack");
                // Use the header padding when a narrow column needs it for
                // the pause text and arrow on the second line.
                let button_width = bx
                    .parent()
                    .map(|b| {
                        #[allow(deprecated)]
                        let a = b.allocation();
                        a.width()
                    })
                    .unwrap_or(0);
                let line_width = ph.line.measure(gtk::Orientation::Horizontal, -1).1;
                let inset = ((button_width - line_width) / 2).clamp(1, 12);
                ph.line.set_margin_end(inset);
                bx.set_opacity(0.0);
                *ph.hidden.borrow_mut() = Some(bx.upcast());
            } else {
                ph.line.set_halign(gtk::Align::Start);
                ph.line.set_margin_end(0);
                ph.root.remove_css_class("sort-paused-stack");
            }
            *ph.target.borrow_mut() = Some(indicator);
            ph.root.set_visible(true);
        } else {
            *ph.target.borrow_mut() = None;
            ph.root.set_visible(false);
        }
        if let Some(parent) = ph.root.parent() {
            parent.queue_allocate();
        }
    }

    /// Tracks Ctrl so sorting pauses while it is held.
    pub fn set_ctrl_held(self: &Rc<Self>, held: bool) {
        if self.ctrl_held.replace(held) != held {
            self.update_pause();
        }
    }

    pub fn move_column(&self, kind: SortCol, delta: i32) {
        if kind == SortCol::Name {
            return;
        }
        let mut order = self.column_order.borrow().clone();
        let Some(pos) = order.iter().position(|c| *c == kind) else {
            return;
        };
        let target = pos as i32 + delta;
        if target < 1 || target >= order.len() as i32 {
            return;
        }
        order.swap(pos, target as usize);
        *self.column_order.borrow_mut() = order.clone();
        self.reorder_columns(&order);
        self.notify_table();
    }

    /// Applies column visibility from settings without notifying listeners.
    pub fn set_columns_initial(&self, cols: ProcColumns) {
        self.set_columns(cols, false);
    }

    pub fn set_on_columns_changed(&self, f: impl Fn(ProcColumns) + 'static) {
        *self.on_columns_changed.borrow_mut() = Some(Box::new(f));
    }

    fn on_column_toggled(&self, col: SortCol, visible: bool) {
        if self.syncing_checks.get() {
            return;
        }
        let mut cols = self.proc_columns.get();
        if col.visible(&cols) == visible {
            return;
        }
        col.set_visible(&mut cols, visible);
        self.set_columns(cols, true);
    }

    fn set_columns(&self, cols: ProcColumns, notify: bool) {
        self.proc_columns.set(cols);
        for (kind, column) in &self.columns {
            column.set_visible(kind.visible(&cols));
        }
        self.syncing_checks.set(true);
        for (kind, check) in self.column_checks.borrow().iter() {
            let want = kind.visible(&cols);
            if check.is_active() != want {
                check.set_active(want);
            }
        }
        self.syncing_checks.set(false);
        // If the sorted column was hidden, fall back to sorting by memory.
        let (sorted, _) = *self.sort.borrow();
        if !sorted.visible(&cols) {
            if let Some((_, mem)) = self.columns.iter().find(|(c, _)| *c == SortCol::Mem) {
                self.view
                    .sort_by_column(Some(mem), gtk::SortType::Descending);
            }
        }
        if notify {
            if let Some(cb) = self.on_columns_changed.borrow().as_ref() {
                cb(cols);
            }
        }
    }

    /// Selects the first process row (used by screenshots).
    pub fn select_first_process(&self) {
        let n = self.selection.n_items();
        for i in 0..n {
            if let Some(r) = self.selection.item(i).and_then(|o| row_of(&o)) {
                if r.kind() == RowKind::Item && r.proc().pid.is_some() {
                    self.selection.set_selected(i);
                    return;
                }
            }
        }
    }

    /// Opens the row context menu at the given view coordinates (screenshots).
    pub fn show_context_menu_at(&self, x: i32, y: i32) {
        if let Some(p) = self.context_popover.borrow().as_ref() {
            p.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x, y, 1, 1)));
            p.popup();
        }
    }

    pub fn hide_popovers(&self) {
        self.column_popover.popdown();
        if let Some(p) = self.context_popover.borrow().as_ref() {
            p.popdown();
        }
    }

    /// Opens the column chooser (used by screenshots).
    /// Rebuilds the chooser rows in the current column order with drag handles.
    fn rebuild_chooser(self: &Rc<Self>) {
        let Some(list) = self.chooser_list.borrow().clone() else {
            return;
        };
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        let mut checks = Vec::new();
        let order = self.column_order.borrow().clone();
        let cols = self.proc_columns.get();
        for col in order {
            let label = COLUMN_DEFS
                .iter()
                .find(|(c, ..)| *c == col)
                .map(|(_, l, ..)| *l)
                .unwrap_or("");
            let check = gtk::CheckButton::with_label(label);
            check.set_hexpand(true);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            row.add_css_class("column-chooser-row");
            row.append(&check);
            if col == SortCol::Name {
                check.set_active(true);
                check.set_sensitive(false);
                row.set_opacity(0.5);
            } else {
                check.set_active(col.visible(&cols));
                let weak = Rc::downgrade(self);
                check.connect_toggled(move |c| {
                    if let Some(t) = weak.upgrade() {
                        t.on_column_toggled(col, c.is_active());
                    }
                });
                let handle = gtk::Label::new(Some("⠿"));
                handle.add_css_class("drag-handle");
                handle.set_tooltip_text(Some("Drag to reorder, or Alt+Up/Down"));
                handle.set_focusable(true);
                row.append(&handle);

                let drag = gtk::DragSource::new();
                drag.set_actions(gtk::gdk::DragAction::MOVE);
                let key = col.key().to_owned();
                drag.connect_prepare(move |_, _, _| {
                    Some(gtk::gdk::ContentProvider::for_value(&key.to_value()))
                });
                handle.add_controller(drag);

                let keys = gtk::EventControllerKey::new();
                let weak = Rc::downgrade(self);
                keys.connect_key_pressed(move |_, key, _, mods| {
                    if !mods.contains(gtk::gdk::ModifierType::ALT_MASK) {
                        return gtk::glib::Propagation::Proceed;
                    }
                    let delta = match key {
                        gtk::gdk::Key::Up => -1,
                        gtk::gdk::Key::Down => 1,
                        _ => return gtk::glib::Propagation::Proceed,
                    };
                    if let Some(t) = weak.upgrade() {
                        t.move_column(col, delta);
                        t.rebuild_chooser();
                    }
                    gtk::glib::Propagation::Stop
                });
                handle.add_controller(keys);
            }
            let drop = gtk::DropTarget::new(String::static_type(), gtk::gdk::DragAction::MOVE);
            let weak = Rc::downgrade(self);
            drop.connect_drop(move |_, value, _, _| {
                let Ok(src) = value.get::<String>() else {
                    return false;
                };
                let Some(t) = weak.upgrade() else {
                    return false;
                };
                let Some(src) = COLUMN_DEFS
                    .iter()
                    .map(|(c, ..)| *c)
                    .find(|c| c.key() == src)
                else {
                    return false;
                };
                t.move_column_to(src, col);
                t.rebuild_chooser();
                true
            });
            row.add_controller(drop);
            list.append(&row);
            checks.push((col, check));
        }
        *self.column_checks.borrow_mut() = checks;
    }

    /// Moves column `src` to the position of column `target`.
    fn move_column_to(&self, src: SortCol, target: SortCol) {
        if src == SortCol::Name || src == target {
            return;
        }
        let mut order = self.column_order.borrow().clone();
        let (Some(from), Some(mut to)) = (
            order.iter().position(|c| *c == src),
            order.iter().position(|c| *c == target),
        ) else {
            return;
        };
        let item = order.remove(from);
        if target == SortCol::Name {
            to = 1;
        } else if from < to {
            // position shifts after removal; keep intended slot
        }
        let to = to.min(order.len()).max(1);
        order.insert(to, item);
        *self.column_order.borrow_mut() = order.clone();
        self.reorder_columns(&order);
        self.notify_table();
    }

    pub fn show_column_chooser(self: &Rc<Self>) {
        self.column_popover.set_position(gtk::PositionType::Top);
        if let Some(btn) = self.columns_btn.upgrade() {
            if self.column_popover.parent().as_ref() != Some(btn.upcast_ref::<gtk::Widget>()) {
                self.column_popover.unparent();
                self.column_popover.set_parent(&btn);
            }
        }
        self.rebuild_chooser();
        self.column_popover.popup();
    }

    fn show_column_chooser_at(self: &Rc<Self>, x: f64, y: f64) {
        self.column_popover
            .set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        self.column_popover.set_position(gtk::PositionType::Bottom);
        self.rebuild_chooser();
        self.column_popover.popup();
    }

    pub fn set_on_privileged_changed(&self, f: impl Fn(bool) + 'static) {
        *self.on_priv_changed.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_privileged_reads(self: &Rc<Self>, enable: bool) {
        if !enable {
            actions::disable_privileged_reads();
            self.update_priv_banner(&self.last.borrow());
            if let Some(cb) = self.on_priv_changed.borrow().as_ref() {
                cb(false);
            }
            return;
        }
        self.show_all_btn.set_sensitive(false);
        let t = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let res = actions::enable_privileged_reads().await;
            let Some(t) = t.upgrade() else {
                return;
            };
            t.show_all_btn.set_sensitive(true);
            let enabled = actions::privileged_reads_enabled();
            match res {
                Ok(()) => {}
                Err(ActionError::PermissionDenied) => {
                    (t.toast)("Administrator access was canceled".into());
                }
                Err(e) => (t.toast)(describe(&e)),
            }
            t.update_priv_banner(&t.last.borrow());
            if let Some(cb) = t.on_priv_changed.borrow().as_ref() {
                cb(enabled);
            };
        });
    }

    fn update_priv_banner(&self, processes: &[ProcInfo]) {
        // Only show after the first tick (tick 1 has None rates for all processes)
        // and only when some processes have readable disk I/O while others do not.
        if actions::privileged_reads_enabled() || self.ticks.get() < 2 {
            self.priv_banner.set_visible(false);
            return;
        }
        let any_hidden = processes.iter().any(|p| p.disk_bps.is_none());
        let any_visible = processes.iter().any(|p| p.disk_bps.is_some());
        self.priv_banner.set_visible(any_hidden && any_visible);
    }

    fn set_query(&self, text: &str) {
        let text = text.trim().to_owned();
        *self.query.borrow_mut() = text.clone();
        self.tree.set_autoexpand(!text.is_empty());
        self.filter.changed(gtk::FilterChange::Different);
        self.update_empty();
    }

    #[allow(dead_code)]
    pub fn focus_search(&self) {
        self.search.grab_focus();
    }

    fn selected_row(&self) -> Option<Row> {
        self.selection.selected_item().and_then(|o| row_of(&o))
    }

    fn update_buttons(&self) {
        let enabled = self
            .selected_row()
            .is_some_and(|r| r.kind() != RowKind::Section && !r.proc().pids.is_empty());
        // Without a selection the action buttons are hidden instead of disabled (A15).
        for b in [&self.details_btn, &self.terminate_btn, &self.kill_btn] {
            b.set_sensitive(enabled);
            b.set_visible(enabled);
        }
    }

    pub fn set_highlight(self: &Rc<Self>, on: bool) {
        HEAT_ENABLED.with(|c| c.set(on));
        if self.highlight.replace(on) != on {
            self.rebuild();
        }
    }

    pub fn set_mem_total(&self, total: u64) {
        HEAT_MEM_TOTAL.with(|c| c.set(total));
        self.mem_total.set(total);
    }

    pub fn set_units(self: &Rc<Self>, units: UnitPrefs) {
        if self.units.replace(units) != units {
            self.rebuild();
        }
    }

    /// Ends a single process by PID (from the details dialog footer).
    fn end_pid(self: &Rc<Self>, pid: i32) {
        let data = ProcData {
            name: self
                .last
                .borrow()
                .iter()
                .find(|p| p.pid == pid)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| pid.to_string()),
            pid: Some(pid),
            pids: vec![pid],
            ..Default::default()
        };
        self.perform_end(data, KillMode::Terminate);
    }

    pub fn end_selected_term(self: &Rc<Self>) {
        self.end_selected(KillMode::Terminate);
    }

    pub fn end_selected_kill(self: &Rc<Self>) {
        self.end_selected(KillMode::Kill);
    }

    pub fn show_selected_details(self: &Rc<Self>) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let data = row.proc();
        let Some(pid) = data.pid.or_else(|| data.pids.first().copied()) else {
            return;
        };
        self.show_details_for_pid(pid);
    }

    pub fn show_details_for_pid(self: &Rc<Self>, pid: i32) {
        let Some(win) = self.window.upgrade() else {
            return;
        };
        let last = self.last.borrow();
        let info = last.iter().find(|p| p.pid == pid);
        let details = actions::process_details(pid, info);
        if !details.readable && info.is_none() {
            (self.toast)("No longer running".into());
            return;
        }
        let end_cb: Option<Box<dyn Fn()>> = if details.pid > 0 {
            let t = Rc::downgrade(self);
            let pid = details.pid;
            Some(Box::new(move || {
                if let Some(t) = t.upgrade() {
                    t.end_pid(pid);
                }
            }))
        } else {
            None
        };
        dialogs::show_process_details(&win, &details, self.units.get(), end_cb);
    }

    pub fn first_pid(&self) -> Option<i32> {
        self.last.borrow().first().map(|p| p.pid)
    }

    fn open_selected_location(&self) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let data = row.proc();
        let Some(pid) = data.pid.or_else(|| data.pids.first().copied()) else {
            return;
        };
        if let Err(msg) = actions::open_file_location(pid) {
            (self.toast)(msg);
        }
    }

    fn copy_selected_pid(&self) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let data = row.proc();
        let Some(pid) = data.pid.or_else(|| data.pids.first().copied()) else {
            return;
        };
        if let Some(display) = gtk::gdk::Display::default() {
            display.clipboard().set_text(&pid.to_string());
            (self.toast)(format!("Copied PID {pid}"));
        }
    }

    fn copy_selected_cmdline(&self) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let data = row.proc();
        let text = if data.cmdline.trim().is_empty() {
            data.name
        } else {
            data.cmdline
        };
        if let Some(display) = gtk::gdk::Display::default() {
            display.clipboard().set_text(&text);
            (self.toast)("Copied command line".into());
        }
    }

    fn selected_pids(&self) -> Option<(String, Vec<i32>)> {
        let row = self.selected_row()?;
        let data = row.proc();
        if row.kind() == RowKind::Section || data.pids.is_empty() {
            return None;
        }
        Some((data.name, data.pids))
    }

    /// Sets the nice value of every process in the selected row.
    pub fn change_priority(self: &Rc<Self>, nice: i32) {
        let Some((name, pids)) = self.selected_pids() else {
            return;
        };
        let nice = actions::clamp_nice(nice);
        let t = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut done = 0usize;
            let mut errors: Vec<String> = Vec::new();
            for pid in pids {
                match actions::set_nice(pid, nice).await {
                    Ok(()) => done += 1,
                    Err(e) => {
                        let msg = describe(&e);
                        if !errors.contains(&msg) {
                            errors.push(msg);
                        }
                    }
                }
            }
            let Some(t) = t.upgrade() else {
                return;
            };
            if done > 0 {
                let label = actions::priority_text(nice);
                (t.toast)(if done == 1 {
                    format!("Priority of \"{name}\" set to {label}")
                } else {
                    format!("Priority of {done} processes set to {label}")
                });
            }
            for e in errors {
                (t.toast)(format!("Could not change priority: {e}"));
            }
        });
    }

    /// Custom nice value dialog with a -20..=19 spin button.
    pub fn show_custom_priority(self: &Rc<Self>) {
        let Some((_, pids)) = self.selected_pids() else {
            return;
        };
        let Some(win) = self.window.upgrade() else {
            return;
        };
        let current = pids
            .first()
            .and_then(|pid| actions::process_details(*pid, None).nice)
            .unwrap_or(0);
        let dialog = adw::AlertDialog::builder()
            .heading("Change priority")
            .body("Nice value from -20 (highest priority) to 19 (lowest priority)")
            .build();
        let spin = gtk::SpinButton::with_range(
            f64::from(actions::NICE_MIN),
            f64::from(actions::NICE_MAX),
            1.0,
        );
        spin.set_value(f64::from(current));
        spin.set_halign(gtk::Align::Center);
        dialog.set_extra_child(Some(&spin));
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("apply", "Apply");
        dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("apply"));
        dialog.set_close_response("cancel");
        let t = Rc::downgrade(self);
        dialog.connect_response(None, move |_, response| {
            if response == "apply" {
                if let Some(t) = t.upgrade() {
                    t.change_priority(spin.value_as_int());
                }
            }
        });
        dialog.present(Some(&win));
    }

    fn end_selected(self: &Rc<Self>, mode: KillMode) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let data = row.proc();
        if row.kind() == RowKind::Section || data.pids.is_empty() {
            return;
        }
        let group = data.pids.len() > 1;
        if mode == KillMode::Kill || group {
            let (heading, body, action) = if mode == KillMode::Kill {
                (
                    format!("Force end {}?", data.name),
                    "The process is stopped immediately and may lose unsaved data.".to_owned(),
                    "Force end",
                )
            } else {
                (
                    format!("End {} and its {} processes?", data.name, data.pids.len()),
                    "All processes in this group receive a request to exit.".to_owned(),
                    "End",
                )
            };
            let dialog = adw::AlertDialog::builder()
                .heading(&heading)
                .body(&body)
                .build();
            dialog.add_response("cancel", "Cancel");
            dialog.add_response("confirm", action);
            dialog.set_response_appearance(
                "confirm",
                if mode == KillMode::Kill {
                    adw::ResponseAppearance::Destructive
                } else {
                    adw::ResponseAppearance::Default
                },
            );
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            let t = Rc::downgrade(self);
            let window = self.window.upgrade();
            dialog.present(window.as_ref());
            dialog.connect_response(None, move |_, response| {
                if response == "confirm" {
                    if let Some(t) = t.upgrade() {
                        t.perform_end(data.clone(), mode);
                    }
                }
            });
            return;
        }
        self.perform_end(data, mode);
    }

    fn perform_end(self: &Rc<Self>, data: ProcData, mode: KillMode) {
        let t = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut denied = Vec::new();
            let mut errors = Vec::new();
            let mut done = 0usize;
            for pid in data.pids {
                let res = match mode {
                    KillMode::Terminate => actions::terminate(pid).await,
                    KillMode::Kill => actions::kill(pid).await,
                };
                match res {
                    Ok(()) => done += 1,
                    Err(ActionError::PermissionDenied) => denied.push(pid),
                    Err(e) => errors.push(describe(&e)),
                }
            }
            let Some(t) = t.upgrade() else {
                return;
            };
            if done == 1 {
                (t.toast)("Ended 1 process".into());
            } else if done > 1 {
                (t.toast)(format!("Ended {done} processes"));
            }
            for e in errors {
                (t.toast)(e);
            }
            if !denied.is_empty() {
                let signal = match mode {
                    KillMode::Terminate => KillSignal::Term,
                    KillMode::Kill => KillSignal::Kill,
                };
                t.ask_privileged(data.name.clone(), denied, signal);
            }
        });
    }

    fn ask_privileged(self: &Rc<Self>, name: String, pids: Vec<i32>, signal: KillSignal) {
        let dialog = gtk::AlertDialog::builder()
            .modal(true)
            .message(format!("End \"{name}\" with administrator privileges?"))
            .detail("This process requires administrator privileges to end")
            .buttons(["Cancel", "End with privileges"])
            .cancel_button(0)
            .default_button(0)
            .build();
        let t = Rc::downgrade(self);
        let window = self.window.upgrade();
        dialog.choose(window.as_ref(), gio::Cancellable::NONE, move |res| {
            if res != Ok(1) {
                return;
            }
            let t = t.clone();
            glib::spawn_future_local(async move {
                for pid in pids {
                    let result = actions::privileged_async(pid, signal).await;
                    let Some(t) = t.upgrade() else {
                        return;
                    };
                    match result {
                        Ok(()) => (t.toast)(format!("Ended process {pid}")),
                        Err(e) => (t.toast)(describe(&e)),
                    }
                }
            });
        });
    }

    fn rebuild(self: &Rc<Self>) {
        let last = self.last.borrow().clone();
        self.apply(&last);
    }

    pub fn update(self: &Rc<Self>, processes: &[ProcInfo]) {
        self.ticks.set(self.ticks.get().saturating_add(1));
        if self.sort_paused.get() {
            self.sync_pause_label();
        }
        *self.last.borrow_mut() = processes.to_vec();
        self.apply(processes);
    }

    fn apply(self: &Rc<Self>, processes: &[ProcInfo]) {
        let selected_key = self.selected_row().map(|r| r.key());
        let mut nodes = build_tree(processes);
        let (col, desc) = *self.sort.borrow();
        if self.sort_paused.get() && !self.frozen_order.borrow().is_empty() {
            let frozen = self.frozen_order.borrow().clone();
            let rank = |k: &str| frozen.iter().position(|f| f == k).unwrap_or(usize::MAX);
            fn keep(nodes: &mut [Node], rank: &dyn Fn(&str) -> usize) {
                nodes.sort_by_key(|n| rank(&n.key));
                for n in nodes.iter_mut() {
                    keep(&mut n.children, rank);
                }
            }
            for section in nodes.iter_mut() {
                keep(&mut section.children, &rank);
            }
        } else {
            for section in nodes.iter_mut() {
                sort_nodes(&mut section.children, col, desc);
            }
            let mut frozen = Vec::new();
            fn collect(nodes: &[Node], out: &mut Vec<String>) {
                for n in nodes {
                    out.push(n.key.clone());
                    collect(&n.children, out);
                }
            }
            collect(&nodes, &mut frozen);
            *self.frozen_order.borrow_mut() = frozen;
        }
        {
            let mut registry = self.registry.borrow_mut();
            sync_level(&self.root_store, &nodes, &mut registry, self.units.get());
            let alive = collect_keys(&nodes);
            registry.retain(|k, _| alive.contains(k));
        }
        if !self.expanded_once.get() && self.tree.n_items() > 0 {
            let sections: Vec<gtk::TreeListRow> = (0..self.tree.n_items())
                .filter_map(|i| self.tree.row(i))
                .filter(|r| r.depth() == 0)
                .collect();
            // The first snapshot can arrive before any process data; only mark
            // the initial expansion as done once sections actually have children.
            if sections.iter().any(|r| r.is_expandable()) {
                for r in sections {
                    r.set_expanded(true);
                }
                self.expanded_once.set(true);
            }
        }
        if !self.query.borrow().is_empty() {
            self.filter.changed(gtk::FilterChange::Different);
        }
        if let Some(key) = selected_key {
            self.restore_selection(&key);
        }
        let apps = processes.iter().filter(|p| p.app_id.is_some()).count();
        self.summary
            .set_label(&format!("{} processes, {} in apps", processes.len(), apps));
        self.update_priv_banner(processes);
        self.update_buttons();
        self.update_empty();
    }

    fn update_empty(&self) {
        let q = self.query.borrow().clone();
        let any = (0..self.selection.n_items())
            .filter_map(|i| self.selection.item(i).and_then(|o| row_of(&o)))
            .any(|r| r.kind() != RowKind::Section);
        let show = !q.is_empty() && !any && !self.last.borrow().is_empty();
        if show {
            self.empty.title.set_label("No matching processes");
            self.empty
                .text
                .set_label(&format!("Nothing matches “{q}”."));
        }
        self.empty.root.set_visible(show);
    }

    fn restore_selection(&self, key: &str) {
        let n = self.selection.n_items();
        for i in 0..n {
            if let Some(r) = self.selection.item(i).and_then(|o| row_of(&o)) {
                if r.key() == key {
                    if self.selection.selected() != i {
                        self.selection.set_selected(i);
                    }
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc_info(pid: i32, ppid: i32, name: &str, app: Option<&str>) -> ProcInfo {
        ProcInfo {
            pid,
            ppid,
            name: name.into(),
            cmdline: name.into(),
            user: Some("user".into()),
            app_id: app.map(str::to_owned),
            cpu_pct: Some(1.5),
            mem_bytes: 100 * 1024 * 1024,
            swap_bytes: 0,
            disk_bps: Some(1_500_000),
            gpu_pct: None,
            gpu_mem_bytes: None,
        }
    }

    #[test]
    fn tree_groups_apps_without_double_counting_children() {
        let procs = vec![
            proc_info(1, 0, "systemd", None),
            proc_info(10, 1, "browser", Some("browser")),
            proc_info(11, 10, "browser-tab", Some("browser")),
            proc_info(20, 1, "editor", Some("editor")),
        ];
        let tree = build_tree(&procs);
        assert_eq!(tree.len(), 2);
        let apps = &tree[0];
        assert_eq!(apps.children.len(), 2);
        let browser = apps
            .children
            .iter()
            .find(|n| n.key == "app:browser")
            .unwrap();
        assert_eq!(browser.data.count, 2);
        assert!((browser.data.cpu.unwrap() - 3.0).abs() < 1e-6);
        assert_eq!(browser.data.mem, 200 * 1024 * 1024);
        assert_eq!(browser.data.disk, Some(3_000_000));
        assert_eq!(browser.children.len(), 1);
        assert_eq!(browser.children[0].children.len(), 1);
        let editor = apps
            .children
            .iter()
            .find(|n| n.key == "app:editor")
            .unwrap();
        assert!(editor.children.is_empty());

        let all = &tree[1];
        assert_eq!(all.children.len(), 1);
        assert_eq!(all.children[0].data.pid, Some(1));
        assert_eq!(all.children[0].children.len(), 2);
    }

    #[test]
    fn sorting_keeps_na_at_bottom_in_both_directions() {
        let mut p1 = proc_info(1, 0, "alpha", None);
        p1.gpu_pct = None;
        let mut p2 = proc_info(2, 0, "beta", None);
        p2.gpu_pct = Some(10.0);
        let mut p3 = proc_info(3, 0, "gamma", None);
        p3.gpu_pct = Some(40.0);

        let mut nodes = vec![
            leaf("p", &p1, vec![]),
            leaf("p", &p2, vec![]),
            leaf("p", &p3, vec![]),
        ];

        sort_nodes(&mut nodes, SortCol::Gpu, false);
        let asc: Vec<_> = nodes.iter().map(|n| n.data.name.as_str()).collect();
        assert_eq!(asc, vec!["beta", "gamma", "alpha"]);

        sort_nodes(&mut nodes, SortCol::Gpu, true);
        let desc: Vec<_> = nodes.iter().map(|n| n.data.name.as_str()).collect();
        assert_eq!(desc, vec!["gamma", "beta", "alpha"]);
    }

    #[test]
    fn process_cells_render_none_rates_as_dash_and_not_zero() {
        let mut p = proc_info(42, 1, "worker", None);
        let node = leaf("p", &p, vec![]);
        let cells = cell_strings(node.kind, &node.data, UnitPrefs::default());
        assert_eq!(cells[1], "42");
        assert_eq!(cells[2], "2%");
        assert_eq!(cells[3], "100 MiB");
        assert_eq!(cells[5], "1.5 MB/s");
        assert_eq!(cells[6], "N/A");
        assert_eq!(cells[7], "N/A");

        p.cpu_pct = None;
        p.disk_bps = None;
        let none_node = leaf("p", &p, vec![]);
        let none_cells = cell_strings(none_node.kind, &none_node.data, UnitPrefs::default());
        assert_eq!(none_cells[2], "–");
        assert_eq!(none_cells[5], "–");
    }

    #[test]
    fn describe_formats_english_action_errors() {
        assert_eq!(
            describe(&ActionError::PermissionDenied),
            "Permission denied"
        );
        assert_eq!(describe(&ActionError::NotFound), "No longer running");
        assert_eq!(
            describe(&ActionError::BusUnavailable("no bus".into())),
            "D-Bus unavailable"
        );
        assert_eq!(
            describe(&ActionError::JobFailed {
                result: "timeout".into()
            }),
            "Action failed (timed out)"
        );
    }
}

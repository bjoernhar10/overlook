//! Processes & Apps view: grouped applications and process tree with sorting and search.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use tm_core::{ActionError, ProcInfo};

use crate::actions::{self, KillSignal};
use crate::dialogs;
use crate::format::{self, UnitPrefs};
use crate::row::{reconcile, ProcData, Row, RowKind};

/// Desired node in the process tree.
#[derive(Clone, Debug)]
struct Node {
    key: String,
    kind: RowKind,
    data: ProcData,
    children: Vec<Node>,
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
        },
    ]
}

fn cell_strings(kind: RowKind, d: &ProcData, units: UnitPrefs) -> [String; 8] {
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
    ]
}

fn apply(row: &Row, n: &Node, units: UnitPrefs) {
    row.set_proc(n.data.clone());
    let c = cell_strings(n.kind, &n.data, units);
    row.set_cells([&c[0], &c[1], &c[2], &c[3], &c[4], &c[5], &c[6], &c[7]]);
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
            .or_insert_with(|| Row::new(&n.key, n.kind))
            .clone();
        apply(&row, n, units);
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

pub struct AppsView {
    pub root: gtk::Box,
    pub search: gtk::SearchEntry,
    root_store: gio::ListStore,
    registry: RefCell<HashMap<String, Row>>,
    selection: gtk::SingleSelection,
    columns: Vec<(SortCol, gtk::ColumnViewColumn)>,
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
        let titles = [
            (SortCol::Name, "Name", true),
            (SortCol::Pid, "PID", false),
            (SortCol::Cpu, "CPU", false),
            (SortCol::Mem, "Memory", false),
            (SortCol::Swap, "Swap", false),
            (SortCol::Disk, "Disk", false),
            (SortCol::Gpu, "GPU", false),
            (SortCol::GpuMem, "GPU memory", false),
        ];
        for (i, (col, title, expand)) in titles.iter().enumerate() {
            let factory = gtk::SignalListItemFactory::new();
            let is_name = *expand;
            let numeric = i >= 1;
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
                    let expander = gtk::TreeExpander::new();
                    expander.set_child(Some(&label));
                    item.set_child(Some(&expander));
                } else {
                    item.set_child(Some(&label));
                }
            });
            let prop = format!("c{i}");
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
                    let Some(label) = exp.child().and_downcast::<gtk::Label>() else {
                        return;
                    };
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
            if *expand {
                column.set_expand(true);
                column.set_fixed_width(200);
            } else {
                column.set_fixed_width(match i {
                    1 => 72,
                    2 | 6 => 76,
                    4 => 104,
                    7 => 116,
                    3 => 112,
                    _ => 104,
                });
            }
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
        crate::theme::align_numeric_headers(
            &view,
            &[1, 2, 3, 4, 5, 6, 7],
            Some((2, "Share of total CPU capacity")),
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
            columns,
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
            summary,
            toast: Box::new(toast),
            on_priv_changed: RefCell::new(None),
            window: wref,
            last: RefCell::new(Vec::new()),
            ticks: Cell::new(0),
            expanded_once: Cell::new(false),
        });

        // Default sort: Memory descending.
        view.sort_by_column(Some(&this.columns[3].1), gtk::SortType::Descending);

        if let Some(sorter) = view.sorter().and_downcast::<gtk::ColumnViewSorter>() {
            let t = Rc::downgrade(&this);
            sorter.connect_changed(move |s, _| {
                let Some(t) = t.upgrade() else { return };
                let Some(col) = s.primary_sort_column() else {
                    return;
                };
                if let Some((kind, _)) = t.columns.iter().find(|(_, c)| *c == col) {
                    let desc = s.primary_sort_order() == gtk::SortType::Descending;
                    *t.sort.borrow_mut() = (*kind, desc);
                    t.rebuild();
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
            menu.append(Some("Details"), Some("proc.details"));
            let sec_actions = gio::Menu::new();
            sec_actions.append(Some("End"), Some("proc.end"));
            sec_actions.append(Some("Force end"), Some("proc.kill"));
            menu.append_section(None, &sec_actions);
            let sec_util = gio::Menu::new();
            sec_util.append(Some("Open file location"), Some("proc.open-location"));
            sec_util.append(Some("Copy PID"), Some("proc.copy-pid"));
            sec_util.append(Some("Copy command line"), Some("proc.copy-cmd"));
            menu.append_section(None, &sec_util);

            let popover = gtk::PopoverMenu::from_model(Some(&menu));
            popover.set_parent(&view);
            popover.set_has_arrow(false);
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
        }
        {
            let t = Rc::downgrade(&this);
            kill_btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.end_selected(KillMode::Kill);
                }
            });
        }

        this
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
        self.details_btn.set_sensitive(enabled);
        self.terminate_btn.set_sensitive(enabled);
        self.kill_btn.set_sensitive(enabled);
    }

    pub fn set_units(self: &Rc<Self>, units: UnitPrefs) {
        if self.units.replace(units) != units {
            self.rebuild();
        }
    }

    pub fn end_selected_term(self: &Rc<Self>) {
        self.end_selected(KillMode::Terminate);
    }

    pub fn end_selected_kill(self: &Rc<Self>) {
        self.end_selected(KillMode::Kill);
    }

    pub fn show_selected_details(&self) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let data = row.proc();
        let Some(pid) = data.pid.or_else(|| data.pids.first().copied()) else {
            return;
        };
        self.show_details_for_pid(pid);
    }

    pub fn show_details_for_pid(&self, pid: i32) {
        let Some(win) = self.window.upgrade() else {
            return;
        };
        let last = self.last.borrow();
        let Some(p) = last.iter().find(|p| p.pid == pid) else {
            return;
        };
        let details = actions::process_details(p);
        dialogs::show_process_details(&win, &details, self.units.get());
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
        if let Err(msg) = actions::open_file_location(pid, None) {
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

    fn end_selected(self: &Rc<Self>, mode: KillMode) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let data = row.proc();
        if row.kind() == RowKind::Section || data.pids.is_empty() {
            return;
        }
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
        *self.last.borrow_mut() = processes.to_vec();
        self.apply(processes);
    }

    fn apply(self: &Rc<Self>, processes: &[ProcInfo]) {
        let selected_key = self.selected_row().map(|r| r.key());
        let mut nodes = build_tree(processes);
        let (col, desc) = *self.sort.borrow();
        for section in nodes.iter_mut() {
            sort_nodes(&mut section.children, col, desc);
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
            for r in sections {
                r.set_expanded(true);
            }
            self.expanded_once.set(true);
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

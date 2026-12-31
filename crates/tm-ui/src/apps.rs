//! Apps/Prozesse: Baum aus App-Gruppen und Prozessbaum mit Sortierung und Suche.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use tm_core::{ActionError, ProcInfo};

use crate::actions::{self, KillSignal};

use crate::format;
use crate::row::{reconcile, ProcData, Row, RowKind};

/// Ein Knoten im gewünschten Baum.
#[derive(Clone, Debug)]
struct Node {
    key: String,
    kind: RowKind,
    data: ProcData,
    children: Vec<Node>,
}

fn sum(procs: &[&ProcInfo]) -> (f64, u64, u64, u64, Option<f64>, Option<u64>) {
    let mut cpu = 0.0;
    let mut mem = 0;
    let mut swap = 0;
    let mut disk = 0;
    let mut gpu: Option<f64> = None;
    let mut gpu_mem: Option<u64> = None;
    for p in procs {
        cpu += f64::from(p.cpu_pct);
        mem += p.mem_bytes;
        swap += p.swap_bytes;
        disk += p.disk_bps;
        if let Some(g) = p.gpu_pct {
            gpu = Some(gpu.unwrap_or(0.0) + f64::from(g));
        }
        if let Some(m) = p.gpu_mem_bytes {
            gpu_mem = Some(gpu_mem.unwrap_or(0) + m);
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
            cpu: f64::from(p.cpu_pct),
            mem: p.mem_bytes,
            swap: p.swap_bytes,
            disk: p.disk_bps,
            gpu: p.gpu_pct.map(f64::from),
            gpu_mem: p.gpu_mem_bytes,
            count: 1,
        },
        children,
    }
}

/// Baut den Prozessbaum innerhalb einer Menge von Prozessen.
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

    // Apps: nach app_id gruppiert.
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
            },
            children: if count > 1 { children } else { vec![] },
        });
    }

    // Prozesse: Baum über ppid für alle Prozesse.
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
                name: "Prozesse".into(),
                count: processes.len(),
                ..Default::default()
            },
            children: tree,
        },
    ]
}

fn cell_strings(kind: RowKind, d: &ProcData) -> [String; 8] {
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
        format::percent(d.cpu as f32),
        format::bytes(d.mem),
        if d.swap == 0 {
            "–".into()
        } else {
            format::bytes(d.swap)
        },
        if d.disk == 0 {
            "–".into()
        } else {
            format::rate(d.disk)
        },
        d.gpu
            .map(|g| format::percent(g as f32))
            .unwrap_or_else(|| format::NA.into()),
        d.gpu_mem
            .map(format::bytes)
            .unwrap_or_else(|| format::NA.into()),
    ]
}

fn apply(row: &Row, n: &Node) {
    row.set_proc(n.data.clone());
    let c = cell_strings(n.kind, &n.data);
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

fn cmp_opt<T: PartialOrd>(a: Option<T>, b: Option<T>) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

fn compare(a: &ProcData, b: &ProcData, col: SortCol) -> Ordering {
    let ord = match col {
        SortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        SortCol::Pid => cmp_opt(a.pid, b.pid),
        SortCol::Cpu => a.cpu.partial_cmp(&b.cpu).unwrap_or(Ordering::Equal),
        SortCol::Mem => a.mem.cmp(&b.mem),
        SortCol::Swap => a.swap.cmp(&b.swap),
        SortCol::Disk => a.disk.cmp(&b.disk),
        SortCol::Gpu => cmp_opt(a.gpu, b.gpu),
        SortCol::GpuMem => cmp_opt(a.gpu_mem, b.gpu_mem),
    };
    ord.then_with(|| a.name.cmp(&b.name))
}

fn sort_nodes(nodes: &mut [Node], col: SortCol, desc: bool) {
    nodes.sort_by(|a, b| {
        let o = compare(&a.data, &b.data, col);
        if desc {
            o.reverse()
        } else {
            o
        }
    });
    for n in nodes.iter_mut() {
        sort_nodes(&mut n.children, col, desc);
    }
}

/// Aktualisiert Zeilenobjekte in place und gleicht die Stores ab.
fn sync_level(store: &gio::ListStore, nodes: &[Node], registry: &mut HashMap<String, Row>) {
    let mut desired = Vec::with_capacity(nodes.len());
    for n in nodes {
        let row = registry
            .entry(n.key.clone())
            .or_insert_with(|| Row::new(&n.key, n.kind))
            .clone();
        apply(&row, n);
        if !n.children.is_empty() {
            let child_store = row.ensure_children();
            sync_level(&child_store, &n.children, registry);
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
        "failed" => "fehlgeschlagen",
        "dependency" => "Abhängigkeit fehlgeschlagen",
        "timeout" => "Zeitüberschreitung",
        "canceled" => "abgebrochen",
        "skipped" => "übersprungen",
        other => other,
    }
}

pub fn describe(e: &ActionError) -> String {
    match e {
        ActionError::PermissionDenied => "Keine Berechtigung".into(),
        ActionError::NotFound => "Nicht mehr vorhanden".into(),
        ActionError::Unsupported => "Diese Aktion ist noch nicht verfügbar".into(),
        ActionError::JobFailed { result } => {
            format!("Aktion fehlgeschlagen ({})", job_result(result))
        }
        ActionError::Other(s) if s == "refused" => {
            "Dieser Prozess kann nicht beendet werden (Systemprozess oder eigener Prozess)".into()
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
    query: RefCell<String>,
    filter: gtk::CustomFilter,
    tree: gtk::TreeListModel,
    last: RefCell<Vec<ProcInfo>>,
    terminate_btn: gtk::Button,
    kill_btn: gtk::Button,
    summary: gtk::Label,
    toast: Box<dyn Fn(String)>,
    window: glib::WeakRef<gtk::Window>,
    expanded_once: std::cell::Cell<bool>,
}

impl AppsView {
    pub fn new(window: &impl IsA<gtk::Window>, toast: impl Fn(String) + 'static) -> Rc<Self> {
        let root_store = gio::ListStore::new::<Row>();
        let tree = gtk::TreeListModel::new(root_store.clone(), false, false, |obj| {
            let row = obj.downcast_ref::<Row>()?;
            let children = row.children()?;
            if children.n_items() == 0 {
                None
            } else {
                Some(children.upcast())
            }
        });

        let query = Rc::new(RefCell::new(String::new()));
        let q2 = query.clone();
        let filter = gtk::CustomFilter::new(move |obj| {
            let needle = q2.borrow().to_lowercase();
            if needle.is_empty() {
                return true;
            }
            let Some(tlr) = obj.downcast_ref::<gtk::TreeListRow>() else {
                return true;
            };
            let Some(row) = tlr.item().and_downcast::<Row>() else {
                return true;
            };
            if row.matches_text(&needle) {
                return true;
            }
            // Sichtbar, wenn ein Vorfahr (außer einem Abschnitt) selbst passt.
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
            (SortCol::Mem, "Arbeitsspeicher", false),
            (SortCol::Swap, "Swap", false),
            (SortCol::Disk, "Laufwerk", false),
            (SortCol::Gpu, "GPU", false),
            (SortCol::GpuMem, "GPU-Speicher", false),
        ];
        for (i, (col, title, expand)) in titles.iter().enumerate() {
            let factory = gtk::SignalListItemFactory::new();
            let is_name = *expand;
            let numeric = i >= 1;
            factory.connect_setup(move |_, item| {
                let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                let label = gtk::Label::new(None);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                if numeric {
                    label.set_xalign(1.0);
                    label.set_margin_end(if i == 7 { 18 } else { 6 });
                    label.add_css_class("num");
                } else {
                    label.set_xalign(0.0);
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
                column.set_fixed_width(160);
            } else {
                column.set_fixed_width(match i {
                    1 => 76,
                    2 | 6 => 76,
                    4 => 92,
                    7 => 124,
                    _ => 104,
                });
            }
            // Sorter nur, damit der Spaltenkopf klickbar ist; sortiert wird selbst.
            column.set_sorter(Some(&gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal)));
            view.append_column(&column);
            columns.push((*col, column));
        }

        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&view));
        scroll.set_vexpand(true);
        scroll.set_hexpand(true);
        scroll.add_css_class("table-scroll");
        scroll.set_overflow(gtk::Overflow::Hidden);
        view.set_overflow(gtk::Overflow::Hidden);

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Apps und Prozesse suchen"));
        search.set_hexpand(true);

        let terminate_btn = gtk::Button::with_label("Beenden");
        terminate_btn.add_css_class("action");
        let kill_btn = gtk::Button::with_label("Beenden erzwingen");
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
        bar.append(&terminate_btn);
        bar.append(&kill_btn);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("page");
        root.append(&scroll);
        root.append(&bar);

        let wref = glib::WeakRef::new();
        wref.set(Some(&window.clone().upcast::<gtk::Window>()));

        let this = Rc::new(Self {
            root,
            search: search.clone(),
            root_store,
            registry: RefCell::new(HashMap::new()),
            selection,
            columns,
            sort: RefCell::new((SortCol::Mem, true)),
            query: (*query).clone(),
            filter,
            tree,
            last: RefCell::new(Vec::new()),
            terminate_btn: terminate_btn.clone(),
            kill_btn: kill_btn.clone(),
            summary,
            toast: Box::new(toast),
            window: wref,
            expanded_once: std::cell::Cell::new(false),
        });

        {
            let t = Rc::downgrade(&this);
            search.connect_search_changed(move |e| {
                if let Some(t) = t.upgrade() {
                    t.set_query(&e.text());
                }
            });
        }
        if let Some(sorter) = view.sorter().and_downcast::<gtk::ColumnViewSorter>() {
            let t = Rc::downgrade(&this);
            let s2 = sorter.clone();
            sorter.connect_primary_sort_column_notify(move |_| {
                if let Some(t) = t.upgrade() {
                    t.read_sort(&s2);
                }
            });
            let t = Rc::downgrade(&this);
            let s2 = sorter.clone();
            sorter.connect_primary_sort_order_notify(move |_| {
                if let Some(t) = t.upgrade() {
                    t.read_sort(&s2);
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            this.selection.connect_selected_item_notify(move |_| {
                if let Some(t) = t.upgrade() {
                    t.update_buttons();
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            terminate_btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.act(KillMode::Terminate);
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            kill_btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.act(KillMode::Kill);
                }
            });
        }
        this
    }

    fn read_sort(self: &Rc<Self>, sorter: &gtk::ColumnViewSorter) {
        let Some(col) = sorter.primary_sort_column() else {
            return;
        };
        let Some((key, _)) = self.columns.iter().find(|(_, c)| *c == col) else {
            return;
        };
        let desc = sorter.primary_sort_order() == gtk::SortType::Descending;
        *self.sort.borrow_mut() = (*key, desc);
        self.rebuild();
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
        let ok = self
            .selected_row()
            .is_some_and(|r| r.kind() != RowKind::Section && !r.proc().pids.is_empty());
        self.terminate_btn.set_sensitive(ok);
        self.kill_btn.set_sensitive(ok);
    }

    fn act(self: &Rc<Self>, mode: KillMode) {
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
            let mut done = 0;
            let mut errors = Vec::new();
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
            if done > 0 {
                (t.toast)(format!("{done} Prozess(e) beendet"));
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
            .message(format!("„{name}“ mit Administratorrechten beenden?"))
            .detail("Für diesen Prozess fehlen die Berechtigungen. Mit Administratorrechten kann er trotzdem beendet werden.")
            .buttons(["Abbrechen", "Mit Administratorrechten beenden"])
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
                        Ok(()) => (t.toast)(format!("Prozess {pid} beendet")),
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
            sync_level(&self.root_store, &nodes, &mut registry);
            let alive = collect_keys(&nodes);
            registry.retain(|k, _| alive.contains(k));
        }
        if !self.expanded_once.get() && self.tree.n_items() > 0 {
            // Erst alle Abschnittszeilen einsammeln: Aufklappen verschiebt die Indizes.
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
        self.summary.set_label(&format!(
            "{} Prozesse, davon {} in Apps",
            processes.len(),
            apps
        ));
        self.update_buttons();
    }

    fn restore_selection(&self, key: &str) {
        let model = &self.selection;
        for i in 0..model.n_items() {
            if let Some(r) = model.item(i).and_then(|o| row_of(&o)) {
                if r.key() == key {
                    if model.selected() != i {
                        model.set_selected(i);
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

    fn p(pid: i32, ppid: i32, name: &str, app: Option<&str>, mem: u64) -> ProcInfo {
        ProcInfo {
            pid,
            ppid,
            name: name.into(),
            cmdline: String::new(),
            user: None,
            app_id: app.map(str::to_owned),
            cpu_pct: 0.0,
            mem_bytes: mem,
            swap_bytes: 0,
            disk_bps: 0,
            gpu_pct: None,
            gpu_mem_bytes: None,
        }
    }

    #[test]
    fn groups_apps_and_builds_process_tree() {
        let procs = vec![
            p(1, 0, "systemd", None, 10),
            p(10, 1, "Browser", Some("browser"), 100),
            p(11, 10, "Browser", Some("browser"), 50),
            p(20, 1, "Editor", Some("editor"), 30),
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
        assert_eq!(browser.data.mem, 150);
        assert_eq!(browser.data.count, 2);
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
    fn sorting_orders_by_memory_and_name() {
        let node = |key: &str, name: &str, mem: u64| Node {
            key: key.into(),
            kind: RowKind::Item,
            data: ProcData {
                name: name.into(),
                mem,
                ..Default::default()
            },
            children: vec![],
        };
        let mut nodes = vec![node("a", "b", 5), node("b", "a", 9)];
        sort_nodes(&mut nodes, SortCol::Mem, true);
        assert_eq!(nodes[0].key, "b");
        sort_nodes(&mut nodes, SortCol::Name, false);
        assert_eq!(nodes[0].key, "b");
    }
}

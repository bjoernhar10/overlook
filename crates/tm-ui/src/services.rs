//! Dienste: System- und Benutzerdienste mit Filtern, Suche und Aktionen.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use crate::actions;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use tm_core::{ServiceFilter, ServiceInfo, ServiceScope};

use crate::apps::describe;
use crate::format;
use crate::row::{reconcile, Row, RowKind, ServiceData};

const FILTERS: [(ServiceFilter, &str); 4] = [
    (ServiceFilter::Running, "Laufend"),
    (ServiceFilter::Failed, "Fehlgeschlagen"),
    (ServiceFilter::Stopped, "Gestoppt"),
    (ServiceFilter::Disabled, "Deaktiviert"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Start,
    Stop,
    Restart,
    Enable,
    Disable,
}

fn status_text(s: &ServiceInfo) -> (&'static str, &'static str) {
    if s.active_state == "failed" {
        ("Fehlgeschlagen", "status-failed")
    } else if s.sub_state == "running" {
        ("Läuft", "status-running")
    } else if s.active_state == "activating" {
        ("Startet", "status-running")
    } else {
        ("Gestoppt", "status-stopped")
    }
}

fn unit_file_text(s: &str) -> &'static str {
    match s {
        "enabled" => "Aktiviert",
        "enabled-runtime" => "Aktiviert (Laufzeit)",
        "disabled" => "Deaktiviert",
        "static" => "Statisch",
        "masked" => "Maskiert",
        "indirect" => "Indirekt",
        "generated" => "Generiert",
        "alias" => "Alias",
        _ => "–",
    }
}

fn fill(row: &Row, s: &ServiceInfo, system: bool) {
    let (status, _) = status_text(s);
    let pid = format::opt_pid(s.pid);
    let mem = s
        .mem_bytes
        .map(format::bytes)
        .unwrap_or_else(|| "–".to_owned());
    row.set_cells([
        &s.name,
        &s.description,
        status,
        unit_file_text(&s.unit_file_state),
        &pid,
        &mem,
        "",
        "",
    ]);
    row.set_state(status);
    row.set_service(ServiceData {
        name: s.name.clone(),
        description: s.description.clone(),
        active: s.active_state.clone(),
        sub: s.sub_state.clone(),
        unit_file: s.unit_file_state.clone(),
        system,
        kind: s.kind,
    });
}

fn info_of(d: &ServiceData) -> ServiceInfo {
    ServiceInfo {
        name: d.name.clone(),
        description: d.description.clone(),
        active_state: d.active.clone(),
        sub_state: d.sub.clone(),
        unit_file_state: d.unit_file.clone(),
        pid: None,
        mem_bytes: None,
        kind: d.kind,
    }
}

fn row_of(obj: &glib::Object) -> Option<Row> {
    if let Some(r) = obj.downcast_ref::<gtk::TreeListRow>() {
        r.item().and_downcast::<Row>()
    } else {
        obj.clone().downcast::<Row>().ok()
    }
}

pub struct ServicesView {
    pub root: gtk::Box,
    pub search: gtk::SearchEntry,
    root_store: gio::ListStore,
    registry: RefCell<HashMap<String, Row>>,
    selection: gtk::SingleSelection,
    columns: Vec<(usize, gtk::ColumnViewColumn)>,
    sort: RefCell<Option<(usize, bool)>>,
    query: Rc<RefCell<String>>,
    active_filters: Rc<RefCell<Vec<ServiceFilter>>>,
    kind_model: gtk::FilterListModel,
    filter: gtk::CustomFilter,
    tree: gtk::TreeListModel,
    start_btn: gtk::Button,
    stop_btn: gtk::Button,
    restart_btn: gtk::Button,
    enable_btn: gtk::Button,
    refresh_btn: gtk::Button,
    hint: gtk::Label,
    summary: gtk::Label,
    toast: Box<dyn Fn(String)>,
    expanded_once: Cell<bool>,
    system: RefCell<Vec<ServiceInfo>>,
    user: RefCell<Vec<ServiceInfo>>,
}

impl ServicesView {
    pub fn new(toast: impl Fn(String) + 'static) -> Rc<Self> {
        let root_store = gio::ListStore::new::<Row>();
        let tree = gtk::TreeListModel::new(root_store.clone(), false, false, |obj| {
            let row = obj.downcast_ref::<Row>()?;
            let children = row.children()?;
            Some(children.upcast())
        });

        let query = Rc::new(RefCell::new(String::new()));
        let active_filters: Rc<RefCell<Vec<ServiceFilter>>> = Rc::new(RefCell::new(Vec::new()));
        let q2 = query.clone();
        let f2 = active_filters.clone();
        let filter = gtk::CustomFilter::new(move |obj| {
            let Some(row) = row_of(obj) else {
                return true;
            };
            if row.kind() == RowKind::Section {
                return true;
            }
            let d = row.service();
            let needle = q2.borrow().to_lowercase();
            if !needle.is_empty()
                && !d.name.to_lowercase().contains(&needle)
                && !d.description.to_lowercase().contains(&needle)
            {
                return false;
            }
            let filters = f2.borrow();
            if filters.is_empty() {
                return true;
            }
            let info = info_of(&d);
            filters.iter().any(|f| info.matches(*f))
        });
        let filtered = gtk::FilterListModel::new(Some(tree.clone()), Some(filter.clone()));
        let kind_filter: Rc<Cell<Option<tm_core::UnitKind>>> = Rc::new(Cell::new(None));
        let kind_model = gtk::FilterListModel::new(
            Some(filtered),
            Some(gtk::CustomFilter::new({
                let kf = kind_filter.clone();
                move |obj| {
                    let Some(want) = kf.get() else {
                        return true;
                    };
                    match row_of(obj) {
                        Some(row) if row.kind() != RowKind::Section => row.service().kind == want,
                        _ => true,
                    }
                }
            })),
        );
        let selection = gtk::SingleSelection::new(Some(kind_model.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);

        let view = gtk::ColumnView::new(Some(selection.clone()));
        view.add_css_class("data-view");
        view.set_show_column_separators(false);
        view.set_show_row_separators(false);

        let mut columns = Vec::new();
        let titles = [
            ("Name", true, 0),
            ("Beschreibung", true, 0),
            ("Status", false, 140),
            ("Starttyp", false, 140),
            ("PID", false, 72),
            ("Speicher", false, 104),
        ];
        for (i, (title, expand, width)) in titles.iter().enumerate() {
            let factory = gtk::SignalListItemFactory::new();
            let is_name = i == 0;
            let is_status = i == 2;
            let numeric = i >= 4;
            factory.connect_setup(move |_, item| {
                let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                let label = gtk::Label::new(None);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                if numeric {
                    label.set_xalign(1.0);
                    label.set_margin_end(if i == 5 { 18 } else { 6 });
                    label.add_css_class("num");
                } else {
                    label.set_xalign(0.0);
                }
                if is_name {
                    let expander = gtk::TreeExpander::new();
                    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                    let kind = gtk::Label::new(None);
                    kind.add_css_class("unit-kind");
                    b.append(&label);
                    b.append(&kind);
                    expander.set_child(Some(&b));
                    item.set_child(Some(&expander));
                } else if is_status {
                    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                    let dot = gtk::Label::new(Some("●"));
                    dot.add_css_class("status-dot");
                    b.append(&dot);
                    b.append(&label);
                    item.set_child(Some(&b));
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
                let label;
                let mut dot = None;
                if is_name {
                    let Some(exp) = item.child().and_downcast::<gtk::TreeExpander>() else {
                        return;
                    };
                    exp.set_list_row(Some(&tlr));
                    let Some(b) = exp.child().and_downcast::<gtk::Box>() else {
                        return;
                    };
                    let Some(l) = b.first_child().and_downcast::<gtk::Label>() else {
                        return;
                    };
                    if let Some(k) = b.last_child().and_downcast::<gtk::Label>() {
                        let text = match row.service().kind {
                            tm_core::UnitKind::Socket => "Socket",
                            tm_core::UnitKind::Timer => "Timer",
                            tm_core::UnitKind::Other => "Unit",
                            tm_core::UnitKind::Service => "",
                        };
                        k.set_label(text);
                        k.set_visible(!text.is_empty() && row.kind() != RowKind::Section);
                    }
                    label = l;
                } else if is_status {
                    let Some(b) = item.child().and_downcast::<gtk::Box>() else {
                        return;
                    };
                    dot = b.first_child().and_downcast::<gtk::Label>();
                    let Some(l) = b.last_child().and_downcast::<gtk::Label>() else {
                        return;
                    };
                    label = l;
                } else {
                    let Some(l) = item.child().and_downcast::<gtk::Label>() else {
                        return;
                    };
                    label = l;
                }
                if row.kind() == RowKind::Section {
                    label.add_css_class("section-cell");
                } else {
                    label.remove_css_class("section-cell");
                }
                if let Some(dot) = dot {
                    for c in ["status-running", "status-failed", "status-stopped"] {
                        dot.remove_css_class(c);
                    }
                    if row.kind() == RowKind::Section {
                        dot.set_visible(false);
                    } else {
                        dot.set_visible(true);
                        let d = row.service();
                        dot.add_css_class(status_text(&info_of(&d)).1);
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
            } else {
                column.set_fixed_width(if i == 5 { 124 } else { *width });
            }
            column.set_sorter(Some(&gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal)));
            view.append_column(&column);
            columns.push((i, column));
        }

        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&view));
        scroll.set_vexpand(true);
        scroll.set_hexpand(true);
        scroll.add_css_class("table-scroll");
        scroll.set_overflow(gtk::Overflow::Hidden);
        view.set_overflow(gtk::Overflow::Hidden);

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Dienste suchen"));
        search.set_hexpand(true);

        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        chips.add_css_class("chips");
        let kind_drop = gtk::DropDown::from_strings(&["Alle Typen", "Dienste", "Sockets", "Timer"]);
        kind_drop.add_css_class("kind-drop");
        kind_drop.set_tooltip_text(Some("Nach Unit-Typ filtern"));
        chips.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        chips.append(&kind_drop);
        let mut chip_buttons = Vec::new();
        for (_, label) in FILTERS {
            let b = gtk::ToggleButton::with_label(label);
            b.add_css_class("chip");
            chips.append(&b);
            chip_buttons.push(b);
        }

        let start_btn = gtk::Button::with_label("Start");
        let stop_btn = gtk::Button::with_label("Stop");
        let restart_btn = gtk::Button::with_label("Neu starten");
        let enable_btn = gtk::Button::with_label("Aktivieren");
        let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
        refresh_btn.set_tooltip_text(Some("Dienste neu laden"));
        refresh_btn.add_css_class("action");
        for b in [&start_btn, &stop_btn, &restart_btn, &enable_btn] {
            b.add_css_class("action");
            b.set_sensitive(false);
        }

        let summary = gtk::Label::new(None);
        summary.set_xalign(0.0);
        summary.add_css_class("summary");
        summary.set_hexpand(true);

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        bar.add_css_class("action-bar");
        let hint = gtk::Label::new(Some("Beispieldaten"));
        hint.add_css_class("hint");
        hint.set_visible(false);
        hint.set_tooltip_text(Some("Es werden Beispieldaten angezeigt."));
        bar.append(&chips);
        bar.append(&hint);
        bar.append(&summary);
        bar.append(&start_btn);
        bar.append(&stop_btn);
        bar.append(&enable_btn);
        bar.append(&refresh_btn);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("page");
        root.append(&scroll);
        root.append(&bar);

        let this = Rc::new(Self {
            root,
            search: search.clone(),
            root_store,
            registry: RefCell::new(HashMap::new()),
            selection,
            columns,
            sort: RefCell::new(None),
            query,
            active_filters,
            kind_model: kind_model.clone(),
            filter,
            tree,
            start_btn: start_btn.clone(),
            stop_btn: stop_btn.clone(),
            restart_btn: restart_btn.clone(),
            enable_btn: enable_btn.clone(),
            refresh_btn: refresh_btn.clone(),
            hint,
            summary,
            toast: Box::new(toast),
            expanded_once: Cell::new(false),
            system: RefCell::new(Vec::new()),
            user: RefCell::new(Vec::new()),
        });

        {
            let t = Rc::downgrade(&this);
            kind_drop.connect_selected_notify(move |d| {
                kind_filter.set(match d.selected() {
                    1 => Some(tm_core::UnitKind::Service),
                    2 => Some(tm_core::UnitKind::Socket),
                    3 => Some(tm_core::UnitKind::Timer),
                    _ => None,
                });
                if let Some(t) = t.upgrade() {
                    if let Some(f) = t.kind_model.filter() {
                        f.changed(gtk::FilterChange::Different);
                    }
                    t.update_summary();
                }
            });
        }
        for (i, b) in chip_buttons.iter().enumerate() {
            let t = Rc::downgrade(&this);
            b.connect_toggled(move |b| {
                if let Some(t) = t.upgrade() {
                    let f = FILTERS[i].0;
                    let mut list = t.active_filters.borrow_mut();
                    list.retain(|x| *x != f);
                    if b.is_active() {
                        list.push(f);
                    }
                    drop(list);
                    t.filter.changed(gtk::FilterChange::Different);
                    t.update_summary();
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            search.connect_search_changed(move |e| {
                if let Some(t) = t.upgrade() {
                    *t.query.borrow_mut() = e.text().trim().to_owned();
                    t.filter.changed(gtk::FilterChange::Different);
                    t.update_summary();
                }
            });
        }
        if let Some(sorter) = view.sorter().and_downcast::<gtk::ColumnViewSorter>() {
            for signal_order in [false, true] {
                let t = Rc::downgrade(&this);
                let s2 = sorter.clone();
                let cb = move |_: &gtk::ColumnViewSorter| {
                    if let Some(t) = t.upgrade() {
                        t.read_sort(&s2);
                    }
                };
                if signal_order {
                    sorter.connect_primary_sort_order_notify(cb);
                } else {
                    sorter.connect_primary_sort_column_notify(cb);
                }
            }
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
            refresh_btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.reload();
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            enable_btn.connect_clicked(move |b| {
                if let Some(t) = t.upgrade() {
                    let action = if b.label().as_deref() == Some("Aktivieren") {
                        Action::Enable
                    } else {
                        Action::Disable
                    };
                    t.act(action);
                }
            });
        }
        for (btn, action) in [
            (&start_btn, Action::Start),
            (&stop_btn, Action::Stop),
            (&restart_btn, Action::Restart),
        ] {
            let t = Rc::downgrade(&this);
            btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.act(action);
                }
            });
        }
        this
    }

    fn read_sort(self: &Rc<Self>, sorter: &gtk::ColumnViewSorter) {
        let Some(col) = sorter.primary_sort_column() else {
            *self.sort.borrow_mut() = None;
            self.rebuild();
            return;
        };
        let Some((idx, _)) = self.columns.iter().find(|(_, c)| *c == col) else {
            return;
        };
        let desc = sorter.primary_sort_order() == gtk::SortType::Descending;
        *self.sort.borrow_mut() = Some((*idx, desc));
        self.rebuild();
    }

    #[allow(dead_code)]
    pub fn focus_search(&self) {
        self.search.grab_focus();
    }

    fn selected(&self) -> Option<Row> {
        self.selection
            .selected_item()
            .and_then(|o| row_of(&o))
            .filter(|r| r.kind() != RowKind::Section)
    }

    fn update_buttons(&self) {
        let sel = self.selected();
        let (start, stop) = match &sel {
            Some(r) => {
                let d = r.service();
                let running = d.sub == "running";
                (!running, running)
            }
            None => (false, false),
        };
        self.start_btn.set_sensitive(start);
        self.stop_btn.set_sensitive(stop);
        self.restart_btn.set_sensitive(sel.is_some());
        match &sel {
            Some(r) => {
                let disabled = r.service().unit_file == "disabled";
                self.enable_btn.set_label(if disabled {
                    "Aktivieren"
                } else {
                    "Deaktivieren"
                });
                self.enable_btn.set_sensitive(true);
            }
            None => self.enable_btn.set_sensitive(false),
        }
    }

    fn act(self: &Rc<Self>, action: Action) {
        let Some(row) = self.selected() else {
            return;
        };
        let d = row.service();
        let scope = if d.system {
            ServiceScope::System
        } else {
            ServiceScope::User
        };
        let t = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mapped = match action {
                Action::Start => actions::ServiceAction::Start,
                Action::Stop => actions::ServiceAction::Stop,
                Action::Restart => actions::ServiceAction::Restart,
                Action::Enable => actions::ServiceAction::Enable,
                Action::Disable => actions::ServiceAction::Disable,
            };
            let res = actions::service(mapped, scope, d.name.clone()).await;
            let Some(t) = t.upgrade() else {
                return;
            };
            match res {
                Ok(()) => {
                    let verb = match action {
                        Action::Start => "gestartet",
                        Action::Stop => "gestoppt",
                        Action::Restart => "neu gestartet",
                        Action::Enable => "aktiviert",
                        Action::Disable => "deaktiviert",
                    };
                    (t.toast)(format!("{} {verb}", d.name));
                    // systemd braucht einen Moment, bis der neue Zustand sichtbar ist.
                    glib::timeout_future(Duration::from_secs(1)).await;
                    t.reload();
                }
                Err(e) => (t.toast)(format!("{}: {}", d.name, describe(&e))),
            }
        });
    }

    /// Lädt die Dienste im Hintergrund (blockierende D-Bus-Aufrufe).
    pub fn reload(self: &Rc<Self>) {
        let t = Rc::downgrade(self);
        self.refresh_btn.set_sensitive(false);
        glib::spawn_future_local(async move {
            let lists = actions::service_lists().await;
            let Some(t) = t.upgrade() else {
                return;
            };
            t.refresh_btn.set_sensitive(true);
            match lists.system {
                Ok(list) => *t.system.borrow_mut() = list,
                Err(e) => (t.toast)(format!("Systemdienste: {}", describe(&e))),
            }
            match lists.user {
                Ok(list) => *t.user.borrow_mut() = list,
                Err(e) => (t.toast)(format!("Benutzerdienste: {}", describe(&e))),
            }
            t.hint.set_visible(lists.mock);
            if lists.dbus_fallback {
                t.hint.set_label("D-Bus nicht erreichbar – Beispieldaten");
                t.hint.set_tooltip_text(Some(
                    "Die Dienste konnten nicht geladen werden. Bitte später neu laden.",
                ));
            } else {
                t.hint.set_label("Beispieldaten");
                t.hint
                    .set_tooltip_text(Some("Es werden Beispieldaten angezeigt."));
            }
            t.rebuild();
        });
    }

    fn rebuild(self: &Rc<Self>) {
        let selected_key = self
            .selection
            .selected_item()
            .and_then(|o| row_of(&o))
            .map(|r| r.key());
        let system = self.system.borrow().clone();
        let user = self.user.borrow().clone();
        let sort = *self.sort.borrow();

        let mut registry = self.registry.borrow_mut();
        let mut sections = Vec::new();
        for (key, title, list, is_system) in [
            ("section:system", "Systemdienste", &system, true),
            ("section:user", "Benutzerdienste", &user, false),
        ] {
            let section = registry
                .entry(key.to_owned())
                .or_insert_with(|| Row::new(key, RowKind::Section))
                .clone();
            section.set_c0(format!("{title} ({})", list.len()));
            let child_store = section.ensure_children();
            let mut items: Vec<&ServiceInfo> = list.iter().collect();
            items.sort_by(|a, b| {
                let o = match sort {
                    Some((1, _)) => a
                        .description
                        .to_lowercase()
                        .cmp(&b.description.to_lowercase()),
                    Some((2, _)) => status_text(a).0.cmp(status_text(b).0),
                    Some((3, _)) => a.unit_file_state.cmp(&b.unit_file_state),
                    Some((4, _)) => a.pid.cmp(&b.pid),
                    Some((5, _)) => a.mem_bytes.cmp(&b.mem_bytes),
                    _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                };
                let o = if matches!(sort, Some((_, true))) {
                    o.reverse()
                } else {
                    o
                };
                o.then_with(|| a.name.cmp(&b.name))
            });
            let mut desired = Vec::new();
            for s in items {
                let k = format!("{key}/{}", s.name);
                let row = registry
                    .entry(k.clone())
                    .or_insert_with(|| Row::new(&k, RowKind::Item))
                    .clone();
                fill(&row, s, is_system);
                desired.push(row);
            }
            reconcile(&child_store, &desired);
            sections.push(section);
        }
        reconcile(&self.root_store, &sections);
        drop(registry);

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
        self.filter.changed(gtk::FilterChange::Different);
        if let Some(key) = selected_key {
            for i in 0..self.selection.n_items() {
                if let Some(r) = self.selection.item(i).and_then(|o| row_of(&o)) {
                    if r.key() == key {
                        if self.selection.selected() != i {
                            self.selection.set_selected(i);
                        }
                        break;
                    }
                }
            }
        }
        self.update_summary();
        self.update_buttons();
    }

    fn update_summary(&self) {
        let total = self.system.borrow().len() + self.user.borrow().len();
        let shown = self.selection.n_items().saturating_sub(2);
        if shown as usize == total {
            self.summary.set_label(&format!("{total} Dienste"));
        } else {
            self.summary
                .set_label(&format!("{shown} von {total} Diensten"));
        }
    }
}

#[allow(dead_code)]
fn _unused(_: Ordering) {}

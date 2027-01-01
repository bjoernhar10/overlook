//! Services view: system and user systemd units with filters, search, and actions.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use tm_core::{ServiceFilter, ServiceInfo, ServiceScope};

use crate::actions;
use crate::apps::{cmp_opt_dir, describe};
use crate::dialogs;
use crate::format::{self, UnitPrefs};
use crate::row::{reconcile, Row, RowKind, ServiceData};

const FILTERS: [(ServiceFilter, &str); 4] = [
    (ServiceFilter::Running, "Running"),
    (ServiceFilter::Failed, "Failed"),
    (ServiceFilter::Stopped, "Stopped"),
    (ServiceFilter::Disabled, "Disabled"),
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
        ("Failed", "status-failed")
    } else if s.sub_state == "running" {
        ("Running", "status-running")
    } else if s.active_state == "activating" {
        ("Starting", "status-running")
    } else {
        ("Stopped", "status-stopped")
    }
}

fn unit_file_text(s: &str) -> &'static str {
    match s {
        "enabled" => "Enabled",
        "enabled-runtime" => "Enabled (runtime)",
        "disabled" => "Disabled",
        "static" => "Static",
        "masked" => "Masked",
        "indirect" => "Indirect",
        "generated" => "Generated",
        "alias" => "Alias",
        _ => "–",
    }
}

fn fill(row: &Row, s: &ServiceInfo, system: bool, units: UnitPrefs) {
    let (status, _) = status_text(s);
    let pid = format::opt_pid(s.pid);
    let mem = s
        .mem_bytes
        .map(|b| format::bytes_with(b, units.mem))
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
        pid: s.pid,
        mem_bytes: s.mem_bytes,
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

fn sort_services(items: &mut [&ServiceInfo], sort: Option<(usize, bool)>) {
    let (col, desc) = sort.unwrap_or((0, false));
    items.sort_by(|a, b| {
        let primary = match col {
            1 => {
                let o = a
                    .description
                    .to_lowercase()
                    .cmp(&b.description.to_lowercase());
                if desc {
                    o.reverse()
                } else {
                    o
                }
            }
            2 => {
                let o = status_text(a).0.cmp(status_text(b).0);
                if desc {
                    o.reverse()
                } else {
                    o
                }
            }
            3 => {
                let o = unit_file_text(&a.unit_file_state).cmp(unit_file_text(&b.unit_file_state));
                if desc {
                    o.reverse()
                } else {
                    o
                }
            }
            4 => cmp_opt_dir(a.pid, b.pid, desc),
            5 => cmp_opt_dir(a.mem_bytes, b.mem_bytes, desc),
            _ => {
                let o = a.name.to_lowercase().cmp(&b.name.to_lowercase());
                if desc {
                    o.reverse()
                } else {
                    o
                }
            }
        };
        primary.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

pub struct ServicesView {
    pub root: gtk::Box,
    pub search: gtk::SearchEntry,
    root_store: gio::ListStore,
    registry: RefCell<HashMap<String, Row>>,
    selection: gtk::SingleSelection,
    empty: crate::empty::EmptyState,
    columns: Vec<(usize, gtk::ColumnViewColumn)>,
    sort: RefCell<Option<(usize, bool)>>,
    query: Rc<RefCell<String>>,
    active_filters: Rc<RefCell<Vec<ServiceFilter>>>,
    kind_model: gtk::FilterListModel,
    filter: gtk::CustomFilter,
    tree: gtk::TreeListModel,
    details_btn: gtk::Button,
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
    units: Cell<UnitPrefs>,
    window: glib::WeakRef<gtk::Window>,
}

impl ServicesView {
    pub fn new(window: &impl IsA<gtk::Window>, toast: impl Fn(String) + 'static) -> Rc<Self> {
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
        let scope_filter: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
        let kind_model = gtk::FilterListModel::new(
            Some(filtered),
            Some(gtk::CustomFilter::new({
                let kf = kind_filter.clone();
                let sf = scope_filter.clone();
                move |obj| {
                    let row = match row_of(obj) {
                        Some(row) if row.kind() != RowKind::Section => row,
                        _ => return true,
                    };
                    if let Some(want) = kf.get() {
                        if row.service().kind != want {
                            return false;
                        }
                    }
                    if let Some(system) = sf.get() {
                        if row.service().system != system {
                            return false;
                        }
                    }
                    true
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
            ("Name", true, 240),
            ("Description", true, 240),
            ("Status", false, 112),
            ("Start type", false, 112),
            ("PID", false, 72),
            ("Memory", false, 96),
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
                    label.set_margin_end(0);
                    label.add_css_class("num");
                } else {
                    label.set_xalign(0.0);
                }
                if is_name {
                    let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                    let kind = gtk::Label::new(None);
                    kind.add_css_class("unit-kind");
                    kind.set_valign(gtk::Align::Center);
                    box_.append(&label);
                    box_.append(&kind);
                    let expander = gtk::TreeExpander::new();
                    expander.set_child(Some(&box_));
                    item.set_child(Some(&expander));
                } else if is_status {
                    let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                    let dot = gtk::Label::new(Some("●"));
                    dot.add_css_class("status-dot");
                    box_.append(&dot);
                    box_.append(&label);
                    item.set_child(Some(&box_));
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
                if i <= 1 {
                    crate::theme::bind_tooltip(&label);
                }
                if i == 1 {
                    label.add_css_class("description-cell");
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
            column.set_fixed_width(*width);
            if *expand {
                column.set_expand(true);
            }
            column.set_sorter(Some(&gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal)));
            view.append_column(&column);
            columns.push((i, column));
        }

        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&view));
        scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        scroll.set_vexpand(true);
        let empty = crate::empty::EmptyState::new("Clear filters");
        let overlay = gtk::Overlay::new();
        overlay.set_vexpand(true);
        overlay.set_child(Some(&scroll));
        overlay.add_overlay(&empty.root);
        let scroll = overlay;
        scroll.set_hexpand(true);
        scroll.add_css_class("table-scroll");
        scroll.set_overflow(gtk::Overflow::Hidden);
        view.set_overflow(gtk::Overflow::Hidden);

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search services"));
        search.set_hexpand(true);

        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        chips.add_css_class("chips");
        let kind_drop =
            gtk::DropDown::from_strings(&["All types", "Services", "Sockets", "Timers"]);
        kind_drop.add_css_class("kind-drop");
        kind_drop.set_tooltip_text(Some("Filter by unit type"));
        chips.append(&kind_drop);
        let scope_drop = gtk::DropDown::from_strings(&["System and user", "System", "User"]);
        scope_drop.add_css_class("kind-drop");
        scope_drop.set_tooltip_text(Some("Filter by scope"));
        chips.append(&scope_drop);
        let mut chip_buttons = Vec::new();
        for (_, label) in FILTERS {
            let b = gtk::ToggleButton::with_label(label);
            b.add_css_class("chip");
            chips.append(&b);
            chip_buttons.push(b);
        }

        let details_btn = gtk::Button::with_label("Details");
        details_btn.add_css_class("action");
        details_btn.set_sensitive(false);
        let start_btn = gtk::Button::with_label("Start");
        let stop_btn = gtk::Button::with_label("Stop");
        let restart_btn = gtk::Button::with_label("Restart");
        let enable_btn = gtk::Button::with_label("Enable");
        let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
        refresh_btn.set_tooltip_text(Some("Reload services"));
        refresh_btn.update_property(&[gtk::accessible::Property::Label("Reload services")]);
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
        let hint = gtk::Label::new(Some("Sample data"));
        hint.add_css_class("hint");
        hint.set_visible(false);
        hint.set_tooltip_text(Some("Sample data is being displayed"));
        bar.append(&summary);
        bar.append(&details_btn);
        bar.append(&start_btn);
        bar.append(&stop_btn);
        bar.append(&restart_btn);
        bar.append(&enable_btn);
        bar.append(&refresh_btn);

        let filters = gtk::Box::new(gtk::Orientation::Horizontal, crate::theme::space::S);
        filters.add_css_class("filter-bar");
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        filters.append(&chips);
        filters.append(&spacer);
        filters.append(&hint);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("page");
        root.append(&filters);
        root.append(&scroll);
        root.append(&bar);
        crate::theme::align_numeric_headers(&view, &[4, 5], None);

        let this = Rc::new(Self {
            root,
            search: search.clone(),
            root_store,
            registry: RefCell::new(HashMap::new()),
            selection,
            empty,
            columns,
            sort: RefCell::new(None),
            query,
            active_filters,
            kind_model: kind_model.clone(),
            filter,
            tree,
            details_btn: details_btn.clone(),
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
            units: Cell::new(UnitPrefs::default()),
            window: {
                let wref = glib::WeakRef::new();
                wref.set(Some(&window.clone().upcast::<gtk::Window>()));
                wref
            },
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
                    t.update_empty();
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            scope_drop.connect_selected_notify(move |d| {
                scope_filter.set(match d.selected() {
                    1 => Some(true),
                    2 => Some(false),
                    _ => None,
                });
                if let Some(t) = t.upgrade() {
                    if let Some(f) = t.kind_model.filter() {
                        f.changed(gtk::FilterChange::Different);
                    }
                    t.update_summary();
                    t.update_empty();
                }
            });
        }
        for (i, b) in chip_buttons.iter().enumerate() {
            let t = Rc::downgrade(&this);
            let flt = FILTERS[i].0;
            b.connect_toggled(move |btn| {
                if let Some(t) = t.upgrade() {
                    t.toggle_filter(flt, btn.is_active());
                }
            });
        }

        if let Some(sorter) = view.sorter().and_downcast::<gtk::ColumnViewSorter>() {
            let t = Rc::downgrade(&this);
            sorter.connect_changed(move |s, _| {
                let Some(t) = t.upgrade() else { return };
                let Some(col) = s.primary_sort_column() else {
                    return;
                };
                if let Some((idx, _)) = t.columns.iter().find(|(_, c)| *c == col) {
                    let desc = s.primary_sort_order() == gtk::SortType::Descending;
                    *t.sort.borrow_mut() = Some((*idx, desc));
                    t.rebuild();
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
            search.connect_search_changed(move |e| {
                if let Some(t) = t.upgrade() {
                    *t.query.borrow_mut() = e.text().trim().to_owned();
                    t.filter.changed(gtk::FilterChange::Different);
                    t.update_summary();
                    t.update_empty();
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            this.empty.button.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.clear_filters();
                }
            });
        }
        for (btn, act) in [
            (start_btn, Action::Start),
            (stop_btn, Action::Stop),
            (restart_btn, Action::Restart),
        ] {
            let t = Rc::downgrade(&this);
            btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.act(act);
                }
            });
        }
        {
            let t = Rc::downgrade(&this);
            enable_btn.connect_clicked(move |_| {
                let Some(t) = t.upgrade() else { return };
                let Some(row) = t.selected() else { return };
                let act = match row.service().unit_file.as_str() {
                    "enabled" | "enabled-runtime" => Action::Disable,
                    "disabled" => Action::Enable,
                    _ => return,
                };
                t.act(act);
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
            add_act("start", |t| t.act(Action::Start));
            add_act("stop", |t| t.act(Action::Stop));
            add_act("restart", |t| t.act(Action::Restart));
            add_act("details", |t| t.show_selected_details());
            view.insert_action_group("svc", Some(&action_group));

            let menu = gio::Menu::new();
            menu.append(Some("Start"), Some("svc.start"));
            menu.append(Some("Stop"), Some("svc.stop"));
            menu.append(Some("Restart"), Some("svc.restart"));
            let sec = gio::Menu::new();
            sec.append(Some("Details"), Some("svc.details"));
            menu.append_section(None, &sec);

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
                if t.selected().is_some() {
                    popover
                        .set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                    popover.popup();
                }
            });
            view.add_controller(gesture);
        }
        {
            let t = Rc::downgrade(&this);
            refresh_btn.connect_clicked(move |_| {
                if let Some(t) = t.upgrade() {
                    t.reload();
                }
            });
        }

        this
    }

    fn toggle_filter(&self, flt: ServiceFilter, active: bool) {
        let mut f = self.active_filters.borrow_mut();
        if active {
            if !f.contains(&flt) {
                f.push(flt);
            }
        } else {
            f.retain(|x| *x != flt);
        }
        drop(f);
        self.filter.changed(gtk::FilterChange::Different);
        self.update_summary();
        self.update_empty();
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
        let has_selection = self.selected().is_some();
        for b in [
            &self.details_btn,
            &self.start_btn,
            &self.stop_btn,
            &self.restart_btn,
            &self.enable_btn,
        ] {
            b.set_visible(has_selection);
        }
        let Some(row) = self.selected() else {
            self.details_btn.set_sensitive(false);
            self.start_btn.set_sensitive(false);
            self.stop_btn.set_sensitive(false);
            self.restart_btn.set_sensitive(false);
            self.enable_btn.set_sensitive(false);
            return;
        };
        self.details_btn.set_sensitive(true);
        let d = row.service();
        let running = d.sub == "running" || d.active == "activating";
        self.start_btn.set_sensitive(!running);
        self.stop_btn.set_sensitive(running);
        self.restart_btn.set_sensitive(true);
        let toggle = match d.unit_file.as_str() {
            "enabled" | "enabled-runtime" => Some("Disable"),
            "disabled" => Some("Enable"),
            _ => None,
        };
        match toggle {
            Some(label) => {
                self.enable_btn.set_label(label);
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
                        Action::Start => "started",
                        Action::Stop => "stopped",
                        Action::Restart => "restarted",
                        Action::Enable => "enabled",
                        Action::Disable => "disabled",
                    };
                    (t.toast)(format!("{} {verb}", d.name));
                    // Give systemd a moment to publish the updated state.
                    glib::timeout_future(Duration::from_secs(1)).await;
                    t.reload();
                }
                Err(e) => (t.toast)(format!("{}: {}", d.name, describe(&e))),
            }
        });
    }

    /// Loads services on a background thread (blocking D-Bus calls).
    pub fn set_units(self: &Rc<Self>, units: UnitPrefs) {
        if self.units.replace(units) != units {
            self.rebuild();
        }
    }

    pub fn show_selected_details(&self) {
        let Some(row) = self.selected() else {
            return;
        };
        let Some(win) = self.window.upgrade() else {
            return;
        };
        dialogs::show_service_details(&win, &row.service(), self.units.get());
    }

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
                Err(e) => (t.toast)(format!("System services: {}", describe(&e))),
            }
            match lists.user {
                Ok(list) => *t.user.borrow_mut() = list,
                Err(e) => (t.toast)(format!("User services: {}", describe(&e))),
            }
            // Mock data is announced by the banner; only the D-Bus fallback hint stays (A17).
            t.hint.set_visible(lists.mock && lists.dbus_fallback);
            if lists.dbus_fallback {
                t.hint.set_label("D-Bus unavailable — sample data");
                t.hint.set_tooltip_text(Some(
                    "Could not reach systemd over D-Bus; click reload to retry",
                ));
            } else {
                t.hint.set_label("Sample data");
                t.hint
                    .set_tooltip_text(Some("Sample data is being displayed"));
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
            ("section:system", "System services", &system, true),
            ("section:user", "User services", &user, false),
        ] {
            let section = registry
                .entry(key.to_owned())
                .or_insert_with(|| Row::new(key, RowKind::Section))
                .clone();
            section.set_c0(format!("{title} ({})", list.len()));
            let child_store = section.ensure_children();
            let mut items: Vec<&ServiceInfo> = list.iter().collect();
            sort_services(&mut items, sort);
            let mut desired = Vec::new();
            for s in items {
                let k = format!("{key}/{}", s.name);
                let row = registry
                    .entry(k.clone())
                    .or_insert_with(|| Row::new(&k, RowKind::Item))
                    .clone();
                fill(&row, s, is_system, self.units.get());
                desired.push(row);
            }
            reconcile(&child_store, &desired);
            sections.push(section);
        }
        reconcile(&self.root_store, &sections);
        drop(registry);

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
        self.update_empty();
        self.update_buttons();
    }

    fn update_empty(&self) {
        let q = self.query.borrow().clone();
        let filtered = !q.is_empty() || !self.active_filters.borrow().is_empty();
        let any = (0..self.selection.n_items())
            .filter_map(|i| self.selection.item(i).and_then(|o| row_of(&o)))
            .any(|r| r.kind() != RowKind::Section);
        let loaded = !self.system.borrow().is_empty() || !self.user.borrow().is_empty();
        let show = filtered && !any && loaded;
        if show {
            self.empty.title.set_label("No matching services");
            self.empty.text.set_label(&if q.is_empty() {
                "Nothing matches the current filters.".to_owned()
            } else {
                format!("Nothing matches “{q}” with the current filters.")
            });
        }
        self.empty.root.set_visible(show);
    }

    fn clear_filters(self: &Rc<Self>) {
        self.search.set_text("");
        self.active_filters.borrow_mut().clear();
        self.filter.changed(gtk::FilterChange::Different);
        self.update_summary();
        self.update_empty();
        self.update_empty();
    }

    fn update_summary(&self) {
        let total = self.system.borrow().len() + self.user.borrow().len();
        let mut shown = 0usize;
        for i in 0..self.selection.n_items() {
            if let Some(r) = self.selection.item(i).and_then(|o| row_of(&o)) {
                if r.kind() != RowKind::Section {
                    shown += 1;
                }
            }
        }
        if shown == total {
            self.summary.set_label(&format!("{total} services"));
        } else {
            self.summary
                .set_label(&format!("{shown} of {total} services"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tm_core::UnitKind;

    fn svc(name: &str, pid: Option<i32>, mem_bytes: Option<u64>) -> ServiceInfo {
        ServiceInfo {
            name: name.into(),
            description: name.into(),
            active_state: "active".into(),
            sub_state: "running".into(),
            unit_file_state: "enabled".into(),
            pid,
            mem_bytes,
            kind: UnitKind::Service,
        }
    }

    #[test]
    fn services_sort_keeps_missing_pid_and_memory_at_bottom() {
        let a = svc("a.service", None, None);
        let b = svc("b.service", Some(200), Some(1024));
        let c = svc("c.service", Some(50), Some(4096));
        let mut items = vec![&a, &b, &c];

        sort_services(&mut items, Some((4, false)));
        let asc: Vec<_> = items.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(asc, vec!["c.service", "b.service", "a.service"]);

        sort_services(&mut items, Some((4, true)));
        let desc: Vec<_> = items.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(desc, vec!["b.service", "c.service", "a.service"]);

        sort_services(&mut items, Some((5, false)));
        let mem_asc: Vec<_> = items.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(mem_asc, vec!["b.service", "c.service", "a.service"]);
    }
}

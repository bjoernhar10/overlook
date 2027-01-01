//! Startup apps view: XDG autostart entries and systemd user units with an
//! enabled switch, backed by \`tm_core::autostart\`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use gtk::glib;
#[allow(unused_imports)]
use gtk::prelude::*;
use tm_core::{AutostartEntry, AutostartSource};

use crate::apps::describe;
use crate::row::{reconcile, Row, RowKind};

pub struct StartupView {
    pub root: gtk::Box,
    pub search: gtk::SearchEntry,
    store: gio::ListStore,
    query: Rc<RefCell<String>>,
    filter: gtk::CustomFilter,
    summary: gtk::Label,
    refresh_btn: gtk::Button,
    loading: Cell<bool>,
    toast: Box<dyn Fn(String)>,
}

fn source_label(s: AutostartSource) -> &'static str {
    match s {
        AutostartSource::XdgUser => "User autostart",
        AutostartSource::XdgSystem => "System autostart",
        AutostartSource::SystemdUser => "User service",
    }
}

fn text_column(
    title: &str,
    prop: &'static str,
    expand: bool,
    width: i32,
    muted: bool,
) -> gtk::ColumnViewColumn {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        if muted {
            label.add_css_class("description-cell");
        }
        item.set_child(Some(&label));
    });
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(row) = item.item().and_downcast::<Row>() else {
            return;
        };
        let Some(label) = item.child().and_downcast::<gtk::Label>() else {
            return;
        };
        if prop == "c2" {
            label.add_css_class("mono");
        }
        if prop == "c0" || prop == "c2" {
            if row.c4() == "enabled" {
                label.remove_css_class("startup-disabled");
            } else {
                label.add_css_class("startup-disabled");
            }
        }
        let binding = row
            .bind_property(prop, &label, "label")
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
    column.set_expand(expand);
    column.set_fixed_width(width);
    column
}

impl StartupView {
    pub fn new(toast: impl Fn(String) + 'static) -> Rc<Self> {
        let store = gio::ListStore::new::<Row>();
        let query = Rc::new(RefCell::new(String::new()));
        let q = query.clone();
        let filter = gtk::CustomFilter::new(move |obj| {
            let needle = q.borrow().to_lowercase();
            if needle.is_empty() {
                return true;
            }
            obj.downcast_ref::<Row>().is_none_or(|r| {
                r.c0().to_lowercase().contains(&needle)
                    || r.c2().to_lowercase().contains(&needle)
                    || r.c3().to_lowercase().contains(&needle)
            })
        });
        let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let selection = gtk::NoSelection::new(Some(filtered));
        let view = gtk::ColumnView::new(Some(selection));
        view.add_css_class("data-view");
        view.add_css_class("startup-view");
        view.append_column(&text_column("Name", "c0", true, 240, false));
        view.append_column(&text_column("Source", "c1", false, 160, true));
        view.append_column(&text_column("Command", "c2", true, 320, true));

        let this_slot: Rc<RefCell<Option<std::rc::Weak<StartupView>>>> =
            Rc::new(RefCell::new(None));

        // Enabled switch column.
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let switch = gtk::Switch::new();
            switch.set_valign(gtk::Align::Center);
            switch.set_halign(gtk::Align::End);
            item.set_child(Some(&switch));
        });
        {
            let slot = this_slot.clone();
            factory.connect_bind(move |_, item| {
                let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                let Some(row) = item.item().and_downcast::<Row>() else {
                    return;
                };
                let Some(switch) = item.child().and_downcast::<gtk::Switch>() else {
                    return;
                };
                let enabled = row.c4() == "enabled";
                switch.set_active(enabled);
                let id = row.key();
                let slot = slot.clone();
                let handler = switch.connect_active_notify(move |sw| {
                    if let Some(view) = slot.borrow().as_ref().and_then(|w| w.upgrade()) {
                        view.set_enabled(id.clone(), sw.is_active());
                    }
                });
                unsafe {
                    item.set_data("tm-switch-handler", handler);
                }
            });
        }
        factory.connect_unbind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            if let Some(switch) = item.child().and_downcast::<gtk::Switch>() {
                let handler =
                    unsafe { item.steal_data::<glib::SignalHandlerId>("tm-switch-handler") };
                if let Some(h) = handler {
                    switch.disconnect(h);
                }
            }
        });
        let enabled_col = gtk::ColumnViewColumn::new(Some("Enabled"), Some(factory));
        enabled_col.set_fixed_width(88);
        view.append_column(&enabled_col);

        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&view));
        scroll.set_vexpand(true);
        scroll.set_hexpand(true);
        scroll.add_css_class("table-scroll");

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search startup apps"));
        search.set_hexpand(true);

        let summary = gtk::Label::new(None);
        summary.set_xalign(0.0);
        summary.add_css_class("summary");
        summary.set_hexpand(true);
        let refresh_btn = gtk::Button::with_label("Reload");
        refresh_btn.add_css_class("action");
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        bar.add_css_class("action-bar");
        bar.append(&summary);
        bar.append(&refresh_btn);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("page");
        root.append(&scroll);
        root.append(&bar);

        let this = Rc::new(Self {
            root,
            search: search.clone(),
            store,
            query,
            filter,
            summary,
            refresh_btn: refresh_btn.clone(),
            loading: Cell::new(false),
            toast: Box::new(toast),
        });
        *this_slot.borrow_mut() = Some(Rc::downgrade(&this));

        {
            let t = Rc::downgrade(&this);
            search.connect_search_changed(move |e| {
                if let Some(t) = t.upgrade() {
                    *t.query.borrow_mut() = e.text().trim().to_owned();
                    t.filter.changed(gtk::FilterChange::Different);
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
        this
    }

    pub fn reload(self: &Rc<Self>) {
        if self.loading.replace(true) {
            return;
        }
        self.refresh_btn.set_sensitive(false);
        let t = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let entries = gio::spawn_blocking(tm_core::autostart::list)
                .await
                .unwrap_or_default();
            let Some(t) = t.upgrade() else {
                return;
            };
            t.loading.set(false);
            t.refresh_btn.set_sensitive(true);
            t.apply(&entries);
        });
    }

    fn apply(&self, entries: &[AutostartEntry]) {
        let desired: Vec<Row> = entries
            .iter()
            .map(|e| {
                let row = (0..self.store.n_items())
                    .filter_map(|i| self.store.item(i).and_downcast::<Row>())
                    .find(|r| r.key() == e.id)
                    .unwrap_or_else(|| Row::new(&e.id, RowKind::Item));
                let command = e
                    .exec
                    .clone()
                    .or_else(|| e.comment.clone())
                    .unwrap_or_else(|| "–".to_owned());
                row.set_cells_9([
                    &e.name,
                    source_label(e.source),
                    &command,
                    e.comment.as_deref().unwrap_or(""),
                    if e.enabled { "enabled" } else { "disabled" },
                    "",
                    "",
                    "",
                    "",
                ]);
                row
            })
            .collect();
        reconcile(&self.store, &desired);
        let enabled = entries.iter().filter(|e| e.enabled).count();
        self.summary.set_label(&format!(
            "{} startup entries, {} enabled",
            entries.len(),
            enabled
        ));
    }

    fn set_enabled(self: &Rc<Self>, id: String, enabled: bool) {
        // Skip if the model already reflects this state (bind-time updates).
        let current = (0..self.store.n_items())
            .filter_map(|i| self.store.item(i).and_downcast::<Row>())
            .find(|r| r.key() == id)
            .map(|r| r.c4() == "enabled");
        if current == Some(enabled) {
            return;
        }
        let t = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let id2 = id.clone();
            let res = gio::spawn_blocking(move || tm_core::autostart::set_enabled(&id2, enabled))
                .await
                .unwrap_or(Err(tm_core::ActionError::Other(
                    "Action was canceled".into(),
                )));
            let Some(t) = t.upgrade() else {
                return;
            };
            if let Err(e) = res {
                (t.toast)(format!("Could not change startup entry: {}", describe(&e)));
            }
            t.reload();
        });
    }
}

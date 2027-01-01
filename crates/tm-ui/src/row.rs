//! GObject row item for ColumnView and TreeListModel.
//!
//! Row objects are updated in place across snapshots so selection, scroll
//! position, and tree expansion state are preserved.

use std::cell::{Cell, RefCell};

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RowKind {
    Section,
    Group,
    #[default]
    Item,
}

#[derive(Clone, Debug, Default)]
pub struct ProcData {
    pub name: String,
    pub pid: Option<i32>,
    /// All PIDs belonging to this row (a group holds all its member PIDs).
    pub pids: Vec<i32>,
    pub user: Option<String>,
    pub cmdline: String,
    pub cpu: Option<f64>,
    pub mem: u64,
    pub swap: u64,
    pub disk: Option<u64>,
    pub gpu: Option<f64>,
    pub gpu_mem: Option<u64>,
    pub count: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ServiceData {
    pub name: String,
    pub description: String,
    pub active: String,
    pub sub: String,
    pub unit_file: String,
    pub pid: Option<i32>,
    pub mem_bytes: Option<u64>,
    pub system: bool,
    pub kind: tm_core::UnitKind,
}

mod imp {
    use super::*;
    use glib::Properties;

    #[derive(Properties, Default)]
    #[properties(wrapper_type = super::Row)]
    pub struct Row {
        #[property(get, set)]
        pub c0: RefCell<String>,
        #[property(get, set)]
        pub c1: RefCell<String>,
        #[property(get, set)]
        pub c2: RefCell<String>,
        #[property(get, set)]
        pub c3: RefCell<String>,
        #[property(get, set)]
        pub c4: RefCell<String>,
        #[property(get, set)]
        pub c5: RefCell<String>,
        #[property(get, set)]
        pub c6: RefCell<String>,
        #[property(get, set)]
        pub c7: RefCell<String>,
        #[property(get, set)]
        pub c8: RefCell<String>,
        #[property(get, set)]
        pub state: RefCell<String>,
        /// Resolved app icon name or path (loaded asynchronously).
        #[property(get, set)]
        pub icon: RefCell<String>,
        pub app_id: RefCell<String>,

        pub key: RefCell<String>,
        pub kind: Cell<RowKind>,
        pub children: RefCell<Option<gio::ListStore>>,
        pub proc_data: RefCell<ProcData>,
        pub service_data: RefCell<ServiceData>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Row {
        const NAME: &'static str = "TmRow";
        type Type = super::Row;
    }

    #[glib::derived_properties]
    impl ObjectImpl for Row {}
}

glib::wrapper! {
    pub struct Row(ObjectSubclass<imp::Row>);
}

impl Row {
    pub fn new(key: &str, kind: RowKind) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().key.borrow_mut() = key.to_owned();
        obj.imp().kind.set(kind);
        obj
    }

    pub fn app_id(&self) -> String {
        self.imp().app_id.borrow().clone()
    }

    pub fn set_app_id(&self, id: &str) {
        *self.imp().app_id.borrow_mut() = id.to_owned();
    }

    pub fn key(&self) -> String {
        self.imp().key.borrow().clone()
    }

    pub fn kind(&self) -> RowKind {
        self.imp().kind.get()
    }

    pub fn set_cells(&self, cells: [&str; 8]) {
        self.set_cells_9([
            cells[0], cells[1], cells[2], cells[3], cells[4], cells[5], cells[6], cells[7], "",
        ]);
    }

    pub fn set_cells_9(&self, cells: [&str; 9]) {
        if self.c0() != cells[0] {
            self.set_c0(cells[0]);
        }
        if self.c1() != cells[1] {
            self.set_c1(cells[1]);
        }
        if self.c2() != cells[2] {
            self.set_c2(cells[2]);
        }
        if self.c3() != cells[3] {
            self.set_c3(cells[3]);
        }
        if self.c4() != cells[4] {
            self.set_c4(cells[4]);
        }
        if self.c5() != cells[5] {
            self.set_c5(cells[5]);
        }
        if self.c6() != cells[6] {
            self.set_c6(cells[6]);
        }
        if self.c7() != cells[7] {
            self.set_c7(cells[7]);
        }
        if self.c8() != cells[8] {
            self.set_c8(cells[8]);
        }
    }

    pub fn children(&self) -> Option<gio::ListStore> {
        self.imp().children.borrow().clone()
    }

    pub fn ensure_children(&self) -> gio::ListStore {
        let mut c = self.imp().children.borrow_mut();
        c.get_or_insert_with(gio::ListStore::new::<Row>).clone()
    }

    pub fn set_proc(&self, data: ProcData) {
        *self.imp().proc_data.borrow_mut() = data;
    }

    pub fn proc(&self) -> ProcData {
        self.imp().proc_data.borrow().clone()
    }

    pub fn set_service(&self, data: ServiceData) {
        *self.imp().service_data.borrow_mut() = data;
    }

    pub fn service(&self) -> ServiceData {
        self.imp().service_data.borrow().clone()
    }
}

/// Reconciles a ListStore with the desired row order without replacing unchanged rows.
pub fn reconcile(store: &gio::ListStore, desired: &[Row]) {
    let mut i = 0u32;
    while i < store.n_items() {
        let item = store.item(i).and_downcast::<Row>();
        let keep = item.is_some_and(|r| desired.iter().any(|d| d.key() == r.key()));
        if keep {
            i += 1;
        } else {
            store.remove(i);
        }
    }
    for (pos, row) in desired.iter().enumerate() {
        let pos = pos as u32;
        if let Some(existing) = store.item(pos).and_downcast::<Row>() {
            if existing.key() == row.key() {
                continue;
            }
        }
        if let Some(old) = (pos + 1..store.n_items()).find(|&j| {
            store
                .item(j)
                .and_downcast::<Row>()
                .is_some_and(|r| r.key() == row.key())
        }) {
            store.remove(old);
        }
        store.insert(pos, row);
    }
}

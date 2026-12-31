//! Gemeinsames GObject für Zeilen in den Tabellen (Apps/Prozesse und Dienste).

use std::cell::{Cell, RefCell};

use gtk::gio;
use gtk::gio::prelude::*;
use gtk::glib;
use gtk::subclass::prelude::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowKind {
    #[default]
    Item,
    Section,
    Group,
}

/// Rohwerte einer Prozesszeile für Sortierung und Aktionen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcData {
    pub name: String,
    pub pid: Option<i32>,
    pub pids: Vec<i32>,
    pub cpu: f64,
    pub mem: u64,
    pub swap: u64,
    pub disk: u64,
    pub gpu: Option<f64>,
    pub gpu_mem: Option<u64>,
    pub count: usize,
}

/// Rohwerte einer Dienstzeile.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServiceData {
    pub name: String,
    pub description: String,
    pub active: String,
    pub sub: String,
    pub unit_file: String,
    pub system: bool,
    pub kind: tm_core::UnitKind,
}

mod imp {
    use super::*;
    use gtk::glib::Properties;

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
        pub state: RefCell<String>,
        pub key: RefCell<String>,
        pub kind: Cell<RowKind>,
        pub proc: RefCell<ProcData>,
        pub service: RefCell<ServiceData>,
        pub children: RefCell<Option<gio::ListStore>>,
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
        let row: Self = glib::Object::new();
        row.imp().key.replace(key.to_owned());
        row.imp().kind.set(kind);
        row
    }

    pub fn key(&self) -> String {
        self.imp().key.borrow().clone()
    }

    pub fn kind(&self) -> RowKind {
        self.imp().kind.get()
    }

    pub fn set_cells(&self, cells: [&str; 8]) {
        self.set_c0(cells[0]);
        self.set_c1(cells[1]);
        self.set_c2(cells[2]);
        self.set_c3(cells[3]);
        self.set_c4(cells[4]);
        self.set_c5(cells[5]);
        self.set_c6(cells[6]);
        self.set_c7(cells[7]);
    }

    pub fn proc(&self) -> ProcData {
        self.imp().proc.borrow().clone()
    }

    pub fn set_proc(&self, data: ProcData) {
        self.imp().proc.replace(data);
    }

    pub fn service(&self) -> ServiceData {
        self.imp().service.borrow().clone()
    }

    pub fn set_service(&self, data: ServiceData) {
        self.imp().service.replace(data);
    }

    pub fn children(&self) -> Option<gio::ListStore> {
        self.imp().children.borrow().clone()
    }

    pub fn ensure_children(&self) -> gio::ListStore {
        let mut c = self.imp().children.borrow_mut();
        c.get_or_insert_with(gio::ListStore::new::<Row>).clone()
    }

    /// Sucht rekursiv nach Text in den ersten beiden Spalten.
    pub fn matches_text(&self, needle: &str) -> bool {
        if needle.is_empty() {
            return true;
        }
        let n = needle.to_lowercase();
        if self.c0().to_lowercase().contains(&n) || self.c1().to_lowercase().contains(&n) {
            return true;
        }
        if let Some(children) = self.children() {
            for i in 0..children.n_items() {
                if let Some(child) = children.item(i).and_downcast::<Row>() {
                    if child.matches_text(needle) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// Gleicht einen ListStore an die gewünschte Reihenfolge von Zeilen an,
/// ohne bestehende Objekte zu ersetzen (Auswahl und Aufklappzustand bleiben).
pub fn reconcile(store: &gio::ListStore, desired: &[Row]) {
    use gtk::prelude::*;
    // Entfernen, was nicht mehr gewünscht ist.
    let wanted: std::collections::HashSet<String> = desired.iter().map(Row::key).collect();
    let mut i = 0;
    while i < store.n_items() {
        let keep = store
            .item(i)
            .and_downcast::<Row>()
            .is_some_and(|r| wanted.contains(&r.key()));
        if keep {
            i += 1;
        } else {
            store.remove(i);
        }
    }
    // Einfügen / Verschieben in die gewünschte Reihenfolge.
    for (pos, row) in desired.iter().enumerate() {
        let pos = pos as u32;
        let at_pos = store.item(pos).and_downcast::<Row>();
        if at_pos.as_ref().is_some_and(|r| r.key() == row.key()) {
            continue;
        }
        // Falls vorhanden, an alter Stelle entfernen.
        if let Some(old) = (0..store.n_items()).find(|&j| {
            store
                .item(j)
                .and_downcast::<Row>()
                .is_some_and(|r| r.key() == row.key())
        }) {
            store.remove(old);
        }
        store.insert(pos.min(store.n_items()), row);
    }
    while store.n_items() > desired.len() as u32 {
        store.remove(store.n_items() - 1);
    }
}

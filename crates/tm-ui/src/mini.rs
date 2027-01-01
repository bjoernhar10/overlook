//! Compact mini view: a small separate window with accent-colored sparklines
//! and current values for CPU, Memory, GPU, Network, and Disk.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::devices::{Device, DeviceKind};
use crate::graph::{self, Rgb, Scale};
use crate::theme::space;

type CloseCb = RefCell<Option<Box<dyn Fn((i32, i32))>>>;
type SparkData = Rc<RefCell<(Vec<Option<f64>>, Rgb, Scale, usize)>>;

const ROWS: [(DeviceKind, &str); 5] = [
    (DeviceKind::Cpu, "CPU"),
    (DeviceKind::Mem, "Memory"),
    (DeviceKind::Gpu, "GPU"),
    (DeviceKind::Net, "Network"),
    (DeviceKind::Disk, "Disk"),
];

struct MiniRow {
    kind: DeviceKind,
    root: gtk::Box,
    name: gtk::Label,
    value: gtk::Label,
    spark: gtk::DrawingArea,
    data: SparkData,
    device_id: RefCell<Option<String>>,
}

pub struct MiniView {
    pub window: adw::Window,
    rows: Vec<MiniRow>,
    last_size: Cell<(i32, i32)>,
    on_close: CloseCb,
    on_expand: RefCell<Option<Box<dyn Fn()>>>,
    #[allow(clippy::type_complexity)]
    on_device: RefCell<Option<Box<dyn Fn(String)>>>,
}

impl MiniView {
    pub fn new(app: Option<&adw::Application>, size: (i32, i32)) -> Rc<Self> {
        let window = adw::Window::builder()
            .title("Overlook Mini")
            .default_width(size.0.max(240))
            .default_height(size.1.max(220))
            .build();
        if let Some(app) = app {
            window.set_application(Some(app));
        }
        window.add_css_class("overlook");
        window.add_css_class("mini-window");
        window.set_size_request(240, 220);

        let header = adw::HeaderBar::new();
        header.add_css_class("top-bar");
        let title = gtk::Label::new(Some("Overlook Mini"));
        title.add_css_class("heading");
        header.set_title_widget(Some(&title));
        let expand = gtk::Button::from_icon_name("view-restore-symbolic");
        expand.set_tooltip_text(Some("Back to main window (Ctrl+M)"));
        expand.add_css_class("search-btn");
        header.pack_end(&expand);

        let list = gtk::Box::new(gtk::Orientation::Vertical, space::S);
        list.add_css_class("mini-list");
        let mut rows = Vec::new();
        for (kind, label) in ROWS {
            let name = gtk::Label::new(Some(label));
            name.set_xalign(0.0);
            name.set_hexpand(true);
            name.add_css_class("card-title");
            let value = gtk::Label::new(Some(crate::format::NA));
            value.set_xalign(1.0);
            value.add_css_class("card-value");
            let head = gtk::Box::new(gtk::Orientation::Horizontal, space::S);
            head.append(&name);
            head.append(&value);

            let data: SparkData = Rc::new(RefCell::new((
                Vec::new(),
                theme_color(kind),
                Scale::Fixed(100.0),
                60,
            )));
            let spark = graph::sparkline(data.clone());
            spark.set_hexpand(true);
            spark.set_content_height(36);
            spark.set_vexpand(true);

            let root = gtk::Box::new(gtk::Orientation::Vertical, space::XS);
            root.add_css_class("mini-row");
            root.add_css_class(crate::theme::device_css_class(kind));
            root.append(&head);
            root.append(&spark);
            list.append(&root);
            rows.push(MiniRow {
                kind,
                root,
                name,
                value,
                spark,
                data,
                device_id: RefCell::new(None),
            });
        }

        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .vexpand(true)
            .build();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&scroll));
        window.set_content(Some(&toolbar));

        let this = Rc::new(Self {
            window,
            rows,
            last_size: Cell::new(size),
            on_close: RefCell::new(None),
            on_expand: RefCell::new(None),
            on_device: RefCell::new(None),
        });

        {
            let weak = Rc::downgrade(&this);
            expand.connect_clicked(move |_| {
                if let Some(t) = weak.upgrade() {
                    if let Some(cb) = t.on_expand.borrow().as_ref() {
                        cb();
                    }
                }
            });
        }
        {
            let weak = Rc::downgrade(&this);
            this.window.connect_close_request(move |w| {
                if let Some(t) = weak.upgrade() {
                    let size = full_window_size(w);
                    if size.0 > 0 && size.1 > 0 {
                        t.last_size.set(size);
                    }
                    w.set_visible(false);
                    if let Some(cb) = t.on_close.borrow().as_ref() {
                        cb(t.last_size.get());
                    }
                }
                glib::Propagation::Stop
            });
        }
        for i in 0..this.rows.len() {
            let click = gtk::GestureClick::new();
            let weak = Rc::downgrade(&this);
            click.connect_released(move |_, _, _, _| {
                let Some(t) = weak.upgrade() else { return };
                let id = t.rows[i].device_id.borrow().clone();
                if let Some(cb) = t.on_expand.borrow().as_ref() {
                    cb();
                }
                if let Some(id) = id {
                    if let Some(cb) = t.on_device.borrow().as_ref() {
                        cb(id);
                    }
                }
            });
            this.rows[i].root.add_controller(click);
            this.rows[i].root.set_cursor_from_name(Some("pointer"));
        }
        {
            // Ctrl+M inside the mini window returns to the main window.
            let keys = gtk::EventControllerKey::new();
            let weak = Rc::downgrade(&this);
            keys.connect_key_pressed(move |_, key, _, mods| {
                if mods.contains(gtk::gdk::ModifierType::CONTROL_MASK)
                    && matches!(key, gtk::gdk::Key::m | gtk::gdk::Key::M)
                {
                    if let Some(t) = weak.upgrade() {
                        if let Some(cb) = t.on_expand.borrow().as_ref() {
                            cb();
                        }
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            this.window.add_controller(keys);
        }
        this
    }

    pub fn set_on_close(&self, f: impl Fn((i32, i32)) + 'static) {
        *self.on_close.borrow_mut() = Some(Box::new(f));
    }

    /// Called with the device id when a mini card is clicked.
    pub fn set_on_device(&self, f: impl Fn(String) + 'static) {
        *self.on_device.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_expand(&self, f: impl Fn() + 'static) {
        *self.on_expand.borrow_mut() = Some(Box::new(f));
    }

    pub fn is_visible(&self) -> bool {
        self.window.is_visible()
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn hide(&self) {
        let size = full_window_size(&self.window);
        if size.0 > 0 && size.1 > 0 {
            self.last_size.set(size);
        }
        self.window.set_visible(false);
    }

    pub fn size(&self) -> (i32, i32) {
        let size = full_window_size(&self.window);
        if self.window.is_visible() && size.0 > 0 && size.1 > 0 {
            size
        } else {
            self.last_size.get()
        }
    }

    /// Updates rows from the latest device list. Network and disk show the
    /// busiest interface/disk so the mini view stays compact.
    pub fn update(&self, list: &[Device]) {
        for row in &self.rows {
            let pick = pick_device(list, row.kind);
            match pick {
                Some(d) => {
                    row.root.set_visible(true);
                    *row.device_id.borrow_mut() = Some(d.id.clone());
                    let name = match row.kind {
                        DeviceKind::Net | DeviceKind::Disk => format!(
                            "{} · {}",
                            ROWS.iter()
                                .find(|(k, _)| *k == row.kind)
                                .map(|(_, l)| *l)
                                .unwrap_or(""),
                            d.title
                        ),
                        _ => d.title.clone(),
                    };
                    row.name.set_label(&name);
                    row.name
                        .set_tooltip_text(d.help.as_deref().or(Some(&d.subtitle)));
                    row.value.set_label(&d.value);
                    {
                        let mut s = row.data.borrow_mut();
                        s.0 = d.spark.clone();
                        s.1 = d.color;
                        s.2 = d.spark_scale;
                        s.3 = d.spark_capacity;
                    }
                    row.spark.queue_draw();
                }
                None => row.root.set_visible(false),
            }
        }
    }
}

/// Whole visible window, including its border, excluding transparent CSD shadows.
/// GtkWidget width and height only describe the content box.
pub fn full_window_size(w: &adw::Window) -> (i32, i32) {
    #[allow(deprecated)]
    let a = WidgetExt::allocation(w);
    (a.width(), a.height())
}

fn theme_color(kind: DeviceKind) -> Rgb {
    crate::theme::device_accent(crate::theme::current_theme(), kind)
}

/// Picks the representative device for a kind: the one with the highest
/// current sparkline value for network and disk, otherwise the first.
fn pick_device(list: &[Device], kind: DeviceKind) -> Option<&Device> {
    let candidates = list.iter().filter(|d| d.kind == kind);
    if matches!(kind, DeviceKind::Net | DeviceKind::Disk) {
        candidates.max_by(|a, b| {
            let score = |d: &Device| {
                d.spark
                    .iter()
                    .rev()
                    .flatten()
                    .next()
                    .copied()
                    .unwrap_or(-1.0)
            };
            score(a)
                .partial_cmp(&score(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    } else {
        candidates.into_iter().next()
    }
}

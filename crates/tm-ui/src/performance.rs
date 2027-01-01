//! Performance view: device sidebar with sparklines and detail panel.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use tm_core::Snapshot;

use crate::devices::{self, Detail, Device, DeviceKind, ViewOpts};
use crate::graph::{self, GraphSpec, Rgb, Scale, SharedSpec};
use crate::history::HistoryStore;
use crate::settings::GraphWindow;
use crate::theme::{self, space};

type SparkData = Rc<RefCell<(Vec<Option<f64>>, Rgb, Scale, usize)>>;

fn set_accent_class(widget: &impl IsA<gtk::Widget>, kind: DeviceKind) {
    for cls in theme::ALL_DEVICE_CLASSES {
        widget.remove_css_class(cls);
    }
    widget.add_css_class(theme::device_css_class(kind));
}

struct Card {
    button: gtk::Button,
    title: gtk::Label,
    subtitle: gtk::Label,
    value: gtk::Label,
    spark: gtk::DrawingArea,
    spark_data: SparkData,
    spark_opacity: Rc<Cell<f64>>,
}

struct GraphView {
    root: gtk::Box,
    title: gtk::Label,
    legend: gtk::Box,
    spec: SharedSpec,
    area: gtk::DrawingArea,
}

impl GraphView {
    fn new(height: i32, primary: bool, window_bar: Option<&gtk::Box>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, space::XS);
        root.add_css_class("graph-card");
        if primary {
            root.add_css_class("primary-graph");
        }
        root.set_overflow(gtk::Overflow::Hidden);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, space::M);
        head.add_css_class("panel-heading");
        let title = gtk::Label::new(None);
        title.set_xalign(0.0);
        title.add_css_class("graph-title");
        title.set_hexpand(true);
        let legend = gtk::Box::new(gtk::Orientation::Horizontal, space::M);
        head.append(&title);
        head.append(&legend);
        if let Some(bar) = window_bar {
            head.append(bar);
        }
        let spec: SharedSpec = Rc::new(RefCell::new(GraphSpec::default()));
        let area = graph::graph_area(spec.clone(), height);
        root.set_hexpand(true);
        root.append(&head);
        root.append(&area);
        Self {
            root,
            title,
            legend,
            spec,
            area,
        }
    }

    fn update(&self, g: &devices::Graph) {
        self.title.set_label(&g.title);
        self.title.set_tooltip_text(g.tooltip.as_deref());
        while let Some(child) = self.legend.first_child() {
            self.legend.remove(&child);
        }
        for (label, color) in &g.legend {
            let item = gtk::Box::new(gtk::Orientation::Horizontal, space::XS);
            let dot = gtk::Label::new(None);
            dot.set_markup(&format!("<span foreground=\"{}\">●</span>", hex(*color)));
            dot.add_css_class("legend-dot");
            let text = gtk::Label::new(Some(label));
            text.add_css_class("legend-label");
            item.append(&dot);
            item.append(&text);
            self.legend.append(&item);
        }
        let all_missing = g
            .series
            .iter()
            .all(|s| s.values.iter().all(Option::is_none));
        {
            let mut spec = self.spec.borrow_mut();
            spec.series = g.series.clone();
            spec.scale = g.scale;
            spec.y_label = g.y_label;
            spec.capacity = g.capacity;
            spec.x_labels = g.x_labels;
        }
        self.area.set_tooltip_text(if all_missing {
            Some("No data available")
        } else {
            g.tooltip.as_deref()
        });
        self.area.queue_draw();
    }
}

fn hex(c: Rgb) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        (c.0 * 255.0).round() as u8,
        (c.1 * 255.0).round() as u8,
        (c.2 * 255.0).round() as u8
    )
}

/// Shared layout for every Performance device: one title row, one row containing
/// the main graph and its facts, followed by full-width supporting panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    Compact,
    Standard,
    Wide,
}

impl Layout {
    fn for_width(width: i32) -> Self {
        if width < COMPACT_WIDTH {
            Layout::Compact
        } else if width < 1680 {
            Layout::Standard
        } else {
            Layout::Wide
        }
    }
}

fn shared_detail_layout(
    title: &gtk::Box,
    headline_box: &gtk::Box,
    main: &gtk::Box,
    facts: &gtk::Box,
    lower: &[&gtk::Box],
) -> (gtk::Box, gtk::Box) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, space::L);
    body.add_css_class("detail-body");

    let head = gtk::Box::new(gtk::Orientation::Horizontal, space::L);
    head.set_valign(gtk::Align::End);
    head.append(title);
    head.append(headline_box);

    let top_row = gtk::Box::new(gtk::Orientation::Horizontal, space::L);
    top_row.set_hexpand(true);
    main.set_hexpand(true);
    main.set_valign(gtk::Align::Start);
    facts.set_valign(gtk::Align::Start);
    top_row.append(main);
    top_row.append(facts);

    body.append(&head);
    body.append(&top_row);
    for panel in lower {
        body.append(*panel);
    }
    (body, top_row)
}

type CoreData = Rc<RefCell<(Vec<Option<f64>>, usize, Rgb)>>;
type WindowCb = RefCell<Option<Box<dyn Fn(GraphWindow)>>>;

struct EngineTile {
    data: CoreData,
    value: gtk::Label,
    area: gtk::DrawingArea,
}

struct CoreTile {
    data: CoreData,
    area: gtk::DrawingArea,
    value: gtk::Label,
    cell: gtk::Box,
}

/// Compact breakpoint: tighten padding and sidebar width on smaller windows.
const COMPACT_WIDTH: i32 = 1040;

pub struct PerformanceView {
    pub root: gtk::Box,
    sidebar_scroll: gtk::ScrolledWindow,
    sidebar: gtk::Box,
    cards: RefCell<HashMap<String, Card>>,
    order: RefCell<Vec<String>>,
    selected: RefCell<String>,
    search: RefCell<String>,
    compact: Cell<bool>,
    layout: Cell<Layout>,
    top_row: gtk::Box,
    on_select: RefCell<Option<Box<dyn Fn()>>>,
    on_window: WindowCb,
    window_btns: [gtk::ToggleButton; 3],
    updating_window_btns: Cell<bool>,

    detail_body: gtk::Box,
    detail_title: gtk::Label,
    detail_subtitle: gtk::Label,
    detail_headline: gtk::Label,
    main_graph: GraphView,
    secondary_box: gtk::Box,
    secondary_graphs: RefCell<Vec<GraphView>>,
    cores_panel: gtk::Box,
    cores_grid: gtk::FlowBox,
    core_tiles: RefCell<Vec<CoreTile>>,
    engines_panel: gtk::Box,
    engines_box: gtk::FlowBox,
    engine_tiles: RefCell<Vec<EngineTile>>,
    facts: gtk::Box,
    fact_rows: RefCell<Vec<(gtk::Label, gtk::Label)>>,
}

impl PerformanceView {
    pub fn new(initial_window: GraphWindow) -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.add_css_class("performance");

        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, space::XS);
        sidebar.add_css_class("sidebar");
        let sidebar_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_width(264)
            .child(&sidebar)
            .build();
        sidebar_scroll.add_css_class("sidebar-scroll");

        let detail_title = gtk::Label::new(None);
        detail_title.set_xalign(0.0);
        detail_title.add_css_class("detail-title");
        let detail_subtitle = gtk::Label::new(None);
        detail_subtitle.set_xalign(0.0);
        detail_subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
        detail_subtitle.add_css_class("detail-subtitle");

        let title_col = gtk::Box::new(gtk::Orientation::Vertical, 2);
        title_col.set_hexpand(true);
        title_col.append(&detail_title);
        title_col.append(&detail_subtitle);

        let detail_headline = gtk::Label::new(None);
        detail_headline.set_xalign(1.0);
        detail_headline.add_css_class("detail-headline");
        let headline_box = gtk::Box::new(gtk::Orientation::Horizontal, space::S);
        headline_box.set_valign(gtk::Align::Center);
        headline_box.append(&detail_headline);

        // Segmented 1m | 5m | 15m graph window control.
        let window_group = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        window_group.add_css_class("window-group");
        window_group.set_valign(gtk::Align::Center);
        let make_wbtn = |w: GraphWindow, group: Option<&gtk::ToggleButton>| {
            let b = gtk::ToggleButton::with_label(w.as_str());
            b.add_css_class("window-btn");
            if let Some(g) = group {
                b.set_group(Some(g));
            }
            b.set_active(w == initial_window);
            b.set_tooltip_text(Some(match w {
                GraphWindow::Min1 => "Show last 1 minute",
                GraphWindow::Min5 => "Show last 5 minutes",
                GraphWindow::Min15 => "Show last 15 minutes",
            }));
            b
        };
        let b1 = make_wbtn(GraphWindow::Min1, None);
        let b5 = make_wbtn(GraphWindow::Min5, Some(&b1));
        let b15 = make_wbtn(GraphWindow::Min15, Some(&b1));
        window_group.append(&b1);
        window_group.append(&b5);
        window_group.append(&b15);

        let main_graph = GraphView::new(220, true, Some(&window_group));

        let secondary_box = gtk::Box::new(gtk::Orientation::Horizontal, space::L);
        secondary_box.set_homogeneous(true);
        secondary_box.set_visible(false);

        let cores_panel = gtk::Box::new(gtk::Orientation::Vertical, space::S);
        cores_panel.add_css_class("graph-card");
        let cores_title = gtk::Label::new(Some("Logical processors"));
        cores_title.set_xalign(0.0);
        cores_title.add_css_class("graph-title");
        let cores_grid = gtk::FlowBox::new();
        cores_grid.set_selection_mode(gtk::SelectionMode::None);
        cores_grid.set_homogeneous(true);
        cores_grid.set_min_children_per_line(4);
        cores_grid.set_max_children_per_line(8);
        cores_grid.set_column_spacing(space::S as u32);
        cores_grid.set_row_spacing(space::S as u32);
        cores_panel.append(&cores_title);
        cores_panel.append(&cores_grid);
        cores_panel.set_visible(false);

        let engines_panel = gtk::Box::new(gtk::Orientation::Vertical, space::S);
        engines_panel.add_css_class("graph-card");
        let engines_title = gtk::Label::new(Some("GPU engines"));
        engines_title.set_xalign(0.0);
        engines_title.add_css_class("graph-title");
        let engines_box = gtk::FlowBox::new();
        engines_box.set_selection_mode(gtk::SelectionMode::None);
        engines_box.set_homogeneous(true);
        engines_box.set_min_children_per_line(2);
        engines_box.set_max_children_per_line(5);
        engines_box.set_column_spacing(space::S as u32);
        engines_box.set_row_spacing(space::S as u32);
        engines_panel.append(&engines_title);
        engines_panel.append(&engines_box);
        engines_panel.set_visible(false);

        let facts = gtk::Box::new(gtk::Orientation::Vertical, 0);
        facts.add_css_class("facts");
        facts.set_width_request(300);

        let (detail_body, top_row) = shared_detail_layout(
            &title_col,
            &headline_box,
            &main_graph.root,
            &facts,
            &[&secondary_box, &cores_panel, &engines_panel],
        );

        let detail_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .vexpand(true)
            .child(&detail_body)
            .build();
        detail_scroll.add_css_class("detail");

        root.append(&sidebar_scroll);
        root.append(&detail_scroll);

        let view = Rc::new(Self {
            root,
            sidebar_scroll,
            sidebar,
            cards: RefCell::new(HashMap::new()),
            order: RefCell::new(Vec::new()),
            selected: RefCell::new("cpu".into()),
            search: RefCell::new(String::new()),
            compact: Cell::new(false),
            layout: Cell::new(Layout::Standard),
            top_row,
            on_select: RefCell::new(None),
            on_window: RefCell::new(None),
            window_btns: [b1.clone(), b5.clone(), b15.clone()],
            updating_window_btns: Cell::new(false),
            detail_body,
            detail_title,
            detail_subtitle,
            detail_headline,
            main_graph,
            secondary_box,
            secondary_graphs: RefCell::new(Vec::new()),
            cores_panel,
            cores_grid,
            core_tiles: RefCell::new(Vec::new()),
            engines_panel,
            engines_box,
            engine_tiles: RefCell::new(Vec::new()),
            facts,
            fact_rows: RefCell::new(Vec::new()),
        });

        for (btn, win) in [
            (&b1, GraphWindow::Min1),
            (&b5, GraphWindow::Min5),
            (&b15, GraphWindow::Min15),
        ] {
            let weak = Rc::downgrade(&view);
            btn.connect_toggled(move |b| {
                if !b.is_active() {
                    return;
                }
                if let Some(v) = weak.upgrade() {
                    if v.updating_window_btns.get() {
                        return;
                    }
                    if let Some(cb) = v.on_window.borrow().as_ref() {
                        cb(win);
                    }
                }
            });
        }

        view
    }

    pub fn set_on_select(&self, f: impl Fn() + 'static) {
        *self.on_select.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_window_change(&self, f: impl Fn(GraphWindow) + 'static) {
        *self.on_window.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_window(&self, w: GraphWindow) {
        let idx = match w {
            GraphWindow::Min1 => 0,
            GraphWindow::Min5 => 1,
            GraphWindow::Min15 => 2,
        };
        self.updating_window_btns.set(true);
        self.window_btns[idx].set_active(true);
        self.updating_window_btns.set(false);
    }

    /// Applies the layout for a breakpoint (compact / standard / wide).
    fn set_layout(&self, layout: Layout) {
        if self.layout.replace(layout) == layout {
            return;
        }
        let compact = layout == Layout::Compact;
        self.compact.set(compact);
        if compact {
            self.root.add_css_class("compact");
            self.detail_body.add_css_class("compact");
            self.detail_body.set_spacing(space::M);
            self.sidebar_scroll.set_min_content_width(220);
            self.facts.set_width_request(272);
            self.top_row.set_orientation(gtk::Orientation::Vertical);
            self.facts.set_hexpand(true);
            self.cores_grid.set_min_children_per_line(4);
            self.cores_grid.set_max_children_per_line(4);
        } else {
            self.root.remove_css_class("compact");
            self.detail_body.remove_css_class("compact");
            self.detail_body.set_spacing(space::L);
            self.root.remove_css_class("compact");
            self.detail_body.remove_css_class("compact");
            self.detail_body.set_spacing(space::L);
            self.top_row.set_orientation(gtk::Orientation::Horizontal);
            self.facts.set_hexpand(false);
            if layout == Layout::Wide {
                self.sidebar_scroll.set_min_content_width(288);
                self.facts.set_width_request(320);
            } else {
                self.sidebar_scroll.set_min_content_width(264);
                self.facts.set_width_request(300);
            }
            self.cores_grid.set_min_children_per_line(4);
            self.cores_grid.set_max_children_per_line(8);
        }
    }

    /// Core tiles: 8 columns when the detail area is at least 1280 px wide, else 4.
    fn apply_core_columns(&self, width: i32) {
        let sidebar = match self.layout.get() {
            Layout::Compact => 220,
            Layout::Standard => 264,
            Layout::Wide => 288,
        };
        let pad = if self.layout.get() == Layout::Compact {
            32
        } else {
            48
        };
        let avail = (width - sidebar - pad).max(120);
        let n = self.core_tiles.borrow().len() as u32;
        let fits = |c: u32| (avail + 8) / c as i32 - 8 >= 120;
        let fitting: Vec<u32> = [2u32, 4, 8, 16].into_iter().filter(|c| fits(*c)).collect();
        let mut cols = fitting
            .iter()
            .copied()
            .filter(|c| n > 0 && n.is_multiple_of(*c))
            .max()
            .or_else(|| fitting.iter().copied().max())
            .unwrap_or(2);
        if self.layout.get() == Layout::Compact {
            cols = cols.min(4);
        }
        self.cores_grid.set_min_children_per_line(cols);
        self.cores_grid.set_max_children_per_line(cols);
        let ecol = cols.clamp(2, 5);
        self.engines_box.set_min_children_per_line(2);
        self.engines_box.set_max_children_per_line(ecol);
    }

    /// Facts column: 272 px between 1040 and 1279 px window width.
    fn apply_facts_width(&self, width: i32) {
        if self.layout.get() == Layout::Standard {
            self.facts
                .set_width_request(if width < 1280 { 272 } else { 300 });
        }
    }

    pub fn apply_width(&self, width: i32) {
        if width > 0 {
            self.set_layout(Layout::for_width(width));
            self.apply_facts_width(width);
            self.apply_core_columns(width);
        }
    }

    pub fn set_search(&self, query: &str) {
        *self.search.borrow_mut() = query.trim().to_lowercase();
        self.apply_search();
    }

    fn apply_search(&self) {
        let q = self.search.borrow();
        let cards = self.cards.borrow();
        for card in cards.values() {
            let show = q.is_empty()
                || card.title.text().to_lowercase().contains(&*q)
                || card.subtitle.text().to_lowercase().contains(&*q);
            card.button.set_visible(show);
        }
    }

    pub fn selected(&self) -> String {
        self.selected.borrow().clone()
    }

    pub fn select(&self, id: &str) {
        *self.selected.borrow_mut() = id.to_owned();
        for (cid, card) in self.cards.borrow().iter() {
            if cid == id {
                card.button.add_css_class("selected");
                card.spark_opacity.set(1.0);
            } else {
                card.button.remove_css_class("selected");
                card.spark_opacity.set(0.7);
            }
            card.spark.queue_draw();
        }
    }

    pub fn update(self: &Rc<Self>, snap: &Snapshot, history: &HistoryStore, opts: ViewOpts) {
        let list = devices::devices(snap, history, opts);
        self.sync_cards(&list, opts.sparklines);
        let sel = self.selected();
        let det = devices::detail(snap, history, &sel, opts).or_else(|| {
            list.first().and_then(|first| {
                self.select(&first.id);
                devices::detail(snap, history, &first.id, opts)
            })
        });
        if let Some(d) = det {
            self.render_detail(&d);
        }
    }

    fn make_card(self: &Rc<Self>, d: &Device) -> Card {
        let title = gtk::Label::new(Some(&d.title));
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.add_css_class("card-title");

        let subtitle = gtk::Label::new(Some(&d.subtitle));
        subtitle.set_xalign(0.0);
        subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
        subtitle.add_css_class("card-subtitle");

        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.append(&title);
        text.append(&subtitle);

        let value = gtk::Label::new(Some(&d.value));
        value.set_xalign(1.0);
        value.add_css_class("card-value");

        let spark_data: SparkData = Rc::new(RefCell::new((
            d.spark.clone(),
            d.color,
            d.spark_scale,
            d.spark_capacity,
        )));
        let spark_opacity = Rc::new(Cell::new(0.7));
        let spark = graph::sparkline_with_opacity(spark_data.clone(), spark_opacity.clone());
        spark.set_halign(gtk::Align::End);

        let right = gtk::Box::new(gtk::Orientation::Vertical, 4);
        right.set_valign(gtk::Align::Center);
        right.append(&value);
        right.append(&spark);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, space::S);
        row.append(&text);
        row.append(&right);

        let button = gtk::Button::builder().child(&row).build();
        button.add_css_class("device-card");
        button.add_css_class(theme::device_css_class(d.kind));
        button.set_tooltip_text(Some(&card_tooltip(d)));
        let id = d.id.clone();
        let weak = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.select(&id);
                if let Some(cb) = v.on_select.borrow().as_ref() {
                    cb();
                }
            }
        });
        Card {
            button,
            title,
            subtitle,
            value,
            spark,
            spark_data,
            spark_opacity,
        }
    }

    fn sync_cards(self: &Rc<Self>, list: &[Device], opts_sparklines: bool) {
        let ids: Vec<String> = list.iter().map(|d| d.id.clone()).collect();
        if *self.order.borrow() != ids {
            while let Some(child) = self.sidebar.first_child() {
                self.sidebar.remove(&child);
            }
            self.cards.borrow_mut().clear();
            // Group devices: Compute (CPU, Memory, GPU), Storage, Network, Fans.
            let groups: [(&str, &[devices::DeviceKind]); 4] = [
                (
                    "Compute",
                    &[
                        devices::DeviceKind::Cpu,
                        devices::DeviceKind::Mem,
                        devices::DeviceKind::Gpu,
                    ],
                ),
                ("Storage", &[devices::DeviceKind::Disk]),
                ("Network", &[devices::DeviceKind::Net]),
                ("Fans", &[devices::DeviceKind::Fan]),
            ];
            let mut first_group = true;
            for (label, kinds) in groups {
                let members: Vec<&Device> =
                    list.iter().filter(|d| kinds.contains(&d.kind)).collect();
                if members.is_empty() {
                    continue;
                }
                if members.len() > 1 {
                    let l = gtk::Label::new(Some(label));
                    l.set_xalign(0.0);
                    l.add_css_class("sidebar-group");
                    if first_group {
                        l.add_css_class("first");
                    }
                    self.sidebar.append(&l);
                } else if !first_group {
                    let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
                    spacer.add_css_class("sidebar-gap");
                    self.sidebar.append(&spacer);
                }
                first_group = false;
                for d in members {
                    let card = self.make_card(d);
                    self.sidebar.append(&card.button);
                    self.cards.borrow_mut().insert(d.id.clone(), card);
                }
            }
            // Unknown kinds (none today) still appear.
            for d in list
                .iter()
                .filter(|d| !self.cards.borrow().contains_key(&d.id))
            {
                let card = self.make_card(d);
                self.sidebar.append(&card.button);
                self.cards.borrow_mut().insert(d.id.clone(), card);
            }
            *self.order.borrow_mut() = ids;
            let sel = self.selected();
            self.select(&sel);
        }
        let cards = self.cards.borrow();
        for d in list {
            if let Some(card) = cards.get(&d.id) {
                card.title.set_label(&d.title);
                card.subtitle.set_label(&d.subtitle);
                card.value.set_label(&d.value);
                card.button.set_tooltip_text(Some(&card_tooltip(d)));
                set_accent_class(&card.button, d.kind);
                {
                    let mut s = card.spark_data.borrow_mut();
                    s.0 = d.spark.clone();
                    s.1 = d.color;
                    s.2 = d.spark_scale;
                    s.3 = d.spark_capacity;
                }
                card.spark.set_visible(opts_sparklines);
                card.spark.queue_draw();
            }
        }
        drop(cards);
        self.apply_search();
    }

    fn sync_facts(&self, facts: &[devices::Fact]) {
        let mut rows = self.fact_rows.borrow_mut();
        if rows.len() != facts.len() {
            while let Some(child) = self.facts.first_child() {
                self.facts.remove(&child);
            }
            rows.clear();
            for (i, _) in facts.iter().enumerate() {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, space::S);
                row.add_css_class("fact-row");
                if i == 0 {
                    row.add_css_class("first");
                }
                let l = gtk::Label::new(None);
                l.set_xalign(0.0);
                l.set_hexpand(true);
                l.add_css_class("fact-label");
                let v = gtk::Label::new(None);
                v.set_xalign(1.0);
                v.set_hexpand(true);
                v.set_wrap(true);
                v.set_wrap_mode(gtk::pango::WrapMode::WordChar);
                v.set_justify(gtk::Justification::Right);
                v.set_width_chars(12);
                v.set_max_width_chars(24);
                v.add_css_class("fact-value");
                row.append(&l);
                row.append(&v);
                self.facts.append(&row);
                rows.push((l, v));
            }
        }
        for ((l, v), f) in rows.iter().zip(facts) {
            l.set_label(&f.label);
            v.set_label(&f.value);
            v.set_tooltip_text(Some(&f.value));
        }
    }

    fn render_detail(&self, d: &Detail) {
        set_accent_class(&self.detail_body, d.kind);
        self.detail_title.set_label(&d.title);
        self.detail_subtitle.set_label(&d.subtitle);
        self.detail_subtitle.set_tooltip_text(Some(&d.subtitle));
        self.detail_headline.set_label(&d.headline);
        self.main_graph.update(&d.main);

        {
            let mut sec = self.secondary_graphs.borrow_mut();
            if sec.len() != d.secondary.len() {
                while let Some(child) = self.secondary_box.first_child() {
                    self.secondary_box.remove(&child);
                }
                sec.clear();
                for _ in &d.secondary {
                    let gv = GraphView::new(160, false, None);
                    self.secondary_box.append(&gv.root);
                    sec.push(gv);
                }
            }
            for (gv, g) in sec.iter().zip(&d.secondary) {
                gv.update(g);
            }
            self.secondary_box.set_visible(!d.secondary.is_empty());
        }

        if d.cores.is_empty() {
            self.cores_panel.set_visible(false);
        } else {
            self.cores_panel.set_visible(true);
            let mut tiles = self.core_tiles.borrow_mut();
            if tiles.len() != d.cores.len() {
                while let Some(child) = self.cores_grid.first_child() {
                    self.cores_grid.remove(&child);
                }
                tiles.clear();
                for i in 0..d.cores.len() {
                    let data = Rc::new(RefCell::new((
                        Vec::<Option<f64>>::new(),
                        d.core_capacity,
                        d.core_color,
                    )));
                    let area = gtk::DrawingArea::new();
                    area.set_content_height(36);
                    area.set_hexpand(true);
                    area.add_css_class("core-graph");
                    let dc = data.clone();
                    area.set_draw_func(move |_, cr, w, h| {
                        let d = dc.borrow();
                        let (w, h) = (f64::from(w), f64::from(h));
                        let _ = cr.save();
                        graph::clip_core(cr, w, h);
                        graph::draw_spark(cr, w, h, &d.0, d.2, Scale::Fixed(100.0), d.1);
                        let _ = cr.restore();
                    });
                    let lbl = gtk::Label::new(Some(&format!("Core {i}")));
                    lbl.set_xalign(0.0);
                    lbl.set_hexpand(true);
                    lbl.add_css_class("core-label");
                    let value = gtk::Label::new(Some(crate::format::NA));
                    value.set_xalign(1.0);
                    value.add_css_class("core-value");
                    let head = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                    head.append(&lbl);
                    head.append(&value);
                    let cell = gtk::Box::new(gtk::Orientation::Vertical, 2);
                    cell.add_css_class("core-tile");
                    cell.set_size_request(120, 64);
                    cell.append(&head);
                    cell.append(&area);
                    // P2: clicking a core highlights it.
                    let click = gtk::GestureClick::new();
                    {
                        let c = cell.clone();
                        click.connect_released(move |_, _, _, _| {
                            if c.has_css_class("core-selected") {
                                c.remove_css_class("core-selected");
                            } else {
                                c.add_css_class("core-selected");
                            }
                        });
                    }
                    cell.add_controller(click);
                    self.cores_grid.append(&cell);
                    tiles.push(CoreTile {
                        data,
                        area,
                        value,
                        cell,
                    });
                }
            }
            for (tile, values) in tiles.iter().zip(&d.cores) {
                let current = values.iter().rev().flatten().next().copied();
                tile.value.set_label(&match current {
                    Some(v) => format!("{}%", v.round() as i64),
                    None => crate::format::NA.to_owned(),
                });
                let _ = &tile.cell;
                let mut data = tile.data.borrow_mut();
                data.0 = values.clone();
                data.1 = d.core_capacity;
                data.2 = d.core_color;
                drop(data);
                tile.area.queue_draw();
            }
        }

        self.sync_engines(&d.engines);
        self.sync_facts(&d.facts);
    }

    fn sync_engines(&self, engines: &[devices::EngineRow]) {
        if engines.is_empty() {
            self.engines_panel.set_visible(false);
            return;
        }
        self.engines_panel.set_visible(true);
        let mut tiles = self.engine_tiles.borrow_mut();
        if tiles.len() != engines.len() {
            while let Some(child) = self.engines_box.first_child() {
                self.engines_box.remove(&child);
            }
            tiles.clear();
            for e in engines {
                let data: CoreData = Rc::new(RefCell::new((Vec::new(), e.capacity, e.color)));
                let area = gtk::DrawingArea::new();
                area.set_content_height(40);
                area.set_hexpand(true);
                let dc = data.clone();
                area.set_draw_func(move |_, cr, w, h| {
                    let d = dc.borrow();
                    let (w, h) = (f64::from(w), f64::from(h));
                    let _ = cr.save();
                    graph::clip_core(cr, w, h);
                    graph::draw_spark(cr, w, h, &d.0, d.2, Scale::Fixed(100.0), d.1);
                    let _ = cr.restore();
                });
                let name = gtk::Label::new(Some(&e.label));
                name.set_xalign(0.0);
                name.set_hexpand(true);
                name.set_ellipsize(gtk::pango::EllipsizeMode::End);
                name.add_css_class("core-label");
                let value = gtk::Label::new(None);
                value.set_xalign(1.0);
                value.add_css_class("core-value");
                let head = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                head.append(&name);
                head.append(&value);
                let cell = gtk::Box::new(gtk::Orientation::Vertical, 2);
                cell.add_css_class("core-tile");
                cell.set_size_request(160, 72);
                cell.append(&head);
                cell.append(&area);
                self.engines_box.append(&cell);
                tiles.push(EngineTile { data, value, area });
            }
        }
        for (tile, e) in tiles.iter().zip(engines) {
            tile.value
                .set_label(&crate::format::percent_detail(e.pct.clamp(0.0, 100.0)));
            let mut d = tile.data.borrow_mut();
            d.0 = e.values.clone();
            d.1 = e.capacity;
            d.2 = e.color;
            drop(d);
            tile.area.queue_draw();
        }
    }

    /// Resets the detail view scroll position between screenshot pages.
    pub fn reset_screenshot_scroll(&self) {
        if let Some(sw) = self
            .detail_body
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        {
            sw.vadjustment().set_value(0.0);
        }
    }

    /// Scrolls the detail view so the core or GPU engine grid fills the viewport.
    pub fn scroll_to_grid_for_screenshot(&self, engines: bool) -> bool {
        let panel = if engines {
            &self.engines_panel
        } else {
            &self.cores_panel
        };
        if !panel.is_visible() {
            return false;
        }
        let Some(sw) = panel
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        else {
            return false;
        };
        let Some(bounds) = panel.compute_bounds(&self.detail_body) else {
            return false;
        };
        let adj = sw.vadjustment();
        let max = (adj.upper() - adj.page_size()).max(adj.lower());
        let value = if engines {
            max
        } else {
            f64::from(bounds.y()).clamp(adj.lower(), max)
        };
        adj.set_value(value);
        true
    }

    /// IDs of currently listed devices (used for screenshot automation).
    pub fn device_ids(&self) -> Vec<String> {
        self.order.borrow().clone()
    }
}

fn card_tooltip(d: &Device) -> String {
    match &d.help {
        Some(h) => format!("{} — {h}", d.title),
        None => format!("{} — {}", d.title, d.subtitle),
    }
}

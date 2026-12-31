//! Performance view: device sidebar with sparklines and detail panel.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use tm_core::Snapshot;

use crate::devices::{self, Detail, Device, EngineRow};
use crate::format;
use crate::graph::{self, GraphSpec, Rgb, Scale, SharedSpec};
use crate::history::HistoryStore;

type SparkData = Rc<RefCell<(Vec<Option<f64>>, Rgb, Scale)>>;

struct Card {
    button: gtk::Button,
    title: gtk::Label,
    subtitle: gtk::Label,
    value: gtk::Label,
    spark: gtk::DrawingArea,
    spark_data: SparkData,
    accent: gtk::Box,
}

struct GraphView {
    root: gtk::Box,
    title: gtk::Label,
    legend: gtk::Box,
    spec: SharedSpec,
    area: gtk::DrawingArea,
}

impl GraphView {
    fn new(height: i32) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let title = gtk::Label::new(None);
        title.set_xalign(0.0);
        title.add_css_class("graph-title");
        title.set_hexpand(true);
        let legend = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        head.append(&title);
        head.append(&legend);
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
            let item = gtk::Box::new(gtk::Orientation::Horizontal, 6);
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

pub struct PerformanceView {
    pub root: gtk::Box,
    sidebar: gtk::Box,
    cards: RefCell<HashMap<String, Card>>,
    order: RefCell<Vec<String>>,
    selected: RefCell<String>,
    #[allow(clippy::type_complexity)]
    on_select: RefCell<Option<Box<dyn Fn(String)>>>,
    detail_title: gtk::Label,
    detail_subtitle: gtk::Label,
    detail_headline: gtk::Label,
    main_graph: GraphView,
    secondary: gtk::Box,
    secondary_views: RefCell<Vec<GraphView>>,
    cores_box: gtk::Box,
    cores_section: gtk::Box,
    core_specs: RefCell<Vec<(SharedSpec, gtk::DrawingArea)>>,
    engines_section: gtk::Box,
    engines_box: gtk::Box,
    engine_rows: RefCell<Vec<(gtk::Label, gtk::ProgressBar, gtk::Label)>>,
    facts: gtk::Box,
    fact_rows: RefCell<Vec<(gtk::Label, gtk::Label)>>,
    search: RefCell<String>,
    built: Cell<bool>,
}

impl PerformanceView {
    pub fn new() -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.add_css_class("performance");

        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 4);
        sidebar.add_css_class("sidebar");
        sidebar.set_hexpand(false);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_child(Some(&sidebar));
        scroll.set_hexpand(false);
        scroll.set_vexpand(true);
        scroll.set_propagate_natural_width(false);
        scroll.set_min_content_width(336);
        scroll.set_size_request(336, -1);
        scroll.add_css_class("sidebar-scroll");

        let detail = gtk::Box::new(gtk::Orientation::Vertical, 0);
        detail.add_css_class("detail");
        detail.set_hexpand(true);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        header.add_css_class("detail-header");
        let title_col = gtk::Box::new(gtk::Orientation::Vertical, 4);
        title_col.set_hexpand(true);
        let detail_title = gtk::Label::new(None);
        detail_title.set_xalign(0.0);
        detail_title.add_css_class("detail-title");
        let detail_subtitle = gtk::Label::new(None);
        detail_subtitle.set_xalign(0.0);
        detail_subtitle.add_css_class("detail-subtitle");
        title_col.append(&detail_title);
        title_col.append(&detail_subtitle);

        let detail_headline = gtk::Label::new(None);
        detail_headline.set_xalign(1.0);
        detail_headline.set_valign(gtk::Align::Center);
        detail_headline.add_css_class("detail-headline");
        header.append(&title_col);
        header.append(&detail_headline);

        let body = gtk::Box::new(gtk::Orientation::Horizontal, 24);
        body.add_css_class("detail-body");
        body.set_hexpand(true);
        body.set_vexpand(true);
        let graphs = gtk::Box::new(gtk::Orientation::Vertical, 20);
        graphs.set_hexpand(true);
        let main_graph = GraphView::new(232);
        main_graph.area.set_vexpand(true);
        graphs.append(&main_graph.root);

        let cores_section = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let cores_title = gtk::Label::new(Some("Logical processors"));
        cores_title.set_xalign(0.0);
        cores_title.add_css_class("graph-title");
        let cores_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        cores_section.append(&cores_title);
        cores_section.append(&cores_box);
        cores_section.set_visible(false);
        graphs.append(&cores_section);

        let secondary = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        secondary.set_hexpand(true);
        secondary.set_homogeneous(true);
        graphs.append(&secondary);

        let engines_section = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let engines_title = gtk::Label::new(Some("Engines"));
        engines_title.set_xalign(0.0);
        engines_title.add_css_class("graph-title");
        let engines_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        engines_box.add_css_class("facts");
        engines_box.set_overflow(gtk::Overflow::Hidden);
        engines_section.append(&engines_title);
        engines_section.append(&engines_box);
        engines_section.set_visible(false);
        graphs.append(&engines_section);

        let facts = gtk::Box::new(gtk::Orientation::Vertical, 0);
        facts.add_css_class("facts");
        facts.set_overflow(gtk::Overflow::Hidden);
        facts.set_size_request(264, -1);
        facts.set_hexpand(false);
        facts.set_valign(gtk::Align::Start);

        body.append(&graphs);
        body.append(&facts);

        let detail_scroll = gtk::ScrolledWindow::new();
        detail_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        let detail_inner = gtk::Box::new(gtk::Orientation::Vertical, 16);
        detail_inner.append(&header);
        detail_inner.append(&body);
        detail_scroll.set_child(Some(&detail_inner));
        detail_scroll.set_hexpand(true);
        detail_scroll.set_vexpand(true);
        detail.append(&detail_scroll);

        root.append(&scroll);
        root.append(&detail);

        Rc::new(Self {
            root,
            sidebar,
            cards: RefCell::new(HashMap::new()),
            order: RefCell::new(Vec::new()),
            selected: RefCell::new("cpu".into()),
            on_select: RefCell::new(None),
            detail_title,
            detail_subtitle,
            detail_headline,
            main_graph,
            secondary,
            secondary_views: RefCell::new(Vec::new()),
            cores_box,
            cores_section,
            core_specs: RefCell::new(Vec::new()),
            engines_section,
            engines_box,
            engine_rows: RefCell::new(Vec::new()),
            facts,
            fact_rows: RefCell::new(Vec::new()),
            search: RefCell::new(String::new()),
            built: Cell::new(false),
        })
    }

    pub fn set_on_select(&self, f: impl Fn(String) + 'static) {
        *self.on_select.borrow_mut() = Some(Box::new(f));
    }

    pub fn select(&self, id: &str) {
        *self.selected.borrow_mut() = id.to_owned();
        for (cid, card) in self.cards.borrow().iter() {
            if cid == id {
                card.button.add_css_class("selected");
            } else {
                card.button.remove_css_class("selected");
            }
        }
    }

    pub fn selected(&self) -> String {
        self.selected.borrow().clone()
    }

    pub fn set_search(&self, text: &str) {
        *self.search.borrow_mut() = text.to_lowercase();
        self.apply_search();
    }

    fn apply_search(&self) {
        let needle = self.search.borrow().clone();
        for card in self.cards.borrow().values() {
            let hay = format!("{} {}", card.title.text(), card.subtitle.text()).to_lowercase();
            card.button
                .set_visible(needle.is_empty() || hay.contains(&needle));
        }
    }

    fn make_card(self: &Rc<Self>, d: &Device) -> Card {
        let button = gtk::Button::new();
        button.add_css_class("device-card");
        button.set_overflow(gtk::Overflow::Hidden);
        button.set_has_frame(false);
        button.set_hexpand(false);
        button.set_tooltip_text(Some(&format!(
            "{}
{}",
            d.title, d.subtitle
        )));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let accent = gtk::Box::new(gtk::Orientation::Vertical, 0);
        accent.add_css_class("card-accent");
        accent.set_size_request(3, -1);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        let title = gtk::Label::new(Some(&d.title));
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.set_width_chars(10);
        title.set_max_width_chars(20);
        title.add_css_class("card-title");
        let subtitle = gtk::Label::new(Some(&d.subtitle));
        subtitle.set_xalign(0.0);
        subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
        subtitle.set_width_chars(10);
        subtitle.set_max_width_chars(24);
        subtitle.add_css_class("card-subtitle");
        text.append(&title);
        text.append(&subtitle);
        let right = gtk::Box::new(gtk::Orientation::Vertical, 2);
        right.set_valign(gtk::Align::Center);
        let value = gtk::Label::new(Some(&d.value));
        value.set_xalign(1.0);
        value.add_css_class("card-value");
        let spark_data: SparkData =
            Rc::new(RefCell::new((d.spark.clone(), d.color, d.spark_scale)));
        let spark = graph::sparkline(spark_data.clone());
        right.append(&value);
        right.append(&spark);
        row.append(&accent);
        row.append(&text);
        row.append(&right);
        button.set_child(Some(&row));

        let id = d.id.clone();
        let this = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(this) = this.upgrade() {
                this.select(&id);
                if let Some(cb) = this.on_select.borrow().as_ref() {
                    cb(id.clone());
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
            accent,
        }
    }

    fn sync_cards(self: &Rc<Self>, list: &[Device]) {
        let ids: Vec<String> = list.iter().map(|d| d.id.clone()).collect();
        if *self.order.borrow() != ids {
            while let Some(child) = self.sidebar.first_child() {
                self.sidebar.remove(&child);
            }
            self.cards.borrow_mut().clear();
            for d in list {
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
                card.button.set_tooltip_text(Some(&format!(
                    "{}
{}",
                    d.title, d.subtitle
                )));
                {
                    let mut s = card.spark_data.borrow_mut();
                    s.0 = d.spark.clone();
                    s.1 = d.color;
                    s.2 = d.spark_scale;
                }
                card.spark.queue_draw();
                let _ = &card.accent;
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
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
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
                v.set_ellipsize(gtk::pango::EllipsizeMode::End);
                v.set_max_width_chars(18);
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

    fn sync_engines(&self, engines: &[EngineRow]) {
        let mut rows = self.engine_rows.borrow_mut();
        if rows.len() != engines.len() {
            while let Some(child) = self.engines_box.first_child() {
                self.engines_box.remove(&child);
            }
            rows.clear();
            for (i, _) in engines.iter().enumerate() {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                row.add_css_class("fact-row");
                if i == 0 {
                    row.add_css_class("first");
                }
                let label = gtk::Label::new(None);
                label.set_xalign(0.0);
                label.set_size_request(104, -1);
                label.add_css_class("fact-label");
                let bar = gtk::ProgressBar::new();
                bar.set_hexpand(true);
                bar.set_valign(gtk::Align::Center);
                bar.add_css_class("engine-bar");
                let pct = gtk::Label::new(None);
                pct.set_xalign(1.0);
                pct.set_size_request(52, -1);
                pct.add_css_class("fact-value");
                row.append(&label);
                row.append(&bar);
                row.append(&pct);
                self.engines_box.append(&row);
                rows.push((label, bar, pct));
            }
        }
        self.engines_section.set_visible(!engines.is_empty());
        for ((label, bar, pct), e) in rows.iter().zip(engines) {
            label.set_label(&e.label);
            bar.set_fraction((f64::from(e.pct) / 100.0).clamp(0.0, 1.0));
            pct.set_label(&format::percent_detail(e.pct));
        }
    }

    fn sync_secondary(&self, graphs: &[devices::Graph]) {
        let mut views = self.secondary_views.borrow_mut();
        if views.len() != graphs.len() {
            while let Some(child) = self.secondary.first_child() {
                self.secondary.remove(&child);
            }
            views.clear();
            for _ in graphs {
                let g = GraphView::new(140);
                self.secondary.append(&g.root);
                views.push(g);
            }
        }
        self.secondary.set_visible(!graphs.is_empty());
        for (v, g) in views.iter().zip(graphs) {
            v.update(g);
        }
    }

    fn sync_cores(&self, cores: &[Vec<Option<f64>>]) {
        let mut specs = self.core_specs.borrow_mut();
        if specs.len() != cores.len() {
            while let Some(child) = self.cores_box.first_child() {
                self.cores_box.remove(&child);
            }
            specs.clear();
            let cols = if cores.len() > 8 { 8usize } else { 4usize };
            let mut row: Option<gtk::Box> = None;
            for i in 0..cores.len() {
                if i % cols == 0 {
                    let r = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                    r.set_homogeneous(true);
                    self.cores_box.append(&r);
                    row = Some(r);
                }
                let cell = gtk::Box::new(gtk::Orientation::Vertical, 4);
                let label = gtk::Label::new(Some(&format!("CPU {i}")));
                label.set_xalign(0.0);
                label.add_css_class("core-label");
                let spec: SharedSpec = Rc::new(RefCell::new(GraphSpec::default()));
                let area = gtk::DrawingArea::new();
                area.set_content_height(if cols == 8 { 60 } else { 48 });
                area.set_hexpand(true);
                let s2 = spec.clone();
                area.set_draw_func(move |_, cr, w, h| {
                    let _ = cr.save();
                    graph::clip_core(cr, f64::from(w), f64::from(h));
                    let spec = s2.borrow();
                    if let Some(series) = spec.series.first() {
                        graph::draw_spark(
                            cr,
                            f64::from(w),
                            f64::from(h),
                            &series.values,
                            series.color,
                            spec.scale,
                        );
                    }
                    let _ = cr.restore();
                });
                area.add_css_class("core-graph");
                area.set_overflow(gtk::Overflow::Hidden);
                cell.append(&label);
                cell.append(&area);
                if let Some(r) = &row {
                    r.append(&cell);
                }
                specs.push((spec, area));
            }
        }
        self.cores_section.set_visible(!cores.is_empty());
        for ((spec, area), values) in specs.iter().zip(cores) {
            let mut s = spec.borrow_mut();
            s.series = vec![graph::Series {
                label: String::new(),
                color: graph::BLUE,
                values: values.clone(),
                fill: true,
            }];
            s.scale = Scale::Fixed(100.0);
            drop(s);
            area.queue_draw();
        }
    }

    fn show_detail(&self, d: &Detail) {
        self.detail_title.set_label(&d.title);
        self.detail_subtitle.set_label(&d.subtitle);
        self.detail_headline.set_label(&d.headline);
        self.main_graph.update(&d.main);
        self.sync_secondary(&d.secondary);
        self.sync_cores(&d.cores);
        self.sync_engines(&d.engines);
        self.sync_facts(&d.facts);
    }

    /// Re-renders only the detail pane for the currently selected device.
    pub fn show_selected(&self, snapshot: &Snapshot, history: &HistoryStore) {
        let sel = self.selected();
        let detail = devices::detail(snapshot, history, &sel)
            .or_else(|| devices::detail(snapshot, history, &snapshot.cpu.id));
        if let Some(d) = detail {
            self.show_detail(&d);
        }
    }

    pub fn update(self: &Rc<Self>, snapshot: &Snapshot, history: &HistoryStore) {
        let list = devices::devices(snapshot, history);
        self.sync_cards(&list);
        self.show_selected(snapshot, history);
        self.built.set(true);
    }
}

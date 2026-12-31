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
use crate::theme::space;

type SparkData = Rc<RefCell<(Vec<Option<f64>>, Rgb, Scale)>>;

struct Card {
    button: gtk::Button,
    title: gtk::Label,
    subtitle: gtk::Label,
    value: gtk::Label,
    spark: gtk::DrawingArea,
    spark_data: SparkData,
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
        let root = gtk::Box::new(gtk::Orientation::Vertical, space::XS);
        root.add_css_class("graph-card");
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
fn shared_detail_layout(
    title: &gtk::Box,
    headline: &gtk::Label,
    main: &gtk::Box,
    facts: &gtk::Box,
    lower: &[&gtk::Box],
) -> gtk::Grid {
    let grid = gtk::Grid::new();
    grid.add_css_class("detail-body");
    grid.set_column_spacing(space::L as u32);
    grid.set_row_spacing(space::L as u32);
    grid.set_hexpand(true);
    grid.set_vexpand(true);

    title.set_valign(gtk::Align::Center);
    headline.set_valign(gtk::Align::Center);
    grid.attach(title, 0, 0, 1, 1);
    grid.attach(headline, 1, 0, 1, 1);

    for (column, panel) in [main, facts].into_iter().enumerate() {
        panel.set_valign(gtk::Align::Fill);
        panel.set_halign(gtk::Align::Fill);
        panel.set_vexpand(true);
        grid.attach(panel, column as i32, 1, 1, 1);
    }
    for (i, section) in lower.iter().enumerate() {
        grid.attach(*section, 0, 2 + i as i32, 2, 1);
    }
    grid
}

fn panel(title: &str, content: &impl IsA<gtk::Widget>) -> gtk::Box {
    let section = gtk::Box::new(gtk::Orientation::Vertical, space::XS);
    section.add_css_class("graph-card");
    section.set_overflow(gtk::Overflow::Hidden);
    let label = gtk::Label::new(Some(title));
    label.set_xalign(0.0);
    label.add_css_class("graph-title");
    label.add_css_class("panel-heading");
    section.append(&label);
    section.append(content);
    section
}

fn core_columns(count: usize) -> usize {
    match count {
        0..=4 => count.max(1),
        5..=8 => 4,
        9..=12 => 6,
        13..=32 => 8,
        _ => 16,
    }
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
    cores_box: gtk::Grid,
    cores_section: gtk::Box,
    core_specs: RefCell<Vec<(SharedSpec, gtk::DrawingArea)>>,
    engines_section: gtk::Box,
    engines_box: gtk::Box,
    engine_rows: RefCell<Vec<(gtk::Label, gtk::ProgressBar, gtk::Label)>>,
    facts: gtk::Box,
    fact_rows: RefCell<Vec<(gtk::Label, gtk::Label)>>,
    search: RefCell<String>,
    built: Cell<bool>,
    compact: Cell<bool>,
}

fn card_tooltip(d: &Device) -> String {
    match &d.help {
        Some(help) => format!(
            "{}
{}
{}",
            d.title, d.subtitle, help
        ),
        None => format!(
            "{}
{}",
            d.title, d.subtitle
        ),
    }
}

impl PerformanceView {
    pub fn new() -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.add_css_class("performance");

        let sidebar = gtk::Box::new(gtk::Orientation::Vertical, space::XS);
        sidebar.add_css_class("sidebar");
        sidebar.set_hexpand(false);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_child(Some(&sidebar));
        scroll.set_hexpand(false);
        scroll.set_vexpand(true);
        scroll.set_propagate_natural_width(false);
        scroll.set_min_content_width(288);
        scroll.set_size_request(288, -1);
        scroll.add_css_class("sidebar-scroll");

        let detail = gtk::Box::new(gtk::Orientation::Vertical, 0);
        detail.add_css_class("detail");
        detail.set_hexpand(true);

        let title_col = gtk::Box::new(gtk::Orientation::Vertical, space::XS);
        title_col.add_css_class("detail-header");
        title_col.set_hexpand(true);
        let detail_title = gtk::Label::new(None);
        detail_title.set_xalign(0.0);
        detail_title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        detail_title.add_css_class("detail-title");
        let detail_subtitle = gtk::Label::new(None);
        detail_subtitle.set_xalign(0.0);
        detail_subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
        detail_subtitle.add_css_class("detail-subtitle");
        title_col.append(&detail_title);
        title_col.append(&detail_subtitle);

        let detail_headline = gtk::Label::new(None);
        detail_headline.set_xalign(1.0);
        detail_headline.add_css_class("detail-headline");

        let main_graph = GraphView::new(240);
        main_graph.area.set_vexpand(true);

        let cores_box = gtk::Grid::new();
        cores_box.set_column_homogeneous(true);
        cores_box.set_row_homogeneous(true);
        cores_box.set_column_spacing(space::S as u32);
        cores_box.set_row_spacing(space::S as u32);
        let cores_section = panel("Logical processors", &cores_box);
        cores_section.set_visible(false);

        let secondary = gtk::Box::new(gtk::Orientation::Horizontal, space::L);
        secondary.set_hexpand(true);
        secondary.set_homogeneous(true);

        let engines_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let engines_section = panel("Engines", &engines_box);
        engines_section.set_visible(false);

        let facts = gtk::Box::new(gtk::Orientation::Vertical, 0);
        facts.add_css_class("facts");
        facts.set_overflow(gtk::Overflow::Hidden);
        facts.set_size_request(296, -1);
        facts.set_hexpand(false);

        let detail_inner = shared_detail_layout(
            &title_col,
            &detail_headline,
            &main_graph.root,
            &facts,
            &[&cores_section, &secondary, &engines_section],
        );

        let detail_scroll = gtk::ScrolledWindow::new();
        detail_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        detail_scroll.set_child(Some(&detail_inner));
        detail_scroll.set_hexpand(true);
        detail_scroll.set_vexpand(true);
        detail.append(&detail_scroll);

        root.append(&scroll);
        root.append(&detail);

        let this = Rc::new(Self {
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
            compact: Cell::new(false),
        });

        let weak = Rc::downgrade(&this);
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(150), move || {
            let Some(this) = weak.upgrade() else {
                return gtk::glib::ControlFlow::Break;
            };
            let Some(window) = this.root.root() else {
                return gtk::glib::ControlFlow::Continue;
            };
            let w = window.width();
            let h = window.height();
            if w > 0 && h > 0 {
                let narrow = w < 1100;
                let short = h < 700;
                let sidebar_width = if narrow { 232 } else { 288 };
                if scroll.min_content_width() != sidebar_width {
                    scroll.set_min_content_width(sidebar_width);
                    scroll.set_size_request(sidebar_width, -1);
                }
                this.facts
                    .set_size_request(if narrow { 216 } else { 296 }, -1);
                let compact = narrow || short;
                if compact != this.compact.get() {
                    this.compact.set(compact);
                    for widget in [
                        this.root.clone().upcast::<gtk::Widget>(),
                        detail_inner.clone().upcast(),
                    ] {
                        if compact {
                            widget.add_css_class("compact");
                        } else {
                            widget.remove_css_class("compact");
                        }
                    }
                    let gap = if compact { space::M } else { space::L };
                    detail_inner.set_column_spacing(gap as u32);
                    detail_inner.set_row_spacing(gap as u32);
                    this.secondary
                        .set_spacing(if compact { space::M } else { space::L });
                }
                this.main_graph
                    .area
                    .set_content_height(if short { 176 } else { 240 });
                for view in this.secondary_views.borrow().iter() {
                    view.area.set_content_height(if short { 96 } else { 132 });
                }
                for (_, area) in this.core_specs.borrow().iter() {
                    area.set_content_height(if short { 28 } else { 44 });
                }
            }
            gtk::glib::ControlFlow::Continue
        });
        this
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
        button.set_tooltip_text(Some(&card_tooltip(d)));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, space::S);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        let title = gtk::Label::new(Some(&d.title));
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.set_width_chars(8);
        title.set_hexpand(true);
        title.add_css_class("card-title");
        let subtitle = gtk::Label::new(Some(&d.subtitle));
        subtitle.set_xalign(0.0);
        subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
        subtitle.set_width_chars(8);
        subtitle.set_hexpand(true);
        subtitle.add_css_class("card-subtitle");
        text.append(&title);
        text.append(&subtitle);
        let right = gtk::Box::new(gtk::Orientation::Vertical, 0);
        right.set_valign(gtk::Align::Center);
        let value = gtk::Label::new(Some(&d.value));
        value.set_xalign(1.0);
        value.add_css_class("card-value");
        let spark_data: SparkData =
            Rc::new(RefCell::new((d.spark.clone(), d.color, d.spark_scale)));
        let spark = graph::sparkline(spark_data.clone());
        spark.set_halign(gtk::Align::End);
        right.append(&value);
        right.append(&spark);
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
                card.button.set_tooltip_text(Some(&card_tooltip(d)));
                {
                    let mut s = card.spark_data.borrow_mut();
                    s.0 = d.spark.clone();
                    s.1 = d.color;
                    s.2 = d.spark_scale;
                }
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

    fn sync_engines(&self, engines: &[EngineRow]) {
        let mut rows = self.engine_rows.borrow_mut();
        if rows.len() != engines.len() {
            while let Some(child) = self.engines_box.first_child() {
                self.engines_box.remove(&child);
            }
            rows.clear();
            for (i, _) in engines.iter().enumerate() {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, space::M);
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
                let g = GraphView::new(if self.compact.get() { 96 } else { 132 });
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
            let cols = core_columns(cores.len());
            for i in 0..cores.len() {
                let cell = gtk::Box::new(gtk::Orientation::Vertical, space::XS);
                cell.add_css_class("core-tile");
                cell.set_hexpand(true);
                let label = gtk::Label::new(Some(&format!("CPU {i}")));
                label.set_xalign(0.0);
                label.add_css_class("core-label");
                let spec: SharedSpec = Rc::new(RefCell::new(GraphSpec::default()));
                let area = gtk::DrawingArea::new();
                area.set_content_height(if self.compact.get() { 28 } else { 44 });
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
                self.cores_box
                    .attach(&cell, (i % cols) as i32, (i / cols) as i32, 1, 1);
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
        self.detail_subtitle.set_tooltip_text(Some(&d.subtitle));
        self.detail_title.set_tooltip_text(Some(&d.title));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_processor_grid_keeps_rows_balanced() {
        assert_eq!(core_columns(1), 1);
        assert_eq!(core_columns(8), 4);
        assert_eq!(core_columns(12), 6);
        assert_eq!(core_columns(16), 8);
        assert_eq!(core_columns(0), 1);
    }
}

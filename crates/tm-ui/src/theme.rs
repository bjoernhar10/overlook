//! Spacing, corner radii and CSS setup.
//!
//! Radii are defined once here and injected into `style.css`, so every surface
//! shares the same geometry without duplicating literals.

/// Standard radii in pixels, ordered from outer surface to inner control.
pub struct Radius {
    pub panel: u32,
    pub item: u32,
    pub control: u32,
    pub small: u32,
    pub none: u32,
}

pub const RADIUS: Radius = Radius {
    panel: 8,
    item: 6,
    control: 5,
    small: 4,
    none: 0,
};

pub const RADIUS_SMALL: u32 = RADIUS.small;

/// Spacing scale in pixels.
pub mod space {
    pub const XS: i32 = 4;
    pub const S: i32 = 8;
    pub const M: i32 = 12;
    pub const L: i32 = 16;
    pub const XL: i32 = 24;
}

const TEMPLATE: &str = include_str!("style.css");

pub fn css() -> String {
    let mut css = TEMPLATE.to_owned();
    for (name, value) in [
        ("xs", space::XS),
        ("s", space::S),
        ("m", space::M),
        ("l", space::L),
        ("xl", space::XL),
    ] {
        css = css.replace(&format!("@s-{name};"), &format!("{}px;", value));
        css = css.replace(&format!("@s-{name} "), &format!("{}px ", value));
    }
    css.replace("@r-panel", &format!("{}px", RADIUS.panel))
        .replace("@r-item", &format!("{}px", RADIUS.item))
        .replace("@r-control", &format!("{}px", RADIUS.control))
        .replace("@r-small", &format!("{}px", RADIUS.small))
        .replace("@r-none", &format!("{}px", RADIUS.none))
}

pub fn install() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&css());
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

use gtk::prelude::*;

fn children(widget: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut out = Vec::new();
    let mut child = widget.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        out.push(c);
    }
    out
}

/// Aligns numeric column headings with their right-aligned values.
pub fn align_numeric_headers(
    view: &gtk::ColumnView,
    numeric: &'static [usize],
    tooltip: Option<(usize, &'static str)>,
) {
    fn apply(view: &gtk::ColumnView, numeric: &[usize], tooltip: Option<(usize, &'static str)>) {
        let Some(header) = children(view.upcast_ref())
            .into_iter()
            .find(|w| w.css_name() == "header")
        else {
            return;
        };
        let buttons: Vec<_> = children(&header)
            .into_iter()
            .filter(|w| w.css_name() == "button")
            .collect();
        for (i, button) in buttons.iter().enumerate() {
            if let Some((index, text)) = tooltip {
                if i == index {
                    button.set_tooltip_text(Some(text));
                }
            }
            if numeric.contains(&i) {
                button.add_css_class("numeric-header");
                for c in children(button) {
                    if let Some(label) = c.downcast_ref::<gtk::Label>() {
                        label.set_xalign(1.0);
                        label.set_hexpand(true);
                    } else if let Some(b) = c.downcast_ref::<gtk::Box>() {
                        b.set_halign(gtk::Align::Fill);
                        b.set_hexpand(true);
                        for inner in children(b.upcast_ref()) {
                            if let Some(label) = inner.downcast_ref::<gtk::Label>() {
                                label.set_halign(gtk::Align::Fill);
                                label.set_hexpand(true);
                                label.set_xalign(1.0);
                            } else {
                                // Keep the sort indicator before the label so the
                                // heading ends on the same edge as the numbers.
                                inner.set_halign(gtk::Align::Start);
                                b.reorder_child_after(&inner, None::<&gtk::Widget>);
                            }
                        }
                    }
                }
            }
        }
    }
    let weak = view.downgrade();
    view.connect_map(move |view| {
        apply(view, numeric, tooltip);
        let weak = weak.clone();
        gtk::glib::idle_add_local_once(move || {
            if let Some(view) = weak.upgrade() {
                apply(&view, numeric, tooltip);
            }
        });
    });
}

/// Shows the full cell text on hover, including when the label is ellipsized.
pub fn bind_tooltip(label: &gtk::Label) {
    label.set_tooltip_text(None);
    label.set_has_tooltip(true);
    if label.has_css_class("full-text-tip") {
        return;
    }
    label.add_css_class("full-text-tip");
    label.connect_query_tooltip(|label, _, _, _, tooltip| {
        let text = label.text();
        if text.is_empty() {
            return false;
        }
        tooltip.set_text(Some(&text));
        true
    });
}

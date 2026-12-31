//! Corner radii and CSS setup.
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

pub const RADIUS_PANEL: u32 = RADIUS.panel;
pub const RADIUS_SMALL: u32 = RADIUS.small;

const TEMPLATE: &str = include_str!("style.css");

pub fn css() -> String {
    TEMPLATE
        .replace("@r-panel", &format!("{}px", RADIUS.panel))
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

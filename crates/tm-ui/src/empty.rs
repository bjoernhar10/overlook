//! Centered empty-state panels (spec section 9).

use gtk::prelude::*;

pub struct EmptyState {
    pub root: gtk::Box,
    pub title: gtk::Label,
    pub text: gtk::Label,
    pub button: gtk::Button,
}

impl EmptyState {
    pub fn new(button_label: &str) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.add_css_class("empty-state");
        root.set_halign(gtk::Align::Center);
        root.set_valign(gtk::Align::Center);
        root.set_can_target(true);
        let title = gtk::Label::new(None);
        title.add_css_class("empty-title");
        title.set_wrap(true);
        title.set_justify(gtk::Justification::Center);
        title.set_max_width_chars(40);
        let text = gtk::Label::new(None);
        text.add_css_class("empty-text");
        text.set_wrap(true);
        text.set_justify(gtk::Justification::Center);
        text.set_max_width_chars(44);
        let button = gtk::Button::with_label(button_label);
        button.add_css_class("action");
        button.set_halign(gtk::Align::Center);
        button.set_margin_top(8);
        root.append(&title);
        root.append(&text);
        root.append(&button);
        root.set_visible(false);
        Self {
            root,
            title,
            text,
            button,
        }
    }
}

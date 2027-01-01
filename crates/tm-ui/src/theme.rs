//! Theme palettes, per-device accent tokens, spacing, corner radii, and live CSS setup.
//!
//! Every surface, text tier, border, and device accent is defined here and
//! injected into `style.css` — no hardcoded colors in widgets or CSS.

use std::cell::{Cell, RefCell};

use gtk::prelude::*;

use crate::devices::DeviceKind;
use crate::graph::{rgb, Rgb};
use crate::settings::ThemeKind;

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

/// Spacing scale in pixels (4 px grid).
pub mod space {
    pub const XS: i32 = 4;
    pub const S: i32 = 8;
    pub const M: i32 = 12;
    pub const L: i32 = 16;
    pub const XL: i32 = 24;
}

/// Complete color token set for a theme.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub base: &'static str,
    pub mantle: &'static str,
    pub surface0: &'static str,
    pub surface1: &'static str,
    pub surface2: &'static str,
    pub text: &'static str,
    pub subtext: &'static str,
    pub muted: &'static str,
    pub focus: &'static str,
    /// Switches, checkboxes and progress.
    pub accent: &'static str,
    /// Switch knob / checkbox mark.
    pub accent_fg: &'static str,
    pub hover_rgba: &'static str,
    pub row_sep_rgba: &'static str,
    pub border_rgba: &'static str,
    pub select_rgba: &'static str,
    pub header_accent: &'static str,
    pub header_tint_rgba: &'static str,
    pub running: &'static str,
    pub failed: &'static str,
    pub danger_border_rgba: &'static str,
    pub danger_hover_rgba: &'static str,
    // Per-device accent hex strings (for CSS injection)
    pub cpu_hex: &'static str,
    pub mem_hex: &'static str,
    pub disk_hex: &'static str,
    pub net_hex: &'static str,
    pub gpu_hex: &'static str,
    pub fan_hex: &'static str,
    // Subtle low-alpha border tints for main graph cards
    pub cpu_border_rgba: &'static str,
    pub mem_border_rgba: &'static str,
    pub disk_border_rgba: &'static str,
    pub net_border_rgba: &'static str,
    pub gpu_border_rgba: &'static str,
    pub fan_border_rgba: &'static str,
    // Cairo RGB values
    pub panel_rgb: Rgb,
    pub text_rgb: Rgb,
    pub axis_rgb: Rgb,
    pub grid_rgba: (f64, f64, f64, f64),
    pub cpu_rgb: Rgb,
    pub mem_rgb: Rgb,
    pub disk_rgb: Rgb,
    pub disk_alt_rgb: Rgb,
    pub net_rgb: Rgb,
    pub net_alt_rgb: Rgb,
    pub gpu_rgb: Rgb,
    pub gpu_alt_rgb: Rgb,
    pub fan_rgb: Rgb,
}

const MOCHA: Palette = Palette {
    base: "#1e1e2e",
    mantle: "#181825",
    surface0: "#313244",
    surface1: "#45475a",
    surface2: "#585b70",
    text: "#cdd6f4",
    subtext: "#a6adc8",
    muted: "#9399b2",
    focus: "#89b4fa",
    accent: "#89b4fa",
    accent_fg: "#1e1e2e",
    hover_rgba: "rgba(205, 214, 244, 0.05)",
    row_sep_rgba: "rgba(205, 214, 244, 0.05)",
    border_rgba: "rgba(205, 214, 244, 0.08)",
    select_rgba: "rgba(137, 180, 250, 0.16)",
    header_accent: "#b4befe",
    header_tint_rgba: "rgba(180, 190, 254, 0.05)",
    running: "#a6e3a1",
    failed: "#f38ba8",
    danger_border_rgba: "rgba(243, 139, 168, 0.35)",
    danger_hover_rgba: "rgba(243, 139, 168, 0.14)",
    cpu_hex: "#8cade8",
    mem_hex: "#acb5eb",
    disk_hex: "#a1d0a5",
    net_hex: "#bda3e6",
    gpu_hex: "#e0ac92",
    fan_hex: "#94d0cc",
    cpu_border_rgba: "rgba(137, 180, 250, 0.24)",
    mem_border_rgba: "rgba(180, 190, 254, 0.24)",
    disk_border_rgba: "rgba(166, 227, 161, 0.24)",
    net_border_rgba: "rgba(203, 166, 247, 0.24)",
    gpu_border_rgba: "rgba(250, 179, 135, 0.24)",
    fan_border_rgba: "rgba(148, 226, 213, 0.24)",
    panel_rgb: rgb(0x181825),
    text_rgb: rgb(0xcdd6f4),
    axis_rgb: rgb(0x9399b2),
    grid_rgba: (0.804, 0.839, 0.957, 0.06),
    cpu_rgb: rgb(0x8cade8),
    mem_rgb: rgb(0xacb5eb),
    disk_rgb: rgb(0xa1d0a5),
    disk_alt_rgb: rgb(0x94d0cc),
    net_rgb: rgb(0xbda3e6),
    net_alt_rgb: rgb(0xdcb8da),
    gpu_rgb: rgb(0xe0ac92),
    gpu_alt_rgb: rgb(0xe0d0b0),
    fan_rgb: rgb(0x94d0cc),
};

const GRAY: Palette = Palette {
    base: "#18181a",
    mantle: "#131315",
    surface0: "#262629",
    surface1: "#36363b",
    surface2: "#4b4b52",
    text: "#e4e4e7",
    subtext: "#a1a1aa",
    muted: "#94949d",
    focus: "#a1a1aa",
    accent: "#a1a1aa",
    accent_fg: "#18181a",
    hover_rgba: "rgba(228, 228, 231, 0.05)",
    row_sep_rgba: "rgba(228, 228, 231, 0.05)",
    border_rgba: "rgba(228, 228, 231, 0.08)",
    select_rgba: "rgba(228, 228, 231, 0.10)",
    header_accent: "#7c7c86",
    header_tint_rgba: "rgba(228, 228, 231, 0.03)",
    running: "#8eb093",
    failed: "#c48891",
    danger_border_rgba: "rgba(196, 136, 145, 0.35)",
    danger_hover_rgba: "rgba(196, 136, 145, 0.14)",
    // Muted, desaturated per-device accents so series stay distinguishable on neutral gray.
    cpu_hex: "#8ca4be",
    mem_hex: "#9e9bbc",
    disk_hex: "#8eab92",
    net_hex: "#a898b5",
    gpu_hex: "#bd9c88",
    fan_hex: "#86a8ab",
    cpu_border_rgba: "rgba(140, 164, 190, 0.24)",
    mem_border_rgba: "rgba(158, 155, 188, 0.24)",
    disk_border_rgba: "rgba(142, 171, 146, 0.24)",
    net_border_rgba: "rgba(168, 152, 181, 0.24)",
    gpu_border_rgba: "rgba(189, 156, 136, 0.24)",
    fan_border_rgba: "rgba(134, 168, 171, 0.24)",
    panel_rgb: rgb(0x131315),
    text_rgb: rgb(0xe4e4e7),
    axis_rgb: rgb(0x94949d),
    grid_rgba: (0.894, 0.894, 0.906, 0.06),
    cpu_rgb: rgb(0x8ca4be),
    mem_rgb: rgb(0x9e9bbc),
    disk_rgb: rgb(0x8eab92),
    disk_alt_rgb: rgb(0x86a8ab),
    net_rgb: rgb(0xa898b5),
    net_alt_rgb: rgb(0xb89ea8),
    gpu_rgb: rgb(0xbd9c88),
    gpu_alt_rgb: rgb(0xb8b08c),
    fan_rgb: rgb(0x86a8ab),
};

const LATTE: Palette = Palette {
    base: "#eff1f5",
    mantle: "#e6e9ef",
    surface0: "#ccd0da",
    surface1: "#bcc0cc",
    surface2: "#acb0be",
    text: "#4c4f69",
    subtext: "#5c5f77",
    muted: "#62657c",
    focus: "#1e66f5",
    accent: "#1e66f5",
    accent_fg: "#ffffff",
    hover_rgba: "rgba(76, 79, 105, 0.06)",
    row_sep_rgba: "rgba(76, 79, 105, 0.08)",
    border_rgba: "rgba(76, 79, 105, 0.12)",
    select_rgba: "rgba(30, 102, 245, 0.12)",
    header_accent: "#5c5f77",
    header_tint_rgba: "rgba(76, 79, 105, 0.03)",
    running: "#2b7320",
    failed: "#c0103a",
    danger_border_rgba: "rgba(192, 16, 58, 0.35)",
    danger_hover_rgba: "rgba(192, 16, 58, 0.10)",
    cpu_hex: "#2260dc",
    mem_hex: "#5762a6",
    disk_hex: "#3e733c",
    net_hex: "#8439e7",
    gpu_hex: "#9d502e",
    fan_hex: "#26707c",
    cpu_border_rgba: "rgba(34, 96, 220, 0.24)",
    mem_border_rgba: "rgba(87, 98, 166, 0.24)",
    disk_border_rgba: "rgba(62, 115, 60, 0.24)",
    net_border_rgba: "rgba(132, 57, 231, 0.24)",
    gpu_border_rgba: "rgba(157, 80, 46, 0.24)",
    fan_border_rgba: "rgba(38, 112, 124, 0.24)",
    panel_rgb: rgb(0xe6e9ef),
    text_rgb: rgb(0x4c4f69),
    axis_rgb: rgb(0x62657c),
    grid_rgba: (0.298, 0.310, 0.412, 0.08),
    cpu_rgb: rgb(0x2260dc),
    mem_rgb: rgb(0x5762a6),
    disk_rgb: rgb(0x3e733c),
    disk_alt_rgb: rgb(0x26707c),
    net_rgb: rgb(0x8439e7),
    net_alt_rgb: rgb(0x8a5687),
    gpu_rgb: rgb(0x9d502e),
    gpu_alt_rgb: rgb(0x856139),
    fan_rgb: rgb(0x26707c),
};

thread_local! {
    static ACTIVE_THEME: Cell<ThemeKind> = const { Cell::new(ThemeKind::Mocha) };
    static PROVIDER: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
}

pub fn palette(theme: ThemeKind) -> Palette {
    match theme {
        ThemeKind::Mocha => MOCHA,
        ThemeKind::Gray => GRAY,
        ThemeKind::Latte => LATTE,
        // Resolved before applying; fall back to Mocha.
        ThemeKind::System => MOCHA,
    }
}

pub fn current_theme() -> ThemeKind {
    ACTIVE_THEME.with(Cell::get)
}

pub fn current_palette() -> Palette {
    palette(current_theme())
}

/// Single authoritative DeviceKind -> accent color mapping.
pub fn device_accent(theme: ThemeKind, kind: DeviceKind) -> Rgb {
    let p = palette(theme);
    match kind {
        DeviceKind::Cpu => p.cpu_rgb,
        DeviceKind::Mem => p.mem_rgb,
        DeviceKind::Disk => p.disk_rgb,
        DeviceKind::Net => p.net_rgb,
        DeviceKind::Gpu => p.gpu_rgb,
        DeviceKind::Fan => p.fan_rgb,
    }
}

pub fn device_css_class(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Cpu => "accent-cpu",
        DeviceKind::Mem => "accent-mem",
        DeviceKind::Disk => "accent-disk",
        DeviceKind::Net => "accent-net",
        DeviceKind::Gpu => "accent-gpu",
        DeviceKind::Fan => "accent-fan",
    }
}

pub const ALL_DEVICE_CLASSES: [&str; 6] = [
    "accent-cpu",
    "accent-mem",
    "accent-disk",
    "accent-net",
    "accent-gpu",
    "accent-fan",
];

const TEMPLATE: &str = include_str!("style.css");

pub fn css_for(theme: ThemeKind) -> String {
    let p = palette(theme);
    let mut css = TEMPLATE.to_owned();
    for (name, value) in [
        ("xs", space::XS),
        ("s", space::S),
        ("m", space::M),
        ("l", space::L),
        ("xl", space::XL),
    ] {
        css = css.replace(&format!("@s-{name};"), &format!("{value}px;"));
        css = css.replace(&format!("@s-{name} "), &format!("{value}px "));
    }
    for (token, value) in [
        ("@r-panel", format!("{}px", RADIUS.panel)),
        ("@r-item", format!("{}px", RADIUS.item)),
        ("@r-control", format!("{}px", RADIUS.control)),
        ("@r-small", format!("{}px", RADIUS.small)),
        ("@r-none", format!("{}px", RADIUS.none)),
    ] {
        css = css.replace(token, &value);
    }
    for (token, value) in [
        ("@c-base", p.base),
        ("@c-mantle", p.mantle),
        ("@c-surface0", p.surface0),
        ("@c-surface1", p.surface1),
        ("@c-surface2", p.surface2),
        ("@c-text", p.text),
        ("@c-subtext", p.subtext),
        ("@c-muted", p.muted),
        ("@c-focus", p.focus),
        ("@c-accent", p.accent),
        ("@c-on-accent", p.accent_fg),
        ("@c-hover", p.hover_rgba),
        ("@c-row-sep", p.row_sep_rgba),
        ("@c-border", p.border_rgba),
        ("@c-select", p.select_rgba),
        ("@c-header-accent", p.header_accent),
        ("@c-header-tint", p.header_tint_rgba),
        ("@c-running", p.running),
        ("@c-failed", p.failed),
        ("@c-danger-border", p.danger_border_rgba),
        ("@c-danger-hover", p.danger_hover_rgba),
        ("@c-cpu-border", p.cpu_border_rgba),
        ("@c-mem-border", p.mem_border_rgba),
        ("@c-disk-border", p.disk_border_rgba),
        ("@c-net-border", p.net_border_rgba),
        ("@c-gpu-border", p.gpu_border_rgba),
        ("@c-fan-border", p.fan_border_rgba),
        ("@c-cpu", p.cpu_hex),
        ("@c-mem", p.mem_hex),
        ("@c-disk", p.disk_hex),
        ("@c-net", p.net_hex),
        ("@c-gpu", p.gpu_hex),
        ("@c-fan", p.fan_hex),
    ] {
        css = css.replace(token, value);
    }
    css
}

/// Applies the selected theme live without restarting the application.
pub fn apply(theme: ThemeKind) {
    ACTIVE_THEME.with(|t| t.set(theme));
    let css = css_for(theme);
    PROVIDER.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some(provider) = guard.as_ref() {
            provider.load_from_string(&css);
        } else {
            let provider = gtk::CssProvider::new();
            provider.load_from_string(&css);
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            *guard = Some(provider);
        }
    });
}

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
    fn apply_headers(
        view: &gtk::ColumnView,
        numeric: &[usize],
        tooltip: Option<(usize, &'static str)>,
    ) {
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
        apply_headers(view, numeric, tooltip);
        let weak = weak.clone();
        gtk::glib::idle_add_local_once(move || {
            if let Some(view) = weak.upgrade() {
                apply_headers(&view, numeric, tooltip);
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

/// Resolves "Follow system": dark system -> last dark theme (Mocha/Gray), light -> Latte.
pub fn resolve(theme: ThemeKind, last_dark: ThemeKind) -> ThemeKind {
    match theme {
        ThemeKind::System => {
            if adw::StyleManager::default().is_dark() {
                if last_dark == ThemeKind::Gray {
                    ThemeKind::Gray
                } else {
                    ThemeKind::Mocha
                }
            } else {
                ThemeKind::Latte
            }
        }
        other => other,
    }
}

/// Applies a theme choice, including "Follow system", and matches the libadwaita
/// color scheme so built-in widgets follow the palette.
pub fn apply_choice(theme: ThemeKind, last_dark: ThemeKind) -> ThemeKind {
    let style = adw::StyleManager::default();
    style.set_color_scheme(match theme {
        ThemeKind::System => adw::ColorScheme::Default,
        ThemeKind::Latte => adw::ColorScheme::ForceLight,
        _ => adw::ColorScheme::ForceDark,
    });
    let resolved = resolve(theme, last_dark);
    apply(resolved);
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_palette_resolves_all_css_tokens_and_device_accents() {
        for theme in ThemeKind::ALL {
            let p = palette(theme);
            assert!(p.base.starts_with('#'));
            assert!(p.mantle.starts_with('#'));
            assert!(p.text.starts_with('#'));
            assert!(p.subtext.starts_with('#'));
            assert!(p.muted.starts_with('#'));
            for kind in [
                DeviceKind::Cpu,
                DeviceKind::Mem,
                DeviceKind::Disk,
                DeviceKind::Net,
                DeviceKind::Gpu,
                DeviceKind::Fan,
            ] {
                let (r, g, b) = device_accent(theme, kind);
                assert!((0.0..=1.0).contains(&r));
                assert!((0.0..=1.0).contains(&g));
                assert!((0.0..=1.0).contains(&b));
            }
            let rendered = css_for(theme);
            assert!(
                !rendered.contains("@c-") && !rendered.contains("@s-") && !rendered.contains("@r-"),
                "unresolved token in {:?} CSS",
                theme
            );
        }
    }
}

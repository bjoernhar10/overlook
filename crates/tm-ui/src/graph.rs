//! Verlaufsgraphen und Sparklines, gezeichnet mit Cairo.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::cairo::{Context, FontSlant, FontWeight};
use gtk::prelude::*;

use crate::history::HISTORY_LEN;

pub type Rgb = (f64, f64, f64);

pub const fn rgb(hex: u32) -> Rgb {
    (
        ((hex >> 16) & 0xff) as f64 / 255.0,
        ((hex >> 8) & 0xff) as f64 / 255.0,
        (hex & 0xff) as f64 / 255.0,
    )
}

// Catppuccin Mocha
pub const BLUE: Rgb = rgb(0x89b4fa);
pub const MAUVE: Rgb = rgb(0xcba6f7);
pub const PEACH: Rgb = rgb(0xfab387);
pub const YELLOW: Rgb = rgb(0xf9e2af);
pub const TEAL: Rgb = rgb(0x94e2d5);
pub const SAPPHIRE: Rgb = rgb(0x74c7ec);
pub const GREEN: Rgb = rgb(0xa6e3a1);
pub const LAVENDER: Rgb = rgb(0xb4befe);
pub const PINK: Rgb = rgb(0xf5c2e7);
const GRID: Rgb = rgb(0x313244);
const AXIS_TEXT: Rgb = rgb(0x7f849c);
const PANEL: Rgb = rgb(0x181825);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scale {
    /// Feste Obergrenze, z. B. 100 %.
    Fixed(f64),
    /// Obergrenze richtet sich nach dem Maximum, mindestens `floor`.
    Auto { floor: f64 },
}

#[derive(Clone)]
pub struct Series {
    #[allow(dead_code)]
    pub label: String,
    pub color: Rgb,
    pub values: Vec<Option<f64>>,
    pub fill: bool,
}

#[derive(Clone)]
pub struct GraphSpec {
    pub series: Vec<Series>,
    pub scale: Scale,
    pub y_label: fn(f64) -> String,
}

impl Default for GraphSpec {
    fn default() -> Self {
        Self {
            series: Vec::new(),
            scale: Scale::Fixed(100.0),
            y_label: |v| crate::format::decimal(v, 0),
        }
    }
}

pub type SharedSpec = Rc<RefCell<GraphSpec>>;

/// Zeichenfläche für einen Verlaufsgraphen.
pub fn graph_area(spec: SharedSpec, height: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_height(height);
    area.set_hexpand(true);
    area.set_draw_func(move |_, cr, w, h| {
        draw_graph(cr, f64::from(w), f64::from(h), &spec.borrow());
    });
    area
}

/// Kleiner Verlauf ohne Achsen für die Seitenleiste.
#[allow(clippy::type_complexity)]
pub fn sparkline(values: Rc<RefCell<(Vec<Option<f64>>, Rgb, Scale)>>) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(84);
    area.set_content_height(22);
    area.set_draw_func(move |_, cr, w, h| {
        let v = values.borrow();
        draw_spark(cr, f64::from(w), f64::from(h), &v.0, v.1, v.2);
    });
    area
}

fn nice_ceil(v: f64) -> f64 {
    if v <= 0.0 {
        return 1.0;
    }
    let exp = v.log10().floor();
    let base = 10f64.powf(exp);
    let n = v / base;
    let nice = if n <= 1.0 {
        1.0
    } else if n <= 1.5 {
        1.5
    } else if n <= 2.0 {
        2.0
    } else if n <= 3.0 {
        3.0
    } else if n <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * base
}

fn upper_bound(series: &[Series], scale: Scale) -> f64 {
    match scale {
        Scale::Fixed(m) => m,
        Scale::Auto { floor } => {
            let max = series
                .iter()
                .flat_map(|s| s.values.iter().flatten().copied())
                .fold(0.0_f64, f64::max);
            nice_ceil((max * 1.1).max(floor))
        }
    }
}

fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

/// x-Position eines Samples; das neueste Sample liegt rechts.
fn x_of(index_from_end: usize, left: f64, width: f64) -> f64 {
    let steps = (HISTORY_LEN - 1) as f64;
    left + width - (index_from_end as f64) * width / steps
}

fn trace(
    cr: &Context,
    values: &[Option<f64>],
    left: f64,
    top: f64,
    w: f64,
    h: f64,
    max: f64,
) -> Vec<(usize, usize)> {
    // Liefert zusammenhängende Abschnitte (Start, Ende exklusiv) vorhandener Werte.
    let n = values.len();
    let mut segments = Vec::new();
    let mut start: Option<usize> = None;
    for (i, v) in values.iter().enumerate() {
        match (v, start) {
            (Some(_), None) => start = Some(i),
            (None, Some(s)) => {
                segments.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        segments.push((s, n));
    }
    let _ = (cr, left, top, w, h, max);
    segments
}

#[allow(clippy::too_many_arguments)]
fn point(
    values_len: usize,
    i: usize,
    v: f64,
    left: f64,
    top: f64,
    w: f64,
    h: f64,
    max: f64,
) -> (f64, f64) {
    let from_end = values_len - 1 - i;
    let x = x_of(from_end, left, w);
    let frac = if max > 0.0 {
        (v / max).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (x, top + h - frac * h)
}

#[allow(clippy::too_many_arguments)]
fn draw_series(
    cr: &Context,
    s: &Series,
    left: f64,
    top: f64,
    w: f64,
    h: f64,
    max: f64,
    fill_alpha: f64,
    line: f64,
) {
    let n = s.values.len();
    if n == 0 {
        return;
    }
    for (a, b) in trace(cr, &s.values, left, top, w, h, max) {
        let pts: Vec<(f64, f64)> = (a..b)
            .map(|i| {
                let v = s.values[i].unwrap_or(0.0);
                point(n, i, v, left, top, w, h, max)
            })
            .collect();
        if pts.len() == 1 {
            let (x, y) = pts[0];
            cr.set_source_rgb(s.color.0, s.color.1, s.color.2);
            cr.arc(x, y, line, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            continue;
        }
        if s.fill {
            cr.move_to(pts[0].0, top + h);
            for (x, y) in &pts {
                cr.line_to(*x, *y);
            }
            cr.line_to(pts[pts.len() - 1].0, top + h);
            cr.close_path();
            cr.set_source_rgba(s.color.0, s.color.1, s.color.2, fill_alpha);
            let _ = cr.fill();
        }
        cr.move_to(pts[0].0, pts[0].1);
        for (x, y) in &pts[1..] {
            cr.line_to(*x, *y);
        }
        cr.set_source_rgb(s.color.0, s.color.1, s.color.2);
        cr.set_line_width(line);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        let _ = cr.stroke();
    }
}

fn text(cr: &Context, s: &str, x: f64, y: f64, right_align: bool) {
    cr.select_font_face("Inter", FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(11.0);
    let ext = cr.text_extents(s).ok();
    let w = ext.map(|e| e.width()).unwrap_or(0.0);
    let x = if right_align { x - w } else { x };
    cr.move_to(x, y);
    let _ = cr.show_text(s);
}

pub fn draw_graph(cr: &Context, w: f64, h: f64, spec: &GraphSpec) {
    let left = 60.0;
    let right = 8.0;
    let top = 8.0;
    let bottom = 22.0;
    let pw = (w - left - right).max(10.0);
    let ph = (h - top - bottom).max(10.0);

    rounded_rect(cr, left, top, pw, ph, f64::from(crate::theme::RADIUS_PANEL));
    cr.set_source_rgb(PANEL.0, PANEL.1, PANEL.2);
    let _ = cr.fill_preserve();
    cr.clip();

    let max = upper_bound(&spec.series, spec.scale);

    // Raster: vier horizontale, sechs vertikale Linien.
    cr.set_line_width(1.0);
    cr.set_source_rgb(GRID.0, GRID.1, GRID.2);
    for i in 1..4 {
        let y = (top + ph * f64::from(i) / 4.0).round() + 0.5;
        cr.move_to(left, y);
        cr.line_to(left + pw, y);
    }
    for i in 1..6 {
        let x = (left + pw * f64::from(i) / 6.0).round() + 0.5;
        cr.move_to(x, top);
        cr.line_to(x, top + ph);
    }
    let _ = cr.stroke();

    if spec
        .series
        .iter()
        .all(|s| s.values.iter().all(Option::is_none))
    {
        cr.select_font_face("Inter", FontSlant::Normal, FontWeight::Normal);
        cr.set_font_size(13.0);
        let label = crate::format::NA;
        let tw = cr.text_extents(label).map(|e| e.width()).unwrap_or(0.0);
        cr.set_source_rgb(PANEL.0, PANEL.1, PANEL.2);
        cr.rectangle(
            left + pw / 2.0 - tw / 2.0 - 8.0,
            top + ph / 2.0 - 12.0,
            tw + 16.0,
            24.0,
        );
        let _ = cr.fill();
        cr.set_source_rgb(0.651, 0.678, 0.784);
        cr.move_to(left + pw / 2.0 - tw / 2.0, top + ph / 2.0 + 4.0);
        let _ = cr.show_text(label);
    }

    for s in &spec.series {
        draw_series(
            cr,
            s,
            left,
            top,
            pw,
            ph,
            max,
            if s.fill { 0.14 } else { 0.0 },
            1.25,
        );
    }
    cr.reset_clip();

    // Rahmen
    rounded_rect(
        cr,
        left + 0.5,
        top + 0.5,
        pw - 1.0,
        ph - 1.0,
        f64::from(crate::theme::RADIUS_PANEL) - 0.5,
    );
    cr.set_source_rgb(GRID.0, GRID.1, GRID.2);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Achsenbeschriftung
    cr.set_source_rgb(AXIS_TEXT.0, AXIS_TEXT.1, AXIS_TEXT.2);
    for i in 0..=4 {
        let frac = f64::from(i) / 4.0;
        let value = max * (1.0 - frac);
        let y = top + ph * frac;
        let y = (y + 4.0).clamp(top + 9.0, top + ph + 3.0);
        text(cr, &(spec.y_label)(value), left - 8.0, y, true);
    }
    let base = top + ph + 16.0;
    text(cr, "vor 60 s", left, base, false);
    let mid = "vor 30 s";
    cr.select_font_face("Inter", FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(11.0);
    let mw = cr.text_extents(mid).map(|e| e.width()).unwrap_or(0.0);
    text(cr, mid, left + pw / 2.0 - mw / 2.0, base, false);
    text(cr, "jetzt", left + pw, base, true);
}

/// Schneidet die Mini-Graphen der Prozessorkerne auf ihre abgerundeten Ecken zu.
pub fn clip_core(cr: &Context, w: f64, h: f64) {
    let radius = f64::from(crate::theme::RADIUS_SMALL)
        .min(w / 2.0)
        .min(h / 2.0)
        .max(0.0);
    rounded_rect(cr, 0.0, 0.0, w, h, radius);
    cr.clip();
}

pub fn draw_spark(cr: &Context, w: f64, h: f64, values: &[Option<f64>], color: Rgb, scale: Scale) {
    let series = [Series {
        label: String::new(),
        color,
        values: values.to_vec(),
        fill: true,
    }];
    let max = upper_bound(&series, scale);
    let pad = 2.0;
    draw_series(cr, &series[0], 0.0, pad, w, h - pad * 2.0, max, 0.18, 1.25);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nice_ceil_rounds_up() {
        assert_eq!(nice_ceil(0.0), 1.0);
        assert_eq!(nice_ceil(0.7), 1.0);
        assert_eq!(nice_ceil(1.2), 1.5);
        assert_eq!(nice_ceil(2.4), 3.0);
        assert_eq!(nice_ceil(4.0), 5.0);
        assert_eq!(nice_ceil(6.0), 10.0);
        assert_eq!(nice_ceil(1200.0), 1500.0);
    }

    #[test]
    fn auto_scale_respects_floor() {
        let s = vec![Series {
            label: String::new(),
            color: BLUE,
            values: vec![Some(10.0), None],
            fill: true,
        }];
        assert_eq!(upper_bound(&s, Scale::Auto { floor: 1024.0 }), 1500.0);
        assert_eq!(upper_bound(&s, Scale::Fixed(100.0)), 100.0);
    }
}

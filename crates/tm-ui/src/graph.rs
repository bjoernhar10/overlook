//! Time-series history graphs and sparklines drawn with Cairo.
//!
//! All surface, grid, axis, and series colors come from `theme::current_palette()`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::cairo::{Context, FontSlant, FontWeight};
use gtk::prelude::*;

use crate::theme;

pub type Rgb = (f64, f64, f64);

pub const fn rgb(hex: u32) -> Rgb {
    (
        ((hex >> 16) & 0xff) as f64 / 255.0,
        ((hex >> 8) & 0xff) as f64 / 255.0,
        (hex & 0xff) as f64 / 255.0,
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scale {
    /// Fixed upper bound, e.g. 100%.
    Fixed(f64),
    /// Decimal auto-scale based on data maximum, at least `floor`.
    Auto { floor: f64 },
    /// Binary (IEC) auto-scale for byte quantities such as VRAM without total.
    AutoBinary { floor: f64 },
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
    pub capacity: usize,
    pub x_labels: (&'static str, &'static str),
}

impl Default for GraphSpec {
    fn default() -> Self {
        Self {
            series: Vec::new(),
            scale: Scale::Fixed(100.0),
            y_label: |v| crate::format::decimal(v, 0),
            capacity: 60,
            x_labels: ("60 s ago", "30 s ago"),
        }
    }
}

pub type SharedSpec = Rc<RefCell<GraphSpec>>;

/// DrawingArea for a full history graph.
pub fn graph_area(spec: SharedSpec, height: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_height(height);
    area.set_hexpand(true);
    let hover: Rc<Cell<Option<(f64, f64)>>> = Rc::new(Cell::new(None));
    let motion = gtk::EventControllerMotion::new();
    {
        let hover = hover.clone();
        let a = area.clone();
        motion.connect_motion(move |_, x, y| {
            hover.set(Some((x, y)));
            a.queue_draw();
        });
    }
    {
        let hover = hover.clone();
        let a = area.clone();
        motion.connect_leave(move |_| {
            hover.set(None);
            a.queue_draw();
        });
    }
    area.add_controller(motion);
    area.set_draw_func(move |_, cr, w, h| {
        draw_graph_hover(cr, f64::from(w), f64::from(h), &spec.borrow(), hover.get());
    });
    area
}

/// Compact axis-free sparkline for the device sidebar and mini view.
#[allow(clippy::type_complexity)]
pub fn sparkline(values: Rc<RefCell<(Vec<Option<f64>>, Rgb, Scale, usize)>>) -> gtk::DrawingArea {
    sparkline_with_opacity(values, Rc::new(Cell::new(1.0)))
}

/// Sparkline whose line opacity can be changed (sidebar: 70 %, selected 100 %).
#[allow(clippy::type_complexity)]
pub fn sparkline_with_opacity(
    values: Rc<RefCell<(Vec<Option<f64>>, Rgb, Scale, usize)>>,
    opacity: Rc<Cell<f64>>,
) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(72);
    area.set_content_height(24);
    area.set_draw_func(move |_, cr, w, h| {
        let v = values.borrow();
        let alpha = opacity.get();
        let _ = cr.save();
        // Fewer than 3 samples: draw nothing instead of a dot or dash.
        if v.0.iter().filter(|x| x.is_some()).count() >= 3 {
            cr.push_group();
            draw_spark(cr, f64::from(w), f64::from(h), &v.0, v.1, v.2, v.3);
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(alpha);
        } else {
            draw_now_edge(
                cr,
                f64::from(w),
                0.0,
                f64::from(h),
                theme::current_palette(),
            );
        }
        let _ = cr.restore();
    });
    area
}

fn nice_ceil(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 {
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

fn nice_ceil_binary(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 {
        return 1024.0;
    }
    let mut unit = 1024.0;
    while v > unit * 1024.0 {
        unit *= 1024.0;
    }
    let n = v / unit;
    let nice = if n <= 1.0 {
        1.0
    } else if n <= 2.0 {
        2.0
    } else if n <= 4.0 {
        4.0
    } else if n <= 8.0 {
        8.0
    } else if n <= 16.0 {
        16.0
    } else if n <= 32.0 {
        32.0
    } else if n <= 64.0 {
        64.0
    } else if n <= 128.0 {
        128.0
    } else if n <= 256.0 {
        256.0
    } else if n <= 512.0 {
        512.0
    } else {
        1024.0
    };
    nice * unit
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
        Scale::AutoBinary { floor } => {
            let max = series
                .iter()
                .flat_map(|s| s.values.iter().flatten().copied())
                .fold(0.0_f64, f64::max);
            nice_ceil_binary((max * 1.1).max(floor))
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

/// X-position of a sample; the newest sample sits on the right edge.
fn x_of(index_from_end: usize, capacity: usize, left: f64, width: f64) -> f64 {
    let steps = (capacity.max(2) - 1) as f64;
    left + width - (index_from_end as f64) * width / steps
}

fn trace(values: &[Option<f64>]) -> Vec<(usize, usize)> {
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
    segments
}

#[allow(clippy::too_many_arguments)]
fn point(
    values_len: usize,
    capacity: usize,
    i: usize,
    v: f64,
    left: f64,
    top: f64,
    w: f64,
    h: f64,
    max: f64,
) -> (f64, f64) {
    let from_end = values_len - 1 - i;
    let x = x_of(from_end, capacity, left, w);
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
    capacity: usize,
    left: f64,
    top: f64,
    w: f64,
    h: f64,
    max: f64,
    fill_alpha: f64,
    line: f64,
    end_dot: bool,
) {
    let n = s.values.len();
    if n == 0 {
        return;
    }
    // Time-based windows can hold more samples than the nominal slot count
    // (e.g. after lowering the update interval); fit them instead of clipping.
    let capacity = capacity.max(n);
    let mut last_pt = None;
    for (a, b) in trace(&s.values) {
        let pts: Vec<(f64, f64)> = (a..b)
            .map(|i| {
                let v = s.values[i].unwrap_or(0.0);
                point(n, capacity, i, v, left, top, w, h, max)
            })
            .collect();
        if let Some(&p) = pts.last() {
            if b == n {
                last_pt = Some(p);
            }
        }
        if pts.len() == 1 {
            let (x, y) = pts[0];
            cr.set_source_rgb(s.color.0, s.color.1, s.color.2);
            cr.arc(x, y, line * 1.4, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            continue;
        }
        if s.fill && fill_alpha > 0.0 {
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
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        let _ = cr.stroke();
    }
    if end_dot {
        if let Some((x, y)) = last_pt {
            cr.set_source_rgb(s.color.0, s.color.1, s.color.2);
            // 2 px endpoint with a 1 px ring in the card color.
            let x = (x - 2.0).max(left + 2.0);
            let panel = theme::current_palette().panel_rgb;
            cr.set_source_rgb(panel.0, panel.1, panel.2);
            cr.arc(x, y, 3.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            cr.set_source_rgb(s.color.0, s.color.1, s.color.2);
            cr.arc(x, y, 2.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
    }
}

fn text_width(cr: &Context, s: &str) -> f64 {
    cr.select_font_face("Inter", FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(11.0);
    cr.text_extents(s)
        .map(|e| (e.x_bearing() + e.width()).max(e.x_advance()))
        .unwrap_or(0.0)
}

fn text(cr: &Context, s: &str, x: f64, y: f64, right_align: bool) {
    let w = text_width(cr, s);
    let x = if right_align { x - w } else { x };
    cr.move_to(x, y);
    let _ = cr.show_text(s);
}

fn hex_rgb(s: &str) -> Rgb {
    let v = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0);
    rgb(v)
}

fn window_seconds(start_label: &str) -> f64 {
    let mut parts = start_label.split_whitespace();
    let n: f64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(60.0);
    match parts.next() {
        Some(u) if u.starts_with("min") => n * 60.0,
        _ => n,
    }
}

fn ago_text(secs: f64) -> String {
    let s = secs.round() as i64;
    if s <= 0 {
        "Now".to_owned()
    } else if s < 60 {
        format!("{s} s ago")
    } else if s % 60 == 0 {
        format!("{} min ago", s / 60)
    } else {
        format!("{} min {} s ago", s / 60, s % 60)
    }
}

pub fn draw_graph_hover(cr: &Context, w: f64, h: f64, spec: &GraphSpec, hover: Option<(f64, f64)>) {
    let pal = theme::current_palette();
    let max = upper_bound(&spec.series, spec.scale);
    let intervals = if h < 120.0 { 2 } else { 4 };
    let labels: Vec<String> = (0..=intervals)
        .map(|i| {
            let frac = f64::from(i) / f64::from(intervals);
            let value = max * (1.0 - frac);
            if i == intervals && max > 0.0 {
                let upper = (spec.y_label)(max);
                if let Some((_, unit)) = upper.split_once(' ') {
                    return format!("0 {unit}");
                }
            }
            (spec.y_label)(value)
        })
        .collect();
    let label_width = labels
        .iter()
        .map(|s| text_width(cr, s))
        .fold(0.0_f64, f64::max);
    let left = ((label_width + 8.0) / 4.0).ceil().max(14.0) * 4.0;
    let right = 4.0;
    let top = 8.0;
    let bottom = 28.0;
    let pw = (w - left - right).max(10.0);
    let ph = (h - top - bottom).max(10.0);

    let _ = cr.save();
    cr.rectangle(left, top, pw, ph);
    cr.clip();

    // Subtle instrument grid from theme tokens.
    cr.set_line_width(1.0);
    cr.set_source_rgba(
        pal.grid_rgba.0,
        pal.grid_rgba.1,
        pal.grid_rgba.2,
        pal.grid_rgba.3,
    );
    for i in 0..=intervals {
        let y = (top + ph * f64::from(i) / f64::from(intervals)).floor() + 0.5;
        cr.move_to(left, y);
        cr.line_to(left + pw, y);
    }
    let _ = cr.stroke();

    let empty = spec
        .series
        .iter()
        .all(|s| s.values.iter().all(Option::is_none));
    if false {
        cr.select_font_face("Inter", FontSlant::Normal, FontWeight::Normal);
        cr.set_font_size(12.0);
        let label = "No data for this metric";
        let tw = cr.text_extents(label).map(|e| e.width()).unwrap_or(0.0);
        cr.set_source_rgb(pal.panel_rgb.0, pal.panel_rgb.1, pal.panel_rgb.2);
        cr.rectangle(
            left + pw / 2.0 - tw / 2.0 - 8.0,
            top + ph / 2.0 - 12.0,
            tw + 16.0,
            24.0,
        );
        let _ = cr.fill();
        cr.set_source_rgb(pal.axis_rgb.0, pal.axis_rgb.1, pal.axis_rgb.2);
        cr.move_to(left + pw / 2.0 - tw / 2.0, top + ph / 2.0 + 4.0);
        let _ = cr.show_text(label);
    }

    for s in &spec.series {
        draw_series(
            cr,
            s,
            spec.capacity,
            left,
            top + 2.0,
            pw,
            ph - 4.0,
            max,
            if s.fill { 0.12 } else { 0.0 },
            1.5,
            true,
        );
    }
    let _ = cr.restore();

    if empty {
        cr.select_font_face("Inter", FontSlant::Normal, FontWeight::Normal);
        cr.set_font_size(12.0);
        let label = "Not reported by driver";
        cr.set_source_rgb(pal.axis_rgb.0, pal.axis_rgb.1, pal.axis_rgb.2);
        text(cr, label, left + pw - 6.0, top + ph - 8.0, true);
    }

    // Signature "Now" edge: 1 px hairline at the right plot edge.
    draw_now_edge(cr, left + pw, top, ph, pal);

    if let Some((hx, hy)) = hover {
        draw_hover(cr, spec, hx, hy, left, top, pw, ph, max, pal);
    }

    // Axis labels
    cr.set_source_rgb(pal.axis_rgb.0, pal.axis_rgb.1, pal.axis_rgb.2);
    for (i, label) in labels.iter().enumerate() {
        let frac = i as f64 / f64::from(intervals);
        let y = top + ph * frac;
        text(cr, label, left - 8.0, y + 4.0, true);
    }
    let base = top + ph + 20.0;
    let (start_label, mid_label) = spec.x_labels;
    text(cr, start_label, left, base, false);
    let mw = text_width(cr, mid_label);
    text(cr, mid_label, left + pw / 2.0 - mw / 2.0, base, false);
    text(cr, "Now", left + pw, base, true);
}

#[allow(clippy::too_many_arguments)]
fn draw_hover(
    cr: &Context,
    spec: &GraphSpec,
    hx: f64,
    hy: f64,
    left: f64,
    top: f64,
    pw: f64,
    ph: f64,
    max: f64,
    pal: theme::Palette,
) {
    if hx < left || hx > left + pw || hy < top - 8.0 || hy > top + ph + 24.0 {
        return;
    }
    let n = spec
        .series
        .iter()
        .map(|s| s.values.len())
        .max()
        .unwrap_or(0);
    if n == 0 {
        return;
    }
    let capacity = spec.capacity.max(n);
    let steps = (capacity.max(2) - 1) as f64;
    let from_end = (((left + pw - hx) * steps / pw).round()).clamp(0.0, steps) as usize;
    if from_end >= n {
        return;
    }
    let idx = n - 1 - from_end;
    let x = x_of(from_end, capacity, left, pw);
    let (tr, tg, tb) = pal.text_rgb;
    cr.set_source_rgba(tr, tg, tb, 0.25);
    cr.set_line_width(1.0);
    let lx = x.floor() + 0.5;
    cr.move_to(lx, top);
    cr.line_to(lx, top + ph);
    let _ = cr.stroke();

    let secs = from_end as f64 * window_seconds(spec.x_labels.0) / steps;
    let time = ago_text(secs);
    let mut rows: Vec<(String, Rgb)> = Vec::new();
    for s in &spec.series {
        let v = s.values.get(idx).copied().flatten();
        let text = match v {
            Some(v) => (spec.y_label)(v),
            None => crate::format::NA.to_owned(),
        };
        let label = if s.label.is_empty() {
            text
        } else {
            format!("{}  {text}", s.label)
        };
        rows.push((label, s.color));
    }
    let _ = max;
    cr.select_font_face("Inter", FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(12.0);
    let dot = 12.0;
    let tw = rows
        .iter()
        .map(|(t, _)| text_width12(cr, t))
        .chain(std::iter::once(text_width12(cr, &time)))
        .fold(0.0_f64, f64::max);
    let bw = tw + dot + 16.0;
    let bh = 6.0 * 2.0 + 16.0 * (rows.len() as f64 + 1.0);
    let mut bx = hx + 12.0;
    if bx + bw > left + pw {
        bx = hx - 12.0 - bw;
    }
    bx = bx.max(2.0);
    let mut by = hy + 12.0;
    if by + bh > top + ph + 24.0 {
        by = hy - 12.0 - bh;
    }
    by = by.max(2.0);
    let surf = hex_rgb(pal.surface0);
    rounded_rect(cr, bx, by, bw, bh, 6.0);
    cr.set_source_rgb(surf.0, surf.1, surf.2);
    let _ = cr.fill_preserve();
    // border rgba string "rgba(r,g,b,a)"
    let (br, bg, bb, ba) = parse_rgba(pal.border_rgba);
    cr.set_source_rgba(br, bg, bb, ba);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    let muted = hex_rgb(pal.muted);
    cr.set_source_rgb(muted.0, muted.1, muted.2);
    cr.move_to(bx + 8.0, by + 6.0 + 12.0);
    let _ = cr.show_text(&time);
    let text = hex_rgb(pal.text);
    for (i, (label, color)) in rows.iter().enumerate() {
        let cy = by + 6.0 + 16.0 * (i as f64 + 1.0) + 12.0;
        cr.set_source_rgb(color.0, color.1, color.2);
        cr.arc(bx + 8.0 + 3.0, cy - 4.0, 3.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        cr.set_source_rgb(text.0, text.1, text.2);
        cr.move_to(bx + 8.0 + dot, cy);
        let _ = cr.show_text(label);
    }
}

fn text_width12(cr: &Context, s: &str) -> f64 {
    cr.select_font_face("Inter", FontSlant::Normal, FontWeight::Normal);
    cr.set_font_size(12.0);
    cr.text_extents(s)
        .map(|e| (e.x_bearing() + e.width()).max(e.x_advance()))
        .unwrap_or(0.0)
}

fn parse_rgba(s: &str) -> (f64, f64, f64, f64) {
    let inner = s
        .trim()
        .trim_start_matches("rgba(")
        .trim_start_matches("rgb(")
        .trim_end_matches(')');
    let p: Vec<f64> = inner
        .split(',')
        .filter_map(|v| v.trim().parse().ok())
        .collect();
    if p.len() >= 3 {
        (
            p[0] / 255.0,
            p[1] / 255.0,
            p[2] / 255.0,
            if p.len() > 3 { p[3] } else { 1.0 },
        )
    } else {
        (1.0, 1.0, 1.0, 0.08)
    }
}

fn draw_now_edge(cr: &Context, x: f64, top: f64, h: f64, pal: theme::Palette) {
    let (r, g, b) = pal.text_rgb;
    cr.set_source_rgba(r, g, b, 0.14);
    cr.set_line_width(1.0);
    let x = x.floor() - 0.5;
    cr.move_to(x, top);
    cr.line_to(x, top + h);
    let _ = cr.stroke();
}

/// Clips per-core mini graphs to their small rounded corners.
pub fn clip_core(cr: &Context, w: f64, h: f64) {
    let radius = f64::from(theme::RADIUS_SMALL)
        .min(w / 2.0)
        .min(h / 2.0)
        .max(0.0);
    rounded_rect(cr, 0.0, 0.0, w, h, radius);
    cr.clip();
}

pub fn draw_spark(
    cr: &Context,
    w: f64,
    h: f64,
    values: &[Option<f64>],
    color: Rgb,
    scale: Scale,
    capacity: usize,
) {
    let series = [Series {
        label: String::new(),
        color,
        values: values.to_vec(),
        fill: true,
    }];
    let max = upper_bound(&series, scale);
    let pad = 2.0;
    draw_series(
        cr,
        &series[0],
        capacity,
        0.0,
        pad,
        w,
        h - pad * 2.0,
        max,
        0.10,
        1.25,
        false,
    );
    // Sparklines share the Now edge with the main graphs.
    draw_now_edge(cr, w, 0.0, h, theme::current_palette());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nice_ceil_rounds_up() {
        assert_eq!(nice_ceil(0.0), 1.0);
        assert_eq!(nice_ceil(12.0), 15.0);
        assert_eq!(nice_ceil(31.0), 50.0);
        assert_eq!(nice_ceil(99.0), 100.0);
    }

    #[test]
    fn auto_scale_respects_floor_and_binary_steps() {
        let s = vec![Series {
            label: "vram".into(),
            color: rgb(0xb4befe),
            values: vec![Some(3.0 * 1024.0 * 1024.0 * 1024.0)],
            fill: true,
        }];
        let b = upper_bound(
            &s,
            Scale::AutoBinary {
                floor: 1024.0 * 1024.0 * 1024.0,
            },
        );
        assert_eq!(b, 4.0 * 1024.0 * 1024.0 * 1024.0);
    }
}

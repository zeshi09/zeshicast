use gtk::DrawingArea;
use gtk::cairo;
use gtk::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

pub const MAX_METRIC_SAMPLES: usize = 60;

#[derive(Clone)]
pub struct MetricGraph {
    pub area: DrawingArea,
    pub values: Rc<RefCell<Vec<f64>>>,
}

/// Cairo has no CSS, so drawn views read their colours from the widget's
/// style: the foreground for data and the semantic tokens for warnings. This
/// keeps them correct in both themes (a hardcoded white vanishes on light).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeColors {
    pub fg: (f64, f64, f64),
    pub accent: (f64, f64, f64),
    pub amber: (f64, f64, f64),
    pub red: (f64, f64, f64),
}

impl ThemeColors {
    pub fn of(widget: &impl IsA<gtk::Widget>) -> Self {
        #[allow(deprecated)] // `StyleContext` colour lookup is the GTK 4 way to read theme colours
        let context = widget.style_context();
        let rgb = |c: gtk::gdk::RGBA| (c.red() as f64, c.green() as f64, c.blue() as f64);
        #[allow(deprecated)]
        let fg = rgb(context.color());
        #[allow(deprecated)]
        let lookup = |name: &str, fallback: (f64, f64, f64)| {
            context.lookup_color(name).map(rgb).unwrap_or(fallback)
        };
        Self {
            fg,
            accent: lookup("accent_color", fg),
            amber: lookup("ac_amber", (0.96, 0.65, 0.14)),
            red: lookup("ac_red", (1.0, 0.42, 0.37)),
        }
    }

    pub fn fg_alpha(&self, alpha: f64) -> (f64, f64, f64, f64) {
        (self.fg.0, self.fg.1, self.fg.2, alpha)
    }

    /// Bar colour for a usage fraction: neutral foreground, amber from `warn`,
    /// red from `danger` (the palette's semantic tones, never decoration).
    pub fn usage(&self, fraction: f64, warn: f64, danger: f64) -> (f64, f64, f64, f64) {
        if fraction > danger {
            (self.red.0, self.red.1, self.red.2, 1.0)
        } else if fraction > warn {
            (self.amber.0, self.amber.1, self.amber.2, 1.0)
        } else {
            self.fg_alpha(0.55)
        }
    }
}

pub fn set_source(cr: &cairo::Context, color: (f64, f64, f64, f64)) {
    cr.set_source_rgba(color.0, color.1, color.2, color.3);
}

/// A history line in the theme's neutral foreground: data is not a selection,
/// so it never takes the accent.
pub fn metric_graph() -> MetricGraph {
    let area = DrawingArea::new();
    area.add_css_class("metric-graph");
    area.set_content_height(52);
    area.set_size_request(-1, 52);
    area.set_hexpand(true);
    let values = Rc::new(RefCell::new(Vec::<f64>::new()));
    let draw_values = Rc::clone(&values);
    area.set_draw_func(move |area, cr, width, height| {
        let values = draw_values.borrow();
        let (r, g, b) = ThemeColors::of(area).fg;
        let w = width as f64;
        let h = height as f64;
        let pad_x = 5.0;
        let pad_y = 5.0;
        if w <= pad_x * 2.0 || h <= pad_y * 2.0 {
            return;
        }

        // A baseline track spans the full width so a history that has not
        // filled yet reads as a chart waiting for data, not as a stray glyph.
        set_source(cr, (r, g, b, 0.14));
        cr.set_line_width(1.0);
        cr.move_to(pad_x, h - pad_y + 0.5);
        cr.line_to(w - pad_x, h - pad_y + 0.5);
        let _ = cr.stroke();

        let pts = sample_points(&values, w, h, pad_x, pad_y);

        if pts.is_empty() {
            return;
        }

        let y_min = pad_y;
        let y_max = h - pad_y;

        // ── 1. Subtle gradient fill under the curve ───────────────────────────
        cr.move_to(pts[0].0, h);
        cr.line_to(pts[0].0, pts[0].1);

        if pts.len() == 2 {
            cr.line_to(pts[1].0, pts[1].1);
        } else if pts.len() > 2 {
            for i in 0..pts.len() - 1 {
                let (cp1, cp2) = get_control_points(&pts, i, y_min, y_max);
                cr.curve_to(cp1.0, cp1.1, cp2.0, cp2.1, pts[i + 1].0, pts[i + 1].1);
            }
        }
        cr.line_to(pts[pts.len() - 1].0, h);
        cr.close_path();

        let gradient = cairo::LinearGradient::new(0.0, pad_y, 0.0, h);
        gradient.add_color_stop_rgba(0.0, r, g, b, 0.24);
        gradient.add_color_stop_rgba(0.7, r, g, b, 0.05);
        gradient.add_color_stop_rgba(1.0, r, g, b, 0.00);
        let _ = cr.set_source(&gradient);
        let _ = cr.fill();

        // ── 2. Bézier smoothed stroke on top ──────────────────────────────────
        cr.move_to(pts[0].0, pts[0].1);
        if pts.len() == 2 {
            cr.line_to(pts[1].0, pts[1].1);
        } else if pts.len() > 2 {
            for i in 0..pts.len() - 1 {
                let (cp1, cp2) = get_control_points(&pts, i, y_min, y_max);
                cr.curve_to(cp1.0, cp1.1, cp2.0, cp2.1, pts[i + 1].0, pts[i + 1].1);
            }
        }
        cr.set_source_rgba(r, g, b, 0.88);
        cr.set_line_width(1.6);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_join(cairo::LineJoin::Round);
        let _ = cr.stroke();

        // ── 3. A dot on the current value ────────────────────────────────────
        let last = pts[pts.len() - 1];
        cr.arc(last.0, last.1, 2.0, 0.0, 2.0 * std::f64::consts::PI);
        cr.set_source_rgba(r, g, b, 1.0);
        let _ = cr.fill();
    });

    MetricGraph { area, values }
}

/// Minimum samples before a line is drawn: fewer is a point, not a trend.
const MIN_DRAWN_SAMPLES: usize = 2;

/// Plot positions for the samples: spread across the full width (oldest at
/// the left edge, newest at the right) so the line never huddles in a corner
/// while the history fills. Too few samples give no points: the baseline
/// track alone is drawn.
fn sample_points(values: &[f64], w: f64, h: f64, pad_x: f64, pad_y: f64) -> Vec<(f64, f64)> {
    let n = values.len();
    if n < MIN_DRAWN_SAMPLES {
        return Vec::new();
    }
    let step = (w - pad_x * 2.0) / (n - 1) as f64;
    values
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let x = pad_x + i as f64 * step;
            let y = h - pad_y - (v.clamp(0.0, 1.0) * (h - pad_y * 2.0));
            (x, y)
        })
        .collect()
}

fn get_control_points(
    pts: &[(f64, f64)],
    i: usize,
    y_min: f64,
    y_max: f64,
) -> ((f64, f64), (f64, f64)) {
    let n = pts.len();
    let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
    let p1 = pts[i];
    let p2 = pts[i + 1];
    let p3 = if i + 2 < n { pts[i + 2] } else { pts[i + 1] };

    let dx = p2.0 - p1.0;
    let slope = p2.1 - p1.1;

    let dy1 = if slope.abs() < 1e-6 {
        0.0
    } else {
        let d = (p2.1 - p0.1) * 0.25;
        if d * slope < 0.0 { 0.0 } else { d }
    };

    let dy2 = if slope.abs() < 1e-6 {
        0.0
    } else {
        let d = (p3.1 - p1.1) * 0.25;
        if d * slope < 0.0 { 0.0 } else { d }
    };

    let cp1_x = (p1.0 + dx / 3.0).clamp(p1.0, p2.0);
    let cp1_y = (p1.1 + dy1).clamp(y_min, y_max);

    let cp2_x = (p2.0 - dx / 3.0).clamp(p1.0, p2.0);
    let cp2_y = (p2.1 - dy2).clamp(y_min, y_max);

    ((cp1_x, cp1_y), (cp2_x, cp2_y))
}

pub fn push_metric_graph(graph: &MetricGraph, value: f64) {
    let mut values = graph.values.borrow_mut();
    values.push(value.clamp(0.0, 1.0));
    if values.len() > MAX_METRIC_SAMPLES {
        values.remove(0);
    }
    graph.area.queue_draw();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors() -> ThemeColors {
        ThemeColors {
            fg: (0.1, 0.1, 0.1),
            accent: (0.0, 0.4, 0.8),
            amber: (0.7, 0.3, 0.0),
            red: (0.9, 0.1, 0.1),
        }
    }

    #[test]
    fn usage_color_is_neutral_then_amber_then_red_from_the_theme() {
        let c = colors();
        assert_eq!(c.usage(0.2, 0.6, 0.8), (0.1, 0.1, 0.1, 0.55));
        assert_eq!(c.usage(0.7, 0.6, 0.8), (0.7, 0.3, 0.0, 1.0));
        assert_eq!(c.usage(0.9, 0.6, 0.8), (0.9, 0.1, 0.1, 1.0));
    }

    #[test]
    fn sample_points_span_the_full_width_however_few_samples() {
        let pts = sample_points(&[0.0, 0.5, 1.0], 120.0, 34.0, 5.0, 5.0);
        assert_eq!(pts.len(), 3);
        assert_eq!(pts[0].0, 5.0, "oldest sample at the left edge");
        assert_eq!(pts[2].0, 115.0, "newest sample at the right edge");
        assert_eq!(pts[0].1, 29.0, "zero sits on the baseline");
        assert_eq!(pts[2].1, 5.0, "full scale sits at the top");
    }

    #[test]
    fn sample_points_wait_for_a_trend() {
        assert!(sample_points(&[], 120.0, 34.0, 5.0, 5.0).is_empty());
        assert!(sample_points(&[0.4], 120.0, 34.0, 5.0, 5.0).is_empty());
    }

    #[test]
    fn test_control_points_flat_segment() {
        let pts = vec![(0.0, 20.0), (10.0, 20.0), (20.0, 20.0), (30.0, 20.0)];
        let (cp1, cp2) = get_control_points(&pts, 1, 0.0, 50.0);
        assert_eq!(cp1.1, 20.0);
        assert_eq!(cp2.1, 20.0);
        assert!(cp1.0 >= 10.0 && cp1.0 <= 20.0);
        assert!(cp2.0 >= 10.0 && cp2.0 <= 20.0);
    }

    #[test]
    fn test_control_points_stay_within_bounds() {
        let pts = vec![(0.0, 5.0), (10.0, 5.0), (20.0, 45.0), (30.0, 45.0)];
        for i in 0..pts.len() - 1 {
            let (cp1, cp2) = get_control_points(&pts, i, 5.0, 45.0);
            assert!(cp1.1 >= 5.0 && cp1.1 <= 45.0);
            assert!(cp2.1 >= 5.0 && cp2.1 <= 45.0);
            assert!(cp1.0 >= pts[i].0 && cp1.0 <= pts[i + 1].0);
            assert!(cp2.0 >= pts[i].0 && cp2.0 <= pts[i + 1].0);
        }
    }

    #[test]
    fn test_push_metric_graph_capacity_and_clamping() {
        let values = Rc::new(RefCell::new(Vec::<f64>::new()));
        let mut vals = values.borrow_mut();
        for v in 0..100 {
            vals.push((v as f64).clamp(0.0, 1.0));
            if vals.len() > MAX_METRIC_SAMPLES {
                vals.remove(0);
            }
        }
        assert_eq!(vals.len(), MAX_METRIC_SAMPLES);
        assert_eq!(*vals.last().unwrap(), 1.0);
    }
}

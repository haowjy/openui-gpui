//! [`ScatterChart`]: named datasets of `(x, y)` points, optionally sized by `z` (bubble chart).

use std::sync::Arc;

use gpui::{
    AnyElement, App, ElementId, Entity, Hsla, InteractiveElement as _, IntoElement as _, MouseMoveEvent,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, canvas, div,
    prelude::FluentBuilder as _, px, relative,
};

use crate::{
    ChartState, Ink, TooltipRow,
    axes::{Axis, Frame, XTickWidth, format_tooltip_value, format_value},
    child_id, clamp_height, empty_chart, floating_tooltip, legend, series_color,
};

const DEFAULT_HEIGHT: f32 = 260.;
/// Maximum pixel distance for snapping hover to the nearest scatter point.
const HIT_RADIUS: f32 = 28.;

/// One `(x, y)` point in a [`ScatterChart`], with an optional bubble size `z`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScatterPoint {
    pub x: f64,
    pub y: f64,
    pub z: Option<f64>,
}

impl ScatterPoint {
    /// Creates an `(x, y)` point without bubble sizing.
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y, z: None }
    }

    /// Creates an `(x, y)` point sized by `z` (area proportional to `z`).
    pub fn with_size(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z: Some(z) }
    }
}

/// One named dataset of points in a [`ScatterChart`].
#[derive(Clone, Debug, PartialEq)]
pub struct ScatterSeries {
    pub name: SharedString,
    pub points: Vec<ScatterPoint>,
}

impl ScatterSeries {
    /// Creates a named scatter dataset.
    pub fn new(name: impl Into<SharedString>, points: Vec<ScatterPoint>) -> Self {
        Self { name: name.into(), points }
    }
}

/// A multi-dataset scatter / bubble chart with non-zero nice domains, nearest-point hover snap,
/// and clickable legend.
pub struct ScatterChart {
    datasets: Vec<ScatterSeries>,
    x_label: Option<SharedString>,
    y_label: Option<SharedString>,
    height: f32,
}

impl ScatterChart {
    /// Creates a new scatter chart from named `datasets`.
    pub fn new(datasets: Vec<ScatterSeries>) -> Self {
        Self { datasets, x_label: None, y_label: None, height: DEFAULT_HEIGHT }
    }

    /// Sets the x-axis title (also used as the X row label in hover tooltips).
    pub fn x_label(mut self, label: impl Into<SharedString>) -> Self {
        self.x_label = Some(label.into());
        self
    }

    /// Sets the y-axis title (also used as the Y row label in hover tooltips).
    pub fn y_label(mut self, label: impl Into<SharedString>) -> Self {
        self.y_label = Some(label.into());
        self
    }

    /// Sets the plot height in pixels (clamped to `100..=800`).
    pub fn height(mut self, height: f32) -> Self {
        self.height = clamp_height(height, DEFAULT_HEIGHT);
        self
    }

    /// Renders the scatter chart using caller-owned interactive `state`.
    pub fn render(self, id: impl Into<ElementId>, state: &Entity<ChartState>, cx: &App) -> AnyElement {
        let any_points = self.datasets.iter().any(|s| !s.points.is_empty());
        if !any_points {
            return empty_chart(cx);
        }
        let base_id = Arc::new(id.into());
        let (hidden, hovered_ds, hovered_pt, bounds_cell) = {
            let s = state.read(cx);
            (s.hidden().clone(), s.hovered(), s.hovered_sub(), s.bounds())
        };

        let visible_points = self
            .datasets
            .iter()
            .enumerate()
            .filter(|(s, _)| !hidden.contains(s))
            .flat_map(|(_, set)| set.points.iter());

        let (x, y) = scatter_domains(visible_points.clone().map(|p| (p.x, p.y)));
        let z_max = visible_points.filter_map(|p| p.z).fold(0f64, f64::max);
        let ink = Ink::of(cx);

        // Precompute normalised positions for hit-testing in the mouse-move handler.
        let (x_ref, y_ref) = (&x, &y);
        let hit_points: Vec<(usize, usize, f32, f32)> = self
            .datasets
            .iter()
            .enumerate()
            .filter(|(s, _)| !hidden.contains(s))
            .flat_map(|(s, set)| {
                set.points.iter().enumerate().map(move |(i, pt)| (s, i, x_ref.frac(pt.x), 1. - y_ref.frac(pt.y)))
            })
            .collect();

        let dots: Vec<AnyElement> = self
            .datasets
            .iter()
            .enumerate()
            .filter(|(s, _)| !hidden.contains(s))
            .flat_map(|(s, set)| set.points.iter().enumerate().map(move |(i, p)| (s, i, *p)))
            .map(|(s, i, pt)| {
                let color: Hsla = series_color(s, cx);
                let is_hovered = hovered_ds == Some(s) && hovered_pt == Some(i);
                let other_series = hovered_ds.is_some_and(|hs| hs != s);
                // Area, not radius, follows z.
                let base_d = match pt.z {
                    Some(z) if z_max > 0. => 6. + 14. * (z.max(0.) / z_max).sqrt() as f32,
                    _ => 9.,
                };
                let d = if is_hovered { base_d + 4. } else { base_d };
                let alpha = if is_hovered {
                    1.0
                } else if other_series {
                    0.3
                } else {
                    0.85
                };
                div()
                    .absolute()
                    .left(relative(x.frac(pt.x)))
                    .top(relative(1. - y.frac(pt.y)))
                    .ml(px(-d / 2.))
                    .mt(px(-d / 2.))
                    .size(px(d))
                    .rounded_full()
                    .bg(color.opacity(alpha))
                    .when(is_hovered, |d| d.border_2().border_color(ink.surface).shadow_sm())
                    .when(!is_hovered && pt.z.is_some(), |d| d.border_1().border_color(ink.surface))
                    .into_any_element()
            })
            .collect();

        let tooltip_el = hovered_ds.and_then(|s| {
            if hidden.contains(&s) {
                return None;
            }
            let i = hovered_pt?;
            let set = self.datasets.get(s)?;
            let pt = *set.points.get(i)?;
            let fx = x.frac(pt.x);
            let fy = 1. - y.frac(pt.y);
            let color = series_color(s, cx);
            let rows = scatter_tooltip_rows(pt.x, pt.y, pt.z, self.x_label.as_deref(), self.y_label.as_deref());
            let mut header_rows = vec![TooltipRow { color: Some(color), label: set.name.clone(), value: "".into() }];
            header_rows.extend(rows);
            let card = floating_tooltip(None, header_rows, ink);
            let wrapper = div()
                .absolute()
                .when(fx < 0.6, |d| d.left(relative(fx)).ml(px(14.)))
                .when(fx >= 0.6, |d| d.right(relative(1. - fx)).mr(px(14.)))
                .when(fy > 0.35, |d| d.bottom(relative(1. - fy)).mb(px(8.)))
                .when(fy <= 0.35, |d| d.top(relative(fy)).mt(px(12.)))
                .child(card);
            Some(wrapper.into_any_element())
        });

        let bounds_for_paint = bounds_cell.clone();
        let tracker = canvas(
            |_, _, _| (),
            move |bounds, (), _, _| {
                bounds_for_paint.set(Some(bounds));
            },
        )
        .absolute()
        .size_full();

        let state_move = state.clone();
        let state_leave = state.clone();
        let plot_overlay = div()
            .id(child_id(&base_id, "plot"))
            .absolute()
            .size_full()
            .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
                let Some(bounds) = bounds_cell.get() else { return };
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                if w <= 0. || h <= 0. {
                    return;
                }
                let mx = f32::from(ev.position.x - bounds.origin.x);
                let my = f32::from(ev.position.y - bounds.origin.y);
                let mut best: Option<(usize, usize, f32)> = None;
                for &(s, i, fx, fy) in &hit_points {
                    let dist = (mx - fx * w).hypot(my - fy * h);
                    if dist <= HIT_RADIUS && best.is_none_or(|(_, _, bd)| dist < bd) {
                        best = Some((s, i, dist));
                    }
                }
                let (hs, hi) = match best {
                    Some((s, i, _)) => (Some(s), Some(i)),
                    None => (None, None),
                };
                state_move.update(cx, |st, cx| {
                    if st.set_hover(hs, hi) {
                        cx.notify();
                    }
                });
            })
            .on_hover(move |&hovered, _, cx| {
                if !hovered {
                    state_leave.update(cx, |st, cx| {
                        if st.set_hover(None, None) {
                            cx.notify();
                        }
                    });
                }
            })
            .child(tracker)
            .children(dots)
            .children(tooltip_el)
            .into_any_element();

        let legend_items: Vec<_> =
            self.datasets.iter().enumerate().map(|(s, set)| (set.name.clone(), series_color(s, cx))).collect();
        let legend_el = legend(&legend_items, state, &base_id, cx, ink);

        Frame {
            height: self.height,
            y_labels: true,
            x_ticks: x.ticks.iter().map(|t| (x.frac(*t), format_value(*t).into())).collect(),
            x_tick_width: XTickWidth::Fixed(64.),
            x_grid: true,
            y,
            x_title: self.x_label,
            y_title: self.y_label,
            legend: legend_el,
        }
        .render([plot_overlay], ink)
    }
}

/// Compute nice non-zero-clamped X and Y axes fitted to the actual `[min, max]` extent of `points`.
fn scatter_domains(points: impl Iterator<Item = (f64, f64)>) -> (Axis, Axis) {
    let (mut x_lo, mut x_hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut y_lo, mut y_hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for (x, y) in points {
        x_lo = x_lo.min(x);
        x_hi = x_hi.max(x);
        y_lo = y_lo.min(y);
        y_hi = y_hi.max(y);
    }
    (Axis::from_domain(x_lo, x_hi, 6), Axis::from_domain(y_lo, y_hi, 5))
}

/// Format a scatter point's tooltip rows using `x_label` and `y_label` when provided.
fn scatter_tooltip_rows(
    x: f64,
    y: f64,
    z: Option<f64>,
    x_label: Option<&str>,
    y_label: Option<&str>,
) -> Vec<TooltipRow> {
    let mut rows = vec![
        TooltipRow {
            color: None,
            label: x_label.filter(|s| !s.is_empty()).unwrap_or("X").to_string().into(),
            value: format_tooltip_value(x).into(),
        },
        TooltipRow {
            color: None,
            label: y_label.filter(|s| !s.is_empty()).unwrap_or("Y").to_string().into(),
            value: format_tooltip_value(y).into(),
        },
    ];
    if let Some(z) = z {
        rows.push(TooltipRow { color: None, label: "Size".into(), value: format_tooltip_value(z).into() });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scatter_domains_do_not_clamp_positive_ranges_to_zero() {
        let pts = [(200., 120.), (400., 135.), (600., 155.), (1200., 188.)];
        let (x, y) = scatter_domains(pts.into_iter());
        assert!(x.lo() >= 100., "expected x.lo() not clamped to 0, got {}", x.lo());
        assert!(x.lo() <= 200. && x.hi() >= 1200.);
        assert!(y.lo() >= 100., "expected y.lo() not clamped to 0, got {}", y.lo());
        assert!(y.lo() <= 120. && y.hi() >= 188.);
    }

    #[test]
    fn scatter_domains_pad_degenerate_single_value() {
        let pts = [(500., 100.)];
        let (x, y) = scatter_domains(pts.into_iter());
        assert!(x.lo() < 500. && x.hi() > 500., "x domain should pad around 500: {}..{}", x.lo(), x.hi());
        assert!(y.lo() < 100. && y.hi() > 100., "y domain should pad around 100: {}..{}", y.lo(), y.hi());
    }

    #[test]
    fn scatter_tooltip_uses_axis_labels_and_keeps_z() {
        let rows = scatter_tooltip_rows(1200., 85., Some(21.), Some("Requests/s"), Some("p95 (ms)"));
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].label.as_ref(), "Requests/s");
        assert_eq!(rows[0].value.as_ref(), "1,200");
        assert_eq!(rows[1].label.as_ref(), "p95 (ms)");
        assert_eq!(rows[1].value.as_ref(), "85");
        assert_eq!(rows[2].label.as_ref(), "Size");
        assert_eq!(rows[2].value.as_ref(), "21");
    }
}

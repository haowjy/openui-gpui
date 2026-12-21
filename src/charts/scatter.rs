//! [`ScatterChart`]: named datasets of `(x, y)` points, optionally sized by `z` (a bubble chart).

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, RenderOnce, SharedString,
    Size, Styled as _, Window, div, prelude::FluentBuilder as _, px, relative,
};

use super::{
    Anchor, Common, Ink, TipRow,
    axes::{Axis, Frame, TickWidth, format_tooltip_value, text_width},
    bars::AXIS_AND_LEGEND,
    finite, hover_layer, legend, series_color, setters, tooltip,
};

const DEFAULT_HEIGHT: f32 = 260.;
/// How far from a point, in pixels, the pointer still snaps to it.
const HIT_RADIUS: f32 = 28.;

/// One point of a [`ScatterChart`], with an optional bubble size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScatterPoint {
    x: f64,
    y: f64,
    z: Option<f64>,
}

impl ScatterPoint {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y, z: None }
    }

    /// Sizes the point by `z`: its area grows with `z` relative to the largest. `None` (or a
    /// non-finite number) leaves the default size.
    pub fn sized(mut self, z: impl Into<Option<f64>>) -> Self {
        self.z = finite(z.into());
        self
    }
}

/// One named dataset of a [`ScatterChart`]. Points whose `x` or `y` isn't finite are dropped.
#[derive(Clone, Debug, PartialEq)]
pub struct ScatterSeries {
    name: SharedString,
    points: Vec<ScatterPoint>,
}

impl ScatterSeries {
    pub fn new(name: impl Into<SharedString>, points: impl IntoIterator<Item = ScatterPoint>) -> Self {
        let points = points.into_iter().filter(|p| p.x.is_finite() && p.y.is_finite()).collect();
        Self { name: name.into(), points }
    }
}

/// Datasets of points on value axes fitted to the data (not stretched to zero). Hover snaps to
/// the nearest point.
#[derive(IntoElement)]
pub struct ScatterChart {
    common: Common,
    datasets: Vec<ScatterSeries>,
}

setters!(ScatterChart, [common], axes);

impl ScatterChart {
    #[track_caller]
    pub fn new(datasets: impl IntoIterator<Item = ScatterSeries>) -> Self {
        Self { common: Common::new(DEFAULT_HEIGHT), datasets: datasets.into_iter().collect() }
    }
}

/// A visible point at its fractions of the plot (`fy` from the top): dataset, index, fx, fy.
type Placed = (usize, usize, f32, f32);

impl RenderOnce for ScatterChart {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let has_points = self.datasets.iter().any(|s| !s.points.is_empty());
        let live = match self.common.state(has_points, self.common.height + AXIS_AND_LEGEND, window, cx) {
            Ok(live) => live,
            Err(placeholder) => return placeholder,
        };
        let Self { common, datasets } = self;
        let ink = Ink::of(cx);
        let visible = || datasets.iter().enumerate().filter(|(s, _)| live.shown(*s));
        let (x, y) = domains(visible().flat_map(|(_, set)| set.points.iter().map(|p| (p.x, p.y))));
        let z_max = visible().flat_map(|(_, set)| set.points.iter().filter_map(|p| p.z)).fold(0f64, f64::max);
        let placed: Vec<Placed> = visible()
            .flat_map(|(s, set)| set.points.iter().enumerate().map(move |(i, p)| (s, i, p)))
            .map(|(s, i, p)| (s, i, x.frac(p.x), 1. - y.frac(p.y)))
            .collect();
        let hovered = live.hovered.filter(|h| placed.iter().any(|(s, i, _, _)| (*s, *i) == *h));

        let dots: Vec<AnyElement> = placed
            .iter()
            .map(|&(s, i, fx, fy)| {
                let z = datasets[s].points[i].z;
                let is_hovered = hovered == Some((s, i));
                // Area, not radius, follows z.
                let d = match z {
                    Some(z) if z_max > 0. => 6. + 14. * (z.max(0.) / z_max).sqrt() as f32,
                    _ => 9.,
                } + if is_hovered { 4. } else { 0. };
                let alpha = match hovered {
                    _ if is_hovered => 1.,
                    Some((hs, _)) if hs != s => 0.3,
                    _ => 0.85,
                };
                div()
                    .absolute()
                    .left(relative(fx))
                    .top(relative(fy))
                    .ml(px(-d / 2.))
                    .mt(px(-d / 2.))
                    .size(px(d))
                    .rounded_full()
                    .bg(series_color(s, cx).opacity(alpha))
                    .when(is_hovered, |d| d.border_2().border_color(ink.surface).shadow_sm())
                    .when(!is_hovered && z.is_some(), |d| d.border_1().border_color(ink.surface))
                    .into_any_element()
            })
            .collect();
        let tip = hovered.and_then(|(s, i)| {
            let &(_, _, fx, fy) = placed.iter().find(|p| (p.0, p.1) == (s, i))?;
            let p = datasets[s].points[i];
            let mut rows =
                vec![TipRow { color: Some(series_color(s, cx)), label: datasets[s].name.clone(), value: "".into() }];
            rows.extend(point_rows(p, common.x_label.as_deref(), common.y_label.as_deref()));
            // Away from the plot's middle, so the box never sits on the point.
            let anchor = Anchor { x: relative(fx), y: relative(fy), right: fx < 0.5, down: fy < 0.5, gap: 12. };
            Some(tooltip(anchor, None, rows))
        });
        let hover = hover_layer(&live, move |p, size| nearest(p, size, &placed));

        let left: Vec<_> = y.labels().into_iter().map(|(at, t)| (1. - at, t)).collect();
        let frame = Frame {
            height: common.height,
            left_width: text_width(left.iter().map(|(_, t)| t.chars().count()).max().unwrap_or(0)),
            left,
            bottom: x.labels(),
            bottom_width: TickWidth::Fixed(64.),
            h_grid: y.grid().into_iter().map(|(at, zero)| (1. - at, zero)).collect(),
            v_grid: x.grid(),
            x_title: common.x_label,
            y_title: common.y_label,
            legend: legend(datasets.iter().map(|d| (d.name.clone(), None)), false, &live, cx).into_any_element(),
        };
        let plot: Vec<AnyElement> = dots.into_iter().chain([hover]).chain(tip).collect();
        div().id(common.id).w_full().child(frame.render(plot, ink)).into_any_element()
    }
}

/// The point nearest the pointer, within [`HIT_RADIUS`].
fn nearest(p: Point<Pixels>, size: Size<Pixels>, placed: &[Placed]) -> Option<(usize, usize)> {
    let (w, h) = (f32::from(size.width), f32::from(size.height));
    let (mx, my) = (f32::from(p.x), f32::from(p.y));
    placed
        .iter()
        .map(|&(s, i, fx, fy)| ((s, i), (mx - fx * w).hypot(my - fy * h)))
        .filter(|(_, d)| *d <= HIT_RADIUS)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(t, _)| t)
}

/// Value axes fitted to the points' extent.
fn domains(points: impl Iterator<Item = (f64, f64)>) -> (Axis, Axis) {
    let inf = f64::INFINITY;
    let (xl, xh, yl, yh) =
        points.fold((inf, -inf, inf, -inf), |(xl, xh, yl, yh), (x, y)| (xl.min(x), xh.max(x), yl.min(y), yh.max(y)));
    (Axis::from_domain(xl, xh, 6), Axis::from_domain(yl, yh, 5))
}

/// A point's tooltip rows, named by the axis titles when there are any.
fn point_rows(p: ScatterPoint, x_label: Option<&str>, y_label: Option<&str>) -> Vec<TipRow> {
    let row = |label: Option<&str>, fallback: &str, v: f64| TipRow {
        color: None,
        label: label.filter(|l| !l.is_empty()).unwrap_or(fallback).to_string().into(),
        value: format_tooltip_value(v).into(),
    };
    let mut rows = vec![row(x_label, "X", p.x), row(y_label, "Y", p.y)];
    rows.extend(p.z.map(|z| row(None, "Size", z)));
    rows
}

#[cfg(test)]
mod tests {
    use gpui::{point, size};

    use super::*;

    #[test]
    fn domains_fit_the_data_without_zero() {
        let (x, y) = domains([(200., 120.), (400., 135.), (1200., 188.)].into_iter());
        assert!(x.lo() >= 100. && x.lo() <= 200. && x.hi() >= 1200.);
        assert!(y.lo() >= 100. && y.lo() <= 120. && y.hi() >= 188.);
        let (x, _) = domains([(500., 100.)].into_iter());
        assert!(x.lo() < 500. && x.hi() > 500.);
    }

    #[test]
    fn tooltip_rows_use_the_axis_titles_and_keep_z() {
        let rows = point_rows(ScatterPoint::new(1200., 85.).sized(21.), Some("Requests/s"), Some("p95 (ms)"));
        let text: Vec<_> = rows.iter().map(|r| (r.label.as_ref(), r.value.as_ref())).collect();
        assert_eq!(text, vec![("Requests/s", "1,200"), ("p95 (ms)", "85"), ("Size", "21")]);
        assert_eq!(point_rows(ScatterPoint::new(1., 2.), None, Some(""))[1].label.as_ref(), "Y");
    }

    #[test]
    fn hover_snaps_to_the_nearest_point_within_reach() {
        let placed = [(0, 0, 0.25, 0.5), (1, 3, 0.3, 0.5)];
        let plot = size(px(400.), px(200.));
        assert_eq!(nearest(point(px(98.), px(100.)), plot, &placed), Some((0, 0)));
        assert_eq!(nearest(point(px(119.), px(100.)), plot, &placed), Some((1, 3)));
        assert_eq!(nearest(point(px(300.), px(10.)), plot, &placed), None);
    }

    #[test]
    fn points_without_a_finite_position_are_dropped() {
        let set =
            ScatterSeries::new("s", [ScatterPoint::new(f64::NAN, 1.), ScatterPoint::new(1., 2.).sized(f64::INFINITY)]);
        assert_eq!(set.points, vec![ScatterPoint::new(1., 2.)]);
    }
}

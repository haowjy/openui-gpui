//! [`LineChart`] and [`AreaChart`]: one internal point chart that strokes each series' curve and,
//! for areas, fills stacked bands under it. Curves are painted on a canvas; categories sit at band
//! centres, as bars do.

use std::collections::HashSet;

use gpui::{
    App, Bounds, InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder, Pixels, RenderOnce,
    SharedString, Styled as _, Window, div, linear_color_stop, linear_gradient, point, px, relative,
};

use super::{
    Anchor, Common, Ink, Series, Table,
    axes::{Axis, Frame, TickWidth, band_at, label_stride, text_width},
    bars::{AXIS_AND_LEGEND, MAX_X_LABELS},
    paint_active_dot, paint_dot, plot_canvas, series_color, setters, tooltip,
};

const DEFAULT_HEIGHT: f32 = 240.;

/// How a [`LineChart`] or [`AreaChart`] joins adjacent points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CurveKind {
    /// A monotone cubic (as d3's `curveMonotoneX`): smooth, and never overshooting a data point.
    #[default]
    Monotone,
    /// Straight segments.
    Linear,
    /// Steps at the midpoint between points.
    Step,
}

/// One curve per series over categories, broken where a value is missing.
#[derive(IntoElement)]
pub struct LineChart(PointChart);

/// Series stacked as filled bands, each on the running total of the ones before it (a negative
/// value lowers the stack, as in Recharts; bars stack by sign instead).
#[derive(IntoElement)]
pub struct AreaChart(PointChart);

struct PointChart {
    common: Common,
    table: Table,
    curve: CurveKind,
    area: bool,
}

macro_rules! point_chart {
    ($ty:ident, $area:expr) => {
        impl $ty {
            /// A point for each category label, one curve per series.
            #[track_caller]
            pub fn new(
                labels: impl IntoIterator<Item = impl Into<SharedString>>,
                series: impl IntoIterator<Item = Series>,
            ) -> Self {
                let common = Common::new(DEFAULT_HEIGHT);
                Self(PointChart { common, table: Table::new(labels, series), curve: CurveKind::default(), area: $area })
            }

            /// How adjacent points are joined (default [`CurveKind::Monotone`]).
            pub fn curve(mut self, curve: CurveKind) -> Self {
                self.0.curve = curve;
                self
            }
        }

        impl RenderOnce for $ty {
            fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
                self.0.render(window, cx)
            }
        }
    };
}
point_chart!(LineChart, false);
point_chart!(AreaChart, true);
setters!(LineChart, [0.common], axes);
setters!(AreaChart, [0.common], axes);

impl PointChart {
    fn render(self, window: &mut Window, cx: &mut App) -> gpui::AnyElement {
        let n = self.table.len();
        let live = match self.common.state(n > 0, self.common.height + AXIS_AND_LEGEND, window, cx) {
            Ok(live) => live,
            Err(placeholder) => return placeholder,
        };
        let Self { common, table, curve, area } = self;
        let ink = Ink::of(cx);
        let hovered = live.hovered.map(|(i, _)| i).filter(|i| *i < n);
        let stacks = stack_running(&table, n, &live.hidden, area);
        let y = Axis::from_zero(
            stacks.iter().flat_map(|(_, points)| points.iter().flatten().flat_map(|(a, b)| [*a, *b])),
            (common.height / 48.).floor().max(2.) as usize,
        );
        let traces: Vec<Trace> = stacks
            .iter()
            .map(|(s, points)| Trace {
                points: points.iter().map(|p| p.map(|(a, b)| (y.frac(a), y.frac(b)))).collect(),
                color: series_color(*s, cx),
                // An all-negative band fades toward the zero line above it, not below.
                negative: points.iter().flatten().all(|(a, b)| b <= a) && points.iter().flatten().any(|(a, b)| b < a),
            })
            .collect();

        let plot = plot_canvas(
            &live,
            move |p, size| band_at(f32::from(p.x), f32::from(size.width), n).map(|i| (i, 0)),
            move |bounds, window, _| paint_traces(&traces, n, curve, area, hovered, ink, bounds, window),
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let tip = hovered.and_then(|i| {
            let rows = table.tooltip_rows(i, &live, cx);
            let center = (i as f32 + 0.5) / n as f32;
            let right = center < 0.5;
            let anchor = Anchor { x: relative(center), y: px(0.).into(), right, down: true, gap: 12. };
            (!rows.is_empty()).then(|| tooltip(anchor, Some(table.label(i)), rows))
        });

        let stride = label_stride(n, MAX_X_LABELS);
        let left: Vec<_> =
            if table.has_values() { y.labels().into_iter().map(|(at, t)| (1. - at, t)).collect() } else { Vec::new() };
        let frame = Frame {
            height: common.height,
            left_width: text_width(left.iter().map(|(_, t)| t.chars().count()).max().unwrap_or(0)),
            left,
            bottom: (0..n).step_by(stride).map(|i| ((i as f32 + 0.5) / n as f32, table.label(i))).collect(),
            bottom_width: TickWidth::Band(stride as f32 / n as f32),
            h_grid: y.grid().into_iter().map(|(at, zero)| (1. - at, zero)).collect(),
            v_grid: Vec::new(),
            x_title: common.x_label,
            y_title: common.y_label,
            legend: table.legend(&live, cx),
        };
        div()
            .id(common.id)
            .w_full()
            .child(frame.render([plot.into_any_element()].into_iter().chain(tip), ink))
            .into_any_element()
    }
}

/// One series' `(base, top)` per category, `None` where it has no value.
type Band = Vec<Option<(f64, f64)>>;

/// Each visible series' `(base, top)` per category: from zero for lines, on the running total of
/// the series before it for areas. `None` where the series has no value.
fn stack_running(table: &Table, n: usize, hidden: &HashSet<usize>, area: bool) -> Vec<(usize, Band)> {
    let mut totals = vec![0f64; n];
    (0..table.series.len())
        .filter(|s| !hidden.contains(s))
        .map(|s| {
            let points = (0..n)
                .map(|i| {
                    let v = table.value(s, i)?;
                    let base = if area { totals[i] } else { 0. };
                    totals[i] += v;
                    Some((base, base + v))
                })
                .collect();
            (s, points)
        })
        .collect()
}

/// One series as drawn: per category the base and top of its band as fractions of the plot height
/// (0 at the bottom).
struct Trace {
    points: Vec<Option<(f32, f32)>>,
    color: gpui::Hsla,
    negative: bool,
}

/// The runs of consecutive present values, as index lists: a missing value breaks a curve.
fn runs<T>(points: &[Option<T>]) -> Vec<Vec<usize>> {
    let mut runs: Vec<Vec<usize>> = Vec::new();
    let mut open = false;
    for (i, p) in points.iter().enumerate() {
        match (p, open) {
            (Some(_), true) => runs.last_mut().expect("an open run").push(i),
            (Some(_), false) => runs.push(vec![i]),
            (None, _) => {}
        }
        open = p.is_some();
    }
    runs
}

#[allow(clippy::too_many_arguments)]
fn paint_traces(
    traces: &[Trace],
    n: usize,
    curve: CurveKind,
    area: bool,
    hovered: Option<usize>,
    ink: Ink,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let at = |i: usize, frac: f32| -> (f32, f32) {
        (
            f32::from(bounds.left()) + f32::from(bounds.size.width) * ((i as f32 + 0.5) / n as f32),
            f32::from(bounds.bottom()) - f32::from(bounds.size.height) * frac,
        )
    };
    if let Some(i) = hovered {
        let x = px(at(i, 0.).0);
        let mut line = PathBuilder::stroke(px(1.));
        line.move_to(point(x, bounds.top()));
        line.line_to(point(x, bounds.bottom()));
        if let Ok(path) = line.build() {
            window.paint_path(path, ink.muted.opacity(0.35));
        }
    }
    for trace in traces {
        for run in runs(&trace.points) {
            let band: Vec<(f32, f32)> = run.iter().filter_map(|&i| trace.points[i]).collect();
            let tops: Vec<(f32, f32)> = run.iter().zip(&band).map(|(&i, &(_, top))| at(i, top)).collect();
            if area && tops.len() > 1 {
                let bases: Vec<(f32, f32)> = run.iter().zip(&band).map(|(&i, &(base, _))| at(i, base)).collect();
                let mut fill = PathBuilder::fill();
                fill.move_to(point(px(tops[0].0), px(tops[0].1)));
                draw(&mut fill, &curve_segments(&tops, curve));
                let last = bases[bases.len() - 1];
                fill.line_to(point(px(last.0), px(last.1)));
                draw(&mut fill, &reversed(bases[0], &curve_segments(&bases, curve)));
                fill.close();
                if let Ok(path) = fill.build() {
                    let gradient = linear_gradient(
                        if trace.negative { 0. } else { 180. },
                        linear_color_stop(trace.color.opacity(0.38), 0.),
                        linear_color_stop(trace.color.opacity(0.03), 1.),
                    );
                    window.paint_path(path, gradient);
                }
            }
            if tops.len() > 1 {
                let mut line = PathBuilder::stroke(px(2.));
                line.move_to(point(px(tops[0].0), px(tops[0].1)));
                draw(&mut line, &curve_segments(&tops, curve));
                if let Ok(path) = line.build() {
                    window.paint_path(path, trace.color);
                }
            }
            // A lone point between gaps would be invisible without a dot; small charts get one per point.
            if tops.len() == 1 || n <= 12 {
                let r = if tops.len() == 1 { 3.2 } else { 2.5 };
                for &(x, y) in &tops {
                    paint_dot(window, point(px(x), px(y)), r + 1.2, ink.surface);
                    paint_dot(window, point(px(x), px(y)), r, trace.color);
                }
            }
        }
    }
    if let Some(i) = hovered {
        for trace in traces {
            if let Some((_, top)) = trace.points.get(i).copied().flatten() {
                let (x, y) = at(i, top);
                paint_active_dot(window, point(px(x), px(y)), trace.color, ink);
            }
        }
    }
}

/// One cubic Bézier segment `(c1, c2, end)` in pixel coordinates.
type CubicSeg = ((f32, f32), (f32, f32), (f32, f32));

/// Monotone cubic segments (Fritsch-Carlson / Steffen, as d3's `curveMonotoneX`) through points
/// with increasing `x`: no segment leaves the range of its two end points.
fn monotone_cubic_segments(points: &[(f32, f32)]) -> Vec<CubicSeg> {
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }
    if n == 2 {
        let (p0, p1) = (points[0], points[1]);
        let (dx, dy) = ((p1.0 - p0.0) / 3., (p1.1 - p0.1) / 3.);
        return vec![((p0.0 + dx, p0.1 + dy), (p1.0 - dx, p1.1 - dy), p1)];
    }
    let h: Vec<f32> = points.windows(2).map(|w| w[1].0 - w[0].0).collect();
    let s: Vec<f32> =
        points.windows(2).zip(&h).map(|(w, dx)| if dx.abs() > 1e-6 { (w[1].1 - w[0].1) / dx } else { 0. }).collect();
    let mut m = vec![0f32; n];
    for i in 1..n - 1 {
        let (s0, s1, h0, h1) = (s[i - 1], s[i], h[i - 1], h[i]);
        if s0 * s1 > 0. && (h0 + h1).abs() > 1e-6 {
            let p = (s0 * h1 + s1 * h0) / (h0 + h1);
            m[i] = (s0.signum() + s1.signum()) * s0.abs().min(s1.abs()).min(0.5 * p.abs());
        }
    }
    // End tangents, clamped to keep the end segments monotone.
    let end_slope = |secant: f32, neighbour: f32| {
        let raw = (3. * secant - neighbour) * 0.5;
        if secant == 0. || raw * secant <= 0. {
            0.
        } else if raw.abs() > 3. * secant.abs() {
            3. * secant
        } else {
            raw
        }
    };
    m[0] = end_slope(s[0], m[1]);
    m[n - 1] = end_slope(s[n - 2], m[n - 2]);
    (0..n - 1)
        .map(|i| {
            let (p0, p1, dx) = (points[i], points[i + 1], h[i] / 3.);
            ((p0.0 + dx, p0.1 + dx * m[i]), (p1.0 - dx, p1.1 - dx * m[i + 1]), p1)
        })
        .collect()
}

/// The vertices of a midpoint step curve (d3's `curveStep`), in order.
fn step_vertices(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = points.first().copied().into_iter().collect();
    for w in points.windows(2) {
        let mid = (w[0].0 + w[1].0) * 0.5;
        out.extend([(mid, w[0].1), (mid, w[1].1), w[1]]);
    }
    out
}

/// One piece of a curve: a straight line or a cubic Bézier (`c1`, `c2`) to `to`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Seg {
    Line { to: (f32, f32) },
    Cubic { to: (f32, f32), c1: (f32, f32), c2: (f32, f32) },
}

/// The curve through `points`, as segments continuing from `points[0]`.
fn curve_segments(points: &[(f32, f32)], curve: CurveKind) -> Vec<Seg> {
    match curve {
        CurveKind::Linear => points.iter().skip(1).map(|&to| Seg::Line { to }).collect(),
        CurveKind::Step => step_vertices(points).into_iter().skip(1).map(|to| Seg::Line { to }).collect(),
        CurveKind::Monotone => {
            monotone_cubic_segments(points).into_iter().map(|(c1, c2, to)| Seg::Cubic { to, c1, c2 }).collect()
        }
    }
}

/// `segs` (starting at `start`) traced backward: the same curve from its end back to `start`, so
/// a stacked band's base meets the top of the band below with no seam.
fn reversed(start: (f32, f32), segs: &[Seg]) -> Vec<Seg> {
    let ends = segs.iter().map(|s| match s {
        Seg::Line { to } | Seg::Cubic { to, .. } => *to,
    });
    let starts: Vec<(f32, f32)> = std::iter::once(start).chain(ends).collect();
    segs.iter()
        .zip(&starts)
        .rev()
        .map(|(seg, &to)| match *seg {
            Seg::Line { .. } => Seg::Line { to },
            Seg::Cubic { c1, c2, .. } => Seg::Cubic { to, c1: c2, c2: c1 },
        })
        .collect()
}

fn draw(path: &mut PathBuilder, segs: &[Seg]) {
    let p = |(x, y): (f32, f32)| point(px(x), px(y));
    for seg in segs {
        match *seg {
            Seg::Line { to } => path.line_to(p(to)),
            Seg::Cubic { to, c1, c2 } => path.cubic_bezier_to(p(to), p(c1), p(c2)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cubic_y(p0: (f32, f32), c1: (f32, f32), c2: (f32, f32), p1: (f32, f32), t: f32) -> f32 {
        let u = 1. - t;
        u * u * u * p0.1 + 3. * u * u * t * c1.1 + 3. * u * t * t * c2.1 + t * t * t * p1.1
    }

    #[test]
    fn monotone_cubic_never_overshoots() {
        // Where Catmull-Rom overshoots: a sharp drop to zero, a flat stretch, a rebound.
        let pts = [(0., 0.), (10., 100.), (20., 0.), (30., 0.), (40., 80.), (50., 0.)];
        let segs = monotone_cubic_segments(&pts);
        assert_eq!(segs.len(), pts.len() - 1);
        for (i, (c1, c2, end)) in segs.into_iter().enumerate() {
            let (lo, hi) = (pts[i].1.min(end.1), pts[i].1.max(end.1));
            for step in 0..=40 {
                let y = cubic_y(pts[i], c1, c2, end, step as f32 / 40.);
                assert!(y >= lo - 1e-4 && y <= hi + 1e-4, "segment {i} left [{lo}, {hi}]: {y}");
            }
        }
    }

    #[test]
    fn a_band_traced_back_follows_the_same_curve() {
        let boundary = [(0., 10.), (20., 40.), (40., 25.), (60., 50.)];
        let step = curve_segments(&boundary, CurveKind::Step);
        assert_eq!(step[..3], [(10., 10.), (10., 40.), (20., 40.)].map(|to| Seg::Line { to }));
        // Backward, the steps run through the same corners in reverse and end at the start.
        let back = reversed(boundary[0], &step);
        let corners = |segs: &[Seg]| -> Vec<(f32, f32)> {
            segs.iter().map(|s| if let Seg::Line { to } = s { *to } else { unreachable!() }).collect()
        };
        let mut forward = vec![boundary[0]];
        forward.extend(corners(&step));
        forward.reverse();
        assert_eq!(corners(&back), forward[1..]);
        // A curve swaps its control points when reversed, and reversing twice gives it back.
        let smooth = curve_segments(&boundary, CurveKind::Monotone);
        let back = reversed(boundary[0], &smooth);
        assert_eq!(back.last().map(|s| matches!(s, Seg::Cubic { to, .. } if *to == boundary[0])), Some(true));
        assert_eq!(reversed(boundary[3], &back), smooth);
    }

    #[test]
    fn gaps_split_a_series_into_runs() {
        assert_eq!(
            runs(&[Some(1), Some(2), None, Some(3), None, None, Some(4), Some(5)]),
            vec![vec![0, 1], vec![3], vec![6, 7]]
        );
        assert_eq!(runs::<i32>(&[None, None]), Vec::<Vec<usize>>::new());
    }

    #[test]
    fn areas_stack_on_one_running_total_and_lines_do_not_stack() {
        let table = Table::new(
            ["a", "b"],
            [
                Series::new("x", [Some(10.), Some(4.)]),
                Series::new("y", [Some(-3.), Some(6.)]),
                Series::new("z", [Some(2.), None]),
            ],
        );
        let areas = stack_running(&table, 2, &HashSet::new(), true);
        assert_eq!(areas[1].1, vec![Some((10., 7.)), Some((4., 10.))]);
        assert_eq!(areas[2].1, vec![Some((7., 9.)), None]);
        let lines = stack_running(&table, 2, &HashSet::from([0]), false);
        assert_eq!(lines.iter().map(|(s, _)| *s).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(lines[0].1, vec![Some((0., -3.)), Some((0., 6.))]);
    }
}

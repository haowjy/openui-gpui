//! `BarChart`, `HorizontalBarChart`, `LineChart`, `AreaChart`: series over categories.
//!
//! Bars are elements positioned in fractions of the plot, each with a tooltip. Lines and areas
//! are painted on a canvas, with a hover target per point. Categories sit at band centres for
//! every type, so a chart switched between kinds in `Tabs` keeps its x labels in place.

use gpui::{
    AnyElement, Bounds, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _, PathBuilder, Pixels,
    Point, SharedString, StatefulInteractiveElement as _, Styled as _, canvas, div, point, prelude::FluentBuilder as _,
    px, relative,
};
use gpui_component::{h_flex, v_flex};
use openui_lang::Element;

use super::{Axis, Frame, Ink, Table, format_value, label_stride, legend, no_data, plot_height, series_color, tooltip};
use crate::render::{Props, Registry, RenderCx};

pub(super) fn register(registry: &mut Registry) {
    registry
        .register("BarChart", bar_chart)
        .register("HorizontalBarChart", horizontal_bar_chart)
        .register("LineChart", |el, rcx| point_chart(el, rcx, Fill::Line))
        .register("AreaChart", |el, rcx| point_chart(el, rcx, Fill::Area));
}

const DEFAULT_HEIGHT: f32 = 240.;
/// The height a chart adds under its plot (labels and legend), so its placeholder is its size.
const AXIS_AND_LEGEND: f32 = 48.;
/// Most category labels shown under a plot before they thin out.
const MAX_X_LABELS: usize = 12;
/// The share of a category's band its bars may fill.
const BAND_FILL: f32 = 0.76;

/// The bottom labels of a band axis of `n` categories.
fn band_labels(table: &Table, n: usize) -> (Vec<(f32, SharedString)>, f32) {
    let stride = label_stride(n, MAX_X_LABELS);
    let ticks = (0..n).step_by(stride).map(|i| ((i as f32 + 0.5) / n as f32, table.label(i))).collect();
    // Room for each label: wide when there are few of them.
    let width = if n.div_ceil(stride) <= 6 { 140. } else { 72. };
    (ticks, width)
}

fn tick_count(height: f32) -> usize {
    (height / 48.).floor().max(2.) as usize
}

/// Per category, the extent of each series stacked by sign: positives up from zero, negatives
/// down, as Recharts stacks bars. `out[i][s] = (base, top)`.
fn stack_by_sign(table: &Table, n: usize) -> Vec<Vec<Option<(f64, f64)>>> {
    (0..n)
        .map(|i| {
            let (mut up, mut down) = (0., 0.);
            table
                .series
                .iter()
                .map(|s| {
                    let v = s.values.get(i).copied().flatten()?;
                    let base = if v >= 0. { up } else { down };
                    if v >= 0. {
                        up += v
                    } else {
                        down += v
                    }
                    Some((base, base + v))
                })
                .collect()
        })
        .collect()
}

fn bar_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let table = Table::of(props);
    let height = plot_height(props, DEFAULT_HEIGHT);
    let n = table.len();
    if n == 0 {
        return no_data(el, rcx, height + AXIS_AND_LEGEND);
    }
    let stacked = props.str("variant") == Some("stacked");
    let ink = Ink::of(rcx.cx);
    let extents = if stacked { stack_by_sign(&table, n) } else { grouped(&table, n) };
    let y = Axis::from_zero(extents.iter().flatten().flatten().flat_map(|(a, b)| [*a, *b]), tick_count(height));
    let (x_ticks, x_tick_width) = band_labels(&table, n);
    let colors: Vec<Hsla> = (0..table.series.len()).map(|s| series_color(s, rcx.cx)).collect();

    let bands = extents.iter().enumerate().map(|(i, bars)| {
        let category = table.label(i);
        let bars = bars.iter().enumerate().map(|(s, extent)| {
            extent.map(|(base, top)| {
                let (lo, hi) = if top >= base { (base, top) } else { (top, base) };
                let positive = top >= 0. && base >= 0.;
                let value = top - base;
                let name = &table.series[s].name;
                div()
                    .id(rcx.id(&format!("bar.{s}.{i}")))
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(relative(1. - y.frac(hi)))
                    .bottom(relative(y.frac(lo)))
                    .min_h(px(1.))
                    .bg(colors[s])
                    // A sliver of surface between stacked segments.
                    .when(stacked, |d| d.border_t(px(1.)).border_color(ink.surface))
                    .when(!stacked, |d| if positive { d.rounded_t(px(3.)) } else { d.rounded_b(px(3.)) })
                    .tooltip(tooltip(format!("{category} · {name}: {}", format_value(value))))
            })
        });
        // Stacked segments share one column; grouped bars stand side by side, each in its slot
        // (kept while its value is missing, so the others don't shift when it arrives).
        let column = if stacked {
            div().relative().h_full().w(relative(BAND_FILL)).max_w(px(40.)).children(bars.flatten()).into_any_element()
        } else {
            h_flex()
                .h_full()
                .w(relative(BAND_FILL))
                .justify_center()
                .gap(px(2.))
                .children(bars.map(|bar| div().relative().h_full().flex_1().max_w(px(28.)).children(bar)))
                .into_any_element()
        };
        // Percent padding would resolve against the whole plot, so the column takes a share instead.
        h_flex().h_full().flex_1().justify_center().child(column)
    });
    let marks = h_flex().absolute().size_full().children(bands).into_any_element();

    Frame {
        height,
        y_labels: table.has_values(),
        y,
        x_ticks,
        x_tick_width,
        x_grid: false,
        x_title: props.text("xLabel"),
        y_title: props.text("yLabel"),
        legend: table.legend(rcx.cx),
    }
    .render([marks], ink)
}

/// Per category, each series' bar from zero to its value.
fn grouped(table: &Table, n: usize) -> Vec<Vec<Option<(f64, f64)>>> {
    (0..n).map(|i| table.series.iter().map(|s| s.values.get(i).copied().flatten().map(|v| (0., v))).collect()).collect()
}

fn horizontal_bar_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let table = Table::of(props);
    let n = table.len();
    if n == 0 {
        return no_data(el, rcx, DEFAULT_HEIGHT + AXIS_AND_LEGEND);
    }
    let stacked = props.str("variant") == Some("stacked");
    let ink = Ink::of(rcx.cx);
    let extents = if stacked { stack_by_sign(&table, n) } else { grouped(&table, n) };
    let x = Axis::from_zero(extents.iter().flatten().flatten().flat_map(|(a, b)| [*a, *b]), 5);
    let bars_per_row = if stacked { 1 } else { table.series.len().max(1) };
    let bar_height = if bars_per_row > 2 { 10. } else { 16. };
    let row_height = bars_per_row as f32 * (bar_height + 2.) + 14.;
    let label_chars = (0..n).map(|i| table.label(i).chars().count()).max().unwrap_or(0);
    let label_width = px((label_chars as f32 * 7. + 8.).clamp(40., 180.));
    let colors: Vec<Hsla> = (0..table.series.len()).map(|s| series_color(s, rcx.cx)).collect();

    let rows = extents.iter().enumerate().map(|(i, bars)| {
        let category = table.label(i);
        let bars = bars.iter().enumerate().map(|(s, extent)| {
            let bar = extent.map(|(base, end)| {
                let (lo, hi) = if end >= base { (base, end) } else { (end, base) };
                let name = &table.series[s].name;
                div()
                    .id(rcx.id(&format!("bar.{s}.{i}")))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(x.frac(lo)))
                    .right(relative(1. - x.frac(hi)))
                    .min_w(px(1.))
                    .bg(colors[s])
                    .when(stacked, |d| d.border_l(px(1.)).border_color(ink.surface))
                    .map(|d| if end >= 0. { d.rounded_r(px(3.)) } else { d.rounded_l(px(3.)) })
                    .tooltip(tooltip(format!("{category} · {name}: {}", format_value(end - base))))
            });
            (s, bar)
        });
        let track = |bars: Vec<AnyElement>| div().relative().w_full().h(px(bar_height)).children(bars);
        let content = if stacked {
            vec![track(bars.filter_map(|(_, b)| b.map(|b| b.into_any_element())).collect()).into_any_element()]
        } else {
            bars.map(|(_, b)| track(b.into_iter().map(|b| b.into_any_element()).collect()).into_any_element()).collect()
        };
        v_flex().h(px(row_height)).justify_center().gap(px(2.)).children(content)
    });
    let grid = x.ticks.iter().map(|t| {
        let zero = *t == 0.;
        div().absolute().top_0().bottom_0().left(relative(x.frac(*t))).w(px(1.)).bg(if zero {
            ink.muted.opacity(0.5)
        } else {
            ink.grid.opacity(0.6)
        })
    });
    let labels = (0..n).map(|i| {
        div().h(px(row_height)).flex().items_center().justify_end().pr_2().child(div().truncate().child(table.label(i)))
    });
    let ticks =
        x.ticks.iter().filter(|_| table.has_values()).map(|t| super::x_tick(x.frac(*t), 64., format_value(*t).into()));

    v_flex()
        .w_full()
        .gap_1()
        .text_xs()
        .text_color(ink.muted)
        .children(props.text("yLabel").map(|t| div().child(t)))
        .child(
            h_flex()
                .w_full()
                .items_start()
                .child(v_flex().flex_none().w(label_width).children(labels))
                .child(div().relative().flex_1().min_w_0().children(grid).child(v_flex().w_full().children(rows))),
        )
        .child(
            h_flex()
                .w_full()
                .child(div().flex_none().w(label_width))
                .child(div().relative().flex_1().h(px(18.)).children(ticks)),
        )
        .children(props.text("xLabel").map(|t| div().w_full().pl(label_width).text_center().child(t)))
        .children(legend(&table.legend(rcx.cx), ink).map(|l| div().pt_2().child(l)))
        .into_any_element()
}

/// What a point chart paints under its line.
#[derive(Clone, Copy, PartialEq)]
enum Fill {
    Line,
    /// Stacked areas: each series fills from the running total of the ones before it.
    Area,
}

/// How a line joins its points (`variant`).
#[derive(Clone, Copy, PartialEq)]
enum Curve {
    Natural,
    Linear,
    Step,
}

/// One series as drawn: for each category, the base and top of its fill as fractions of the plot
/// height (0 at the bottom), `None` where it has no value.
struct Trace {
    points: Vec<Option<(f32, f32)>>,
    color: Hsla,
}

fn point_chart(el: &Element, rcx: &mut RenderCx, fill: Fill) -> AnyElement {
    let props = Props::of(el);
    let table = Table::of(props);
    let height = plot_height(props, DEFAULT_HEIGHT);
    let n = table.len();
    if n == 0 {
        return no_data(el, rcx, height + AXIS_AND_LEGEND);
    }
    let curve = match props.str("variant") {
        Some("linear") => Curve::Linear,
        Some("step") => Curve::Step,
        _ => Curve::Natural,
    };
    let ink = Ink::of(rcx.cx);

    // Value extents per series and category: (base, top).
    let mut totals = vec![0f64; n];
    let extents: Vec<Vec<Option<(f64, f64)>>> = table
        .series
        .iter()
        .map(|s| {
            (0..n)
                .map(|i| {
                    let v = s.values.get(i).copied().flatten()?;
                    Some(match fill {
                        Fill::Line => (0., v),
                        Fill::Area => {
                            let base = totals[i];
                            totals[i] += v;
                            (base, base + v)
                        }
                    })
                })
                .collect()
        })
        .collect();
    let y = Axis::from_zero(extents.iter().flatten().flatten().flat_map(|(a, b)| [*a, *b]), tick_count(height));
    let traces: Vec<Trace> = extents
        .iter()
        .enumerate()
        .map(|(s, points)| Trace {
            points: points.iter().map(|p| p.map(|(a, b)| (y.frac(a), y.frac(b)))).collect(),
            color: series_color(s, rcx.cx),
        })
        .collect();

    // A hover target on every point; a visible dot too while there are few of them.
    let dots = n <= 24;
    let targets: Vec<AnyElement> = traces
        .iter()
        .enumerate()
        .flat_map(|(s, trace)| {
            let table = &table;
            let extents = &extents;
            trace.points.iter().enumerate().filter_map(move |(i, p)| p.map(|p| (s, i, p, trace.color, table, extents)))
        })
        .map(|(s, i, (_, top), color, table, extents)| {
            let value = extents[s][i].map_or(0., |(a, b)| b - a);
            let text = format!("{} · {}: {}", table.label(i), table.series[s].name, format_value(value));
            div()
                .id(rcx.id(&format!("point.{s}.{i}")))
                .absolute()
                .left(relative((i as f32 + 0.5) / n as f32))
                .top(relative(1. - top))
                .ml(px(-5.))
                .mt(px(-5.))
                .size(px(10.))
                .rounded_full()
                .when(dots, |d| d.bg(color).border_2().border_color(ink.surface))
                .tooltip(tooltip(text))
                .into_any_element()
        })
        .collect();

    let (x_ticks, x_tick_width) = band_labels(&table, n);
    let paint =
        canvas(|_, _, _| (), move |bounds, (), window, _| paint_traces(&traces, n, curve, fill, bounds, window))
            .absolute()
            .size_full();
    Frame {
        height,
        y_labels: table.has_values(),
        y,
        x_ticks,
        x_tick_width,
        x_grid: false,
        x_title: props.text("xLabel"),
        y_title: props.text("yLabel"),
        legend: table.legend(rcx.cx),
    }
    .render(std::iter::once(paint.into_any_element()).chain(targets), ink)
}

fn paint_traces(
    traces: &[Trace],
    n: usize,
    curve: Curve,
    fill: Fill,
    bounds: Bounds<Pixels>,
    window: &mut gpui::Window,
) {
    let at = |i: usize, frac: f32| {
        point(
            bounds.left() + bounds.size.width * ((i as f32 + 0.5) / n as f32),
            bounds.bottom() - bounds.size.height * frac,
        )
    };
    for trace in traces {
        // A null breaks the line: draw each run of consecutive values on its own.
        let mut runs: Vec<Vec<(usize, (f32, f32))>> = vec![Vec::new()];
        for (i, p) in trace.points.iter().enumerate() {
            match p {
                Some(p) => runs.last_mut().unwrap().push((i, *p)),
                None if !runs.last().unwrap().is_empty() => runs.push(Vec::new()),
                None => {}
            }
        }
        for run in runs.iter().filter(|r| !r.is_empty()) {
            let tops: Vec<Point<Pixels>> = run.iter().map(|(i, (_, top))| at(*i, *top)).collect();
            if fill == Fill::Area && tops.len() > 1 {
                let bases: Vec<Point<Pixels>> = run.iter().rev().map(|(i, (base, _))| at(*i, *base)).collect();
                let mut area = PathBuilder::fill();
                area.move_to(tops[0]);
                trace_curve(&mut area, &tops, curve);
                area.line_to(bases[0]);
                trace_curve(&mut area, &bases, curve);
                area.close();
                if let Ok(path) = area.build() {
                    window.paint_path(path, trace.color.opacity(0.3));
                }
            }
            if tops.len() > 1 {
                let mut line = PathBuilder::stroke(px(2.));
                line.move_to(tops[0]);
                trace_curve(&mut line, &tops, curve);
                if let Ok(path) = line.build() {
                    window.paint_path(path, trace.color);
                }
            }
        }
    }
}

/// Continues `path` from `points[0]` through the rest, joined as `curve` says.
fn trace_curve(path: &mut PathBuilder, points: &[Point<Pixels>], curve: Curve) {
    let n = points.len();
    for i in 1..n {
        let (p1, p2) = (points[i - 1], points[i]);
        match curve {
            Curve::Linear => path.line_to(p2),
            Curve::Step => {
                path.line_to(point(p2.x, p1.y));
                path.line_to(p2);
            }
            Curve::Natural => {
                // Catmull-Rom through the neighbours, as a cubic Bézier.
                let p0 = points[i.saturating_sub(2)];
                let p3 = points[(i + 1).min(n - 1)];
                let c1 = point(p1.x + (p2.x - p0.x) / 6., p1.y + (p2.y - p0.y) / 6.);
                let c2 = point(p2.x - (p3.x - p1.x) / 6., p2.y - (p3.y - p1.y) / 6.);
                path.cubic_bezier_to(p2, c1, c2);
            }
        }
    }
}

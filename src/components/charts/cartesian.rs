//! `BarChart`, `HorizontalBarChart`, `LineChart`, `AreaChart`: series over categories.
//!
//! Bars are elements positioned in fractions of the plot; lines and areas are painted on a canvas.
//! All four share interactive legend toggling and full-band hover crosshairs with multi-series
//! tooltips. Categories sit at band centres for every type, so a chart switched between kinds in
//! `Tabs` keeps its x labels in place.

use std::collections::HashSet;

use gpui::{
    AnyElement, Bounds, Hsla, InteractiveElement as _, IntoElement as _, MouseMoveEvent, ParentElement as _,
    PathBuilder, Pixels, Point, SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, fill,
    linear_color_stop, linear_gradient, point, prelude::FluentBuilder as _, px, relative, size,
};
use gpui_component::{h_flex, v_flex};
use openui_gpui_lang::Element;

use super::{
    Axis, Frame, Ink, Table, TooltipRow, XTickWidth, floating_tooltip, format_tooltip_value, format_value,
    label_stride, legend, no_data, plot_height, series_color, use_chart_state,
};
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

/// The bottom labels of a band axis of `n` categories, with each shown label's fractional span.
fn band_labels(table: &Table, n: usize) -> (Vec<(f32, SharedString)>, XTickWidth) {
    let stride = label_stride(n, MAX_X_LABELS);
    let ticks = (0..n).step_by(stride).map(|i| ((i as f32 + 0.5) / n as f32, table.label(i))).collect();
    (ticks, XTickWidth::Band(stride as f32 / n.max(1) as f32))
}

fn tick_count(height: f32) -> usize {
    (height / 48.).floor().max(2.) as usize
}

/// Per category, the extent of each series stacked by sign: positives up from zero, negatives
/// down, as Recharts stacks bars. Hidden series produce `None`. `out[i][s] = (base, top)`.
fn stack_by_sign(table: &Table, n: usize, hidden: &HashSet<usize>) -> Vec<Vec<Option<(f64, f64)>>> {
    (0..n)
        .map(|i| {
            let (mut up, mut down) = (0., 0.);
            table
                .series
                .iter()
                .enumerate()
                .map(|(s, series)| {
                    if hidden.contains(&s) {
                        return None;
                    }
                    let v = series.values.get(i).copied().flatten()?;
                    let base = if v >= 0. { up } else { down };
                    if v >= 0. {
                        up += v;
                    } else {
                        down += v;
                    }
                    Some((base, base + v))
                })
                .collect()
        })
        .collect()
}

/// Per category, each visible series' bar from zero to its value.
fn grouped(table: &Table, n: usize, hidden: &HashSet<usize>) -> Vec<Vec<Option<(f64, f64)>>> {
    (0..n)
        .map(|i| {
            table
                .series
                .iter()
                .enumerate()
                .map(|(s, series)| {
                    if hidden.contains(&s) {
                        return None;
                    }
                    series.values.get(i).copied().flatten().map(|v| (0., v))
                })
                .collect()
        })
        .collect()
}

/// For one category's extents, find the innermost and outermost positive and negative series
/// indices so stacked bars round only their outer ends and draw separators only between adjacent
/// same-sign segments.
struct SignEnds {
    first_pos: Option<usize>,
    last_pos: Option<usize>,
    first_neg: Option<usize>,
    last_neg: Option<usize>,
}

fn sign_ends(bars: &[Option<(f64, f64)>]) -> SignEnds {
    let mut ends = SignEnds { first_pos: None, last_pos: None, first_neg: None, last_neg: None };
    for (s, extent) in bars.iter().enumerate() {
        let Some((base, top)) = extent else { continue };
        let val = top - base;
        if val >= 0. {
            if ends.first_pos.is_none() {
                ends.first_pos = Some(s);
            }
            ends.last_pos = Some(s);
        } else {
            if ends.first_neg.is_none() {
                ends.first_neg = Some(s);
            }
            ends.last_neg = Some(s);
        }
    }
    ends
}

/// Build the multi-series tooltip rows for category `idx` across visible series.
fn category_tooltip_rows(table: &Table, idx: usize, hidden: &HashSet<usize>, cx: &gpui::App) -> Vec<TooltipRow> {
    table
        .series
        .iter()
        .enumerate()
        .filter(|(s, _)| !hidden.contains(s))
        .map(|(s, series)| {
            let value = match series.values.get(idx).copied().flatten() {
                Some(v) => format_tooltip_value(v).into(),
                None => "—".into(),
            };
            TooltipRow { color: Some(series_color(s, cx)), label: series.name.clone(), value }
        })
        .collect()
}

/// Position a floating tooltip anchored beside category band `idx` of `n`.
fn band_tooltip_overlay(
    table: &Table,
    idx: usize,
    n: usize,
    hidden: &HashSet<usize>,
    ink: Ink,
    cx: &gpui::App,
) -> Option<AnyElement> {
    let rows = category_tooltip_rows(table, idx, hidden, cx);
    if rows.is_empty() {
        return None;
    }
    let fx = (idx as f32 + 0.5) / n.max(1) as f32;
    let card = floating_tooltip(Some(table.label(idx)), rows, ink);
    let wrapper = div()
        .absolute()
        .top(px(8.))
        .when(fx < 0.6, |d| d.left(relative(fx)).ml(px(12.)))
        .when(fx >= 0.6, |d| d.right(relative(1. - fx)).mr(px(12.)))
        .child(card);
    Some(wrapper.into_any_element())
}

fn bar_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let table = Table::of(props);
    let height = plot_height(props, DEFAULT_HEIGHT);
    let n = table.len();
    if n == 0 {
        return no_data(rcx, height + AXIS_AND_LEGEND);
    }
    let state = use_chart_state(rcx);
    let (hidden, hovered, bounds_cell) = {
        let s = state.read(rcx.cx);
        (s.hidden.clone(), s.hovered.filter(|&i| i < n), s.bounds.clone())
    };

    let stacked = props.str("variant") == Some("stacked");
    let ink = Ink::of(rcx.cx);
    let extents = if stacked { stack_by_sign(&table, n, &hidden) } else { grouped(&table, n, &hidden) };
    let y = Axis::from_zero(extents.iter().flatten().flatten().flat_map(|(a, b)| [*a, *b]), tick_count(height));
    let (x_ticks, x_tick_width) = band_labels(&table, n);
    let colors: Vec<Hsla> = (0..table.series.len()).map(|s| series_color(s, rcx.cx)).collect();

    let bands = extents.iter().enumerate().map(|(i, bars)| {
        let is_hovered = hovered == Some(i);
        let ends = sign_ends(bars);
        let visible_bars: Vec<(usize, Option<(f64, f64)>)> =
            bars.iter().enumerate().filter(|(s, _)| !hidden.contains(s)).map(|(s, e)| (s, *e)).collect();

        let rendered_bars = visible_bars.into_iter().map(|(s, extent)| {
            extent.map(|(base, top)| {
                let (lo, hi) = if top >= base { (base, top) } else { (top, base) };
                let positive = top >= base;
                let round_top = positive && (!stacked || ends.last_pos == Some(s));
                let round_bottom = !positive && (!stacked || ends.last_neg == Some(s));
                let sep_bottom = stacked && positive && ends.first_pos != Some(s);
                let sep_top = stacked && !positive && ends.first_neg != Some(s);
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(relative(1. - y.frac(hi)))
                    .bottom(relative(y.frac(lo)))
                    .min_h(px(1.))
                    .bg(colors[s])
                    .when(sep_bottom, |d| d.border_b(px(1.)).border_color(ink.surface))
                    .when(sep_top, |d| d.border_t(px(1.)).border_color(ink.surface))
                    .when(round_top, |d| d.rounded_t(px(3.)))
                    .when(round_bottom, |d| d.rounded_b(px(3.)))
            })
        });

        let column = if stacked {
            div()
                .relative()
                .h_full()
                .w(relative(BAND_FILL))
                .max_w(px(40.))
                .children(rendered_bars.flatten())
                .into_any_element()
        } else {
            h_flex()
                .h_full()
                .w(relative(BAND_FILL))
                .justify_center()
                .gap(px(2.))
                .children(rendered_bars.map(|bar| div().relative().h_full().flex_1().max_w(px(28.)).children(bar)))
                .into_any_element()
        };

        h_flex()
            .h_full()
            .flex_1()
            .justify_center()
            .when(is_hovered, |d| d.bg(ink.muted.opacity(0.08)).rounded(px(4.)))
            .child(column)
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

    let tooltip_el = hovered.and_then(|idx| band_tooltip_overlay(&table, idx, n, &hidden, ink, rcx.cx));
    let state_move = state.clone();
    let state_leave = state.clone();
    let marks = div()
        .id(rcx.id("plot"))
        .absolute()
        .size_full()
        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
            let Some(bounds) = bounds_cell.get() else { return };
            let w = f32::from(bounds.size.width);
            if w <= 0. {
                return;
            }
            let local_x = f32::from(ev.position.x - bounds.origin.x);
            let idx = ((local_x / w) * n as f32).floor().clamp(0., (n - 1) as f32) as usize;
            state_move.update(cx, |st, cx| {
                if st.set_hover(Some(idx), None) {
                    cx.notify();
                }
            });
        })
        .on_hover(move |&is_hovered, _, cx| {
            if !is_hovered {
                state_leave.update(cx, |st, cx| {
                    if st.set_hover(None, None) {
                        cx.notify();
                    }
                });
            }
        })
        .child(tracker)
        .child(h_flex().absolute().size_full().children(bands))
        .children(tooltip_el)
        .into_any_element();

    let legend_el = legend(&table.legend(rcx.cx), &state, rcx, ink);

    Frame {
        height,
        y_labels: table.has_values(),
        y,
        x_ticks,
        x_tick_width,
        x_grid: false,
        x_title: props.text("xLabel"),
        y_title: props.text("yLabel"),
        legend: legend_el,
    }
    .render([marks], ink)
}

fn horizontal_bar_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let table = Table::of(props);
    let n = table.len();
    if n == 0 {
        return no_data(rcx, DEFAULT_HEIGHT + AXIS_AND_LEGEND);
    }
    let state = use_chart_state(rcx);
    let (hidden, hovered, bounds_cell) = {
        let s = state.read(rcx.cx);
        (s.hidden.clone(), s.hovered.filter(|&i| i < n), s.bounds.clone())
    };

    let stacked = props.str("variant") == Some("stacked");
    let ink = Ink::of(rcx.cx);
    let extents = if stacked { stack_by_sign(&table, n, &hidden) } else { grouped(&table, n, &hidden) };
    let x = Axis::from_zero(extents.iter().flatten().flatten().flat_map(|(a, b)| [*a, *b]), 5);
    let visible_series_count = table.series.len().saturating_sub(hidden.len()).max(1);
    let bars_per_row = if stacked { 1 } else { visible_series_count };
    let bar_height = if bars_per_row > 2 { 10. } else { 16. };
    let row_height = bars_per_row as f32 * (bar_height + 2.) + 14.;
    let label_chars = (0..n).map(|i| table.label(i).chars().count()).max().unwrap_or(0);
    let label_width = px((label_chars as f32 * 7. + 8.).clamp(40., 180.));
    let colors: Vec<Hsla> = (0..table.series.len()).map(|s| series_color(s, rcx.cx)).collect();

    let rows = extents.iter().enumerate().map(|(i, bars)| {
        let is_hovered = hovered == Some(i);
        let ends = sign_ends(bars);
        let visible_bars: Vec<(usize, Option<(f64, f64)>)> =
            bars.iter().enumerate().filter(|(s, _)| !hidden.contains(s)).map(|(s, e)| (s, *e)).collect();

        let rendered = visible_bars.into_iter().map(|(s, extent)| {
            extent.map(|(base, end)| {
                let (lo, hi) = if end >= base { (base, end) } else { (end, base) };
                let positive = end >= base;
                let round_right = positive && (!stacked || ends.last_pos == Some(s));
                let round_left = !positive && (!stacked || ends.last_neg == Some(s));
                let sep_left = stacked && positive && ends.first_pos != Some(s);
                let sep_right = stacked && !positive && ends.first_neg != Some(s);
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(x.frac(lo)))
                    .right(relative(1. - x.frac(hi)))
                    .min_w(px(1.))
                    .bg(colors[s])
                    .when(sep_left, |d| d.border_l(px(1.)).border_color(ink.surface))
                    .when(sep_right, |d| d.border_r(px(1.)).border_color(ink.surface))
                    .when(round_right, |d| d.rounded_r(px(3.)))
                    .when(round_left, |d| d.rounded_l(px(3.)))
            })
        });

        let track = |bars: Vec<AnyElement>| div().relative().w_full().h(px(bar_height)).children(bars);
        let content = if stacked {
            vec![track(rendered.flatten().map(|b| b.into_any_element()).collect()).into_any_element()]
        } else {
            rendered.map(|b| track(b.into_iter().map(|b| b.into_any_element()).collect()).into_any_element()).collect()
        };
        v_flex()
            .h(px(row_height))
            .justify_center()
            .gap(px(2.))
            .when(is_hovered, |d| d.bg(ink.muted.opacity(0.08)).rounded(px(4.)))
            .children(content)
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

    let tooltip_el = hovered.and_then(|idx| {
        let rows_data = category_tooltip_rows(&table, idx, &hidden, rcx.cx);
        if rows_data.is_empty() {
            return None;
        }
        let fy = (idx as f32 + 0.5) / n.max(1) as f32;
        let card = floating_tooltip(Some(table.label(idx)), rows_data, ink);
        let wrapper = div()
            .absolute()
            .right(px(8.))
            .when(fy <= 0.5, |d| d.top(relative(fy)).mt(px(4.)))
            .when(fy > 0.5, |d| d.bottom(relative(1. - fy)).mb(px(4.)))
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
    let plot_area = div()
        .id(rcx.id("plot"))
        .relative()
        .flex_1()
        .min_w_0()
        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
            let Some(bounds) = bounds_cell.get() else { return };
            let h = f32::from(bounds.size.height);
            if h <= 0. {
                return;
            }
            let local_y = f32::from(ev.position.y - bounds.origin.y);
            let idx = ((local_y / h) * n as f32).floor().clamp(0., (n - 1) as f32) as usize;
            state_move.update(cx, |st, cx| {
                if st.set_hover(Some(idx), None) {
                    cx.notify();
                }
            });
        })
        .on_hover(move |&is_hovered, _, cx| {
            if !is_hovered {
                state_leave.update(cx, |st, cx| {
                    if st.set_hover(None, None) {
                        cx.notify();
                    }
                });
            }
        })
        .child(tracker)
        .children(grid)
        .child(v_flex().w_full().children(rows))
        .children(tooltip_el);

    let legend_el = legend(&table.legend(rcx.cx), &state, rcx, ink);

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
                .child(plot_area),
        )
        .child(
            h_flex()
                .w_full()
                .child(div().flex_none().w(label_width))
                .child(div().relative().flex_1().h(px(18.)).children(ticks)),
        )
        .children(props.text("xLabel").map(|t| div().w_full().pl(label_width).text_center().child(t)))
        .children(legend_el.map(|l| div().pt_2().child(l)))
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
    /// True when every present raw value in this series is `<= 0`, so its area gradient flips.
    all_negative: bool,
}

fn point_chart(el: &Element, rcx: &mut RenderCx, fill_kind: Fill) -> AnyElement {
    let props = Props::of(el);
    let table = Table::of(props);
    let height = plot_height(props, DEFAULT_HEIGHT);
    let n = table.len();
    if n == 0 {
        return no_data(rcx, height + AXIS_AND_LEGEND);
    }
    let state = use_chart_state(rcx);
    let (hidden, hovered, bounds_cell) = {
        let s = state.read(rcx.cx);
        (s.hidden.clone(), s.hovered.filter(|&i| i < n), s.bounds.clone())
    };

    let curve = match props.str("variant") {
        Some("linear") => Curve::Linear,
        Some("step") => Curve::Step,
        _ => Curve::Natural,
    };
    let ink = Ink::of(rcx.cx);

    // Value extents per visible series and category: (base, top).
    struct SeriesExtent {
        index: usize,
        points: Vec<Option<(f64, f64)>>,
        all_negative: bool,
    }
    let mut totals = vec![0f64; n];
    let mut extents: Vec<SeriesExtent> = Vec::new();
    for (s, series) in table.series.iter().enumerate() {
        if hidden.contains(&s) {
            continue;
        }
        let mut has_pos = false;
        let mut has_neg = false;
        let pts = (0..n)
            .map(|i| {
                let v = series.values.get(i).copied().flatten()?;
                if v > 0. {
                    has_pos = true;
                } else if v < 0. {
                    has_neg = true;
                }
                Some(match fill_kind {
                    Fill::Line => (0., v),
                    Fill::Area => {
                        let base = totals[i];
                        totals[i] += v;
                        (base, base + v)
                    }
                })
            })
            .collect();
        extents.push(SeriesExtent { index: s, points: pts, all_negative: has_neg && !has_pos });
    }

    let y = Axis::from_zero(
        extents.iter().flat_map(|e| e.points.iter().flatten().flat_map(|(a, b)| [*a, *b])),
        tick_count(height),
    );
    let traces: Vec<Trace> = extents
        .iter()
        .map(|e| Trace {
            points: e.points.iter().map(|p| p.map(|(a, b)| (y.frac(a), y.frac(b)))).collect(),
            color: series_color(e.index, rcx.cx),
            all_negative: e.all_negative,
        })
        .collect();

    let (x_ticks, x_tick_width) = band_labels(&table, n);
    let bounds_for_paint = bounds_cell.clone();
    let paint = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            bounds_for_paint.set(Some(bounds));
            paint_traces(&traces, n, curve, fill_kind, hovered, ink, bounds, window);
        },
    )
    .absolute()
    .size_full();

    let tooltip_el = hovered.and_then(|idx| band_tooltip_overlay(&table, idx, n, &hidden, ink, rcx.cx));
    let state_move = state.clone();
    let state_leave = state.clone();
    let plot_overlay = div()
        .id(rcx.id("plot"))
        .absolute()
        .size_full()
        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
            let Some(bounds) = bounds_cell.get() else { return };
            let w = f32::from(bounds.size.width);
            if w <= 0. {
                return;
            }
            let local_x = f32::from(ev.position.x - bounds.origin.x);
            let idx = ((local_x / w) * n as f32).floor().clamp(0., (n - 1) as f32) as usize;
            state_move.update(cx, |st, cx| {
                if st.set_hover(Some(idx), None) {
                    cx.notify();
                }
            });
        })
        .on_hover(move |&is_hovered, _, cx| {
            if !is_hovered {
                state_leave.update(cx, |st, cx| {
                    if st.set_hover(None, None) {
                        cx.notify();
                    }
                });
            }
        })
        .child(paint)
        .children(tooltip_el)
        .into_any_element();

    let legend_el = legend(&table.legend(rcx.cx), &state, rcx, ink);

    Frame {
        height,
        y_labels: table.has_values(),
        y,
        x_ticks,
        x_tick_width,
        x_grid: false,
        x_title: props.text("xLabel"),
        y_title: props.text("yLabel"),
        legend: legend_el,
    }
    .render([plot_overlay], ink)
}

fn paint_dot(window: &mut Window, center: Point<Pixels>, radius: f32, color: Hsla) {
    let d = px(radius * 2.);
    window.paint_quad(fill(Bounds::centered_at(center, size(d, d)), color).corner_radii(px(radius)));
}

#[allow(clippy::too_many_arguments)]
fn paint_traces(
    traces: &[Trace],
    n: usize,
    curve: Curve,
    fill_kind: Fill,
    hovered: Option<usize>,
    ink: Ink,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let at_xy = |i: usize, frac: f32| -> (f32, f32) {
        (
            f32::from(bounds.left()) + f32::from(bounds.size.width) * ((i as f32 + 0.5) / n as f32),
            f32::from(bounds.bottom()) - f32::from(bounds.size.height) * frac,
        )
    };

    // Vertical crosshair line at the hovered category band.
    if let Some(idx) = hovered {
        let x = bounds.left() + bounds.size.width * ((idx as f32 + 0.5) / n as f32);
        let mut line = PathBuilder::stroke(px(1.));
        line.move_to(point(x, bounds.top()));
        line.line_to(point(x, bounds.bottom()));
        if let Ok(path) = line.build() {
            window.paint_path(path, ink.muted.opacity(0.35));
        }
    }

    let show_small_dots = n <= 12;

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
            let tops: Vec<(f32, f32)> = run.iter().map(|(i, (_, top))| at_xy(*i, *top)).collect();
            if fill_kind == Fill::Area && tops.len() > 1 {
                let bases: Vec<(f32, f32)> = run.iter().map(|(i, (base, _))| at_xy(*i, *base)).collect();
                let mut area = PathBuilder::fill();
                area.move_to(point(px(tops[0].0), px(tops[0].1)));
                trace_curve_forward(&mut area, &tops, curve);
                let last_base = *bases.last().unwrap();
                area.line_to(point(px(last_base.0), px(last_base.1)));
                trace_curve_reverse(&mut area, &bases, curve);
                area.close();
                if let Ok(path) = area.build() {
                    let angle = if trace.all_negative { 0. } else { 180. };
                    let grad = linear_gradient(
                        angle,
                        linear_color_stop(trace.color.opacity(0.38), 0.),
                        linear_color_stop(trace.color.opacity(0.03), 1.),
                    );
                    window.paint_path(path, grad);
                }
            }
            if tops.len() > 1 {
                let mut line = PathBuilder::stroke(px(2.));
                line.move_to(point(px(tops[0].0), px(tops[0].1)));
                trace_curve_forward(&mut line, &tops, curve);
                if let Ok(path) = line.build() {
                    window.paint_path(path, trace.color);
                }
            }
            // Draw static dots for lone points around null gaps, or subtly on very small datasets.
            if run.len() == 1 || show_small_dots {
                let r = if run.len() == 1 { 3.2 } else { 2.5 };
                for &(x, y) in &tops {
                    let pt = point(px(x), px(y));
                    paint_dot(window, pt, r + 1.2, ink.surface);
                    paint_dot(window, pt, r, trace.color);
                }
            }
        }
    }

    // Prominent ringed active dots on hover.
    if let Some(idx) = hovered {
        for trace in traces {
            if let Some((_, top)) = trace.points.get(idx).copied().flatten() {
                let (x, y) = at_xy(idx, top);
                let pt = point(px(x), px(y));
                paint_dot(window, pt, 5.2, ink.surface);
                paint_dot(window, pt, 3.4, trace.color);
            }
        }
    }
}

/// One cubic Bézier segment `(c1, c2, end)` in pixel coordinates.
type CubicSeg = ((f32, f32), (f32, f32), (f32, f32));

/// Compute Fritsch-Carlson / Steffen monotone cubic Bézier segments `(c1, c2, end)` for points
/// with strictly increasing `x`. Guarantees the curve never overshoots `[min(y_i, y_{i+1}), max(y_i, y_{i+1})]`.
fn monotone_cubic_segments(points: &[(f32, f32)]) -> Vec<CubicSeg> {
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }
    if n == 2 {
        let (p0, p1) = (points[0], points[1]);
        let dx = (p1.0 - p0.0) / 3.;
        let dy = (p1.1 - p0.1) / 3.;
        return vec![((p0.0 + dx, p0.1 + dy), (p1.0 - dx, p1.1 - dy), p1)];
    }

    let mut h = Vec::with_capacity(n - 1);
    let mut s = Vec::with_capacity(n - 1);
    for i in 0..n - 1 {
        let dx = points[i + 1].0 - points[i].0;
        let dy = points[i + 1].1 - points[i].1;
        h.push(dx);
        s.push(if dx.abs() > 1e-6 { dy / dx } else { 0. });
    }

    let sign = |v: f32| -> f32 {
        if v > 0. {
            1.
        } else if v < 0. {
            -1.
        } else {
            0.
        }
    };

    let mut m = vec![0f32; n];
    // Interior tangents via Steffen's monotonicity-preserving formula (same as d3.curveMonotoneX).
    for i in 1..n - 1 {
        let (s0, s1) = (s[i - 1], s[i]);
        let (h0, h1) = (h[i - 1], h[i]);
        if s0 * s1 <= 0. || (h0 + h1).abs() <= 1e-6 {
            m[i] = 0.;
        } else {
            let p = (s0 * h1 + s1 * h0) / (h0 + h1);
            m[i] = (sign(s0) + sign(s1)) * s0.abs().min(s1.abs()).min(0.5 * p.abs());
        }
    }

    // Endpoint tangents clamped to preserve monotonicity.
    let endpoint_slope = |secant: f32, neighbor: f32| -> f32 {
        if secant == 0. {
            return 0.;
        }
        let raw = (3. * secant - neighbor) * 0.5;
        if raw * secant <= 0. {
            0.
        } else if raw.abs() > 3. * secant.abs() {
            3. * secant
        } else {
            raw
        }
    };
    m[0] = endpoint_slope(s[0], m[1]);
    m[n - 1] = endpoint_slope(s[n - 2], m[n - 2]);

    (0..n - 1)
        .map(|i| {
            let p0 = points[i];
            let p1 = points[i + 1];
            let dx = h[i] / 3.;
            let c1 = (p0.0 + dx, p0.1 + dx * m[i]);
            let c2 = (p1.0 - dx, p1.1 - dx * m[i + 1]);
            (c1, c2, p1)
        })
        .collect()
}

/// Midpoint step vertices (`d3.curveStep`) in forward order for `points`.
fn step_midpoint_vertices(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut out = Vec::with_capacity(points.len().saturating_mul(3));
    if let Some(&first) = points.first() {
        out.push(first);
    }
    for w in points.windows(2) {
        let (p1, p2) = (w[0], w[1]);
        let mid_x = (p1.0 + p2.0) * 0.5;
        out.push((mid_x, p1.1));
        out.push((mid_x, p2.1));
        out.push(p2);
    }
    out
}

/// Continues `path` from `points[0]` forward through `points[points.len() - 1]`.
fn trace_curve_forward(path: &mut PathBuilder, points: &[(f32, f32)], curve: Curve) {
    match curve {
        Curve::Linear => {
            for &(x, y) in points.iter().skip(1) {
                path.line_to(point(px(x), px(y)));
            }
        }
        Curve::Step => {
            for &(x, y) in step_midpoint_vertices(points).iter().skip(1) {
                path.line_to(point(px(x), px(y)));
            }
        }
        Curve::Natural => {
            for (c1, c2, end) in monotone_cubic_segments(points) {
                path.cubic_bezier_to(point(px(end.0), px(end.1)), point(px(c1.0), px(c1.1)), point(px(c2.0), px(c2.1)));
            }
        }
    }
}

/// Continues `path` from `points[points.len() - 1]` backward through `points[0]`, tracing the
/// exact mathematical reverse of [`trace_curve_forward`] so stacked area bands share identical
/// boundaries with zero gaps or overlaps.
fn trace_curve_reverse(path: &mut PathBuilder, points: &[(f32, f32)], curve: Curve) {
    match curve {
        Curve::Linear => {
            for &(x, y) in points.iter().rev().skip(1) {
                path.line_to(point(px(x), px(y)));
            }
        }
        Curve::Step => {
            for &(x, y) in step_midpoint_vertices(points).iter().rev().skip(1) {
                path.line_to(point(px(x), px(y)));
            }
        }
        Curve::Natural => {
            let segs = monotone_cubic_segments(points);
            for (i, (c1, c2, _end)) in segs.into_iter().enumerate().rev() {
                let start = points[i];
                path.cubic_bezier_to(
                    point(px(start.0), px(start.1)),
                    point(px(c2.0), px(c2.1)),
                    point(px(c1.0), px(c1.1)),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_cubic_y(p0: (f32, f32), c1: (f32, f32), c2: (f32, f32), p1: (f32, f32), t: f32) -> f32 {
        let u = 1. - t;
        u * u * u * p0.1 + 3. * u * u * t * c1.1 + 3. * u * t * t * c2.1 + t * t * t * p1.1
    }

    #[test]
    fn monotone_cubic_never_overshoots_zero_on_non_negative_series() {
        // Classic Catmull-Rom overshoot case: sharp drop to 0 followed by flat 0 or rebound.
        let pts = [(0., 0.), (10., 100.), (20., 0.), (30., 0.), (40., 80.), (50., 0.)];
        let segs = monotone_cubic_segments(&pts);
        assert_eq!(segs.len(), pts.len() - 1);
        for (i, (c1, c2, end)) in segs.into_iter().enumerate() {
            let start = pts[i];
            let lo = start.1.min(end.1);
            let hi = start.1.max(end.1);
            for step in 0..=40 {
                let t = step as f32 / 40.;
                let y = eval_cubic_y(start, c1, c2, end, t);
                assert!(y >= lo - 1e-4 && y <= hi + 1e-4, "segment {i} overshot [{lo}, {hi}] at t={t}: y={y}");
            }
        }
    }

    #[test]
    fn step_stacked_area_base_matches_lower_series_top_exactly() {
        // Series A top == Series B base; reversing Series B base must trace the exact same
        // midpoint-step vertices as Series A top in reverse.
        let boundary = [(0., 10.), (20., 40.), (40., 25.), (60., 50.)];
        let forward = step_midpoint_vertices(&boundary);
        let reversed_from_forward: Vec<_> = forward.iter().copied().rev().collect();
        // Verify midpoint X coordinates sit halfway between adjacent points.
        assert_eq!(forward[1], (10., 10.));
        assert_eq!(forward[2], (10., 40.));
        assert_eq!(forward[3], (20., 40.));
        // Reversing the forward vertices starts at the last point and ends at the first,
        // stepping at the exact same midpoints (50, 30, 10).
        assert_eq!(reversed_from_forward.first(), Some(&(60., 50.)));
        assert_eq!(reversed_from_forward.last(), Some(&(0., 10.)));
        assert_eq!(reversed_from_forward[1], (50., 50.));
        assert_eq!(reversed_from_forward[2], (50., 25.));
    }
}

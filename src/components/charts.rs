//! OpenUI chart adapter: maps OpenUI Lang's chart components and streaming `Props` onto
//! [`openui_gpui_charts`].
//!
//! Registers all 9 chart types (`BarChart`, `HorizontalBarChart`, `LineChart`, `AreaChart`,
//! `RadarChart`, `PieChart`, `RadialChart`, `SingleStackedBarChart`, `ScatterChart`) plus the
//! 4 data carriers (`Series`, `Slice`, `ScatterSeries`, `Point`), which draw nothing on their own.

use gpui::{AnyElement, IntoElement as _, ParentElement as _, SharedString, Styled as _, div, px};
use gpui_component::{ActiveTheme as _, skeleton::Skeleton};
use openui_gpui_charts::{
    AreaChart, BarChart, BarVariant, ChartState, CurveKind, HorizontalBarChart, LineChart, PieAppearance, PieChart,
    PieVariant, RadarChart, RadialChart, ScatterChart, ScatterPoint, ScatterSeries, Series, SingleStackedBarChart,
    Slice,
};
use openui_gpui_lang::{Element, Value, js};

use crate::render::{Props, Registry, RenderCx};

const DEFAULT_CARTESIAN_HEIGHT: f32 = 240.;
const DEFAULT_RADAR_HEIGHT: f32 = 280.;
const DEFAULT_SCATTER_HEIGHT: f32 = 260.;
const AXIS_AND_LEGEND: f32 = 48.;
const PIE_DIAMETER: f32 = 200.;
const PIE_POP_OUT: f32 = 6.;

pub(crate) fn register(registry: &mut Registry) {
    registry
        .register("BarChart", bar_chart)
        .register("HorizontalBarChart", horizontal_bar_chart)
        .register("LineChart", line_chart)
        .register("AreaChart", area_chart)
        .register("RadarChart", radar_chart)
        .register("PieChart", pie_chart)
        .register("RadialChart", radial_chart)
        .register("SingleStackedBarChart", single_stacked_bar)
        .register("ScatterChart", scatter_chart);
    // Data carriers: their chart reads them. Standing alone they draw nothing, as in OpenUI.
    for name in ["Series", "Slice", "ScatterSeries", "Point"] {
        registry.register(name, |_, _| gpui::Empty.into_any_element());
    }
}

/// A value as a number, or `None` when missing (null, NaN, empty or non-numeric text). OpenUI's
/// `toChartNumber`: booleans plot as 1/0, numeric strings as their number.
fn num(value: &Value) -> Option<f64> {
    match value {
        Value::Num(n) => n.is_finite().then_some(*n),
        Value::Bool(b) => Some(if *b { 1. } else { 0. }),
        Value::Str(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    }
}

/// A category label: text as written, a number/bool as JavaScript prints it, empty for the rest.
fn label(value: &Value) -> SharedString {
    match value {
        Value::Str(s) => s.clone().into(),
        Value::Num(_) | Value::Bool(_) => js::to_string(value).into(),
        _ => SharedString::default(),
    }
}

/// Extract 2D chart `labels` and `series` from either `Series(...)` elements or tabular query rows
/// (`labels` = column names, `series` = `[[category, v1, v2], ...]`).
fn table_of(props: Props) -> (Vec<SharedString>, Vec<Series>) {
    let labels = props.list("labels");
    let series = props.list("series");
    if let Some(Value::List(_)) = series.first() {
        let rows: Vec<&[Value]> = series
            .iter()
            .map(|row| match row {
                Value::List(cells) => cells.as_slice(),
                _ => &[],
            })
            .collect();
        let out_labels = rows.iter().map(|row| row.first().map(label).unwrap_or_default()).collect();
        let out_series = labels
            .iter()
            .skip(1)
            .map(label)
            .enumerate()
            .map(|(i, name)| Series::new(name, rows.iter().map(|row| row.get(i + 1).and_then(num)).collect()))
            .collect();
        return (out_labels, out_series);
    }
    let out_labels = labels.iter().map(label).collect();
    let out_series = props
        .elements("series")
        .enumerate()
        .map(|(i, s)| {
            let p = Props::of(s);
            Series::new(
                p.text("category").unwrap_or_else(|| format!("Series {}", i + 1).into()),
                p.list("values").iter().map(num).collect(),
            )
        })
        .collect();
    (out_labels, out_series)
}

fn table_is_empty(labels: &[SharedString], series: &[Series]) -> bool {
    labels.is_empty() && series.iter().all(|s| s.values.is_empty())
}

/// Extract slices from `labels`/`values` arrays, or `Slice(...)` elements in `labels`.
/// Pending/missing values are encoded as `f64::NAN` so the legend displays `"…"` while streaming.
fn slices_of(props: Props) -> Vec<Slice> {
    let values = props.list("values");
    if values.is_empty() {
        props
            .elements("labels")
            .map(|s| {
                let p = Props::of(s);
                Slice::new(p.text("category").unwrap_or_default(), p.get("value").and_then(num).unwrap_or(f64::NAN))
            })
            .collect()
    } else {
        let labels = props.list("labels");
        (0..labels.len().max(values.len()))
            .map(|i| {
                Slice::new(
                    labels.get(i).map(label).unwrap_or_default(),
                    values.get(i).and_then(num).unwrap_or(f64::NAN),
                )
            })
            .collect()
    }
}

/// The props of an element, or the fields of an object written in its place.
fn fields(value: &Value) -> Option<Props<'_>> {
    match value {
        Value::Element(el) => Some(Props::of(el)),
        Value::Map(map) => Some(Props(map)),
        _ => None,
    }
}

/// Extract scatter datasets, keeping only points whose `x` and `y` have both arrived.
fn scatter_of(props: Props) -> Vec<ScatterSeries> {
    props
        .list("datasets")
        .iter()
        .filter_map(fields)
        .enumerate()
        .map(|(i, ds)| {
            let name = ds.text("name").unwrap_or_else(|| format!("Series {}", i + 1).into());
            let points = ds
                .list("points")
                .iter()
                .filter_map(fields)
                .filter_map(|p| {
                    let x = p.get("x").and_then(num)?;
                    let y = p.get("y").and_then(num)?;
                    Some(ScatterPoint { x, y, z: p.get("z").and_then(num) })
                })
                .collect();
            ScatterSeries::new(name, points)
        })
        .collect()
}

fn plot_height(props: Props, default: f32) -> f32 {
    props.num("height").map(|h| h as f32).filter(|h| h.is_finite()).map_or(default, |h| h.clamp(100., 800.))
}

fn bar_variant(props: Props) -> BarVariant {
    if props.str("variant") == Some("stacked") { BarVariant::Stacked } else { BarVariant::Grouped }
}

fn curve_kind(props: Props) -> CurveKind {
    match props.str("variant") {
        Some("linear") => CurveKind::Linear,
        Some("step") => CurveKind::Step,
        _ => CurveKind::Natural,
    }
}

fn no_data(rcx: &RenderCx, height: f32) -> AnyElement {
    if rcx.loading() {
        return Skeleton::new().w_full().h(px(height)).rounded_md().into_any_element();
    }
    div()
        .w_full()
        .py_6()
        .text_center()
        .text_sm()
        .text_color(rcx.cx.theme().muted_foreground)
        .child("No data to chart")
        .into_any_element()
}

fn bar_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let (labels, series) = table_of(props);
    let height = plot_height(props, DEFAULT_CARTESIAN_HEIGHT);
    if table_is_empty(&labels, &series) {
        return no_data(rcx, height + AXIS_AND_LEGEND);
    }
    let state = rcx.use_state(|_, _| ChartState::default());
    let mut chart = BarChart::new(labels, series).variant(bar_variant(props)).height(height);
    if let Some(l) = props.text("xLabel") {
        chart = chart.x_label(l);
    }
    if let Some(l) = props.text("yLabel") {
        chart = chart.y_label(l);
    }
    chart.render(rcx.id("chart"), &state, rcx.cx)
}

fn horizontal_bar_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let (labels, series) = table_of(props);
    if table_is_empty(&labels, &series) {
        return no_data(rcx, DEFAULT_CARTESIAN_HEIGHT + AXIS_AND_LEGEND);
    }
    let state = rcx.use_state(|_, _| ChartState::default());
    let mut chart = HorizontalBarChart::new(labels, series).variant(bar_variant(props));
    if let Some(l) = props.text("xLabel") {
        chart = chart.x_label(l);
    }
    if let Some(l) = props.text("yLabel") {
        chart = chart.y_label(l);
    }
    chart.render(rcx.id("chart"), &state, rcx.cx)
}

fn line_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let (labels, series) = table_of(props);
    let height = plot_height(props, DEFAULT_CARTESIAN_HEIGHT);
    if table_is_empty(&labels, &series) {
        return no_data(rcx, height + AXIS_AND_LEGEND);
    }
    let state = rcx.use_state(|_, _| ChartState::default());
    let mut chart = LineChart::new(labels, series).curve(curve_kind(props)).height(height);
    if let Some(l) = props.text("xLabel") {
        chart = chart.x_label(l);
    }
    if let Some(l) = props.text("yLabel") {
        chart = chart.y_label(l);
    }
    chart.render(rcx.id("chart"), &state, rcx.cx)
}

fn area_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let (labels, series) = table_of(props);
    let height = plot_height(props, DEFAULT_CARTESIAN_HEIGHT);
    if table_is_empty(&labels, &series) {
        return no_data(rcx, height + AXIS_AND_LEGEND);
    }
    let state = rcx.use_state(|_, _| ChartState::default());
    let mut chart = AreaChart::new(labels, series).curve(curve_kind(props)).height(height);
    if let Some(l) = props.text("xLabel") {
        chart = chart.x_label(l);
    }
    if let Some(l) = props.text("yLabel") {
        chart = chart.y_label(l);
    }
    chart.render(rcx.id("chart"), &state, rcx.cx)
}

fn radar_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let (labels, series) = table_of(props);
    let height = plot_height(props, DEFAULT_RADAR_HEIGHT);
    if table_is_empty(&labels, &series) {
        return no_data(rcx, height);
    }
    let state = rcx.use_state(|_, _| ChartState::default());
    RadarChart::new(labels, series).height(height).render(rcx.id("chart"), &state, rcx.cx)
}

fn pie_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let slices = slices_of(props);
    let semi = props.str("appearance") == Some("semiCircular");
    if slices.is_empty() {
        let h = if semi { PIE_DIAMETER / 2. + PIE_POP_OUT + 8. } else { PIE_DIAMETER + PIE_POP_OUT * 2. };
        return no_data(rcx, h);
    }
    let state = rcx.use_state(|_, _| ChartState::default());
    let variant = if props.str("variant") == Some("donut") { PieVariant::Donut } else { PieVariant::Pie };
    let appearance = if semi { PieAppearance::SemiCircular } else { PieAppearance::Circular };
    PieChart::new(slices).variant(variant).appearance(appearance).render(rcx.id("chart"), &state, rcx.cx)
}

fn radial_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let slices = slices_of(Props::of(el));
    if slices.is_empty() {
        return no_data(rcx, PIE_DIAMETER);
    }
    let state = rcx.use_state(|_, _| ChartState::default());
    RadialChart::new(slices).render(rcx.id("chart"), &state, rcx.cx)
}

fn single_stacked_bar(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let slices = slices_of(Props::of(el));
    if slices.is_empty() {
        return no_data(rcx, 24.);
    }
    let state = rcx.use_state(|_, _| ChartState::default());
    SingleStackedBarChart::new(slices).render(rcx.id("chart"), &state, rcx.cx)
}

fn scatter_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let datasets = scatter_of(props);
    if !datasets.iter().any(|s| !s.points.is_empty()) {
        return no_data(rcx, DEFAULT_SCATTER_HEIGHT + AXIS_AND_LEGEND);
    }
    let state = rcx.use_state(|_, _| ChartState::default());
    let mut chart = ScatterChart::new(datasets);
    if let Some(l) = props.text("xLabel") {
        chart = chart.x_label(l);
    }
    if let Some(l) = props.text("yLabel") {
        chart = chart.y_label(l);
    }
    chart.render(rcx.id("chart"), &state, rcx.cx)
}

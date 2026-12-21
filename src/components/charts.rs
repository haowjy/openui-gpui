//! OpenUI chart adapter: maps OpenUI Lang's chart components and streaming `Props` onto
//! [`crate::charts`], which draws them.
//!
//! Registers all 9 chart types (`BarChart`, `HorizontalBarChart`, `LineChart`, `AreaChart`,
//! `RadarChart`, `PieChart`, `RadialChart`, `SingleStackedBarChart`, `ScatterChart`) plus the
//! 4 data carriers (`Series`, `Slice`, `ScatterSeries`, `Point`), which draw nothing on their own.

use gpui::{AnyElement, IntoElement as _, SharedString, prelude::FluentBuilder as _};
use openui_gpui_lang::{Element, Value, js};

use crate::{
    charts::{
        AreaChart, BarChart, CurveKind, LineChart, PieChart, RadarChart, RadialChart, ScatterChart, ScatterPoint,
        ScatterSeries, Series, SingleStackedBarChart, Slice,
    },
    render::{Props, Registry, RenderCx},
};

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
            .map(|(i, name)| Series::new(name, rows.iter().map(|row| row.get(i + 1).and_then(num))))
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
                p.list("values").iter().map(num),
            )
        })
        .collect();
    (out_labels, out_series)
}

/// Extract slices from `labels`/`values` arrays, or `Slice(...)` elements in `labels`. A value
/// still streaming is `None`, which the legend shows as `…`.
fn slices_of(props: Props) -> Vec<Slice> {
    let values = props.list("values");
    if values.is_empty() {
        props
            .elements("labels")
            .map(|s| {
                let p = Props::of(s);
                Slice::new(p.text("category").unwrap_or_default(), p.get("value").and_then(num))
            })
            .collect()
    } else {
        let labels = props.list("labels");
        (0..labels.len().max(values.len()))
            .map(|i| Slice::new(labels.get(i).map(label).unwrap_or_default(), values.get(i).and_then(num)))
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
            let points = ds.list("points").iter().filter_map(fields).filter_map(|p| {
                let x = p.get("x").and_then(num)?;
                let y = p.get("y").and_then(num)?;
                Some(ScatterPoint::new(x, y).sized(p.get("z").and_then(num)))
            });
            ScatterSeries::new(name, points)
        })
        .collect()
}

/// The `height` prop, when it is a number (the chart clamps it).
fn height(props: Props) -> Option<f32> {
    props.num("height").map(|h| h as f32)
}

fn curve(props: Props) -> CurveKind {
    match props.str("variant") {
        Some("linear") => CurveKind::Linear,
        Some("step") => CurveKind::Step,
        // OpenUI's "natural" is drawn as a monotone cubic, which never overshoots a point.
        _ => CurveKind::Monotone,
    }
}

fn bar_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    bars(el, rcx, false)
}

fn horizontal_bar_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    bars(el, rcx, true)
}

fn bars(el: &Element, rcx: &mut RenderCx, horizontal: bool) -> AnyElement {
    let props = Props::of(el);
    let (labels, series) = table_of(props);
    BarChart::new(labels, series)
        .id(rcx.id("chart"))
        .loading(rcx.loading())
        .when(props.str("variant") == Some("stacked"), |c| c.stacked())
        .when(horizontal, |c| c.horizontal())
        .when_some(height(props), |c, h| c.height(h))
        .x_label(props.text("xLabel"))
        .y_label(props.text("yLabel"))
        .into_any_element()
}

fn line_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let (labels, series) = table_of(props);
    LineChart::new(labels, series)
        .id(rcx.id("chart"))
        .loading(rcx.loading())
        .curve(curve(props))
        .when_some(height(props), |c, h| c.height(h))
        .x_label(props.text("xLabel"))
        .y_label(props.text("yLabel"))
        .into_any_element()
}

fn area_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let (labels, series) = table_of(props);
    AreaChart::new(labels, series)
        .id(rcx.id("chart"))
        .loading(rcx.loading())
        .curve(curve(props))
        .when_some(height(props), |c, h| c.height(h))
        .x_label(props.text("xLabel"))
        .y_label(props.text("yLabel"))
        .into_any_element()
}

fn radar_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let (labels, series) = table_of(props);
    RadarChart::new(labels, series)
        .id(rcx.id("chart"))
        .loading(rcx.loading())
        .when_some(height(props), |c, h| c.height(h))
        .into_any_element()
}

fn pie_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    PieChart::new(slices_of(props))
        .id(rcx.id("chart"))
        .loading(rcx.loading())
        .when(props.str("variant") == Some("donut"), |c| c.donut())
        .when(props.str("appearance") == Some("semiCircular"), |c| c.semicircle())
        .into_any_element()
}

fn radial_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    RadialChart::new(slices_of(Props::of(el))).id(rcx.id("chart")).loading(rcx.loading()).into_any_element()
}

fn single_stacked_bar(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    SingleStackedBarChart::new(slices_of(Props::of(el))).id(rcx.id("chart")).loading(rcx.loading()).into_any_element()
}

fn scatter_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    ScatterChart::new(scatter_of(props))
        .id(rcx.id("chart"))
        .loading(rcx.loading())
        .when_some(height(props), |c, h| c.height(h))
        .x_label(props.text("xLabel"))
        .y_label(props.text("yLabel"))
        .into_any_element()
}

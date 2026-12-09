//! `ScatterChart`: named datasets of x/y points, sized by `z` when given.

use gpui::{
    AnyElement, Hsla, InteractiveElement as _, IntoElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _, px, relative,
};
use openui_gpui_lang::{Element, Value};

use super::{Axis, Frame, Ink, XTickWidth, format_value, no_data, num, series_color, tooltip};
use crate::render::{Props, Registry, RenderCx};

pub(super) fn register(registry: &mut Registry) {
    registry.register("ScatterChart", scatter_chart);
}

const HEIGHT: f32 = 260.;

struct Dataset {
    name: SharedString,
    points: Vec<(f64, f64, Option<f64>)>,
}

/// The props of an element, or the fields of an object written in its place.
fn fields(value: &Value) -> Option<Props<'_>> {
    match value {
        Value::Element(el) => Some(Props::of(el)),
        Value::Map(map) => Some(Props(map)),
        _ => None,
    }
}

/// The datasets, each keeping only points whose x and y have both arrived.
fn datasets(props: Props) -> Vec<Dataset> {
    props
        .list("datasets")
        .iter()
        .filter_map(fields)
        .enumerate()
        .map(|(i, ds)| Dataset {
            name: ds.text("name").unwrap_or_else(|| format!("Series {}", i + 1).into()),
            points: ds
                .list("points")
                .iter()
                .filter_map(fields)
                .filter_map(|p| {
                    let (x, y) = (p.get("x").and_then(num)?, p.get("y").and_then(num)?);
                    Some((x, y, p.get("z").and_then(num)))
                })
                .collect(),
        })
        .collect()
}

fn scatter_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let sets = datasets(props);
    let all = || sets.iter().flat_map(|s| s.points.iter());
    if all().next().is_none() {
        return no_data(rcx, HEIGHT + 48.);
    }
    let extent = |f: fn(&(f64, f64, Option<f64>)) -> f64| {
        all().map(f).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)))
    };
    let (x_lo, x_hi) = extent(|p| p.0);
    let (y_lo, y_hi) = extent(|p| p.1);
    // Like Recharts' number axes, start at zero unless the data goes below it.
    let x = Axis::new(x_lo.min(0.), x_hi, 6);
    let y = Axis::new(y_lo.min(0.), y_hi, 5);
    let z_max = all().filter_map(|p| p.2).fold(0f64, f64::max);
    let ink = Ink::of(rcx.cx);

    let dots: Vec<AnyElement> = sets
        .iter()
        .enumerate()
        .flat_map(|(s, set)| set.points.iter().enumerate().map(move |(i, p)| (s, i, set, *p)))
        .map(|(s, i, set, (px_, py, pz))| {
            let color: Hsla = series_color(s, rcx.cx);
            // Area, not radius, follows z.
            let d = match pz {
                Some(z) if z_max > 0. => 6. + 14. * (z.max(0.) / z_max).sqrt() as f32,
                _ => 9.,
            };
            let mut text = format!("{}: {}, {}", set.name, format_value(px_), format_value(py));
            if let Some(z) = pz {
                text.push_str(&format!(" ({})", format_value(z)));
            }
            div()
                .id(rcx.id(&format!("point.{s}.{i}")))
                .absolute()
                .left(relative(x.frac(px_)))
                .top(relative(1. - y.frac(py)))
                .ml(px(-d / 2.))
                .mt(px(-d / 2.))
                .size(px(d))
                .rounded_full()
                .bg(color.opacity(0.85))
                .when(pz.is_some(), |d| d.border_1().border_color(ink.surface))
                .tooltip(tooltip(text))
                .into_any_element()
        })
        .collect();

    Frame {
        height: HEIGHT,
        y_labels: true,
        x_ticks: x.ticks.iter().map(|t| (x.frac(*t), format_value(*t).into())).collect(),
        x_tick_width: XTickWidth::Fixed(64.),
        x_grid: true,
        y,
        x_title: props.text("xLabel"),
        y_title: props.text("yLabel"),
        legend: sets.iter().enumerate().map(|(s, set)| (set.name.clone(), series_color(s, rcx.cx))).collect(),
    }
    .render(dots, ink)
}

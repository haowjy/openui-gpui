//! `PieChart` (pie, donut, semicircle), `RadialChart`, `SingleStackedBarChart`: parts of a
//! whole, each beside a legend that carries the values, so no slice is told by colour alone.

use std::f32::consts::{PI, TAU};

use gpui::{
    AnyElement, Bounds, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, canvas, div, px, relative, size,
};
use gpui_component::{
    h_flex,
    plot::shape::{Arc, ArcData},
    v_flex,
};
use openui_lang::Element;

use super::{Ink, Slices, format_value, no_data, series_color, tooltip};
use crate::render::{Props, Registry, RenderCx};

pub(super) fn register(registry: &mut Registry) {
    registry
        .register("PieChart", pie_chart)
        .register("RadialChart", radial_chart)
        .register("SingleStackedBarChart", single_stacked_bar);
}

/// The diameter of a pie or radial chart.
const DIAMETER: f32 = 200.;

/// A drawing beside its legend, wrapping under it when the row is narrow.
fn with_legend(chart: impl gpui::IntoElement, slices: &Slices, shares: bool, rcx: &RenderCx) -> AnyElement {
    h_flex()
        .w_full()
        .flex_wrap()
        .justify_center()
        .items_center()
        .gap_x_8()
        .gap_y_4()
        .child(chart)
        .child(slices.legend(shares, rcx))
        .into_any_element()
}

fn pie_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let slices = Slices::of(props);
    let semi = props.str("appearance") == Some("semiCircular");
    let height = if semi { DIAMETER / 2. + 8. } else { DIAMETER };
    if slices.is_empty() {
        return no_data(el, rcx, height);
    }
    let donut = props.str("variant") == Some("donut");
    let (start, sweep) = if semi { (-PI / 2., PI) } else { (0., TAU) };
    let total = slices.total() as f32;
    // Slices as (colour, start, end) angles, 0 at 12 o'clock, clockwise.
    let mut at = start;
    let arcs: Vec<(Hsla, f32, f32)> = slices
        .0
        .iter()
        .enumerate()
        .filter_map(|(i, (_, v))| {
            let v = v.filter(|v| *v > 0.)? as f32;
            let end = at + sweep * v / total;
            let arc = (series_color(i, rcx.cx), at, end);
            at = end;
            Some(arc)
        })
        .collect();
    let outer = DIAMETER / 2.;
    let inner = if donut { outer * 0.6 } else { 0. };
    // Nothing above zero yet: the empty outline holds the chart's place.
    let track = Ink::of(rcx.cx).track;
    let drawing = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            // The circle's centre is the canvas centre, or its bottom edge for a semicircle.
            let square = Bounds::new(bounds.origin, size(px(DIAMETER), px(DIAMETER)));
            let shape = Arc::new().inner_radius(inner).outer_radius(outer);
            if arcs.is_empty() {
                shape.paint(&ArcData::new(&(), 0, 0., start, start + sweep), track, &square, window);
            }
            for (i, (color, a, b)) in arcs.iter().enumerate() {
                let mut arc = ArcData::new(&(), i, 0., *a, *b);
                arc.pad_angle = if arcs.len() > 1 { 0.012 } else { 0. };
                shape.paint(&arc, *color, &square, window);
            }
        },
    )
    .w(px(DIAMETER))
    .h(px(height));
    let center = (donut && !semi).then(|| {
        v_flex()
            .absolute()
            .top_0()
            .left_0()
            .size(px(DIAMETER))
            .items_center()
            .justify_center()
            .child(div().text_xl().font_weight(gpui::FontWeight::SEMIBOLD).child(format_value(total as f64)))
            .child(div().text_xs().text_color(Ink::of(rcx.cx).muted).child("Total"))
    });
    with_legend(
        div().relative().flex_none().w(px(DIAMETER)).h(px(height)).child(drawing).children(center),
        &slices,
        true,
        rcx,
    )
}

fn radial_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let slices = Slices::of(props);
    if slices.is_empty() {
        return no_data(el, rcx, DIAMETER);
    }
    let max = slices.0.iter().filter_map(|(_, v)| *v).fold(0f64, f64::max);
    let track = Ink::of(rcx.cx).track;
    // One ring per slice, outermost first, sweeping its share of the largest value.
    let n = slices.0.len();
    let outer = DIAMETER / 2.;
    let hole = outer * 0.25;
    let ring = (outer - hole) / n as f32;
    let rings: Vec<(Hsla, f32, f32, f32)> = slices
        .0
        .iter()
        .enumerate()
        .map(|(i, (_, v))| {
            let r1 = outer - ring * i as f32;
            let r0 = r1 - ring * 0.72;
            let sweep = match v {
                Some(v) if max > 0. => (v.max(0.) / max) as f32 * TAU,
                _ => 0.,
            };
            (series_color(i, rcx.cx), r0, r1, sweep)
        })
        .collect();
    let drawing = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            for (i, (color, r0, r1, sweep)) in rings.iter().enumerate() {
                let shape = Arc::new().inner_radius(*r0).outer_radius(*r1);
                shape.paint(&ArcData::new(&(), i, 0., 0., TAU), track, &bounds, window);
                if *sweep > 0. {
                    shape.paint(&ArcData::new(&(), i, 0., 0., *sweep), *color, &bounds, window);
                }
            }
        },
    )
    .flex_none()
    .size(px(DIAMETER));
    // Rings measure against the largest value, so a share of the total would mislead.
    with_legend(drawing, &slices, false, rcx)
}

fn single_stacked_bar(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let slices = Slices::of(props);
    if slices.is_empty() {
        return no_data(el, rcx, 24.);
    }
    let total = slices.total();
    let track = Ink::of(rcx.cx).track;
    let segments = slices.0.iter().enumerate().filter_map(|(i, (name, v))| {
        let v = v.filter(|v| *v > 0.)?;
        Some(
            div()
                .id(rcx.id(&format!("segment.{i}")))
                .h_full()
                .w(relative((v / total) as f32))
                .bg(series_color(i, rcx.cx))
                .tooltip(tooltip(format!("{name}: {} · {:.0}%", format_value(v), v / total * 100.))),
        )
    });
    v_flex()
        .w_full()
        .gap_3()
        .child(h_flex().w_full().h(px(20.)).gap(px(2.)).rounded(px(4.)).overflow_hidden().bg(track).children(segments))
        .child(h_flex().w_full().flex_wrap().gap_x_4().gap_y_1().text_xs().children(slices.0.iter().enumerate().map(
            |(i, (name, v))| {
                let muted = Ink::of(rcx.cx).muted;
                h_flex()
                    .gap_1p5()
                    .child(super::swatch(series_color(i, rcx.cx)))
                    .child(name.clone())
                    .child(div().text_color(muted).child(v.map_or("…".into(), format_value)))
            },
        )))
        .into_any_element()
}

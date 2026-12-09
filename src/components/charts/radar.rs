//! `RadarChart`: one spoke per category, one polygon per series.

use std::f32::consts::TAU;

use gpui::{
    AnyElement, Hsla, IntoElement as _, ParentElement as _, PathBuilder, Pixels, Point, Styled as _, canvas, div,
    point, px,
};
use gpui_component::v_flex;
use openui_gpui_lang::Element;

use super::{Axis, Ink, Table, legend, no_data, series_color};
use crate::render::{Props, Registry, RenderCx};

pub(super) fn register(registry: &mut Registry) {
    registry.register("RadarChart", radar_chart);
}

/// The web's radius, and the room around it for category labels.
const RADIUS: f32 = 110.;
const LABEL_W: f32 = 110.;
const PAD_X: f32 = LABEL_W + 8.;
const PAD_Y: f32 = 24.;

fn radar_chart(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let table = Table::of(props);
    let n = table.len();
    let side = RADIUS * 2.;
    if n == 0 {
        return no_data(rcx, side + PAD_Y * 2.);
    }
    let ink = Ink::of(rcx.cx);
    let scale =
        Axis::new(0., table.series.iter().flat_map(|s| s.values.iter().flatten()).fold(0f64, |a, b| a.max(*b)), 4);
    let max = scale.hi();
    // Each series' radii as fractions of the web, `None` where a value hasn't arrived.
    let series: Vec<(Hsla, Vec<Option<f32>>)> = table
        .series
        .iter()
        .enumerate()
        .map(|(s, data)| {
            let radii =
                (0..n).map(|i| data.values.get(i).copied().flatten().map(|v| (v.max(0.) / max) as f32)).collect();
            (series_color(s, rcx.cx), radii)
        })
        .collect();
    let levels = scale.ticks.len().saturating_sub(1).max(1);
    let grid = ink.grid;

    let drawing = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let center = bounds.center();
            let spoke = |i: usize, r: f32| -> Point<Pixels> {
                let a = TAU * i as f32 / n as f32;
                point(center.x + px(r * RADIUS * a.sin()), center.y - px(r * RADIUS * a.cos()))
            };
            // The web: a ring per tick and a spoke per category.
            for level in 1..=levels {
                let r = level as f32 / levels as f32;
                let ring: Vec<_> = (0..n.max(3)).map(|i| spoke(i, r)).collect();
                let mut path = PathBuilder::stroke(px(1.));
                path.add_polygon(&ring, true);
                if let Ok(path) = path.build() {
                    window.paint_path(path, grid);
                }
            }
            for i in 0..n {
                let mut path = PathBuilder::stroke(px(1.));
                path.move_to(center);
                path.line_to(spoke(i, 1.));
                if let Ok(path) = path.build() {
                    window.paint_path(path, grid);
                }
            }
            for (color, radii) in &series {
                // Closed and filled once every value is in; until then, the run that has arrived.
                let complete = radii.iter().all(Option::is_some);
                let points: Vec<_> = radii.iter().enumerate().map_while(|(i, r)| r.map(|r| spoke(i, r))).collect();
                if complete && n >= 3 {
                    let mut fill = PathBuilder::fill();
                    fill.add_polygon(&points, true);
                    if let Ok(path) = fill.build() {
                        window.paint_path(path, color.opacity(0.2));
                    }
                }
                if points.len() > 1 {
                    let mut line = PathBuilder::stroke(px(2.));
                    line.add_polygon(&points, complete);
                    if let Ok(path) = line.build() {
                        window.paint_path(path, *color);
                    }
                }
            }
        },
    )
    .absolute()
    .left(px(PAD_X))
    .top(px(PAD_Y))
    .size(px(side));

    // Category labels just past each spoke's end, aligned away from the web.
    let labels = (0..n).map(|i| {
        let a = TAU * i as f32 / n as f32;
        let (x, y) = (PAD_X + RADIUS + (RADIUS + 10.) * a.sin(), PAD_Y + RADIUS - (RADIUS + 10.) * a.cos());
        let label = div().absolute().top(px(y - 8.)).w(px(LABEL_W)).h(px(16.)).truncate().child(table.label(i));
        if a.sin() > 0.3 {
            label.left(px(x))
        } else if a.sin() < -0.3 {
            label.left(px(x - LABEL_W)).text_right()
        } else {
            label.left(px(x - LABEL_W / 2.)).text_center()
        }
    });

    v_flex()
        .w_full()
        .items_center()
        .gap_2()
        .text_xs()
        .text_color(ink.muted)
        .child(div().relative().w(px(side + PAD_X * 2.)).h(px(side + PAD_Y * 2.)).child(drawing).children(labels))
        .children(legend(&table.legend(rcx.cx), ink))
        .into_any_element()
}

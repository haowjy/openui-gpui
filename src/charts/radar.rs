//! [`RadarChart`]: a spoke per category, a polygon per series, broken where a value is missing.

use std::f32::consts::TAU;

use gpui::{
    App, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder, Pixels, Point,
    RenderOnce, SharedString, Size, Styled as _, TextAlign, Window, div, point, px, relative,
};
use gpui_component::{
    plot::label::{PlotLabel, Text, truncate_text_to_width},
    v_flex,
};

use super::{
    Anchor, Common, Ink, Series, Table, axes::Axis, paint_active_dot, paint_dot, plot_canvas, series_color, setters,
    tooltip,
};

const DEFAULT_HEIGHT: f32 = 280.;
const PAD_Y: f32 = 26.;
const LABEL_OFFSET: f32 = 10.;
const LABEL_FONT_SIZE: f32 = 11.;
/// Below three spokes a polygon web is a line or a point, so the rings are drawn as circles.
const CIRCLE_SIDES: usize = 64;

/// A spider chart: one spoke per category label, one polygon per series.
#[derive(IntoElement)]
pub struct RadarChart {
    common: Common,
    table: Table,
}

setters!(RadarChart, [common]);

impl RadarChart {
    /// A spoke per label, a polygon per series.
    #[track_caller]
    pub fn new(
        labels: impl IntoIterator<Item = impl Into<SharedString>>,
        series: impl IntoIterator<Item = Series>,
    ) -> Self {
        Self { common: Common::new(DEFAULT_HEIGHT), table: Table::new(labels, series) }
    }

    /// The chart's height in pixels, clamped to `100..=800`.
    pub fn height(mut self, height: f32) -> Self {
        if height.is_finite() {
            self.common.height = height.clamp(100., 800.);
        }
        self
    }
}

impl RenderOnce for RadarChart {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let n = self.table.len();
        let live = match self.common.state(self.table.has_values(), self.common.height, window, cx) {
            Ok(live) => live,
            Err(placeholder) => return placeholder,
        };
        let Self { common, table } = self;
        let ink = Ink::of(cx);
        let hovered = live.hovered.map(|(i, _)| i).filter(|i| *i < n);
        let max = (0..table.series.len())
            .filter(|s| live.shown(*s))
            .flat_map(|s| (0..n).filter_map(|i| table.value(s, i)).collect::<Vec<_>>())
            .fold(0f64, f64::max);
        let scale = Axis::new(0., max, 4);
        let top = scale.hi();
        let series: Vec<(Hsla, Vec<Option<f32>>)> = (0..table.series.len())
            .filter(|s| live.shown(*s))
            .map(|s| {
                let radii =
                    (0..n).map(|i| table.value(s, i).map(|v| if top > 0. { (v.max(0.) / top) as f32 } else { 0. }));
                (series_color(s, cx), radii.collect())
            })
            .collect();
        let levels = scale.ticks.len().saturating_sub(1).max(1);
        let labels: Vec<SharedString> = (0..n).map(|i| table.label(i)).collect();

        let drawing = plot_canvas(
            &live,
            move |p, size| spoke_at(p, size, n).map(|i| (i, 0)),
            move |bounds, window, cx| {
                let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                if w <= 0. || h <= 0. {
                    return;
                }
                let radius = radar_radius(w, h);
                let center = bounds.center();
                let at = |i: usize, of: usize, r: f32| -> Point<Pixels> {
                    let a = TAU * i as f32 / of as f32;
                    point(center.x + px(r * radius * a.sin()), center.y - px(r * radius * a.cos()))
                };
                let sides = if n < 3 { CIRCLE_SIDES } else { n };
                for level in 1..=levels {
                    let r = level as f32 / levels as f32;
                    let ring: Vec<_> = (0..sides).map(|i| at(i, sides, r)).collect();
                    let mut path = PathBuilder::stroke(px(1.));
                    path.add_polygon(&ring, true);
                    if let Ok(path) = path.build() {
                        window.paint_path(path, ink.grid.opacity(0.75));
                    }
                }
                for i in 0..n {
                    let active = hovered == Some(i);
                    let mut path = PathBuilder::stroke(px(if active { 1.5 } else { 1. }));
                    path.move_to(center);
                    path.line_to(at(i, n, 1.));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, if active { ink.muted.opacity(0.7) } else { ink.grid.opacity(0.75) });
                    }
                }
                for (color, radii) in &series {
                    let present: Vec<bool> = radii.iter().map(Option::is_some).collect();
                    let polygon =
                        |run: &[usize]| run.iter().filter_map(|&i| radii[i].map(|r| at(i, n, r))).collect::<Vec<_>>();
                    let (runs, closed) = match present_runs(&present) {
                        None => (vec![(0..n).collect::<Vec<_>>()], true),
                        Some(runs) => (runs, false),
                    };
                    for run in runs {
                        let pts = polygon(&run);
                        if pts.len() == 1 {
                            paint_dot(window, pts[0], 3.5, *color);
                            continue;
                        }
                        // A closed web fills its polygon; an open run fills its fan from the centre.
                        let shape = if closed { pts.clone() } else { [vec![center], pts.clone()].concat() };
                        if shape.len() >= 3 {
                            let mut area = PathBuilder::fill();
                            area.add_polygon(&shape, true);
                            if let Ok(path) = area.build() {
                                window.paint_path(path, color.opacity(0.2));
                            }
                        }
                        let mut line = PathBuilder::stroke(px(2.));
                        line.add_polygon(&pts, closed && pts.len() >= 3);
                        if let Ok(path) = line.build() {
                            window.paint_path(path, *color);
                        }
                    }
                }
                if let Some(i) = hovered {
                    for (color, radii) in &series {
                        if let Some(r) = radii.get(i).copied().flatten() {
                            paint_active_dot(window, at(i, n, r), *color, ink);
                        }
                    }
                }
                // Category labels just outside each spoke, truncated to the room on their side.
                let texts = labels.iter().enumerate().filter(|(_, t)| !t.is_empty()).map(|(i, text)| {
                    let a = TAU * i as f32 / n as f32;
                    let x = w / 2. + (radius + LABEL_OFFSET) * a.sin();
                    let y = h / 2. - (radius + LABEL_OFFSET) * a.cos() - LABEL_FONT_SIZE * 0.55;
                    let (align, room) = if a.sin() > 0.25 {
                        (TextAlign::Left, (w - x - 4.).max(24.))
                    } else if a.sin() < -0.25 {
                        (TextAlign::Right, (x - 4.).max(24.))
                    } else {
                        (TextAlign::Center, (w - 16.).max(40.))
                    };
                    let active = hovered == Some(i);
                    Text::new(
                        truncate_text_to_width(text, px(LABEL_FONT_SIZE), room, window),
                        point(x, y),
                        if active { ink.foreground } else { ink.muted },
                    )
                    .font_size(px(LABEL_FONT_SIZE))
                    .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .align(align)
                });
                PlotLabel::new(texts.collect()).paint(&bounds, window, cx);
            },
        )
        .size_full();

        let tip = hovered.and_then(|i| {
            let rows = table.tooltip_rows(i, &live, cx);
            // In the top corner opposite the hovered spoke, growing inward.
            let left = (TAU * i as f32 / n as f32).sin() >= 0.;
            let anchor =
                Anchor { x: relative(if left { 0. } else { 1. }), y: px(0.).into(), right: left, down: true, gap: 8. };
            (!rows.is_empty()).then(|| tooltip(anchor, Some(table.label(i)), rows))
        });
        v_flex()
            .id(common.id)
            .w_full()
            .items_center()
            .gap_2()
            .child(div().relative().w_full().h(px(common.height)).child(drawing).children(tip))
            .child(table.legend(&live, cx))
            .into_any_element()
    }
}

/// The spoke nearest a point (relative to the plot), within reach of the web.
fn spoke_at(p: Point<Pixels>, size: Size<Pixels>, n: usize) -> Option<usize> {
    let (w, h) = (f32::from(size.width), f32::from(size.height));
    let (dx, dy) = (f32::from(p.x) - w / 2., f32::from(p.y) - h / 2.);
    if n == 0 || w <= 0. || h <= 0. || dx.hypot(dy) > radar_radius(w, h) + 24. {
        return None;
    }
    let angle = dx.atan2(-dy).rem_euclid(TAU);
    Some((angle / TAU * n as f32).round() as usize % n)
}

/// Splits a series' present/missing mask into runs of present spokes, or `None` when every spoke
/// has a value (a closed polygon). Starts after the first gap so a run wrapping from the last
/// spoke to the first stays whole.
fn present_runs(present: &[bool]) -> Option<Vec<Vec<usize>>> {
    let n = present.len();
    let first_gap = present.iter().position(|&p| !p)?;
    let mut runs: Vec<Vec<usize>> = Vec::new();
    let mut open = false;
    for i in (1..=n).map(|step| (first_gap + step) % n) {
        if present[i] {
            if !open {
                runs.push(Vec::new());
            }
            runs.last_mut().expect("an open run").push(i);
        }
        open = present[i];
    }
    Some(runs)
}

/// A web radius that leaves room for spoke labels on every side.
fn radar_radius(width: f32, height: f32) -> f32 {
    let side_pad = (width * 0.24).clamp(52., 116.);
    ((height - PAD_Y * 2.) / 2.).min((width - side_pad * 2.) / 2.).max(28.)
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;

    #[test]
    fn complete_series_close_their_polygon() {
        assert_eq!(present_runs(&[true, true, true, true]), None);
    }

    #[test]
    fn gaps_split_runs_and_a_run_may_wrap() {
        // Spokes 4, 5, 0 form one run across the wrap; spoke 2 stands alone.
        assert_eq!(present_runs(&[true, false, true, false, true, true]), Some(vec![vec![2], vec![4, 5, 0]]));
        assert_eq!(present_runs(&[false, false, false]), Some(vec![]));
    }

    #[test]
    fn spoke_at_picks_the_nearest_spoke() {
        let plot = size(px(400.), px(280.));
        let at = |x: f32, y: f32| spoke_at(point(px(x), px(y)), plot, 4);
        assert_eq!(at(200., 40.), Some(0)); // straight up
        assert_eq!(at(300., 140.), Some(1)); // right
        assert_eq!(at(200., 250.), Some(2)); // down
        assert_eq!(at(110., 140.), Some(3)); // left
        assert_eq!(at(5., 5.), None); // outside the web
    }
}

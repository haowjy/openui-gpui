//! [`RadarChart`]: one spoke per category, one polygon per series, with null-gap runs and
//! responsive spoke labels.

use std::{f32::consts::TAU, sync::Arc};

use gpui::{
    AnyElement, App, Bounds, ElementId, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement as _,
    MouseMoveEvent, ParentElement as _, PathBuilder, Pixels, Point, SharedString, StatefulInteractiveElement as _,
    Styled as _, TextAlign, Window, canvas, div, fill, point, prelude::FluentBuilder as _, px, size,
};
use gpui_component::{
    plot::label::{PlotLabel, Text, truncate_text_to_width},
    v_flex,
};

use crate::{
    ChartState, Ink, Series, Table, TooltipRow,
    axes::{Axis, format_tooltip_value},
    child_id, clamp_height, empty_chart, floating_tooltip, legend, series_color,
};

const DEFAULT_HEIGHT: f32 = 280.;
const PAD_Y: f32 = 26.;
const LABEL_OFFSET: f32 = 10.;
const LABEL_FONT_SIZE: f32 = 11.;

/// A multi-series radar (spider) chart with responsive spoke labels, null-gap polylines, and
/// spoke hover tooltips.
pub struct RadarChart {
    table: Table,
    height: f32,
}

impl RadarChart {
    /// Creates a new radar chart from spoke `labels` and `series`.
    pub fn new(labels: Vec<SharedString>, series: Vec<Series>) -> Self {
        Self { table: Table::new(labels, series), height: DEFAULT_HEIGHT }
    }

    /// Sets the plot height in pixels (clamped to `100..=800`).
    pub fn height(mut self, height: f32) -> Self {
        self.height = clamp_height(height, DEFAULT_HEIGHT);
        self
    }

    /// Renders the radar chart using caller-owned interactive `state`.
    pub fn render(self, id: impl Into<ElementId>, state: &Entity<ChartState>, cx: &App) -> AnyElement {
        let n = self.table.len();
        if n == 0 {
            return empty_chart(cx);
        }
        let base_id = Arc::new(id.into());
        let (hidden, hovered_spoke, bounds_cell) = {
            let s = state.read(cx);
            (s.hidden().clone(), s.hovered().filter(|&i| i < n), s.bounds())
        };

        let ink = Ink::of(cx);
        let max_val = self
            .table
            .series
            .iter()
            .enumerate()
            .filter(|(s, _)| !hidden.contains(s))
            .flat_map(|(_, data)| data.values.iter().flatten())
            .fold(0f64, |a, b| a.max(*b));
        let scale = Axis::new(0., max_val, 4);
        let max = scale.hi();

        // Visible series' radii as fractions of the web, `None` where a value is missing.
        let series: Vec<(Hsla, Vec<Option<f32>>)> = self
            .table
            .series
            .iter()
            .enumerate()
            .filter(|(s, _)| !hidden.contains(s))
            .map(|(s, data)| {
                let radii = (0..n)
                    .map(|i| {
                        data.values
                            .get(i)
                            .copied()
                            .flatten()
                            .map(|v| if max > 0. { (v.max(0.) / max) as f32 } else { 0. })
                    })
                    .collect();
                (series_color(s, cx), radii)
            })
            .collect();
        let levels = scale.ticks.len().saturating_sub(1).max(1);
        let labels: Vec<SharedString> = (0..n).map(|i| self.table.label(i)).collect();
        let bounds_for_paint = bounds_cell.clone();

        let drawing = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                bounds_for_paint.set(Some(bounds));
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                if w <= 0. || h <= 0. {
                    return;
                }
                let radius = radar_radius(w, h);
                let center = bounds.center();
                let spoke = |i: usize, r: f32| -> Point<Pixels> {
                    let a = TAU * i as f32 / n as f32;
                    point(center.x + px(r * radius * a.sin()), center.y - px(r * radius * a.cos()))
                };

                // Concentric web rings.
                for level in 1..=levels {
                    let r = level as f32 / levels as f32;
                    let ring: Vec<_> = (0..n.max(3)).map(|i| spoke(i, r)).collect();
                    let mut path = PathBuilder::stroke(px(1.));
                    path.add_polygon(&ring, true);
                    if let Ok(path) = path.build() {
                        window.paint_path(path, ink.grid.opacity(0.75));
                    }
                }

                // Spokes, with the hovered spoke highlighted.
                for i in 0..n {
                    let active = hovered_spoke == Some(i);
                    let mut path = PathBuilder::stroke(if active { px(1.5) } else { px(1.) });
                    path.move_to(center);
                    path.line_to(spoke(i, 1.));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, if active { ink.muted.opacity(0.7) } else { ink.grid.opacity(0.75) });
                    }
                }

                // Series polygons, partial runs, and isolated dots.
                for (color, radii) in &series {
                    let present: Vec<bool> = radii.iter().map(Option::is_some).collect();
                    match radar_present_runs(&present) {
                        None => {
                            let pts: Vec<_> =
                                radii.iter().enumerate().filter_map(|(i, r)| r.map(|r| spoke(i, r))).collect();
                            if pts.len() >= 3 {
                                let mut fill_path = PathBuilder::fill();
                                fill_path.add_polygon(&pts, true);
                                if let Ok(path) = fill_path.build() {
                                    window.paint_path(path, color.opacity(0.2));
                                }
                            }
                            if pts.len() > 1 {
                                let mut line = PathBuilder::stroke(px(2.));
                                line.add_polygon(&pts, pts.len() >= 3);
                                if let Ok(path) = line.build() {
                                    window.paint_path(path, *color);
                                }
                            } else if let Some(&pt) = pts.first() {
                                paint_dot(window, pt, 3.5, *color);
                            }
                        }
                        Some(runs) => {
                            for run in runs {
                                let pts: Vec<_> = run.iter().filter_map(|&i| radii[i].map(|r| spoke(i, r))).collect();
                                if pts.len() == 1 {
                                    paint_dot(window, pts[0], 3.5, *color);
                                } else if pts.len() >= 2 {
                                    let mut fan = Vec::with_capacity(pts.len() + 1);
                                    fan.push(center);
                                    fan.extend_from_slice(&pts);
                                    let mut fill_path = PathBuilder::fill();
                                    fill_path.add_polygon(&fan, true);
                                    if let Ok(path) = fill_path.build() {
                                        window.paint_path(path, color.opacity(0.2));
                                    }
                                    let mut line = PathBuilder::stroke(px(2.));
                                    line.add_polygon(&pts, false);
                                    if let Ok(path) = line.build() {
                                        window.paint_path(path, *color);
                                    }
                                }
                            }
                        }
                    }
                }

                // Active ringed dots on the hovered spoke.
                if let Some(idx) = hovered_spoke {
                    for (color, radii) in &series {
                        if let Some(r) = radii.get(idx).copied().flatten() {
                            let pt = spoke(idx, r);
                            paint_dot(window, pt, 5., ink.surface);
                            paint_dot(window, pt, 3.2, *color);
                        }
                    }
                }

                // Responsive category labels positioned just outside each spoke.
                let mut label_items = Vec::with_capacity(n);
                for (i, text) in labels.iter().enumerate() {
                    if text.is_empty() {
                        continue;
                    }
                    let a = TAU * i as f32 / n as f32;
                    let lx = w / 2. + (radius + LABEL_OFFSET) * a.sin();
                    let ly = h / 2. - (radius + LABEL_OFFSET) * a.cos() - LABEL_FONT_SIZE * 0.55;
                    let (align, budget) = if a.sin() > 0.25 {
                        (TextAlign::Left, (w - lx - 4.).max(24.))
                    } else if a.sin() < -0.25 {
                        (TextAlign::Right, (lx - 4.).max(24.))
                    } else {
                        (TextAlign::Center, (w - 16.).max(40.))
                    };
                    let truncated = truncate_text_to_width(text, px(LABEL_FONT_SIZE), budget, window);
                    let active = hovered_spoke == Some(i);
                    label_items.push(
                        Text::new(truncated, point(lx, ly), if active { ink.foreground } else { ink.muted })
                            .font_size(px(LABEL_FONT_SIZE))
                            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .align(align),
                    );
                }
                PlotLabel::new(label_items).paint(&bounds, window, cx);
            },
        )
        .size_full();

        let tooltip_el = hovered_spoke.and_then(|idx| {
            let rows: Vec<TooltipRow> = self
                .table
                .series
                .iter()
                .enumerate()
                .filter(|(s, _)| !hidden.contains(s))
                .map(|(s, data)| {
                    let value = match data.values.get(idx).copied().flatten() {
                        Some(v) => format_tooltip_value(v).into(),
                        None => "—".into(),
                    };
                    TooltipRow { color: Some(series_color(s, cx)), label: data.name.clone(), value }
                })
                .collect();
            if rows.is_empty() {
                return None;
            }
            let a = TAU * idx as f32 / n as f32;
            let card = floating_tooltip(Some(self.table.label(idx)), rows, ink);
            let wrapper = div()
                .absolute()
                .top(px(8.))
                .when(a.sin() >= 0., |d| d.left(px(8.)))
                .when(a.sin() < 0., |d| d.right(px(8.)))
                .child(card);
            Some(wrapper.into_any_element())
        });

        let state_move = state.clone();
        let state_leave = state.clone();
        let plot = div()
            .id(child_id(&base_id, "plot"))
            .relative()
            .w_full()
            .h(px(self.height))
            .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
                let Some(bounds) = bounds_cell.get() else { return };
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                if w <= 0. || h <= 0. {
                    return;
                }
                let radius = radar_radius(w, h);
                let center = bounds.center();
                let dx = f32::from(ev.position.x - center.x);
                let dy = f32::from(ev.position.y - center.y);
                let next = if dx.hypot(dy) <= radius + 24. {
                    let mut angle = dx.atan2(-dy);
                    if angle < 0. {
                        angle += TAU;
                    }
                    Some(((angle / TAU * n as f32).round() as usize) % n)
                } else {
                    None
                };
                state_move.update(cx, |st, cx| {
                    if st.set_hover(next, None) {
                        cx.notify();
                    }
                });
            })
            .on_hover(move |&hovered, _, cx| {
                if !hovered {
                    state_leave.update(cx, |st, cx| {
                        if st.set_hover(None, None) {
                            cx.notify();
                        }
                    });
                }
            })
            .child(drawing)
            .children(tooltip_el);

        let legend_el = legend(&self.table.legend(cx), state, &base_id, cx, ink);

        v_flex()
            .w_full()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(ink.muted)
            .child(plot)
            .children(legend_el)
            .into_any_element()
    }
}

/// Split a radar series' present/missing mask into contiguous runs of present spoke indices.
/// Returns `None` when every spoke has a value (complete closed polygon). Starts just after the
/// first missing spoke so a run that wraps across index `n - 1 -> 0` is never split.
fn radar_present_runs(present: &[bool]) -> Option<Vec<Vec<usize>>> {
    let n = present.len();
    let first_missing = present.iter().position(|&p| !p)?;
    let mut runs = Vec::new();
    let mut run = Vec::new();
    for step in 1..=n {
        let i = (first_missing + step) % n;
        if present[i] {
            run.push(i);
        } else if !run.is_empty() {
            runs.push(std::mem::take(&mut run));
        }
    }
    if !run.is_empty() {
        runs.push(run);
    }
    Some(runs)
}

/// Compute a responsive web radius that leaves room for category labels on both sides and top/bottom.
fn radar_radius(width: f32, height: f32) -> f32 {
    let max_r_y = (height - PAD_Y * 2.) / 2.;
    let side_pad = (width * 0.24).clamp(52., 116.);
    let max_r_x = (width - side_pad * 2.) / 2.;
    max_r_y.min(max_r_x).max(28.)
}

fn paint_dot(window: &mut Window, center: Point<Pixels>, radius: f32, color: Hsla) {
    let d = px(radius * 2.);
    window.paint_quad(fill(Bounds::centered_at(center, size(d, d)), color).corner_radii(px(radius)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radar_present_runs_complete_returns_none() {
        assert_eq!(radar_present_runs(&[true, true, true, true]), None);
    }

    #[test]
    fn radar_present_runs_splits_around_nulls_and_wraps() {
        // Indices 4, 5, 0 form one contiguous wrap-around run; index 2 is an isolated lone point.
        let present = [true, false, true, false, true, true];
        assert_eq!(radar_present_runs(&present), Some(vec![vec![2], vec![4, 5, 0]]));
    }

    #[test]
    fn radar_present_runs_all_missing_returns_empty() {
        assert_eq!(radar_present_runs(&[false, false, false]), Some(vec![]));
    }
}

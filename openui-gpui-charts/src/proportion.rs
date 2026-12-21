//! Proportion charts: [`PieChart`] (pie, donut, semicircle), [`RadialChart`], and
//! [`SingleStackedBarChart`]. Each sits beside or above a clickable legend that carries values
//! and shares so no slice is told by colour alone.

use std::{
    collections::HashSet,
    f32::consts::{PI, TAU},
    sync::Arc,
};

use gpui::{
    AnyElement, App, Bounds, ElementId, Entity, Hsla, InteractiveElement as _, IntoElement as _, MouseMoveEvent,
    ParentElement as _, Point, SharedString, StatefulInteractiveElement as _, Styled as _, canvas, div, fill, point,
    prelude::FluentBuilder as _, px, relative, size,
};
use gpui_component::{
    ActiveTheme as _, h_flex,
    plot::shape::{Arc as PlotArc, ArcData},
    v_flex,
};

use crate::{
    ChartState, Ink, Slice, TooltipRow,
    axes::{format_tooltip_value, format_value},
    child_id, empty_chart, floating_tooltip, series_color, swatch, tooltip,
};

/// The diameter of a pie or radial chart.
const DIAMETER: f32 = 200.;
/// Distance a hovered pie slice pops out along its bisector.
const POP_OUT: f32 = 6.;
/// Distinct colours a proportion chart shows before folding the rest into `"Other"`.
const MAX_SLICES: usize = 8;

/// Whether [`PieChart`] draws a solid pie or a donut ring with a center total.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PieVariant {
    #[default]
    Pie,
    Donut,
}

/// Whether [`PieChart`] draws a full circle or a 180-degree semicircle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PieAppearance {
    #[default]
    Circular,
    SemiCircular,
}

/// Fold slices beyond [`MAX_SLICES`] into a single `"Other"` slice.
fn fold_slices(mut slices: Vec<Slice>) -> Vec<Slice> {
    if slices.len() > MAX_SLICES {
        let rest = slices.split_off(MAX_SLICES - 1);
        let sum = rest.iter().filter(|s| s.value.is_finite()).map(|s| s.value).sum();
        slices.push(Slice { label: "Other".into(), value: sum });
    }
    slices
}

/// The total of the positive finite visible slice values.
fn total_visible(slices: &[Slice], hidden: &HashSet<usize>) -> f64 {
    slices
        .iter()
        .enumerate()
        .filter(|(i, _)| !hidden.contains(i))
        .filter_map(|(_, s)| (s.value.is_finite() && s.value > 0.).then_some(s.value))
        .sum()
}

/// Clickable legend rows for proportion charts: colour, label, and value (with share when `shares` is true).
fn slice_legend(
    slices: &[Slice],
    shares: bool,
    state: &Entity<ChartState>,
    base_id: &Arc<ElementId>,
    cx: &App,
) -> AnyElement {
    let hidden = state.read(cx).hidden().clone();
    let total = total_visible(slices, &hidden);
    let count = slices.len();
    let muted = cx.theme().muted_foreground;
    v_flex()
        .gap_1p5()
        .min_w(px(156.))
        .children(slices.iter().enumerate().map(|(i, slice)| {
            let is_hidden = hidden.contains(&i);
            let figure = if slice.value.is_finite() {
                if shares && total > 0. && !is_hidden {
                    format!("{} · {:.0}%", format_value(slice.value), slice.value.max(0.) / total * 100.)
                } else {
                    format_value(slice.value)
                }
            } else {
                "…".into()
            };
            let state = state.clone();
            h_flex()
                .id(child_id(base_id, format!("legend.{i}")))
                .gap_2()
                .text_sm()
                .cursor_pointer()
                .when(is_hidden, |d| d.opacity(0.35))
                .on_click(move |_, _, cx| {
                    state.update(cx, |s, cx| {
                        s.toggle_hidden(i, count);
                        cx.notify();
                    });
                })
                .child(swatch(series_color(i, cx)))
                .child(div().flex_1().truncate().when(is_hidden, |d| d.line_through()).child(slice.label.clone()))
                .child(div().text_color(muted).child(figure))
        }))
        .into_any_element()
}

/// A drawing beside its interactive legend, wrapping under it when the row is narrow.
fn with_legend(
    chart: impl gpui::IntoElement,
    slices: &[Slice],
    shares: bool,
    state: &Entity<ChartState>,
    base_id: &Arc<ElementId>,
    cx: &App,
) -> AnyElement {
    h_flex()
        .w_full()
        .flex_wrap()
        .justify_center()
        .items_center()
        .gap_x_8()
        .gap_y_4()
        .child(chart)
        .child(slice_legend(slices, shares, state, base_id, cx))
        .into_any_element()
}

/// A pie or donut chart (circular or semi-circular) with hover slice pop-out and clickable legend.
pub struct PieChart {
    slices: Vec<Slice>,
    variant: PieVariant,
    appearance: PieAppearance,
}

impl PieChart {
    /// Creates a new pie chart from `slices` (more than 8 slices fold into `"Other"`).
    pub fn new(slices: Vec<Slice>) -> Self {
        Self { slices: fold_slices(slices), variant: PieVariant::Pie, appearance: PieAppearance::Circular }
    }

    /// Sets [`PieVariant::Pie`] (default) or [`PieVariant::Donut`].
    pub fn variant(mut self, variant: PieVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Sets [`PieAppearance::Circular`] (default) or [`PieAppearance::SemiCircular`].
    pub fn appearance(mut self, appearance: PieAppearance) -> Self {
        self.appearance = appearance;
        self
    }

    /// Renders the pie chart using caller-owned interactive `state`.
    pub fn render(self, id: impl Into<ElementId>, state: &Entity<ChartState>, cx: &App) -> AnyElement {
        if self.slices.is_empty() {
            return empty_chart(cx);
        }
        let base_id = Arc::new(id.into());
        let semi = self.appearance == PieAppearance::SemiCircular;
        let donut = self.variant == PieVariant::Donut;
        let canvas_w = DIAMETER + POP_OUT * 2.;
        let canvas_h = if semi { DIAMETER / 2. + POP_OUT + 8. } else { DIAMETER + POP_OUT * 2. };

        let (hidden, hovered, bounds_cell) = {
            let s = state.read(cx);
            (s.hidden().clone(), s.hovered(), s.bounds())
        };

        let (start, sweep) = if semi { (-PI / 2., PI) } else { (0., TAU) };
        let total = total_visible(&self.slices, &hidden) as f32;

        // Visible slices as (original_index, colour, start, end) angles, 0 at 12 o'clock, clockwise.
        let mut at = start;
        let arcs: Vec<(usize, Hsla, f32, f32)> = self
            .slices
            .iter()
            .enumerate()
            .filter(|(i, _)| !hidden.contains(i))
            .filter_map(|(i, slice)| {
                let v = (slice.value.is_finite() && slice.value > 0.).then_some(slice.value as f32)?;
                let end = if total > 0. { at + sweep * v / total } else { at };
                let arc = (i, series_color(i, cx), at, end);
                at = end;
                Some(arc)
            })
            .collect();

        let outer = DIAMETER / 2.;
        let inner = if donut { outer * 0.6 } else { 0. };
        let ink = Ink::of(cx);
        let track = ink.track;
        let arcs_paint = arcs.clone();
        let bounds_for_paint = bounds_cell.clone();

        let drawing = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                bounds_for_paint.set(Some(bounds));
                let base_origin = point(bounds.origin.x + px(POP_OUT), bounds.origin.y + px(POP_OUT));
                let square = Bounds::new(base_origin, size(px(DIAMETER), px(DIAMETER)));
                let shape = PlotArc::new().inner_radius(inner).outer_radius(outer);
                if arcs_paint.is_empty() {
                    shape.paint(&ArcData::new(&(), 0, 0., start, start + sweep), track, &square, window);
                }
                for &(orig_i, color, a, b) in &arcs_paint {
                    let is_hovered = hovered == Some(orig_i);
                    let draw_color = if hovered.is_some() && !is_hovered { color.opacity(0.45) } else { color };
                    let slice_bounds = if is_hovered {
                        let mid = (a + b) / 2.;
                        let offset = point(px(POP_OUT * mid.sin()), px(-POP_OUT * mid.cos()));
                        Bounds::new(base_origin + offset, size(px(DIAMETER), px(DIAMETER)))
                    } else {
                        square
                    };
                    let mut arc = ArcData::new(&(), orig_i, 0., a, b);
                    arc.pad_angle = if arcs_paint.len() > 1 { 0.012 } else { 0. };
                    shape.paint(&arc, draw_color, &slice_bounds, window);
                }
            },
        )
        .w(px(canvas_w))
        .h(px(canvas_h));

        let center = (donut && !semi).then(|| {
            v_flex()
                .absolute()
                .top(px(POP_OUT))
                .left(px(POP_OUT))
                .size(px(DIAMETER))
                .items_center()
                .justify_center()
                .child(div().text_xl().font_weight(gpui::FontWeight::SEMIBOLD).child(format_value(total as f64)))
                .child(div().text_xs().text_color(ink.muted).child("Total"))
        });

        let tooltip_el = hovered.and_then(|idx| {
            if hidden.contains(&idx) {
                return None;
            }
            let slice = self.slices.get(idx)?;
            if !slice.value.is_finite() {
                return None;
            }
            let pct = if total > 0. { slice.value.max(0.) / total as f64 * 100. } else { 0. };
            let card = floating_tooltip(
                None,
                vec![TooltipRow {
                    color: Some(series_color(idx, cx)),
                    label: slice.label.clone(),
                    value: format!("{} ({:.1}%)", format_tooltip_value(slice.value), pct).into(),
                }],
                ink,
            );
            Some(div().absolute().top(px(4.)).left(px(4.)).child(card).into_any_element())
        });

        let arcs_hit = arcs;
        let state_move = state.clone();
        let state_leave = state.clone();
        let plot = div()
            .id(child_id(&base_id, "plot"))
            .relative()
            .flex_none()
            .w(px(canvas_w))
            .h(px(canvas_h))
            .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
                let Some(bounds) = bounds_cell.get() else { return };
                let cx_pt = f32::from(bounds.origin.x) + POP_OUT + outer;
                let cy_pt = f32::from(bounds.origin.y) + POP_OUT + outer;
                let dx = f32::from(ev.position.x) - cx_pt;
                let dy = f32::from(ev.position.y) - cy_pt;
                let r = dx.hypot(dy);
                let next = if r >= inner && r <= outer + POP_OUT {
                    let mut angle = dx.atan2(-dy);
                    if !semi && angle < 0. {
                        angle += TAU;
                    }
                    arcs_hit.iter().find(|&&(_, _, a, b)| angle >= a && angle <= b).map(|&(i, _, _, _)| i)
                } else {
                    None
                };
                state_move.update(cx, |st, cx| {
                    if st.set_hover(next, None) {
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
            .child(drawing)
            .children(center)
            .children(tooltip_el);

        with_legend(plot, &self.slices, true, state, &base_id, cx)
    }
}

/// A concentric radial ring chart with rounded arc end-caps, ring hover tooltips, and clickable legend.
pub struct RadialChart {
    slices: Vec<Slice>,
}

impl RadialChart {
    /// Creates a new radial chart from `slices` (more than 8 slices fold into `"Other"`).
    pub fn new(slices: Vec<Slice>) -> Self {
        Self { slices: fold_slices(slices) }
    }

    /// Renders the radial chart using caller-owned interactive `state`.
    pub fn render(self, id: impl Into<ElementId>, state: &Entity<ChartState>, cx: &App) -> AnyElement {
        if self.slices.is_empty() {
            return empty_chart(cx);
        }
        let base_id = Arc::new(id.into());
        let (hidden, hovered, bounds_cell) = {
            let s = state.read(cx);
            (s.hidden().clone(), s.hovered(), s.bounds())
        };

        let visible: Vec<(usize, &SharedString, Option<f64>)> = self
            .slices
            .iter()
            .enumerate()
            .filter(|(i, _)| !hidden.contains(i))
            .map(|(i, s)| (i, &s.label, s.value.is_finite().then_some(s.value)))
            .collect();
        let max = visible.iter().filter_map(|(_, _, v)| *v).fold(0f64, f64::max);
        let total = total_visible(&self.slices, &hidden);
        let ink = Ink::of(cx);
        let track = ink.track;

        // One ring per visible slice, outermost first, sweeping its share of the largest visible value.
        let n = visible.len().max(1);
        let outer = DIAMETER / 2.;
        let hole = outer * 0.25;
        let ring = (outer - hole) / n as f32;
        let rings: Vec<(usize, Hsla, f32, f32, f32)> = visible
            .iter()
            .enumerate()
            .map(|(pos, &(orig_i, _, v))| {
                let r1 = outer - ring * pos as f32;
                let r0 = r1 - ring * 0.72;
                let sweep = match v {
                    Some(v) if max > 0. => (v.max(0.) / max) as f32 * TAU,
                    _ => 0.,
                };
                (orig_i, series_color(orig_i, cx), r0, r1, sweep)
            })
            .collect();

        let rings_paint = rings.clone();
        let bounds_for_paint = bounds_cell.clone();
        let drawing = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                bounds_for_paint.set(Some(bounds));
                let center: Point<gpui::Pixels> = bounds.center();
                for &(orig_i, color, r0, r1, sweep) in &rings_paint {
                    let is_hovered = hovered == Some(orig_i);
                    // Dimmed solid over the track, not translucent: the end caps overlap the arc,
                    // and a translucent color would paint darker where they do.
                    let draw_color =
                        if hovered.is_some() && !is_hovered { track.blend(color.opacity(0.4)) } else { color };
                    let shape = PlotArc::new().inner_radius(r0).outer_radius(r1);
                    shape.paint(&ArcData::new(&(), orig_i, 0., 0., TAU), track, &bounds, window);
                    if sweep > 0. {
                        shape.paint(&ArcData::new(&(), orig_i, 0., 0., sweep), draw_color, &bounds, window);
                        // Rounded arc end-caps on open rings.
                        if sweep > 0.01 && sweep < TAU - 0.05 {
                            let thick = (r1 - r0).max(1.);
                            let mid_r = (r0 + r1) / 2.;
                            for angle in [0f32, sweep] {
                                let cap_pt =
                                    point(center.x + px(mid_r * angle.sin()), center.y - px(mid_r * angle.cos()));
                                window.paint_quad(
                                    fill(Bounds::centered_at(cap_pt, size(px(thick), px(thick))), draw_color)
                                        .corner_radii(px(thick / 2.)),
                                );
                            }
                        }
                    }
                }
            },
        )
        .size(px(DIAMETER));

        let tooltip_el = hovered.and_then(|idx| {
            if hidden.contains(&idx) {
                return None;
            }
            let slice = self.slices.get(idx)?;
            if !slice.value.is_finite() {
                return None;
            }
            let pct = if total > 0. { slice.value.max(0.) / total * 100. } else { 0. };
            let card = floating_tooltip(
                None,
                vec![TooltipRow {
                    color: Some(series_color(idx, cx)),
                    label: slice.label.clone(),
                    value: format!("{} ({:.1}%)", format_tooltip_value(slice.value), pct).into(),
                }],
                ink,
            );
            Some(div().absolute().top(px(4.)).left(px(4.)).child(card).into_any_element())
        });

        let rings_hit = rings;
        let state_move = state.clone();
        let state_leave = state.clone();
        let plot = div()
            .id(child_id(&base_id, "plot"))
            .relative()
            .flex_none()
            .size(px(DIAMETER))
            .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
                let Some(bounds) = bounds_cell.get() else { return };
                let center = bounds.center();
                let dx = f32::from(ev.position.x - center.x);
                let dy = f32::from(ev.position.y - center.y);
                let r = dx.hypot(dy);
                let next = rings_hit.iter().find(|&&(_, _, r0, r1, _)| r >= r0 && r <= r1).map(|&(i, _, _, _, _)| i);
                state_move.update(cx, |st, cx| {
                    if st.set_hover(next, None) {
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
            .child(drawing)
            .children(tooltip_el);

        with_legend(plot, &self.slices, true, state, &base_id, cx)
    }
}

/// A single horizontal 100% segmented stacked bar with hover tooltips and a clickable legend.
pub struct SingleStackedBarChart {
    slices: Vec<Slice>,
}

impl SingleStackedBarChart {
    /// Creates a new single stacked bar chart from `slices` (more than 8 slices fold into `"Other"`).
    pub fn new(slices: Vec<Slice>) -> Self {
        Self { slices: fold_slices(slices) }
    }

    /// Renders the single stacked bar chart using caller-owned interactive `state`.
    pub fn render(self, id: impl Into<ElementId>, state: &Entity<ChartState>, cx: &App) -> AnyElement {
        if self.slices.is_empty() {
            return empty_chart(cx);
        }
        let base_id = Arc::new(id.into());
        let hidden = state.read(cx).hidden().clone();
        let total = total_visible(&self.slices, &hidden);
        let count = self.slices.len();
        let ink = Ink::of(cx);

        let segments = self.slices.iter().enumerate().filter(|(i, _)| !hidden.contains(i)).filter_map(|(i, slice)| {
            let v = (slice.value.is_finite() && slice.value > 0.).then_some(slice.value)?;
            if total <= 0. {
                return None;
            }
            Some(
                div()
                    .id(child_id(&base_id, format!("segment.{i}")))
                    .h_full()
                    .w(relative((v / total) as f32))
                    .bg(series_color(i, cx))
                    .tooltip(tooltip(format!(
                        "{}: {} ({:.1}%)",
                        slice.label,
                        format_tooltip_value(v),
                        v / total * 100.
                    ))),
            )
        });

        let legend_items = self.slices.iter().enumerate().map(|(i, slice)| {
            let is_hidden = hidden.contains(&i);
            let figure = if slice.value.is_finite() {
                if total > 0. && !is_hidden {
                    format!("{} · {:.0}%", format_value(slice.value), slice.value.max(0.) / total * 100.)
                } else {
                    format_value(slice.value)
                }
            } else {
                "…".into()
            };
            let state = state.clone();
            h_flex()
                .id(child_id(&base_id, format!("legend.{i}")))
                .gap_1p5()
                .cursor_pointer()
                .when(is_hidden, |d| d.opacity(0.35))
                .on_click(move |_, _, cx| {
                    state.update(cx, |s, cx| {
                        s.toggle_hidden(i, count);
                        cx.notify();
                    });
                })
                .child(swatch(series_color(i, cx)))
                .child(div().when(is_hidden, |d| d.line_through()).child(slice.label.clone()))
                .child(div().text_color(ink.muted).child(figure))
        });

        v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .h(px(20.))
                    .gap(px(2.))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(ink.track)
                    .children(segments),
            )
            .child(
                h_flex()
                    .w_full()
                    .pt_2()
                    .border_t_1()
                    .border_color(ink.grid.opacity(0.6))
                    .flex_wrap()
                    .gap_x_4()
                    .gap_y_1()
                    .text_xs()
                    .children(legend_items),
            )
            .into_any_element()
    }
}

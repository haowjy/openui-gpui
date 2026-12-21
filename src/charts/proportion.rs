//! Proportion charts: [`PieChart`] (pie or donut, full or half circle), [`RadialChart`] and
//! [`SingleStackedBarChart`]. Each sits with a clickable legend that carries values and shares,
//! so no slice is told by colour alone.

use std::{
    collections::HashSet,
    f32::consts::{PI, TAU},
};

use gpui::{
    App, Bounds, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, RenderOnce, SharedString,
    Size, Styled as _, Window, div, fill, point, px, relative, size,
};
use gpui_component::{
    h_flex,
    plot::shape::{Arc as PlotArc, ArcData},
    v_flex,
};

use super::{
    Anchor, Common, Ink, Live, Slice, TipRow,
    axes::{format_tooltip_value, format_value},
    hover_layer, legend, plot_canvas, series_color, setters, tooltip,
};

/// The diameter of a pie or radial chart.
const DIAMETER: f32 = 200.;
/// How far a hovered pie slice pops out along its bisector.
const POP_OUT: f32 = 6.;
/// Distinct colours a proportion chart shows before folding the rest into `"Other"`.
const MAX_SLICES: usize = 8;
const BAR_HEIGHT: f32 = 20.;

/// Folds slices past the eighth into one `"Other"` slice.
fn fold_slices(slices: impl IntoIterator<Item = Slice>) -> Vec<Slice> {
    let mut slices: Vec<Slice> = slices.into_iter().collect();
    if slices.len() > MAX_SLICES {
        let rest = slices.split_off(MAX_SLICES - 1);
        slices.push(Slice::new("Other", rest.iter().filter_map(|s| s.value).reduce(|a, b| a + b)));
    }
    slices
}

/// While values arrive, wait for a drawable slice. A settled chart can show its track and
/// legend even if all its values are nonpositive.
fn has_data(slices: &[Slice], loading: bool) -> bool {
    if loading { slices.iter().any(|s| s.positive().is_some()) } else { slices.iter().any(|s| s.value.is_some()) }
}

/// The sum of the visible slices that take room.
fn visible_total(slices: &[Slice], hidden: &HashSet<usize>) -> f64 {
    slices.iter().enumerate().filter(|(i, _)| !hidden.contains(i)).filter_map(|(_, s)| s.positive()).sum()
}

/// `slice`'s share of `total` as a percentage.
fn share(value: f64, total: f64) -> f64 {
    if total > 0. { value.max(0.) / total * 100. } else { 0. }
}

/// The legend: value and share per slice, `…` for one whose value hasn't arrived.
fn slice_legend(slices: &[Slice], column: bool, live: &Live, cx: &App) -> gpui::Div {
    let total = visible_total(slices, &live.hidden);
    let items = slices.iter().enumerate().map(|(i, s)| {
        let figure = match s.value {
            Some(v) if total > 0. && live.shown(i) => format!("{} · {:.0}%", format_value(v), share(v, total)),
            Some(v) => format_value(v),
            None => "…".into(),
        };
        (s.label.clone(), Some(SharedString::from(figure)))
    });
    legend(items.collect::<Vec<_>>().into_iter(), column, live, cx)
}

/// A slice's tooltip row: value and share of the visible total.
fn slice_row(slices: &[Slice], i: usize, live: &Live, cx: &App) -> Option<TipRow> {
    let slice = slices.get(i).filter(|_| live.shown(i))?;
    let v = slice.positive()?;
    let total = visible_total(slices, &live.hidden);
    Some(TipRow {
        color: Some(series_color(i, cx)),
        label: slice.label.clone(),
        value: format!("{} ({:.1}%)", format_tooltip_value(v), share(v, total)).into(),
    })
}

/// A drawing beside its legend, wrapping under it when the row is narrow.
fn with_legend(id: gpui::ElementId, drawing: impl IntoElement, legend: gpui::Div) -> gpui::AnyElement {
    h_flex()
        .id(id)
        .w_full()
        .flex_wrap()
        .justify_center()
        .items_center()
        .gap_x_8()
        .gap_y_4()
        .child(drawing)
        .child(legend)
        .into_any_element()
}

/// The point `radius` from `center` at `angle` (0 at twelve o'clock, clockwise).
fn polar(center: Point<Pixels>, radius: f32, angle: f32) -> Point<Pixels> {
    point(center.x + px(radius * angle.sin()), center.y - px(radius * angle.cos()))
}

/// The angle of `p` around the origin, 0 at twelve o'clock and clockwise, within `start..start + TAU`.
fn angle_from(p: (f32, f32), start: f32) -> f32 {
    let a = p.0.atan2(-p.1);
    if a < start { a + TAU } else { a }
}

/// A tooltip for the part of a round chart at `angle`: hung above the disc (`radius` around
/// `center`) for the top half, below it for the bottom half, level with that part and growing
/// toward the middle. It covers what is above or below the chart, never the disc, and stays
/// within the chart's width wherever the chart sits in the window.
fn beside_disc(center: (f32, f32), radius: f32, angle: f32) -> Anchor {
    let (sin, cos) = angle.sin_cos();
    let above = cos > 0.;
    Anchor {
        x: px(center.0 + radius * sin).into(),
        y: px(if above { center.1 - radius } else { center.1 + radius }).into(),
        right: sin < 0.,
        down: !above,
        gap: 4.,
    }
}

/// A pie or donut, a full or half circle, whose hovered slice pops out.
#[derive(IntoElement)]
pub struct PieChart {
    common: Common,
    slices: Vec<Slice>,
    donut: bool,
    semicircle: bool,
}

setters!(PieChart, [common]);

impl PieChart {
    /// A pie of `slices`; past eight, the rest fold into `"Other"`.
    #[track_caller]
    pub fn new(slices: impl IntoIterator<Item = Slice>) -> Self {
        Self { common: Common::new(DIAMETER), slices: fold_slices(slices), donut: false, semicircle: false }
    }

    /// Cut a hole in the middle.
    pub fn donut(mut self) -> Self {
        self.donut = true;
        self
    }

    /// Draw the top half of the circle only.
    pub fn semicircle(mut self) -> Self {
        self.semicircle = true;
        self
    }
}

/// Visible slices that take room, as `(index, start, end)` angles from `start` over `sweep`.
fn pie_arcs(slices: &[Slice], hidden: &HashSet<usize>, start: f32, sweep: f32) -> Vec<(usize, f32, f32)> {
    let total = visible_total(slices, hidden) as f32;
    let mut at = start;
    slices
        .iter()
        .enumerate()
        .filter(|(i, _)| !hidden.contains(i))
        .filter_map(|(i, s)| {
            let end = at + sweep * s.positive()? as f32 / total;
            Some((i, std::mem::replace(&mut at, end), end))
        })
        .collect()
}

/// The slice under `p` (relative to the pie's centre), between radii `inner` and `outer`.
fn slice_at(p: (f32, f32), arcs: &[(usize, f32, f32)], inner: f32, outer: f32, start: f32) -> Option<usize> {
    let r = p.0.hypot(p.1);
    if r < inner || r > outer {
        return None;
    }
    let a = angle_from(p, start);
    arcs.iter().find(|(_, s, e)| (*s..=*e).contains(&a)).map(|(i, _, _)| *i)
}

impl RenderOnce for PieChart {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let semi = self.semicircle;
        let (width, height) =
            (DIAMETER + POP_OUT * 2., if semi { DIAMETER / 2. + POP_OUT + 8. } else { DIAMETER + POP_OUT * 2. });
        let live = match self.common.state(has_data(&self.slices, self.common.loading), height, window, cx) {
            Ok(live) => live,
            Err(placeholder) => return placeholder,
        };
        let (start, sweep) = if semi { (-PI / 2., PI) } else { (0., TAU) };
        let arcs = pie_arcs(&self.slices, &live.hidden, start, sweep);
        let hovered = live.hovered.map(|(i, _)| i).filter(|i| arcs.iter().any(|(a, _, _)| a == i));
        let outer = DIAMETER / 2.;
        let inner = if self.donut { outer * 0.6 } else { 0. };
        let center = (POP_OUT + outer, POP_OUT + outer);
        let track = Ink::of(cx).track;
        let colors: Vec<_> = arcs.iter().map(|(i, _, _)| series_color(*i, cx)).collect();
        let hit_arcs = arcs.clone();
        let paint_arcs = arcs.clone();

        let drawing = plot_canvas(
            &live,
            move |p, _| {
                slice_at(
                    (f32::from(p.x) - center.0, f32::from(p.y) - center.1),
                    &hit_arcs,
                    inner,
                    outer + POP_OUT,
                    start,
                )
                .map(|i| (i, 0))
            },
            move |bounds, window, _| {
                let square = |offset: Point<Pixels>| {
                    Bounds::new(
                        bounds.origin + point(px(POP_OUT), px(POP_OUT)) + offset,
                        size(px(DIAMETER), px(DIAMETER)),
                    )
                };
                let shape = PlotArc::new().inner_radius(inner).outer_radius(outer);
                if paint_arcs.is_empty() {
                    shape.paint(
                        &ArcData::new(&(), 0, 0., start, start + sweep),
                        track,
                        &square(Point::default()),
                        window,
                    );
                }
                for (&(i, a, b), color) in paint_arcs.iter().zip(colors) {
                    let is_hovered = hovered == Some(i);
                    let color = if hovered.is_some() && !is_hovered { color.opacity(0.45) } else { color };
                    let mid = (a + b) / 2.;
                    let offset = if is_hovered {
                        point(px(POP_OUT * mid.sin()), px(-POP_OUT * mid.cos()))
                    } else {
                        Point::default()
                    };
                    let mut arc = ArcData::new(&(), i, 0., a, b);
                    arc.pad_angle = if paint_arcs.len() > 1 { 0.012 } else { 0. };
                    shape.paint(&arc, color, &square(offset), window);
                }
            },
        )
        .size_full();

        let tip = hovered.and_then(|i| {
            let (_, a, b) = *arcs.iter().find(|(j, _, _)| *j == i)?;
            let row = slice_row(&self.slices, i, &live, cx)?;
            Some(tooltip(beside_disc(center, outer + POP_OUT, (a + b) / 2.), None, vec![row]))
        });
        let plot = div().relative().flex_none().w(px(width)).h(px(height)).child(drawing).children(tip);
        with_legend(self.common.id, plot, slice_legend(&self.slices, true, &live, cx))
    }
}

/// Concentric rings, one per slice, each sweeping its share of the largest value.
#[derive(IntoElement)]
pub struct RadialChart {
    common: Common,
    slices: Vec<Slice>,
}

setters!(RadialChart, [common]);

impl RadialChart {
    /// A ring per slice; past eight, the rest fold into `"Other"`.
    #[track_caller]
    pub fn new(slices: impl IntoIterator<Item = Slice>) -> Self {
        Self { common: Common::new(DIAMETER), slices: fold_slices(slices) }
    }
}

/// One ring: slice index, inner and outer radius, and its sweep.
type Ring = (usize, f32, f32, f32);

/// The visible slices' rings, outermost first.
fn radial_rings(slices: &[Slice], hidden: &HashSet<usize>) -> Vec<Ring> {
    let visible: Vec<usize> = (0..slices.len()).filter(|i| !hidden.contains(i)).collect();
    let max = visible.iter().filter_map(|&i| slices[i].value).fold(0f64, f64::max);
    let outer = DIAMETER / 2.;
    let ring = (outer - outer * 0.25) / visible.len().max(1) as f32;
    visible
        .iter()
        .enumerate()
        .map(|(pos, &i)| {
            let r1 = outer - ring * pos as f32;
            let sweep = match slices[i].value {
                Some(v) if max > 0. => (v.max(0.) / max) as f32 * TAU,
                _ => 0.,
            };
            (i, r1 - ring * 0.72, r1, sweep)
        })
        .collect()
}

/// The ring under a point `r` from the centre.
fn ring_at(r: f32, rings: &[Ring]) -> Option<usize> {
    rings.iter().find(|(_, r0, r1, _)| (*r0..=*r1).contains(&r)).map(|(i, _, _, _)| *i)
}

impl RenderOnce for RadialChart {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let live = match self.common.state(has_data(&self.slices, self.common.loading), DIAMETER, window, cx) {
            Ok(live) => live,
            Err(placeholder) => return placeholder,
        };
        let rings = radial_rings(&self.slices, &live.hidden);
        let hovered = live.hovered.map(|(i, _)| i).filter(|i| rings.iter().any(|r| r.0 == *i));
        let track = Ink::of(cx).track;
        let colors: Vec<_> = rings.iter().map(|r| series_color(r.0, cx)).collect();
        let (hit_rings, paint_rings) = (rings.clone(), rings.clone());
        let half = DIAMETER / 2.;

        let drawing = plot_canvas(
            &live,
            move |p, _| ring_at((f32::from(p.x) - half).hypot(f32::from(p.y) - half), &hit_rings).map(|i| (i, 0)),
            move |bounds, window, _| {
                let center = bounds.center();
                for (&(i, r0, r1, sweep), color) in paint_rings.iter().zip(colors) {
                    // Dimmed solid over the track, not translucent: the end caps overlap the arc,
                    // and a translucent colour would paint darker where they do.
                    let color = if hovered.is_some_and(|h| h != i) { track.blend(color.opacity(0.4)) } else { color };
                    let shape = PlotArc::new().inner_radius(r0).outer_radius(r1);
                    shape.paint(&ArcData::new(&(), i, 0., 0., TAU), track, &bounds, window);
                    if sweep <= 0. {
                        continue;
                    }
                    shape.paint(&ArcData::new(&(), i, 0., 0., sweep), color, &bounds, window);
                    if sweep > 0.01 && sweep < TAU - 0.05 {
                        // Rounded ends on an open ring.
                        let thick = (r1 - r0).max(1.);
                        for angle in [0., sweep] {
                            let cap =
                                Bounds::centered_at(polar(center, (r0 + r1) / 2., angle), size(px(thick), px(thick)));
                            window.paint_quad(fill(cap, color).corner_radii(px(thick / 2.)));
                        }
                    }
                }
            },
        )
        .size_full();

        let tip = hovered.and_then(|i| {
            let &(_, _, _, sweep) = rings.iter().find(|r| r.0 == i)?;
            let row = slice_row(&self.slices, i, &live, cx)?;
            // Level with the middle of the ring's arc.
            let angle = if sweep > 0.2 { sweep / 2. } else { PI / 2. };
            Some(tooltip(beside_disc((half, half), half, angle), None, vec![row]))
        });
        let plot = div().relative().flex_none().size(px(DIAMETER)).child(drawing).children(tip);
        with_legend(self.common.id, plot, slice_legend(&self.slices, true, &live, cx))
    }
}

/// One bar split into each slice's share of the total.
#[derive(IntoElement)]
pub struct SingleStackedBarChart {
    common: Common,
    slices: Vec<Slice>,
}

setters!(SingleStackedBarChart, [common]);

impl SingleStackedBarChart {
    /// A segment per slice; past eight, the rest fold into `"Other"`.
    #[track_caller]
    pub fn new(slices: impl IntoIterator<Item = Slice>) -> Self {
        Self { common: Common::new(BAR_HEIGHT), slices: fold_slices(slices) }
    }
}

/// The visible slices that take room, as `(index, start, end)` fractions of the bar.
fn segments(slices: &[Slice], hidden: &HashSet<usize>) -> Vec<(usize, f32, f32)> {
    pie_arcs(slices, hidden, 0., 1.)
}

fn segment_at(at: f32, segments: &[(usize, f32, f32)]) -> Option<usize> {
    segments.iter().find(|(_, s, e)| (*s..*e).contains(&at)).map(|(i, _, _)| *i)
}

impl RenderOnce for SingleStackedBarChart {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let live = match self.common.state(has_data(&self.slices, self.common.loading), BAR_HEIGHT + 24., window, cx) {
            Ok(live) => live,
            Err(placeholder) => return placeholder,
        };
        let ink = Ink::of(cx);
        let segs = segments(&self.slices, &live.hidden);
        let hovered = live.hovered.map(|(i, _)| i).filter(|i| segs.iter().any(|s| s.0 == *i));
        let bars = segs.iter().map(|&(i, start, end)| {
            let color = series_color(i, cx);
            div().h_full().w(relative(end - start)).bg(if hovered.is_some_and(|h| h != i) {
                color.opacity(0.45)
            } else {
                color
            })
        });
        let hit_segs = segs.clone();
        let hover = hover_layer(&live, move |p, size: Size<Pixels>| {
            let width = f32::from(size.width);
            (width > 0.).then(|| segment_at(f32::from(p.x) / width, &hit_segs)).flatten().map(|i| (i, 0))
        });
        let tip = hovered.and_then(|i| {
            let &(_, start, end) = segs.iter().find(|s| s.0 == i)?;
            let row = slice_row(&self.slices, i, &live, cx)?;
            let mid = (start + end) / 2.;
            let anchor = Anchor { x: relative(mid), y: relative(1.), right: mid < 0.5, down: true, gap: 4. };
            Some(tooltip(anchor, None, vec![row]))
        });
        v_flex()
            .id(self.common.id)
            .w_full()
            .gap_3()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(BAR_HEIGHT))
                    .child(
                        h_flex().size_full().gap(px(2.)).rounded(px(4.)).overflow_hidden().bg(ink.track).children(bars),
                    )
                    .child(hover)
                    .children(tip),
            )
            .child(
                div()
                    .w_full()
                    .pt_2()
                    .border_t_1()
                    .border_color(ink.grid.opacity(0.6))
                    .child(slice_legend(&self.slices, false, &live, cx).justify_start()),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slices(values: &[Option<f64>]) -> Vec<Slice> {
        values.iter().enumerate().map(|(i, v)| Slice::new(format!("s{i}"), *v)).collect()
    }

    #[test]
    fn slices_past_eight_fold_into_other() {
        let folded = fold_slices(slices(&[Some(1.); 10]));
        assert_eq!(folded.len(), 8);
        assert_eq!(folded[7].label.as_ref(), "Other");
        assert_eq!(folded[7].value, Some(3.));
        assert_eq!(fold_slices(slices(&[Some(1.); 8])).len(), 8);
        // A pending slice in the folded tail adds nothing.
        let mut tail = slices(&[Some(1.); 9]);
        tail[8].value = None;
        assert_eq!(fold_slices(tail)[7].value, Some(1.));
    }

    #[test]
    fn nonpositive_values_count_as_data_once_loading_ends() {
        let zero_and_negative = slices(&[Some(0.), Some(-1.)]);
        assert!(!has_data(&zero_and_negative, true));
        assert!(has_data(&zero_and_negative, false));
        assert!(has_data(&slices(&[None, Some(1.)]), true));
        assert!(!has_data(&fold_slices(slices(&[None; 10])), false));
    }

    #[test]
    fn arcs_share_the_sweep_among_visible_drawable_slices() {
        let s = slices(&[Some(1.), None, Some(3.), Some(-2.)]);
        assert_eq!(pie_arcs(&s, &HashSet::new(), 0., 4.), vec![(0, 0., 1.), (2, 1., 4.)]);
        assert_eq!(pie_arcs(&s, &HashSet::from([0]), 0., 4.), vec![(2, 0., 4.)]);
    }

    #[test]
    fn slice_at_finds_the_slice_under_the_pointer() {
        let arcs = [(0, 0., PI), (1, PI, TAU)];
        // Right of centre is a quarter turn: the first slice.
        assert_eq!(slice_at((50., 0.), &arcs, 0., 100., 0.), Some(0));
        assert_eq!(slice_at((-50., 0.), &arcs, 0., 100., 0.), Some(1));
        // Inside a donut's hole or outside the pie: nothing.
        assert_eq!(slice_at((10., 0.), &arcs, 60., 100., 0.), None);
        assert_eq!(slice_at((150., 0.), &arcs, 0., 100., 0.), None);
        // A semicircle spans -PI/2..PI/2; below the centre line is nothing.
        let semi = [(0, -PI / 2., 0.), (1, 0., PI / 2.)];
        assert_eq!(slice_at((-50., -10.), &semi, 0., 100., -PI / 2.), Some(0));
        assert_eq!(slice_at((0., 50.), &semi, 0., 100., -PI / 2.), None);
    }

    #[test]
    fn rings_scale_to_the_largest_value_and_hit_by_radius() {
        let rings = radial_rings(&slices(&[Some(50.), Some(100.), None]), &HashSet::new());
        assert_eq!(rings.len(), 3);
        assert!((rings[0].3 - PI).abs() < 1e-5 && (rings[1].3 - TAU).abs() < 1e-5 && rings[2].3 == 0.);
        assert_eq!(ring_at(rings[1].1 + 1., &rings), Some(1));
        assert_eq!(ring_at(1., &rings), None);
    }

    #[test]
    fn segments_are_found_by_fraction() {
        let segs = segments(&slices(&[Some(1.), Some(3.)]), &HashSet::new());
        assert_eq!(segment_at(0.1, &segs), Some(0));
        assert_eq!(segment_at(0.5, &segs), Some(1));
        assert_eq!(segment_at(1.0, &segs), None);
    }

    #[test]
    fn a_round_chart_tooltip_sits_off_the_disc() {
        // A slice at two o'clock: above the disc, growing leftward toward the middle.
        let a = beside_disc((100., 100.), 100., PI / 3.);
        assert!(a.y == px(0.).into() && !a.down && !a.right);
        // At seven o'clock: below the disc, growing rightward.
        let a = beside_disc((100., 100.), 100., 7. * PI / 6.);
        assert!(a.y == px(200.).into() && a.down && a.right);
    }
}

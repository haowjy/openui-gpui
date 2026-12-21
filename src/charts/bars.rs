//! [`BarChart`]: grouped or stacked bars, vertical or horizontal. Bars are elements positioned
//! in fractions of the plot, so one set of marks serves both orientations.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _,
    Window, div, prelude::FluentBuilder as _, px, relative,
};

use super::{
    Anchor, Common, Ink, Series, Table,
    axes::{Axis, Frame, TickWidth, band_at, label_stride, text_width},
    hover_layer, series_color, setters, tooltip,
};

const DEFAULT_HEIGHT: f32 = 240.;
/// Axis labels, axis title and legend under a plot, for the placeholder's footprint.
pub(crate) const AXIS_AND_LEGEND: f32 = 48.;
/// Most category labels shown under a plot before they thin out.
pub(crate) const MAX_X_LABELS: usize = 12;
/// The share of a category's band its bars may fill.
const BAND_FILL: f32 = 0.76;

/// A bar chart of one or more series over categories: side by side or, with [`stacked`](Self::stacked), stacked,
/// positives up from zero and negatives down; vertical (default) or horizontal.
#[derive(IntoElement)]
pub struct BarChart {
    common: Common,
    table: Table,
    stacked: bool,
    horizontal: bool,
}

setters!(BarChart, [common], axes);

impl BarChart {
    /// Bars for each category label, one per series.
    #[track_caller]
    pub fn new(
        labels: impl IntoIterator<Item = impl Into<SharedString>>,
        series: impl IntoIterator<Item = Series>,
    ) -> Self {
        Self {
            common: Common::new(DEFAULT_HEIGHT),
            table: Table::new(labels, series),
            stacked: false,
            horizontal: false,
        }
    }

    /// Stack each category's series into one bar.
    pub fn stacked(mut self) -> Self {
        self.stacked = true;
        self
    }

    /// Lay categories down the left with bars growing rightward. The plot's height follows the
    /// number of categories, so [`height`](Self::height) is ignored.
    pub fn horizontal(mut self) -> Self {
        self.horizontal = true;
        self
    }
}

impl RenderOnce for BarChart {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let n = self.table.len();
        let footprint = self.common.height + AXIS_AND_LEGEND;
        let live = match self.common.state(n > 0, footprint, window, cx) {
            Ok(live) => live,
            Err(placeholder) => return placeholder,
        };
        let Self { common, table, stacked, horizontal } = self;
        let vertical = !horizontal;
        let ink = Ink::of(cx);
        let hovered = live.hovered.map(|(i, _)| i).filter(|i| *i < n);
        let extents = if stacked { stack_by_sign(&table, n, &live.hidden) } else { grouped(&table, n, &live.hidden) };
        let value = Axis::from_zero(
            extents.iter().flatten().flatten().flat_map(|(a, b)| [*a, *b]),
            if vertical { (common.height / 48.).floor().max(2.) as usize } else { 5 },
        );

        let visible = (0..table.series.len()).filter(|s| live.shown(*s)).count().max(1);
        let bar_thickness = if stacked || visible <= 2 { 16. } else { 10. };
        let row_height = if stacked { 1 } else { visible } as f32 * (bar_thickness + 2.) + 14.;
        let height = if vertical { common.height } else { n as f32 * row_height };

        let bands = extents.iter().enumerate().map(|(i, bars)| {
            let ends = SignEnds::of(bars);
            let bar = |s: usize, (base, end): (f64, f64)| {
                let (lo, hi) = (value.frac(base.min(end)), value.frac(base.max(end)));
                let positive = end >= base;
                // The far end is the top (vertical) or right (horizontal).
                let round_far = positive && (!stacked || ends.last_pos == Some(s));
                let round_near = !positive && (!stacked || ends.last_neg == Some(s));
                let sep_near = stacked && positive && ends.first_pos != Some(s);
                let sep_far = stacked && !positive && ends.first_neg != Some(s);
                let d = div().absolute().bg(series_color(s, cx)).border_color(ink.surface);
                if vertical {
                    d.left_0()
                        .right_0()
                        .top(relative(1. - hi))
                        .bottom(relative(lo))
                        .min_h(px(1.))
                        .when(sep_near, |d| d.border_b(px(1.)))
                        .when(sep_far, |d| d.border_t(px(1.)))
                        .when(round_far, |d| d.rounded_t(px(3.)))
                        .when(round_near, |d| d.rounded_b(px(3.)))
                } else {
                    d.top_0()
                        .bottom_0()
                        .left(relative(lo))
                        .right(relative(1. - hi))
                        .min_w(px(1.))
                        .when(sep_near, |d| d.border_l(px(1.)))
                        .when(sep_far, |d| d.border_r(px(1.)))
                        .when(round_far, |d| d.rounded_r(px(3.)))
                        .when(round_near, |d| d.rounded_l(px(3.)))
                }
            };
            let track = || {
                if vertical {
                    div().relative().h_full().flex_1().max_w(px(if stacked { 40. } else { 28. }))
                } else {
                    div().relative().w_full().h(px(bar_thickness))
                }
            };
            let shown = bars.iter().enumerate().filter(|(s, _)| live.shown(*s));
            let tracks: Vec<_> = if stacked {
                vec![track().children(shown.filter_map(|(s, e)| e.map(|e| bar(s, e))))]
            } else {
                shown.map(|(s, e)| track().children(e.map(|e| bar(s, e)))).collect()
            };
            let band =
                if vertical {
                    div().flex().h_full().flex_1().justify_center().child(
                        div().flex().h_full().w(relative(BAND_FILL)).justify_center().gap(px(2.)).children(tracks),
                    )
                } else {
                    div().flex().flex_col().w_full().h(px(row_height)).justify_center().gap(px(2.)).children(tracks)
                };
            band.when(hovered == Some(i), |d| d.bg(ink.muted.opacity(0.08)).rounded(px(4.)))
        });
        let marks =
            div().absolute().top_0().left_0().size_full().flex().when(horizontal, |d| d.flex_col()).children(bands);
        let tip = hovered.and_then(|i| {
            let rows = table.tooltip_rows(i, &live, cx);
            (!rows.is_empty()).then(|| tooltip(band_anchor(i, n, vertical), Some(table.label(i)), rows))
        });
        let hover = hover_layer(&live, move |p, size| {
            let (along, len) = if vertical { (p.x, size.width) } else { (p.y, size.height) };
            band_at(f32::from(along), f32::from(len), n).map(|i| (i, 0))
        });

        let categories = || {
            let stride = if vertical { label_stride(n, MAX_X_LABELS) } else { 1 };
            (0..n).step_by(stride).map(|i| ((i as f32 + 0.5) / n as f32, table.label(i))).collect::<Vec<_>>()
        };
        let values = || if table.has_values() { value.labels() } else { Vec::new() };
        let span = label_stride(n, MAX_X_LABELS) as f32 / n as f32;
        let frame = if vertical {
            let left: Vec<_> = values().into_iter().map(|(at, t)| (1. - at, t)).collect();
            let left_width = text_width(left.iter().map(|(_, t)| t.chars().count()).max().unwrap_or(0));
            Frame {
                height,
                left,
                left_width,
                bottom: categories(),
                bottom_width: TickWidth::Band(span),
                h_grid: value.grid().into_iter().map(|(at, zero)| (1. - at, zero)).collect(),
                v_grid: Vec::new(),
                x_title: common.x_label,
                y_title: common.y_label,
                legend: table.legend(&live, cx),
            }
        } else {
            let chars = (0..n).map(|i| table.label(i).chars().count()).max().unwrap_or(0);
            Frame {
                height,
                left: categories(),
                left_width: text_width(chars).clamp(px(40.), px(180.)),
                bottom: values(),
                bottom_width: TickWidth::Fixed(64.),
                h_grid: Vec::new(),
                v_grid: value.grid(),
                x_title: common.x_label,
                y_title: common.y_label,
                legend: table.legend(&live, cx),
            }
        };
        let plot: [AnyElement; 2] = [marks.into_any_element(), hover];
        div().id(common.id).w_full().child(frame.render(plot.into_iter().chain(tip), ink)).into_any_element()
    }
}

/// Where category `i`'s tooltip hangs: beside its band on the side with more room (vertical), or
/// above or below its row at the plot's right edge (horizontal), so it never covers the bars.
fn band_anchor(i: usize, n: usize, vertical: bool) -> Anchor {
    let (center, half) = ((i as f32 + 0.5) / n as f32, 0.5 / n as f32);
    let first_half = center < 0.5;
    let edge = relative(if first_half { center + half } else { center - half });
    if vertical {
        Anchor { x: edge, y: px(0.).into(), right: first_half, down: true, gap: 6. }
    } else {
        Anchor { x: relative(1.), y: edge, right: false, down: first_half, gap: 4. }
    }
}

/// One category's bars as `(base, end)` per series; `None` for a hidden series or missing value.
type Extents = Vec<Vec<Option<(f64, f64)>>>;

/// Per category, each visible series stacked by sign: positives up from zero, negatives down.
fn stack_by_sign(table: &Table, n: usize, hidden: &HashSet<usize>) -> Extents {
    (0..n)
        .map(|i| {
            let (mut up, mut down) = (0., 0.);
            (0..table.series.len())
                .map(|s| {
                    let v = table.value(s, i).filter(|_| !hidden.contains(&s))?;
                    let total = if v >= 0. { &mut up } else { &mut down };
                    let base = *total;
                    *total += v;
                    Some((base, base + v))
                })
                .collect()
        })
        .collect()
}

/// Per category, each visible series' bar from zero to its value.
fn grouped(table: &Table, n: usize, hidden: &HashSet<usize>) -> Extents {
    (0..n)
        .map(|i| {
            (0..table.series.len())
                .map(|s| table.value(s, i).filter(|_| !hidden.contains(&s)).map(|v| (0., v)))
                .collect()
        })
        .collect()
}

/// The innermost and outermost positive and negative bars of one category, so stacked bars round
/// only their outer ends and draw separators only between same-sign neighbours.
struct SignEnds {
    first_pos: Option<usize>,
    last_pos: Option<usize>,
    first_neg: Option<usize>,
    last_neg: Option<usize>,
}

impl SignEnds {
    fn of(bars: &[Option<(f64, f64)>]) -> Self {
        let mut ends = SignEnds { first_pos: None, last_pos: None, first_neg: None, last_neg: None };
        for (s, (base, end)) in bars.iter().enumerate().filter_map(|(s, e)| Some((s, (*e)?))) {
            let (first, last) = if end >= base {
                (&mut ends.first_pos, &mut ends.last_pos)
            } else {
                (&mut ends.first_neg, &mut ends.last_neg)
            };
            first.get_or_insert(s);
            *last = Some(s);
        }
        ends
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Table {
        Table::new(
            ["a", "b"],
            [
                Series::new("up", [Some(10.), Some(5.)]),
                Series::new("mixed", [Some(-4.), None]),
                Series::new("more", [Some(6.), Some(-2.)]),
            ],
        )
    }

    #[test]
    fn bars_stack_positives_up_and_negatives_down() {
        let e = stack_by_sign(&table(), 2, &HashSet::new());
        assert_eq!(e[0], vec![Some((0., 10.)), Some((0., -4.)), Some((10., 16.))]);
        assert_eq!(e[1], vec![Some((0., 5.)), None, Some((0., -2.))]);
    }

    #[test]
    fn hidden_series_leave_the_stack() {
        let e = stack_by_sign(&table(), 2, &HashSet::from([0]));
        assert_eq!(e[0], vec![None, Some((0., -4.)), Some((0., 6.))]);
        assert_eq!(grouped(&table(), 2, &HashSet::from([2]))[1], vec![Some((0., 5.)), None, None]);
    }

    #[test]
    fn stacked_ends_are_found_per_sign() {
        let ends = SignEnds::of(&stack_by_sign(&table(), 2, &HashSet::new())[0]);
        assert_eq!((ends.first_pos, ends.last_pos), (Some(0), Some(2)));
        assert_eq!((ends.first_neg, ends.last_neg), (Some(1), Some(1)));
    }

    #[test]
    fn tooltips_hang_beside_the_band_not_over_it() {
        // First of four bands: the box grows rightward from the band's right edge.
        let a = band_anchor(0, 4, true);
        assert!(a.right && a.x == relative(0.25));
        // Last band: leftward from its left edge.
        let a = band_anchor(3, 4, true);
        assert!(!a.right && a.x == relative(0.75));
    }
}

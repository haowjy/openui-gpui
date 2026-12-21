//! Interactive multi-series charts drawn with GPUI and gpui-component: bar (grouped or stacked,
//! vertical or horizontal), line, area, radar, pie, radial, single stacked bar and scatter.
//! Free of `openui-gpui-lang`: `components/charts.rs` maps OpenUI props onto these. Why they are
//! drawn here rather than with gpui-component's charts: `.context/CONTEXT.md`.

mod axes;
mod bars;
mod points;
mod proportion;
mod radar;
mod scatter;

use std::collections::HashSet;

use gpui::{
    AnyElement, App, Bounds, Canvas, DefiniteLength, ElementId, Entity, Hitbox, HitboxBehavior, Hsla,
    InteractiveElement as _, IntoElement as _, MouseMoveEvent, ParentElement as _, Pixels, Point, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, fill, point, prelude::FluentBuilder as _, px,
    rgb, size,
};
use gpui_component::{ActiveTheme as _, h_flex, plot::tooltip::Tooltip, skeleton::Skeleton};

pub(crate) use bars::BarChart;
pub(crate) use points::{AreaChart, CurveKind, LineChart};
pub(crate) use proportion::{PieChart, RadialChart, SingleStackedBarChart};
pub(crate) use radar::RadarChart;
pub(crate) use scatter::{ScatterChart, ScatterPoint, ScatterSeries};

/// One named series of a category chart. A missing value (`None`, or a non-finite number) draws
/// a gap, never a zero.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    name: SharedString,
    values: Vec<Option<f64>>,
}

impl Series {
    /// A series whose `None` values are gaps.
    pub fn new(name: impl Into<SharedString>, values: impl IntoIterator<Item = Option<f64>>) -> Self {
        Self { name: name.into(), values: values.into_iter().map(finite).collect() }
    }
}

/// One slice of a [`PieChart`], [`RadialChart`] or [`SingleStackedBarChart`]. A slice whose value
/// hasn't arrived (`None`, or a non-finite number) shows `…` in the legend and takes no room.
#[derive(Clone, Debug, PartialEq)]
pub struct Slice {
    label: SharedString,
    value: Option<f64>,
}

impl Slice {
    pub fn new(label: impl Into<SharedString>, value: impl Into<Option<f64>>) -> Self {
        Self { label: label.into(), value: finite(value.into()) }
    }

    /// The value when it is drawable: present and above zero.
    fn positive(&self) -> Option<f64> {
        self.value.filter(|v| *v > 0.)
    }
}

pub(crate) fn finite(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite())
}

/// What the pointer is on: an index (category, slice, spoke) and, for scatter charts, the point
/// within that dataset.
pub(crate) type Target = (usize, usize);

/// Per-chart interaction state, kept by the chart itself with `window.use_keyed_state`.
#[derive(Default)]
pub(crate) struct ChartState {
    hidden: HashSet<usize>,
    hovered: Option<Target>,
}

impl ChartState {
    /// Toggles item `index` of `total` in or out of view, refusing to hide the last visible one.
    fn toggle(&mut self, index: usize, total: usize) {
        if !self.hidden.remove(&index) && self.hidden.len() + 1 < total {
            self.hidden.insert(index);
        }
        self.hovered = None;
    }

    /// Whether the hover target changed, so the view re-renders only then and not on every pixel
    /// of mouse movement (`use_keyed_state` re-renders the whole OpenUI page on each notify).
    fn set_hover(&mut self, hovered: Option<Target>) -> bool {
        std::mem::replace(&mut self.hovered, hovered) != hovered
    }
}

/// The parts of a chart every chart type sets the same way.
pub(crate) struct Common {
    id: ElementId,
    loading: bool,
    x_label: Option<SharedString>,
    y_label: Option<SharedString>,
    height: f32,
}

impl Common {
    #[track_caller]
    fn new(height: f32) -> Self {
        Self {
            id: ElementId::CodeLocation(*std::panic::Location::caller()),
            loading: false,
            x_label: None,
            y_label: None,
            height,
        }
    }

    /// The chart's state for this frame, or the placeholder to draw when there is nothing to plot
    /// yet. Labels alone don't count: mid-stream they arrive before any series value, and drawing
    /// them would show an empty grid that the first value then rescales.
    fn state(&self, has_data: bool, footprint: f32, window: &mut Window, cx: &mut App) -> Result<Live, AnyElement> {
        if !has_data {
            return Err(placeholder(self.loading, footprint, cx));
        }
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| ChartState::default());
        let (hidden, hovered) = {
            let s = state.read(cx);
            (s.hidden.clone(), s.hovered)
        };
        Ok(Live { state, hidden, hovered })
    }
}

/// A chart's interaction state as read for this frame.
pub(crate) struct Live {
    state: Entity<ChartState>,
    hidden: HashSet<usize>,
    hovered: Option<Target>,
}

impl Live {
    fn shown(&self, index: usize) -> bool {
        !self.hidden.contains(&index)
    }
}

/// Gives a chart type the setters it shares with the others; `[...]` is the path to its `Common`.
macro_rules! setters {
    ($ty:ty, [$($c:tt)+]) => {
        impl $ty {
            /// Names this chart's element, which keys its legend and hover state. Defaults to the
            /// place `new` was called; set one when a single call site draws several charts.
            pub fn id(mut self, id: impl Into<gpui::ElementId>) -> Self {
                self.$($c)+.id = id.into();
                self
            }

            /// While the data is still coming and none has arrived, draw a skeleton the size of
            /// the chart instead of "No data to chart".
            pub fn loading(mut self, loading: bool) -> Self {
                self.$($c)+.loading = loading;
                self
            }
        }
    };
    ($ty:ty, [$($c:tt)+], axes) => {
        setters!($ty, [$($c)+]);
        impl $ty {
            /// The title under the horizontal axis.
            pub fn x_label(mut self, label: impl Into<Option<gpui::SharedString>>) -> Self {
                self.$($c)+.x_label = label.into();
                self
            }

            /// The title above the vertical axis.
            pub fn y_label(mut self, label: impl Into<Option<gpui::SharedString>>) -> Self {
                self.$($c)+.y_label = label.into();
                self
            }

            /// The plot's height in pixels, clamped to `100..=800`.
            pub fn height(mut self, height: f32) -> Self {
                if height.is_finite() {
                    self.$($c)+.height = height.clamp(100., 800.);
                }
                self
            }
        }
    };
}
pub(crate) use setters;

/// The categorical palette: eight hues in a fixed order, stepped separately for light and dark
/// surfaces so adjacent series stay apart for colour-blind readers too. A ninth series cycles.
const LIGHT_PALETTE: [u32; 8] = [0x257de0, 0xf47230, 0x00b894, 0xf2a600, 0xee7fac, 0x008a17, 0x6a4ce2, 0xec4647];
const DARK_PALETTE: [u32; 8] = [0x338ced, 0xe76624, 0x00a888, 0xd28e05, 0xe24d8b, 0x0aac23, 0x9887ef, 0xeb6263];

pub(crate) fn series_color(index: usize, cx: &App) -> Hsla {
    let palette = if cx.theme().is_dark() { DARK_PALETTE } else { LIGHT_PALETTE };
    rgb(palette[index % palette.len()]).into()
}

/// Category labels and series of a category chart.
pub(crate) struct Table {
    labels: Vec<SharedString>,
    series: Vec<Series>,
}

impl Table {
    fn new(
        labels: impl IntoIterator<Item = impl Into<SharedString>>,
        series: impl IntoIterator<Item = Series>,
    ) -> Self {
        Self { labels: labels.into_iter().map(Into::into).collect(), series: series.into_iter().collect() }
    }

    /// How many categories to lay out: the labels, or more where values ran ahead of them.
    fn len(&self) -> usize {
        self.series.iter().map(|s| s.values.len()).chain([self.labels.len()]).max().unwrap_or(0)
    }

    fn label(&self, i: usize) -> SharedString {
        self.labels.get(i).cloned().unwrap_or_default()
    }

    fn value(&self, s: usize, i: usize) -> Option<f64> {
        self.series[s].values.get(i).copied().flatten()
    }

    /// Whether any series has a value to plot.
    fn has_values(&self) -> bool {
        self.series.iter().any(|s| s.values.iter().any(Option::is_some))
    }

    /// Category `i`'s tooltip: a row per visible series, `—` where it has no value.
    fn tooltip_rows(&self, i: usize, live: &Live, cx: &App) -> Vec<TipRow> {
        (0..self.series.len())
            .filter(|s| live.shown(*s))
            .map(|s| TipRow {
                color: Some(series_color(s, cx)),
                label: self.series[s].name.clone(),
                value: self.value(s, i).map_or("—".into(), axes::format_tooltip_value).into(),
            })
            .collect()
    }

    fn legend(&self, live: &Live, cx: &App) -> AnyElement {
        legend(self.series.iter().map(|s| (s.name.clone(), None)), false, live, cx).into_any_element()
    }
}

/// Text and line colours shared by every chart.
#[derive(Clone, Copy)]
pub(crate) struct Ink {
    foreground: Hsla,
    muted: Hsla,
    grid: Hsla,
    surface: Hsla,
    /// The unfilled part of a radial ring or a stacked bar.
    track: Hsla,
}

impl Ink {
    fn of(cx: &App) -> Ink {
        let theme = cx.theme();
        Ink {
            foreground: theme.foreground,
            muted: theme.muted_foreground,
            grid: theme.border,
            surface: theme.background,
            track: theme.muted,
        }
    }
}

/// What a chart draws before it has data: a skeleton of its size while loading, else a note.
fn placeholder(loading: bool, height: f32, cx: &App) -> AnyElement {
    if loading {
        return Skeleton::new().w_full().h(px(height)).rounded_md().into_any_element();
    }
    div()
        .w_full()
        .py_6()
        .text_center()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child("No data to chart")
        .into_any_element()
}

/// A colour key for a legend.
fn swatch(color: Hsla) -> gpui::Div {
    div().size(px(10.)).flex_none().rounded(px(3.)).bg(color)
}

/// A clickable legend: each item toggles its series or slice, keeping at least one visible.
/// `items` are labels and, for slices, the figure shown beside them. A `column` legend sits beside
/// a pie; a row wraps under the plot.
fn legend(
    items: impl ExactSizeIterator<Item = (SharedString, Option<SharedString>)>,
    column: bool,
    live: &Live,
    cx: &App,
) -> gpui::Div {
    let total = items.len();
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .map(|d| {
            if column {
                d.flex_col().gap_1p5().min_w(px(156.)).text_sm()
            } else {
                d.w_full().flex_wrap().justify_center().gap_x_4().gap_y_1().text_xs()
            }
        })
        .text_color(muted)
        .children(items.enumerate().map(|(i, (label, figure))| {
            let hidden = !live.shown(i);
            let state = live.state.clone();
            h_flex()
                .id(("legend", i))
                .gap(px(if column { 8. } else { 6. }))
                .cursor_pointer()
                .when(hidden, |d| d.opacity(0.35))
                .on_click(move |_, _, cx| {
                    state.update(cx, |s, cx| {
                        s.toggle(i, total);
                        cx.notify();
                    });
                })
                .child(swatch(series_color(i, cx)))
                .child(
                    div()
                        .when(column, |d| d.flex_1().text_color(cx.theme().foreground))
                        .truncate()
                        .when(hidden, |d| d.line_through())
                        .child(label),
                )
                .children(figure)
        }))
}

/// Where a tooltip box sits: the point it hangs from (relative to the plot) and which way it
/// grows from there, chosen per chart so the box never covers the mark it describes.
pub(crate) struct Anchor {
    x: DefiniteLength,
    y: DefiniteLength,
    right: bool,
    down: bool,
    gap: f32,
}

pub(crate) struct TipRow {
    color: Option<Hsla>,
    label: SharedString,
    value: SharedString,
}

/// A hover card from gpui-component's plot tooltip. Its box is deferred, so it paints over the
/// axis labels and legend that come after the plot. The tooltip flips toward the middle of the
/// area it is given; giving it a zero-sized area at the anchor makes it grow the way `anchor` says.
fn tooltip(anchor: Anchor, title: Option<SharedString>, rows: Vec<TipRow>) -> AnyElement {
    let within = size(px(if anchor.right { 1. } else { 0. }), px(if anchor.down { 1. } else { 0. }));
    let mut tip = Tooltip::new(point(px(0.), px(0.)), within).gap(px(anchor.gap)).glide(false).progress(1.);
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        tip = tip.title(title);
    }
    for row in rows {
        tip = match row.color {
            Some(color) => tip.row(color, row.label, row.value),
            None => tip.plain_row(row.label, row.value),
        };
    }
    div().absolute().left(anchor.x).top(anchor.y).size_0().child(tip).into_any_element()
}

/// The plot's canvas, and the one hover owner every chart shares: it paints with `paint`, and on
/// each mouse move asks the chart's pure `hit` function what is under the pointer (relative to
/// the plot's origin). The hitbox makes hover occlusion-aware: nothing is hovered under a popup.
pub(crate) fn plot_canvas(
    live: &Live,
    hit: impl Fn(Point<Pixels>, Size<Pixels>) -> Option<Target> + 'static,
    paint: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> Canvas<Hitbox> {
    let state = live.state.clone();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            paint(bounds, window, cx);
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                let next = hitbox.is_hovered(window).then(|| hit(e.position - bounds.origin, bounds.size)).flatten();
                state.update(cx, |s, cx| {
                    if s.set_hover(next) {
                        cx.notify();
                    }
                });
            });
        },
    )
}

/// A plot overlay that only tracks hover (for marks laid out as elements).
pub(crate) fn hover_layer(
    live: &Live,
    hit: impl Fn(Point<Pixels>, Size<Pixels>) -> Option<Target> + 'static,
) -> AnyElement {
    plot_canvas(live, hit, |_, _, _| {}).absolute().top_0().left_0().size_full().into_any_element()
}

pub(crate) fn paint_dot(window: &mut Window, center: Point<Pixels>, radius: f32, color: Hsla) {
    let d = px(radius * 2.);
    window.paint_quad(fill(Bounds::centered_at(center, size(d, d)), color).corner_radii(px(radius)));
}

/// A hovered datum's emphasis: a dot ringed in the surface colour.
pub(crate) fn paint_active_dot(window: &mut Window, center: Point<Pixels>, color: Hsla, ink: Ink) {
    paint_dot(window, center, 5.2, ink.surface);
    paint_dot(window, center, 3.4, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legend_toggle_keeps_one_item_visible() {
        let mut s = ChartState::default();
        s.toggle(0, 2);
        assert!(s.hidden.contains(&0));
        s.toggle(1, 2);
        assert!(!s.hidden.contains(&1), "the last visible item stays");
        s.toggle(0, 2);
        assert!(s.hidden.is_empty());
        let mut single = ChartState::default();
        single.toggle(0, 1);
        assert!(single.hidden.is_empty());
    }

    #[test]
    fn hover_reports_only_changes() {
        let mut s = ChartState::default();
        assert!(s.set_hover(Some((1, 0))));
        assert!(!s.set_hover(Some((1, 0))));
        assert!(s.set_hover(None));
        assert!(!s.set_hover(None));
    }

    #[test]
    fn constructors_turn_non_finite_values_into_gaps() {
        let s = Series::new("a", [Some(1.), Some(f64::NAN), None, Some(f64::INFINITY)]);
        assert_eq!(s.values, vec![Some(1.), None, None, None]);
        assert_eq!(Slice::new("c", f64::NAN).value, None);
        assert_eq!(Slice::new("d", 3.).value, Some(3.));
    }
}

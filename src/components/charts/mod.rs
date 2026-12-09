//! Charts: `BarChart`, `HorizontalBarChart`, `LineChart`, `AreaChart` (cartesian), `PieChart`,
//! `RadialChart`, `SingleStackedBarChart` (proportions), `RadarChart`, `ScatterChart`, and the
//! data carriers `Series`, `Slice`, `ScatterSeries`, `Point`, which their charts read and which
//! draw nothing on their own.
//!
//! Chart data streams in as column arrays that grow mid-reply, may disagree in length, hold
//! nulls or strings, or come from a `Query` that answers after the stream ends. Everything here
//! reads it forgivingly ([`num`], [`Table`], [`Slices`]) and draws what has arrived. Positions
//! are fractions of the plot, laid out by GPUI, so bars, axes and tooltips are plain elements;
//! only curves and arcs are painted on a `canvas`. Why the module is shaped this way:
//! `src/components/charts/.context/CONTEXT.md`.

mod cartesian;
mod proportion;
mod radar;
mod scatter;

use gpui::{AnyElement, Hsla, IntoElement as _, ParentElement as _, SharedString, Styled as _, div, px, relative, rgb};
use gpui_component::{ActiveTheme as _, h_flex, skeleton::Skeleton, v_flex};
use openui_gpui_lang::{Value, js};

use crate::render::{Props, Registry, RenderCx};

pub(crate) fn register(registry: &mut Registry) {
    cartesian::register(registry);
    proportion::register(registry);
    radar::register(registry);
    scatter::register(registry);
    // Data carriers: their chart reads them. Standing alone they draw nothing, as in OpenUI.
    for name in ["Series", "Slice", "ScatterSeries", "Point"] {
        registry.register(name, |_, _| gpui::Empty.into_any_element());
    }
}

/// A value as a number, or `None` when missing (null, NaN, empty or non-numeric text). OpenUI's
/// `toChartNumber`: booleans plot as 1/0, numeric strings as their number.
pub(super) fn num(value: &Value) -> Option<f64> {
    match value {
        Value::Num(n) => n.is_finite().then_some(*n),
        Value::Bool(b) => Some(if *b { 1. } else { 0. }),
        Value::Str(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    }
}

/// A category label: text as written, a number as JavaScript prints it, nothing for the rest.
fn label(value: &Value) -> SharedString {
    match value {
        Value::Str(s) => s.clone().into(),
        Value::Num(_) | Value::Bool(_) => js::to_string(value).into(),
        _ => SharedString::default(),
    }
}

/// One named series of a 2D chart, `None` where a value is null or not yet a number.
pub(super) struct SeriesData {
    pub name: SharedString,
    pub values: Vec<Option<f64>>,
}

/// The data of a 2D chart: category labels and the series plotted over them, read from
/// `labels` and `series` the way OpenUI's `buildChartData` does: `Series(...)` elements, or
/// tabular rows from a query (`labels` = column names, `series` = `[[category, v1, v2], ...]`).
pub(super) struct Table {
    pub labels: Vec<SharedString>,
    pub series: Vec<SeriesData>,
}

impl Table {
    pub fn of(props: Props) -> Table {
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
            let names = labels.iter().skip(1).map(label);
            return Table {
                labels: rows.iter().map(|row| row.first().map(label).unwrap_or_default()).collect(),
                series: names
                    .enumerate()
                    .map(|(i, name)| SeriesData {
                        name,
                        values: rows.iter().map(|row| row.get(i + 1).and_then(num)).collect(),
                    })
                    .collect(),
            };
        }
        Table {
            labels: labels.iter().map(label).collect(),
            series: props
                .elements("series")
                .enumerate()
                .map(|(i, s)| {
                    let p = Props::of(s);
                    SeriesData {
                        name: p.text("category").unwrap_or_else(|| format!("Series {}", i + 1).into()),
                        values: p.list("values").iter().map(num).collect(),
                    }
                })
                .collect(),
        }
    }

    /// How many categories to lay out: the labels, or more where values ran ahead of them, so
    /// each value keeps its place as the rest arrive.
    pub fn len(&self) -> usize {
        self.series.iter().map(|s| s.values.len()).chain([self.labels.len()]).max().unwrap_or(0)
    }

    pub fn label(&self, i: usize) -> SharedString {
        self.labels.get(i).cloned().unwrap_or_default()
    }

    pub fn has_values(&self) -> bool {
        self.series.iter().any(|s| s.values.iter().any(Option::is_some))
    }

    pub fn legend(&self, cx: &gpui::App) -> Vec<(SharedString, Hsla)> {
        self.series.iter().enumerate().map(|(i, s)| (s.name.clone(), series_color(i, cx))).collect()
    }
}

/// The slices of a 1D chart (`PieChart`, `RadialChart`, `SingleStackedBarChart`): `labels` and
/// `values` arrays, or `Slice(...)` elements in `labels` as older replies write them.
pub(super) struct Slices(pub Vec<(SharedString, Option<f64>)>);

/// Distinct colours a proportion chart shows before folding the rest into "Other".
const MAX_SLICES: usize = 8;

impl Slices {
    pub fn of(props: Props) -> Slices {
        let values = props.list("values");
        let mut slices: Vec<_> = if values.is_empty() {
            props
                .elements("labels")
                .map(|s| {
                    let p = Props::of(s);
                    (p.text("category").unwrap_or_default(), p.get("value").and_then(num))
                })
                .collect()
        } else {
            let labels = props.list("labels");
            (0..labels.len().max(values.len()))
                .map(|i| (labels.get(i).map(label).unwrap_or_default(), values.get(i).and_then(num)))
                .collect()
        };
        // Past eight colours slices stop being told apart: the tail becomes "Other".
        if slices.len() > MAX_SLICES {
            let rest = slices.split_off(MAX_SLICES - 1);
            let sum = rest.iter().filter_map(|(_, v)| *v).sum();
            slices.push(("Other".into(), Some(sum)));
        }
        Slices(slices)
    }

    /// The total of the positive values drawn.
    pub fn total(&self) -> f64 {
        self.0.iter().filter_map(|(_, v)| v.filter(|v| *v > 0.)).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Legend rows: colour, label, and the value, with its share of the total if `shares`.
    pub fn legend(&self, shares: bool, rcx: &RenderCx) -> AnyElement {
        let total = self.total();
        let muted = rcx.cx.theme().muted_foreground;
        v_flex()
            .gap_1p5()
            .min_w(px(140.))
            .children(self.0.iter().enumerate().map(|(i, (name, value))| {
                let figure = match value {
                    Some(v) if shares && total > 0. => {
                        format!("{} · {:.0}%", format_value(*v), v.max(0.) / total * 100.)
                    }
                    Some(v) => format_value(*v),
                    None => "…".into(),
                };
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(swatch(series_color(i, rcx.cx)))
                    .child(div().flex_1().truncate().child(name.clone()))
                    .child(div().text_color(muted).child(figure))
            }))
            .into_any_element()
    }
}

/// The categorical palette: eight hues in a fixed order, stepped separately for light and dark
/// surfaces so adjacent series stay apart for colour-blind readers too (validated with the
/// dataviz skill's checker). The colour follows the series' position, so a series that
/// streams in later never repaints the ones before it.
const LIGHT: [u32; 8] = [0x257de0, 0xf47230, 0x00b894, 0xf2a600, 0xee7fac, 0x008a17, 0x6a4ce2, 0xec4647];
const DARK: [u32; 8] = [0x338ced, 0xe76624, 0x00a888, 0xd28e05, 0xe24d8b, 0x0aac23, 0x9887ef, 0xeb6263];

pub(super) fn series_color(i: usize, cx: &gpui::App) -> Hsla {
    let ramp = if cx.theme().is_dark() { DARK } else { LIGHT };
    rgb(ramp[i % ramp.len()]).into()
}

/// A number for an axis tick or a legend: compact past a thousand (`12.5k`, `3M`).
pub(super) fn format_value(v: f64) -> String {
    let a = v.abs();
    let (scaled, suffix) = match a {
        a if a >= 1e9 => (v / 1e9, "B"),
        a if a >= 1e6 => (v / 1e6, "M"),
        a if a >= 1e4 => (v / 1e3, "k"),
        _ => (v, ""),
    };
    let rounded = (scaled * 100.).round() / 100.;
    format!("{}{suffix}", js::number_to_string(rounded))
}

/// A linear value axis with "nice" ticks (1, 2 or 5 × 10ⁿ) spanning the data. The domain is the
/// first and last tick, so the ticks are evenly spaced and the axis moves only when the data
/// crosses one: growing data doesn't make it jitter.
pub(super) struct Axis {
    pub ticks: Vec<f64>,
}

impl Axis {
    /// Ticks covering `lo..hi`, about `count` of them.
    pub fn new(lo: f64, hi: f64, count: usize) -> Axis {
        let (lo, hi) = match (lo, hi) {
            (lo, hi) if lo.is_finite() && hi.is_finite() && hi > lo => (lo, hi),
            (v, _) if v.is_finite() && v > 0. => (0., v),
            (v, _) if v.is_finite() && v < 0. => (v, 0.),
            _ => (0., 1.),
        };
        let raw = (hi - lo) / count.max(1) as f64;
        if !raw.is_finite() || raw <= 0. {
            return Axis { ticks: vec![lo, hi] };
        }
        let magnitude = 10f64.powf(raw.log10().floor());
        let step = [1., 2., 2.5, 5., 10.]
            .into_iter()
            .map(|m| m * magnitude)
            .find(|s| *s >= raw && s.is_finite() && *s > 0.)
            .unwrap_or(raw);
        let (start_f, end_f) = ((lo / step).floor(), (hi / step).ceil());
        if !start_f.is_finite() || !end_f.is_finite() || end_f - start_f > 64. {
            return Axis { ticks: vec![lo, hi] };
        }
        let (start, end) = (start_f as i64, end_f as i64);
        Axis { ticks: (start..=end).map(|k| k as f64 * step).collect() }
    }

    /// An axis through zero covering `values`, as OpenUI's bar, line and area charts draw it.
    pub fn from_zero(values: impl IntoIterator<Item = f64>, count: usize) -> Axis {
        let (lo, hi) = values.into_iter().fold((0f64, 0f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
        Axis::new(lo, hi, count)
    }

    pub fn lo(&self) -> f64 {
        self.ticks.first().copied().unwrap_or(0.)
    }

    pub fn hi(&self) -> f64 {
        self.ticks.last().copied().unwrap_or(1.)
    }

    /// Where `v` sits along the axis, from 0 (low end) to 1.
    pub fn frac(&self, v: f64) -> f32 {
        let span = self.hi() - self.lo();
        if span <= 0. { 0. } else { ((v - self.lo()) / span) as f32 }
    }

    /// The tick labels' width when laid out down the left of a plot.
    pub fn label_width(&self) -> gpui::Pixels {
        let chars = self.ticks.iter().map(|t| format_value(*t).chars().count()).max().unwrap_or(1);
        px(chars as f32 * 7. + 8.)
    }
}

/// Text and line colours shared by every chart.
#[derive(Clone, Copy)]
pub(super) struct Ink {
    pub muted: Hsla,
    pub grid: Hsla,
    pub surface: Hsla,
    /// The unfilled part of a radial ring or a stacked bar.
    pub track: Hsla,
}

impl Ink {
    pub fn of(cx: &gpui::App) -> Ink {
        let theme = cx.theme();
        Ink { muted: theme.muted_foreground, grid: theme.border, surface: theme.background, track: theme.muted }
    }
}

/// What a chart with nothing to plot shows: a placeholder its height while data may still come
/// (the reply is streaming or a query is fetching), else a quiet note. Not `el.partial`: a reply
/// cut off mid-statement stays partial after it ends, and its data will never come.
pub(super) fn no_data(rcx: &RenderCx, height: f32) -> AnyElement {
    if rcx.loading() {
        return Skeleton::new().w_full().h(px(height)).rounded_md().into_any_element();
    }
    let ink = Ink::of(rcx.cx);
    div().w_full().py_6().text_center().text_sm().text_color(ink.muted).child("No data to chart").into_any_element()
}

/// A colour key for a legend.
pub(super) fn swatch(color: Hsla) -> gpui::Div {
    div().size(px(10.)).flex_none().rounded(px(3.)).bg(color)
}

/// The legend under a chart with more than one series: identity is never colour alone.
pub(super) fn legend(items: &[(SharedString, Hsla)], ink: Ink) -> Option<AnyElement> {
    (items.len() > 1).then(|| {
        h_flex()
            .w_full()
            .flex_wrap()
            .justify_center()
            .gap_x_4()
            .gap_y_1()
            .text_xs()
            .text_color(ink.muted)
            .children(items.iter().map(|(name, color)| h_flex().gap_1p5().child(swatch(*color)).child(name.clone())))
            .into_any_element()
    })
}

/// The plot height a chart's `height` prop asks for, within reason.
pub(super) fn plot_height(props: Props, default: f32) -> f32 {
    props.num("height").map(|h| h as f32).filter(|h| h.is_finite()).map_or(default, |h| h.clamp(100., 800.))
}

/// A label centred on a point `frac` of the way along a horizontal axis.
pub(super) fn x_tick(frac: f32, width: f32, text: SharedString) -> gpui::Div {
    div().absolute().top_0().left(relative(frac)).ml(px(-width / 2.)).w(px(width)).text_center().truncate().child(text)
}

/// A category label occupying its share (`span`, 0..=1) of the plot centred on `frac`, clamped
/// independently at the plot edges so thinned edge ticks keep the full room up to their neighbour
/// without overlapping, with a small inset between neighbours.
fn x_band_tick(frac: f32, span: f32, text: SharedString) -> gpui::Div {
    let raw_left = frac - span / 2.;
    let raw_right = frac + span / 2.;
    let left = raw_left.max(0.);
    let right = raw_right.min(1.);
    let label = div().w_full().truncate().child(text);
    // Clamped edge ticks (only when stride > 1) hug the edge they sit beside so short labels stay
    // under their bar/point while longer ones grow into the open side toward the next tick.
    let label = if raw_left < -1e-4 && raw_right <= 1. + 1e-4 {
        label.text_left()
    } else if raw_right > 1. + 1e-4 && raw_left >= -1e-4 {
        label.text_right()
    } else {
        label.text_center()
    };
    div().absolute().top_0().left(relative(left)).w(relative((right - left).max(0.))).px_1().child(label)
}

/// How a [`Frame`] sizes each x-axis tick label.
#[derive(Clone, Copy)]
pub(super) enum XTickWidth {
    /// Fixed pixel width centred on the tick (numeric axes whose end ticks sit at 0 and 1).
    Fixed(f32),
    /// Fraction of the plot width per shown band (`stride / n`), clamped to the plot edges so
    /// labels expand to fill available room and truncate without overlapping when tight.
    Band(f32),
}

/// The frame of a chart with a value axis down the left: tick labels and grid lines, the plot
/// (`marks`, laid over the grid), labels under it, axis titles and the legend.
pub(super) struct Frame {
    pub height: f32,
    pub y: Axis,
    /// Whether to label the y ticks: not before any value has arrived.
    pub y_labels: bool,
    /// Labels along the bottom: where each sits (0..1 across the plot) and its text.
    pub x_ticks: Vec<(f32, SharedString)>,
    pub x_tick_width: XTickWidth,
    /// Vertical grid lines at the x ticks (numeric x axes).
    pub x_grid: bool,
    pub x_title: Option<SharedString>,
    pub y_title: Option<SharedString>,
    pub legend: Vec<(SharedString, Hsla)>,
}

impl Frame {
    pub fn render(self, marks: impl IntoIterator<Item = AnyElement>, ink: Ink) -> AnyElement {
        let y_width = if self.y_labels { self.y.label_width() } else { px(0.) };
        let grid = self.y.ticks.iter().map(|t| {
            let at = self.y.frac(*t);
            let zero = *t == 0.;
            div().absolute().left_0().right_0().top(relative(1. - at)).h(px(1.)).bg(if zero {
                ink.muted.opacity(0.5)
            } else {
                ink.grid.opacity(0.6)
            })
        });
        let x_grid =
            self.x_ticks.iter().filter(|_| self.x_grid).map(|(at, _)| {
                div().absolute().top_0().bottom_0().left(relative(*at)).w(px(1.)).bg(ink.grid.opacity(0.6))
            });
        let y_labels = self.y.ticks.iter().filter(|_| self.y_labels).map(|t| {
            div()
                .absolute()
                .right(px(6.))
                .top(relative(1. - self.y.frac(*t)))
                .mt(px(-8.))
                .h(px(16.))
                .child(format_value(*t))
        });
        let tick_width = self.x_tick_width;
        v_flex()
            .w_full()
            .gap_1()
            .text_xs()
            .text_color(ink.muted)
            .children(self.y_title.map(|t| div().child(t)))
            .child(
                h_flex()
                    .w_full()
                    .child(div().relative().flex_none().w(y_width).h(px(self.height)).children(y_labels))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h(px(self.height))
                            .children(grid)
                            .children(x_grid)
                            .children(marks),
                    ),
            )
            .child(h_flex().w_full().child(div().flex_none().w(y_width)).child(
                div().relative().flex_1().min_w_0().h(px(18.)).children(self.x_ticks.into_iter().map(|(at, text)| {
                    match tick_width {
                        XTickWidth::Fixed(width) => x_tick(at, width, text),
                        XTickWidth::Band(span) => x_band_tick(at, span, text),
                    }
                })),
            ))
            .children(self.x_title.map(|t| div().w_full().pl(y_width).text_center().child(t)))
            .children(legend(&self.legend, ink).map(|l| div().pt_2().child(l)))
            .into_any_element()
    }
}

/// Which category labels to show along an axis of `n`: all when few, else every k-th so they
/// don't collide. The choice depends only on `n`, so labels keep their places as data grows.
pub(super) fn label_stride(n: usize, max: usize) -> usize {
    n.div_ceil(max.max(1)).max(1)
}

/// Fits `text` in a tooltip.
pub(super) fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut gpui::Window, &mut gpui::App) -> gpui::AnyView {
    let text = text.into();
    move |window, cx| gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

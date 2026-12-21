//! Shared axis scaling, tick formatting, and cartesian chart frame layout.

use gpui::{AnyElement, IntoElement as _, ParentElement as _, SharedString, Styled as _, div, px, relative};
use gpui_component::{h_flex, v_flex};

use crate::Ink;

/// Shortest round-trip decimal formatting (matching JS `Number::toString(10)`).
pub(crate) fn format_number(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let sign = if x < 0.0 { "-" } else { "" };
    let sci = format!("{:e}", x.abs());
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n = exponent + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let exp_sign = if e >= 0 { "+" } else { "-" };
        if k == 1 {
            format!("{digits}e{exp_sign}{}", e.abs())
        } else {
            format!("{}.{}e{exp_sign}{}", &digits[..1], &digits[1..], e.abs())
        }
    };
    format!("{sign}{body}")
}

/// A number for an axis tick or a legend: compact past ten thousand (`12.5K`, `3M`, `2.1B`, `1.5T`).
pub(crate) fn format_value(v: f64) -> String {
    let a = v.abs();
    let (scaled, suffix) = match a {
        a if a >= 1e12 => (v / 1e12, "T"),
        a if a >= 1e9 => (v / 1e9, "B"),
        a if a >= 1e6 => (v / 1e6, "M"),
        a if a >= 1e4 => (v / 1e3, "K"),
        _ => (v, ""),
    };
    let rounded = (scaled * 100.).round() / 100.;
    format!("{}{suffix}", format_number(rounded))
}

/// A number for a tooltip: thousands separators below `100,000` (`1,240`, `38,400.5`), compact
/// (`K`/`M`/`B`/`T`) above.
pub(crate) fn format_tooltip_value(v: f64) -> String {
    if !v.is_finite() {
        return "—".into();
    }
    if v.abs() >= 100_000. {
        return format_value(v);
    }
    let rounded = (v * 100.).round() / 100.;
    let raw = format_number(rounded);
    let (sign, rest) = match raw.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", raw.as_str()),
    };
    let (int_part, frac_part) = match rest.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (rest, None),
    };
    let mut with_commas = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (idx, ch) in int_part.chars().enumerate() {
        if idx > 0 && (int_part.len() - idx) % 3 == 0 {
            with_commas.push(',');
        }
        with_commas.push(ch);
    }
    match frac_part {
        Some(f) => format!("{sign}{with_commas}.{f}"),
        None => format!("{sign}{with_commas}"),
    }
}

/// A linear value axis with "nice" ticks (1, 2, 2.5 or 5 × 10ⁿ) spanning the data. The domain is
/// the first and last tick, so ticks are evenly spaced and the axis moves only when data crosses
/// one.
pub(crate) struct Axis {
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

    /// An axis through zero covering `values`.
    pub fn from_zero(values: impl IntoIterator<Item = f64>, count: usize) -> Axis {
        let (lo, hi) = values.into_iter().fold((0f64, 0f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
        Axis::new(lo, hi, count)
    }

    /// An axis fitted to the actual `[lo, hi]` data domain (without clamping to zero), adding a
    /// small symmetric padding when `lo == hi`.
    pub fn from_domain(lo: f64, hi: f64, count: usize) -> Axis {
        if !lo.is_finite() || !hi.is_finite() {
            return Axis::new(0., 1., count);
        }
        if (hi - lo).abs() <= f64::EPSILON {
            let pad = if lo == 0. { 1. } else { lo.abs() * 0.1 };
            return Axis::new(lo - pad, hi + pad, count);
        }
        Axis::new(lo.min(hi), lo.max(hi), count)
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

/// A label centred on a point `frac` of the way along a horizontal axis.
pub(crate) fn x_tick(frac: f32, width: f32, text: SharedString) -> gpui::Div {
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
pub(crate) enum XTickWidth {
    /// Fixed pixel width centred on the tick (numeric axes whose end ticks sit at 0 and 1).
    Fixed(f32),
    /// Fraction of the plot width per shown band (`stride / n`), clamped to the plot edges so
    /// labels expand to fill available room and truncate without overlapping when tight.
    Band(f32),
}

/// The frame of a chart with a value axis down the left: tick labels and grid lines, the plot
/// (`marks`, laid over the grid), labels under it, axis titles and the legend.
pub(crate) struct Frame {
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
    pub legend: Option<AnyElement>,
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
            .children(self.legend.map(|l| div().pt_2().child(l)))
            .into_any_element()
    }
}

/// Which category labels to show along an axis of `n`: all when few, else every k-th so they
/// don't collide. The choice depends only on `n`, so labels keep their places as data grows.
pub(crate) fn label_stride(n: usize, max: usize) -> usize {
    n.div_ceil(max.max(1)).max(1)
}

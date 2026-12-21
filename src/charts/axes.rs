//! Number formatting, "nice" value axes, and the frame around a plot: labels down the left,
//! labels along the bottom, grid lines, axis titles and the legend.

use gpui::{AnyElement, IntoElement as _, ParentElement as _, Pixels, SharedString, Styled as _, div, px, relative};
use gpui_component::{h_flex, v_flex};

use super::Ink;

/// `x` rounded to two decimals, printed the way JavaScript prints a number (`1.5`, `100`, `0`).
fn two_decimals(x: f64) -> String {
    let rounded = (x * 100.).round() / 100.;
    // As in JavaScript, `-0` prints as `0` and from 10²¹ on in exponent form (`1e+21`).
    if rounded == 0. {
        "0".into()
    } else if rounded.abs() >= 1e21 {
        format!("{rounded:e}").replace('e', "e+")
    } else {
        rounded.to_string()
    }
}

/// A number for an axis tick or a legend: compact past ten thousand (`12.5K`, `3M`, `2.1B`, `1.5T`).
pub(crate) fn format_value(v: f64) -> String {
    let (scaled, suffix) = match v.abs() {
        a if a >= 1e12 => (v / 1e12, "T"),
        a if a >= 1e9 => (v / 1e9, "B"),
        a if a >= 1e6 => (v / 1e6, "M"),
        a if a >= 1e4 => (v / 1e3, "K"),
        _ => (v, ""),
    };
    format!("{}{suffix}", two_decimals(scaled))
}

/// A number for a tooltip: thousands separators below `100,000` (`1,240`, `38,400.5`), compact
/// (`K`/`M`/`B`/`T`) above.
pub(crate) fn format_tooltip_value(v: f64) -> String {
    if v.abs() >= 100_000. {
        return format_value(v);
    }
    let raw = two_decimals(v);
    let (sign, rest) = raw.strip_prefix('-').map_or(("", raw.as_str()), |r| ("-", r));
    let (int, frac) = rest.split_once('.').map_or((rest, None), |(i, f)| (i, Some(f)));
    let mut out = String::from(sign);
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if let Some(frac) = frac {
        out.push('.');
        out.push_str(frac);
    }
    out
}

/// A linear value axis with "nice" ticks (1, 2, 2.5 or 5 × 10ⁿ) spanning the data. The domain is
/// the first and last tick, so ticks are evenly spaced and the axis moves only when data crosses
/// one.
#[derive(Debug)]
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
        let (start, end) = ((lo / step).floor(), (hi / step).ceil());
        if !start.is_finite() || !end.is_finite() || end - start > 64. {
            return Axis { ticks: vec![lo, hi] };
        }
        Axis { ticks: (start as i64..=end as i64).map(|k| k as f64 * step).collect() }
    }

    /// An axis through zero covering `values`.
    pub fn from_zero(values: impl IntoIterator<Item = f64>, count: usize) -> Axis {
        let (lo, hi) = values.into_iter().fold((0f64, 0f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
        Axis::new(lo, hi, count)
    }

    /// An axis fitted to the data's own `lo..hi` (not stretched to zero), padded when the data is
    /// a single value.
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

    /// Tick labels at their fractions along the axis.
    pub fn labels(&self) -> Vec<(f32, SharedString)> {
        self.ticks.iter().map(|t| (self.frac(*t), format_value(*t).into())).collect()
    }

    /// Grid lines at the ticks, the zero line marked.
    pub fn grid(&self) -> Vec<(f32, bool)> {
        self.ticks.iter().map(|t| (self.frac(*t), *t == 0.)).collect()
    }
}

/// Room for `chars` characters of tick or category text down the left of a plot.
pub(crate) fn text_width(chars: usize) -> Pixels {
    px(chars as f32 * 7. + 8.)
}

/// How the frame sizes each label along the bottom.
#[derive(Clone, Copy)]
pub(crate) enum TickWidth {
    /// A fixed width centred on the tick (value axes, whose end ticks sit at 0 and 1).
    Fixed(f32),
    /// The share of the plot each shown category spans: labels fill their room and truncate
    /// instead of overlapping, clamped at the plot's edges.
    Band(f32),
}

/// The frame around a plot. Fractions run from the plot's top (left labels, horizontal grid
/// lines) or left (bottom labels, vertical grid lines), so one frame serves vertical and
/// horizontal charts.
pub(crate) struct Frame {
    pub height: f32,
    pub left: Vec<(f32, SharedString)>,
    pub left_width: Pixels,
    pub bottom: Vec<(f32, SharedString)>,
    pub bottom_width: TickWidth,
    pub h_grid: Vec<(f32, bool)>,
    pub v_grid: Vec<(f32, bool)>,
    pub x_title: Option<SharedString>,
    pub y_title: Option<SharedString>,
    pub legend: AnyElement,
}

impl Frame {
    /// `plot` is laid over the grid and fills the plot area.
    pub fn render(self, plot: impl IntoIterator<Item = AnyElement>, ink: Ink) -> AnyElement {
        let line = |zero: bool| div().absolute().bg(if zero { ink.muted.opacity(0.5) } else { ink.grid.opacity(0.6) });
        let h_grid =
            self.h_grid.into_iter().map(|(at, zero)| line(zero).left_0().right_0().top(relative(at)).h(px(1.)));
        let v_grid =
            self.v_grid.into_iter().map(|(at, zero)| line(zero).top_0().bottom_0().left(relative(at)).w(px(1.)));
        let left = self.left.into_iter().map(|(at, text)| {
            div()
                .absolute()
                .left_0()
                .right(px(6.))
                .top(relative(at))
                .mt(px(-8.))
                .h(px(16.))
                .text_right()
                .truncate()
                .child(text)
        });
        let width = self.bottom_width;
        let bottom = self.bottom.into_iter().map(move |(at, text)| match width {
            TickWidth::Fixed(w) => div()
                .absolute()
                .top_0()
                .left(relative(at))
                .ml(px(-w / 2.))
                .w(px(w))
                .text_center()
                .truncate()
                .child(text),
            TickWidth::Band(span) => band_tick(at, span, text),
        });
        let gutter = || div().flex_none().w(self.left_width);
        v_flex()
            .w_full()
            .gap_1()
            .text_xs()
            .text_color(ink.muted)
            .children(self.y_title.map(|t| div().child(t)))
            .child(h_flex().w_full().child(gutter().relative().h(px(self.height)).children(left)).child(
                div().relative().flex_1().min_w_0().h(px(self.height)).children(h_grid).children(v_grid).children(plot),
            ))
            .child(
                h_flex()
                    .w_full()
                    .child(gutter())
                    .child(div().relative().flex_1().min_w_0().h(px(18.)).children(bottom)),
            )
            .children(self.x_title.map(|t| div().w_full().pl(self.left_width).text_center().child(t)))
            .child(div().w_full().pt_2().child(self.legend))
            .into_any_element()
    }
}

/// A category label spanning `span` of the plot centred on `at`, clamped at the plot's edges
/// (aligned toward the plot where clamped), with a small inset between neighbours.
fn band_tick(at: f32, span: f32, text: SharedString) -> gpui::Div {
    let (raw_left, raw_right) = (at - span / 2., at + span / 2.);
    let (left, right) = (raw_left.max(0.), raw_right.min(1.));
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

/// Which category labels to show along an axis of `n`: all when few, else every k-th so they
/// don't collide. The choice depends only on `n`, so labels keep their places as data grows.
pub(crate) fn label_stride(n: usize, max: usize) -> usize {
    n.div_ceil(max.max(1)).max(1)
}

/// The category under `along` pixels into a plot `len` long, split into `n` equal bands.
pub(crate) fn band_at(along: f32, len: f32, n: usize) -> Option<usize> {
    (len > 0. && (0. ..len).contains(&along)).then(|| ((along / len * n as f32) as usize).min(n - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_ticks_are_nice_and_cover_the_data() {
        assert_eq!(Axis::new(0., 95., 4).ticks, vec![0., 25., 50., 75., 100.]);
        assert_eq!(Axis::new(-12., 30., 4).ticks, vec![-20., 0., 20., 40.]);
        // A degenerate range still yields an axis through zero.
        assert_eq!(Axis::new(5., 5., 5).ticks, vec![0., 1., 2., 3., 4., 5.]);
        assert_eq!(Axis::new(f64::NAN, 1., 4).ticks.first(), Some(&0.));
    }

    #[test]
    fn from_zero_includes_zero_and_from_domain_does_not() {
        let z = Axis::from_zero([120., 188.], 5);
        assert_eq!(z.lo(), 0.);
        assert!(z.hi() >= 188.);
        let d = Axis::from_domain(120., 188., 5);
        assert!(d.lo() >= 100. && d.lo() <= 120. && d.hi() >= 188.);
        let negative = Axis::from_zero([-40., -5.], 4);
        assert!(negative.lo() <= -40. && negative.hi() == 0.);
        let single = Axis::from_domain(500., 500., 5);
        assert!(single.lo() < 500. && single.hi() > 500.);
    }

    #[test]
    fn frac_maps_the_domain_onto_zero_to_one() {
        let a = Axis::new(0., 100., 4);
        assert_eq!(a.frac(0.), 0.);
        assert_eq!(a.frac(50.), 0.5);
        assert_eq!(a.frac(100.), 1.);
    }

    #[test]
    fn numbers_print_like_javascript() {
        let cases = [
            (0., "0"),
            (-0.001, "0"),
            (1.5, "1.5"),
            (100., "100"),
            (2.345, "2.35"),
            (-7.1, "-7.1"),
            (9999., "9999"),
            (12_500., "12.5K"),
            (3_000_000., "3M"),
            (2.1e9, "2.1B"),
            (1.5e12, "1.5T"),
            (-45_000., "-45K"),
            (1.5e34, "1.5e+22T"),
        ];
        for (v, want) in cases {
            assert_eq!(format_value(v), want, "format_value({v})");
        }
        let tips =
            [(1240., "1,240"), (38_400.5, "38,400.5"), (-1234.567, "-1,234.57"), (85., "85"), (250_000., "250K")];
        for (v, want) in tips {
            assert_eq!(format_tooltip_value(v), want, "format_tooltip_value({v})");
        }
    }

    #[test]
    fn band_at_splits_the_plot_into_equal_bands() {
        assert_eq!(band_at(0., 300., 3), Some(0));
        assert_eq!(band_at(150., 300., 3), Some(1));
        assert_eq!(band_at(299.9, 300., 3), Some(2));
        assert_eq!(band_at(-1., 300., 3), None);
        assert_eq!(band_at(300., 300., 3), None);
        assert_eq!(band_at(10., 0., 3), None);
    }
}

//! Interactive multi-series charts for [GPUI](https://www.gpui.rs) and
//! [`gpui-component`](https://crates.io/crates/gpui-component).
//!
//! All nine charts share a theme-aware 8-colour categorical [`ChartPalette`], clickable series or
//! slice legends, hover crosshairs/hit-testing, and floating tooltips driven by a caller-owned
//! [`ChartState`] entity.
//!
//! - **Cartesian**: [`BarChart`], [`HorizontalBarChart`], [`LineChart`], [`AreaChart`]
//! - **Proportions**: [`PieChart`], [`RadialChart`], [`SingleStackedBarChart`]
//! - **Multivariate**: [`RadarChart`], [`ScatterChart`]

mod axes;
mod cartesian;
mod proportion;
mod radar;
mod scatter;

use std::{cell::Cell, collections::HashSet, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, Bounds, ElementId, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

pub use cartesian::{AreaChart, BarChart, BarVariant, CurveKind, HorizontalBarChart, LineChart};
pub use proportion::{PieAppearance, PieChart, PieVariant, RadialChart, SingleStackedBarChart};
pub use radar::RadarChart;
pub use scatter::{ScatterChart, ScatterPoint, ScatterSeries};

/// One named series of a 2D chart, with `None` where a value is missing (renders a gap, never a
/// zero).
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: SharedString,
    pub values: Vec<Option<f64>>,
}

impl Series {
    /// Creates a series with optional values (`None` produces a gap).
    pub fn new(name: impl Into<SharedString>, values: Vec<Option<f64>>) -> Self {
        Self { name: name.into(), values }
    }

    /// Creates a series from `f64` values (non-finite values become `None`).
    pub fn from_values(name: impl Into<SharedString>, values: impl IntoIterator<Item = f64>) -> Self {
        Self { name: name.into(), values: values.into_iter().map(|v| v.is_finite().then_some(v)).collect() }
    }
}

/// One slice of a proportion chart ([`PieChart`], [`RadialChart`], [`SingleStackedBarChart`]).
///
/// Non-finite values (such as `f64::NAN`) are treated as pending/missing: they display `"…"` in
/// the legend and are omitted from arcs and totals.
#[derive(Clone, Debug, PartialEq)]
pub struct Slice {
    pub label: SharedString,
    pub value: f64,
}

impl Slice {
    /// Creates a named slice with a numeric value.
    pub fn new(label: impl Into<SharedString>, value: f64) -> Self {
        Self { label: label.into(), value }
    }
}

/// Per-chart interactive state: toggled-off legend indices, current hover target, and cached plot
/// bounds used for pointer hit-testing.
///
/// Hold one `Entity<ChartState>` per chart instance (for example via `cx.new(|_| ChartState::default())`
/// or `window.use_state`).
#[derive(Default)]
pub struct ChartState {
    hidden: HashSet<usize>,
    hovered: Option<usize>,
    hovered_sub: Option<usize>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl ChartState {
    /// Creates a fresh empty chart state.
    pub fn new() -> Self {
        Self::default()
    }

    /// The set of series or slice indices currently hidden via the legend.
    pub fn hidden(&self) -> &HashSet<usize> {
        &self.hidden
    }

    /// Toggle visibility of `index` among `total` items, keeping at least one item visible.
    pub fn toggle_hidden(&mut self, index: usize, total: usize) {
        if !self.hidden.remove(&index) && total > 1 && self.hidden.len() + 1 < total {
            self.hidden.insert(index);
        }
    }

    /// Re-show all hidden series or slices.
    pub fn clear_hidden(&mut self) {
        self.hidden.clear();
    }

    /// Update the hover target, returning `true` only when it actually changed.
    pub(crate) fn set_hover(&mut self, hovered: Option<usize>, sub: Option<usize>) -> bool {
        if self.hovered == hovered && self.hovered_sub == sub {
            return false;
        }
        self.hovered = hovered;
        self.hovered_sub = sub;
        true
    }

    pub(crate) fn hovered(&self) -> Option<usize> {
        self.hovered
    }

    pub(crate) fn hovered_sub(&self) -> Option<usize> {
        self.hovered_sub
    }

    pub(crate) fn bounds(&self) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        self.bounds.clone()
    }
}

/// The categorical palette: eight hues in a fixed order, stepped separately for light and dark
/// surfaces so adjacent series stay apart for colour-blind readers too.
const LIGHT_PALETTE: [u32; 8] = [0x257de0, 0xf47230, 0x00b894, 0xf2a600, 0xee7fac, 0x008a17, 0x6a4ce2, 0xec4647];
const DARK_PALETTE: [u32; 8] = [0x338ced, 0xe76624, 0x00a888, 0xd28e05, 0xe24d8b, 0x0aac23, 0x9887ef, 0xeb6263];

/// An 8-colour theme-aware categorical palette for chart series and slices.
#[derive(Clone, Copy, Debug)]
pub struct ChartPalette {
    pub colors: [Hsla; 8],
}

impl ChartPalette {
    /// The light-surface 8-colour categorical palette.
    pub fn light() -> Self {
        Self { colors: LIGHT_PALETTE.map(|hex| rgb(hex).into()) }
    }

    /// The dark-surface 8-colour categorical palette.
    pub fn dark() -> Self {
        Self { colors: DARK_PALETTE.map(|hex| rgb(hex).into()) }
    }

    /// Returns the palette matching the active GPUI theme.
    pub fn for_theme(cx: &App) -> Self {
        if cx.theme().is_dark() { Self::dark() } else { Self::light() }
    }

    /// Returns the colour for series or slice `index`, cycling after 8.
    pub fn color(&self, index: usize) -> Hsla {
        self.colors[index % self.colors.len()]
    }
}

/// Returns the theme-aware 8-colour categorical palette for the active GPUI theme.
pub fn palette(cx: &App) -> ChartPalette {
    ChartPalette::for_theme(cx)
}

pub(crate) fn series_color(index: usize, cx: &App) -> Hsla {
    palette(cx).color(index)
}

/// Derive a scoped child [`ElementId`] from a chart's base ID so multiple charts in one view
/// never collide.
pub(crate) fn child_id(parent: &Arc<ElementId>, part: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(parent.clone(), part.into())
}

/// Clamp a user-supplied chart height to a sensible pixel range.
pub(crate) fn clamp_height(height: f32, default: f32) -> f32 {
    if height.is_finite() { height.clamp(100., 800.) } else { default }
}

/// Internal 2D table view shared by cartesian charts and [`RadarChart`].
pub(crate) struct Table {
    pub labels: Vec<SharedString>,
    pub series: Vec<Series>,
}

impl Table {
    pub fn new(labels: Vec<SharedString>, series: Vec<Series>) -> Self {
        Self { labels, series }
    }

    /// How many categories to lay out: the labels, or more where values ran ahead of them.
    pub fn len(&self) -> usize {
        self.series.iter().map(|s| s.values.len()).chain([self.labels.len()]).max().unwrap_or(0)
    }

    pub fn label(&self, i: usize) -> SharedString {
        self.labels.get(i).cloned().unwrap_or_default()
    }

    pub fn has_values(&self) -> bool {
        self.series.iter().any(|s| s.values.iter().any(Option::is_some))
    }

    pub fn legend(&self, cx: &App) -> Vec<(SharedString, Hsla)> {
        self.series.iter().enumerate().map(|(i, s)| (s.name.clone(), series_color(i, cx))).collect()
    }
}

/// Text and line colours shared by every chart.
#[derive(Clone, Copy)]
pub(crate) struct Ink {
    pub foreground: Hsla,
    pub muted: Hsla,
    pub grid: Hsla,
    pub surface: Hsla,
    pub popover: Hsla,
    /// The unfilled part of a radial ring or a stacked bar.
    pub track: Hsla,
}

impl Ink {
    pub fn of(cx: &App) -> Ink {
        let theme = cx.theme();
        Ink {
            foreground: theme.foreground,
            muted: theme.muted_foreground,
            grid: theme.border,
            surface: theme.background,
            popover: theme.popover,
            track: theme.muted,
        }
    }
}

/// Fallback shown when a chart is rendered with no data points.
pub(crate) fn empty_chart(cx: &App) -> AnyElement {
    let ink = Ink::of(cx);
    div().w_full().py_6().text_center().text_sm().text_color(ink.muted).child("No data to chart").into_any_element()
}

/// A colour key for a legend.
pub(crate) fn swatch(color: Hsla) -> gpui::Div {
    div().size(px(10.)).flex_none().rounded(px(3.)).bg(color)
}

/// Interactive legend under a chart: shown even for single-series charts, with each item
/// clickable to toggle visibility on/off.
pub(crate) fn legend(
    items: &[(SharedString, Hsla)],
    state: &Entity<ChartState>,
    base_id: &Arc<ElementId>,
    cx: &App,
    ink: Ink,
) -> Option<AnyElement> {
    if items.is_empty() {
        return None;
    }
    let hidden = state.read(cx).hidden.clone();
    let total = items.len();
    Some(
        h_flex()
            .w_full()
            .flex_wrap()
            .justify_center()
            .gap_x_4()
            .gap_y_1()
            .text_xs()
            .text_color(ink.muted)
            .children(items.iter().enumerate().map(|(i, (name, color))| {
                let is_hidden = hidden.contains(&i);
                let state = state.clone();
                h_flex()
                    .id(child_id(base_id, format!("legend.{i}")))
                    .gap_1p5()
                    .cursor_pointer()
                    .when(is_hidden, |d| d.opacity(0.35))
                    .on_click(move |_, _, cx| {
                        state.update(cx, |s, cx| {
                            s.toggle_hidden(i, total);
                            cx.notify();
                        });
                    })
                    .child(swatch(*color))
                    .child(div().when(is_hidden, |d| d.line_through()).child(name.clone()))
            }))
            .into_any_element(),
    )
}

/// One row inside a floating chart tooltip.
pub(crate) struct TooltipRow {
    pub color: Option<Hsla>,
    pub label: SharedString,
    pub value: SharedString,
}

/// A themed floating tooltip card rendered over a chart plot on hover.
pub(crate) fn floating_tooltip(title: Option<SharedString>, rows: Vec<TooltipRow>, ink: Ink) -> gpui::Div {
    v_flex()
        .gap_1()
        .min_w(px(120.))
        .max_w(px(240.))
        .px_2p5()
        .py_1p5()
        .rounded_md()
        .bg(ink.popover)
        .border_1()
        .border_color(ink.grid)
        .shadow_md()
        .text_xs()
        .text_color(ink.foreground)
        .children(title.filter(|t| !t.is_empty()).map(|t| div().font_weight(FontWeight::SEMIBOLD).truncate().child(t)))
        .children(rows.into_iter().map(|row| {
            h_flex()
                .justify_between()
                .gap_3()
                .child(
                    h_flex()
                        .gap_1p5()
                        .min_w_0()
                        .children(row.color.map(swatch))
                        .child(div().text_color(ink.muted).truncate().child(row.label)),
                )
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(row.value))
        }))
}

/// Fits `text` in a gpui-component tooltip.
pub(crate) fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut gpui::Window, &mut App) -> gpui::AnyView {
    let text = text.into();
    move |window, cx| gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

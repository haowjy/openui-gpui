# openui-gpui-charts

Interactive multi-series charts for [GPUI](https://www.gpui.rs) and [`gpui-component`](https://crates.io/crates/gpui-component) 0.13.

## Charts

- **Cartesian**: `BarChart` (grouped / stacked), `HorizontalBarChart` (grouped / stacked), `LineChart` (natural monotone cubic / linear / step), `AreaChart` (stacked areas with vertical gradients)
- **Proportions**: `PieChart` (pie / donut, circular / semi-circular), `RadialChart` (concentric rounded-cap rings), `SingleStackedBarChart` (segmented 100% bar)
- **Multivariate**: `RadarChart` (multi-series polygons with null-gap runs and responsive spoke labels), `ScatterChart` (multi-dataset XY / bubble `z` sizing with non-zero nice domains and nearest-point hover snap)

## Why this crate alongside `gpui-component` 0.13

`gpui-component` 0.13's built-in charts render one series per chart with their own axes. `openui-gpui-charts` provides multi-series grouped and stacked bars, stacked areas, `Option<f64>` null gaps, scatter bubbles, radial rings, segmented bars, shared clickable series/slice legends, and hover crosshairs with floating multi-series tooltips—all themed via `gpui-component`'s `ActiveTheme`.

## Usage

```rust
use gpui::{App, Context, Entity, IntoElement, Render, Window};
use openui_gpui_charts::{BarChart, BarVariant, ChartState, Series};

struct RevenueCard {
    chart_state: Entity<ChartState>,
}

impl RevenueCard {
    fn new(cx: &mut Context<Self>) -> Self {
        Self { chart_state: cx.new(|_| ChartState::default()) }
    }
}

impl Render for RevenueCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let labels = vec!["Q1".into(), "Q2".into(), "Q3".into(), "Q4".into()];
        let series = vec![
            Series::from_values("Enterprise", [120., 145., 162., 190.]),
            Series::from_values("Self-serve", [80., 92., 108., 125.]),
        ];

        BarChart::new(labels, series)
            .variant(BarVariant::Stacked)
            .y_label("Revenue ($K)")
            .height(240.)
            .render("revenue-chart", &self.chart_state, cx)
    }
}
```

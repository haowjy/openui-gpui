# openui-gpui-charts: why the crate is shaped this way

## Drawn here, not with gpui-component's charts

gpui-component 0.13's `BarChart`, `LineChart`, `AreaChart`, `PieChart` and `RadarChart` each draw
one series with their own axes. Multi-series charts (grouped and stacked bars, stacked areas,
several radar polygons) need a shared coordinate space, shared legend, and unified hover state.
Overlaying several single-series charts would duplicate axes and hover state, so every chart type
here is built the same way:

- Positions are fractions of the plot, laid out by GPUI as absolutely positioned elements (bars,
  grid lines, tick labels, scatter dots). Text, rounded corners and floating tooltips come from
  GPUI layout, and nothing needs the plot's pixel size at render time.
- Only curves, arcs and responsive radar webs/labels are painted, on a `gpui::canvas`, using
  `gpui_component::plot::shape::Arc` for arcs and `PlotLabel` for radar spoke labels.
- Interactive state (clickable legend toggles, hover hit-testing via cached `canvas` bounds, and
  multi-series floating tooltips) lives in a caller-owned `Entity<ChartState>` passed to each
  chart's `.render(id, state, cx)` method. Sub-element IDs are derived with `ElementId::NamedChild`
  from the caller's `id` so multiple charts in one view never collide.

Percent padding and insets resolve against the containing block, not the element: a bar column
takes `w(relative(BAND_FILL))` of its band rather than relative padding, which resolved against
the whole plot and squeezed bars when there were many categories.

## Data & streaming-friendly rules

- Categories laid out = `max(labels.len(), longest series.values.len())`, so values that arrive
  before their labels keep their place.
- A missing (`None`) value in `Series::values` is a gap, never a zero: no bar, a break in the line,
  an open radar polyline until every spoke has a value.
- A non-finite `Slice::value` (e.g. `f64::NAN`) renders `"…"` in the legend and skips its arc or
  segment, allowing callers to display partially arrived slices.
- Value axes use "nice" ticks (`1, 2, 2.5, 5 × 10ⁿ`) and the domain is `first..last` tick, so the
  scale moves only when data crosses a tick. `ScatterChart` uses non-zero-clamped nice domains
  (`Axis::from_domain`).

## Colour

Series take a categorical palette of eight hues in fixed order (`ChartPalette`, validated for
colour-blind separation), stepped separately for light and dark themes via `cx.theme().is_dark()`.
A ninth series cycles; a ninth slice of a pie/radial/stacked bar folds into `"Other"`. Values sit
in legends and tooltips, so identity is never colour alone.

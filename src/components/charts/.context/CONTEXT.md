# Charts: why the module is shaped this way

## Drawn here, not with gpui-component's charts

gpui-component 0.13's `BarChart`, `LineChart`, `AreaChart`, `PieChart` and `RadarChart` each draw
one series with their own axes. OpenUI's charts are multi-series (grouped and stacked bars,
stacked areas, several radar polygons) with a shared legend. Overlaying several single-series
charts would duplicate axes and hover state, so every chart type here is built the same way:

- Positions are fractions of the plot, laid out by GPUI as absolutely positioned elements (bars,
  grid lines, tick labels, scatter dots). Text, rounded corners and floating tooltips come from
  GPUI layout, and nothing needs the plot's pixel size at render time.
- Only curves, arcs and responsive radar webs/labels are painted, on a `gpui::canvas`, using
  `gpui_component::plot::shape::Arc` for arcs and `PlotLabel` for radar spoke labels.
- Interactive state (clickable legend toggles, hover hit-testing via cached `canvas` bounds, and
  multi-series floating tooltips) lives in a shared `ChartState` entity per chart (`use_chart_state`).

Percent padding and insets resolve against the containing block, not the element: a bar column
takes `w(relative(BAND_FILL))` of its band rather than relative padding, which resolved against
the whole plot and squeezed bars when there were many categories.

## Streaming rules

- Categories laid out = max(labels, longest series), so values that arrive before their labels
  keep their place (OpenUI's React renderer lays out by labels only and drops them).
- A missing or null value is a gap, never a zero: no bar, a break in the line, an open radar
  polyline until every value has arrived.
- Value axes use "nice" ticks and the domain is the first..last tick, so the scale moves only
  when data crosses a tick.
- With nothing to plot, a chart shows a skeleton its finished size while the reply streams or a
  query is in flight (`no_data`), else "No data to chart" — also after a reply cut off
  mid-statement, whose elements stay `partial` once it ends.
- Tabular data (`AreaChart(q.columns, q.results)`, rows as arrays) reaches the renderer only
  from a query: the parser filters literal arrays out of a `Series[]` prop.

## Colour

React's default is a single blue ramp. Here series take a categorical palette of eight hues in
fixed order (validated for colour-blind separation), stepped separately for light and dark
themes. A ninth series cycles; a ninth slice of a pie/radial/stacked bar folds into "Other".
Values sit in legends and tooltips, so identity is never colour alone.

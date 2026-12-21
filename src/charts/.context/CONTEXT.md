# Charts: why the module is shaped this way

`src/charts/` draws the charts; `src/components/charts.rs` only maps OpenUI props onto it. The
module doesn't use `openui-gpui-lang`, so the drawing code never depends on the language. It was
briefly a separate crate (`openui-gpui-charts`); it was folded back because GPUI developers
outside OpenUI were not a real audience for a third published crate.

## Drawn here, not with gpui-component's charts

gpui-component 0.13's charts each draw one series with their own axes, and its `BarChart` has
no legend. Multi-series charts (grouped and stacked bars, stacked areas, several radar
polygons) need one coordinate space, one legend and one hover. Its plot layer doesn't fit
either:

- `PlotElement` notifies the view on every pixel of mouse movement. Here a notify re-renders the
  whole OpenUI page (`use_keyed_state` observes the page's view), so charts notify only when the
  hovered target changes (`ChartState::set_hover`). Keep that.
- `shape::Area` has one constant baseline, so it can't draw stacked bands.
- Its `Curve::Natural` is Catmull-Rom, which overshoots; these charts use a monotone cubic
  (`CurveKind::Monotone`, d3's `curveMonotoneX`) and a midpoint step.

What is reused: `plot::shape::Arc` for pie and radial arcs, `PlotLabel` for radar spoke labels,
`Skeleton` for the loading footprint, and `plot::tooltip::Tooltip` for every hover card. The
tooltip's box is deferred, so it paints over the axis labels and legend drawn after the plot.
It flips toward the middle of the area it is given; `tooltip()` gives it a zero-sized area at an
anchor so each chart chooses the side instead (beside a bar's band, outside a pie). The
tooltip's `CrossLine` and `Dot` aren't used: they need pixel positions, while the canvas that
paints the crosshair and hover dots has this frame's bounds.

## Layout and hover

- Bars, grid lines, tick labels and scatter dots are elements placed in fractions of the plot,
  so nothing needs the plot's pixel size at render time. Curves, arcs and the radar web are
  painted on a canvas.
- Each chart is an element (`RenderOnce`) keeping its legend and hover state with
  `window.use_keyed_state(id)`. The adapter passes `.id(rcx.id("chart"))`: every chart is built at
  the same call site, so the default id (the call site) would be shared.
- `plot_canvas` is the one hover owner: it inserts a hitbox in prepaint and, in paint, a
  mouse-move listener that asks the chart's pure hit function (`band_at`, `slice_at`, `ring_at`,
  `spoke_at`, `nearest`, `segment_at`) what is under the pointer. The hitbox makes hover stop under
  a popup. Tooltip anchors are computed at render from the hovered target, never stored.
- `Frame` lays out any plot with labels down the left and along the bottom, so vertical and
  horizontal bars, lines, areas and scatter share it.
- Percent padding and insets resolve against the containing block, not the element: a bar
  column takes `w(relative(BAND_FILL))` of its band rather than relative padding, which resolved
  against the whole plot and squeezed bars when there were many categories.

## Data and streaming

- Categories laid out = `max(labels, longest series)`, so values that arrive before their
  labels keep their place.
- Missing is `None` everywhere (`Series`, `Slice`); constructors turn non-finite numbers into
  `None`. A missing value is a gap, never a zero: no bar, a break in the line, an open radar
  polyline. A slice without a value shows `…` in the legend.
- Bars stack by sign (positives up, negatives down); areas stack on one running total, so a
  negative value lowers the stack. Both match the React charts (Recharts' area behaviour).
- Value axes use nice ticks (`1, 2, 2.5, 5 × 10ⁿ`) with the domain from first to last tick, so
  the scale moves only when data crosses a tick. Scatter axes fit the data without stretching
  to zero.
- With no data a chart draws its own placeholder at its own size: a skeleton while
  `.loading(true)`, else "No data to chart".
- The donut has no centre total, as in React.
- A radar with fewer than three categories draws circular rings: a polygon web would be a line.

## Colour

Eight categorical hues in fixed order, stepped for light and dark themes and checked for
colour-blind separation. A ninth series cycles; a ninth slice of a pie, radial or single
stacked bar folds into `"Other"`. Values sit in legends and tooltips, so colour is never the
only way to tell items apart.

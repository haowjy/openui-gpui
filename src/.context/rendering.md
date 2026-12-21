# Rendering: how a component gets drawn

How `openui-gpui` turns an OpenUI Lang reply into GPUI elements, and the rules a render function
follows. Read this before adding a component group.

## The pipeline

`OpenUiView` (`src/view.rs`) owns an `openui_gpui_lang::Stream` and `Runtime`. Every chunk re-parses
the reply (`Stream::set`, incremental while the text only grows), hands the program to the runtime, and recomputes the evaluated tree
(`Runtime::tree`) once, not per frame: skeletons and the text fade animate, so the
view re-renders every frame while they show. Those frames come from the animations themselves
(`window.request_animation_frame` notifies the view), not from chunks.

What a frame is drawn from is kept together in `view::Drawn`: the tree (`Option<Arc<Element>>`,
with static subtrees shared between evaluations of one parsed program; each pushed chunk re-parses and rebuilds equal elements, so equality, not sharing, finds an unchanged tree), streaming, whether a query fetches, the problems,
`$state` and form fields (controls and bindings read them outside the tree), and the newest
statement (its section's header pulses). A redraw that leaves all of that equal notifies nothing
(`Drawn`'s equality short-circuits on `Arc::ptr_eq` where subtrees are shared, and compares the rest), so a chunk
that changes nothing visible (whitespace, a comment, a statement nothing refers to yet) costs no
layout or paint: about a fifth of all chunks over the fixtures. Anything new that `render` reads from the runtime belongs in `Drawn`, or a change to
it alone won't show. While streaming, a chunk that leaves no root (a line that a following `?`
turns into an unfinished ternary) keeps the last tree on screen instead of flashing blank;
`finish`, `stop` and `reset` show the real state. `render` walks that tree through the `Registry`
(`src/render.rs`): component name → `Fn(&Element, &mut RenderCx) -> AnyElement`.

`finish` ends the reply (`Reply::Ended`: queries run); `stop` cuts it short (`Reply::Stopped`:
the page keeps what arrived, streaming visuals end, and no query ever runs); `set_source` takes
either. `finish` re-parses the text as complete, so no pending value is left. `stop` keeps the
last streaming parse: a complete one would drop a `Form` still waiting on its buttons, with
what the person typed in it. Its pending values stay in the tree and draw as nothing once the
view isn't streaming (`rcx.streaming()` is false), so no placeholder pulses on a stopped page.

The view keeps the reply as received; every entry point (`push_chunk`, `finish`, `stop`,
`set_source`) goes through one `load_text`. A reply with `]]>openui:` marker lines is a stored
message: the program is its content (`message::read`), and its context, once per reply, restores
a `KeptState` (the state the person changed and the query results read). The host gets the same
type to store from `kept()` or `on_state_change`, and writes it with `KeptState::to_context`:
`[state]` as React's chat stores it, plus the saved reads as a second element. Passwords are
taken out of it in `OpenUiView::kept`. Reads of queries that depend on password state (including
through another query) are never kept. The flag stays with the cache entry if another statement
shares it or the page shows it while refetching. The view also removes exact copies of current
password values from other reads' args and results, and from the changed state.

The runtime's effects are carried out in `OpenUiView::apply`: `Redraw` recomputes the tree,
`Fetch` calls the host's `Tools`, `Wake` sets a timer for `Runtime::tick`, `Event` is emitted to
the host (`EventEmitter<openui_gpui_lang::runtime::Event>`, re-exported as `ActionEvent`).

## Element keys and widget state

The tree is rebuilt on every chunk, so widgets can't be matched by object identity. Each element
gets an `ElementKey`:

- an element written as its own statement (`nameField = FormControl(...)`) is keyed by the
  statement name, `nameField`;
- an inline element by its parent's key plus the prop and index it sits in:
  `root.children.2`, `tabs.items.0`;
- a key seen twice in one frame (one statement used in two places) gets `#2`, `#3`, … in
  render order.

Statement names are what a model writes once and never changes, so these keys hold while the
reply streams, even when siblings appear above an element or a ternary swaps a branch.

Widget state (a tab selection, an `InputState`, a dismiss timer) lives in GPUI keyed element
state: `rcx.use_state(|window, cx| init)` returns an `Entity<S>` keyed by the element's key.
GPUI keeps it while the element renders in consecutive frames and drops it the first frame it
doesn't, so nothing needs collecting by hand. Updating the entity (`cx.notify()`) re-renders
the page. `OpenUiView::reset` bumps a generation that is part of the key, so a new reply never
inherits the last one's widgets.

**Consequence for stateful widgets:** a widget that stops rendering (inside a closed accordion
section or an unselected tab) loses its widget state. Keep the value the page depends on in the
runtime (`RuntimeHandle::set_field` / `write_binding`), and initialise the widget from it
(`rcx.runtime().field(form, name)`, `rcx.bound(el, prop)`). Widget state is view state only:
cursor, focus, scroll, which tab is open.

Use `rcx.key()` (or `rcx.id("part")` for sub-parts) as the GPUI `ElementId` of stateful
gpui-component elements (`Button::new`, `TabBar::new`, `TextView::markdown`). A GPUI hover group
(`.group(..)` / `.group_hover(..)`) is named across the whole window, not the view, so name it
with `rcx.group("part")`, which adds the view's id: a chat shows one view per turn, and two
turns can use the same statement names.

## Writing a render function

```rust
fn callout(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let Some(title) = props.text("title") else { return placeholder().into_any_element() };
    // ...
}
```

- **Read props through `Props`.** Mid-stream any prop can be missing, null, half a string, or
  a number where text is expected; `Props` reads those as `None` instead of failing. Never
  `unwrap` a prop or index a list.
- **Partial data draws what it has.** The parser closes unfinished strings, so
  `TextContent("Hel` arrives as text `"Hel"` and grows. Show it. Where a required prop has
  nothing yet, return `placeholder()` (a pulsing bar) so the layout doesn't jump. A required
  prop can be missing while streaming: when it refers to a statement not written yet, the prop
  holds `Value::Pending` (openui-gpui-lang's README, "Pending values") and the element still reaches
  you, whether the model wrote it directly or an expression built it (`cond ? Table(…) : …`).
  `Props` reads a pending prop as absent; `rcx.child`/`rcx.children` draw a placeholder for it
  while streaming and nothing once stopped. A stopped reply keeps those elements, so gate any
  placeholder of your own for a missing prop on `rcx.streaming()` or `rcx.loading()`: on a
  stopped page the element draws without the prop. An element missing a required arg it
  hasn't written at all is still dropped.
- **Children go through `rcx`.** `rcx.children(el, "children")` renders a list prop. While the
  reply streams it draws a placeholder for each pending item, a child the model has referred to
  but not written yet (in a column a run of them shares one bar; in a row each gets its own
  share of the row, so siblings keep their width), and one while a partial element has no
  children yet; `rcx.child(el, "prop")` one element;
  `rcx.render(child_el, "slot")` a sub-element you picked out yourself. For a sub-element you
  draw yourself instead of dispatching (`TabItem` inside `Tabs`), wrap the work in
  `rcx.enter(item, "items.3", |rcx| ...)` so its children are keyed under it.
- **Actions run through the runtime.** `rcx.on_action(label, props.plan("action"))` gives a
  click handler that runs the plan (or, with none, sends the label to the assistant) in the
  enclosing form. Disable buttons while `rcx.streaming()`, as OpenUI's React renderer does.
- **Bindings.** A bindable prop bound to `$name` arrives as `Value::Bind(binding)`: its
  `target`, and for `$target = expr($value)` its `transform`. Read its value with
  `rcx.bound(el, "prop")`; write with `rcx.handle().write_binding(binding, value, cx)`, taking
  `binding` from `props.binding("prop")`, so the transform applies to every control that writes,
  a dismissed `Callout` or a closed `Modal` included.
- **Forms.** `Form` scopes its subtree with `rcx.with_form(scope, ...)`: controls read
  `rcx.form()` and report with `RuntimeHandle::set_field(form, component, name, value, cx)`, or
  `write_binding` when bound to `$name` (`components/forms/` does both through its
  `Field`). To hydrate untouched `defaultValue`/`defaultChecked` once `!rcx.streaming()`, call
  `RuntimeHandle::hydrate_default(form, component, name, value, cx)` (deferred safely past render;
  skips fields already set and keeps them pristine). The scope
  also carries the form's validation errors (`rcx.form_validation()`): `FormControl` shows
  them, and a primary `Button` that submits calls `forms::check_form` first. Each control records
  its own error as it draws (`Field::validate`, with the value in the shape its rules check:
  a single `Slider` as a number, a half-picked `DatePicker` range as null), so a control in a
  closed tab never blocks a submit. `rcx.form()` is `None` for page level and for an unnamed
  `Form`. A click on a `FormControl`'s label focuses its control, as React's
  `<label for>` does: a control that can take focus names how with `rcx.set_label_target` as it
  draws (`forms/text.rs` does for `Input` and `TextArea`).
- **Passwords never reach the assistant.** Before the view emits a `continue_conversation` or
  `open_url` event, `forms::Passwords` takes what was typed into every `Input(type: "password")`
  the page has drawn since its last reset out of `form_state` (its form field, or its
  `$binding`), hidden since or not, and drops any copy of that value from `form_state`, the
  action's params (the `@ToAssistant` context) and its message. Upstream React sends the
  password with the form; this is deliberately stricter. A library action's event keeps it: the
  host's handler (a sign-in) may need it. A string that merely contains the password
  (`"pw: " + $pw` as the message) is not caught.
- **Stateful widgets follow the runtime.** A widget entity (an `InputState`, a `SelectState`)
  is built in `rcx.use_state(|window, cx| ...)` (`cx` is the state's own `Context`, to create
  the widget and subscribe to its events) and synced each render: it is pushed the runtime's
  value only when that value moved away from what the widget last matched, so a reset reaches
  it but a later chunk never overwrites what the person is typing. See `forms/text.rs`. A
  sub-part with its own widget (a table cell's date picker or select) uses
  `rcx.use_part_state(part, ...)`. A control that must open from anywhere in its slot is a
  widget that fills it (`Select`, `DatePicker`), not a `Button` with `.dropdown_menu(..)`: the
  popover wraps that trigger in a container sized to the label, so `w_full` on the button doesn't
  reach the slot and a click beside the label misses.
- **Keys reach bindings first.** GPUI runs key bindings before key-down listeners, and
  gpui-component's `Root` binds Tab and Shift-Tab to moving focus, so `on_key_down("tab")` never
  fires inside a `Root`. A component that uses Tab itself binds its own actions in a deeper key
  context (`data/editable.rs`). A grid that moves a selection with arrows handles them only while
  its own focus handle is focused, so an open calendar, menu or text edit inside it keeps them.
  When a cell's control closes on a pick or Escape it hands focus back to the grid with the
  cell selected; one closed by focus moving elsewhere leaves focus there.
- **Sections open where React opens them.** `Tabs` and `Accordion` show their first section
  from the first chunk, and a section the person picks stays picked. They don't follow the reply
  into the section being written: that made the view snap back to the first section when the
  reply ended, taking away what the reader was watching. The header of the section the newest
  statement belongs to shows a pulsing dot instead (`layout::streaming_section`).
- **Layout flow.** Containers that lay children out in a row call
  `rcx.with_flow(Flow::Row | Flow::WrapRow, ...)`; a child that should share a row's width
  (like `Card`) reads `rcx.flow()`.
- **Loading data.** `rcx.loading()` is true while the reply streams or a `Query` fetches: hold a
  skeleton rather than showing "no rows" (OpenUI's `useIsQueryLoading`). Gate every loading
  state on `rcx.loading()`, never on `el.partial` alone: a reply cut off
  mid-statement (a length limit) leaves its elements `partial` after it ends, and what they
  wait for never comes. Once nothing can arrive, show the component's empty state; the host
  says the reply was cut off (the chat example does, under the turn). `el.partial` is true
  only for elements written in the one statement whose text is still open; an element of a
  finished statement isn't partial while later statements stream, so a picture or skeleton
  gated on it settles once its statement ends (gating on the whole text being unfinished made
  every picture blink back to its placeholder on each chunk that ended mid-statement).
  Charts count only plotted values as data: labels alone (which stream before any series) draw
  the skeleton, not an empty grid.
- **Overlays.** A dialog whose content is OpenUI children (`Modal`, the gallery preview) is drawn
  in the page's own render pass with `data::modal::overlay`, not gpui-component's window dialog
  layer: that layer builds content outside the render pass, where keys, form scope and the
  runtime aren't reachable.
- **Images.** In normal flow `img(...)` takes its height from the picture's aspect ratio and
  ignores a percentage height, so put it `absolute().inset_0()` in a sized frame
  (`data::media::picture`).
- **Text.** Use `components::markdown(rcx, "part", text)` for prose: it is selectable and fades
  in word by word while streaming. Colours come from `rcx.cx.theme()`. For Markdown fences
  and `CodeBlock`, Base's text view keeps selection and copy actions. The view-keyed
  highlighter in `components/syntax.rs` keeps grammar state for the stable
  lines of each fence and reparses only its provisional tail and new lines. Retain the callback
  Arc across draws so Base can reuse highlights of untouched blocks. On host surfaces with
  inverted foreground colours, the explicit callback still uses the theme's syntax palette
  instead of suppressing highlighting as Base's default callback would. On wasm, the callback
  uses Syntect's smaller bundled grammar set rather than two-face and loads it on demand: the
  browser's single-threaded dispatcher would otherwise run the warm-up on the UI thread.

## Adding a component group

One module per group in `src/components/`, with `pub(crate) fn register(registry: &mut
Registry)`, and one line in `register_standard` (`src/components/mod.rs`). Match the React
renderer's props and defaults: each component's `schema.ts` and `index.tsx` are in OpenUI's
`packages/react-ui/src/genui-lib/<Component>/`. Shared helpers already here: `layout::flex` and
`layout::gap` (Stack/Card flex props and spacing scale), `icon::icon_of` / `lucide_icon`
(Lucide icons with OpenUI's category fallback), `components::markdown`,
`components::status_color` (the `info`/`success`/`warning`/`danger` variant colours),
`data::media::picture` (an image, or its muted alt-text box when there's no URL).

Regenerate the README's coverage table with `cargo run --example coverage -- --write`.

Add a fixture (`fixtures/<name>.oui`, plus `<name>.tools.json` for its queries) that uses the
group: the demo lists it, the snapshot harness renders it, and the every-prefix test streams it.

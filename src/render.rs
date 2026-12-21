//! Turning an evaluated OpenUI tree into GPUI elements: the [`Registry`] of render functions,
//! the [`RenderCx`] each one gets, and the [`ElementKey`]s that keep widget state stable while
//! the tree is rebuilt on every chunk. The rules a render function follows are in
//! `src/.context/rendering.md`.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, IntoElement, ParentElement as _, SharedString,
    Styled as _, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, h_flex, skeleton::Skeleton, v_flex};
use openui_gpui_lang::runtime::Runtime;
use openui_gpui_lang::{Binding, Element, Map, Plan, Step, Value, js};

use crate::components::forms::FormValidation;
use crate::view::OpenUiView;

/// Draws one component. `el` is the evaluated element (props are plain values, bindings are
/// [`Value::Bind`], actions are [`Value::Plan`]); `rcx` renders its children and reaches the
/// runtime.
pub type RenderFn = Rc<dyn Fn(&Element, &mut RenderCx) -> AnyElement>;

/// Component name → render function. [`Registry::standard`] maps OpenUI's standard library;
/// [`Registry::register`] adds a component or replaces one.
#[derive(Clone)]
pub struct Registry {
    renderers: HashMap<SharedString, RenderFn>,
}

impl Registry {
    /// No components: every element renders the unknown-component fallback.
    pub fn empty() -> Registry {
        Registry { renderers: HashMap::new() }
    }

    /// OpenUI's standard library (`openuiLibrary`).
    pub fn standard() -> Registry {
        let mut registry = Registry::empty();
        crate::components::register_standard(&mut registry);
        registry
    }

    /// Renders `name` with `render`, replacing any earlier entry.
    pub fn register(
        &mut self,
        name: impl Into<SharedString>,
        render: impl Fn(&Element, &mut RenderCx) -> AnyElement + 'static,
    ) -> &mut Registry {
        self.renderers.insert(name.into(), Rc::new(render));
        self
    }

    pub fn get(&self, name: &str) -> Option<&RenderFn> {
        self.renderers.get(name)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.renderers.contains_key(name)
    }
}

impl Default for Registry {
    fn default() -> Registry {
        Registry::standard()
    }
}

/// Where an element sits in the page, stable while the reply streams and the tree is rebuilt.
///
/// An element written as its own statement (`form = Form(...)`) is keyed by the statement name;
/// an inline one by its parent's key and the prop it sits in (`root.children.2`). The same key
/// twice in one frame (a statement used in two places) gets `#2`, `#3`… in render order. Use it
/// for element ids and widget state ([`RenderCx::use_state`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ElementKey(SharedString);

impl ElementKey {
    /// A key under this one, for a sub-part (`tabs/bar`).
    pub fn part(&self, name: &str) -> ElementKey {
        ElementKey(format!("{}/{name}", self.0).into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ElementKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<ElementKey> for ElementId {
    fn from(key: ElementKey) -> ElementId {
        ElementId::Name(key.0)
    }
}

impl From<&ElementKey> for ElementId {
    fn from(key: &ElementKey) -> ElementId {
        ElementId::Name(key.0.clone())
    }
}

/// A `'static` handle back into the page for event handlers: run an action, write a `$name`,
/// set a form field. Cheap to clone; does nothing once the view is gone.
#[derive(Clone)]
pub struct RuntimeHandle {
    view: WeakEntity<OpenUiView>,
}

impl RuntimeHandle {
    pub(crate) fn new(view: WeakEntity<OpenUiView>) -> RuntimeHandle {
        RuntimeHandle { view }
    }

    /// A control was used: runs `plan`, or with none sends `label` to the assistant
    /// (spec §6.3). `form` is the enclosing form's name.
    pub fn act(&self, label: &str, form: Option<&str>, plan: Option<&Plan>, cx: &mut App) {
        self.view
            .update(cx, |view, cx| {
                let effects = view.runtime_mut().act(label, form, plan);
                view.apply(effects, cx);
            })
            .ok();
    }

    /// Writes what a control bound to `binding` reports (a bound input, a dismissed callout),
    /// through the binding's transform when it has one.
    pub fn write_binding(&self, binding: &Binding, value: Value, cx: &mut App) {
        self.view
            .update(cx, |view, cx| {
                let effects = view.runtime_mut().write_binding(binding, value);
                view.apply(effects, cx);
            })
            .ok();
    }

    /// Sets form field `name` (in `form`, or at page level) as `component` reports it.
    pub fn set_field(&self, form: Option<&str>, component: &str, name: &str, value: Value, cx: &mut App) {
        self.view
            .update(cx, |view, cx| {
                let effects = view.runtime_mut().set_field(form, component, name, value);
                view.apply(effects, cx);
            })
            .ok();
    }

    /// Hydrates an untouched default value into the runtime store once streaming finishes,
    /// without overriding user edits or firing `on_state_change`. Safe to call during render.
    pub fn hydrate_default(&self, form: Option<&str>, component: &str, name: &str, value: Value, cx: &mut App) {
        let view = self.view.clone();
        let form = form.map(str::to_string);
        let component = component.to_string();
        let name = name.to_string();
        cx.defer(move |cx| {
            view.update(cx, |view, _cx| {
                view.hydrate_default(form.as_deref(), &component, &name, value);
            })
            .ok();
        });
    }
}

/// What a render function gets: the window and app, the runtime (read-only, for state and form
/// values), and helpers to render children, key widget state and wire actions.
pub struct RenderCx<'a> {
    pub window: &'a mut Window,
    pub cx: &'a mut App,
    runtime: &'a Runtime,
    registry: &'a Registry,
    handle: RuntimeHandle,
    streaming: bool,
    /// Bumped by `OpenUiView::reset`, so a new reply never inherits the last one's widgets.
    generation: u64,
    key: ElementKey,
    form: Option<FormScope>,
    flow: Flow,
    used: HashSet<ElementKey>,
    /// Set by a control as it draws: what a click on its `FormControl`'s label does.
    label_target: Option<LabelTarget>,
}

/// What a click on a field's label does to its control: focus it, as HTML's `<label for>` does
/// in OpenUI's React renderer.
pub(crate) type LabelTarget = Rc<dyn Fn(&mut Window, &mut App)>;

/// The form being rendered: its name (`None` for an unnamed one, whose fields are page level),
/// and the validation errors its fields show.
#[derive(Clone)]
pub(crate) struct FormScope {
    pub name: Option<SharedString>,
    pub validation: Entity<FormValidation>,
}

/// How the container being filled lays out its children, so a child can size itself the way
/// OpenUI's CSS does (a `Card` shares a row's width; in a wrapping row it keeps a minimum).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flow {
    #[default]
    Column,
    Row,
    WrapRow,
}

impl<'a> RenderCx<'a> {
    pub(crate) fn new(
        window: &'a mut Window,
        cx: &'a mut App,
        runtime: &'a Runtime,
        registry: &'a Registry,
        handle: RuntimeHandle,
        streaming: bool,
        generation: u64,
    ) -> RenderCx<'a> {
        RenderCx {
            window,
            cx,
            runtime,
            registry,
            handle,
            streaming,
            generation,
            key: ElementKey(format!("{generation}:page").into()),
            form: None,
            flow: Flow::Column,
            used: HashSet::new(),
            label_target: None,
        }
    }

    /// The reply is still arriving. Buttons stay disabled until it ends, as in OpenUI's React
    /// renderer, so a half-written action never runs.
    pub fn streaming(&self) -> bool {
        self.streaming
    }

    /// The key of the element being rendered.
    pub fn key(&self) -> &ElementKey {
        &self.key
    }

    /// An element id for a sub-part of the element being rendered.
    pub fn id(&self, part: &str) -> ElementId {
        self.key.part(part).into()
    }

    /// A GPUI group name (`group`/`group_hover`) for a sub-part of the element being rendered.
    /// Group names are global to the window, unlike element ids, so it carries the view's id:
    /// two views (a chat's turns) can share statement names.
    pub fn group(&self, part: &str) -> SharedString {
        format!("{}/{}/{part}", self.handle.view.entity_id(), self.key).into()
    }

    pub fn runtime(&self) -> &Runtime {
        self.runtime
    }

    /// Some `Query` is fetching: data-bound components show a loading state rather than "no
    /// data" (OpenUI's `useIsQueryLoading`).
    fn queries_loading(&self) -> bool {
        self.runtime.queries_loading()
    }

    /// Content may still arrive (the reply is streaming or a query is in flight). Gate
    /// placeholders on this rather than `el.partial` alone so a cut-off reply or empty query
    /// stops pulsing once nothing more can arrive.
    pub fn loading(&self) -> bool {
        self.streaming || self.queries_loading()
    }

    pub fn handle(&self) -> RuntimeHandle {
        self.handle.clone()
    }

    /// The form the element sits in (`Form(name, …)`), for `act` and `set_field`.
    pub fn form(&self) -> Option<&str> {
        self.form.as_ref()?.name.as_deref()
    }

    /// The enclosing form's validation errors: fields show theirs, a primary button checks
    /// them before it submits.
    pub(crate) fn form_validation(&self) -> Option<&Entity<FormValidation>> {
        self.form.as_ref().map(|f| &f.validation)
    }

    /// Renders inside `form`: controls below it report to that form.
    pub(crate) fn with_form<R>(&mut self, form: FormScope, f: impl FnOnce(&mut RenderCx<'a>) -> R) -> R {
        let prev = self.form.replace(form);
        let out = f(self);
        self.form = prev;
        out
    }

    /// Names what a click on the enclosing `FormControl`'s label does to this control.
    pub(crate) fn set_label_target(&mut self, target: LabelTarget) {
        self.label_target = Some(target);
    }

    /// Runs `f` (drawing a field's control) and returns, with its result, the label target the
    /// control named.
    pub(crate) fn with_label_target<R>(&mut self, f: impl FnOnce(&mut RenderCx<'a>) -> R) -> (R, Option<LabelTarget>) {
        let prev = self.label_target.take();
        let out = f(self);
        (out, std::mem::replace(&mut self.label_target, prev))
    }

    /// How the enclosing container lays out the element being rendered.
    pub fn flow(&self) -> Flow {
        self.flow
    }

    /// Renders children laid out as `flow`.
    pub fn with_flow<R>(&mut self, flow: Flow, f: impl FnOnce(&mut RenderCx<'a>) -> R) -> R {
        let prev = std::mem::replace(&mut self.flow, flow);
        let out = f(self);
        self.flow = prev;
        out
    }

    /// The value of a bindable prop: a bound `$name`'s current value, or the value written. A
    /// pending prop reads as null.
    pub fn bound(&self, el: &Element, prop: &str) -> Value {
        match el.props.get(prop) {
            Some(Value::Bind(b)) => self.runtime.store().get(&b.target).cloned().unwrap_or(Value::Null),
            Some(Value::Pending) | None => Value::Null,
            Some(v) => v.clone(),
        }
    }

    /// Widget state for the element being rendered, kept while it renders in consecutive
    /// frames and dropped once it doesn't (GPUI's keyed element state). Updating the entity
    /// re-renders the page. Keep values the page reads (inputs, selections in forms) in the
    /// runtime too: a widget scrolled out of a closed tab starts again from `init`.
    pub fn use_state<S: 'static>(&mut self, init: impl FnOnce(&mut Window, &mut Context<S>) -> S) -> Entity<S> {
        self.window.use_keyed_state(self.key.clone(), self.cx, |window, cx| init(window, cx))
    }

    /// [`use_state`](Self::use_state) for a sub-part of the element (a table cell's picker).
    pub fn use_part_state<S: 'static>(
        &mut self,
        part: &str,
        init: impl FnOnce(&mut Window, &mut Context<S>) -> S,
    ) -> Entity<S> {
        self.window.use_keyed_state(self.id(part), self.cx, |window, cx| init(window, cx))
    }

    /// A click handler that runs `plan` (or sends `label` with none) in the current form.
    pub fn on_action(
        &self,
        label: impl Into<SharedString>,
        plan: Option<Plan>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let handle = self.handle();
        let form = self.form().map(SharedString::from);
        let label = label.into();
        move |_, _, cx| handle.act(&label, form.as_deref(), plan.as_ref(), cx)
    }

    /// Renders `el`, which sits in prop `slot` of the element being rendered.
    pub fn render(&mut self, el: &Element, slot: &str) -> AnyElement {
        let render = self.registry.get(&el.name).cloned();
        self.enter(el, slot, |rcx| match render {
            Some(render) => render(el, rcx),
            None => unknown(el, rcx),
        })
    }

    /// Runs `f` as the element `el` in prop `slot`: with its key, so its children and widget
    /// state are keyed under it. For sub-elements a parent draws itself (`TabItem` in `Tabs`).
    pub fn enter<R>(&mut self, el: &Element, slot: &str, f: impl FnOnce(&mut RenderCx<'a>) -> R) -> R {
        let key = self.child_key(el, slot);
        let parent = std::mem::replace(&mut self.key, key);
        let out = f(self);
        self.key = parent;
        out
    }

    /// Renders any prop value: a component, a list of them, or text. `None` for nothing to show.
    pub fn render_value(&mut self, value: &Value, slot: &str) -> Option<AnyElement> {
        match value {
            Value::Element(el) => Some(self.render(el, slot)),
            Value::List(items) => {
                let children = self.render_list(items, slot);
                (!children.is_empty()).then(|| v_flex().w_full().gap_3().children(children).into_any_element())
            }
            // A stopped reply keeps its pending values: they show nothing once it isn't streaming.
            Value::Pending => self.streaming.then(|| self.slot_placeholder()),
            Value::Null | Value::Plan(_) | Value::Bind(_) | Value::Expr(_) => None,
            Value::Str(s) if s.is_empty() => None,
            v => Some(div().child(js::to_string(v)).into_any_element()),
        }
    }

    /// Prop `prop` of `el` rendered as a list of children: each item a component or text. While
    /// the reply streams, a skeleton holds the place of a child it has referred to but not yet
    /// written ([`Value::Pending`]), so children arrive where they belong instead of pushing in
    /// above what is already drawn; and one while a partial element has no children yet.
    pub fn children(&mut self, el: &Element, prop: &str) -> Vec<AnyElement> {
        let mut out = match el.props.get(prop) {
            Some(Value::List(items)) => self.render_list(items, prop),
            Some(v) => self.render_value(v, prop).into_iter().collect(),
            None => Vec::new(),
        };
        if out.is_empty() && el.partial && self.streaming {
            out.push(self.slot_placeholder());
        }
        out
    }

    /// A skeleton for a child that hasn't arrived: a bar in a column; in a row, a share of the
    /// row like the `Card` that usually fills it, so the row's items keep their width as the
    /// rest arrive.
    fn slot_placeholder(&self) -> AnyElement {
        match self.flow {
            Flow::Column => placeholder().into_any_element(),
            Flow::Row => placeholder().flex_1().min_w_0().into_any_element(),
            Flow::WrapRow => placeholder().flex_1().min_w(px(180.)).into_any_element(),
        }
    }

    /// Prop `prop` of `el` rendered as one child, if it holds something.
    pub fn child(&mut self, el: &Element, prop: &str) -> Option<AnyElement> {
        el.props.get(prop).and_then(|v| self.render_value(v, prop))
    }

    /// The items of a list, each keyed by its index. In a column a run of pending items shares
    /// one skeleton; in a row each keeps its own share.
    fn render_list(&mut self, items: &[Value], slot: &str) -> Vec<AnyElement> {
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            if item.is_pending() && self.flow == Flow::Column && i > 0 && items[i - 1].is_pending() {
                continue;
            }
            out.extend(self.render_value(item, &format!("{slot}.{i}")));
        }
        out
    }

    fn child_key(&mut self, el: &Element, slot: &str) -> ElementKey {
        let base = match &el.statement {
            Some(statement) => format!("{}:{statement}", self.generation),
            None => format!("{}.{slot}", self.key),
        };
        let mut key = ElementKey(base.clone().into());
        let mut n = 1;
        while !self.used.insert(key.clone()) {
            n += 1;
            key = ElementKey(format!("{base}#{n}").into());
        }
        key
    }
}

/// A pulsing bar standing in for content that hasn't streamed in yet.
pub fn placeholder() -> Skeleton {
    Skeleton::new().w_full().h(px(14.)).rounded_md()
}

/// A component the registry doesn't know: named, visibly, without failing the page.
fn unknown(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let theme = rcx.cx.theme();
    h_flex()
        .gap_2()
        .px_2()
        .py_1()
        .border_1()
        .border_dashed()
        .border_color(theme.border)
        .rounded(theme.radius)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(format!("{} isn't supported", el.name))
        .when(el.partial && rcx.streaming, |this| this.opacity(0.6))
        .into_any_element()
}

/// Typed reads of an element's props, forgiving of what a model writes mid-stream: a missing or
/// mistyped prop reads as `None`, numbers read as text where text is expected.
#[derive(Clone, Copy)]
pub struct Props<'a>(pub &'a Map);

impl<'a> Props<'a> {
    pub fn of(el: &'a Element) -> Props<'a> {
        Props(&el.props)
    }

    /// A prop with a value: null and pending (not arrived yet) read as absent.
    pub fn get(&self, name: &str) -> Option<&'a Value> {
        self.0.get(name).filter(|v| !v.is_null() && !v.is_pending())
    }

    /// Text: a string, or a number/boolean as JavaScript prints it.
    pub fn text(&self, name: &str) -> Option<SharedString> {
        match self.get(name)? {
            Value::Str(s) => Some(s.clone().into()),
            v @ (Value::Num(_) | Value::Bool(_)) => Some(js::to_string(v).into()),
            _ => None,
        }
    }

    /// A string prop, as written.
    pub fn str(&self, name: &str) -> Option<&'a str> {
        self.get(name)?.as_str()
    }

    pub fn bool(&self, name: &str) -> Option<bool> {
        match self.get(name)? {
            Value::Bool(b) => Some(*b),
            Value::Str(s) if s == "true" => Some(true),
            Value::Str(s) if s == "false" => Some(false),
            _ => None,
        }
    }

    pub fn num(&self, name: &str) -> Option<f64> {
        match self.get(name)? {
            Value::Num(n) => n.is_finite().then_some(*n),
            Value::Str(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
            _ => None,
        }
    }

    pub fn element(&self, name: &str) -> Option<&'a Element> {
        match self.get(name)? {
            Value::Element(el) => Some(el),
            _ => None,
        }
    }

    /// The items of a list prop (empty when absent or not a list).
    pub fn list(&self, name: &str) -> &'a [Value] {
        match self.get(name) {
            Some(Value::List(items)) => items,
            _ => &[],
        }
    }

    /// The elements of a list prop, skipping anything else.
    pub fn elements(&self, name: &str) -> impl Iterator<Item = &'a Element> {
        self.list(name).iter().filter_map(|v| match v {
            Value::Element(el) => Some(&**el),
            _ => None,
        })
    }

    /// An action prop's plan (including legacy v0.1 `{ type, params, url, context }` objects).
    /// `None` for no action: the control then sends its label.
    pub fn plan(&self, name: &str) -> Option<Plan> {
        match self.get(name)? {
            Value::Plan(plan) => Some(plan.clone()),
            Value::Map(m) => legacy_action_plan(m),
            _ => None,
        }
    }

    /// What a bindable prop is bound to, if it is. Write through it with
    /// [`RuntimeHandle::write_binding`], so a `$target = expr($value)` transform applies.
    pub fn binding(&self, name: &str) -> Option<&'a Arc<Binding>> {
        match self.get(name)? {
            Value::Bind(b) => Some(b),
            _ => None,
        }
    }
}

/// Lowers a legacy v0.1 action object (`{ type?, params?, url?, context?, message? }`) into a [`Plan`].
fn legacy_action_plan(m: &Map) -> Option<Plan> {
    if !m.contains_key("type")
        && !m.contains_key("params")
        && !m.contains_key("url")
        && !m.contains_key("context")
        && !m.contains_key("message")
    {
        return None;
    }
    let action_type =
        m.get("type").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("continue_conversation");
    let mut params = match m.get("params") {
        Some(Value::Map(p)) => p.clone(),
        _ => Map::new(),
    };
    if let Some(url) = m.get("url").filter(|v| !v.is_null()) {
        params.insert("url".into(), url.clone());
    }
    if let Some(ctx) = m.get("context").filter(|v| !v.is_null()) {
        params.insert("context".into(), ctx.clone());
    }
    let step = match action_type {
        "open_url" => {
            let url = params.get("url").map(js::to_string).unwrap_or_default();
            Step::OpenUrl { url }
        }
        "continue_conversation" => {
            if params.keys().any(|k| k != "context") {
                Step::Custom { name: "continue_conversation".into(), params }
            } else {
                let message = m.get("message").filter(|v| !v.is_null()).map(js::to_string).unwrap_or_default();
                let context = params.shift_remove("context");
                Step::ToAssistant { message, context }
            }
        }
        other => Step::Custom { name: other.to_string(), params },
    };
    Some(Plan { steps: vec![step] })
}

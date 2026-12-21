//! `Input` and `TextArea`: gpui-component text inputs whose text lives in the runtime.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement as _, SharedString, Styled as _,
    Subscription, Window, prelude::FluentBuilder as _,
};
use gpui_component::input::{Input, InputContentType, InputEvent, InputState, Textarea, TextareaState};
use openui_gpui_lang::runtime::{Event, Runtime, SavedRead};
use openui_gpui_lang::{Element, Map, Value, js};

use super::{Field, current_value};
use crate::render::{Props, Registry, RenderCx};

pub(super) fn register(registry: &mut Registry) {
    registry.register("Input", input).register("TextArea", text_area);
}

/// The gpui-component state behind a text control: `InputState` or `TextareaState`, the same
/// editing engine under two types.
trait Widget: EventEmitter<InputEvent> + Sized + 'static {
    /// What streams in after the placeholder and reshapes the widget: `Input`'s `type`
    /// (password or not), `TextArea`'s `rows`.
    type Shape: Copy + PartialEq + 'static;
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self;
    fn value(&self) -> SharedString;
    fn set_value(&mut self, value: SharedString, window: &mut Window, cx: &mut Context<Self>);
    fn set_placeholder(&mut self, placeholder: SharedString, window: &mut Window, cx: &mut Context<Self>);
    fn reshape(&mut self, shape: Self::Shape, window: &mut Window, cx: &mut Context<Self>);
    fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>);
}

/// The `type` of an `Input`: drives masking, numeric filtering, and semantic content type.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InputKind {
    Text,
    Password,
    Number,
    Email,
    Url,
}

impl InputKind {
    fn of(el: &Element) -> InputKind {
        match Props::of(el).str("type") {
            Some("password") => InputKind::Password,
            Some("number") => InputKind::Number,
            Some("email") => InputKind::Email,
            Some("url") => InputKind::Url,
            _ => InputKind::Text,
        }
    }
}

/// Accepts partial or complete numeric entry: empty, optional leading `-`, ASCII digits, and at
/// most one `.`.
fn is_numeric_input(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    let mut dot = false;
    for b in s.bytes() {
        match b {
            b'0'..=b'9' => {}
            b'.' if !dot => dot = true,
            _ => return false,
        }
    }
    true
}

impl Widget for InputState {
    type Shape = InputKind;
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        InputState::new(window, cx)
    }
    fn value(&self) -> SharedString {
        self.value()
    }
    fn set_value(&mut self, value: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.set_value(value, window, cx);
    }
    fn set_placeholder(&mut self, placeholder: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.set_placeholder(placeholder, window, cx);
    }
    fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        InputState::focus(self, window, cx);
    }
    fn reshape(&mut self, kind: InputKind, window: &mut Window, cx: &mut Context<Self>) {
        self.set_masked(kind == InputKind::Password, window, cx);
        if kind == InputKind::Number {
            self.set_validator(|text, _| is_numeric_input(text), cx);
        } else {
            self.set_validator(|_, _| true, cx);
        }
    }
}

/// The most lines a `TextArea` auto-grows to before it scrolls (unless `rows` is larger).
const MAX_ROWS: usize = 12;

impl Widget for TextareaState {
    /// Rows shown before it grows.
    type Shape = usize;
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        TextareaState::new(window, cx)
    }
    fn value(&self) -> SharedString {
        self.value()
    }
    fn set_value(&mut self, value: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.set_value(value, window, cx);
    }
    fn set_placeholder(&mut self, placeholder: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.set_placeholder(placeholder, window, cx);
    }
    fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        TextareaState::focus(self, window, cx);
    }
    fn reshape(&mut self, rows: usize, _: &mut Window, cx: &mut Context<Self>) {
        self.set_auto_grow(rows, rows.max(MAX_ROWS), cx);
    }
}

/// The view state of one text control: the widget, and the field it reports to. Keyed state is
/// per type, so an inline ternary that swaps an `Input` for a `TextArea` under one key gets a
/// fresh `TextField` of the other type, filled from the runtime.
struct TextField<W: Widget> {
    widget: Entity<W>,
    /// Re-read on every render: the props it comes from can still be streaming.
    field: Option<Field>,
    /// The runtime's value when the widget last matched it. When the runtime moves away from
    /// it (a reset, another control bound to the same `$name`, a default still streaming),
    /// the widget follows; while the person types, the two move together.
    synced: SharedString,
    placeholder: SharedString,
    shape: Option<W::Shape>,
    _events: Subscription,
}

impl<W: Widget> TextField<W> {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let widget = cx.new(|cx| W::new(window, cx));
        let events = cx.subscribe(&widget, |this: &mut Self, _, event: &InputEvent, cx| this.on_event(event, cx));
        TextField {
            widget,
            field: None,
            synced: SharedString::default(),
            placeholder: SharedString::default(),
            shape: None,
            _events: events,
        }
    }

    fn on_event(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        let Some(field) = self.field.clone() else { return };
        match event {
            InputEvent::Change => {
                let text = self.widget.read(cx).value();
                self.synced = text.clone();
                field.clear_error(cx);
                field.set(Value::Str(text.to_string()), cx);
            }
            InputEvent::Focus => field.clear_error(cx),
            InputEvent::Blur => field.check(&Value::Str(self.widget.read(cx).value().to_string()), cx),
            InputEvent::PressEnter { .. } => {}
        }
    }

    /// Brings the widget up to date with this render's props and the runtime's value.
    fn sync(
        &mut self,
        field: Option<Field>,
        value: SharedString,
        placeholder: SharedString,
        shape: W::Shape,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.field = field;
        if value != self.synced {
            self.synced = value.clone();
            if self.widget.read(cx).value() != value {
                self.widget.update(cx, |w, cx| w.set_value(value, window, cx));
            }
        }
        if placeholder != self.placeholder {
            self.placeholder = placeholder.clone();
            self.widget.update(cx, |w, cx| w.set_placeholder(placeholder, window, cx));
        }
        if self.shape.replace(shape) != Some(shape) {
            self.widget.update(cx, |w, cx| w.reshape(shape, window, cx));
        }
    }
}

/// The widget for a text control, synced with this render.
fn text_field<W: Widget>(el: &Element, component: &'static str, shape: W::Shape, rcx: &mut RenderCx) -> Entity<W> {
    let field = Field::of(el, component, rcx);
    let raw = current_value(el, rcx.runtime(), rcx.form());
    let value = match &raw {
        Value::Null => SharedString::default(),
        Value::Str(s) => s.clone().into(),
        v => js::to_string(v).into(),
    };
    if let Some(field) = &field {
        field.validate(&raw, rcx);
        if !raw.is_null() && !value.is_empty() {
            field.hydrate(Value::Str(value.to_string()), rcx);
        }
    }
    let placeholder = Props::of(el).text("placeholder").unwrap_or_default();
    let state = rcx.use_state(TextField::<W>::new);
    let window = &mut *rcx.window;
    let widget = state.update(rcx.cx, |s, cx| {
        s.sync(field, value, placeholder, shape, window, cx);
        s.widget.clone()
    });
    let target = widget.downgrade();
    rcx.set_label_target(Rc::new(move |window, cx| {
        target.update(cx, |w, cx| w.focus(window, cx)).ok();
    }));
    widget
}

fn is_password(el: &Element) -> bool {
    el.name == "Input" && Props::of(el).str("type") == Some("password")
}

fn input(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let kind = InputKind::of(el);
    let input = text_field::<InputState>(el, "Input", kind, rcx);
    Input::new(&input)
        .when(kind == InputKind::Password, |i| i.mask_toggle())
        .when(kind == InputKind::Email, |i| i.content_type(InputContentType::EmailAddress))
        .when(kind == InputKind::Url, |i| i.content_type(InputContentType::Url))
        .into_any_element()
}

fn text_area(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    // React's default is 3 rows; explicit rows > MAX_ROWS are honored without clamping down.
    let rows = Props::of(el).num("rows").filter(|r| *r >= 1.).map_or(3, |r| r as usize);
    let area = text_field::<TextareaState>(el, "TextArea", rows, rcx);
    Textarea::new(&area).w_full().into_any_element()
}

/// Where the page's password inputs keep what the person typed: collected from every tree the
/// view draws and kept until the view resets, so an input a condition has hidden since (a
/// multi-step form) still has its value taken out.
#[derive(Default)]
pub(crate) struct Passwords {
    /// (form, name) of an unbound one.
    fields: Vec<(Option<String>, String)>,
    /// The `$binding` of a bound one.
    states: Vec<String>,
}

impl Passwords {
    /// Adds the password inputs in `tree`.
    pub(crate) fn collect(&mut self, tree: &Element) {
        self.element(tree, None);
    }

    fn element(&mut self, el: &Element, form: Option<&str>) {
        let props = Props::of(el);
        if is_password(el) {
            match props.binding("value") {
                Some(b) if !self.states.contains(&b.target) => self.states.push(b.target.clone()),
                Some(_) => {}
                None => {
                    if let Some(name) = props.text("name") {
                        let at = (form.map(str::to_string), name.to_string());
                        if !self.fields.contains(&at) {
                            self.fields.push(at);
                        }
                    }
                }
            }
        }
        let name = (el.name == "Form").then(|| super::form_name(el)).flatten();
        let form = name.as_deref().or(form);
        for v in el.props.values() {
            self.value(v, form);
        }
    }

    fn value(&mut self, value: &Value, form: Option<&str>) {
        match value {
            Value::Element(el) => self.element(el, form),
            Value::List(items) => items.iter().for_each(|v| self.value(v, form)),
            Value::Map(m) => m.values().for_each(|v| self.value(v, form)),
            _ => {}
        }
    }

    /// `event` with what was typed into password inputs taken out, when it is one the host
    /// sends to the assistant (`continue_conversation`) or the browser (`open_url`). Upstream
    /// (`@openuidev/react-lang`) sends the whole form, password included. A library action
    /// keeps it: the host's handler (a sign-in) may need it, and doesn't forward it to the model.
    pub(crate) fn strip(&self, mut event: Event, runtime: &Runtime) -> Event {
        if !matches!(event.kind.as_str(), "continue_conversation" | "open_url")
            || (self.fields.is_empty() && self.states.is_empty())
        {
            return event;
        }
        let values = self.typed(runtime);
        if let Value::Map(state) = &mut event.form_state {
            self.remove(state, &values);
        }
        // Copies in the action's params (an `@ToAssistant` context) or message go by value.
        event.params.retain(|_, v| !values.contains(v));
        event.params.values_mut().for_each(|v| scrub(v, &values));
        if values.iter().any(|v| matches!(v, Value::Str(s) if *s == event.message)) {
            event.message.clear();
        }
        event
    }

    /// The page's state with what was typed into password inputs taken out, for the host to keep
    /// (`OpenUiView::kept`, `on_state_change`): a stored page's state travels
    /// with the conversation, so it follows the same rule as an event to the assistant.
    pub(crate) fn strip_state(&self, mut state: Map, runtime: &Runtime) -> Map {
        if self.fields.is_empty() && self.states.is_empty() {
            return state;
        }
        self.remove(&mut state, &self.typed(runtime));
        state
    }

    pub(crate) fn protect_reads(&self, runtime: &mut Runtime) {
        if !self.fields.is_empty() || !self.states.is_empty() {
            runtime.protect_reads(|name| {
                self.states.iter().any(|state| state == name)
                    || self.fields.iter().any(|(form, field)| form.as_deref().unwrap_or(field) == name)
            });
        }
    }

    /// Kept query reads with what was typed into password inputs taken out of what they asked
    /// and what came back: a query given the password (`Query("sign_in", {password: $pw})`)
    /// would otherwise carry it into the stored message.
    pub(crate) fn strip_reads<'a>(&self, reads: impl Iterator<Item = &'a mut SavedRead>, runtime: &Runtime) {
        if self.fields.is_empty() && self.states.is_empty() {
            return;
        }
        let values = self.typed(runtime);
        if values.is_empty() {
            return;
        }
        let strip = |v: &mut Value| {
            if values.contains(v) {
                *v = Value::Null;
            }
            scrub(v, &values);
        };
        for read in reads {
            strip(&mut read.args);
            // The value is shared with the runtime's cache: copied only when it holds a password.
            if holds(&read.value, &values) {
                strip(Arc::make_mut(&mut read.value));
            }
        }
    }

    /// What was typed into the page's password inputs (the empty ones left out).
    fn typed(&self, runtime: &Runtime) -> Vec<Value> {
        let typed = self.fields.iter().map(|(form, name)| runtime.field(form.as_deref(), name));
        let bound = self.states.iter().map(|var| runtime.store().get(var).cloned().unwrap_or(Value::Null));
        typed.chain(bound).filter(|v| !v.is_null() && *v != Value::Str(String::new())).collect()
    }

    /// Takes the password fields and `$bindings` out of `state`, and any copy of `values`
    /// elsewhere in it (another `$state` an action set to one).
    fn remove(&self, state: &mut Map, values: &[Value]) {
        for (form, name) in &self.fields {
            match form {
                Some(f) => {
                    if let Some(Value::Map(fields)) = state.get_mut(f) {
                        fields.shift_remove(name);
                    }
                }
                None => {
                    state.shift_remove(name);
                }
            }
        }
        for name in &self.states {
            state.shift_remove(name);
        }
        state.retain(|_, v| !values.contains(v));
        state.values_mut().for_each(|v| scrub(v, values));
    }
}

/// Whether `value` is, or holds anywhere inside it, one of `secrets`.
fn holds(value: &Value, secrets: &[Value]) -> bool {
    secrets.contains(value)
        || match value {
            Value::List(items) => items.iter().any(|v| holds(v, secrets)),
            Value::Map(m) => m.values().any(|v| holds(v, secrets)),
            _ => false,
        }
}

/// `value` without the entries and items equal to one of `secrets`.
fn scrub(value: &mut Value, secrets: &[Value]) {
    match value {
        Value::List(items) => {
            items.retain(|v| !secrets.contains(v));
            items.iter_mut().for_each(|v| scrub(v, secrets));
        }
        Value::Map(m) => {
            m.retain(|_, v| !secrets.contains(v));
            m.values_mut().for_each(|v| scrub(v, secrets));
        }
        _ => {}
    }
}

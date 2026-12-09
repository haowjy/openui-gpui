//! `Input` and `TextArea`: gpui-component text inputs whose text lives in the runtime.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement as _, SharedString, Styled as _,
    Subscription, Window, prelude::FluentBuilder as _,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use openui_lang::runtime::{Event, Runtime};
use openui_lang::{Element, Value, js};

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
}

impl Widget for InputState {
    /// Masked as a password.
    type Shape = bool;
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
    fn reshape(&mut self, password: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.set_masked(password, window, cx);
    }
}

/// The most lines a `TextArea` grows to before it scrolls.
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
    fn reshape(&mut self, rows: usize, _: &mut Window, cx: &mut Context<Self>) {
        self.set_auto_grow(rows, MAX_ROWS, cx);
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
    let value = match current_value(el, rcx.runtime(), rcx.form()) {
        Value::Null => SharedString::default(),
        Value::Str(s) => s.into(),
        v => js::to_string(&v).into(),
    };
    let placeholder = Props::of(el).text("placeholder").unwrap_or_default();
    let state = rcx.use_state(TextField::<W>::new);
    let window = &mut *rcx.window;
    state.update(rcx.cx, |s, cx| {
        s.sync(field, value, placeholder, shape, window, cx);
        s.widget.clone()
    })
}

fn is_password(el: &Element) -> bool {
    el.name == "Input" && Props::of(el).str("type") == Some("password")
}

fn input(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let password = is_password(el);
    let input = text_field::<InputState>(el, "Input", password, rcx);
    Input::new(&input).when(password, |i| i.mask_toggle()).into_any_element()
}

fn text_area(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    // React's default is 3 rows.
    let rows = Props::of(el).num("rows").filter(|r| *r >= 1.).map_or(3, |r| (r as usize).min(MAX_ROWS));
    let area = text_field::<TextareaState>(el, "TextArea", rows, rcx);
    Textarea::new(&area).w_full().into_any_element()
}

/// `event` with what the person typed into password inputs taken out, when it is one the host
/// sends to the assistant (`continue_conversation`) or the browser (`open_url`). Upstream
/// (`@openuidev/react-lang`) sends the whole form, password included. A library action keeps
/// it: the host's handler (a sign-in) may need it, and doesn't forward it to the model.
pub(crate) fn without_passwords(mut event: Event, tree: Option<&Element>, runtime: &Runtime) -> Event {
    if !matches!(event.kind.as_str(), "continue_conversation" | "open_url") {
        return event;
    }
    let Some(tree) = tree else { return event };
    let mut secrets = Secrets::default();
    secrets.find(&Value::Element(Box::new(tree.clone())), None, runtime);
    if secrets.fields.is_empty() && secrets.states.is_empty() {
        return event;
    }
    if let Value::Map(state) = &mut event.form_state {
        for (form, name) in &secrets.fields {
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
        for name in &secrets.states {
            state.shift_remove(name);
        }
    }
    // Copies of a password elsewhere (another `$state` an action set to it, a `@ToAssistant`
    // context that reads it) go by value.
    scrub(&mut event.form_state, &secrets.values);
    if let Some(context) = event.params.get_mut("context") {
        if secrets.values.contains(context) {
            event.params.shift_remove("context");
        } else {
            scrub(context, &secrets.values);
        }
    }
    event
}

/// The password inputs on the page: where each stores its value, and the values themselves.
#[derive(Default)]
struct Secrets {
    /// (form, name) of an unbound one.
    fields: Vec<(Option<String>, String)>,
    /// The `$binding` of a bound one.
    states: Vec<String>,
    /// Their non-empty values.
    values: Vec<Value>,
}

impl Secrets {
    fn find(&mut self, value: &Value, form: Option<&str>, runtime: &Runtime) {
        match value {
            Value::Element(el) => {
                let props = Props::of(el);
                if is_password(el) {
                    let stored = match props.binding("value") {
                        Some(var) => {
                            self.states.push(var.to_string());
                            runtime.store().get(var).cloned()
                        }
                        None => props.text("name").map(|name| {
                            self.fields.push((form.map(str::to_string), name.to_string()));
                            runtime.field(form, &name)
                        }),
                    };
                    self.values.extend(stored.filter(|v| !v.is_null() && *v != Value::Str(String::new())));
                }
                let name = (el.name == "Form").then(|| props.text("name")).flatten();
                let form = name.as_deref().or(form);
                for v in el.props.values() {
                    self.find(v, form, runtime);
                }
            }
            Value::List(items) => items.iter().for_each(|v| self.find(v, form, runtime)),
            Value::Map(m) => m.values().for_each(|v| self.find(v, form, runtime)),
            _ => {}
        }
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

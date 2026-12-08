//! `Input` and `TextArea`: gpui-component text inputs whose text lives in the runtime.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement as _, SharedString, Styled as _,
    Subscription, Window, prelude::FluentBuilder as _,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use openui_lang::{Element, Value, js};

use super::{Field, current_value};
use crate::render::{Props, Registry, RenderCx};

pub(super) fn register(registry: &mut Registry) {
    registry.register("Input", input).register("TextArea", text_area);
}

/// The gpui-component state behind an `Input` or a `TextArea`. Both share the same editing
/// engine and methods, under two types.
#[derive(Clone)]
enum Widget {
    Line(Entity<InputState>),
    Area(Entity<TextareaState>),
}

/// Runs `$body` with `$w` bound to whichever entity `$widget` holds.
macro_rules! each {
    ($widget:expr, $w:ident => $body:expr) => {
        match $widget {
            Widget::Line($w) => $body,
            Widget::Area($w) => $body,
        }
    };
}

impl Widget {
    fn new(area: bool, window: &mut Window, cx: &mut App) -> Widget {
        if area {
            Widget::Area(cx.new(|cx| TextareaState::new(window, cx)))
        } else {
            Widget::Line(cx.new(|cx| InputState::new(window, cx)))
        }
    }

    fn is_area(&self) -> bool {
        matches!(self, Widget::Area(_))
    }

    fn value(&self, cx: &App) -> SharedString {
        each!(self, w => w.read(cx).value())
    }
}

/// The view state of one text control: the widget, and the field it reports to.
struct TextField {
    widget: Widget,
    /// Re-read on every render: the props it comes from can still be streaming.
    field: Option<Field>,
    /// The runtime's value when the widget last matched it. When the runtime moves away from
    /// it (a reset, another control bound to the same `$name`, a default still streaming),
    /// the widget follows; while the person types, the two move together.
    synced: SharedString,
    placeholder: SharedString,
    /// The `type` (Input) or `rows` (TextArea) last applied: they stream in after the
    /// placeholder, so the widget is reshaped when they arrive.
    shape: Option<usize>,
    _events: Subscription,
}

impl TextField {
    fn new(widget: Widget, cx: &mut Context<Self>) -> TextField {
        let events = each!(&widget, w => subscribe(w, cx));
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
                let text = self.widget.value(cx);
                self.synced = text.clone();
                field.clear_error(cx);
                field.set(Value::Str(text.to_string()), cx);
            }
            InputEvent::Focus => field.clear_error(cx),
            InputEvent::Blur => field.check(&Value::Str(self.widget.value(cx).to_string()), cx),
            InputEvent::PressEnter { .. } => {}
        }
    }

    /// Brings the widget up to date with this render's props and the runtime's value.
    fn sync(
        &mut self,
        field: Option<Field>,
        value: SharedString,
        placeholder: SharedString,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.field = field;
        if value != self.synced {
            self.synced = value.clone();
            if self.widget.value(cx) != value {
                each!(&self.widget, w => w.update(cx, |w, cx| w.set_value(value, window, cx)));
            }
        }
        if placeholder != self.placeholder {
            self.placeholder = placeholder.clone();
            each!(&self.widget, w => w.update(cx, |w, cx| w.set_placeholder(placeholder, window, cx)));
        }
    }

    /// Records `shape`; true when it changed and the caller must apply it.
    fn reshape(&mut self, shape: usize) -> bool {
        self.shape.replace(shape) != Some(shape)
    }
}

fn subscribe<T: EventEmitter<InputEvent>>(widget: &Entity<T>, cx: &mut Context<TextField>) -> Subscription {
    cx.subscribe(widget, |this: &mut TextField, _, event: &InputEvent, cx| this.on_event(event, cx))
}

/// The widget for a text control, synced with this render.
fn text_field(el: &Element, component: &'static str, rcx: &mut RenderCx, area: bool) -> (Entity<TextField>, Widget) {
    let field = Field::of(el, component, rcx);
    let value = match current_value(el, rcx.runtime(), rcx.form()) {
        Value::Null => SharedString::default(),
        Value::Str(s) => s.into(),
        v => js::to_string(&v).into(),
    };
    let placeholder = Props::of(el).text("placeholder").unwrap_or_default();
    let state = rcx.use_state(|window, cx| TextField::new(Widget::new(area, window, cx), cx));
    let window = &mut *rcx.window;
    let widget = state.update(rcx.cx, |s, cx| {
        // An inline ternary can swap an Input for a TextArea under the same key.
        if s.widget.is_area() != area {
            *s = TextField::new(Widget::new(area, window, cx), cx);
        }
        s.sync(field, value, placeholder, window, cx);
        s.widget.clone()
    });
    (state, widget)
}

fn input(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let (state, widget) = text_field(el, "Input", rcx, false);
    let Widget::Line(input) = widget else { unreachable!("text_field made a line") };
    let password = Props::of(el).str("type") == Some("password");
    if state.update(rcx.cx, |s, _| s.reshape(password as usize)) {
        let window = &mut *rcx.window;
        input.update(rcx.cx, |input, cx| input.set_masked(password, window, cx));
    }
    Input::new(&input).when(password, |i| i.mask_toggle()).into_any_element()
}

/// The most lines a `TextArea` grows to before it scrolls.
const MAX_ROWS: usize = 12;

fn text_area(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let (state, widget) = text_field(el, "TextArea", rcx, true);
    let Widget::Area(input) = widget else { unreachable!("text_field made an area") };
    // React's default is 3 rows.
    let rows = Props::of(el).num("rows").filter(|r| *r >= 1.).map_or(3, |r| (r as usize).min(MAX_ROWS));
    if state.update(rcx.cx, |s, _| s.reshape(rows)) {
        input.update(rcx.cx, |input, cx| input.set_auto_grow(rows, MAX_ROWS, cx));
    }
    Textarea::new(&input).w_full().into_any_element()
}

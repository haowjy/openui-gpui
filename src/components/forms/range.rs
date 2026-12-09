//! `Slider` and `DatePicker`: stateful gpui-component pickers whose value lives in the runtime.
//!
//! A slider's value is a list of numbers (`[40]`, or `[20, 80]` for a range), as in OpenUI. A
//! date is stored as an ISO date, `"2026-12-08"`; a range as a list of two.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    Subscription, Window, div,
};
use gpui_component::{
    ActiveTheme as _, StyledExt as _,
    calendar::Date,
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
    h_flex,
    slider::{Slider, SliderEvent, SliderState, SliderValue},
    v_flex,
};
use jiff::civil;
use openui_gpui_lang::{Element, Value, js};

use super::{Field, current_value, num_text};
use crate::render::{Props, Registry, RenderCx};

pub(super) fn register(registry: &mut Registry) {
    registry.register("Slider", slider).register("DatePicker", date_picker);
}

// MARK: Slider

/// The view state of a `Slider`: the gpui-component slider and the bounds it was given.
struct SliderField {
    slider: Entity<SliderState>,
    field: Option<Field>,
    /// (min, max, step) last applied: they can still be streaming.
    bounds: (f32, f32, f32),
    /// The runtime's value when the slider last matched it (see `TextField::synced`).
    synced: Option<SliderValue>,
    _events: Subscription,
}

fn to_value(v: SliderValue) -> Value {
    let num = |n: f32| Value::Num(n as f64);
    match v {
        SliderValue::Single(n) => Value::List(vec![num(n)]),
        SliderValue::Range(a, b) => Value::List(vec![num(a), num(b)]),
    }
}

impl SliderField {
    fn new(cx: &mut Context<Self>) -> SliderField {
        let slider = cx.new(|_| SliderState::new());
        let events = cx.subscribe(&slider, |this: &mut SliderField, _, event: &SliderEvent, cx| {
            let Some(field) = this.field.clone() else { return };
            match *event {
                SliderEvent::Change(v) => {
                    this.synced = Some(v);
                    field.set(to_value(v), cx);
                }
                SliderEvent::Release(v) => field.check(&to_value(v), cx),
            }
        });
        SliderField { slider, field: None, bounds: (f32::NAN, f32::NAN, f32::NAN), synced: None, _events: events }
    }

    fn sync(
        &mut self,
        field: Option<Field>,
        bounds: (f32, f32, f32),
        value: SliderValue,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.field = field;
        if bounds != self.bounds {
            self.bounds = bounds;
            let (min, max, step) = bounds;
            self.slider.update(cx, |s, cx| {
                s.set_max(max, window, cx);
                s.set_min(min, window, cx);
                s.set_step(step, window, cx);
            });
        }
        if Some(value) != self.synced {
            self.synced = Some(value);
            self.slider.update(cx, |s, cx| s.set_value(value, window, cx));
        }
    }
}

fn slider(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let field = Field::of(el, "Slider", rcx);
    let f32_prop =
        |name: &str, default: f32| props.num(name).map(|n| n as f32).filter(|n| n.is_finite()).unwrap_or(default);
    let min = f32_prop("min", 0.);
    let max = f32_prop("max", 100.).max(min);
    let step = props.num("step").map(|s| s as f32).filter(|s| s.is_finite() && *s > 0.).unwrap_or(1.);
    let numbers: Vec<f32> = match current_value(el, rcx.runtime(), rcx.form()) {
        Value::List(items) => items.iter().map(|v| js::to_number(v) as f32).filter(|n| n.is_finite()).collect(),
        Value::Num(n) if (n as f32).is_finite() => vec![n as f32],
        _ => Vec::new(),
    };
    let value = match numbers[..] {
        [a, b, ..] => SliderValue::Range(a.min(b), a.max(b)),
        [a] => SliderValue::Single(a),
        [] => SliderValue::Single(min),
    };
    let state = rcx.use_state(|_, cx| SliderField::new(cx));
    let window = &mut *rcx.window;
    state.update(rcx.cx, |s, cx| s.sync(field, (min, max, step), value, window, cx));

    // React falls back to the field name; inside a FormControl that repeats the label as a
    // raw identifier, so only a written label shows.
    let label = props.text("label").unwrap_or_default();
    let shown = match value {
        SliderValue::Single(n) => num_text(n as f64),
        SliderValue::Range(a, b) => format!("{} – {}", num_text(a as f64), num_text(b as f64)),
    };
    let theme = rcx.cx.theme();
    let bound = |n: f32| div().text_xs().text_color(theme.muted_foreground).child(num_text(n as f64));
    v_flex()
        .w_full()
        .gap_2()
        .child(
            h_flex().justify_between().gap_3().text_sm().child(div().font_medium().child(label)).child(
                div()
                    .px_2()
                    .py_0p5()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .text_color(theme.foreground)
                    .child(shown),
            ),
        )
        .child(Slider::new(&state.read(rcx.cx).slider).w_full())
        .child(h_flex().justify_between().child(bound(min)).child(bound(max)))
        .into_any_element()
}

// MARK: DatePicker

/// The view state of a `DatePicker`. `mode` streams in after `name`, so the picker is rebuilt
/// when it turns out to be a range.
struct DateField {
    picker: Entity<DatePickerState>,
    range: bool,
    field: Option<Field>,
    /// The runtime's value when the picker last matched it (see `TextField::synced`).
    synced: Option<Date>,
    _events: Subscription,
}

impl DateField {
    fn new(range: bool, window: &mut Window, cx: &mut Context<Self>) -> DateField {
        let picker =
            cx.new(|cx| if range { DatePickerState::range(window, cx) } else { DatePickerState::new(window, cx) });
        let events = cx.subscribe(&picker, |this: &mut DateField, _, event: &DatePickerEvent, cx| {
            let DatePickerEvent::Change(value) = event;
            let date = value.date();
            this.synced = Some(date);
            if let Some(field) = this.field.clone() {
                field.set_and_check(date_value(date), cx);
            }
        });
        DateField { picker, range, field: None, synced: None, _events: events }
    }

    fn sync(&mut self, field: Option<Field>, range: bool, date: Date, window: &mut Window, cx: &mut Context<Self>) {
        if range != self.range {
            *self = DateField::new(range, window, cx);
        }
        self.field = field;
        if Some(date) != self.synced {
            self.synced = Some(date);
            self.picker.update(cx, |p, cx| p.set_date(date, window, cx));
        }
    }
}

/// A picked date as stored in the runtime.
fn date_value(date: Date) -> Value {
    let iso = |d: Option<civil::Date>| d.map_or(Value::Null, |d| Value::Str(d.to_string()));
    match date {
        Date::Single(d) => iso(d),
        Date::Range(a, b) => Value::List(vec![iso(a), iso(b)]),
    }
}

/// A stored date read back; anything that isn't an ISO date reads as none.
fn parse_date(value: &Value, range: bool) -> Date {
    let date = |v: Option<&Value>| v.and_then(Value::as_str).and_then(|s| s.get(..10)?.parse::<civil::Date>().ok());
    match (value, range) {
        (Value::List(items), true) => Date::Range(date(items.first()), date(items.get(1))),
        (Value::List(items), false) => Date::Single(date(items.first())),
        (v, true) => Date::Range(date(Some(v)), None),
        (v, false) => Date::Single(date(Some(v))),
    }
}

fn date_picker(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let field = Field::of(el, "DatePicker", rcx);
    let range = Props::of(el).str("mode") == Some("range");
    let date = parse_date(&current_value(el, rcx.runtime(), rcx.form()), range);
    let state = rcx.use_state(|window, cx| DateField::new(range, window, cx));
    let window = &mut *rcx.window;
    state.update(rcx.cx, |s, cx| s.sync(field, range, date, window, cx));
    let placeholder: SharedString = if range { "Pick a date range".into() } else { "Pick a date".into() };
    DatePicker::new(&state.read(rcx.cx).picker)
        .placeholder(placeholder)
        .number_of_months(if range { 2 } else { 1 })
        .into_any_element()
}

//! `Slider` and `DatePicker`: stateful gpui-component pickers whose value lives in the runtime.
//!
//! A slider's value is a list of numbers (`[40]`, or `[20, 80]` for a range), as in OpenUI. A
//! date is stored as an ISO date, `"2026-12-08"`; a range as a list of two (or `null` until both
//! bounds are picked).

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Size, StyledExt as _,
    calendar::Date,
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
    h_flex,
    input::{Input, InputEvent, InputState},
    searchable_list::SearchableListItem,
    select::{Select, SelectEvent, SelectState},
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SliderVariant {
    Continuous,
    Discrete,
}

#[derive(Clone, PartialEq)]
struct StepOption {
    value: f32,
    label: SharedString,
}

impl SearchableListItem for StepOption {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &SharedString {
        &self.label
    }
}

type StepList = SelectState<Vec<StepOption>>;

/// Formats large numbers compactly (`1k`, `1.5k`, `1m`, `2.5b`), matching React's `formatNumber`.
fn format_compact(n: f64) -> String {
    let abs = n.abs();
    let (divisor, suffix) = if abs >= 1_000_000_000. {
        (1_000_000_000., "b")
    } else if abs >= 1_000_000. {
        (1_000_000., "m")
    } else if abs >= 1_000. {
        (1_000., "k")
    } else {
        return num_text(n);
    };
    let scaled = (n / divisor * 10.).round() / 10.;
    format!("{}{suffix}", num_text(scaled))
}

/// Stepped options from `min..=max` by `step`, capped so pathological bounds stay responsive.
fn discrete_steps(min: f32, max: f32, step: f32) -> Vec<f32> {
    if !step.is_finite() || step <= 0. || max < min {
        return vec![min];
    }
    let count = (((max as f64 - min as f64) / step as f64).floor() as usize).min(500);
    (0..=count).map(|i| (min as f64 + i as f64 * step as f64).min(max as f64) as f32).collect()
}

/// Validates a continuous slider input edit against `(min, max)` and the peer bound (for range).
fn validate_slider_edit(
    parsed: f32,
    is_min_slot: bool,
    current: SliderValue,
    min: f32,
    max: f32,
) -> Result<SliderValue, String> {
    if !parsed.is_finite() {
        return Err("Invalid number".into());
    }
    if parsed < min || parsed > max {
        return Err(format!("Value must be between {} and {}", num_text(min as f64), num_text(max as f64)));
    }
    match current {
        SliderValue::Single(_) => Ok(SliderValue::Single(parsed)),
        SliderValue::Range(a, b) => {
            let (next_a, next_b) = if is_min_slot { (parsed, b) } else { (a, parsed) };
            if next_a >= next_b {
                return Err("Min must be less than max".into());
            }
            Ok(SliderValue::Range(next_a, next_b))
        }
    }
}

fn to_value(v: SliderValue) -> Value {
    let num = |n: f32| Value::Num(n as f64);
    match v {
        SliderValue::Single(n) => Value::List(vec![num(n)]),
        SliderValue::Range(a, b) => Value::List(vec![num(a), num(b)]),
    }
}

/// Validation value for a slider: scalar `Value::Num` for single sliders so `{ numeric: true }`
/// passes, and `[a, b]` for range sliders.
fn slider_validation_value(v: SliderValue) -> Value {
    match v {
        SliderValue::Single(n) => Value::Num(n as f64),
        SliderValue::Range(a, b) => Value::List(vec![Value::Num(a as f64), Value::Num(b as f64)]),
    }
}

/// The view state of a `Slider`: the gpui-component slider, header inputs (continuous) / selects
/// (discrete), and the bounds it was given.
struct SliderField {
    slider: Entity<SliderState>,
    min_input: Entity<InputState>,
    max_input: Entity<InputState>,
    min_select: Entity<StepList>,
    max_select: Entity<StepList>,
    min_options: Vec<StepOption>,
    max_options: Vec<StepOption>,
    min_focused: bool,
    max_focused: bool,
    input_error: Option<SharedString>,
    field: Option<Field>,
    /// (min, max, step) last applied: they can still be streaming.
    bounds: (f32, f32, f32),
    /// The runtime's value when the slider last matched it (see `TextField::synced`).
    synced: Option<SliderValue>,
    _events: Vec<Subscription>,
}

struct SliderSync {
    bounds: (f32, f32, f32),
    value: SliderValue,
    variant: SliderVariant,
    streaming: bool,
}

impl SliderField {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> SliderField {
        let slider = cx.new(|_| SliderState::new());
        let min_input = cx.new(|cx| InputState::new(window, cx));
        let max_input = cx.new(|cx| InputState::new(window, cx));
        let min_select = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let max_select = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));

        let s_ev = cx.subscribe(&slider, |this: &mut SliderField, _, event: &SliderEvent, cx| {
            let Some(field) = this.field.clone() else { return };
            match *event {
                SliderEvent::Change(v) => {
                    this.synced = Some(v);
                    this.input_error = None;
                    field.set(to_value(v), cx);
                }
                SliderEvent::Release(v) => field.check(&slider_validation_value(v), cx),
            }
        });

        let min_in_ev =
            cx.subscribe_in(&min_input, window, |this: &mut SliderField, _, event: &InputEvent, window, cx| {
                this.on_input_event(true, event, window, cx);
            });
        let max_in_ev =
            cx.subscribe_in(&max_input, window, |this: &mut SliderField, _, event: &InputEvent, window, cx| {
                this.on_input_event(false, event, window, cx);
            });
        let min_sel_ev = cx.subscribe_in(
            &min_select,
            window,
            |this: &mut SliderField, _, event: &SelectEvent<Vec<StepOption>>, window, cx| {
                this.on_select_event(true, event, window, cx);
            },
        );
        let max_sel_ev = cx.subscribe_in(
            &max_select,
            window,
            |this: &mut SliderField, _, event: &SelectEvent<Vec<StepOption>>, window, cx| {
                this.on_select_event(false, event, window, cx);
            },
        );

        SliderField {
            slider,
            min_input,
            max_input,
            min_select,
            max_select,
            min_options: Vec::new(),
            max_options: Vec::new(),
            min_focused: false,
            max_focused: false,
            input_error: None,
            field: None,
            bounds: (f32::NAN, f32::NAN, f32::NAN),
            synced: None,
            _events: vec![s_ev, min_in_ev, max_in_ev, min_sel_ev, max_sel_ev],
        }
    }

    fn on_input_event(&mut self, is_min: bool, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Focus => {
                if is_min {
                    self.min_focused = true;
                } else {
                    self.max_focused = true;
                }
            }
            InputEvent::Change => {
                let raw = if is_min { self.min_input.read(cx).value() } else { self.max_input.read(cx).value() };
                let Some(current) = self.synced else { return };
                let (min, max, _) = self.bounds;
                match raw.trim().parse::<f32>() {
                    Ok(parsed) => match validate_slider_edit(parsed, is_min, current, min, max) {
                        Ok(next) => {
                            self.input_error = None;
                            self.synced = Some(next);
                            self.slider.update(cx, |s, cx| s.set_value(next, window, cx));
                            if let Some(field) = self.field.clone() {
                                field.set(to_value(next), cx);
                                field.check(&slider_validation_value(next), cx);
                            }
                        }
                        Err(msg) => {
                            self.input_error = Some(msg.into());
                            cx.notify();
                        }
                    },
                    Err(_) => {
                        self.input_error = Some("Invalid number".into());
                        cx.notify();
                    }
                }
            }
            InputEvent::Blur => {
                if is_min {
                    self.min_focused = false;
                } else {
                    self.max_focused = false;
                }
                self.input_error = None;
                if let Some(v) = self.synced {
                    self.push_inputs(v, window, cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {}
        }
    }

    fn on_select_event(
        &mut self,
        is_min: bool,
        event: &SelectEvent<Vec<StepOption>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(label)) = event else { return };
        let Ok(parsed) = label.parse::<f32>() else { return };
        let Some(current) = self.synced else { return };
        let next = match current {
            SliderValue::Single(_) => SliderValue::Single(parsed),
            SliderValue::Range(a, b) => {
                let (x, y) = if is_min { (parsed, b) } else { (a, parsed) };
                SliderValue::Range(x.min(y), x.max(y))
            }
        };
        self.synced = Some(next);
        self.slider.update(cx, |s, cx| s.set_value(next, window, cx));
        if let Some(field) = self.field.clone() {
            field.set(to_value(next), cx);
            field.check(&slider_validation_value(next), cx);
        }
    }

    fn push_inputs(&self, value: SliderValue, window: &mut Window, cx: &mut App) {
        let (a, b) = match value {
            SliderValue::Single(n) => (n, None),
            SliderValue::Range(a, b) => (a, Some(b)),
        };
        if !self.min_focused {
            let text: SharedString = num_text(a as f64).into();
            if self.min_input.read(cx).value() != text {
                self.min_input.update(cx, |i, cx| i.set_value(text, window, cx));
            }
        }
        if let Some(b) = b
            && !self.max_focused
        {
            let text: SharedString = num_text(b as f64).into();
            if self.max_input.read(cx).value() != text {
                self.max_input.update(cx, |i, cx| i.set_value(text, window, cx));
            }
        }
    }

    fn sync(&mut self, field: Option<Field>, props: SliderSync, window: &mut Window, cx: &mut App) {
        let SliderSync { bounds, value, variant, streaming } = props;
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
        let value_changed = Some(value) != self.synced;
        if value_changed {
            self.synced = Some(value);
            self.slider.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        if streaming {
            return;
        }
        match variant {
            SliderVariant::Continuous => self.push_inputs(value, window, cx),
            SliderVariant::Discrete => {
                let (min, max, step) = bounds;
                let all = discrete_steps(min, max, step);
                let to_opts = |iter: Vec<f32>| -> Vec<StepOption> {
                    iter.into_iter().map(|v| StepOption { value: v, label: num_text(v as f64).into() }).collect()
                };
                match value {
                    SliderValue::Single(cur) => {
                        let opts = to_opts(all);
                        let changed = opts != self.min_options;
                        if changed {
                            self.min_options = opts.clone();
                            self.min_select.update(cx, |s, cx| s.set_items(opts, window, cx));
                        }
                        if changed || value_changed {
                            let sel: SharedString = num_text(cur as f64).into();
                            self.min_select.update(cx, |s, cx| s.set_selected_value(&sel, window, cx));
                        }
                    }
                    SliderValue::Range(a, b) => {
                        let min_opts = to_opts(all.iter().copied().filter(|&o| o < b).collect());
                        let max_opts = to_opts(all.iter().copied().filter(|&o| o > a).collect());
                        let min_changed = min_opts != self.min_options;
                        if min_changed {
                            self.min_options = min_opts.clone();
                            self.min_select.update(cx, |s, cx| s.set_items(min_opts, window, cx));
                        }
                        if min_changed || value_changed {
                            let sel: SharedString = num_text(a as f64).into();
                            self.min_select.update(cx, |s, cx| s.set_selected_value(&sel, window, cx));
                        }
                        let max_changed = max_opts != self.max_options;
                        if max_changed {
                            self.max_options = max_opts.clone();
                            self.max_select.update(cx, |s, cx| s.set_items(max_opts, window, cx));
                        }
                        if max_changed || value_changed {
                            let sel: SharedString = num_text(b as f64).into();
                            self.max_select.update(cx, |s, cx| s.set_selected_value(&sel, window, cx));
                        }
                    }
                }
            }
        }
    }
}

fn slider(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let field = Field::of(el, "Slider", rcx);
    let variant =
        if props.str("variant") == Some("discrete") { SliderVariant::Discrete } else { SliderVariant::Continuous };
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
    if let Some(field) = &field {
        field.validate(&slider_validation_value(value), rcx);
    }
    let has_explicit_default =
        props.get("defaultValue").is_some() || props.get("value").is_some_and(|v| !matches!(v, Value::Bind(_)));
    if let Some(field) = &field
        && has_explicit_default
    {
        field.hydrate(to_value(value), rcx);
    }
    let streaming = rcx.streaming();
    let state = rcx.use_state(SliderField::new);
    let window = &mut *rcx.window;
    state.update(rcx.cx, |s, cx| {
        s.sync(field, SliderSync { bounds: (min, max, step), value, variant, streaming }, window, cx)
    });

    let slider_state = state.read(rcx.cx);
    let slider_ent = slider_state.slider.clone();
    let min_input = slider_state.min_input.clone();
    let max_input = slider_state.max_input.clone();
    let min_select = slider_state.min_select.clone();
    let max_select = slider_state.max_select.clone();
    let input_error = slider_state.input_error.clone();

    // React falls back to the field name; inside a FormControl that repeats the label as a
    // raw identifier, so only a written label shows.
    let label = props.text("label").unwrap_or_default();
    let theme = rcx.cx.theme();
    let is_range = matches!(value, SliderValue::Range(_, _));

    let header_control: AnyElement = if streaming {
        let shown = match value {
            SliderValue::Single(n) => format_compact(n as f64),
            SliderValue::Range(a, b) => format!("{} – {}", format_compact(a as f64), format_compact(b as f64)),
        };
        div()
            .px_2()
            .py_0p5()
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .text_color(theme.foreground)
            .child(shown)
            .into_any_element()
    } else {
        match variant {
            SliderVariant::Continuous => {
                let sep = div().w(px(8.)).h(px(1.)).bg(theme.muted_foreground.opacity(0.5));
                let inputs = if is_range {
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().w(px(72.)).child(Input::new(&min_input).small()))
                        .child(sep)
                        .child(div().w(px(72.)).child(Input::new(&max_input).small()))
                        .into_any_element()
                } else {
                    div().w(px(76.)).child(Input::new(&min_input).small()).into_any_element()
                };
                v_flex()
                    .items_end()
                    .gap_1()
                    .child(inputs)
                    .children(input_error.map(|err| {
                        h_flex()
                            .gap_1()
                            .text_xs()
                            .text_color(theme.danger)
                            .child(Icon::new(IconName::CircleAlert).size(px(12.)))
                            .child(err)
                    }))
                    .into_any_element()
            }
            SliderVariant::Discrete => {
                let sep = div().w(px(8.)).h(px(1.)).bg(theme.muted_foreground.opacity(0.5));
                if is_range {
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().min_w(px(76.)).child(Select::new(&min_select).with_size(Size::Small)))
                        .child(sep)
                        .child(div().min_w(px(76.)).child(Select::new(&max_select).with_size(Size::Small)))
                        .into_any_element()
                } else {
                    div().min_w(px(84.)).child(Select::new(&min_select).with_size(Size::Small)).into_any_element()
                }
            }
        }
    };

    let tick_dots = (variant == SliderVariant::Discrete && !streaming && max > min).then(|| {
        let steps = discrete_steps(min, max, step);
        (steps.len() >= 2 && steps.len() <= 101).then(|| {
            let primary = theme.primary;
            let inactive = theme.muted_foreground.opacity(0.35);
            div().w_full().px(px(7.)).child(div().relative().w_full().h(px(6.)).children(steps.into_iter().map(|v| {
                let pos = ((v - min) / (max - min)).clamp(0., 1.);
                let active = match value {
                    SliderValue::Single(cur) => v <= cur + step * 0.01,
                    SliderValue::Range(a, b) => v >= a - step * 0.01 && v <= b + step * 0.01,
                };
                div().absolute().top(px(1.)).left(relative(pos)).ml(px(-2.)).size(px(4.)).rounded_full().bg(if active {
                    primary
                } else {
                    inactive
                })
            })))
        })
    });

    let bound = |n: f32| div().text_xs().text_color(theme.muted_foreground).child(format_compact(n as f64));
    v_flex()
        .w_full()
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_3()
                .text_sm()
                .child(div().font_medium().child(label))
                .child(header_control),
        )
        .child(
            v_flex()
                .w_full()
                .gap_0p5()
                .child(Slider::new(&slider_ent).w_full().when(streaming, |s| s.disabled(true)))
                .children(tick_dots.flatten()),
        )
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
        let picker = cx.new(|cx| {
            let state = if range { DatePickerState::range(window, cx) } else { DatePickerState::new(window, cx) };
            state.date_format(super::DATE_DISPLAY)
        });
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

/// A picked date as stored in the runtime. In range mode, an incomplete or cleared range writes
/// `Value::Null` so `{ required: true }` fails until both bounds are chosen.
fn date_value(date: Date) -> Value {
    match date {
        Date::Single(d) => d.map_or(Value::Null, |d| Value::Str(d.to_string())),
        Date::Range(Some(a), Some(b)) => Value::List(vec![Value::Str(a.to_string()), Value::Str(b.to_string())]),
        Date::Range(_, _) => Value::Null,
    }
}

/// A stored date read back; accepts both `[from, to]` lists and `{ from, to }` maps (React's
/// `DateRange` object shape). Anything that isn't an ISO date reads as none.
fn parse_date(value: &Value, range: bool) -> Date {
    let date = |v: Option<&Value>| v.and_then(Value::as_str).and_then(|s| s.get(..10)?.parse::<civil::Date>().ok());
    match (value, range) {
        (Value::List(items), true) => Date::Range(date(items.first()), date(items.get(1))),
        (Value::List(items), false) => Date::Single(date(items.first())),
        (Value::Map(m), true) => Date::Range(date(m.get("from")), date(m.get("to"))),
        (Value::Map(m), false) => Date::Single(date(m.get("from"))),
        (v, true) => Date::Range(date(Some(v)), None),
        (v, false) => Date::Single(date(Some(v))),
    }
}

fn date_picker(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let field = Field::of(el, "DatePicker", rcx);
    let range = Props::of(el).str("mode") == Some("range");
    let date = parse_date(&current_value(el, rcx.runtime(), rcx.form()), range);
    if let Some(field) = &field {
        // A half-picked range, stored or restored as `[from, null]`, holds no value.
        let value = date_value(date);
        field.validate(&value, rcx);
        if !value.is_null() {
            field.hydrate(value, rcx);
        }
    }
    let state = rcx.use_state(|window, cx| DateField::new(range, window, cx));
    let window = &mut *rcx.window;
    state.update(rcx.cx, |s, cx| s.sync(field, range, date, window, cx));
    let placeholder: SharedString = if range { "Select a range".into() } else { "Select a date".into() };
    DatePicker::new(&state.read(rcx.cx).picker)
        .placeholder(placeholder)
        .number_of_months(if range { 2 } else { 1 })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use openui_gpui_lang::{Map, rules};

    use super::*;
    use crate::{OpenUiView, Reply};

    #[test]
    fn date_picker_range_required_and_map_parsing() {
        let d1 = civil::date(2026, 12, 8);
        let d2 = civil::date(2026, 12, 15);
        assert_eq!(date_value(Date::Range(None, None)), Value::Null);
        assert_eq!(date_value(Date::Range(Some(d1), None)), Value::Null);
        assert_eq!(date_value(Date::Range(None, Some(d2))), Value::Null);
        assert_eq!(
            date_value(Date::Range(Some(d1), Some(d2))),
            Value::List(vec![Value::Str("2026-12-08".into()), Value::Str("2026-12-15".into())])
        );

        let required = rules::parse(&Value::Map(Map::from_iter([("required".into(), Value::Bool(true))])));
        assert!(rules::check(&date_value(Date::Range(Some(d1), None)), &required).is_some());
        assert!(rules::check(&date_value(Date::Range(Some(d1), Some(d2))), &required).is_none());

        let map_val = Value::Map(Map::from_iter([
            ("from".into(), Value::Str("2026-12-08".into())),
            ("to".into(), Value::Str("2026-12-15".into())),
        ]));
        assert_eq!(parse_date(&map_val, true), Date::Range(Some(d1), Some(d2)));
        assert_eq!(parse_date(&map_val, false), Date::Single(Some(d1)));

        let list_val = Value::List(vec![Value::Str("2026-12-08".into()), Value::Str("2026-12-15".into())]);
        assert_eq!(parse_date(&list_val, true), Date::Range(Some(d1), Some(d2)));
    }

    #[test]
    fn slider_numeric_validation_and_helpers() {
        let numeric = rules::parse(&Value::Map(Map::from_iter([("numeric".into(), Value::Bool(true))])));
        assert!(rules::check(&slider_validation_value(SliderValue::Single(42.)), &numeric).is_none());

        assert_eq!(validate_slider_edit(50., true, SliderValue::Single(10.), 0., 100.), Ok(SliderValue::Single(50.)));
        assert!(validate_slider_edit(150., true, SliderValue::Single(10.), 0., 100.).is_err());
        assert!(validate_slider_edit(80., true, SliderValue::Range(20., 80.), 0., 100.).is_err());
        assert_eq!(
            validate_slider_edit(30., true, SliderValue::Range(20., 80.), 0., 100.),
            Ok(SliderValue::Range(30., 80.))
        );

        assert_eq!(format_compact(500.), "500");
        assert_eq!(format_compact(1000.), "1k");
        assert_eq!(format_compact(1500.), "1.5k");
        assert_eq!(format_compact(1_000_000.), "1m");
        assert_eq!(discrete_steps(0., 100., 25.), vec![0., 25., 50., 75., 100.]);
    }

    #[gpui::test]
    fn sliders_draw_and_hold_their_default_values(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let src = r#"root = Form("s", Buttons([Button("Go")]), [
  FormControl("Budget", Slider("budget", "continuous", 0, 10000, 500, [2500], "Budget")),
  FormControl("Range", Slider("range", "continuous", 0, 100, 5, [20, 80], "Range")),
  FormControl("Tier", Slider("tier", "discrete", 0, 100, 25, [50], "Tier")),
  FormControl("Band", Slider("band", "discrete", 0, 100, 25, [25, 75], "Band"))
])"#;
        let window = cx.add_window(|_, cx| {
            let mut v = OpenUiView::new(cx);
            v.set_source(src, Reply::Ended, cx);
            v
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .unwrap();
        cx.run_until_parked();
        let field = |name: &str| cx.read(|cx| window.read(cx).unwrap().runtime().field(Some("s"), name));
        let nums = |ns: &[f64]| Value::List(ns.iter().map(|n| Value::Num(*n)).collect());
        assert_eq!(field("range"), nums(&[20., 80.]));
        assert_eq!(field("band"), nums(&[25., 75.]));
        assert_eq!(field("tier"), nums(&[50.]));
    }
}

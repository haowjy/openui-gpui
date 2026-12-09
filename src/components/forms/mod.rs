//! Forms and inputs: `Form`, `FormControl`, `Label`, and the controls a `FormControl` holds
//! (text in `text.rs`, choices in `choice.rs`, `Slider` and `DatePicker` in `range.rs`).
//!
//! Values live in the runtime, never in the widget: a control bound to `$name` reads and writes
//! that state variable, any other reads and writes field `name` of its form
//! (`Runtime::field` / `set_field`). The runtime keeps what the person entered over later
//! chunks; widgets only hold view state (cursor, focus, an open popup) and follow the runtime.
//! A control stays usable while the reply streams, so a person can start filling a form before
//! it has finished arriving.
//!
//! Validation follows OpenUI's React renderer: a text field checks its `rules` when it loses
//! focus and clears its error while being edited, a choice checks on change, and a primary
//! button in a form checks every field before it submits. Errors show under the field, in its
//! `FormControl`.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, Entity, IntoElement as _, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, Icon, IconName, StyledExt as _, h_flex, v_flex};
use openui_gpui_lang::rules::{self, Rule};
use openui_gpui_lang::runtime::Runtime;
use openui_gpui_lang::{Element, Map, Plan, Step, Value, js};

use crate::render::{FormScope, Props, Registry, RenderCx, RuntimeHandle, placeholder};

mod choice;
mod range;
mod text;

pub(crate) use text::Passwords;

pub(crate) fn register(registry: &mut Registry) {
    registry.register("Form", form).register("FormControl", form_control).register("Label", label);
    text::register(registry);
    choice::register(registry);
    range::register(registry);
}

/// The controls that report a value under their `name`.
const CONTROLS: &[&str] = &[
    "Input",
    "TextArea",
    "Select",
    "DatePicker",
    "Slider",
    "CheckBoxGroup",
    "RadioGroup",
    "SwitchGroup",
    "Chips",
    "OptionCards",
];

/// A form's validation errors. `shown` are the errors its fields display; `invalid` is what a
/// full check of the current values finds, refreshed while the form renders, which a submit
/// copies into `shown`.
#[derive(Default)]
pub(crate) struct FormValidation {
    shown: HashMap<SharedString, SharedString>,
    invalid: HashMap<SharedString, SharedString>,
}

impl FormValidation {
    fn error(&self, field: &str) -> Option<SharedString> {
        self.shown.get(field).cloned()
    }

    /// Shows the error of every invalid field; true when there are none.
    fn check_all(&mut self) -> bool {
        self.shown = self.invalid.clone();
        self.shown.is_empty()
    }
}

/// Whether a click on a button with this `variant` and `plan` in a form must pass validation
/// first. As in OpenUI's React renderer: primary buttons whose action reaches out (to the
/// assistant, a mutation, a library action), or that have no action and send their label.
pub(crate) fn submits(variant: Option<&str>, plan: Option<&Plan>) -> bool {
    variant.unwrap_or("primary") == "primary"
        && plan.is_none_or(|plan| {
            plan.steps.iter().any(|step| {
                matches!(step, Step::ToAssistant { .. } | Step::Custom { .. } | Step::Run { mutation: true, .. })
            })
        })
}

/// Shows the form's errors; true when the form is valid and may submit.
pub(crate) fn check_form(validation: &Entity<FormValidation>, cx: &mut App) -> bool {
    validation.update(cx, |v, cx| {
        let valid = v.check_all();
        cx.notify();
        valid
    })
}

fn form(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let name: SharedString = props.text("name").unwrap_or_default();
    let validation = rcx.use_state(|_, _| FormValidation::default());
    if !rcx.streaming() {
        // Buttons are disabled while the reply streams, so only a finished form submits.
        let invalid = invalid_fields(el, rcx.runtime(), &name);
        validation.update(rcx.cx, |v, _| v.invalid = invalid);
    }
    let scope = FormScope { name, validation };
    let (fields, buttons) = rcx.with_form(scope, |rcx| (rcx.children(el, "fields"), rcx.child(el, "buttons")));
    v_flex().w_full().gap_4().children(fields).children(buttons).into_any_element()
}

/// Every control in form `form` whose current value breaks its rules, with the error.
fn invalid_fields(form: &Element, runtime: &Runtime, name: &str) -> HashMap<SharedString, SharedString> {
    let mut out = HashMap::new();
    let mut stack: Vec<&Value> = form.props.values().collect();
    while let Some(value) = stack.pop() {
        match value {
            Value::List(items) => stack.extend(items),
            // Forms don't nest; a nested one checks its own fields.
            Value::Element(el) if el.name == "Form" => {}
            Value::Element(el) => {
                if CONTROLS.contains(&el.name.as_str())
                    && let Some(field) = Props::of(el).text("name")
                {
                    let rules = rules_of(el);
                    if let Some(error) = rules::check(&current_value(el, runtime, Some(name)), &rules) {
                        out.insert(field, error.into());
                    }
                }
                stack.extend(el.props.values());
            }
            _ => {}
        }
    }
    out
}

fn rules_of(el: &Element) -> Vec<Rule> {
    Props::of(el).get("rules").map(rules::parse).unwrap_or_default()
}

/// What control `el` shows: the person's value from the runtime (its `$binding`, or its form
/// field), else the value or default the reply wrote. Validation checks the same value.
fn current_value(el: &Element, runtime: &Runtime, form: Option<&str>) -> Value {
    let props = Props::of(el);
    let stored = match props.binding("value") {
        Some(var) => runtime.store().get(var).cloned().unwrap_or(Value::Null),
        None => props.text("name").map_or(Value::Null, |name| runtime.field(form, &name)),
    };
    let written = || props.get("value").filter(|v| !matches!(v, Value::Bind(_))).cloned();
    match el.name.as_str() {
        "CheckBoxGroup" | "SwitchGroup" => toggles(el, &stored),
        "Chips" | "OptionCards" => {
            let multiple =
                props.str("type").unwrap_or(if el.name == "Chips" { "multiple" } else { "single" }) == "multiple";
            let selection = match stored {
                Value::Null => props.get("defaultValue").cloned().unwrap_or(Value::Null),
                v => v,
            };
            normalize_selection(selection, multiple)
        }
        _ if !stored.is_null() => stored,
        "RadioGroup" => props.get("defaultValue").cloned().unwrap_or(Value::Null),
        "Slider" => written().or_else(|| props.get("defaultValue").cloned()).unwrap_or(Value::Null),
        _ => written().unwrap_or(Value::Null),
    }
}

/// A `CheckBoxGroup` or `SwitchGroup` value: item name → on, from what was stored, else each
/// item's `defaultChecked`.
fn toggles(el: &Element, stored: &Value) -> Value {
    let stored = match stored {
        Value::Map(m) => Some(m),
        _ => None,
    };
    let mut out = Map::new();
    for item in Props::of(el).elements("items") {
        let item = Props::of(item);
        let Some(name) = item.str("name") else { continue };
        let on = match stored.and_then(|m| m.get(name)) {
            Some(Value::Bool(on)) => *on,
            _ => item.bool("defaultChecked").unwrap_or(false),
        };
        out.insert(name.to_string(), Value::Bool(on));
    }
    Value::Map(out)
}

/// A `Chips`/`OptionCards` selection as stored: one value (or null) for `single`, a list of
/// values for `multiple`, whichever shape the reply wrote.
fn normalize_selection(value: Value, multiple: bool) -> Value {
    let values: Vec<Value> = match value {
        Value::List(items) => items.into_iter().filter(|v| v.as_str().is_some_and(|s| !s.is_empty())).collect(),
        Value::Str(s) if !s.is_empty() => vec![Value::Str(s)],
        _ => Vec::new(),
    };
    if multiple { Value::List(values) } else { values.into_iter().next().unwrap_or(Value::Null) }
}

/// A control's link to the runtime: where its value lives, and the form validation it reports
/// to. Cheap to clone into event handlers.
#[derive(Clone)]
struct Field {
    component: &'static str,
    name: SharedString,
    form: Option<SharedString>,
    binding: Option<SharedString>,
    rules: Vec<Rule>,
    handle: RuntimeHandle,
    validation: Option<Entity<FormValidation>>,
}

impl Field {
    /// `None` until the control's `name` has streamed in.
    fn of(el: &Element, component: &'static str, rcx: &RenderCx) -> Option<Field> {
        let props = Props::of(el);
        Some(Field {
            component,
            name: props.text("name")?,
            form: rcx.form().map(SharedString::from),
            binding: props.binding("value").map(SharedString::from),
            rules: rules_of(el),
            handle: rcx.handle(),
            validation: rcx.form_validation().cloned(),
        })
    }

    /// Stores `value`: in the `$binding`, else in the form field.
    fn set(&self, value: Value, cx: &mut App) {
        match &self.binding {
            Some(var) => self.handle.write(var, value, cx),
            None => self.handle.set_field(self.form.as_deref(), self.component, &self.name, value, cx),
        }
    }

    /// Stores `value` and shows or clears its error at once (choices, which have no blur).
    fn set_and_check(&self, value: Value, cx: &mut App) {
        self.check(&value, cx);
        self.set(value, cx);
    }

    /// Shows `value`'s error, or clears it when it passes.
    fn check(&self, value: &Value, cx: &mut App) {
        if self.rules.is_empty() {
            return;
        }
        let error = rules::check(value, &self.rules).map(SharedString::from);
        self.show_error(error, cx);
    }

    fn clear_error(&self, cx: &mut App) {
        self.show_error(None, cx);
    }

    fn show_error(&self, error: Option<SharedString>, cx: &mut App) {
        let Some(validation) = &self.validation else { return };
        validation.update(cx, |v, cx| {
            let changed = match error {
                Some(error) => v.shown.insert(self.name.clone(), error.clone()) != Some(error),
                None => v.shown.remove(&self.name).is_some(),
            };
            if changed {
                cx.notify();
            }
        });
    }
}

fn form_control(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let input = props.element("input");
    let field = input.and_then(|i| Props::of(i).text("name"));
    let required = input.is_some_and(|i| rules_of(i).iter().any(|r| r.kind == "required"));
    let error = field.zip(rcx.form_validation()).and_then(|(f, v)| v.read(rcx.cx).error(&f));
    let label = props.text("label").map(|text| label_text(text, required, rcx.cx));
    let control = rcx.child(el, "input").unwrap_or_else(|| {
        if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() }
    });
    let theme = rcx.cx.theme();
    let note = match (error, props.text("hint")) {
        (Some(error), _) => Some(
            h_flex()
                .gap_1p5()
                .text_sm()
                .text_color(theme.danger)
                .child(Icon::new(IconName::CircleAlert).size(px(14.)))
                .child(error),
        ),
        (None, Some(hint)) => Some(h_flex().text_sm().text_color(theme.muted_foreground).child(hint)),
        (None, None) => None,
    };
    v_flex().w_full().gap_2().children(label).child(control).children(note).into_any_element()
}

fn label(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let Some(text) = Props::of(el).text("text") else {
        return if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() };
    };
    label_text(text, false, rcx.cx).into_any_element()
}

/// A field label, with an asterisk when the field is required.
fn label_text(text: SharedString, required: bool, cx: &App) -> gpui::Div {
    div()
        .text_sm()
        .font_medium()
        .text_color(cx.theme().foreground)
        .child(text)
        .when(required, |d| d.child(div().ml(px(2.)).text_color(cx.theme().danger).child("*")))
        .flex()
}

/// A number prop as it appears in a value (`3` rather than `3.0`).
fn num_text(n: f64) -> String {
    js::number_to_string(n)
}

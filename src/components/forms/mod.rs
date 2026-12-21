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
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, Icon, IconName, StyledExt as _, h_flex, v_flex};
use openui_gpui_lang::rules::{self, Rule};
use openui_gpui_lang::runtime::Runtime;
use openui_gpui_lang::{Binding, Element, Map, Plan, Step, Value, js};

use crate::render::{FormScope, Props, Registry, RenderCx, RuntimeHandle, placeholder};

mod choice;
mod range;
mod text;

pub(crate) use choice::{Choice, ChoiceList};
pub(crate) use text::Passwords;

/// How a picked date reads (`Jan 5, 2025`), as OpenUI's React date picker shows it.
pub(crate) const DATE_DISPLAY: &str = "%b %-d, %Y";

pub(crate) fn register(registry: &mut Registry) {
    registry.register("Form", form).register("FormControl", form_control).register("Label", label);
    text::register(registry);
    choice::register(registry);
    range::register(registry);
}

/// A form's validation errors. `shown` are the errors its fields display; `invalid` is what the
/// controls drawn this frame found wrong with their current values, which a submit copies into
/// `shown`. A control hidden in a closed tab or accordion isn't drawn, so it never blocks a
/// submit, as in OpenUI's React renderer.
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

/// The form a `Form` element scopes: its name, `None` (page level) when empty.
pub(crate) fn form_name(form: &Element) -> Option<SharedString> {
    Props::of(form).text("name").filter(|s| !s.is_empty())
}

fn form(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let validation = rcx.use_state(|_, _| FormValidation::default());
    // Every control this render draws records its own error (`Field::validate`).
    validation.update(rcx.cx, |v, _| v.invalid.clear());
    let scope = FormScope { name: form_name(el), validation };
    let (fields, buttons) = rcx.with_form(scope, |rcx| (rcx.children(el, "fields"), rcx.child(el, "buttons")));
    v_flex().w_full().gap_4().children(fields).children(buttons).into_any_element()
}

fn rules_of(el: &Element) -> Vec<Rule> {
    Props::of(el).get("rules").map(rules::parse).unwrap_or_default()
}

/// What control `el` shows: the person's value from the runtime (its `$binding`, or its form
/// field), else the value or default the reply wrote. Validation checks the same value.
fn current_value(el: &Element, runtime: &Runtime, form: Option<&str>) -> Value {
    let props = Props::of(el);
    let stored = match props.binding("value") {
        Some(b) => runtime.store().get(&b.target).cloned().unwrap_or(Value::Null),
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
    binding: Option<Arc<Binding>>,
    rules: Vec<Rule>,
    handle: RuntimeHandle,
    validation: Option<Entity<FormValidation>>,
}

impl Field {
    /// `None` until the control's `name` has streamed in.
    fn of(el: &Element, component: &'static str, rcx: &mut RenderCx) -> Option<Field> {
        let props = Props::of(el);
        Some(Field {
            component,
            name: props.text("name")?,
            form: rcx.form().map(SharedString::from),
            binding: Props::of(el).binding("value").cloned(),
            rules: rules_of(el),
            handle: rcx.handle(),
            validation: rcx.form_validation().cloned(),
        })
    }

    /// Records whether `value`, what the control holds in the shape its rules check, passes,
    /// for a submit to show. Called by every control as it draws.
    fn validate(&self, value: &Value, rcx: &mut RenderCx) {
        let Some(validation) = &self.validation else { return };
        if let Some(error) = rules::check(value, &self.rules) {
            validation.update(rcx.cx, |v, _| {
                v.invalid.insert(self.name.clone(), error.into());
            });
        }
    }

    /// Stores `value`: through the `$binding` (supporting `$var = expr($value)` transforms), else
    /// in the form field.
    fn set(&self, value: Value, cx: &mut App) {
        match &self.binding {
            Some(binding) => self.handle.write_binding(binding, value, cx),
            None => self.handle.set_field(self.form.as_deref(), self.component, &self.name, value, cx),
        }
    }

    /// Hydrates an untouched default value into the runtime once streaming finishes.
    fn hydrate(&self, value: Value, rcx: &mut RenderCx) {
        if rcx.streaming() || self.binding.is_some() || value.is_null() {
            return;
        }
        if rcx.runtime().field(self.form.as_deref(), &self.name).is_null() {
            self.handle.hydrate_default(self.form.as_deref(), self.component, &self.name, value, rcx.cx);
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
    let (control, target) = rcx.with_label_target(|rcx| rcx.child(el, "input"));
    let control = control.unwrap_or_else(|| {
        if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() }
    });
    let label = props.text("label").map(|text| {
        let label = label_text(text, required, rcx.cx);
        match target {
            Some(focus) => {
                label.id(rcx.id("label")).on_click(move |_, window, cx| focus(window, cx)).into_any_element()
            }
            None => label.into_any_element(),
        }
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{AppContext as _, TestAppContext};

    use super::*;
    use crate::{OpenUiView, Reply};

    #[gpui::test]
    fn default_values_hydrate_into_form_state_pristinely(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let state_changes = Rc::new(RefCell::new(0usize));
        let sc = state_changes.clone();

        let src = r#"root = Form("prefs", Buttons([Button("Save")]), [
  FormControl("Plan", RadioGroup("plan", [RadioItem("Basic", "", "basic"), RadioItem("Pro", "", "pro")], "pro")),
  FormControl("Tags", Chips("tags", "multiple", [ChipItem("rust", "Rust"), ChipItem("ui", "UI")], null, ["rust"])),
  FormControl("Alerts", SwitchGroup("alerts", [SwitchItem("Email", "", "email", true), SwitchItem("SMS", "", "sms", false)])),
  FormControl("Volume", Slider("vol", "continuous", 0, 100, 10, [40], "Volume")),
  FormControl("City", Input("city", "City", "text", null, "Lisbon"))
])"#;

        let window = cx.add_window(|_, cx| {
            let mut v = OpenUiView::new(cx).on_state_change(move |_, _| *sc.borrow_mut() += 1);
            v.set_source(src, Reply::Ended, cx);
            v
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .unwrap();
        cx.run_until_parked();

        // Untouched defaults must not falsely trigger on_state_change.
        assert_eq!(*state_changes.borrow(), 0);

        // Verify hydrated fields are present in runtime state.
        let root = window.read_with(cx, |v, _| v.runtime().store().snapshot()).unwrap();
        let Value::Map(prefs) = root.get("prefs").expect("prefs form hydrated") else { panic!("expected prefs map") };
        assert!(prefs.contains_key("plan"), "RadioGroup default should hydrate");
        assert!(prefs.contains_key("tags"), "Chips default should hydrate");
        assert!(prefs.contains_key("alerts"), "SwitchGroup default should hydrate");
        assert!(prefs.contains_key("vol"), "Slider default should hydrate");
        assert!(prefs.contains_key("city"), "Input default should hydrate");
    }
}

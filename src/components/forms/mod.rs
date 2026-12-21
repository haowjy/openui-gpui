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

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, IntoElement as _, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, Icon, IconName, StyledExt as _, h_flex, v_flex};
use openui_gpui_lang::rules::{self, Rule};
use openui_gpui_lang::runtime::Runtime;
use openui_gpui_lang::{Binding, Element, Map, Plan, Step, Value, js};

use crate::render::{FormScope, Props, Registry, RenderCx, RuntimeHandle, placeholder};

mod choice;
mod range;
mod text;

pub(crate) use text::Passwords;

/// How a picked date reads (`Jan 5, 2025`), as OpenUI's React date picker shows it.
pub(crate) const DATE_DISPLAY: &str = "%b %-d, %Y";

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
/// full check of the current mounted values finds, refreshed while the form renders, which a
/// submit copies into `shown`. `mounted` tracks the controls rendered in the current pass so
/// fields hidden in inactive tabs or collapsed accordions are skipped.
#[derive(Default)]
pub(crate) struct FormValidation {
    shown: HashMap<SharedString, SharedString>,
    invalid: HashMap<SharedString, SharedString>,
    mounted: HashSet<SharedString>,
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

/// The enclosing form's name, treating an empty `Form.name` as top-level (`None`).
fn form_name<'a>(rcx: &'a RenderCx) -> Option<&'a str> {
    rcx.form().filter(|s| !s.is_empty())
}

fn form(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let name: SharedString = props.text("name").unwrap_or_default();
    let validation = rcx.use_state(|_, _| FormValidation::default());
    validation.update(rcx.cx, |v, _| v.mounted.clear());
    let scope = FormScope { name: name.clone(), validation: validation.clone() };
    let (fields, buttons) = rcx.with_form(scope, |rcx| (rcx.children(el, "fields"), rcx.child(el, "buttons")));
    if !rcx.streaming() {
        // Buttons are disabled while the reply streams, so only a finished form submits.
        let form_opt = (!name.is_empty()).then_some(name.as_ref());
        let mounted = validation.read(rcx.cx).mounted.clone();
        let invalid = invalid_fields(el, rcx.runtime(), form_opt, &mounted);
        validation.update(rcx.cx, |v, _| v.invalid = invalid);
    }
    v_flex().w_full().gap_4().children(fields).children(buttons).into_any_element()
}

/// Every mounted control in form `form` whose current value breaks its rules, with the error.
fn invalid_fields(
    form: &Element,
    runtime: &Runtime,
    name: Option<&str>,
    mounted: &HashSet<SharedString>,
) -> HashMap<SharedString, SharedString> {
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
                    && mounted.contains(&field)
                {
                    let rules = rules_of(el);
                    let value = validation_value(el, current_value(el, runtime, name));
                    if let Some(error) = rules::check(&value, &rules) {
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

/// Normalizes a control's stored value for rule checking: a single-value `Slider` stores `[n]`
/// in the runtime, but validates as the scalar `n` so `{ numeric: true }` passes.
fn validation_value(el: &Element, value: Value) -> Value {
    if el.name == "Slider"
        && let Value::List(mut items) = value
    {
        return if items.len() == 1 { items.swap_remove(0) } else { Value::List(items) };
    }
    value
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
    /// `None` until the control's `name` has streamed in. Records the control as mounted in its
    /// enclosing form's validation pass.
    fn of(el: &Element, component: &'static str, rcx: &mut RenderCx) -> Option<Field> {
        let props = Props::of(el);
        let name = props.text("name")?;
        let validation = rcx.form_validation().cloned();
        if let Some(v) = &validation {
            v.update(rcx.cx, |v, _| {
                v.mounted.insert(name.clone());
            });
        }
        Some(Field {
            component,
            name,
            form: form_name(rcx).map(SharedString::from),
            binding: Props::of(el).binding("value").cloned(),
            rules: rules_of(el),
            handle: rcx.handle(),
            validation,
        })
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
        let state = window.read_with(cx, |v, _| v.state_snapshot()).unwrap();
        let Value::Map(root) = state else { panic!("expected map state") };
        let Value::Map(prefs) = root.get("prefs").expect("prefs form hydrated") else { panic!("expected prefs map") };
        assert!(prefs.contains_key("plan"), "RadioGroup default should hydrate");
        assert!(prefs.contains_key("tags"), "Chips default should hydrate");
        assert!(prefs.contains_key("alerts"), "SwitchGroup default should hydrate");
        assert!(prefs.contains_key("vol"), "Slider default should hydrate");
        assert!(prefs.contains_key("city"), "Input default should hydrate");
    }

    #[gpui::test]
    fn form_skips_inactive_tab_fields_during_validation(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let src = r#"root = Form("wizard", Buttons([Button("Submit")]), [
  Tabs([
    TabItem("step1", "Step 1", [
      FormControl("Name", Input("name", "Name", "text", {required: true}, "Ada"))
    ]),
    TabItem("step2", "Step 2", [
      FormControl("Secret", Input("secret", "Secret", "text", {required: true}))
    ])
  ])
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

        // Check directly via invalid_fields with only "name" mounted: "secret" in inactive tab is skipped.
        window
            .read_with(cx, |v, _| {
                let tree = v.runtime().tree().0.expect("tree");
                let mut mounted = HashSet::new();
                mounted.insert(SharedString::from("name"));
                let invalid = invalid_fields(&tree, v.runtime(), Some("wizard"), &mounted);
                assert!(invalid.is_empty(), "inactive tab field should not block validation: {invalid:?}");

                // When "secret" IS mounted, it fails required validation.
                mounted.insert(SharedString::from("secret"));
                let invalid = invalid_fields(&tree, v.runtime(), Some("wizard"), &mounted);
                assert!(invalid.contains_key("secret"));
            })
            .unwrap();
    }
}

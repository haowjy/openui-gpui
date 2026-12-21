//! Choices: `Select`, `CheckBoxGroup`, `RadioGroup`, `SwitchGroup`, `Chips`, `OptionCards`.
//! Their items (`SelectItem`, `CheckBoxItem`, …) are drawn by the group and draw nothing alone,
//! as in OpenUI's React renderer.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{
    ActiveTheme as _, Sizable as _, Size, StyledExt as _,
    checkbox::Checkbox,
    h_flex,
    radio::{Radio, RadioGroup},
    searchable_list::SearchableListItem,
    select::{Select, SelectEvent, SelectState},
    switch::Switch,
    v_flex,
};
use openui_gpui_lang::{Element, Map, Value, js};

use super::{Field, current_value};
use crate::components::icon::icon_of;
use crate::components::markdown;
use crate::render::{Props, Registry, RenderCx};

pub(super) fn register(registry: &mut Registry) {
    registry
        .register("Select", select)
        .register("CheckBoxGroup", check_box_group)
        .register("RadioGroup", radio_group)
        .register("SwitchGroup", switch_group)
        .register("Chips", chips)
        .register("OptionCards", option_cards);
    for item in ["SelectItem", "CheckBoxItem", "RadioItem", "SwitchItem", "ChipItem", "OptionCard"] {
        registry.register(item, |_, _| gpui::Empty.into_any_element());
    }
}

/// A muted secondary line under an option's label.
fn description(text: SharedString, cx: &App) -> gpui::Div {
    div().text_sm().text_color(cx.theme().muted_foreground).child(text)
}

// MARK: Select

/// One `SelectItem` in the dropdown.
#[derive(Clone, PartialEq)]
struct Choice {
    value: SharedString,
    label: SharedString,
}

impl SearchableListItem for Choice {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &SharedString {
        &self.value
    }
}

type ChoiceList = SelectState<Vec<Choice>>;

/// The view state of a `Select`: the dropdown, and what it last showed.
struct SelectField {
    select: Entity<ChoiceList>,
    items: Vec<Choice>,
    field: Option<Field>,
    /// The runtime's value when the dropdown last matched it (see `TextField::synced`).
    synced: Option<SharedString>,
    _events: Subscription,
}

impl SelectField {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> SelectField {
        let select = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let events = cx.subscribe(&select, |this: &mut SelectField, _, event: &SelectEvent<Vec<Choice>>, cx| {
            let SelectEvent::Confirm(value) = event;
            this.synced = value.clone();
            if let Some(field) = this.field.clone() {
                field.set_and_check(value.as_ref().map_or(Value::Null, |v| Value::Str(v.to_string())), cx);
            }
        });
        SelectField { select, items: Vec::new(), field: None, synced: None, _events: events }
    }

    fn sync(
        &mut self,
        field: Option<Field>,
        items: Vec<Choice>,
        value: Option<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.field = field;
        // Items stream in after the value can be known: re-select once they arrive.
        let reselect = items != self.items || value != self.synced;
        if items != self.items {
            self.items = items.clone();
            self.select.update(cx, |s, cx| s.set_items(items, window, cx));
        }
        if reselect {
            self.synced = value.clone();
            self.select.update(cx, |s, cx| match &value {
                Some(v) => s.set_selected_value(v, window, cx),
                None => s.set_selected_index(None, window, cx),
            });
        }
    }
}

fn select(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let field = Field::of(el, "Select", rcx);
    let items: Vec<Choice> = props
        .elements("items")
        .filter_map(|item| {
            let item = Props::of(item);
            let value = item.text("value").filter(|v| !v.is_empty())?;
            let label = item.text("label").filter(|l| !l.is_empty()).unwrap_or_else(|| value.clone());
            Some(Choice { value, label })
        })
        .collect();
    let current = current_value(el, rcx.runtime(), rcx.form());
    if let Some(field) = &field {
        field.validate(&current, rcx);
    }
    let value = match current {
        Value::Null => None,
        Value::Str(s) if s.is_empty() => None,
        v => Some(SharedString::from(js::to_string(&v))),
    };
    if let (Some(field), Some(v)) = (&field, &value) {
        field.hydrate(Value::Str(v.to_string()), rcx);
    }
    let state = rcx.use_state(SelectField::new);
    let window = &mut *rcx.window;
    state.update(rcx.cx, |s, cx| s.sync(field, items, value, window, cx));
    let size = match props.str("size") {
        Some("small") => Size::Small,
        Some("large") => Size::Large,
        _ => Size::Medium,
    };
    Select::new(&state.read(rcx.cx).select)
        .placeholder(props.text("placeholder").unwrap_or_else(|| "Select...".into()))
        .with_size(size)
        .into_any_element()
}

// MARK: CheckBoxGroup, RadioGroup, SwitchGroup

/// The on/off items of a `CheckBoxGroup` or `SwitchGroup`: (name, label, description, on).
fn toggle_items(el: &Element, value: &Value) -> Vec<(String, SharedString, Option<SharedString>, bool)> {
    let on = |name: &str| match value {
        Value::Map(m) => matches!(m.get(name), Some(Value::Bool(true))),
        _ => false,
    };
    Props::of(el)
        .elements("items")
        .filter_map(|item| {
            let item = Props::of(item);
            let name = item.str("name")?.to_string();
            let label = item.text("label").unwrap_or_default();
            let on = on(&name);
            Some((name, label, item.text("description").filter(|d| !d.is_empty()), on))
        })
        .collect()
}

/// A handler that sets item `name` of a toggle group to the clicked state.
fn toggle_handler(
    field: Option<Field>,
    value: &Value,
    name: String,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let all = match value {
        Value::Map(m) => m.clone(),
        _ => Map::new(),
    };
    move |on, _, cx| {
        let Some(field) = &field else { return };
        let mut all = all.clone();
        all.insert(name.clone(), Value::Bool(*on));
        field.set_and_check(Value::Map(all), cx);
    }
}

fn check_box_group(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let field = Field::of(el, "CheckBoxGroup", rcx);
    let value = current_value(el, rcx.runtime(), rcx.form());
    if let Some(field) = &field {
        field.validate(&value, rcx);
    }
    let items = toggle_items(el, &value);
    if items.is_empty() && !rcx.streaming() {
        return gpui::Empty.into_any_element();
    }
    if let Some(field) = &field
        && !items.is_empty()
    {
        field.hydrate(value.clone(), rcx);
    }
    let rows: Vec<AnyElement> = items
        .into_iter()
        .enumerate()
        .map(|(i, (name, label, desc, on))| {
            let desc = desc.map(|d| description(d, rcx.cx));
            Checkbox::new(rcx.id(&format!("item.{i}")))
                .checked(on)
                .label(label)
                .children(desc)
                .on_click(toggle_handler(field.clone(), &value, name))
                .into_any_element()
        })
        .collect();
    v_flex().w_full().gap_3().children(rows).into_any_element()
}

fn switch_group(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let field = Field::of(el, "SwitchGroup", rcx);
    let value = current_value(el, rcx.runtime(), rcx.form());
    if let Some(field) = &field {
        field.validate(&value, rcx);
    }
    let items = toggle_items(el, &value);
    if items.is_empty() && !rcx.streaming() {
        return gpui::Empty.into_any_element();
    }
    if let Some(field) = &field
        && !items.is_empty()
    {
        field.hydrate(value.clone(), rcx);
    }
    let rows: Vec<AnyElement> = items
        .into_iter()
        .enumerate()
        .map(|(i, (name, label, desc, on))| {
            let theme = rcx.cx.theme();
            let toggle_text = toggle_handler(field.clone(), &value, name.clone());
            let text = v_flex()
                .id(rcx.id(&format!("label.{i}")))
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .cursor_pointer()
                .on_click(move |_, window, cx| toggle_text(&!on, window, cx))
                .when(!label.is_empty(), |t| t.child(div().text_sm().font_medium().child(label)))
                .children(desc.map(|d| description(d, rcx.cx)));
            h_flex()
                .w_full()
                .items_start()
                .gap_3()
                .py_1()
                .text_color(theme.foreground)
                .child(Switch::new(rcx.id(&format!("item.{i}"))).checked(on).on_click(toggle_handler(
                    field.clone(),
                    &value,
                    name,
                )))
                .child(text)
                .into_any_element()
        })
        .collect();
    let theme = rcx.cx.theme();
    v_flex()
        .w_full()
        .gap_1p5()
        .rounded(px(12.))
        .map(|group| match Props::of(el).str("variant") {
            Some("card") => group.p_3().border_1().border_color(theme.border),
            Some("sunk") => group.p_3().border_1().border_color(theme.border).bg(theme.muted),
            _ => group,
        })
        .children(rows)
        .into_any_element()
}

fn radio_group(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let field = Field::of(el, "RadioGroup", rcx);
    let selected = current_value(el, rcx.runtime(), rcx.form());
    if let Some(field) = &field {
        field.validate(&selected, rcx);
    }
    let mut values = Vec::new();
    let mut radios = Vec::new();
    for (i, item) in Props::of(el).elements("items").enumerate() {
        let item = Props::of(item);
        let Some(value) = item.text("value") else { continue };
        let label = item.text("label").unwrap_or_else(|| value.clone());
        let desc = item.text("description").filter(|d| !d.is_empty()).map(|d| description(d, rcx.cx));
        radios.push(Radio::new(rcx.id(&format!("item.{i}"))).label(label).children(desc));
        values.push(value);
    }
    if radios.is_empty() && !rcx.streaming() {
        return gpui::Empty.into_any_element();
    }
    if let Some(field) = &field
        && !selected.is_null()
    {
        field.hydrate(selected.clone(), rcx);
    }
    let index = values.iter().position(|v| selected.as_str() == Some(v.as_ref()));
    RadioGroup::vertical(rcx.id("group"))
        .selected_index(index)
        .children(radios)
        .on_click(move |ix, _, cx| {
            if let (Some(field), Some(value)) = (&field, values.get(*ix)) {
                field.set_and_check(Value::Str(value.to_string()), cx);
            }
        })
        .into_any_element()
}

// MARK: Chips, OptionCards

/// A `Chips` or `OptionCards` group's selection, and how a click changes it.
struct Selection {
    field: Option<Field>,
    multiple: bool,
    selected: Vec<SharedString>,
}

impl Selection {
    fn of(el: &Element, component: &'static str, default_type: &str, rcx: &mut RenderCx) -> Selection {
        let field = Field::of(el, component, rcx);
        let multiple = Props::of(el).str("type").unwrap_or(default_type) == "multiple";
        let current = current_value(el, rcx.runtime(), rcx.form());
        if let Some(field) = &field {
            field.validate(&current, rcx);
        }
        if let Some(field) = &field
            && !current.is_null()
            && (Props::of(el).get("defaultValue").is_some() || !matches!(&current, Value::List(l) if l.is_empty()))
        {
            field.hydrate(current.clone(), rcx);
        }
        let selected = match current {
            Value::List(items) => items.iter().filter_map(|v| v.as_str().map(SharedString::from)).collect(),
            Value::Str(s) => vec![s.into()],
            _ => Vec::new(),
        };
        Selection { field, multiple, selected }
    }

    fn contains(&self, value: &str) -> bool {
        self.selected.iter().any(|s| s == value)
    }

    /// A click handler that toggles `value`: one of many, or the only one for `single`.
    fn toggle(&self, value: SharedString) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let field = self.field.clone();
        let mut next: Vec<SharedString> = self.selected.clone();
        if self.contains(&value) {
            next.retain(|s| *s != value);
        } else if self.multiple {
            next.push(value);
        } else {
            next = vec![value];
        }
        let stored = if self.multiple {
            Value::List(next.iter().map(|s| Value::Str(s.to_string())).collect())
        } else {
            next.first().map_or(Value::Null, |s| Value::Str(s.to_string()))
        };
        move |_, _, cx| {
            if let Some(field) = &field {
                field.set_and_check(stored.clone(), cx);
            }
        }
    }
}

fn chips(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let selection = Selection::of(el, "Chips", "multiple", rcx);
    let mut chips = Vec::new();
    for (i, item) in Props::of(el).elements("items").enumerate() {
        let props = Props::of(item);
        let Some(value) = props.text("value").filter(|v| !v.is_empty()) else { continue };
        let label = props.text("label").unwrap_or_else(|| value.clone());
        let icon = props.element("icon").and_then(|icon| icon_of(icon, rcx.cx)).map(|i| i.size(px(14.)));
        let disabled = props.bool("disabled").unwrap_or(false);
        let selected = selection.contains(&value);
        let theme = rcx.cx.theme();
        chips.push(
            h_flex()
                .id(rcx.id(&format!("chip.{i}")))
                .gap_1p5()
                .px_2()
                .py_1p5()
                .border_1()
                .rounded(theme.radius)
                .text_sm()
                .text_color(theme.foreground)
                .map(|chip| {
                    if selected {
                        chip.border_color(theme.primary).bg(theme.accent)
                    } else {
                        chip.border_color(theme.border)
                    }
                })
                .children(icon)
                .child(div().whitespace_nowrap().text_ellipsis().child(label))
                .map(|chip| {
                    if disabled {
                        chip.opacity(0.6).cursor_not_allowed()
                    } else {
                        let hover = theme.muted;
                        chip.cursor_pointer()
                            .when(!selected, |c| c.hover(move |c| c.bg(hover)))
                            .on_click(selection.toggle(value.clone()))
                    }
                })
                .into_any_element(),
        );
    }
    h_flex().w_full().flex_wrap().gap_2().children(chips).into_any_element()
}

/// How many cards go in each row of `OptionCards`, at most three a row and never one alone
/// after the first (React's `getRowConfiguration`): 4 → 2+2, 5 → 3+2, 7 → 3+2+2.
fn rows_of(n: usize) -> Vec<usize> {
    match n {
        0 => Vec::new(),
        1 => vec![1],
        n if n % 3 == 0 => vec![3; n / 3],
        n if n % 3 == 2 => {
            let mut rows = vec![3; n / 3];
            rows.insert(rows.len().div_ceil(2), 2);
            rows
        }
        n => {
            let mut rows = vec![3; (n - 4) / 3];
            rows.extend([2, 2]);
            rows
        }
    }
}

fn option_cards(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let selection = Selection::of(el, "OptionCards", "single", rcx);
    let items: Vec<(usize, &Element, SharedString)> = Props::of(el)
        .elements("items")
        .enumerate()
        .filter_map(|(i, item)| Some((i, item, Props::of(item).text("value").filter(|v| !v.is_empty())?)))
        .collect();
    let count = items.len();
    let mut cards = items.into_iter().map(|(i, item, value)| {
        rcx.enter(item, &format!("items.{i}"), |rcx| option_card(item, value, &selection, rcx))
    });
    let rows: Vec<AnyElement> = rows_of(count)
        .into_iter()
        .map(|n| h_flex().w_full().items_stretch().gap_3().children(cards.by_ref().take(n)).into_any_element())
        .collect();
    v_flex().w_full().gap_3().children(rows).into_any_element()
}

fn option_card(item: &Element, value: SharedString, selection: &Selection, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(item);
    let top = props.element("topContent").map(|top| {
        if top.name == "Icon" {
            let icon = icon_of(top, rcx.cx).map(|i| i.size(px(16.)));
            let theme = rcx.cx.theme();
            div().flex().items_center().justify_center().size_8().rounded(px(6.)).bg(theme.muted).children(icon)
        } else {
            let image = rcx.render(top, "topContent");
            div().size(px(72.)).rounded(px(8.)).overflow_hidden().child(image)
        }
    });
    let title = props.text("title").unwrap_or_default();
    let subtitle = props.text("subtitle").filter(|s| !s.is_empty());
    let disabled = props.bool("disabled").unwrap_or(false);
    let selected = selection.contains(&value);
    let theme = rcx.cx.theme();
    let muted = theme.muted_foreground;
    v_flex()
        .id(rcx.id("card"))
        .flex_1()
        .min_w_0()
        .items_start()
        .gap_3()
        .p(px(14.))
        .border_1()
        .rounded(px(16.))
        .map(
            |card| {
                if selected {
                    card.border_color(theme.primary).bg(theme.muted)
                } else {
                    card.border_color(theme.border)
                }
            },
        )
        .children(top)
        .child(
            v_flex()
                .gap_0p5()
                .min_w_0()
                .child(
                    div()
                        .font_semibold()
                        .text_color(if disabled { muted } else { theme.foreground })
                        .child(markdown(rcx, "title", title).selectable(false)),
                )
                .children(
                    subtitle.map(|s| {
                        div().text_sm().text_color(muted).child(markdown(rcx, "subtitle", s).selectable(false))
                    }),
                ),
        )
        .map(|card| {
            if disabled {
                card.opacity(0.5).cursor_not_allowed()
            } else {
                let hover = theme.muted_foreground.opacity(0.5);
                card.cursor_pointer()
                    .when(!selected, |c| c.hover(move |c| c.border_color(hover)))
                    .on_click(selection.toggle(value))
            }
        })
        .into_any_element()
}

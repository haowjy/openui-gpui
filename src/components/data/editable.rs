//! `EditableTable(name, columns, data)`: a grid whose cells the user edits in place: text,
//! number, url and date cells with an input, select cells with a menu. A bar under the grid
//! counts the changed cells and offers Reset and Save Changes.
//!
//! Edits live in the runtime, as form field `name` of form `name` holding the rows in the shape
//! the model wrote them (`[{id, values}]`), so they outlast the widget (a closed tab drops it).
//! Save Changes then runs "Save Changes" in that form, which sends the rows to the assistant as
//! OpenUI's renderer does. Only the cell being edited and the saved rows are widget state.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Entity, InteractiveElement as _, IntoElement as _, KeyDownEvent,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, Position},
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use openui_gpui_lang::{Element, Map, Value, js};

use crate::components::icon::lucide_icon;
use crate::render::{Props, Registry, RenderCx, RuntimeHandle, placeholder};

pub(super) fn register(registry: &mut Registry) {
    registry.register("EditableTable", editable_table);
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Number,
    Date,
    Select,
    Url,
}

struct Column {
    kind: Kind,
    header: SharedString,
    width: f32,
    /// `(value, label)` for select columns.
    options: Vec<(SharedString, SharedString)>,
}

fn columns(el: &Element) -> Vec<Column> {
    Props::of(el)
        .list("columns")
        .iter()
        .filter_map(|v| match v {
            Value::Map(m) => Some(Props(m)),
            _ => None,
        })
        .map(|c| Column {
            kind: match c.str("type") {
                Some("number") => Kind::Number,
                Some("date-single") => Kind::Date,
                Some("select") => Kind::Select,
                Some("url") => Kind::Url,
                _ => Kind::Text,
            },
            header: c.text("header").unwrap_or_default(),
            width: c.num("width").map_or(120., |w| w as f32).max(60.),
            options: c
                .list("options")
                .iter()
                .filter_map(|o| match o {
                    Value::Map(m) => {
                        let o = Props(m);
                        let value = o.text("value")?;
                        Some((value.clone(), o.text("label").unwrap_or(value)))
                    }
                    _ => None,
                })
                .collect(),
        })
        .collect()
}

#[derive(Clone, PartialEq)]
struct Row {
    id: Value,
    values: Vec<Value>,
}

/// Rows as written (`[{id, values: [...]}]`); anything else reads as none.
fn rows_of(value: Option<&Value>) -> Option<Vec<Row>> {
    let Some(Value::List(items)) = value else { return None };
    Some(
        items
            .iter()
            .filter_map(|item| match item {
                Value::Map(m) => Some(Row {
                    id: m.get("id").cloned().unwrap_or(Value::Null),
                    values: match m.get("values") {
                        Some(Value::List(values)) => values.clone(),
                        _ => Vec::new(),
                    },
                }),
                _ => None,
            })
            .collect(),
    )
}

fn rows_value(rows: &[Row]) -> Value {
    Value::List(
        rows.iter()
            .map(|row| {
                let mut m = Map::new();
                m.insert("id".into(), row.id.clone());
                m.insert("values".into(), Value::List(row.values.clone()));
                Value::Map(m)
            })
            .collect(),
    )
}

/// Cells that differ from `saved`, matching rows by id as OpenUI does.
fn changed_cells(rows: &[Row], saved: &[Row]) -> usize {
    saved
        .iter()
        .filter_map(|old| rows.iter().find(|r| r.id == old.id).map(|new| (old, new)))
        .map(|(old, new)| {
            let n = old.values.len().max(new.values.len());
            (0..n).filter(|&i| old.values.get(i) != new.values.get(i)).count()
        })
        .sum()
}

struct TableState {
    /// The rows as last saved, or as the reply wrote them: changes are counted and reset
    /// against these.
    saved: Option<Vec<Row>>,
    editing: Option<Editing>,
}

/// The cell being typed into.
struct Editing {
    row: usize,
    col: usize,
    input: Entity<InputState>,
    _events: Subscription,
}

/// Where edits go: the table's form field, starting from the rows on screen.
#[derive(Clone)]
struct Target {
    handle: RuntimeHandle,
    name: SharedString,
    rows: Rc<Vec<Row>>,
}

impl Target {
    fn write(&self, rows: &[Row], cx: &mut App) {
        self.handle.set_field(Some(&self.name), "EditableTable", &self.name, rows_value(rows), cx);
    }

    fn set_cell(&self, row: usize, col: usize, value: Value, cx: &mut App) {
        let mut rows = (*self.rows).clone();
        let Some(r) = rows.get_mut(row) else { return };
        if r.values.len() <= col {
            r.values.resize(col + 1, Value::Str(String::new()));
        }
        if r.values[col] == value {
            return;
        }
        r.values[col] = value;
        self.write(&rows, cx);
    }
}

fn editable_table(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let columns = columns(el);
    if columns.is_empty() {
        return if el.partial && rcx.streaming() {
            placeholder().into_any_element()
        } else {
            gpui::Empty.into_any_element()
        };
    }
    let name: SharedString = props.text("name").filter(|n| !n.is_empty()).unwrap_or_else(|| "editableTable".into());
    let rows = Rc::new(
        rows_of(Some(&rcx.runtime().field(Some(&name), &name)))
            .or_else(|| rows_of(props.get("data")))
            .unwrap_or_default(),
    );
    let loading = rcx.loading();
    let state = rcx.use_state(|_, _| TableState { saved: None, editing: None });
    if !loading && state.read(rcx.cx).saved.is_none() {
        let initial = (*rows).clone();
        state.update(rcx.cx, |s, _| s.saved = Some(initial));
    }
    let target = Target { handle: rcx.handle(), name: name.clone(), rows: rows.clone() };

    let theme = rcx.cx.theme();
    let (border, head_bg, muted) = (theme.border, theme.table_head, theme.muted_foreground);
    let radius = theme.radius_lg;
    let header = h_flex().w_full().h(px(40.)).bg(head_bg).border_b_1().border_color(border).children(
        columns.iter().enumerate().map(|(i, c)| {
            let icon = match c.kind {
                Kind::Url => "link",
                Kind::Date => "calendar-days",
                Kind::Select => "list",
                Kind::Text | Kind::Number => "type",
            };
            column_box(c, i, border)
                .justify_between()
                .gap_2()
                .px_3()
                .text_sm()
                .text_color(muted)
                .child(div().truncate().child(c.header.clone()))
                .child(lucide_icon(icon, None, rcx.cx).size(px(14.)).flex_none())
        }),
    );
    let mut body = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        let cells: Vec<AnyElement> = columns
            .iter()
            .enumerate()
            .map(|(c, col)| cell(r, c, col, row.values.get(c), &state, &target, rcx))
            .collect();
        body.push(
            h_flex()
                .w_full()
                .h(px(44.))
                .when(r + 1 < rows.len(), |d| d.border_b_1().border_color(border))
                .children(cells),
        );
    }
    if rows.is_empty() && loading {
        body.push(h_flex().w_full().h(px(44.)).px_3().child(placeholder()));
    }
    let saved = state.read(rcx.cx).saved.clone();
    let changes = saved.as_ref().map_or(0, |saved| changed_cells(&rows, saved));
    let bar = (changes > 0).then(|| changes_bar(changes, &state, &target, saved.unwrap_or_default(), rcx));
    let min_width: f32 = columns.iter().map(|c| c.width).sum();
    let grid = div()
        .id(rcx.id("scroll"))
        .w_full()
        .overflow_x_scroll()
        .border_1()
        .border_color(border)
        // The changes bar, when it shows, closes the frame below.
        .map(|d| if bar.is_some() { d.rounded_t(radius) } else { d.rounded(radius) })
        .child(v_flex().w_full().min_w(px(min_width)).child(header).children(body));
    v_flex().w_full().child(grid).children(bar).into_any_element()
}

/// A column's slot in a row: its share of the width, never narrower than its `width`.
fn column_box(c: &Column, index: usize, border: gpui::Hsla) -> gpui::Div {
    h_flex()
        .h_full()
        .flex_1()
        .min_w(px(c.width))
        .flex_basis(px(c.width))
        .overflow_hidden()
        .when(index > 0, |d| d.border_l_1().border_color(border))
}

fn cell(
    r: usize,
    c: usize,
    col: &Column,
    value: Option<&Value>,
    state: &Entity<TableState>,
    target: &Target,
    rcx: &mut RenderCx,
) -> AnyElement {
    let theme = rcx.cx.theme();
    let (border, link, hover, muted) = (theme.border, theme.link, theme.table_hover, theme.muted_foreground);
    let text: SharedString = value.filter(|v| !v.is_null()).map(js::to_string).unwrap_or_default().into();
    let slot = column_box(col, c, border);
    let editing = state.read(rcx.cx).editing.as_ref().filter(|e| e.row == r && e.col == c).map(|e| e.input.clone());
    if let Some(input) = editing {
        let state = state.downgrade();
        return slot
            .px_1()
            // Escape leaves the cell as it was.
            .capture_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    state
                        .update(cx, |s, cx| {
                            s.editing = None;
                            cx.notify();
                        })
                        .ok();
                }
            })
            .child(Input::new(&input).small().appearance(false).w_full())
            .into_any_element();
    }
    let id = rcx.id(&format!("cell.{r}.{c}"));
    if col.kind == Kind::Select {
        let label = col.options.iter().find(|(v, _)| *v == text).map_or_else(|| text.clone(), |(_, l)| l.clone());
        let options = col.options.clone();
        let target = target.clone();
        let current = text.clone();
        let menu = Button::new(id)
            .ghost()
            .small()
            .w_full()
            .label(label)
            .dropdown_caret(true)
            .disabled(rcx.streaming())
            .dropdown_menu(move |menu, _, _| {
                options.iter().fold(menu, |menu, (value, label)| {
                    let target = target.clone();
                    let value = value.clone();
                    menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(value == current)
                            .on_click(move |_, _, cx| target.set_cell(r, c, Value::Str(value.to_string()), cx)),
                    )
                })
            });
        return slot.px_1().child(menu).into_any_element();
    }
    let shown = div().w_full().truncate().child(text.clone()).map(|d| match col.kind {
        Kind::Number => d.text_right(),
        Kind::Url => d.text_color(link),
        _ => d,
    });
    let shown =
        if text.is_empty() && col.kind == Kind::Date { div().text_color(muted).child("YYYY-MM-DD") } else { shown };
    let slot = slot.id(id).px_3().text_sm().child(shown);
    if rcx.streaming() {
        return slot.into_any_element();
    }
    let (state, target, kind) = (state.clone(), target.clone(), col.kind);
    slot.cursor_text()
        .hover(|s| s.bg(hover))
        .on_click(move |_, window, cx| start_edit(r, c, kind, text.clone(), &state, &target, window, cx))
        .into_any_element()
}

/// Puts an input in cell `(r, c)`. Enter or leaving the cell commits it; Escape drops it.
#[allow(clippy::too_many_arguments)]
fn start_edit(
    r: usize,
    c: usize,
    kind: Kind,
    text: SharedString,
    state: &Entity<TableState>,
    target: &Target,
    window: &mut Window,
    cx: &mut App,
) {
    // The caret goes after the text rather than selecting it: Enter would replace a selection
    // before the input reports it, committing an empty cell.
    let end = Position::new(0, text.encode_utf16().count() as u32);
    let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
    input.update(cx, |input, cx| input.set_cursor_position(end, window, cx));
    // Weak: the state owns this subscription.
    let weak: WeakEntity<TableState> = state.downgrade();
    let target = target.clone();
    let events = cx.subscribe(&input, move |input, event: &InputEvent, cx| {
        if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
            return;
        }
        let text = input.read(cx).value();
        weak.update(cx, |s, cx| {
            s.editing = None;
            cx.notify();
        })
        .ok();
        if let Some(value) = parse(kind, &text) {
            target.set_cell(r, c, value, cx);
        }
    });
    state.update(cx, |s, cx| {
        s.editing = Some(Editing { row: r, col: c, input, _events: events });
        cx.notify();
    });
}

/// What a typed cell holds; `None` keeps the old value (a number column given text).
fn parse(kind: Kind, text: &str) -> Option<Value> {
    let text = text.trim();
    match kind {
        Kind::Number if text.is_empty() => Some(Value::Str(String::new())),
        Kind::Number => text.parse::<f64>().ok().filter(|n| n.is_finite()).map(Value::Num),
        _ => Some(Value::Str(text.to_string())),
    }
}

fn changes_bar(
    changes: usize,
    state: &Entity<TableState>,
    target: &Target,
    saved: Vec<Row>,
    rcx: &mut RenderCx,
) -> gpui::Div {
    let theme = rcx.cx.theme();
    let (border, muted, radius) = (theme.border, theme.muted_foreground, theme.radius_lg);
    let reset = {
        let target = target.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| target.write(&saved, cx)
    };
    let save = {
        let (target, state) = (target.clone(), state.clone());
        let form = target.name.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            let rows = (*target.rows).clone();
            target.write(&rows, cx);
            state.update(cx, |s, cx| {
                s.saved = Some(rows);
                cx.notify();
            });
            target.handle.act("Save Changes", Some(&form), None, cx);
        }
    };
    h_flex()
        .w_full()
        .justify_between()
        .gap_3()
        .px_3()
        .py_2()
        .border_1()
        .border_t_0()
        .border_color(border)
        .rounded_b(radius)
        .child(
            div()
                .text_sm()
                .text_color(muted)
                .child(format!("{changes} change{} made", if changes == 1 { "" } else { "s" })),
        )
        .child(
            h_flex()
                .gap_2()
                .child(
                    Button::new(rcx.id("reset"))
                        .outline()
                        .small()
                        .icon(Icon::new(IconName::Undo2))
                        .label("Reset")
                        .on_click(reset),
                )
                .child(
                    Button::new(rcx.id("save"))
                        .primary()
                        .small()
                        .icon(Icon::new(IconName::Check))
                        .label("Save Changes")
                        .on_click(save),
                ),
        )
}

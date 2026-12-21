//! `EditableTable(name, columns, data)`: a grid whose cells the user edits in place: text,
//! number and url cells with an input, date cells with a calendar popover, select cells with a
//! menu. A bar under the grid counts the changed cells and offers Reset and Save Changes.
//!
//! Unsaved edits are staged in widget state (`TableState`) until "Save Changes" is clicked, so
//! half-finished edits never leak into the runtime's form state prematurely. When the table is
//! clean, fresh `data` prop updates (e.g. from reactive `Query`/`Mutation`) flow straight through.
//! Clicking "Save Changes" writes the rows (`[{id, values}]`) to form field `name` of form `name`
//! and triggers the `"Save Changes"` action in that form.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, DismissEvent, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement as _, KeyBinding, KeyDownEvent, MouseDownEvent, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_base::actions::Confirm;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    calendar::Date,
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
    h_flex,
    input::{Input, InputEvent, InputState, Position},
    select::{Select, SelectEvent, SelectState},
    v_flex,
};
use jiff::civil;
use openui_gpui_lang::{Element, Map, Value, js};

use crate::components::forms::{Choice, ChoiceList, DATE_DISPLAY};
use crate::components::icon::lucide_icon;
use crate::render::{Props, Registry, RenderCx, RuntimeHandle, placeholder};

pub(super) fn register(registry: &mut Registry) {
    registry.register("EditableTable", editable_table);
}

gpui::actions!(editable_table, [NextCell, PreviousCell]);

const KEY_CONTEXT: &str = "EditableTable";

/// Tab and Shift-Tab move between cells. gpui-component's `Root` binds them to moving focus,
/// and bindings run before key listeners, so the table binds its own in a deeper key context.
fn bind_keys(cx: &mut App) {
    struct Bound;
    impl gpui::Global for Bound {}
    if cx.has_global::<Bound>() {
        return;
    }
    cx.set_global(Bound);
    cx.bind_keys([
        KeyBinding::new("tab", NextCell, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", PreviousCell, Some(KEY_CONTEXT)),
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Text,
    Number,
    Date,
    Select,
    Url,
}

#[derive(Clone)]
struct Column {
    kind: Kind,
    header: SharedString,
    width: f32,
    /// What a select column offers.
    options: Vec<Choice>,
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
                        Some(Choice { label: o.text("label").unwrap_or_else(|| value.clone()), value })
                    }
                    _ => None,
                })
                .collect(),
        })
        .collect()
}

#[derive(Clone, PartialEq, Debug)]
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

/// Pure draft/saved staging state, separated from GPUI entities so it is straightforward to test.
#[derive(Default)]
struct Staging {
    /// Baseline rows (as last saved or initially loaded); changes are counted and reset against these.
    saved: Option<Vec<Row>>,
    /// Local unsaved working rows; synced to fresh props when not dirty.
    draft: Option<Vec<Row>>,
    /// Last `data` prop received from the tree, to detect reactive updates.
    last_prop_data: Option<Vec<Row>>,
}

impl Staging {
    /// Sync with the latest prop `data` and optional previously-saved runtime field value.
    fn sync(&mut self, prop_rows: &[Row], runtime_rows: Option<&[Row]>, loading: bool) {
        if loading {
            return;
        }
        if self.saved.is_none() {
            let initial = runtime_rows.unwrap_or(prop_rows).to_vec();
            self.saved = Some(initial.clone());
            self.draft = Some(initial);
            self.last_prop_data = Some(prop_rows.to_vec());
            return;
        }
        if self.last_prop_data.as_deref() != Some(prop_rows) {
            self.last_prop_data = Some(prop_rows.to_vec());
            // Only replace local rows when the user has no unsaved edits.
            if self.changes() == 0 {
                self.saved = Some(prop_rows.to_vec());
                self.draft = Some(prop_rows.to_vec());
            }
        }
    }

    fn rows<'a>(&'a self, fallback: &'a [Row]) -> &'a [Row] {
        self.draft.as_deref().unwrap_or(fallback)
    }

    fn changes(&self) -> usize {
        match (&self.draft, &self.saved) {
            (Some(draft), Some(saved)) => changed_cells(draft, saved),
            _ => 0,
        }
    }

    fn set_cell(&mut self, row: usize, col: usize, value: Value) -> bool {
        let Some(rows) = self.draft.as_mut() else { return false };
        let Some(r) = rows.get_mut(row) else { return false };
        if r.values.len() <= col {
            r.values.resize(col + 1, Value::Str(String::new()));
        }
        if r.values[col] == value {
            return false;
        }
        r.values[col] = value;
        true
    }

    fn reset(&mut self) {
        if let Some(saved) = &self.saved {
            self.draft = Some(saved.clone());
        }
    }

    fn commit_save(&mut self) -> Option<Vec<Row>> {
        let rows = self.draft.clone()?;
        self.saved = Some(rows.clone());
        Some(rows)
    }
}

struct TableState {
    focus: FocusHandle,
    staging: Staging,
    /// Rows and columns as last drawn, for moving the selection.
    size: (usize, usize),
    selected: Option<(usize, usize)>,
    /// The menu of the selected cell, when it is a select cell, as last drawn: Enter, F2 or
    /// Space on the grid opens it.
    selected_menu: Option<FocusHandle>,
    editing: Option<Editing>,
}

/// The cell being typed into.
struct Editing {
    cell: (usize, usize),
    kind: Kind,
    input: Entity<InputState>,
    _events: Subscription,
}

/// Where the selection goes once an edit ends.
#[derive(Clone, Copy)]
enum Move {
    Down,
    /// Across the row, wrapping to the next (`1`) or previous (`-1`) row.
    Step(isize),
    Stay,
}

impl TableState {
    /// Selects `cell` and gives the grid the keys.
    fn select(&mut self, cell: (usize, usize), window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(cell);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Ends the edit in progress, keeping what was typed when `keep`. With `to`, the selection
    /// moves and the grid takes the keys back; without (the input lost focus to something
    /// else), both stay where the user put them.
    fn end_edit(&mut self, keep: bool, to: Option<Move>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.editing.take() else { return };
        if keep && let Some(value) = parse(edit.kind, &edit.input.read(cx).value()) {
            self.staging.set_cell(edit.cell.0, edit.cell.1, value);
        }
        match to {
            Some(to) => self.select(self.moved(edit.cell, to), window, cx),
            None => cx.notify(),
        }
    }

    fn moved(&self, (r, c): (usize, usize), to: Move) -> (usize, usize) {
        let (rows, cols) = self.size;
        let last = (rows * cols).saturating_sub(1);
        match to {
            Move::Stay => (r, c),
            Move::Down => ((r + 1).min(rows.saturating_sub(1)), c),
            Move::Step(delta) => {
                let next = (r * cols + c).saturating_add_signed(delta).min(last);
                (next / cols, next % cols)
            }
        }
    }

    fn cell_text(&self, (r, c): (usize, usize)) -> SharedString {
        let value = self.staging.draft.as_ref().and_then(|rows| rows.get(r)).and_then(|row| row.values.get(c));
        value.filter(|v| !v.is_null()).map(js::to_string).unwrap_or_default().into()
    }
}

/// Validates an HTTP(S) URL for `url` cells.
fn is_valid_http_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    let rest = if let Some(r) = trimmed.strip_prefix("https://") {
        r
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    if rest.is_empty() || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return false;
    }
    // Strip optional userinfo (`user@host`).
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if host_port.is_empty() {
        return false;
    }
    // IPv6 literal (`[::1]` or `[::1]:8080`) or hostname(:port).
    let (host, port) = if let Some(after_bracket) = host_port.strip_prefix('[') {
        let Some((ipv6, rest)) = after_bracket.split_once(']') else { return false };
        let port = rest.strip_prefix(':');
        if !rest.is_empty() && port.is_none() {
            return false;
        }
        (ipv6, port)
    } else if let Some((h, p)) = host_port.rsplit_once(':') {
        (h, Some(p))
    } else {
        (host_port, None)
    };
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    if let Some(p) = port
        && (p.is_empty() || p.parse::<u16>().is_err())
    {
        return false;
    }
    host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
}

fn parse_single_date(value: Option<&Value>) -> Date {
    let d = value.and_then(Value::as_str).and_then(|s| s.get(..10)?.parse::<civil::Date>().ok());
    Date::Single(d)
}

fn editable_table(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let cols = Rc::new(columns(el));
    if cols.is_empty() {
        return if el.partial && rcx.streaming() {
            placeholder().into_any_element()
        } else {
            gpui::Empty.into_any_element()
        };
    }
    let name: SharedString = props.text("name").filter(|n| !n.is_empty()).unwrap_or_else(|| "editableTable".into());
    let prop_rows = rows_of(props.get("data")).unwrap_or_default();
    let runtime_rows = rows_of(Some(&rcx.runtime().field(Some(&name), &name)));
    let loading = rcx.loading();

    let state = rcx.use_state(|_, cx| TableState {
        focus: cx.focus_handle(),
        staging: Staging::default(),
        size: (0, 0),
        selected: None,
        selected_menu: None,
        editing: None,
    });
    let rows: Vec<Row> = state.update(rcx.cx, |s, _| {
        s.staging.sync(&prop_rows, runtime_rows.as_deref(), loading);
        let rows = s.staging.rows(&prop_rows).to_vec();
        s.size = (rows.len(), cols.len());
        // New data or columns can leave the selection outside the grid.
        s.selected = s.selected.filter(|&(r, c)| r < rows.len() && c < cols.len());
        s.selected_menu = None;
        rows
    });

    let theme = rcx.cx.theme();
    let (border, head_bg, muted) = (theme.border, theme.table_head, theme.muted_foreground);
    let radius = theme.radius_lg;
    let header = h_flex().w_full().h(px(40.)).bg(head_bg).border_b_1().border_color(border).children(
        cols.iter().enumerate().map(|(i, c)| {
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
        let cells: Vec<AnyElement> =
            cols.iter().enumerate().map(|(c, col)| cell((r, c), col, row.values.get(c), &state, rcx)).collect();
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

    let changes = state.read(rcx.cx).staging.changes();
    let handle = rcx.handle();
    let bar = (changes > 0).then(|| changes_bar(changes, &state, name.clone(), handle, rcx));
    let min_width: f32 = cols.iter().map(|c| c.width).sum();

    let focus = state.read(rcx.cx).focus.clone();
    let nav_state = state.clone();
    let nav_cols = cols.clone();
    let streaming = rcx.streaming();
    let empty = rows.is_empty();
    bind_keys(rcx.cx);
    // Tab ends a text edit or moves the selection; from a cell's own control (a date picker or
    // menu button) it moves focus on, as everywhere else.
    let tab = |delta: isize| {
        let state = state.clone();
        move |window: &mut Window, cx: &mut App| {
            state.update(cx, |s, cx| {
                if streaming || empty {
                    cx.propagate();
                } else if s.editing.is_some() {
                    s.end_edit(true, Some(Move::Step(delta)), window, cx);
                } else if s.focus.is_focused(window) {
                    let to = s.moved(s.selected.unwrap_or((0, 0)), Move::Step(delta));
                    s.select(to, window, cx);
                } else {
                    cx.propagate();
                }
            });
        }
    };
    let (next, previous) = (tab(1), tab(-1));

    let grid = div()
        .id(rcx.id("scroll"))
        .track_focus(&focus)
        .key_context(KEY_CONTEXT)
        .on_action(move |_: &NextCell, window, cx| next(window, cx))
        .on_action(move |_: &PreviousCell, window, cx| previous(window, cx))
        .w_full()
        .overflow_x_scroll()
        .border_1()
        .border_color(border)
        // The changes bar, when it shows, closes the frame below.
        .map(|d| if bar.is_some() { d.rounded_t(radius) } else { d.rounded(radius) })
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if streaming || empty {
                return;
            }
            let key = event.keystroke.key.as_str();
            // A control inside a cell (a text edit, an open calendar or menu) has the keys
            // until it hands them back. An Escape it lets through returns them to the grid.
            if !focus.is_focused(window) {
                if key == "escape" {
                    cx.stop_propagation();
                    window.focus(&focus, cx);
                }
                return;
            }
            nav_state.update(cx, |s, cx| {
                let current = s.selected.unwrap_or((0, 0));
                let to = match key {
                    "up" => (current.0.saturating_sub(1), current.1),
                    "down" => s.moved(current, Move::Down),
                    "left" => (current.0, current.1.saturating_sub(1)),
                    "right" => (current.0, (current.1 + 1).min(s.size.1 - 1)),
                    "enter" | "f2" | "space" if s.selected.is_some() => {
                        let kind = nav_cols[current.1].kind;
                        if matches!(kind, Kind::Text | Kind::Number | Kind::Url) && key != "space" {
                            cx.stop_propagation();
                            start_edit(s, current, kind, window, cx);
                        } else if let Some(menu) = s.selected_menu.clone() {
                            // The select opens on its own Confirm, as from its own Enter.
                            cx.stop_propagation();
                            menu.focus(window, cx);
                            menu.dispatch_action(&Confirm { secondary: false }, window, cx);
                        }
                        return;
                    }
                    _ => return,
                };
                cx.stop_propagation();
                s.select(to, window, cx);
            });
        })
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
    (r, c): (usize, usize),
    col: &Column,
    value: Option<&Value>,
    state: &Entity<TableState>,
    rcx: &mut RenderCx,
) -> AnyElement {
    let theme = rcx.cx.theme();
    let (border, link, hover, muted, ring, warning) =
        (theme.border, theme.link, theme.table_hover, theme.muted_foreground, theme.ring, theme.warning);
    let text: SharedString = value.filter(|v| !v.is_null()).map(js::to_string).unwrap_or_default().into();
    let is_selected = state.read(rcx.cx).selected == Some((r, c));
    let slot = column_box(col, c, border).when(is_selected, |d| d.border_2().border_color(ring));

    let editing = state.read(rcx.cx).editing.as_ref().filter(|e| e.cell == (r, c)).map(|e| e.input.clone());
    if let Some(input) = editing {
        // Enter arrives as the input's `PressEnter` (see `start_edit`), Tab as the table's
        // action; Escape reaches here because a one-line input leaves it unhandled.
        let state = state.clone();
        return slot
            .px_1()
            .capture_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    state.update(cx, |s, cx| s.end_edit(false, Some(Move::Stay), window, cx));
                }
            })
            .child(Input::new(&input).small().appearance(false).w_full())
            .into_any_element();
    }

    let id = rcx.id(&format!("cell.{r}.{c}"));
    let streaming = rcx.streaming();
    // A press on a cell's own control (a date picker, a menu button) selects the cell too,
    // leaving focus to the control.
    let select_on_press = {
        let state = state.clone();
        move |_: &MouseDownEvent, _: &mut Window, cx: &mut App| {
            state.update(cx, |s, cx| {
                s.selected = Some((r, c));
                cx.notify();
            });
        }
    };

    if col.kind == Kind::Date {
        let date = parse_single_date(value);
        let table = state.downgrade();
        let picker =
            rcx.use_part_state(&format!("date.{r}.{c}"), |window, cx| DateCell::new(date, table, (r, c), window, cx));
        let picker = picker.update(rcx.cx, |p, cx| p.sync(date, rcx.window, cx));
        return slot
            .px_1()
            .capture_any_mouse_down(select_on_press)
            .child(
                DatePicker::new(&picker)
                    .small()
                    .appearance(false)
                    .placeholder("YYYY-MM-DD")
                    .number_of_months(1)
                    .disabled(streaming),
            )
            .into_any_element();
    }

    if col.kind == Kind::Select {
        let value = (!text.is_empty()).then(|| text.clone());
        let mut items = col.options.clone();
        // A value the column doesn't offer still shows, as the cell's text would.
        if let Some(v) = value.as_ref().filter(|v| !items.iter().any(|o| o.value == **v)) {
            items.push(Choice { value: v.clone(), label: v.clone() });
        }
        let table = state.downgrade();
        let menu =
            rcx.use_part_state(&format!("select.{r}.{c}"), |window, cx| SelectCell::new(table, (r, c), window, cx));
        let menu = menu.update(rcx.cx, |m, cx| m.sync(items, value, rcx.window, cx));
        if is_selected {
            let handle = menu.focus_handle(rcx.cx);
            state.update(rcx.cx, |s, _| s.selected_menu = Some(handle));
        }
        return slot
            .px_1()
            .capture_any_mouse_down(select_on_press)
            // The select fills its parent's height; an auto-height frame keeps it centred.
            .child(div().w_full().child(
                Select::new(&menu).small().appearance(false).placeholder("Select an option").disabled(streaming),
            ))
            .into_any_element();
    }

    let slot = slot.id(id);
    let slot = if col.kind == Kind::Url {
        let is_non_empty = !text.trim().is_empty();
        let valid = is_non_empty && is_valid_http_url(&text);
        let invalid = is_non_empty && !valid;
        let href = text.trim().to_string();
        let link_el = if valid {
            div()
                .id(rcx.id(&format!("url.{r}.{c}")))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(link)
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&href);
                })
                .child(text.clone())
                .into_any_element()
        } else {
            div().flex_1().min_w_0().truncate().child(text.clone()).into_any_element()
        };
        let warning_badge = invalid.then(|| {
            Button::new(rcx.id(&format!("url_warn.{r}.{c}")))
                .ghost()
                .xsmall()
                .icon(lucide_icon("info", None, rcx.cx).size(px(14.)).text_color(warning))
                .tooltip("This might not be a valid URL")
        });
        let edit_state = state.clone();
        let edit_btn = (!streaming).then(|| {
            Button::new(rcx.id(&format!("url_edit.{r}.{c}")))
                .ghost()
                .xsmall()
                .icon(lucide_icon("pencil", None, rcx.cx).size(px(12.)).text_color(muted))
                .tooltip("Edit URL")
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    edit_state.update(cx, |s, cx| start_edit(s, (r, c), Kind::Url, window, cx));
                })
        });
        slot.px_2()
            .gap_1p5()
            .text_sm()
            .child(lucide_icon("link", None, rcx.cx).size(px(14.)).text_color(muted).flex_none())
            .child(link_el)
            .children(warning_badge)
            .children(edit_btn)
    } else {
        let shown = div().w_full().truncate().child(text).map(|d| match col.kind {
            Kind::Number => d.text_right(),
            _ => d,
        });
        slot.px_3().text_sm().cursor_text().child(shown)
    };
    if streaming {
        return slot.into_any_element();
    }
    // A text cell edits on a click once selected; a url cell only on a double click, so a
    // single click on its link opens it.
    let state = state.clone();
    let kind = col.kind;
    slot.hover(|s| s.bg(hover))
        .on_click(move |event: &ClickEvent, window, cx| {
            state.update(cx, |s, cx| {
                let again = kind != Kind::Url && s.selected == Some((r, c));
                if again || event.click_count() >= 2 {
                    start_edit(s, (r, c), kind, window, cx);
                } else {
                    s.select((r, c), window, cx);
                }
            });
        })
        .into_any_element()
}

/// A date cell's calendar, kept with the cell and showing its value.
struct DateCell {
    picker: Entity<DatePickerState>,
    shown: Date,
    _events: Subscription,
}

impl DateCell {
    fn new(
        date: Date,
        table: WeakEntity<TableState>,
        (r, c): (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let picker = cx.new(|cx| {
            let mut p = DatePickerState::new(window, cx).date_format(DATE_DISPLAY);
            p.set_date(date, window, cx);
            p
        });
        let events = cx.subscribe_in(&picker, window, move |this, _, event: &DatePickerEvent, window, cx| {
            let DatePickerEvent::Change(picked) = event;
            this.shown = picked.date();
            let iso = match this.shown {
                Date::Single(Some(d)) => d.to_string(),
                _ => String::new(),
            };
            table
                .update(cx, |s, cx| {
                    s.staging.set_cell(r, c, Value::Str(iso));
                    s.select((r, c), window, cx);
                })
                .ok();
        });
        Self { picker, shown: date, _events: events }
    }

    /// The picker, showing `date` (the cell's value, which a reset or new data can change).
    fn sync(&mut self, date: Date, window: &mut Window, cx: &mut Context<Self>) -> Entity<DatePickerState> {
        if self.shown != date {
            self.shown = date;
            self.picker.update(cx, |p, cx| p.set_date(date, window, cx));
        }
        self.picker.clone()
    }
}

/// A select cell's menu, kept with the cell and showing its value.
struct SelectCell {
    select: Entity<ChoiceList>,
    items: Vec<Choice>,
    /// The cell's value when the menu last matched it.
    shown: Option<SharedString>,
    _events: [Subscription; 2],
}

impl SelectCell {
    fn new(table: WeakEntity<TableState>, (r, c): (usize, usize), window: &mut Window, cx: &mut Context<Self>) -> Self {
        let select = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let picked = cx.subscribe(&select, {
            let table = table.clone();
            move |this, _, event: &SelectEvent<Vec<Choice>>, cx| {
                let SelectEvent::Confirm(value) = event;
                this.shown = value.clone();
                let value = Value::Str(value.as_ref().map(ToString::to_string).unwrap_or_default());
                table
                    .update(cx, |s, cx| {
                        s.staging.set_cell(r, c, value);
                        cx.notify();
                    })
                    .ok();
            }
        });
        // A pick or Escape leaves focus on the select itself: hand it back to the grid with this
        // cell selected. A menu closed by focus moving elsewhere leaves focus where it went.
        let closed = cx.subscribe_in(&select, window, move |_, select, _: &DismissEvent, window, cx| {
            if select.focus_handle(cx).is_focused(window) {
                table.update(cx, |s, cx| s.select((r, c), window, cx)).ok();
            }
        });
        Self { select, items: Vec::new(), shown: None, _events: [picked, closed] }
    }

    /// The menu, offering `items` and showing `value` (the cell's value, which a reset or new
    /// data can change).
    fn sync(
        &mut self,
        items: Vec<Choice>,
        value: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ChoiceList> {
        let reselect = items != self.items || value != self.shown;
        if items != self.items {
            self.items = items.clone();
            self.select.update(cx, |s, cx| s.set_items(items, window, cx));
        }
        if reselect {
            self.shown = value.clone();
            self.select.update(cx, |s, cx| match &value {
                Some(v) => s.set_selected_value(v, window, cx),
                None => s.set_selected_index(None, window, cx),
            });
        }
        self.select.clone()
    }
}

/// Puts an input in `cell`. Enter keeps the text and moves down, Tab keeps it and moves across,
/// Escape drops it, and losing focus to anything else keeps it.
fn start_edit(s: &mut TableState, cell: (usize, usize), kind: Kind, window: &mut Window, cx: &mut Context<TableState>) {
    let text = s.cell_text(cell);
    // The caret goes after the text rather than selecting it: Enter would replace a selection
    // before the input reports it, committing an empty cell.
    let end = Position::new(0, text.encode_utf16().count() as u32);
    let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
    input.update(cx, |input, cx| {
        input.set_cursor_position(end, window, cx);
        input.focus(window, cx);
    });
    let events = cx.subscribe_in(&input, window, move |s, input, event: &InputEvent, window, cx| {
        // Tab and Escape end the edit before the input blurs; only this edit's events count.
        if s.editing.as_ref().is_none_or(|e| e.input != *input) {
            return;
        }
        match event {
            InputEvent::PressEnter { .. } => s.end_edit(true, Some(Move::Down), window, cx),
            InputEvent::Blur => s.end_edit(true, None, window, cx),
            _ => {}
        }
    });
    s.selected = Some(cell);
    s.editing = Some(Editing { cell, kind, input, _events: events });
    cx.notify();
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
    name: SharedString,
    handle: RuntimeHandle,
    rcx: &mut RenderCx,
) -> gpui::Div {
    let theme = rcx.cx.theme();
    let (border, muted, radius) = (theme.border, theme.muted_foreground, theme.radius_lg);
    let reset = {
        let state = state.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            state.update(cx, |s, cx| {
                s.editing = None;
                s.staging.reset();
                cx.notify();
            });
        }
    };
    let save = {
        let state = state.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let committed = state.update(cx, |s, cx| {
                s.editing = None;
                let rows = s.staging.commit_save();
                cx.notify();
                rows
            });
            if let Some(rows) = committed {
                handle.set_field(Some(&name), "EditableTable", &name, rows_value(&rows), cx);
                handle.act("Save Changes", Some(&name), None, cx);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, vals: &[&str]) -> Row {
        Row { id: Value::Str(id.into()), values: vals.iter().map(|s| Value::Str((*s).into())).collect() }
    }

    #[test]
    fn staging_holds_local_draft_until_save_and_syncs_props_when_clean() {
        let mut s = Staging::default();
        let initial = vec![row("1", &["Alice", "https://example.com"])];
        s.sync(&initial, None, false);
        assert_eq!(s.changes(), 0);

        // Fresh props arrive while clean: staging adopts them.
        let updated = vec![row("1", &["Bob", "https://example.com"])];
        s.sync(&updated, None, false);
        assert_eq!(s.rows(&[]), updated.as_slice());
        assert_eq!(s.changes(), 0);

        // Local edit marks dirty; subsequent prop updates must not clobber unsaved edits.
        assert!(s.set_cell(0, 0, Value::Str("Carol".into())));
        assert_eq!(s.changes(), 1);
        let newer = vec![row("1", &["Dave", "https://example.com"])];
        s.sync(&newer, None, false);
        assert_eq!(s.rows(&[])[0].values[0], Value::Str("Carol".into()));
        assert_eq!(s.changes(), 1);

        // Reset restores saved baseline.
        s.reset();
        assert_eq!(s.changes(), 0);
        assert_eq!(s.rows(&[])[0].values[0], Value::Str("Bob".into()));

        // Edit and commit save updates baseline.
        assert!(s.set_cell(0, 0, Value::Str("Eve".into())));
        let saved = s.commit_save().expect("saved rows");
        assert_eq!(saved[0].values[0], Value::Str("Eve".into()));
        assert_eq!(s.changes(), 0);
    }

    #[test]
    fn validates_http_and_https_urls() {
        assert!(is_valid_http_url("https://example.com"));
        assert!(is_valid_http_url("http://localhost:8080/path?q=1#top"));
        assert!(is_valid_http_url("https://sub.domain.co.uk/docs"));
        assert!(is_valid_http_url("http://[::1]:3000/test"));
        assert!(!is_valid_http_url(""));
        assert!(!is_valid_http_url("not a url"));
        assert!(!is_valid_http_url("example.com"));
        assert!(!is_valid_http_url("javascript:alert(1)"));
        assert!(!is_valid_http_url("ftp://files.example.com"));
        assert!(!is_valid_http_url("https://"));
        assert!(!is_valid_http_url("https://bad host.com"));
    }
}

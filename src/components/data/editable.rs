//! `EditableTable(name, columns, data)`: a grid whose cells the user edits in place: text,
//! number and url cells with an input, date cells with a calendar popover, select cells with a
//! menu. A bar under the grid counts the changed cells and offers Reset and Save Changes.
//!
//! Unsaved edits are staged in widget state (`TableState`) until "Save Changes" is clicked, so
//! half-finished edits never leak into the runtime's form state prematurely. When the table is
//! clean, fresh `data` prop updates (e.g. from reactive `Query`/`Mutation`) flow straight through.
//! Clicking "Save Changes" writes the rows (`[{id, values}]`) to form field `name` of form `name`
//! and triggers the `"Save Changes"` action in that form.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Entity, FocusHandle, InteractiveElement as _, IntoElement as _,
    KeyDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    calendar::Date,
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
    h_flex,
    input::{Input, InputEvent, InputState, Position},
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use jiff::civil;
use openui_gpui_lang::{Element, Map, Value, js};

use crate::components::forms::DATE_DISPLAY;
use crate::components::icon::lucide_icon;
use crate::render::{Props, Registry, RenderCx, RuntimeHandle, placeholder};

pub(super) fn register(registry: &mut Registry) {
    registry.register("EditableTable", editable_table);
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

struct DateCellPicker {
    picker: Entity<DatePickerState>,
    synced: Option<Date>,
    _events: Subscription,
}

struct TableState {
    focus: FocusHandle,
    staging: Staging,
    selected: Option<(usize, usize)>,
    editing: Option<Editing>,
    date_pickers: HashMap<(usize, usize), DateCellPicker>,
}

/// The cell being typed into.
struct Editing {
    row: usize,
    col: usize,
    input: Entity<InputState>,
    _events: Subscription,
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
        selected: None,
        editing: None,
        date_pickers: HashMap::new(),
    });
    state.update(rcx.cx, |s, _| {
        s.staging.sync(&prop_rows, runtime_rows.as_deref(), loading);
    });

    let rows: Vec<Row> = state.read(rcx.cx).staging.rows(&prop_rows).to_vec();
    let row_count = rows.len();
    let col_count = cols.len();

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
        let cells: Vec<AnyElement> = cols
            .iter()
            .enumerate()
            .map(|(c, col)| cell(r, c, col, row.values.get(c), row_count, col_count, &state, rcx))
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

    let changes = state.read(rcx.cx).staging.changes();
    let handle = rcx.handle();
    let bar = (changes > 0).then(|| changes_bar(changes, &state, name.clone(), handle, rcx));
    let min_width: f32 = cols.iter().map(|c| c.width).sum();

    let focus = state.read(rcx.cx).focus.clone();
    let nav_state = state.clone();
    let nav_cols = cols.clone();
    let streaming = rcx.streaming();

    let grid = div()
        .id(rcx.id("scroll"))
        .track_focus(&focus)
        .w_full()
        .overflow_x_scroll()
        .border_1()
        .border_color(border)
        // The changes bar, when it shows, closes the frame below.
        .map(|d| if bar.is_some() { d.rounded_t(radius) } else { d.rounded(radius) })
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if streaming || row_count == 0 || col_count == 0 {
                return;
            }
            if nav_state.read(cx).editing.is_some() {
                return;
            }
            let current = nav_state.read(cx).selected;
            let key = event.keystroke.key.as_str();
            let shift = event.keystroke.modifiers.shift;
            match key {
                "up" | "down" | "left" | "right" | "tab" => {
                    let (r, c) = current.unwrap_or((0, 0));
                    let next = match key {
                        "up" => (r.saturating_sub(1), c),
                        "down" => ((r + 1).min(row_count - 1), c),
                        "left" => (r, c.saturating_sub(1)),
                        "right" => (r, (c + 1).min(col_count - 1)),
                        "tab" if shift => step_cell(r, c, -1, row_count, col_count),
                        "tab" => step_cell(r, c, 1, row_count, col_count),
                        _ => (r, c),
                    };
                    cx.stop_propagation();
                    nav_state.update(cx, |s, cx| {
                        s.selected = Some(next);
                        cx.notify();
                    });
                }
                "enter" | "f2" => {
                    if let Some((r, c)) = current
                        && let Some(col) = nav_cols.get(c)
                        && matches!(col.kind, Kind::Text | Kind::Number | Kind::Url)
                    {
                        let text: SharedString = nav_state
                            .read(cx)
                            .staging
                            .draft
                            .as_ref()
                            .and_then(|rows| rows.get(r))
                            .and_then(|row| row.values.get(c))
                            .filter(|v| !v.is_null())
                            .map(js::to_string)
                            .unwrap_or_default()
                            .into();
                        cx.stop_propagation();
                        start_edit(r, c, col.kind, text, row_count, col_count, &nav_state, window, cx);
                    }
                }
                _ => {}
            }
        })
        .child(v_flex().w_full().min_w(px(min_width)).child(header).children(body));
    v_flex().w_full().child(grid).children(bar).into_any_element()
}

/// Move horizontally across cells, wrapping to the next/previous row at column boundaries.
fn step_cell(r: usize, c: usize, delta: isize, row_count: usize, col_count: usize) -> (usize, usize) {
    let flat = r * col_count + c;
    let total = row_count * col_count;
    let next = flat.saturating_add_signed(delta).min(total.saturating_sub(1));
    (next / col_count, next % col_count)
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

#[allow(clippy::too_many_arguments)]
fn cell(
    r: usize,
    c: usize,
    col: &Column,
    value: Option<&Value>,
    row_count: usize,
    col_count: usize,
    state: &Entity<TableState>,
    rcx: &mut RenderCx,
) -> AnyElement {
    let theme = rcx.cx.theme();
    let (border, link, hover, muted, ring, warning) =
        (theme.border, theme.link, theme.table_hover, theme.muted_foreground, theme.ring, theme.warning);
    let text: SharedString = value.filter(|v| !v.is_null()).map(js::to_string).unwrap_or_default().into();
    let is_selected = state.read(rcx.cx).selected == Some((r, c));
    let slot = column_box(col, c, border).when(is_selected, |d| d.border_2().border_color(ring));

    let editing = state.read(rcx.cx).editing.as_ref().filter(|e| e.row == r && e.col == c).map(|e| e.input.clone());
    if let Some(input) = editing {
        let weak = state.downgrade();
        let kind = col.kind;
        let input_for_keys = input.clone();
        return slot
            .px_1()
            .capture_key_down(move |event: &KeyDownEvent, window, cx| match event.keystroke.key.as_str() {
                "escape" => {
                    cx.stop_propagation();
                    weak.update(cx, |s, cx| {
                        s.editing = None;
                        window.focus(&s.focus, cx);
                        cx.notify();
                    })
                    .ok();
                }
                "tab" => {
                    cx.stop_propagation();
                    let raw = input_for_keys.read(cx).value();
                    let delta = if event.keystroke.modifiers.shift { -1 } else { 1 };
                    let next = step_cell(r, c, delta, row_count, col_count);
                    weak.update(cx, |s, cx| {
                        if let Some(val) = parse(kind, &raw) {
                            s.staging.set_cell(r, c, val);
                        }
                        s.editing = None;
                        s.selected = Some(next);
                        window.focus(&s.focus, cx);
                        cx.notify();
                    })
                    .ok();
                }
                "enter" => {
                    cx.stop_propagation();
                    let raw = input_for_keys.read(cx).value();
                    let next_row = (r + 1).min(row_count.saturating_sub(1));
                    let next_col = c.min(col_count.saturating_sub(1));
                    weak.update(cx, |s, cx| {
                        if let Some(val) = parse(kind, &raw) {
                            s.staging.set_cell(r, c, val);
                        }
                        s.editing = None;
                        s.selected = Some((next_row, next_col));
                        window.focus(&s.focus, cx);
                        cx.notify();
                    })
                    .ok();
                }
                _ => {}
            })
            .child(Input::new(&input).small().appearance(false).w_full())
            .into_any_element();
    }

    let id = rcx.id(&format!("cell.{r}.{c}"));

    if col.kind == Kind::Date {
        let date = parse_single_date(value);
        let window = &mut *rcx.window;
        let picker = ensure_date_picker(r, c, date, state, window, rcx.cx);
        return slot
            .px_1()
            .child(
                DatePicker::new(&picker)
                    .small()
                    .appearance(false)
                    .placeholder("YYYY-MM-DD")
                    .number_of_months(1)
                    .disabled(rcx.streaming()),
            )
            .into_any_element();
    }

    if col.kind == Kind::Select {
        let is_empty = text.is_empty();
        let label: SharedString = if is_empty {
            "Select an option".into()
        } else {
            col.options.iter().find(|(v, _)| *v == text).map_or_else(|| text.clone(), |(_, l)| l.clone())
        };
        let options = col.options.clone();
        let state_for_menu = state.clone();
        let current = text.clone();
        let menu = Button::new(id)
            .ghost()
            .small()
            .w_full()
            .label(label)
            .when(is_empty, |b| b.text_color(muted))
            .dropdown_caret(true)
            .disabled(rcx.streaming())
            .dropdown_menu(move |menu, _, _| {
                options.iter().fold(menu, |menu, (value, label)| {
                    let state = state_for_menu.clone();
                    let value = value.clone();
                    menu.item(PopupMenuItem::new(label.clone()).checked(value == current).on_click(move |_, _, cx| {
                        state.update(cx, |s, cx| {
                            s.selected = Some((r, c));
                            if s.staging.set_cell(r, c, Value::Str(value.to_string())) {
                                cx.notify();
                            }
                        });
                    }))
                })
            });
        return slot.px_1().child(menu).into_any_element();
    }

    if col.kind == Kind::Url {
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
        let edit_text = text.clone();
        let edit_btn = (!rcx.streaming()).then(|| {
            Button::new(rcx.id(&format!("url_edit.{r}.{c}")))
                .ghost()
                .xsmall()
                .icon(lucide_icon("pencil", None, rcx.cx).size(px(12.)).text_color(muted))
                .tooltip("Edit URL")
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    start_edit(r, c, Kind::Url, edit_text.clone(), row_count, col_count, &edit_state, window, cx);
                })
        });
        let cell_state = state.clone();
        let cell_text = text.clone();
        return slot
            .id(id)
            .px_2()
            .gap_1p5()
            .text_sm()
            .when(!rcx.streaming(), |d| {
                d.hover(|s| s.bg(hover)).on_click(move |event: &ClickEvent, window, cx| {
                    if event.click_count() >= 2 {
                        start_edit(r, c, Kind::Url, cell_text.clone(), row_count, col_count, &cell_state, window, cx);
                    } else {
                        cell_state.update(cx, |s, cx| {
                            s.selected = Some((r, c));
                            window.focus(&s.focus, cx);
                            cx.notify();
                        });
                    }
                })
            })
            .child(lucide_icon("link", None, rcx.cx).size(px(14.)).text_color(muted).flex_none())
            .child(link_el)
            .children(warning_badge)
            .children(edit_btn)
            .into_any_element();
    }

    let shown = div().w_full().truncate().child(text.clone()).map(|d| match col.kind {
        Kind::Number => d.text_right(),
        _ => d,
    });
    let slot = slot.id(id).px_3().text_sm().child(shown);
    if rcx.streaming() {
        return slot.into_any_element();
    }
    let state = state.clone();
    let kind = col.kind;
    slot.cursor_text()
        .hover(|s| s.bg(hover))
        .on_click(move |event: &ClickEvent, window, cx| {
            let already_selected = state.read(cx).selected == Some((r, c));
            if already_selected || event.click_count() >= 2 {
                start_edit(r, c, kind, text.clone(), row_count, col_count, &state, window, cx);
            } else {
                state.update(cx, |s, cx| {
                    s.selected = Some((r, c));
                    window.focus(&s.focus, cx);
                    cx.notify();
                });
            }
        })
        .into_any_element()
}

/// Ensures a `DatePickerState` exists for `(r, c)` and stays synced with the current cell value.
fn ensure_date_picker(
    r: usize,
    c: usize,
    date: Date,
    state: &Entity<TableState>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<DatePickerState> {
    if let Some(existing) = state.read(cx).date_pickers.get(&(r, c)) {
        let picker = existing.picker.clone();
        if existing.synced != Some(date) {
            state.update(cx, |s, _| {
                if let Some(entry) = s.date_pickers.get_mut(&(r, c)) {
                    entry.synced = Some(date);
                }
            });
            picker.update(cx, |p, cx| p.set_date(date, window, cx));
        }
        return picker;
    }

    let picker = cx.new(|cx| {
        let mut p = DatePickerState::new(window, cx).date_format(DATE_DISPLAY);
        p.set_date(date, window, cx);
        p
    });
    let weak = state.downgrade();
    let sub = cx.subscribe(&picker, move |_, event: &DatePickerEvent, cx| {
        let DatePickerEvent::Change(val) = event;
        let picked = val.date();
        let iso = match picked {
            Date::Single(Some(d)) => d.to_string(),
            _ => String::new(),
        };
        weak.update(cx, |s, cx| {
            if let Some(entry) = s.date_pickers.get_mut(&(r, c)) {
                entry.synced = Some(picked);
            }
            s.selected = Some((r, c));
            if s.staging.set_cell(r, c, Value::Str(iso)) {
                cx.notify();
            }
        })
        .ok();
    });
    state.update(cx, |s, _| {
        s.date_pickers.insert((r, c), DateCellPicker { picker: picker.clone(), synced: Some(date), _events: sub });
    });
    picker
}

/// Puts an input in cell `(r, c)`. Enter commits and moves down; Tab commits and moves right/left;
/// Blur commits; Escape drops the edit.
#[allow(clippy::too_many_arguments)]
fn start_edit(
    r: usize,
    c: usize,
    kind: Kind,
    text: SharedString,
    row_count: usize,
    col_count: usize,
    state: &Entity<TableState>,
    window: &mut Window,
    cx: &mut App,
) {
    // The caret goes after the text rather than selecting it: Enter would replace a selection
    // before the input reports it, committing an empty cell.
    let end = Position::new(0, text.encode_utf16().count() as u32);
    let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
    input.update(cx, |input, cx| {
        input.set_cursor_position(end, window, cx);
        input.focus(window, cx);
    });
    // Weak: the state owns this subscription.
    let weak: WeakEntity<TableState> = state.downgrade();
    let events = cx.subscribe(&input, move |input, event: &InputEvent, cx| {
        let press_enter = matches!(event, InputEvent::PressEnter { .. });
        if !press_enter && !matches!(event, InputEvent::Blur) {
            return;
        }
        let text = input.read(cx).value();
        weak.update(cx, |s, cx| {
            // Only commit if this cell is still the active editor (Escape/Tab/Enter may have already closed it).
            if s.editing.as_ref().is_none_or(|e| e.row != r || e.col != c) {
                return;
            }
            s.editing = None;
            if let Some(value) = parse(kind, &text) {
                s.staging.set_cell(r, c, value);
            }
            if press_enter {
                let next_row = (r + 1).min(row_count.saturating_sub(1));
                s.selected = Some((next_row, c.min(col_count.saturating_sub(1))));
            }
            cx.notify();
        })
        .ok();
    });
    state.update(cx, |s, cx| {
        s.selected = Some((r, c));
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

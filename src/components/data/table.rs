//! `Table([Col(label, data, type?)…])`: a column-oriented table. Each `Col` carries its own
//! data list (plucked text or `@Each` components); rows are as many as the longest column, ten
//! to a page. Columns of different lengths leave blank cells, so a table streaming in grows
//! row by row and column by column without reflowing what has arrived.

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::Button,
    h_flex,
    table::{Table, TableBody, TableCell, TableHead, TableHeader, TableRow},
    v_flex,
};
use openui_gpui_lang::{Element, Value, js};

use crate::render::{Props, Registry, RenderCx, placeholder};

pub(super) fn register(registry: &mut Registry) {
    registry
        .register("Table", table)
        // Read by `Table`; a column on its own draws nothing.
        .register("Col", |_, _| gpui::Empty.into_any_element());
}

const PAGE_SIZE: usize = 10;
/// Narrowest a column gets before the table scrolls sideways.
const MIN_COLUMN_WIDTH: f32 = 110.;

struct Column<'a> {
    el: &'a Element,
    index: usize,
    label: SharedString,
    numeric: bool,
    data: &'a [Value],
    /// The width its content asks for, so columns share the row as a browser's auto table
    /// layout would (rows are laid out separately, so it can't be measured).
    basis: gpui::Pixels,
}

fn columns(el: &Element) -> Vec<Column<'_>> {
    Props::of(el)
        .elements("columns")
        .enumerate()
        .map(|(index, col)| {
            let props = Props::of(col);
            let data = match col.props.get("data") {
                Some(Value::List(items)) => items.as_slice(),
                // A single value is a one-row column, as OpenUI's `asArray` reads it; pending
                // data holds its first cell.
                Some(v) if !v.is_null() => std::slice::from_ref(v),
                _ => &[],
            };
            let label = props.text("label").unwrap_or_default();
            let chars = data
                .iter()
                .take(50)
                .map(|v| match v {
                    // A component (a tag, a button) is about this wide.
                    Value::Element(_) => 10,
                    Value::List(items) if items.iter().any(|i| matches!(i, Value::Element(_))) => {
                        (items.len() * 10).min(48)
                    }
                    v => js::to_string(v).chars().count(),
                })
                .chain([label.chars().count()])
                .max()
                .unwrap_or(0);
            Column {
                el: col,
                index,
                label,
                numeric: props.str("type") == Some("number"),
                data,
                basis: px(chars.clamp(4, 48) as f32 * 8. + 24.),
            }
        })
        .collect()
}

/// Which page of rows shows.
struct Page(usize);

fn table(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let columns = columns(el);
    if columns.is_empty() {
        return if el.partial && rcx.streaming() {
            placeholder().into_any_element()
        } else {
            gpui::Empty.into_any_element()
        };
    }
    let rows = columns.iter().map(|c| c.data.len()).max().unwrap_or(0);
    // Rows still to come (the reply or a query is on its way): hold their place.
    let loading = rows == 0 && rcx.loading();
    let pages = rows.div_ceil(PAGE_SIZE).max(1);
    let page = rcx.use_state(|_, _| Page(0));
    let current = page.read(rcx.cx).0.min(pages - 1);
    let visible = current * PAGE_SIZE..rows.min((current + 1) * PAGE_SIZE);

    let theme = rcx.cx.theme();
    let (border, even, muted, radius) = (theme.border, theme.table_even, theme.muted_foreground, theme.radius_lg);
    let head = |c: &Column| {
        TableHead::new()
            .min_w(px(MIN_COLUMN_WIDTH))
            .flex_basis(c.basis)
            .flex_grow(c.basis.as_f32())
            .when(c.numeric, |h| h.text_right())
            .child(div().text_color(muted).truncate().child(c.label.clone()))
    };
    let header = TableHeader::new().child(TableRow::new().children(columns.iter().map(head)));
    let mut body_rows: Vec<TableRow> = Vec::new();
    for row in visible {
        let cells: Vec<TableCell> = columns.iter().map(|c| cell(c, row, rcx)).collect();
        body_rows.push(TableRow::new().when(row % 2 == 1, |r| r.bg(even)).children(cells));
    }
    if loading {
        for _ in 0..5 {
            let cells = columns.iter().map(|c| {
                TableCell::new()
                    .min_w(px(MIN_COLUMN_WIDTH))
                    .flex_basis(c.basis)
                    .flex_grow(c.basis.as_f32())
                    .child(placeholder())
            });
            body_rows.push(TableRow::new().children(cells));
        }
    }
    let grid = Table::new()
        .id(rcx.id("table"))
        .min_w(px(MIN_COLUMN_WIDTH * columns.len() as f32))
        .child(header)
        .child(TableBody::new().children(body_rows));
    let frame = div()
        .id(rcx.id("scroll"))
        .w_full()
        .overflow_x_scroll()
        .border_1()
        .border_color(border)
        .rounded(radius)
        .child(grid);

    let pager = (pages > 1).then(|| {
        let step = |delta: isize| {
            let page = page.clone();
            move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
                page.update(cx, |p, cx| {
                    p.0 = p.0.saturating_add_signed(delta).min(pages - 1);
                    cx.notify();
                })
            }
        };
        h_flex()
            .w_full()
            .justify_end()
            .items_center()
            .gap_2()
            .child(
                Button::new(rcx.id("prev"))
                    .outline()
                    .small()
                    .icon(IconName::ChevronLeft)
                    .disabled(current == 0)
                    .on_click(step(-1)),
            )
            .child(div().text_sm().text_color(muted).child(format!("{} / {pages}", current + 1)))
            .child(
                Button::new(rcx.id("next"))
                    .outline()
                    .small()
                    .icon(IconName::ChevronRight)
                    .disabled(current + 1 >= pages)
                    .on_click(step(1)),
            )
    });
    v_flex().w_full().gap_2().child(frame).children(pager).into_any_element()
}

/// Row `row` of column `c`: a component (or list of components) as itself, anything else as text.
fn cell(c: &Column, row: usize, rcx: &mut RenderCx) -> TableCell {
    let cell = TableCell::new()
        .min_w(px(MIN_COLUMN_WIDTH))
        .flex_basis(c.basis)
        .flex_grow(c.basis.as_f32())
        .when(c.numeric, |cell| cell.text_right());
    match c.data.get(row) {
        Some(Value::Element(child)) => {
            let child =
                rcx.enter(c.el, &format!("columns.{}", c.index), |rcx| rcx.render(child, &format!("data.{row}")));
            cell.child(child)
        }
        Some(Value::List(items)) if items.iter().any(|i| matches!(i, Value::Element(_) | Value::Pending)) => {
            let children: Vec<AnyElement> = rcx.enter(c.el, &format!("columns.{}", c.index), |rcx| {
                items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, item)| match item {
                        Value::Element(child) => Some(rcx.render(child, &format!("data.{row}.{i}"))),
                        Value::Pending if rcx.streaming() => Some(placeholder().into_any_element()),
                        v if !v.is_null() && !matches!(v, Value::Pending) => {
                            Some(div().truncate().child(js::to_string(v)).into_any_element())
                        }
                        _ => None,
                    })
                    .collect()
            });
            cell.child(h_flex().gap_1().flex_wrap().children(children))
        }
        Some(Value::Pending) if rcx.streaming() => cell.child(placeholder()),
        Some(v) if !v.is_null() => cell.child(div().truncate().child(js::to_string(v))),
        _ => cell,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use openui_gpui_lang::Map;

    use super::*;

    fn element(name: &str, props: Map) -> Element {
        Element { name: name.into(), props, partial: false, statement: None, dynamic: false }
    }

    #[test]
    fn list_of_elements_cell_estimates_width_from_elements() {
        let tag = |text: &str| {
            let mut m = Map::new();
            m.insert("text".into(), Value::Str(text.into()));
            Value::Element(Arc::new(element("Tag", m)))
        };
        let mut col_props = Map::new();
        col_props.insert("label".into(), Value::Str("Tags".into()));
        col_props.insert("data".into(), Value::List(vec![Value::List(vec![tag("Rust"), tag("GPUI"), tag("UI")])]));
        let mut table_props = Map::new();
        table_props.insert("columns".into(), Value::List(vec![Value::Element(Arc::new(element("Col", col_props)))]));
        let table = element("Table", table_props);

        let cols = columns(&table);
        assert_eq!(cols.len(), 1);
        // 3 element tags * 10 chars = 30 -> 30 * 8 + 24 = 264px (not 4-char label width).
        assert_eq!(cols[0].basis, px(30. * 8. + 24.));
    }
}

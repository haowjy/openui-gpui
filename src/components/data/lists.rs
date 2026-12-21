//! Tags and lists: `Tag`, `TagBlock`, `EntityList`, `ListBlock`/`ListItem`.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Div, FontFeatures, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use openui_gpui_lang::{Element, Value};

use super::media::picture;
use crate::components::icon::icon_of;
use crate::components::{markdown, status_color};
use crate::render::{Props, Registry, RenderCx, placeholder};

pub(super) fn register(registry: &mut Registry) {
    registry
        .register("Tag", tag)
        .register("TagBlock", tag_block)
        .register("EntityList", entity_list)
        .register("ListBlock", list_block)
        // Drawn by `ListBlock`; standing alone it is a one-item list.
        .register("ListItem", list_item_alone);
}

/// OpenUI's tag: a tinted pill, `neutral` grey or tinted by status.
fn pill(
    text: impl Into<gpui::SharedString>,
    icon: Option<gpui_component::Icon>,
    size: Option<&str>,
    variant: Option<&str>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (bg, fg) = status_color(variant, cx).map_or((theme.muted, theme.foreground), |c| (c.opacity(0.14), c));
    h_flex()
        .flex_none()
        .max_w_full()
        .overflow_hidden()
        .gap_1()
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .font_medium()
        .map(|d| match size {
            Some("sm") => d.h(px(22.)).px(px(6.)).rounded(px(4.)),
            Some("lg") => d.h(px(32.)).px(px(12.)).rounded(px(8.)).text_sm(),
            _ => d.h(px(26.)).px(px(8.)).rounded(px(6.)),
        })
        .children(icon.map(|i| i.size(px(14.))))
        .child(div().truncate().child(text.into()))
}

fn tag(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let Some(text) = props.text("text").filter(|t| !t.is_empty()) else {
        return if rcx.loading() {
            placeholder().w(px(56.)).h(px(22.)).into_any_element()
        } else {
            gpui::Empty.into_any_element()
        };
    };
    let icon = props.element("icon").and_then(|icon| icon_of(icon, rcx.cx));
    // Wrapped so a column's stretch widens the wrapper, not the pill.
    h_flex().child(pill(text, icon, props.str("size"), props.str("variant"), rcx.cx)).into_any_element()
}

fn tag_block(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let size = props.str("size");
    let tags = props.list("tags").iter().filter_map(|t| match t {
        Value::Str(s) if !s.is_empty() => Some(pill(s.clone(), None, size, None, rcx.cx)),
        Value::Num(_) | Value::Bool(_) => Some(pill(openui_gpui_lang::js::to_string(t), None, size, None, rcx.cx)),
        _ => None,
    });
    h_flex().w_full().flex_wrap().gap_2().children(tags).into_any_element()
}

#[derive(Clone, Copy, PartialEq)]
enum RowKind {
    Header,
    Body,
    Footer,
}

fn entity_list(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let small = props.str("size") == Some("small");
    fn map(v: &Value) -> Option<Props<'_>> {
        match v {
            Value::Map(m) => Some(Props(m)),
            _ => None,
        }
    }
    let mut rows: Vec<(RowKind, Props)> = Vec::new();
    // Header and footer rows are only for the default size, as in OpenUI.
    if !small && let Some(header) = props.get("header").and_then(map) {
        rows.push((RowKind::Header, header));
    }
    rows.extend(props.list("rows").iter().filter_map(map).map(|r| (RowKind::Body, r)));
    if !small && let Some(footer) = props.get("footer").and_then(map) {
        rows.push((RowKind::Footer, footer));
    }
    if rows.is_empty() {
        return if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() };
    }
    let count = rows.len();
    let children: Vec<AnyElement> = rows
        .into_iter()
        .enumerate()
        .map(|(i, (kind, row))| entity_row(row, kind, small, i, i + 1 == count, rcx))
        .collect();
    v_flex().w_full().children(children).into_any_element()
}

fn entity_row(row: Props, kind: RowKind, small: bool, index: usize, last: bool, rcx: &mut RenderCx) -> AnyElement {
    let theme = rcx.cx.theme();
    let (border, muted) = (theme.border, theme.muted_foreground);
    let left = row.text("left").unwrap_or_default();
    let right = row.text("right").unwrap_or_default();
    let right_is_number = row.str("rightVariant") == Some("number");
    let left = markdown(rcx, &format!("rows.{index}.left"), left);
    let right = markdown(rcx, &format!("rows.{index}.right"), right);
    let cell = || div().flex_1().min_w_0().max_w(gpui::relative(0.5));
    h_flex()
        .w_full()
        .items_start()
        .justify_between()
        .gap_3()
        .py(px(if small { 8. } else { 12. }))
        .when(!last, |d| d.border_b_1().border_color(border))
        .when(small, |d| d.text_sm())
        .when(kind == RowKind::Header, |d| d.text_color(muted))
        .child(cell().child(left))
        .child(
            cell()
                .flex()
                .justify_end()
                .text_right()
                .when(kind != RowKind::Header || right_is_number, |d| d.font_semibold())
                .when(right_is_number, |d| d.font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)]))))
                .when(kind == RowKind::Footer, |d| d.text_lg())
                .child(right),
        )
        .into_any_element()
}

/// How a `ListBlock` draws its items.
#[derive(Clone, Copy)]
struct ListStyle {
    image: bool,
    small: bool,
    /// Some item has a subtitle: indicators take the full two-line size.
    subtitles: bool,
}

fn list_block(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let items: Vec<&Element> = props.elements("items").collect();
    if items.is_empty() {
        return if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() };
    }
    let style = ListStyle {
        image: props.str("variant") == Some("image"),
        small: props.str("size") == Some("small"),
        subtitles: items.iter().any(|i| Props::of(i).text("subtitle").is_some_and(|s| !s.is_empty())),
    };
    let count = items.len();
    let rows: Vec<AnyElement> = items
        .into_iter()
        .enumerate()
        .map(|(i, item)| rcx.enter(item, &format!("items.{i}"), |rcx| list_item(item, i, i + 1 == count, style, rcx)))
        .collect();
    v_flex().w_full().gap(px(if style.small { 8. } else { 12. })).children(rows).into_any_element()
}

fn list_item_alone(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let subtitles = Props::of(el).text("subtitle").is_some();
    list_item(el, 0, true, ListStyle { image: false, small: false, subtitles }, rcx)
}

/// One row: a number or image indicator, the title and subtitle, and, when the item has an
/// action, its label and a chevron. Clicking runs the action once the reply has finished.
fn list_item(el: &Element, index: usize, last: bool, style: ListStyle, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let title = props.text("title").unwrap_or_default();
    let subtitle = props.text("subtitle").filter(|s| !s.is_empty());
    let action = props.plan("action");
    let theme = rcx.cx.theme();
    let (muted, muted_fg, fg, accent, border) =
        (theme.muted, theme.muted_foreground, theme.foreground, theme.accent, theme.border);
    let radius = theme.radius;

    let indicator_size = match (style.subtitles, style.small) {
        (true, false) => 40.,
        (true, true) => 36.,
        (false, false) => 24.,
        (false, true) => 20.,
    };
    let image = props.get("image").and_then(|v| match v {
        Value::Map(m) => {
            let p = Props(m);
            let src = p.str("src").filter(|s| !s.is_empty())?;
            Some((src, p.text("alt")))
        }
        _ => None,
    });
    let group = rcx.group("item");
    let indicator = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(indicator_size))
        .when(style.subtitles, |d| d.mt(px(2.)))
        .rounded(radius)
        .overflow_hidden()
        .bg(muted)
        .text_color(muted_fg)
        .text_xs()
        .when(action.is_some(), |d| d.group_hover(group.clone(), |s| s.bg(accent)))
        .map(|d| match (style.image, image) {
            (true, Some((src, alt))) => {
                d.child(picture(Some(src), !(el.partial && rcx.streaming()), alt, rcx).size_full())
            }
            // No frame: it would cover the indicator's hover tint.
            (true, None) => d,
            (false, _) => d.child((index + 1).to_string()),
        });

    let text = v_flex()
        .flex_1()
        .min_w_0()
        .when(style.small, |d| d.text_sm())
        .child(div().text_color(fg).child(title.clone()))
        .children(subtitle.map(|s| div().text_color(muted_fg).child(s)));
    let action_hint = action.as_ref().map(|_| {
        h_flex()
            .flex_none()
            .gap_1()
            .text_color(muted_fg)
            .group_hover(group.clone(), |s| s.text_color(fg))
            .when(style.small, |d| d.text_sm())
            .children(props.text("actionLabel").map(|l| div().child(l)))
            .child(gpui_component::Icon::new(IconName::ChevronRight).size(px(16.)))
    });

    let row = h_flex()
        .id(rcx.id("row"))
        .group(group)
        .w_full()
        .gap(px(if style.small { 10. } else { 12. }))
        .map(|d| if style.subtitles { d.items_start() } else { d.items_center() })
        .child(indicator)
        .child(h_flex().flex_1().min_w_0().items_start().justify_between().gap_2().child(text).children(action_hint));
    let row = match action {
        Some(plan) => row
            .when(!last, |d| d.pb(px(if style.small { 8. } else { 12. })).border_b_1().border_color(border))
            .when(!rcx.streaming(), |d| d.cursor_pointer().on_click(rcx.on_action(title, Some(plan)))),
        None => row,
    };
    row.into_any_element()
}

//! Layout: `Stack`, `Tabs`/`TabItem`, `Accordion`/`AccordionItem`, `Steps`/`StepsItem`,
//! `Separator`. (`Carousel` is in `data::media`, `Modal` in `data::modal`.)

use gpui::{
    AnyElement, Div, IntoElement as _, ParentElement as _, SharedString, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use std::collections::HashSet;

use gpui_component::{
    ActiveTheme as _, StyledExt as _,
    accordion::Accordion,
    h_flex,
    separator::Separator,
    skeleton::Skeleton,
    tab::{Tab, TabBar},
    v_flex,
};
use openui_gpui_lang::parse::{Parsed, Statement};
use openui_gpui_lang::{Element, Node, Value};

use super::markdown;
use crate::render::{Flow, Props, Registry, RenderCx};

pub(crate) fn register(registry: &mut Registry) {
    registry
        .register("Stack", stack)
        .register("Tabs", tabs)
        .register("Accordion", accordion)
        .register("Steps", steps)
        .register("Separator", separator)
        // Drawn by their parents; standing alone they show their content.
        .register("TabItem", item_content)
        .register("AccordionItem", item_content)
        .register("StepsItem", steps_item_alone);
}

/// OpenUI's spacing scale (`--openui-space-*`).
pub(crate) fn gap(name: Option<&str>) -> gpui::Pixels {
    px(match name {
        Some("none") => 0.,
        Some("xs") => 6.,
        Some("s") => 8.,
        Some("l") => 18.,
        Some("xl") => 24.,
        Some("2xl") => 36.,
        _ => 12.,
    })
}

/// A flex container from the shared `direction`/`gap`/`align`/`justify`/`wrap` props
/// (`Stack`, `Card`), and the flow its children are laid out in.
pub(crate) fn flex(props: Props, default_align: &str) -> (Div, Flow) {
    flex_sized(props, default_align, true)
}

fn flex_sized(props: Props, default_align: &str, full_width: bool) -> (Div, Flow) {
    let row = props.str("direction") == Some("row");
    let wrap = props.bool("wrap").unwrap_or(false);
    // OpenUI swaps `between` for `start` in a wrapping row: uneven gutters otherwise.
    let justify = match props.str("justify") {
        Some("between") if wrap => "start",
        j => j.unwrap_or("start"),
    };
    let div = div()
        .flex()
        .when(full_width, |d| d.w_full())
        .when(!full_width, |d| d.min_w_0())
        .map(|d| if row { d.flex_row() } else { d.flex_col() })
        .gap(gap(props.str("gap")))
        .when(wrap, |d| d.flex_wrap())
        .map(|d| match props.str("align").unwrap_or(default_align) {
            "start" => d.items_start(),
            "center" => d.items_center(),
            "end" => d.items_end(),
            "baseline" => d.items_baseline(),
            _ => d,
        })
        .map(|d| match justify {
            "center" => d.justify_center(),
            "end" => d.justify_end(),
            "between" => d.justify_between(),
            "around" => d.justify_around(),
            "evenly" => d.justify_evenly(),
            _ => d.justify_start(),
        });
    let flow = match (row, wrap) {
        (false, _) => Flow::Column,
        (true, false) => Flow::Row,
        (true, true) => Flow::WrapRow,
    };
    (div, flow)
}

fn stack(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let full_width = rcx.flow() == Flow::Column;
    let (container, flow) = flex_sized(Props::of(el), "stretch", full_width);
    let children = rcx.with_flow(flow, |rcx| rcx.children(el, "children"));
    container.children(children).into_any_element()
}

/// A `TabItem` or `AccordionItem` ready to draw: its id and label have streamed in.
struct Section<'a> {
    el: &'a Element,
    index: usize,
    value: SharedString,
    trigger: SharedString,
}

fn sections<'a>(el: &'a Element) -> Vec<Section<'a>> {
    Props::of(el)
        .elements("items")
        .enumerate()
        .filter_map(|(index, item)| {
            let props = Props::of(item);
            let value = props.text("value")?;
            let trigger = props.text("trigger").unwrap_or_else(|| value.clone());
            Some(Section { el: item, index, value, trigger })
        })
        .collect()
}

/// Which section is open: the first, as in React's renderer, until the person picks one. It
/// doesn't follow the reply (that snapped the section away from under the reader when the reply
/// ended); instead the header of the section being written shows a pulsing dot.
#[derive(Default)]
enum Open {
    #[default]
    First,
    Picked(SharedString),
    /// The person closed the open accordion section.
    Nothing,
}

impl Open {
    /// The open section's index: the picked one while it's still there, else the first.
    fn index(&self, sections: &[Section]) -> Option<usize> {
        match self {
            Open::First => Some(0),
            Open::Picked(v) => Some(sections.iter().position(|s| &s.value == v).unwrap_or(0)),
            Open::Nothing => None,
        }
    }
}

/// The section the reply is writing into, while it streams: the one whose statement leads (by
/// reference) to the newest statement in the reply. Sections written inline in `el` have no
/// statement of their own; while `el` itself is being written, that is its last section.
fn streaming_section(el: &Element, sections: &[Section], rcx: &RenderCx) -> Option<usize> {
    if !rcx.streaming() {
        return None;
    }
    let parsed = rcx.runtime().parsed();
    let newest = parsed.statements.keys().last()?;
    sections
        .iter()
        .position(|s| s.el.statement.as_ref().is_some_and(|name| reaches(parsed, name, newest)))
        .or_else(|| (el.partial && sections.last()?.el.statement.is_none()).then(|| sections.len() - 1))
}

/// Whether statement `from` refers, directly or through other statements, to `target`.
fn reaches(parsed: &Parsed, from: &str, target: &str) -> bool {
    fn walk<'a>(node: &'a Node, refs: &mut Vec<&'a str>) {
        match node {
            Node::Ref(name) => refs.push(name),
            Node::Call(call) => call.args.iter().for_each(|n| walk(n, refs)),
            Node::List(items) => items.iter().for_each(|n| walk(n, refs)),
            Node::Map(entries) => entries.iter().for_each(|(_, n)| walk(n, refs)),
            Node::Bin(_, a, b) | Node::Index(a, b) => {
                walk(a, refs);
                walk(b, refs);
            }
            Node::Not(n) | Node::Neg(n) | Node::Member(n, _) | Node::Assign(_, n) => walk(n, refs),
            Node::Cond(c, a, b) => {
                walk(c, refs);
                walk(a, refs);
                walk(b, refs);
            }
            _ => {}
        }
    }
    let mut seen = HashSet::new();
    let mut todo = vec![from];
    while let Some(name) = todo.pop() {
        if name == target {
            return true;
        }
        if !seen.insert(name) {
            continue;
        }
        if let Some(Statement::Value { expr, .. }) = parsed.statements.get(name).map(|s| &**s) {
            walk(expr, &mut todo);
        }
    }
    false
}

/// The small pulsing dot on the header of the section being written.
fn streaming_dot(rcx: &RenderCx) -> Skeleton {
    Skeleton::new().size(px(6.)).flex_none().rounded_full().bg(rcx.cx.theme().muted_foreground)
}

fn tabs(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let sections = sections(el);
    if sections.is_empty() {
        return gpui::Empty.into_any_element();
    }
    let state = rcx.use_state(|_, _| Open::default());
    let active = state.read(rcx.cx).index(&sections).unwrap_or(0);
    let live = streaming_section(el, &sections, rcx);
    let values: Vec<SharedString> = sections.iter().map(|s| s.value.clone()).collect();
    let bar = TabBar::new(rcx.id("bar"))
        .underline()
        .selected_index(active)
        .children(sections.iter().enumerate().map(|(i, s)| {
            Tab::new().label(s.trigger.clone()).when(live == Some(i), |tab| tab.suffix(streaming_dot(rcx)))
        }))
        .on_click(move |ix, _, cx| {
            let Some(value) = values.get(*ix).cloned() else { return };
            state.update(cx, |s, cx| {
                *s = Open::Picked(value);
                cx.notify();
            });
        });
    let current = &sections[active];
    let content = rcx.enter(current.el, &format!("items.{}", current.index), |rcx| rcx.children(current.el, "content"));
    v_flex().w_full().gap_3().child(bar).child(v_flex().w_full().gap_3().children(content)).into_any_element()
}

fn accordion(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let sections = sections(el);
    if sections.is_empty() {
        return gpui::Empty.into_any_element();
    }
    let state = rcx.use_state(|_, _| Open::default());
    let open = state.read(rcx.cx).index(&sections);
    let live = streaming_section(el, &sections, rcx);
    let values: Vec<SharedString> = sections.iter().map(|s| s.value.clone()).collect();
    let mut accordion = Accordion::new(rcx.id("accordion")).bordered(false).on_toggle_click(move |open, _, cx| {
        let picked = open.first().and_then(|ix| values.get(*ix)).cloned();
        state.update(cx, |s, cx| {
            *s = picked.map_or(Open::Nothing, Open::Picked);
            cx.notify();
        });
    });
    for (i, section) in sections.iter().enumerate() {
        let is_open = open == Some(i);
        // Closed sections aren't drawn, so their widgets don't hold state they can't show.
        let content = if is_open {
            rcx.enter(section.el, &format!("items.{}", section.index), |rcx| rcx.children(section.el, "content"))
        } else {
            Vec::new()
        };
        let title =
            h_flex().gap_2().child(section.trigger.clone()).when(live == Some(i), |t| t.child(streaming_dot(rcx)));
        accordion =
            accordion.item(|item| item.title(title).open(is_open).child(v_flex().w_full().gap_3().children(content)));
    }
    accordion.into_any_element()
}

fn steps(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let items: Vec<&Element> = Props::of(el).elements("items").collect();
    let count = items.len();
    let rows: Vec<AnyElement> = items
        .into_iter()
        .enumerate()
        .map(|(i, item)| rcx.enter(item, &format!("items.{i}"), |rcx| step(item, i, i + 1 == count, rcx)))
        .collect();
    v_flex().w_full().children(rows).into_any_element()
}

/// One numbered step: a circled number with a line down to the next, the title, and details
/// as markdown.
fn step(item: &Element, index: usize, last: bool, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(item);
    let theme = rcx.cx.theme();
    let number = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child((index + 1).to_string());
    let rail =
        v_flex().items_center().child(number).when(!last, |rail| rail.child(div().w(px(1.)).flex_1().bg(theme.border)));
    let title = props.text("title").unwrap_or_default();
    let details: Option<AnyElement> = match item.props.get("details") {
        Some(Value::Element(_)) => rcx.child(item, "details"),
        Some(Value::List(_)) => {
            let children = rcx.children(item, "details");
            (!children.is_empty()).then(|| v_flex().w_full().gap_2().children(children).into_any_element())
        }
        _ => props.text("details").map(|d| markdown(rcx, "details", d).into_any_element()),
    };
    h_flex()
        .w_full()
        .items_start()
        .gap_3()
        .child(rail.self_stretch())
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .pt(px(2.))
                .gap_1()
                .when(!last, |c| c.pb(px(18.)))
                .child(div().font_medium().child(title))
                .children(details),
        )
        .into_any_element()
}

fn steps_item_alone(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    step(el, 0, true, rcx)
}

fn item_content(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    v_flex().w_full().gap_3().children(rcx.children(el, "content")).into_any_element()
}

fn separator(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let vertical = Props::of(el).str("orientation") == Some("vertical");
    let color = rcx.cx.theme().border;
    if vertical {
        Separator::vertical().color(color).into_any_element()
    } else {
        Separator::horizontal().color(color).into_any_element()
    }
}

//! Layout: `Stack`, `Tabs`/`TabItem`, `Accordion`/`AccordionItem`, `Steps`/`StepsItem`,
//! `Separator`. (`Carousel` and `Modal` belong to other lanes.)

use gpui::{
    AnyElement, Div, IntoElement as _, ParentElement as _, SharedString, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{
    ActiveTheme as _, StyledExt as _,
    accordion::Accordion,
    h_flex,
    separator::Separator,
    tab::{Tab, TabBar},
    v_flex,
};
use openui_lang::Element;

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
    let row = props.str("direction") == Some("row");
    let wrap = props.bool("wrap").unwrap_or(false);
    // OpenUI swaps `between` for `start` in a wrapping row: uneven gutters otherwise.
    let justify = match props.str("justify") {
        Some("between") if wrap => "start",
        j => j.unwrap_or("start"),
    };
    let div = div()
        .flex()
        .w_full()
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
    let (container, flow) = flex(Props::of(el), "stretch");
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

/// Which section is open. Until someone picks one it follows the reply: while it streams, the
/// last section with content, where it stays once the reply ends; the first for a reply that
/// arrived whole.
#[derive(Default)]
struct Selection {
    value: Option<SharedString>,
    picked: bool,
}

impl Selection {
    fn follow(&mut self, sections: &[Section], streaming: bool) {
        if self.picked {
            return;
        }
        let present = |v: &SharedString| sections.iter().any(|s| &s.value == v);
        if streaming {
            // The section being written is the last one with content; sections whose content
            // is defined further down the reply don't take focus while still empty.
            if let Some(s) = sections.iter().rev().find(|s| !Props::of(s.el).list("content").is_empty()) {
                self.value = Some(s.value.clone());
            } else if !self.value.as_ref().is_some_and(present) {
                self.value = sections.first().map(|s| s.value.clone());
            }
        } else if !self.value.as_ref().is_some_and(present) {
            self.value = sections.first().map(|s| s.value.clone());
        }
    }
}

fn tabs(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let sections = sections(el);
    if sections.is_empty() {
        return gpui::Empty.into_any_element();
    }
    let streaming = rcx.streaming();
    let state = rcx.use_state(|_, _| Selection::default());
    let selected = state.update(rcx.cx, |s, _| {
        s.follow(&sections, streaming);
        s.value.clone()
    });
    let active = sections.iter().position(|s| Some(&s.value) == selected.as_ref()).unwrap_or(0);
    let values: Vec<SharedString> = sections.iter().map(|s| s.value.clone()).collect();
    let bar = TabBar::new(rcx.id("bar"))
        .underline()
        .selected_index(active)
        .children(sections.iter().map(|s| Tab::new().label(s.trigger.clone())))
        .on_click(move |ix, _, cx| {
            let value = values.get(*ix).cloned();
            state.update(cx, |s, cx| {
                s.value = value;
                s.picked = true;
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
    let streaming = rcx.streaming();
    let state = rcx.use_state(|_, _| Selection::default());
    let open = state.update(rcx.cx, |s, _| {
        s.follow(&sections, streaming);
        s.value.clone()
    });
    let values: Vec<SharedString> = sections.iter().map(|s| s.value.clone()).collect();
    let mut accordion = Accordion::new(rcx.id("accordion")).on_toggle_click(move |open, _, cx| {
        let value = open.first().and_then(|ix| values.get(*ix)).cloned();
        state.update(cx, |s, cx| {
            s.value = value;
            s.picked = true;
            cx.notify();
        });
    });
    for section in &sections {
        let is_open = Some(&section.value) == open.as_ref();
        // Closed sections aren't drawn, so their widgets don't hold state they can't show.
        let content = if is_open {
            rcx.enter(section.el, &format!("items.{}", section.index), |rcx| rcx.children(section.el, "content"))
        } else {
            Vec::new()
        };
        let title = section.trigger.clone();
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
    let details = props.text("details").map(|d| markdown(rcx, "details", d));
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

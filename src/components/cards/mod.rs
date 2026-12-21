//! Card blocks: `SnippetCardBlock`, `OverviewCardBlock`, `ContextCardBlock`,
//! `CompositeCardBlock`, `VisualCardBlock` and their `*Item`s, plus the inline pieces they're
//! built from (`parts`).
//!
//! A block lays its items out in a grid of OpenUI's column count, narrowing to two then one
//! column as its own width shrinks (`responsive`), or in a horizontal carousel. Columns are
//! fixed while items stream in, so an arriving card never moves the ones before it. A block with
//! an `action` makes each card clickable; the click runs the action with the card's details
//! appended (OpenUI's `withItemContext`).

mod parts;

use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, InteractiveElement as _, IntoElement as _, KeyDownEvent, ParentElement as _, Pixels,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, linear_color_stop,
    linear_gradient, prelude::FluentBuilder as _, px, rgba,
};
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex, tooltip::Tooltip, v_flex};
use openui_gpui_lang::{Element, Map, Plan, Step, Value};

use self::parts::HEAVY;
use super::data::media::picture;
use super::icon::icon_of;
use super::{markdown, status_color};
use crate::render::{Props, Registry, RenderCx, placeholder};

pub(crate) fn register(registry: &mut Registry) {
    parts::register(registry);
    registry
        .register("SnippetCardBlock", |el, rcx| block(el, rcx, &SNIPPET))
        .register("OverviewCardBlock", |el, rcx| block(el, rcx, &OVERVIEW))
        .register("ContextCardBlock", |el, rcx| block(el, rcx, &CONTEXT))
        .register("CompositeCardBlock", |el, rcx| block(el, rcx, &COMPOSITE))
        .register("VisualCardBlock", |el, rcx| block(el, rcx, &VISUAL))
        // Drawn by their blocks; standing alone they draw as one static card.
        .register("SnippetCardItem", |el, rcx| (SNIPPET.card)(el, 0, None, rcx))
        .register("OverviewCardItem", |el, rcx| (OVERVIEW.card)(el, 0, None, rcx))
        .register("ContextCardItem", |el, rcx| (CONTEXT.card)(el, 0, None, rcx))
        .register("CompositeCardItem", |el, rcx| (COMPOSITE.card)(el, 0, None, rcx))
        .register("VisualCardItem", |el, rcx| (VISUAL.card)(el, 0, None, rcx));
}

/// Draws item `index` of a block; `click` is the block's action when its cards are clickable.
type CardFn = fn(&Element, usize, Option<&Action>, &mut RenderCx) -> AnyElement;

/// One kind of card block, from OpenUI's `CardBlockLayout` settings for it.
struct Kind {
    card: CardFn,
    /// Cards per row at full width.
    columns: u16,
    /// Whether `layout="carousel"` is supported (`SnippetCardBlock` is grid-only).
    allow_carousel: bool,
    /// Card width in a carousel.
    carousel_width: f32,
    /// Height of a card whose statement hasn't streamed in yet.
    pending_height: f32,
}

const SNIPPET: Kind =
    Kind { card: snippet_card, columns: 2, allow_carousel: false, carousel_width: 280., pending_height: 58. };
const OVERVIEW: Kind =
    Kind { card: overview_card, columns: 3, allow_carousel: true, carousel_width: 240., pending_height: 96. };
const CONTEXT: Kind =
    Kind { card: context_card, columns: 3, allow_carousel: true, carousel_width: 280., pending_height: 96. };
const COMPOSITE: Kind =
    Kind { card: composite_card, columns: 2, allow_carousel: true, carousel_width: 320., pending_height: 160. };
const VISUAL: Kind =
    Kind { card: visual_card, columns: 3, allow_carousel: true, carousel_width: 320., pending_height: 280. };

fn block(el: &Element, rcx: &mut RenderCx, kind: &Kind) -> AnyElement {
    let props = Props::of(el);
    // Cards only act once the reply is complete, as in OpenUI's React renderer.
    let action = (props.get("action").is_some() && !rcx.streaming()).then(|| Action { plan: props.plan("action") });
    let mut cells = Vec::new();
    for (index, item) in props.list("items").iter().enumerate() {
        match item {
            Value::Element(item) => cells
                .push(rcx.enter(item, &format!("items.{index}"), |rcx| (kind.card)(item, index, action.as_ref(), rcx))),
            // A card written as its own statement further down the reply: hold its place.
            _ if rcx.streaming() => cells.push(pending_card(kind.pending_height, rcx)),
            _ => {}
        }
    }
    if cells.is_empty() {
        return if rcx.streaming() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() };
    }
    let gap = gap(props);
    if kind.allow_carousel && props.str("layout") == Some("carousel") {
        let width = px(kind.carousel_width);
        return div()
            .id(rcx.id("carousel"))
            .w_full()
            .flex()
            .gap(gap)
            .py_1()
            .overflow_x_scroll()
            .children(cells.into_iter().map(|cell| v_flex().flex_none().w(width).child(cell)))
            .into_any_element();
    }
    grid(rcx, kind.columns, props.bool("responsive").unwrap_or(true), gap, cells)
}

/// The block's `gap`: a number of pixels or a CSS length like `"16px"`; 12px by default.
fn gap(props: Props) -> Pixels {
    let n = match props.get("gap") {
        Some(Value::Num(n)) => Some(*n),
        Some(Value::Str(s)) => s.trim().trim_end_matches("px").trim().parse().ok(),
        _ => None,
    };
    px(n.filter(|n| n.is_finite() && *n >= 0.).unwrap_or(12.) as f32)
}

/// The width a block last laid out at, for its responsive column count.
#[derive(Default)]
struct Measured(Option<Pixels>);

/// Row balancing for 3-column card grids (React's `getRowConfiguration(count, 3)`):
/// `4 → [2, 2]`, `5 → [3, 2]`, `7 → [3, 2, 2]` so there is never an orphan card.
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

/// A grid of `columns` equal columns, fewer when the block is narrow (OpenUI's container
/// queries: two columns at 48rem, one at 30rem). 3-column grids balance rows via `rows_of`.
fn grid(rcx: &mut RenderCx, columns: u16, responsive: bool, gap: Pixels, cells: Vec<AnyElement>) -> AnyElement {
    let measured = rcx.use_state(|_, _| Measured::default());
    let columns = match measured.read(rcx.cx).0 {
        Some(w) if responsive && w <= px(480.) => 1,
        Some(w) if responsive && w <= px(768.) => columns.min(2),
        _ => columns,
    };
    let probe = canvas(
        move |bounds, _, cx| {
            measured.update(cx, |m, cx| {
                if m.0 != Some(bounds.size.width) {
                    m.0 = Some(bounds.size.width);
                    cx.notify();
                }
            })
        },
        |_, _, _, _| {},
    )
    .w_full()
    .h_0();
    let body = if columns == 3 {
        let row_sizes = rows_of(cells.len());
        let mut iter = cells.into_iter();
        v_flex()
            .w_full()
            .gap(gap)
            .children(
                row_sizes
                    .into_iter()
                    .map(|n| div().w_full().grid().grid_cols(n as u16).gap(gap).children(iter.by_ref().take(n))),
            )
            .into_any_element()
    } else {
        div().w_full().grid().grid_cols(columns).gap(gap).children(cells).into_any_element()
    };
    v_flex().w_full().child(body).child(probe).into_any_element()
}

fn pending_card(height: f32, rcx: &RenderCx) -> AnyElement {
    let theme = rcx.cx.theme();
    v_flex()
        .w_full()
        .h(px(height))
        .p(px(12.))
        .gap_2()
        .rounded(px(14.))
        .border_1()
        .border_color(theme.border)
        .child(placeholder().w(gpui::relative(0.6)))
        .child(placeholder().w(gpui::relative(0.4)))
        .into_any_element()
}

/// A block's `action`: run with the clicked card's details.
struct Action {
    plan: Option<Plan>,
}

type Trigger = Rc<dyn Fn(&mut App)>;

impl Action {
    /// Builds the `(label, plan)` for card `index` (props `card`) of a block of `noun`s.
    fn build_plan(
        &self,
        card: Props,
        index: usize,
        noun: &str,
        title: Option<String>,
        details: impl IntoIterator<Item = (&'static str, Option<Value>)>,
    ) -> (String, Plan) {
        let id = card.text("id").map(String::from);
        let label = title.or(id.clone()).unwrap_or_else(|| format!("{noun} {}", index + 1));
        let context: Map = [("itemIndex", Some(Value::Num(index as f64))), ("itemId", id.map(Value::Str))]
            .into_iter()
            .chain(details)
            .filter_map(|(k, v)| Some((k.into(), v?)))
            .collect();
        let suffix = format!("Selected item: {}", Value::Map(context).to_json());
        let plan = match self.plan.clone() {
            Some(mut plan) => {
                for step in &mut plan.steps {
                    if let Step::ToAssistant { context, .. } = step {
                        *context = Some(Value::Str(match context.take() {
                            None | Some(Value::Null) => suffix.clone(),
                            Some(Value::Str(s)) => format!("{s}\n{suffix}"),
                            Some(v) => format!("{}\n{suffix}", v.to_json()),
                        }));
                    }
                }
                plan
            }
            None => {
                Plan { steps: vec![Step::ToAssistant { message: label.clone(), context: Some(Value::Str(suffix)) }] }
            }
        };
        (label, plan)
    }

    /// A trigger closure for card `index` (used for both mouse click and Enter/Space activation).
    fn on_click(
        &self,
        rcx: &RenderCx,
        card: Props,
        index: usize,
        noun: &str,
        title: Option<String>,
        details: impl IntoIterator<Item = (&'static str, Option<Value>)>,
    ) -> Trigger {
        let (label, plan) = self.build_plan(card, index, noun, title, details);
        let handle = rcx.handle();
        let form = rcx.form().filter(|s| !s.is_empty()).map(SharedString::from);
        Rc::new(move |cx: &mut App| handle.act(&label, form.as_deref(), Some(&plan), cx))
    }
}

/// Makes `card` a keyboard-focusable button when its block has an action.
fn clickable(card: Div, click: Option<Trigger>, group: Option<SharedString>, rcx: &mut RenderCx) -> AnyElement {
    let Some(click) = click else { return card.into_any_element() };
    let focus = rcx.use_state(|_, cx| cx.focus_handle()).read(rcx.cx).clone();
    let focused = focus.is_focused(rcx.window);
    let theme = rcx.cx.theme();
    let hover = theme.foreground.opacity(0.03);
    let hover_border = theme.foreground.opacity(0.3);
    let on_click = click.clone();
    card.id(rcx.id("card"))
        .track_focus(&focus)
        .when_some(group, |c, g| c.group(g))
        .cursor_pointer()
        .border_color(if focused { theme.ring } else { theme.foreground.opacity(0.15) })
        .hover(move |s| s.bg(hover).border_color(hover_border))
        .on_click(move |_, _, cx| on_click(cx))
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                click(cx);
            }
        })
        .into_any_element()
}

fn card_tooltip(text: SharedString) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

/// Formats a hover tooltip for a snippet card side when its text is long enough to clip.
fn snippet_tooltip(primary: Option<String>, secondary: Option<String>, threshold: usize) -> Option<SharedString> {
    let p = primary.as_deref().unwrap_or_default().trim();
    let s = secondary.as_deref().unwrap_or_default().trim();
    if p.chars().count() <= threshold && s.chars().count() <= threshold {
        return None;
    }
    match (p.is_empty(), s.is_empty()) {
        (true, true) => None,
        (false, true) => Some(p.to_string().into()),
        (true, false) => Some(s.to_string().into()),
        (false, false) => Some(format!("{p} — {s}").into()),
    }
}

/// The common card surface: a faint fill inside a hairline border.
fn surface(rcx: &RenderCx, radius: f32) -> Div {
    let theme = rcx.cx.theme();
    v_flex()
        .w_full()
        .min_w_0()
        .flex_1()
        .rounded(px(radius))
        .border_1()
        .border_color(theme.border)
        .bg(theme.foreground.opacity(0.02))
}

fn chevron(rcx: &RenderCx) -> Icon {
    Icon::new(IconName::ChevronRight).size(px(14.)).text_color(rcx.cx.theme().muted_foreground)
}

/// A string prop of the element in `slot` of `item` (`lhs.title`), for click labels.
fn nested_text(item: Props, slot: &str, prop: &str) -> Option<String> {
    item.element(slot).and_then(|el| Props::of(el).text(prop)).map(Into::into)
}

/// Text for a click's details.
fn text(s: Option<impl Into<String>>) -> Option<Value> {
    s.map(|s| Value::Str(s.into()))
}

/// A copy of `el` with props replaced, as OpenUI's blocks size their children (`size: "xs"`).
fn with_props(el: &Element, set: &[(&str, &str)], remove: &[&str]) -> Element {
    let mut el = el.clone();
    for (name, value) in set {
        el.props.insert((*name).into(), Value::Str((*value).into()));
    }
    for name in remove {
        el.props.shift_remove(*name);
    }
    el
}

/// `el`'s prop `slot` rendered, or a placeholder `height` tall while it streams in.
fn slot(el: &Element, slot: &str, height: f32, rcx: &mut RenderCx) -> Option<AnyElement> {
    match Props::of(el).element(slot) {
        Some(child) => Some(rcx.render(child, slot)),
        None if rcx.streaming() && el.partial => Some(placeholder().h(px(height)).into_any_element()),
        None if rcx.streaming() => el.props.contains_key(slot).then(|| placeholder().h(px(height)).into_any_element()),
        None => None,
    }
}

fn snippet_card(el: &Element, index: usize, action: Option<&Action>, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let lhs = slot(el, "lhs", 36., rcx);
    // The value is drawn small and right-aligned, whatever size the model asked for.
    let rhs = props.element("rhs").map(|rhs| rcx.render(&with_props(rhs, &[("size", "xs")], &[]), "rhs"));
    let rhs = rhs.or_else(|| action.is_some().then(|| chevron(rcx).into_any_element()));
    let lhs_title = nested_text(props, "lhs", "title");
    let lhs_subtitle = nested_text(props, "lhs", "subtitle");
    let rhs_value = nested_text(props, "rhs", "value");
    let rhs_subtext = nested_text(props, "rhs", "subtext");
    let lhs_tip = snippet_tooltip(lhs_title.clone(), lhs_subtitle.clone(), 24);
    let rhs_tip = snippet_tooltip(rhs_value.clone(), rhs_subtext, 16);
    let click = action.map(|a| {
        a.on_click(
            rcx,
            props,
            index,
            "Snippet card",
            lhs_title.clone(),
            [("itemTitle", text(lhs_title)), ("itemSubtitle", text(lhs_subtitle)), ("itemValue", text(rhs_value))],
        )
    });
    let card = surface(rcx, 14.)
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .p(px(10.))
        .child(
            div()
                .id(rcx.id("lhs"))
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .when_some(lhs_tip, |d, tip| d.tooltip(card_tooltip(tip)))
                .children(lhs),
        )
        .children(rhs.map(|rhs| {
            div()
                .id(rcx.id("rhs"))
                .flex_none()
                .max_w(gpui::relative(0.5))
                .ml_3()
                .overflow_hidden()
                .text_right()
                .whitespace_nowrap()
                .text_ellipsis()
                .when_some(rhs_tip, |d, tip| d.tooltip(card_tooltip(tip)))
                .child(rhs)
        }));
    clickable(card, click, None, rcx)
}

fn overview_click_plan(action: &Action, props: Props, index: usize) -> (String, Plan) {
    let title = nested_text(props, "top", "title").or_else(|| nested_text(props, "top", "value"));
    let subtitle = nested_text(props, "top", "subtitle").or_else(|| nested_text(props, "top", "subtext"));
    action.build_plan(
        props,
        index,
        "Overview card",
        title.clone(),
        [
            ("itemTitle", text(title)),
            ("itemSubtitle", text(subtitle)),
            ("itemMetricValue", text(nested_text(props, "bottom", "value"))),
        ],
    )
}

fn overview_card(el: &Element, index: usize, action: Option<&Action>, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let top = slot(el, "top", 36., rcx);
    let bottom = slot(el, "bottom", 24., rcx);
    let click = action.map(|a| {
        let (label, plan) = overview_click_plan(a, props, index);
        let handle = rcx.handle();
        let form = rcx.form().filter(|s| !s.is_empty()).map(SharedString::from);
        Rc::new(move |cx: &mut App| handle.act(&label, form.as_deref(), Some(&plan), cx)) as Trigger
    });
    let top_row = h_flex()
        .w_full()
        .items_start()
        .justify_between()
        .gap_2()
        .child(div().flex_1().min_w_0().min_h(px(24.)).children(top))
        .when(click.is_some(), |r| r.child(chevron(rcx)));
    let card =
        surface(rcx, 14.).min_w(px(158.)).p(px(10.)).justify_between().gap(px(18.)).child(top_row).children(bottom);
    clickable(card, click, None, rcx)
}

/// A `Tag` as card blocks draw it: small, and dark glass over a photo.
fn card_tag(tag: &Element, on_image: bool, rcx: &RenderCx) -> Option<Div> {
    let props = Props::of(tag);
    let text = props.text("text")?;
    let theme = rcx.cx.theme();
    let (bg, fg) = match status_color(props.str("variant"), rcx.cx) {
        _ if on_image => (rgba(0x00000066).into(), gpui::white()),
        Some(c) => (c.opacity(0.12), c),
        None => (theme.foreground.opacity(0.06), theme.foreground),
    };
    let icon = props.element("icon").and_then(|i| icon_of(i, rcx.cx)).map(|i| i.size(px(14.)));
    Some(
        h_flex()
            .h(px(24.))
            .px(px(6.))
            .gap_1()
            .rounded(px(6.))
            .bg(bg)
            .text_color(fg)
            .text_size(px(14.))
            .children(icon)
            .child(div().truncate().child(text)),
    )
}

fn context_card(el: &Element, index: usize, action: Option<&Action>, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let theme = rcx.cx.theme();
    let image = props.str("bgImageSrc").filter(|s| !s.is_empty());
    let on_image = image.is_some();
    let title_text = match props.get("title") {
        Some(Value::Str(s)) => Some(s.clone()),
        Some(Value::Element(tag)) => Props::of(tag).text("text").map(String::from),
        _ => None,
    };
    let title = match props.get("title") {
        Some(Value::Str(s)) if !s.is_empty() => Some(
            div()
                .text_size(px(14.))
                .text_color(if on_image { gpui::white().opacity(0.7) } else { theme.muted_foreground })
                .child(s.clone())
                .into_any_element(),
        ),
        Some(Value::Element(tag)) => card_tag(tag, on_image, rcx).map(|t| t.into_any_element()),
        _ => None,
    };
    let body = props.text("body").map(|b| {
        div()
            .text_size(px(16.))
            .font_weight(HEAVY)
            .when(on_image, |d| d.text_color(gpui::white()))
            .child(markdown(rcx, "body", b))
    });
    let click = action.map(|a| {
        a.on_click(
            rcx,
            props,
            index,
            "Context card",
            title_text.clone().filter(|t| !t.is_empty()),
            [
                ("itemTitle", text(title_text)),
                ("itemBody", text(props.text("body"))),
                ("itemBgColor", text(props.text("bgColor"))),
                ("itemBgImageSrc", text(image)),
                ("itemBgImageAlt", text(props.text("bgImageAlt"))),
            ],
        )
    });
    let theme = rcx.cx.theme();
    let fill = match props.str("bgColor") {
        Some("gray") => theme.foreground.opacity(0.05),
        _ => theme.foreground.opacity(0.03),
    };
    let top = h_flex()
        .w_full()
        .items_start()
        .justify_between()
        .gap_2()
        .min_h(px(24.))
        .children(title)
        .when(click.is_some(), |r| r.child(chevron(rcx).when(on_image, |c| c.text_color(gpui::white()))));
    let bg_alt = props.text("bgImageAlt").filter(|s| !s.is_empty());
    let hover_group = (on_image && click.is_some()).then(|| rcx.group("card"));
    let content = v_flex().relative().flex_1().justify_between().gap(px(18.)).child(top).children(body);
    let backdrop = image.map(|src| {
        div()
            .absolute()
            .inset_0()
            .child(picture(Some(src), !(el.partial && rcx.streaming()), bg_alt, rcx).size_full())
            .child(div().absolute().inset_0().bg(rgba(0x00000073)))
            .when_some(hover_group.clone(), |b, g| {
                b.child(div().absolute().inset_0().group_hover(g, |s| s.bg(gpui::white().opacity(0.08))))
            })
    });
    let card = v_flex()
        .relative()
        .w_full()
        .min_w(px(196.))
        .flex_1()
        .p(px(12.))
        .rounded(px(12.))
        .overflow_hidden()
        .bg(fill)
        .children(backdrop)
        .child(content);
    clickable(card, click, hover_group, rcx)
}

/// What OpenUI resizes inside a composite card so it fits: small text, short charts,
/// compact lists and tags, small buttons.
fn fitted(child: &Element, in_body: bool) -> Element {
    match child.name.as_str() {
        "Text" | "BoldText" if in_body => with_props(child, &[("size", "xs")], &[]),
        "AreaChart" | "BarChart" | "LineChart" => {
            let mut el = child.clone();
            el.props.insert("height".into(), Value::Num(180.));
            el
        }
        "ListBlock" => with_props(child, &[("size", "small")], &[]),
        "EntityList" => with_props(child, &[("size", "small")], &["header", "footer"]),
        "TagBlock" => with_props(child, &[("size", "sm")], &[]),
        "Button" => with_props(child, &[("size", "small")], &[]),
        _ => child.clone(),
    }
}

fn composite_card(el: &Element, index: usize, action: Option<&Action>, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let header = slot(el, "header", 36., rcx);
    let body: Vec<AnyElement> = props
        .list("body")
        .iter()
        .enumerate()
        .filter_map(|(i, v)| match v {
            Value::Element(child) => Some(rcx.render(&fitted(child, true), &format!("body.{i}"))),
            _ => None,
        })
        .collect();
    let footer = match props.get("footer") {
        Some(Value::Map(footer)) => {
            let footer = Props(footer);
            let mut parts = Vec::new();
            for name in ["price", "button"] {
                if let Some(child) = footer.element(name) {
                    parts.push(rcx.render(&fitted(child, false), &format!("footer.{name}")));
                }
            }
            parts
        }
        _ => Vec::new(),
    };
    let click = action.map(|a| {
        let header_text = |keys: &[&str]| keys.iter().find_map(|k| nested_text(props, "header", k));
        let title = header_text(&["title", "value"]);
        let alt = header_text(&["alt"]);
        let footer = match props.get("footer") {
            Some(Value::Map(f)) => Some(Props(f)),
            _ => None,
        };
        let footer_text =
            |slot: &str, prop: &str| footer.and_then(|f| f.element(slot)).and_then(|e| Props::of(e).text(prop));
        a.on_click(
            rcx,
            props,
            index,
            "Composite card",
            title.clone().or(alt.clone()),
            [
                ("itemHeaderTitle", text(title)),
                ("itemHeaderSubtitle", text(header_text(&["subtitle", "subtext"]))),
                ("itemHeaderAlt", text(alt)),
                ("itemBodyCount", Some(Value::Num(props.list("body").len() as f64))),
                ("itemFooterPrice", text(footer_text("price", "value"))),
                ("itemFooterButtonLabel", text(footer_text("button", "label"))),
            ],
        )
    });
    let has_body = !body.is_empty();
    let has_footer = !footer.is_empty();
    let card = surface(rcx, 16.)
        .min_w(px(240.))
        .p(px(12.))
        .gap_3()
        .children(header.map(|h| v_flex().flex_none().gap_3().child(h)))
        .when(has_body, |c| c.child(v_flex().flex_1().gap_3().children(body)))
        .when(has_footer, |c| c.child(div().mt_auto().flex().flex_col().gap_2().children(footer)));
    clickable(card, click, None, rcx)
}

fn visual_click_plan(action: &Action, props: Props, index: usize) -> (String, Plan) {
    let body_value = nested_text(props, "body", "value").filter(|s| !s.is_empty());
    let body_subtext = nested_text(props, "body", "subtext");
    let tag_text = nested_text(props, "tag", "text").filter(|s| !s.is_empty());
    let image = props.str("bgImageSrc");
    let label = body_value.clone().or_else(|| tag_text.clone());
    action.build_plan(
        props,
        index,
        "Visual card",
        label,
        [
            ("itemTag", text(tag_text)),
            ("itemBody", text(body_value)),
            ("itemBodySubtext", text(body_subtext)),
            ("itemBgImageSrc", text(image)),
            ("itemBgImageAlt", text(props.text("bgImageAlt"))),
        ],
    )
}

fn visual_card(el: &Element, index: usize, action: Option<&Action>, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let tag = props.element("tag").and_then(|t| card_tag(t, true, rcx));
    let body = slot(el, "body", 20., rcx);
    let image = props.str("bgImageSrc");
    let bg_alt = props.text("bgImageAlt").filter(|s| !s.is_empty());
    let click = action.map(|a| {
        let (label, plan) = visual_click_plan(a, props, index);
        let handle = rcx.handle();
        let form = rcx.form().filter(|s| !s.is_empty()).map(SharedString::from);
        Rc::new(move |cx: &mut App| handle.act(&label, form.as_deref(), Some(&plan), cx)) as Trigger
    });
    let hover_group = click.is_some().then(|| rcx.group("card"));
    let theme = rcx.cx.theme();
    let shade = linear_gradient(180., linear_color_stop(rgba(0x0000001f), 0.), linear_color_stop(rgba(0x0000008f), 1.));
    let backdrop = div()
        .absolute()
        .inset_0()
        .child(picture(image, !(el.partial && rcx.streaming()), bg_alt, rcx).size_full())
        .child(div().absolute().inset_0().bg(shade))
        .when_some(hover_group.clone(), |b, g| {
            b.child(div().absolute().inset_0().group_hover(g, |s| s.bg(gpui::white().opacity(0.08))))
        });
    let go = click.is_some().then(|| {
        div()
            .p_1()
            .rounded(px(6.))
            .bg(rgba(0x00000066))
            .child(Icon::new(IconName::ChevronRight).size(px(16.)).text_color(gpui::white()))
    });
    let top = h_flex()
        .relative()
        .w_full()
        .min_h(px(24.))
        .p(px(12.))
        .items_start()
        .justify_between()
        .children(tag)
        .children(go);
    let bottom = body.map(|b| {
        div()
            .relative()
            // After `m`: it would reset the top margin.
            .m(px(12.))
            .mt_auto()
            .px(px(10.))
            .py(px(8.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(b)
    });
    let card = v_flex()
        .relative()
        .w_full()
        .min_w_0()
        .flex_1()
        .min_h(px(280.))
        .rounded(px(16.))
        .overflow_hidden()
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .child(backdrop)
        .child(top)
        .children(bottom);
    clickable(card, click, hover_group, rcx)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn elem(name: &str, props: Vec<(&str, Value)>) -> Element {
        Element {
            name: name.into(),
            props: props.into_iter().map(|(k, v)| (k.into(), v)).collect(),
            statement: None,
            partial: false,
            dynamic: false,
        }
    }

    fn context_str(plan: &Plan) -> String {
        match &plan.steps[0] {
            Step::ToAssistant { context: Some(Value::Str(s)), .. } => s.clone(),
            other => panic!("unexpected step: {other:?}"),
        }
    }

    #[test]
    fn overview_card_click_context_keys() {
        let top = elem(
            "IconText",
            vec![("title", Value::Str("Revenue".into())), ("subtitle", Value::Str("Q4 actual".into()))],
        );
        let bottom = elem("MetricIndicatorInline", vec![("value", Value::Str("$4.2M".into()))]);
        let item = elem(
            "OverviewCardItem",
            vec![
                ("id", Value::Str("rev".into())),
                ("top", Value::Element(Arc::new(top))),
                ("bottom", Value::Element(Arc::new(bottom))),
            ],
        );
        let action = Action { plan: None };
        let (label, plan) = overview_click_plan(&action, Props::of(&item), 0);
        assert_eq!(label, "Revenue");
        let ctx = context_str(&plan);
        assert!(ctx.contains("\"itemTitle\":\"Revenue\""), "{ctx}");
        assert!(ctx.contains("\"itemSubtitle\":\"Q4 actual\""), "{ctx}");
        assert!(ctx.contains("\"itemMetricValue\":\"$4.2M\""), "{ctx}");
        assert!(!ctx.contains("\"itemValue\""), "should use itemMetricValue, not itemValue: {ctx}");
    }

    #[test]
    fn visual_card_click_context_keys_and_label_fallback() {
        let body = elem(
            "BoldText",
            vec![("value", Value::Str("Alfama".into())), ("subtext", Value::Str("Historic hill".into()))],
        );
        let tag = elem("Tag", vec![("text", Value::Str("Walk".into()))]);
        let item = elem(
            "VisualCardItem",
            vec![
                ("id", Value::Str("v1".into())),
                ("tag", Value::Element(Arc::new(tag.clone()))),
                ("body", Value::Element(Arc::new(body))),
                ("bgImageSrc", Value::Str("https://example.com/a.jpg".into())),
                ("bgImageAlt", Value::Str("Tram in Alfama".into())),
            ],
        );
        let action = Action { plan: None };
        let (label, plan) = visual_click_plan(&action, Props::of(&item), 1);
        assert_eq!(label, "Alfama");
        let ctx = context_str(&plan);
        assert!(ctx.contains("\"itemBody\":\"Alfama\""), "{ctx}");
        assert!(ctx.contains("\"itemBodySubtext\":\"Historic hill\""), "{ctx}");
        assert!(ctx.contains("\"itemTag\":\"Walk\""), "{ctx}");
        assert!(!ctx.contains("\"itemTitle\""), "should use itemBody, not itemTitle: {ctx}");

        // Fallback label order: bodyValue || tagText || id || "Visual card N"
        let no_body =
            elem("VisualCardItem", vec![("id", Value::Str("v2".into())), ("tag", Value::Element(Arc::new(tag)))]);
        let (label, _) = visual_click_plan(&action, Props::of(&no_body), 2);
        assert_eq!(label, "Walk");

        let only_id = elem("VisualCardItem", vec![("id", Value::Str("v3".into()))]);
        let (label, _) = visual_click_plan(&action, Props::of(&only_id), 3);
        assert_eq!(label, "v3");
    }

    #[test]
    fn three_column_grid_row_balancing() {
        assert_eq!(rows_of(0), Vec::<usize>::new());
        assert_eq!(rows_of(1), vec![1]);
        assert_eq!(rows_of(2), vec![2]);
        assert_eq!(rows_of(3), vec![3]);
        assert_eq!(rows_of(4), vec![2, 2]);
        assert_eq!(rows_of(5), vec![3, 2]);
        assert_eq!(rows_of(6), vec![3, 3]);
        assert_eq!(rows_of(7), vec![3, 2, 2]);
    }
}

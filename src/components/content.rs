//! Content: `Card`, `CardHeader`, `TextContent`, `MarkDownRenderer`, `Callout`, `TextCallout`,
//! `CodeBlock`, `InlineHeader`, `Image`. (`ImageBlock` and `ImageGallery` belong to another
//! lane.)

use std::time::Duration;

use gpui::{
    AnyElement, Hsla, IntoElement as _, ObjectFit, ParentElement as _, Styled as _, StyledImage as _, Task, div, img,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, StyledExt as _,
    alert::{Alert, AlertVariant},
    h_flex, v_flex,
};
use openui_lang::{Element, Value};

use super::layout::flex;
use super::markdown;
use crate::render::{Flow, Props, Registry, RenderCx, placeholder};

pub(crate) fn register(registry: &mut Registry) {
    registry
        .register("Card", card)
        .register("CardHeader", card_header)
        .register("TextContent", text_content)
        .register("MarkDownRenderer", markdown_renderer)
        .register("Callout", callout)
        .register("TextCallout", text_callout)
        .register("CodeBlock", code_block)
        .register("InlineHeader", inline_header)
        .register("Image", image);
}

/// The container look shared by `Card` and `MarkDownRenderer`: `card` is outlined, `sunk` a
/// recessed panel, `clear` bare.
fn surface(variant: Option<&str>, rcx: &RenderCx) -> gpui::Div {
    let theme = rcx.cx.theme();
    let d = div().w_full();
    match variant {
        Some("clear") => d,
        Some("sunk") => d.p(px(18.)).rounded(theme.radius_lg).bg(theme.muted).border_1().border_color(theme.border),
        _ => d.p(px(18.)).rounded(theme.radius_lg).bg(theme.background).border_1().border_color(theme.border),
    }
}

fn card(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let (layout, flow) = flex(props, "stretch");
    // Cards share a row's width; in a wrapping row they keep enough to stay readable.
    let sizing = rcx.flow();
    let children = rcx.with_flow(flow, |rcx| rcx.children(el, "children"));
    let surface = surface(props.str("variant"), rcx);
    surface
        .map(|d| match sizing {
            Flow::Column => d,
            Flow::Row => d.flex_1().min_w_0(),
            Flow::WrapRow => d.flex_1().min_w(px(180.)),
        })
        .child(layout.children(children))
        .into_any_element()
}

fn card_header(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let muted = rcx.cx.theme().muted_foreground;
    v_flex()
        .gap_1()
        .children(props.text("title").map(|t| div().text_lg().font_semibold().child(t)))
        .children(props.text("subtitle").map(|s| div().text_sm().text_color(muted).child(s)))
        .into_any_element()
}

fn text_content(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    // Text worked out from data not yet arrived (`"" + stats.open`) is empty mid-stream.
    let Some(text) = props.text("text").filter(|t| !t.is_empty() || !rcx.loading()) else {
        return if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() };
    };
    let body = markdown(rcx, "text", text);
    div()
        .w_full()
        .map(|d| match props.str("size") {
            Some("small") => d.text_sm(),
            Some("small-heavy") => d.text_sm().font_semibold(),
            Some("large") => d.text_lg(),
            Some("large-heavy") => d.text_xl().font_semibold(),
            _ => d,
        })
        .child(body)
        .into_any_element()
}

fn markdown_renderer(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let Some(text) = props.text("textMarkdown") else {
        return if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() };
    };
    let body = markdown(rcx, "markdown", text);
    surface(Some(props.str("variant").unwrap_or("clear")), rcx).child(body).into_any_element()
}

/// Dismisses a `Callout` bound to `$visible` three seconds after it shows, as OpenUI does.
struct AutoDismiss(Option<Task<()>>);

fn callout(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let binding = props.binding("visible").map(str::to_string);
    let visible = match rcx.bound(el, "visible") {
        _ if binding.is_none() => true,
        Value::Bool(b) => b,
        Value::Str(s) => s == "true",
        _ => false,
    };
    if let Some(name) = binding {
        let timer = rcx.use_state(|_, _| AutoDismiss(None));
        let running = timer.read(rcx.cx).0.is_some();
        if visible && !running {
            let handle = rcx.handle();
            let task = rcx.cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                cx.update(|cx| handle.write(&name, Value::Bool(false), cx));
            });
            timer.update(rcx.cx, |t, _| t.0 = Some(task));
        } else if !visible && running {
            timer.update(rcx.cx, |t, _| t.0 = None);
        }
    }
    if !visible {
        return gpui::Empty.into_any_element();
    }
    let variant = match props.str("variant") {
        Some("info") => AlertVariant::Info,
        Some("warning") => AlertVariant::Warning,
        Some("error") => AlertVariant::Error,
        Some("success") => AlertVariant::Success,
        _ => AlertVariant::Default,
    };
    let description = props.text("description").unwrap_or_default();
    let mut alert = Alert::new(rcx.id("alert"), markdown(rcx, "description", description)).with_variant(variant);
    if let Some(title) = props.text("title") {
        alert = alert.title(title);
    }
    alert.into_any_element()
}

fn text_callout(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let theme = rcx.cx.theme();
    let accent: Hsla = match props.str("variant") {
        Some("info") => theme.info,
        Some("warning") => theme.warning,
        Some("success") => theme.success,
        Some("danger") => theme.danger,
        _ => theme.foreground,
    };
    let title_color = if props.str("variant").is_some_and(|v| v != "neutral") { accent } else { theme.foreground };
    let title = props.text("title").map(|t| div().font_semibold().text_color(title_color).child(t));
    let description = props.text("description").map(|d| markdown(rcx, "description", d));
    v_flex()
        .w_full()
        .px_4()
        .gap_0p5()
        .border_l_2()
        .border_color(accent)
        .children(title)
        .children(description)
        .into_any_element()
}

fn code_block(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let Some(code) = props.text("codeString") else {
        return if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() };
    };
    let language = props.str("language").unwrap_or_default();
    // A fence longer than any backtick run in the code, so the code can't close it.
    let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let source = format!("{fence}{language}\n{code}\n{fence}");
    // Code shows as written: no per-word fade.
    gpui_component::text::TextView::markdown(rcx.id("code"), source).selectable(true).w_full().into_any_element()
}

fn inline_header(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let muted = rcx.cx.theme().muted_foreground;
    v_flex()
        .gap_0p5()
        .children(props.text("heading").map(|h| div().font_semibold().child(h)))
        .children(props.text("description").map(|d| div().text_sm().text_color(muted).child(d)))
        .into_any_element()
}

fn image(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let alt = props.text("alt").unwrap_or_default();
    let theme = rcx.cx.theme();
    let frame = |content: AnyElement| {
        div().w_full().rounded(theme.radius_lg).overflow_hidden().bg(theme.muted).child(content).into_any_element()
    };
    let muted = theme.muted_foreground;
    let caption = move || {
        h_flex().h(px(160.)).w_full().justify_center().text_sm().text_color(muted).child(alt.clone()).into_any_element()
    };
    // A URL still streaming in would fetch every prefix of itself: wait for the whole of it.
    match props.str("src").filter(|s| !s.is_empty() && !(el.partial && rcx.streaming())) {
        Some(src) => frame(
            img(src.to_string())
                .w_full()
                .max_h(px(360.))
                .object_fit(ObjectFit::Cover)
                .with_loading(|| placeholder().h(px(160.)).into_any_element())
                .with_fallback(caption)
                .into_any_element(),
        ),
        None => frame(caption()),
    }
}

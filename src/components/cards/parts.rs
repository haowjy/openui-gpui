//! The inline pieces card blocks are built from: `Text`, `BoldText`, `IconText`, `ImageText`,
//! `ImageTextLarge`, `MetricIndicatorInline`, `MetricIndicatorWithStrikethrough`. Each also
//! renders standalone. Sizes follow OpenUI's `TextBlock` type scale.

use std::sync::Arc;

use gpui::{
    AnyElement, Div, FontFeatures, FontWeight, Hsla, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use openui_gpui_lang::{Element, Value};

use super::super::data::media::picture;
use super::super::icon::icon_of;
use super::super::{markdown, status_color};
use crate::render::{Props, Registry, RenderCx, placeholder};

pub(super) fn register(registry: &mut Registry) {
    registry
        .register("Text", text)
        .register("BoldText", bold_text)
        .register("IconText", icon_text)
        .register("ImageText", image_text)
        .register("ImageTextLarge", image_text_large)
        .register("MetricIndicatorInline", metric_inline)
        .register("MetricIndicatorWithStrikethrough", metric_strikethrough);
}

/// OpenUI's medium weight (`"wght" 560`), between Medium and Semibold.
pub(super) const HEAVY: FontWeight = FontWeight(560.);

/// Tabular figures, for `variant: "number"` values that line up in a column of cards.
fn tabular(d: Div) -> Div {
    d.font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
}

/// A line of plain text at `size` and `weight`, in the inherited colour.
fn line(text: impl Into<SharedString>, size: f32, weight: FontWeight) -> Div {
    div().min_w_0().text_size(px(size)).line_height(px(size * 1.5)).font_weight(weight).child(text.into())
}

/// A line of inline markdown at `size` and `weight`, inheriting the parent's colour.
fn md_line(rcx: &mut RenderCx, part: &str, text: impl Into<SharedString>, size: f32, weight: FontWeight) -> Div {
    div().min_w_0().text_size(px(size)).line_height(px(size * 1.5)).font_weight(weight).child(markdown(rcx, part, text))
}

/// `subtextVariant: "metric"` colours a leading `+`/`-` green/red.
fn metric_tone(props: Props, subtext: &str, rcx: &RenderCx) -> Option<Hsla> {
    if props.str("subtextVariant") != Some("metric") {
        return None;
    }
    let theme = rcx.cx.theme();
    match subtext.chars().next() {
        Some('+') => Some(theme.success),
        Some('-' | '−') => Some(theme.danger),
        _ => None,
    }
}

/// `Text` and `BoldText`: a value line and an optional subtext line under it. Lines stretch to
/// the block's width so a parent's `text_right` aligns them (snippet card values).
fn text_line(el: &Element, rcx: &mut RenderCx, weight: FontWeight) -> AnyElement {
    let props = Props::of(el);
    let Some(value) = props.text("value") else {
        return if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() };
    };
    let (primary, secondary) = match props.str("size") {
        Some("xs") => (14., 14.),
        Some("md") => (16., 16.),
        Some("lg") => (18., 16.),
        _ => (16., 14.),
    };
    let number = props.str("variant") == Some("number");
    let subtext = props.text("subtext").filter(|s| !s.is_empty());
    let muted = rcx.cx.theme().muted_foreground;
    let subtext = subtext.map(|s| {
        let tone = metric_tone(props, &s, rcx).unwrap_or(muted);
        md_line(rcx, "subtext", s, secondary, FontWeight::NORMAL).text_color(tone).when(number, tabular)
    });
    v_flex()
        .min_w_0()
        .child(md_line(rcx, "value", value, primary, weight).when(number, tabular))
        .children(subtext)
        .into_any_element()
}

fn text(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    text_line(el, rcx, FontWeight::NORMAL)
}

fn bold_text(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    text_line(el, rcx, HEAVY)
}

/// Title and subtitle beside (or under) an icon or thumbnail. Horizontal titles are small and
/// heavy; vertical ones are body size, heavy when `bold`.
fn title_block(props: Props, rcx: &mut RenderCx) -> Div {
    let horizontal = props.str("layout") != Some("vertical");
    let bold = props.bool("bold").unwrap_or(false);
    let (size, weight) = match (horizontal, bold) {
        (true, _) => (14., HEAVY),
        (false, true) => (16., HEAVY),
        (false, false) => (16., FontWeight::NORMAL),
    };
    let muted = rcx.cx.theme().muted_foreground;
    v_flex()
        .flex_1()
        .min_w_0()
        .child(md_line(rcx, "title", props.text("title").unwrap_or_default(), size, weight))
        .children(
            props
                .text("subtitle")
                .filter(|s| !s.is_empty())
                .map(|s| md_line(rcx, "subtitle", s, 14., FontWeight::NORMAL).text_color(muted)),
        )
}

/// A side-by-side (`horizontal`) or stacked (`vertical`) media + text row.
fn media_row(props: Props, media: Div, text: Div, center: bool) -> AnyElement {
    if props.str("layout") == Some("vertical") {
        v_flex().w_full().min_w_0().items_start().gap_3().child(media).child(text).into_any_element()
    } else {
        h_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .map(|d| if center { d.items_center() } else { d.items_start() })
            .child(media)
            .child(text)
            .into_any_element()
    }
}

/// The tinted square an `IconText` icon sits in (OpenUI's `IconTag`, size `l`). It holds its
/// size while the icon's name is still streaming.
pub(super) fn icon_badge(icon: Option<&Element>, variant: Option<&str>, rcx: &RenderCx) -> Div {
    let theme = rcx.cx.theme();
    let (bg, fg) = match (variant, status_color(variant, rcx.cx)) {
        (Some("inverted"), _) => (theme.foreground, theme.background),
        (_, Some(c)) => (c.opacity(0.12), c),
        (_, None) => (theme.foreground.opacity(0.05), theme.foreground),
    };
    let glyph = icon.and_then(|i| icon_of(i, rcx.cx)).map(|i| i.size(px(16.)).text_color(fg));
    h_flex().flex_none().size(px(36.)).justify_center().rounded(px(8.)).bg(bg).children(glyph)
}

fn icon_text(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let badge = icon_badge(props.element("icon"), props.str("iconVariant"), rcx);
    let horizontal = props.str("layout") != Some("vertical");
    // The badge's top lines up with the title's cap height.
    let badge = badge.when(horizontal, |b| b.mt(px(2.)));
    media_row(props, badge, title_block(props, rcx), false)
}

fn image_text(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let size = props.num("imageSize").filter(|n| *n > 0.).map_or(40., |n| n as f32);
    let alt = props.text("alt").filter(|s| !s.is_empty()).or_else(|| props.text("title").filter(|s| !s.is_empty()));
    let thumb = picture(props.str("src"), !(el.partial && rcx.streaming()), alt, rcx)
        .flex_none()
        .size(px(size))
        .rounded(px(8.));
    let horizontal = props.str("layout") != Some("vertical");
    let text = title_block(props, rcx).when(horizontal, |t| t.pt(px(2.)));
    media_row(props, thumb, text, true)
}

fn image_text_large(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let alt = props.text("alt").filter(|s| !s.is_empty()).or_else(|| props.text("title").filter(|s| !s.is_empty()));
    let banner =
        picture(props.str("src"), !(el.partial && rcx.streaming()), alt, rcx).w_full().h(px(180.)).rounded(px(8.));
    let muted = rcx.cx.theme().muted_foreground;
    v_flex()
        .w_full()
        .min_w_0()
        .gap_3()
        .child(banner)
        .child(
            v_flex()
                .min_w_0()
                .child(md_line(rcx, "title", props.text("title").unwrap_or_default(), 16., HEAVY))
                .children(
                    props
                        .text("subtitle")
                        .filter(|s| !s.is_empty())
                        .map(|s| md_line(rcx, "subtitle", s, 14., FontWeight::NORMAL).text_color(muted)),
                ),
        )
        .into_any_element()
}

/// A metric's trend, `+12%` in green or `-3%` in red; `None` until both halves have streamed.
fn trend(props: Props, rcx: &RenderCx) -> Option<Div> {
    let Some(Value::Map(trend)) = props.get("trend") else { return None };
    let up = match trend.get("direction")?.as_str()? {
        "up" => true,
        "down" => false,
        _ => return None,
    };
    let value = Props(trend).text("value")?;
    let theme = rcx.cx.theme();
    let color = if up { theme.success } else { theme.danger };
    Some(tabular(line(format!("{}{value}%", if up { "+" } else { "-" }), 14., FontWeight::NORMAL)).text_color(color))
}

fn metric_value(props: Props) -> Option<Div> {
    props.text("value").map(|v| tabular(line(v, 16., HEAVY)))
}

fn metric_inline(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let Some(value) = metric_value(props) else {
        return if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() };
    };
    let muted = rcx.cx.theme().muted_foreground;
    h_flex()
        .w_full()
        .flex_wrap()
        .items_baseline()
        .gap_1()
        .child(value)
        .children(trend(props, rcx))
        .children(
            props.text("subtext").filter(|s| !s.is_empty()).map(|s| line(s, 14., FontWeight::NORMAL).text_color(muted)),
        )
        .into_any_element()
}

fn metric_strikethrough(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let Some(value) = metric_value(props) else {
        return if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() };
    };
    let muted = rcx.cx.theme().muted_foreground;
    let previous =
        props.text("previousValue").map(|p| tabular(line(p, 14., FontWeight::NORMAL)).text_color(muted).line_through());
    v_flex()
        .w_full()
        .gap_0p5()
        .child(
            h_flex()
                .flex_wrap()
                .items_baseline()
                .gap(px(6.))
                .child(value)
                .children(previous)
                .children(trend(props, rcx)),
        )
        .children(
            props.text("subtext").filter(|s| !s.is_empty()).map(|s| line(s, 14., FontWeight::NORMAL).text_color(muted)),
        )
        .into_any_element()
}

//! Media: `ImageBlock`, `ImageGallery` (a grid that opens a full-size preview) and
//! `Carousel` (a row of cards that scrolls a card at a time).

use gpui::{
    AnyElement, Div, FocusHandle, InteractiveElement as _, IntoElement as _, KeyDownEvent, ObjectFit,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, div, img,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    carousel::{Carousel, CarouselContent, CarouselItem, CarouselNext, CarouselPrevious, CarouselState},
    h_flex, v_flex,
};
use openui_gpui_lang::{Element, Value};

use super::modal::overlay;
use crate::render::{Props, Registry, RenderCx, placeholder};

pub(super) fn register(registry: &mut Registry) {
    registry.register("ImageBlock", image_block).register("ImageGallery", image_gallery).register("Carousel", carousel);
}

/// An image filling its box, with a pulsing placeholder while it loads and `alt` (or nothing)
/// if it can't or there is no `src`. `ready` is false while the URL may still be streaming in:
/// every prefix of it would be fetched otherwise.
pub(crate) fn picture(src: Option<&str>, ready: bool, alt: Option<SharedString>, rcx: &RenderCx) -> Div {
    picture_fit(src, ready, alt, ObjectFit::Cover, rcx)
}

/// [`picture`], scaled as `fit` says.
fn picture_fit(src: Option<&str>, ready: bool, alt: Option<SharedString>, fit: ObjectFit, rcx: &RenderCx) -> Div {
    let theme = rcx.cx.theme();
    let muted = theme.muted_foreground;
    let frame = div().relative().overflow_hidden().bg(theme.muted);
    let Some(src) = src.filter(|s| !s.is_empty()) else {
        return frame.flex().items_center().justify_center().text_sm().text_color(muted).children(alt);
    };
    if !ready {
        return frame.child(placeholder().size_full().rounded_none());
    }
    frame.child(
        // Pinned to the frame: in flow, `img` takes its height from the picture's aspect ratio
        // and overflows a box shorter than that.
        img(src.to_string())
            .absolute()
            .inset_0()
            .size_full()
            .object_fit(fit)
            .with_loading(|| placeholder().size_full().rounded_none().into_any_element())
            .with_fallback(move || {
                h_flex()
                    .size_full()
                    .p_2()
                    .justify_center()
                    .text_xs()
                    .text_color(muted)
                    .children(alt.clone())
                    .into_any_element()
            }),
    )
}

/// An image item of an `ImageGallery` (`{src, alt?, details?}`).
struct Picture {
    src: String,
    alt: Option<SharedString>,
    details: Option<SharedString>,
}

fn pictures(el: &Element) -> Vec<Picture> {
    Props::of(el)
        .list("images")
        .iter()
        .filter_map(|v| match v {
            Value::Map(m) => {
                let p = Props(m);
                let src = p.str("src").filter(|s| !s.is_empty())?.to_string();
                Some(Picture { src, alt: p.text("alt"), details: p.text("details") })
            }
            _ => None,
        })
        .collect()
}

fn image_block(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let Some(src) = props.str("src").filter(|s| !s.is_empty()) else {
        return if rcx.streaming() {
            placeholder().h(px(240.)).into_any_element()
        } else {
            gpui::Empty.into_any_element()
        };
    };
    let ready = !(el.partial && rcx.streaming());
    let theme = rcx.cx.theme();
    let (radius, muted) = (theme.radius_lg, theme.muted);
    // The whole picture, centred on a soft panel as OpenUI's blurred backdrop frames it.
    let image = picture_fit(Some(src), ready, props.text("alt"), ObjectFit::Contain, rcx)
        .size_full()
        .bg(gpui::transparent_black());
    div().w_full().h(px(240.)).p(px(16.)).rounded(radius * 2.).bg(muted).child(image).into_any_element()
}

/// Which image the gallery's preview shows; `None` while it is closed.
struct Gallery {
    preview: Option<usize>,
    focus: FocusHandle,
}

const GRID_IMAGES: usize = 5;
const GRID_HEIGHT: f32 = 320.;

fn image_gallery(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let images = pictures(el);
    if images.is_empty() {
        return if el.partial && rcx.streaming() {
            placeholder().h(px(GRID_HEIGHT)).into_any_element()
        } else {
            gpui::Empty.into_any_element()
        };
    }
    let state = rcx.use_state(|_, cx| Gallery { preview: None, focus: cx.focus_handle() });
    // The last image's URL may still be arriving.
    let ready = |i: usize| !(el.partial && rcx.streaming() && i + 1 == images.len());
    let radius = rcx.cx.theme().radius;
    let tiles: Vec<Div> = images
        .iter()
        .take(GRID_IMAGES)
        .enumerate()
        .map(|(i, image)| {
            let state = state.clone();
            div()
                .id(rcx.id(&format!("tile{i}")))
                .size_full()
                .rounded(radius)
                .overflow_hidden()
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    state.update(cx, |g, cx| {
                        g.preview = Some(i);
                        window.focus(&g.focus, cx);
                        cx.notify();
                    })
                })
                .child(picture(Some(&image.src), ready(i), image.alt.clone(), rcx).size_full())
                .into_any_element()
        })
        .map(|tile| div().flex().child(tile))
        .collect();
    let grid = grid(tiles);

    let more = (images.len() > GRID_IMAGES).then(|| {
        let state = state.clone();
        div().absolute().bottom(px(6.)).right(px(6.)).child(
            Button::new(rcx.id("all")).primary().small().label(format!("Show all {}", images.len())).on_click(
                move |_, window, cx| {
                    state.update(cx, |g, cx| {
                        g.preview = Some(0);
                        window.focus(&g.focus, cx);
                        cx.notify();
                    })
                },
            ),
        )
    });
    let preview = state.read(rcx.cx).preview.map(|i| preview(&images, i.min(images.len() - 1), &state, rcx));
    div().relative().w_full().h(px(GRID_HEIGHT)).child(grid).children(more).children(preview).into_any_element()
}

/// OpenUI's gallery layouts: one image fills the box; two sit side by side; from three on the
/// first takes the left and the rest share the right.
fn grid(tiles: Vec<Div>) -> Div {
    let gap = px(8.);
    // Every box shares its parent's space evenly and may shrink below the image inside it.
    let cell = |d: Div| d.flex_1().min_w_0().min_h_0();
    let row = || cell(h_flex().items_stretch().gap(gap));
    let column = || cell(v_flex().gap(gap));
    let mut tiles = tiles.into_iter().map(cell);
    let Some(first) = tiles.next() else { return div() };
    let rest: Vec<Div> = tiles.collect();
    let frame = h_flex().size_full().items_stretch().gap(gap);
    match rest.len() {
        0 | 1 => frame.child(first).children(rest),
        2 => frame.child(first).child(column().children(rest)),
        3 => {
            let mut rest = rest.into_iter();
            let top = rest.next().unwrap_or_else(div);
            frame.child(first).child(column().child(top).child(row().children(rest)))
        }
        _ => {
            let mut rest = rest.into_iter();
            let top: Vec<Div> = rest.by_ref().take(2).collect();
            frame.child(first).child(column().child(row().children(top)).child(row().children(rest)))
        }
    }
}

/// The full-size preview: the image, its caption, and arrows and thumbnails to move through
/// the gallery. Escape or a click outside closes it.
fn preview(images: &[Picture], index: usize, state: &gpui::Entity<Gallery>, rcx: &mut RenderCx) -> AnyElement {
    let theme = rcx.cx.theme();
    let (fg, muted, ring, radius) = (theme.foreground, theme.muted_foreground, theme.ring, theme.radius);
    let image = &images[index];
    let select = |to: usize| {
        let state = state.clone();
        move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
            state.update(cx, |g, cx| {
                g.preview = Some(to);
                cx.notify();
            })
        }
    };
    let close = {
        let state = state.clone();
        move |_: &mut gpui::Window, cx: &mut gpui::App| {
            state.update(cx, |g, cx| {
                g.preview = None;
                cx.notify();
            })
        }
    };
    let close_button = close.clone();
    let header = h_flex()
        .w_full()
        .justify_between()
        .gap_3()
        .child(
            v_flex()
                .min_w_0()
                .child(
                    div().font_semibold().text_color(fg).child(
                        image
                            .alt
                            .clone()
                            .unwrap_or_else(|| SharedString::from(format!("Image {} of {}", index + 1, images.len()))),
                    ),
                )
                .children(image.details.clone().map(|d| div().text_sm().text_color(muted).child(d))),
        )
        .child(
            Button::new(rcx.id("close"))
                .ghost()
                .small()
                .icon(IconName::Close)
                .on_click(move |_, window, cx| close_button(window, cx)),
        );
    let stage = h_flex()
        .w_full()
        .flex_1()
        .min_h_0()
        .gap_2()
        .child(
            Button::new(rcx.id("prev"))
                .ghost()
                .icon(IconName::ChevronLeft)
                .disabled(index == 0)
                .on_click(select(index.saturating_sub(1))),
        )
        .child(
            picture_fit(Some(&image.src), true, image.alt.clone(), ObjectFit::Contain, rcx)
                .flex_1()
                .h_full()
                .min_w_0()
                .rounded(radius)
                .bg(gpui::transparent_black()),
        )
        .child(
            Button::new(rcx.id("next"))
                .ghost()
                .icon(IconName::ChevronRight)
                .disabled(index + 1 >= images.len())
                .on_click(select((index + 1).min(images.len() - 1))),
        );
    let thumbs = div().id(rcx.id("thumbs")).w_full().overflow_x_scroll().child(h_flex().mx_auto().gap_2().children(
        images.iter().enumerate().map(|(i, image)| {
            div()
                .id(rcx.id(&format!("thumb{i}")))
                .size(px(56.))
                .flex_none()
                .rounded(radius)
                .overflow_hidden()
                .border_2()
                .border_color(if i == index { ring } else { gpui::transparent_black() })
                .cursor_pointer()
                .on_click(select(i))
                .child(picture(Some(&image.src), true, None, rcx).size_full())
        }),
    ));
    let focus = state.read(rcx.cx).focus.clone();
    let count = images.len();
    let nav_state = state.clone();
    let panel = v_flex()
        .w(px(720.))
        .h(px(600.))
        .p_4()
        .gap_3()
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            let next = match event.keystroke.key.as_str() {
                "left" if index > 0 => Some(index - 1),
                "right" if index + 1 < count => Some(index + 1),
                _ => None,
            };
            if let Some(to) = next {
                cx.stop_propagation();
                nav_state.update(cx, |g, cx| {
                    g.preview = Some(to);
                    cx.notify();
                });
            }
        })
        .child(header)
        .child(stage)
        .child(thumbs);
    overlay(rcx, &focus, panel, close)
}

fn carousel(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let slides = props.list("children");
    if slides.is_empty() {
        return if el.partial && rcx.streaming() {
            placeholder().into_any_element()
        } else {
            gpui::Empty.into_any_element()
        };
    }
    let count = slides.len();
    let state = rcx.use_state(|_, _| CarouselState::new(count));
    state.update(rcx.cx, |s, cx| s.set_item_count(count, cx));
    let theme = rcx.cx.theme();
    let bg = if props.str("variant") == Some("sunk") { theme.muted } else { theme.background };
    let (border, radius) = (theme.border, theme.radius_lg);
    let items: Vec<CarouselItem> = slides
        .iter()
        .enumerate()
        .map(|(i, slide)| {
            let content = rcx.render_value(slide, &format!("children.{i}"));
            let card = v_flex()
                .size_full()
                .p_3()
                .gap_3()
                .rounded(radius * 2.)
                .border_1()
                .border_color(border)
                .bg(bg)
                .children(
                    content.or_else(|| (el.partial && rcx.streaming()).then(|| placeholder().into_any_element())),
                );
            CarouselItem::new(rcx.id(&format!("slide{i}")), i, &state).w(px(280.)).child(card)
        })
        .collect();
    let (show_prev, show_next) = {
        let s = state.read(rcx.cx);
        (s.has_previous(), s.has_next())
    };
    Carousel::new(rcx.id("carousel"), &state)
        .w_full()
        .child(CarouselContent::new(&state).w_full().children(items))
        // gpui-component hangs the arrows outside the frame, off the page edge when the carousel
        // is full width; sit them over the slides' edges instead, and hide when at either end or
        // when all slides fit.
        .when(show_prev, |c| c.child(CarouselPrevious::new(&state).small().right_auto().mr_0().left_2()))
        .when(show_next, |c| c.child(CarouselNext::new(&state).small().left_auto().ml_0().right_2()))
        .into_any_element()
}

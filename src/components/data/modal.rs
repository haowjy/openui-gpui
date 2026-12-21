//! `Modal(title, $open, [children], size?)`: a dialog over the page while its `$open` binding is
//! true. The X, Escape and a click outside write `false` back.
//!
//! Drawn here rather than through gpui-component's window dialog layer: that layer builds its
//! content outside the page's render pass, where the children's render functions (keys, form
//! scope, the runtime) can't reach. The look follows gpui-component's dialog.

use gpui::{
    AnyElement, App, Div, FocusHandle, InteractiveElement as _, IntoElement as _, KeyDownEvent, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div, point, px,
};
use gpui_component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use openui_gpui_lang::{Element, Value};

use crate::render::{Props, Registry, RenderCx};

pub(super) fn register(registry: &mut Registry) {
    registry.register("Modal", modal);
}

struct ModalState {
    focus: FocusHandle,
    /// Open in the last frame, to take focus as it opens.
    shown: bool,
    /// Closed by the user while `open` isn't bound, so nothing else can close it.
    dismissed: bool,
}

fn modal(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let binding = props.binding("open").cloned();
    let open = match rcx.bound(el, "open") {
        Value::Bool(b) => b,
        Value::Str(s) => s == "true",
        _ => false,
    };
    let state = rcx.use_state(|_, cx| ModalState { focus: cx.focus_handle(), shown: false, dismissed: false });
    let open = open && !(binding.is_none() && state.read(rcx.cx).dismissed);
    let opening = open && !state.read(rcx.cx).shown;
    state.update(rcx.cx, |s, _| s.shown = open);
    if !open {
        return gpui::Empty.into_any_element();
    }
    let focus = state.read(rcx.cx).focus.clone();
    if opening {
        rcx.window.focus(&focus, rcx.cx);
    }

    let handle = rcx.handle();
    let close = move |_: &mut Window, cx: &mut App| match &binding {
        Some(binding) => handle.write_binding(binding, Value::Bool(false), cx),
        None => state.update(cx, |s, cx| {
            s.dismissed = true;
            cx.notify();
        }),
    };
    let width = match props.str("size") {
        Some("sm") => 400.,
        Some("lg") => 720.,
        _ => 560.,
    };
    let title = props.text("title").unwrap_or_default();
    let children = rcx.children(el, "children");
    let close_button = close.clone();
    let border = rcx.cx.theme().border;
    let header = h_flex()
        .w_full()
        .justify_between()
        .gap_3()
        .pb_3()
        .border_b_1()
        .border_color(border)
        .child(div().text_lg().font_semibold().child(title))
        .child(
            Button::new(rcx.id("close"))
                .ghost()
                .small()
                .icon(IconName::Close)
                .on_click(move |_, window, cx| close_button(window, cx)),
        );
    let max_height = rcx.window.viewport_size().height - px(96.);
    let body = div()
        .id(rcx.id("body"))
        .w_full()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .child(v_flex().w_full().gap_3().children(children));
    let panel = v_flex().w(px(width)).max_h(max_height).p_6().gap_4().child(header).child(body);
    overlay(rcx, &focus, panel, close)
}

/// `panel` as a dialog centred over the whole window, above a dimmed backdrop that blocks the
/// page. A click on the backdrop or Escape (while `focus` or something inside holds focus)
/// calls `close`.
pub(super) fn overlay(
    rcx: &mut RenderCx,
    focus: &FocusHandle,
    panel: Div,
    close: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let theme = rcx.cx.theme();
    let viewport = rcx.window.viewport_size();
    let on_backdrop = close.clone();
    let panel_focus = focus.clone();
    let panel = panel
        .id(rcx.id("dialog"))
        .max_w(viewport.width - px(32.))
        .bg(theme.popover)
        .text_color(theme.foreground)
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius_lg)
        .shadow_lg()
        // Clicks inside the dialog stay inside it and keep Escape listening on the overlay.
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            if !panel_focus.contains_focused(window, cx) {
                window.focus(&panel_focus, cx);
            }
        });
    let backdrop = div()
        .id(rcx.id("backdrop"))
        .track_focus(focus)
        .occlude()
        .w(viewport.width)
        .h(viewport.height)
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.overlay)
        .on_mouse_down(MouseButton::Left, move |_, window, cx| on_backdrop(window, cx))
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                close(window, cx);
            }
        })
        .child(panel);
    deferred(anchored().position(point(px(0.), px(0.))).child(backdrop)).with_priority(1).into_any_element()
}

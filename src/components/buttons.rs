//! Buttons: `Button`, `Buttons`, `IconButton`. A click runs the button's action plan through
//! the runtime, or with none sends its label to the assistant. Buttons stay disabled while
//! the reply streams, as in OpenUI's React renderer.

use gpui::{AnyElement, App, IntoElement as _, ParentElement as _, Styled as _, div};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Sizable as _, Size,
    button::{Button, ButtonCustomVariant, ButtonRounded, ButtonVariants as _},
    h_flex, v_flex,
};
use openui_gpui_lang::Element;

use super::forms;
use super::icon::icon_of;
use crate::render::{Props, Registry, RenderCx, placeholder};

pub(crate) fn register(registry: &mut Registry) {
    registry.register("Button", button).register("Buttons", buttons).register("IconButton", icon_button);
}

/// OpenUI's variant and size on a gpui-component button.
fn styled(button: Button, props: Props, default_variant: &str, cx: &App) -> Button {
    let button = match (props.str("type"), props.str("variant").unwrap_or(default_variant)) {
        (Some("destructive"), "primary") => button.danger(),
        (Some("destructive"), "tertiary" | "ghost") => {
            let danger = cx.theme().danger;
            button.custom(
                ButtonCustomVariant::new(cx)
                    .foreground(danger)
                    .hover(danger.opacity(0.08))
                    .active(danger.opacity(0.14)),
            )
        }
        (Some("destructive"), _) => button.danger().outline(),
        (_, "primary") => button.primary(),
        (_, "tertiary" | "ghost") => button.ghost(),
        _ => button.outline(),
    };
    button.with_size(match props.str("size") {
        Some("extra-small") => Size::XSmall,
        Some("small") => Size::Small,
        Some("large") => Size::Large,
        _ => Size::Medium,
    })
}

fn button(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let Some(label) = props.text("label") else {
        return if rcx.loading() { placeholder().into_any_element() } else { gpui::Empty.into_any_element() };
    };
    let plan = props.plan("action");
    // A primary button that submits its form shows the form's errors instead while any field
    // is invalid.
    let validation = rcx.form_validation().filter(|_| forms::submits(props.str("variant"), plan.as_ref())).cloned();
    let act = rcx.on_action(label.clone(), plan);
    styled(Button::new(rcx.key()), props, "primary", rcx.cx)
        .label(label)
        .disabled(rcx.streaming())
        .on_click(move |event, window, cx| {
            if validation.as_ref().is_none_or(|v| forms::check_form(v, cx)) {
                act(event, window, cx);
            }
        })
        .into_any_element()
}

fn buttons(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let column = Props::of(el).str("direction") == Some("column");
    let children = rcx.children(el, "buttons");
    let group = if column { v_flex().w_full().gap_3() } else { h_flex().flex_wrap().gap_2() };
    group.children(children).into_any_element()
}

fn icon_button(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    let props = Props::of(el);
    let name = props.text("name").unwrap_or_default();
    let icon = props.element("icon").and_then(|icon| icon_of(icon, rcx.cx));
    let Some(icon) = icon else {
        return if rcx.loading() { div().size_8().into_any_element() } else { gpui::Empty.into_any_element() };
    };
    let button = styled(Button::new(rcx.key()), props, "secondary", rcx.cx)
        .icon(icon)
        .tooltip(name.clone())
        .disabled(rcx.streaming())
        .on_click(rcx.on_action(name, props.plan("action")));
    let button =
        if props.str("shape") == Some("circle") { button.rounded(ButtonRounded::Size(gpui::px(999.))) } else { button };
    button.into_any_element()
}

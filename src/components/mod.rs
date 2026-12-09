//! OpenUI's standard library, one module per component group. A group exposes
//! `register(&mut Registry)`; [`register_standard`] calls each. See `src/.context/rendering.md`
//! for how a render function is written.

use gpui::{App, Hsla, SharedString};
use gpui_component::ActiveTheme as _;
use gpui_component::text::TextView;

use crate::render::{Registry, RenderCx};

pub(crate) mod buttons;
pub(crate) mod cards;
pub(crate) mod charts;
pub(crate) mod content;
pub(crate) mod data;
pub(crate) mod forms;
pub(crate) mod icon;
pub(crate) mod layout;

pub(crate) fn register_standard(registry: &mut Registry) {
    layout::register(registry);
    content::register(registry);
    buttons::register(registry);
    cards::register(registry);
    icon::register(registry);
    charts::register(registry);
    data::register(registry);
    forms::register(registry);
}

/// The colour of OpenUI's status variants (`info`, `success`, `warning`, `danger`); `None` for
/// `neutral` or anything else. Each caller picks its own tint strength and neutral look.
pub(crate) fn status_color(variant: Option<&str>, cx: &App) -> Option<Hsla> {
    let theme = cx.theme();
    match variant? {
        "info" => Some(theme.info),
        "success" => Some(theme.success),
        "warning" => Some(theme.warning),
        "danger" => Some(theme.danger),
        _ => None,
    }
}

/// Markdown text that fades in as it streams, keyed under the element being rendered.
pub(crate) fn markdown(rcx: &RenderCx, part: &str, text: impl Into<SharedString>) -> TextView {
    TextView::markdown(rcx.id(part), text).stream_fade(rcx.streaming()).selectable(true)
}

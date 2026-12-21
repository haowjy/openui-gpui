//! OpenUI's standard library, one module per component group. A group exposes
//! `register(&mut Registry)`; [`register_standard`] calls each. See `src/.context/rendering.md`
//! for how a render function is written.

use gpui::{App, Hsla, ParentElement as _, SharedString, Styled as _, div};
use gpui_component::ActiveTheme as _;
use gpui_component::clipboard::Clipboard;
use gpui_component::h_flex;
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
    with_code_block_actions(TextView::markdown(rcx.id(part), text).stream_fade(rcx.streaming()).selectable(true))
}

/// Attaches a subtle top-right language label and copy-to-clipboard button to every fenced code
/// block in a [`TextView`]. Clicking copies the code and swaps the icon to a checkmark.
pub(crate) fn with_code_block_actions(view: TextView) -> TextView {
    view.code_block_actions(|block, _, cx| {
        let muted = cx.theme().muted_foreground;
        let lang = block.lang().filter(|l| !l.is_empty());
        let copy = Clipboard::new("copy").value(block.code()).tooltip("Copy code");
        h_flex()
            .items_center()
            .gap_1p5()
            .pl_1p5()
            .children(lang.map(|l| div().text_xs().text_color(muted).child(l)))
            .child(copy)
    })
}

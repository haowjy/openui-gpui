//! OpenUI's standard library, one module per component group. A group exposes
//! `register(&mut Registry)`; [`register_standard`] calls each. See `src/.context/rendering.md`
//! for how a render function is written.

use std::time::Duration;

use gpui::{App, Hsla, ParentElement as _, SharedString, Styled as _, div};
use gpui_base::{Easing, TextView, TextViewMotion};
use gpui_component::ActiveTheme as _;
use gpui_component::clipboard::Clipboard;
use gpui_component::h_flex;

use crate::render::{Registry, RenderCx};

pub(crate) mod buttons;
pub(crate) mod cards;
pub(crate) mod charts;
pub(crate) mod content;
pub(crate) mod data;
pub(crate) mod forms;
pub(crate) mod icon;
pub(crate) mod layout;
pub(crate) mod syntax;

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
pub(crate) fn markdown(rcx: &mut RenderCx, part: &str, text: impl Into<SharedString>) -> TextView {
    let motion = if rcx.streaming() {
        TextViewMotion::default()
            .with_stream_fade(Duration::from_millis(280))
            .with_stream_fade_stagger(Duration::from_millis(10))
            .with_stream_fade_easing(Easing::EaseOut)
    } else {
        TextViewMotion::default()
    };
    rich_text(rcx, part, text.into()).motion(motion)
}

pub(crate) fn rich_text(rcx: &mut RenderCx, part: &str, text: SharedString) -> TextView {
    let mut view = TextView::markdown(rcx.id(part), text.clone()).selectable(true);
    if text.contains("```") || text.contains("~~~") {
        let theme = rcx.cx.theme().highlight_theme.clone();
        let id = rcx.id(&format!("{part}.syntax"));
        let cache = rcx.window.use_keyed_state(id, rcx.cx, |_, _| syntax::Syntax::new(theme.clone()));
        let highlighter = cache.update(rcx.cx, |cache, _| cache.update(&text, &theme));
        // Base 0.13 (pinned with gpui-component) caches highlights by Arc identity.
        // The doc-hidden shared setter keeps that identity when this element is rebuilt.
        view = view.shared_code_block_highlighter(highlighter);
    }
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

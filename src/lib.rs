//! Render streaming [OpenUI Lang](https://github.com/thesysdev/openui) natively in
//! [GPUI](https://www.gpui.rs) with [`gpui-component`](https://crates.io/crates/gpui-component).
//!
//! A model prompted with [`SYSTEM_PROMPT`] replies in OpenUI Lang. Hand the reply to an
//! [`OpenUiView`] chunk by chunk as it arrives; the view re-parses after every chunk and draws
//! the page so far, with OpenUI's standard component library mapped onto gpui-component.
//!
//! ```ignore
//! let view = cx.new(|cx| OpenUiView::new(cx));
//! cx.subscribe(&view, |_, event: &ActionEvent, _| println!("{}: {}", event.kind, event.message))
//!     .detach();
//! view.update(cx, |view, cx| {
//!     view.push_chunk("root = Stack([title])\n", cx);
//!     view.push_chunk("title = TextContent(\"Hello\", \"large-heavy\")", cx);
//!     view.finish(cx);
//! });
//! ```
//!
//! - [`OpenUiView`]: the entity a host drops into its window.
//! - [`Registry`]: component name → render function; add or override entries.
//! - [`RenderCx`]: what a render function gets (props, children, widget state, actions).
//! - [`Tools`]: how `Query`/`Mutation` statements reach the host's data.

mod components;
mod render;
mod view;

use std::sync::{Arc, LazyLock};

pub use components::icon::lucide_icon;
pub use openui_lang::runtime::{Event as ActionEvent, ToolError};
pub use openui_lang::{Element, Library, Map, Value};
pub use render::{ElementKey, Flow, Props, Registry, RenderCx, RenderFn, RuntimeHandle, placeholder};
pub use view::{OpenUiView, Tools};

/// The icons `Icon(...)` and `IconButton(...)` draw: the full Lucide catalog. Register it with
/// `gpui_platform::application().with_assets(openui_gpui::Assets)` (or serve `icons/<name>.svg`
/// from your own asset source).
pub use gpui_kit_assets::AllAssets as Assets;

/// The system prompt that teaches a model OpenUI's standard library (generated from
/// `@openuidev/react-ui` 0.20.3; see `assets/README.md`).
pub const SYSTEM_PROMPT: &str = include_str!("../assets/system-prompt.md");

/// The system message for [OpenUI Gateway](https://www.openui.com/docs/gateway) in place of
/// [`SYSTEM_PROMPT`]: the standard library as the Gateway's `]]>openui:config` block. The Gateway
/// builds the prompt from it, and validates and corrects the reply against the library while it
/// streams. Other OpenAI-compatible endpoints need the full [`SYSTEM_PROMPT`].
pub const GATEWAY_SYSTEM_PROMPT: &str = include_str!("../assets/gateway-system-prompt.txt");

/// OpenUI's standard component library (`openuiLibrary`, 82 components), as the parser reads it.
pub fn standard_library() -> Arc<Library> {
    static LIBRARY: LazyLock<Arc<Library>> = LazyLock::new(|| {
        let mut library = Library::from_text(include_str!("../assets/openui-library.json"))
            .expect("the vendored library spec is valid JSON");
        // A model writes a form's `Buttons` last (the prompt's own example does), and an element
        // whose required prop is still an unresolved reference is dropped: the whole form would
        // stay hidden until the reply's final line. Read as optional, the form draws field by
        // field and its buttons appear when they arrive. The prompt still asks for them.
        if let Some(form) = library.components.get_mut("Form")
            && let Some(buttons) = form.params.iter_mut().find(|p| p.name == "buttons")
        {
            buttons.required = false;
        }
        Arc::new(library)
    });
    LIBRARY.clone()
}

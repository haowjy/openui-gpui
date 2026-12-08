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
pub use openui_lang::{Element, Library, Value};
pub use render::{ElementKey, Flow, Props, Registry, RenderCx, RenderFn, RuntimeHandle, placeholder};
pub use view::{OpenUiView, Tools};

/// The icons `Icon(...)` and `IconButton(...)` draw: the full Lucide catalog. Register it with
/// `gpui_platform::application().with_assets(openui_gpui::Assets)` (or serve `icons/<name>.svg`
/// from your own asset source).
pub use gpui_kit_assets::AllAssets as Assets;

/// The system prompt that teaches a model OpenUI's standard library (generated from
/// `@openuidev/react-ui` 0.20.3; see `assets/README.md`).
pub const SYSTEM_PROMPT: &str = include_str!("../assets/system-prompt.md");

/// OpenUI's standard component library (`openuiLibrary`, 82 components), as the parser reads it.
pub fn standard_library() -> Arc<Library> {
    static LIBRARY: LazyLock<Arc<Library>> = LazyLock::new(|| {
        Arc::new(
            Library::from_text(include_str!("../assets/openui-library.json"))
                .expect("the vendored library spec is valid JSON"),
        )
    });
    LIBRARY.clone()
}

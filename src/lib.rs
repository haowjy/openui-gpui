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
//! - [`lang`]: the parser and runtime underneath (`openui-gpui-lang`), for the types the API above
//!   hands out ([`Runtime`](lang::runtime::Runtime), [`Plan`](lang::Plan),
//!   [`PromptOptions`](lang::PromptOptions), [`message`](lang::message)), so a host needs no
//!   direct dependency on it, nor one that could drift to another version.

mod charts;
mod components;
mod render;
pub mod theme;
mod view;

use std::sync::{Arc, LazyLock};

pub use components::icon::lucide_icon;
/// The parser and runtime this crate renders with; the re-exports below are its everyday types.
pub use openui_gpui_lang as lang;
pub use openui_gpui_lang::message::KeptState;
pub use openui_gpui_lang::runtime::{Event as ActionEvent, Reply, SavedRead, ToolError};
pub use openui_gpui_lang::{ComponentGroup, Element, Library, Map, Problem, Value, merge, merge_with_root};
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
        let library = Library::from_text(include_str!("../assets/openui-library.json"))
            .expect("the vendored library spec is valid JSON");
        Arc::new(library)
    });
    LIBRARY.clone()
}

#[cfg(test)]
mod tests {
    use openui_gpui_lang::PromptOptions;

    /// The prompt options `assets/` was generated with (`openuiPromptOptions`), read back from the
    /// Gateway block, which carries them.
    fn vendored_options() -> PromptOptions {
        let config = super::GATEWAY_SYSTEM_PROMPT.strip_prefix("]]>openui:config\n").unwrap();
        let config: serde_json::Value = serde_json::from_str(config).unwrap();
        let strings = |key: &str| -> Vec<String> {
            config["systemPromptOptions"][key].as_array().unwrap().iter().map(|s| s.as_str().unwrap().into()).collect()
        };
        PromptOptions {
            examples: strings("examples"),
            additional_rules: strings("additionalRules"),
            ..PromptOptions::default()
        }
    }

    #[test]
    fn standard_prompt_matches_react() {
        let prompt = super::standard_library().prompt(&vendored_options());
        if prompt != super::SYSTEM_PROMPT {
            let at = prompt.bytes().zip(super::SYSTEM_PROMPT.bytes()).position(|(a, b)| a != b).unwrap_or(0);
            let ours = &prompt[at.saturating_sub(80)..(at + 200).min(prompt.len())];
            let react = &super::SYSTEM_PROMPT[at.saturating_sub(80)..(at + 200).min(super::SYSTEM_PROMPT.len())];
            panic!("differs at byte {at}:\n--- ours\n{ours}\n--- react\n{react}");
        }
    }

    #[test]
    fn standard_gateway_config_matches_react() {
        assert_eq!(super::standard_library().gateway_config(&vendored_options(), None), super::GATEWAY_SYSTEM_PROMPT);
    }
}

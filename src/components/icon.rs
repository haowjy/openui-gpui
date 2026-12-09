//! `Icon`: a Lucide icon by kebab-case name, used alone and inside `IconButton`, `IconText`,
//! `OptionCard`, `Tag`.

use gpui::{AnyElement, App, IntoElement as _, SharedString};
use gpui_component::Icon;
use openui_gpui_lang::Element;

use crate::render::{Props, Registry, RenderCx};

pub(crate) fn register(registry: &mut Registry) {
    registry.register("Icon", icon);
}

fn icon(el: &Element, rcx: &mut RenderCx) -> AnyElement {
    match icon_of(el, rcx.cx) {
        Some(icon) => icon.into_any_element(),
        None => gpui::Empty.into_any_element(),
    }
}

/// The icon an `Icon(name, category?)` element names; `None` until its name has streamed in.
pub(crate) fn icon_of(el: &Element, cx: &App) -> Option<Icon> {
    let props = Props::of(el);
    let name = props.str("name").filter(|n| !n.is_empty())?;
    Some(lucide_icon(name, props.str("category"), cx))
}

/// A Lucide icon by kebab-case name (`circle-check`). A name the catalog lacks falls back to
/// its category's icon (`finance` → `dollar-sign`), then to `circle-dot`, as OpenUI does.
/// Needs [`crate::Assets`] (or a source serving `icons/<name>.svg`) registered with the app.
pub fn lucide_icon(name: &str, category: Option<&str>, cx: &App) -> Icon {
    let path = |name: &str| SharedString::from(format!("icons/{name}.svg"));
    let exists = |name: &str| matches!(cx.asset_source().load(&path(name)), Ok(Some(_)));
    let category = category.and_then(|c| category_icon(&c.trim().to_lowercase()));
    let name = [Some(name), category].into_iter().flatten().find(|n| exists(n)).unwrap_or("circle-dot");
    Icon::empty().path(path(name))
}

fn category_icon(category: &str) -> Option<&'static str> {
    Some(match category {
        "accessibility" => "accessibility",
        "account" => "user",
        "animals" => "cat",
        "arrows" => "arrow-right",
        "brands" => "box",
        "buildings" => "building",
        "charts" => "chart-line",
        "communication" => "message-square",
        "connectivity" => "wifi",
        "cursors" => "mouse-pointer",
        "design" => "palette",
        "development" => "code",
        "devices" => "smartphone",
        "emoji" => "face-slightly-smiling",
        "files" => "file",
        "finance" => "dollar-sign",
        "food-beverage" => "cooking-pot",
        "gaming" => "gamepad",
        "home" => "house",
        "layout" => "layout-grid",
        "mail" => "mail",
        "math" => "calculator",
        "medical" => "heart-pulse",
        "multimedia" => "music",
        "nature" => "tree-pine",
        "navigation" => "map-pin",
        "notifications" => "bell",
        "people" => "users",
        "photography" => "camera",
        "science" => "microscope",
        "seasons" => "sun",
        "security" => "shield",
        "shapes" => "circle",
        "shopping" => "shopping-cart",
        "social" => "share-2",
        "sports" => "trophy",
        "sustainability" => "leaf",
        "text" => "type",
        "time" => "clock",
        "tools" => "wrench",
        "transportation" => "car",
        "travel" => "plane",
        "weather" => "cloud",
        _ => return None,
    })
}

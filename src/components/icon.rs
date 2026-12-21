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

/// A Lucide icon by name (`circle-check`, `CircleCheck`, `check_circle`, etc.). Normalizes
/// casing/digits, checks legacy Lucide aliases, tries word-order permutations and progressive
/// prefix stripping, then falls back to `category` and finally `circle-dot`, matching OpenUI.
/// Needs [`crate::Assets`] (or a source serving `icons/<name>.svg`) registered with the app.
pub fn lucide_icon(name: &str, category: Option<&str>, cx: &App) -> Icon {
    let path = |name: &str| SharedString::from(format!("icons/{name}.svg"));
    let exists = |name: &str| matches!(cx.asset_source().load(&path(name)), Ok(Some(_)));
    let resolved = resolve_icon_name(name, category, exists);
    Icon::empty().path(path(&resolved))
}

/// Pure resolver implementing OpenUI's multi-tier icon lookup against an arbitrary asset check.
fn resolve_icon_name(name: &str, category: Option<&str>, exists: impl Fn(&str) -> bool) -> String {
    let trimmed = name.trim();
    if !trimmed.is_empty() && exists(trimmed) {
        return trimmed.to_string();
    }

    let candidates = kebab_candidates(trimmed);

    // 1. Exact match on normalized kebab-case candidates.
    for candidate in &candidates {
        if exists(candidate) {
            return candidate.clone();
        }
    }

    // 2. Legacy Lucide alias map for common LLM-emitted names renamed in newer Lucide sets.
    for candidate in &candidates {
        if let Some(target) = legacy_alias(candidate)
            && exists(target)
        {
            return target.to_string();
        }
    }

    // 3. Word-order permutations (up to 4 hyphen-separated tokens, e.g. `check-circle` → `circle-check`).
    for candidate in &candidates {
        if let Some(found) = find_permutation(candidate, &exists) {
            return found;
        }
    }

    // 4. Progressive prefix stripping (`arrow-right-circle-foo` → `arrow-right-circle` → `arrow-right`).
    if let Some(base) = candidates.first() {
        let parts: Vec<&str> = base.split('-').filter(|p| !p.is_empty()).collect();
        for len in (1..parts.len()).rev() {
            let prefix = parts[..len].join("-");
            if exists(&prefix) {
                return prefix;
            }
            if let Some(target) = legacy_alias(&prefix)
                && exists(target)
            {
                return target.to_string();
            }
        }
    }

    // 5. Category fallback, then `circle-dot`.
    if let Some(cat_icon) = category.and_then(|c| category_icon(&c.trim().to_lowercase()))
        && exists(cat_icon)
    {
        return cat_icon.to_string();
    }

    "circle-dot".to_string()
}

/// Normalize PascalCase/camelCase/snake_case/spaces to kebab-case candidates in priority order,
/// matching React's `toKebabIconCandidates` (handling digit boundaries like `ArrowUp10` →
/// `arrow-up-1-0` and dimensions like `Grid2x2` → `grid-2x2` / `grid-2-x-2`).
fn kebab_candidates(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.trim().chars().collect();
    let mut base = String::with_capacity(chars.len() + 8);
    let mut prev_hyphen = true;

    for (i, &ch) in chars.iter().enumerate() {
        if ch.is_whitespace() || ch == '_' || ch == '-' {
            if !prev_hyphen {
                base.push('-');
                prev_hyphen = true;
            }
            continue;
        }
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1).copied();
        let need_hyphen = match prev {
            Some(p) if !prev_hyphen => {
                // Uppercase run followed by TitleCase (`XMLHttp` → `XML-Http`)
                let acro_boundary =
                    p.is_ascii_uppercase() && ch.is_ascii_uppercase() && next.is_some_and(|n| n.is_ascii_lowercase());
                // Lowercase/digit followed by Uppercase (`arrowUp` → `arrow-Up`)
                let camel_boundary = (p.is_ascii_lowercase() || p.is_ascii_digit()) && ch.is_ascii_uppercase();
                // Letter followed by digit (`arrowUp10` → `arrow-Up-10`, `grid2x2` → `grid-2x-2`)
                let digit_boundary = p.is_ascii_alphabetic() && ch.is_ascii_digit();
                acro_boundary || camel_boundary || digit_boundary
            }
            _ => false,
        };
        if need_hyphen {
            base.push('-');
        }
        base.push(ch.to_ascii_lowercase());
        prev_hyphen = false;
    }
    while base.ends_with('-') {
        base.pop();
    }
    if base.is_empty() {
        return Vec::new();
    }

    // Split consecutive digits (`arrow-up-10` → `arrow-up-1-0`).
    let mut digit_split = String::with_capacity(base.len() + 4);
    let b_bytes = base.as_bytes();
    for (i, &b) in b_bytes.iter().enumerate() {
        digit_split.push(b as char);
        if b.is_ascii_digit() && b_bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            digit_split.push('-');
        }
    }

    // Dimension shapes: `(\d)x-(\d)` → `$1x$2` (`grid-2x2`) and `$1-x-$2` (`grid-2-x-2`).
    let compact_dim = replace_dimension(&base, false);
    let split_dim = replace_dimension(&base, true);

    let mut out = Vec::with_capacity(4);
    for c in [base, digit_split, compact_dim, split_dim] {
        if !c.is_empty() && !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// Rewrites `<digit>x-<digit>` into `<digit>x<digit>` (compact) or `<digit>-x-<digit>` (split).
fn replace_dimension(s: &str, split: bool) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + 4);
    let mut i = 0;
    while i < bytes.len() {
        if i + 3 < bytes.len()
            && bytes[i].is_ascii_digit()
            && bytes[i + 1] == b'x'
            && bytes[i + 2] == b'-'
            && bytes[i + 3].is_ascii_digit()
        {
            out.push(bytes[i] as char);
            if split {
                out.push_str("-x-");
            } else {
                out.push('x');
            }
            out.push(bytes[i + 3] as char);
            i += 4;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

/// Try hyphen-token permutations (for 2..=4 tokens) and return the first that exists.
fn find_permutation(candidate: &str, exists: &impl Fn(&str) -> bool) -> Option<String> {
    let mut parts: Vec<&str> = candidate.split('-').filter(|p| !p.is_empty()).collect();
    if !(2..=4).contains(&parts.len()) {
        return None;
    }
    fn permute(k: usize, parts: &mut [&str], exists: &impl Fn(&str) -> bool) -> Option<String> {
        if k == 1 {
            let joined = parts.join("-");
            return exists(&joined).then_some(joined);
        }
        if let Some(found) = permute(k - 1, parts, exists) {
            return Some(found);
        }
        for i in 0..k - 1 {
            if k.is_multiple_of(2) {
                parts.swap(i, k - 1);
            } else {
                parts.swap(0, k - 1);
            }
            if let Some(found) = permute(k - 1, parts, exists) {
                return Some(found);
            }
        }
        None
    }
    let len = parts.len();
    permute(len, &mut parts, exists)
}

/// Legacy Lucide names frequently emitted by LLMs, mapped to their current asset names in
/// `gpui-kit-assets`. Every target is verified by `all_aliases_and_categories_exist_in_assets`.
const LEGACY_ALIASES: &[(&str, &str)] = &[
    ("home", "house"),
    ("edit", "pencil"),
    ("edit-2", "pencil"),
    ("edit-3", "pencil"),
    ("trash-2", "trash"),
    ("smile", "face-slightly-smiling"),
    ("layout", "layout-grid"),
    ("help-circle", "circle-question-mark"),
    ("circle-help", "circle-question-mark"),
    ("alert-circle", "circle-alert"),
    ("alert-triangle", "triangle-alert"),
    ("alert-octagon", "octagon-alert"),
    ("check-circle", "circle-check"),
    ("check-circle-2", "circle-check"),
    ("x-circle", "circle-x"),
    ("plus-circle", "circle-plus"),
    ("minus-circle", "circle-minus"),
    ("play-circle", "circle-play"),
    ("pause-circle", "circle-pause"),
    ("stop-circle", "circle-stop"),
    ("check-square", "square-check"),
    ("x-square", "square-x"),
    ("bar-chart", "chart-bar"),
    ("bar-chart-2", "chart-bar"),
    ("bar-chart-3", "chart-bar"),
    ("bar-chart-4", "chart-bar"),
    ("pie-chart", "chart-pie"),
    ("line-chart", "chart-line"),
    ("area-chart", "chart-area"),
    ("scatter-chart", "chart-scatter"),
    ("more-horizontal", "ellipsis"),
    ("more-vertical", "ellipsis-vertical"),
    ("unlock", "lock-open"),
    ("sliders", "sliders-horizontal"),
    ("filter", "list-filter"),
];

fn legacy_alias(name: &str) -> Option<&'static str> {
    LEGACY_ALIASES.iter().find_map(|&(alias, target)| (alias == name).then_some(target))
}

const CATEGORY_ICONS: &[(&str, &str)] = &[
    ("accessibility", "accessibility"),
    ("account", "user"),
    ("animals", "cat"),
    ("arrows", "arrow-right"),
    ("brands", "box"),
    ("buildings", "building"),
    ("charts", "chart-line"),
    ("communication", "message-square"),
    ("connectivity", "wifi"),
    ("cursors", "mouse-pointer"),
    ("design", "palette"),
    ("development", "code"),
    ("devices", "smartphone"),
    ("emoji", "face-slightly-smiling"),
    ("files", "file"),
    ("finance", "dollar-sign"),
    ("food-beverage", "cooking-pot"),
    ("gaming", "gamepad"),
    ("home", "house"),
    ("layout", "layout-grid"),
    ("mail", "mail"),
    ("math", "calculator"),
    ("medical", "heart-pulse"),
    ("multimedia", "music"),
    ("nature", "tree-pine"),
    ("navigation", "map-pin"),
    ("notifications", "bell"),
    ("people", "users"),
    ("photography", "camera"),
    ("science", "microscope"),
    ("seasons", "sun"),
    ("security", "shield"),
    ("shapes", "circle"),
    ("shopping", "shopping-cart"),
    ("social", "share-2"),
    ("sports", "trophy"),
    ("sustainability", "leaf"),
    ("text", "type"),
    ("time", "clock"),
    ("tools", "wrench"),
    ("transportation", "car"),
    ("travel", "plane"),
    ("weather", "cloud"),
];

fn category_icon(category: &str) -> Option<&'static str> {
    CATEGORY_ICONS.iter().find_map(|&(cat, icon)| (cat == category).then_some(icon))
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource as _;

    use super::*;

    fn asset_exists(name: &str) -> bool {
        let path = format!("icons/{name}.svg");
        matches!(crate::Assets.load(&path), Ok(Some(_)))
    }

    #[test]
    fn all_aliases_and_categories_exist_in_assets() {
        for &(alias, target) in LEGACY_ALIASES {
            assert!(asset_exists(target), "legacy alias `{alias}` target `{target}` missing from gpui-kit-assets");
        }
        for &(category, target) in CATEGORY_ICONS {
            assert!(asset_exists(target), "category `{category}` icon `{target}` missing from gpui-kit-assets");
        }
        assert!(asset_exists("circle-dot"), "fallback `circle-dot` missing from gpui-kit-assets");
    }

    #[test]
    fn normalizes_casing_digits_and_dimensions() {
        assert_eq!(resolve_icon_name("ArrowUp10", None, asset_exists), "arrow-up-1-0");
        assert_eq!(resolve_icon_name("Grid2x2", None, asset_exists), "grid-2x2");
        assert_eq!(resolve_icon_name("CircleCheck", None, asset_exists), "circle-check");
        assert_eq!(resolve_icon_name("shopping_cart", None, asset_exists), "shopping-cart");
        assert_eq!(resolve_icon_name("  Arrow   Right  ", None, asset_exists), "arrow-right");
    }

    #[test]
    fn resolves_legacy_aliases_permutations_prefixes_and_fallbacks() {
        // Legacy aliases
        assert_eq!(resolve_icon_name("home", None, asset_exists), "house");
        assert_eq!(resolve_icon_name("edit-2", None, asset_exists), "pencil");
        assert_eq!(resolve_icon_name("bar-chart-2", None, asset_exists), "chart-bar");
        assert_eq!(resolve_icon_name("help-circle", None, asset_exists), "circle-question-mark");
        assert_eq!(resolve_icon_name("circle-help", None, asset_exists), "circle-question-mark");
        assert_eq!(resolve_icon_name("smile", None, asset_exists), "face-slightly-smiling");
        assert_eq!(resolve_icon_name("trending-up", None, asset_exists), "trending-up");

        // Word-order permutations (not in LEGACY_ALIASES)
        assert_eq!(resolve_icon_name("right-arrow-up", None, asset_exists), "arrow-up-right");

        // Progressive prefix stripping
        assert_eq!(resolve_icon_name("arrow-right-nonexistent-suffix", None, asset_exists), "arrow-right");

        // Category fallback & ultimate fallback
        assert_eq!(resolve_icon_name("totally-unknown-icon", Some("finance"), asset_exists), "dollar-sign");
        assert_eq!(resolve_icon_name("totally-unknown-icon", None, asset_exists), "circle-dot");
    }
}

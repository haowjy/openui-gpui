//! OpenUI visual theme preset matching `@openuidev/react-ui`'s `openui-defaults.scss`.
//!
//! Call [`apply_openui_theme`] (or [`apply_openui_light`] / [`apply_openui_dark`]) after
//! `gpui_component::init(cx)` to style [`gpui_component::Theme`] with OpenUI's neutral canvas,
//! elevated card surfaces, royal blue primary accent, subtle alpha borders, and softer corner
//! radii.

use gpui::{App, Hsla, Rgba, px};
use gpui_component::{Theme, ThemeMode};

/// Apply OpenUI's light or dark theme preset to the global [`gpui_component::Theme`].
///
/// Resets to the base light/dark theme first (so syntax-highlighting themes and mode flags stay
/// consistent), then overrides palette and radius tokens from OpenUI's defaults and syncs
/// `gpui-base` / `TextView` defaults.
pub fn apply_openui_theme(mode: ThemeMode, cx: &mut App) {
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(10.);
        theme.radius_lg = px(16.);

        let accent_primary = oklch(0.546, 0.215, 262.881, 1.0);
        let accent_hover = oklch(0.546, 0.215, 262.881, 0.85);
        let accent_fg = oklch(0.994, 0.0, 89.876, 1.0);

        let danger_bg = oklch(0.577, 0.215, 27.325, 1.0);
        let danger_hover = oklch(0.637, 0.208, 25.331, 1.0);
        let danger_active = oklch(0.505, 0.19, 27.518, 1.0);
        let danger_fg = oklch(0.982, 0.009, 17.303, 1.0);

        let info_accent = oklch(0.623, 0.188, 259.815, 1.0);
        let success_accent = oklch(0.627, 0.17, 149.214, 1.0);
        let warning_accent = oklch(0.681, 0.142, 75.834, 1.0);

        if mode.is_dark() {
            let bg = oklch(0.145, 0.0, 0.0, 1.0); // #0a0a0a canvas
            let surface = oklch(0.205, 0.0, 0.0, 1.0); // #171717 cards & popovers
            // Opaque composite of `--openui-sunk` (4% white over canvas) so shadows behind
            // `bg(theme.muted)` surfaces never bleed through a translucent fill.
            let sunk = oklch(0.18, 0.0, 0.0, 1.0);
            let sunk_deep = oklch(0.22, 0.0, 0.0, 1.0);
            let fg = oklch(0.985, 0.0, 89.876, 1.0); // #fafafa
            let fg_secondary = oklch(0.985, 0.0, 89.876, 0.6);
            let border = oklch(0.994, 0.0, 89.876, 0.08);
            let border_interactive = oklch(0.994, 0.0, 89.876, 0.14);

            let c = &mut theme.colors;
            c.background = bg;
            c.foreground = fg;
            c.popover = surface;
            c.popover_foreground = fg;
            c.muted = sunk;
            c.muted_foreground = fg_secondary;
            c.accent = sunk_deep;
            c.accent_foreground = fg;
            c.secondary = sunk;
            c.secondary_hover = sunk_deep;
            c.secondary_active = oklch(0.994, 0.0, 89.876, 0.12);
            c.secondary_foreground = fg;
            c.border = border;
            c.input = border_interactive;
            c.overlay = oklch(0.0, 0.0, 0.0, 0.6);
            c.skeleton = sunk_deep;

            c.primary = accent_primary;
            c.primary_hover = accent_hover;
            c.primary_active = accent_primary;
            c.primary_foreground = accent_fg;
            c.button_primary = accent_primary;
            c.button_primary_hover = accent_hover;
            c.button_primary_active = accent_primary;
            c.button_primary_foreground = accent_fg;

            c.ring = accent_primary;
            c.link = oklch(0.809, 0.096, 251.813, 1.0);
            c.link_hover = accent_primary;
            c.link_active = accent_primary;

            c.info = oklch(0.809, 0.096, 251.813, 1.0);
            c.info_foreground = oklch(0.932, 0.032, 255.585, 1.0);
            c.success = oklch(0.871, 0.136, 154.449, 1.0);
            c.success_foreground = oklch(0.962, 0.043, 156.743, 1.0);
            c.warning = oklch(0.905, 0.166, 98.111, 1.0);
            c.warning_foreground = oklch(0.973, 0.069, 103.193, 1.0);
            c.danger = danger_bg;
            c.danger_hover = danger_hover;
            c.danger_active = danger_active;
            c.danger_foreground = danger_fg;
            c.button_danger = danger_bg;
            c.button_danger_hover = danger_hover;
            c.button_danger_active = danger_active;
            c.button_danger_foreground = danger_fg;

            c.table = surface;
            c.table_head = sunk;
            c.table_head_foreground = fg_secondary;
            c.table_even = oklch(0.994, 0.0, 89.876, 0.02);
            c.table_hover = sunk;
            c.table_row_border = border;
            c.accordion = bg;
            c.tab_bar = bg;
            c.tab_foreground = fg_secondary;
            c.tab_active_foreground = fg;
            c.list = surface;
            c.list_even = oklch(0.994, 0.0, 89.876, 0.02);
            c.list_hover = sunk;
        } else {
            let bg = oklch(0.97, 0.0, 89.876, 1.0); // #f5f5f5 canvas
            let surface = oklch(0.994, 0.0, 89.876, 1.0); // #fdfdfd cards & popovers
            // Opaque composite of `--openui-sunk` (4% ink over canvas) so shadows behind
            // `bg(theme.muted)` surfaces never bleed through a translucent fill.
            let sunk = oklch(0.945, 0.0, 89.876, 1.0);
            let sunk_deep = oklch(0.915, 0.0, 89.876, 1.0);
            let fg = oklch(0.097, 0.0, 0.0, 1.0); // #030303
            let fg_secondary = oklch(0.097, 0.0, 0.0, 0.6);
            let border = oklch(0.097, 0.0, 0.0, 0.06);
            let border_interactive = oklch(0.097, 0.0, 0.0, 0.12);

            let c = &mut theme.colors;
            c.background = bg;
            c.foreground = fg;
            c.popover = surface;
            c.popover_foreground = fg;
            c.muted = sunk;
            c.muted_foreground = fg_secondary;
            c.accent = sunk;
            c.accent_foreground = fg;
            c.secondary = sunk;
            c.secondary_hover = sunk_deep;
            c.secondary_active = oklch(0.097, 0.0, 0.0, 0.12);
            c.secondary_foreground = fg;
            c.border = border;
            c.input = border_interactive;
            c.overlay = oklch(0.0, 0.0, 0.0, 0.4);
            c.skeleton = sunk_deep;

            c.primary = accent_primary;
            c.primary_hover = accent_hover;
            c.primary_active = accent_primary;
            c.primary_foreground = accent_fg;
            c.button_primary = accent_primary;
            c.button_primary_hover = accent_hover;
            c.button_primary_active = accent_primary;
            c.button_primary_foreground = accent_fg;

            c.ring = accent_primary;
            c.link = accent_primary;
            c.link_hover = accent_hover;
            c.link_active = accent_primary;

            c.info = info_accent;
            c.info_foreground = oklch(0.932, 0.032, 255.585, 1.0);
            c.success = success_accent;
            c.success_foreground = oklch(0.962, 0.043, 156.743, 1.0);
            c.warning = warning_accent;
            c.warning_foreground = oklch(0.973, 0.069, 103.193, 1.0);
            c.danger = danger_bg;
            c.danger_hover = danger_hover;
            c.danger_active = danger_active;
            c.danger_foreground = danger_fg;
            c.button_danger = danger_bg;
            c.button_danger_hover = danger_hover;
            c.button_danger_active = danger_active;
            c.button_danger_foreground = danger_fg;

            c.table = surface;
            c.table_head = sunk;
            c.table_head_foreground = fg_secondary;
            c.table_even = oklch(0.097, 0.0, 0.0, 0.02);
            c.table_hover = sunk;
            c.table_row_border = border;
            c.accordion = bg;
            c.tab_bar = bg;
            c.tab_foreground = fg_secondary;
            c.tab_active_foreground = fg;
            c.list = surface;
            c.list_even = oklch(0.097, 0.0, 0.0, 0.02);
            c.list_hover = sunk;
        }

        // Control fills the base theme derived from its own (neutral) primary when it loaded:
        // they don't follow `primary` on their own.
        let c = &mut theme.colors;
        c.slider_bar = accent_primary;
        c.slider_thumb = c.popover;
        c.progress_bar = accent_primary;
        c.caret = c.foreground;
        c.drag_border = accent_primary.opacity(0.65);
        c.drop_target = accent_primary.opacity(0.2);
    });
}

/// Apply OpenUI's light theme preset.
pub fn apply_openui_light(cx: &mut App) {
    apply_openui_theme(ThemeMode::Light, cx);
}

/// Apply OpenUI's dark theme preset.
pub fn apply_openui_dark(cx: &mut App) {
    apply_openui_theme(ThemeMode::Dark, cx);
}

/// Convert CSS `oklch(l c h / alpha)` directly to GPUI [`Hsla`] via Björn Ottosson's OKLab matrix.
fn oklch(l: f32, c: f32, h_deg: f32, alpha: f32) -> Hsla {
    let h = h_deg.to_radians();
    let a = c * h.cos();
    let b = c * h.sin();

    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_35 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let r_lin = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3;
    let g_lin = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3;
    let b_lin = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;

    let encode = |x: f32| {
        let x = x.clamp(0., 1.);
        if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
    };

    Rgba { r: encode(r_lin), g: encode(g_lin), b: encode(b_lin), a: alpha.clamp(0., 1.) }.into()
}

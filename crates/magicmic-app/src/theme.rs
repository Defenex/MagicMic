use gpui::{App, Hsla, Pixels, px, rgb, rgba};
use gpui_component::theme::{Theme, ThemeMode};

// Warm dark studio palette
pub const BASE_BG: u32 = 0x111318;
pub const CARD_BG: u32 = 0x181B22;
pub const ELEVATED_BG: u32 = 0x222631;
pub const ELEVATED_HOVER: u32 = 0x292E3C;
pub const BORDER_HEX: u32 = 0x2D3342;
pub const BORDER_SUBTLE_HEX: u32 = 0x232834;

pub const TEXT_PRIMARY_HEX: u32 = 0xE6EAF2;
pub const TEXT_MUTED_HEX: u32 = 0x9AA3B5;
pub const TEXT_DIM_HEX: u32 = 0x6A7385;

// Semantic audio colors
pub const ACCENT_CYAN_HEX: u32 = 0x38BDF8;
pub const GREEN_HEX: u32 = 0x34D399;
pub const AMBER_HEX: u32 = 0xFBBF24;
pub const RED_HEX: u32 = 0xF87171;
pub const PURPLE_AI_HEX: u32 = 0xA78BFA;

#[inline]
pub fn base_bg() -> Hsla {
    rgb(BASE_BG).into()
}

#[inline]
pub fn card_bg() -> Hsla {
    rgb(CARD_BG).into()
}

#[inline]
pub fn elevated_bg() -> Hsla {
    rgb(ELEVATED_BG).into()
}

#[inline]
pub fn elevated_hover() -> Hsla {
    rgb(ELEVATED_HOVER).into()
}

#[inline]
pub fn border_color() -> Hsla {
    rgb(BORDER_HEX).into()
}

#[inline]
pub fn border_subtle() -> Hsla {
    rgb(BORDER_SUBTLE_HEX).into()
}

#[inline]
pub fn text_primary() -> Hsla {
    rgb(TEXT_PRIMARY_HEX).into()
}

#[inline]
pub fn text_muted() -> Hsla {
    rgb(TEXT_MUTED_HEX).into()
}

#[inline]
pub fn text_dim() -> Hsla {
    rgb(TEXT_DIM_HEX).into()
}

#[inline]
pub fn accent_cyan() -> Hsla {
    rgb(ACCENT_CYAN_HEX).into()
}

#[inline]
pub fn accent_cyan_soft() -> Hsla {
    rgba(0x38BDF826).into()
}

#[inline]
pub fn green() -> Hsla {
    rgb(GREEN_HEX).into()
}

#[inline]
pub fn green_soft() -> Hsla {
    rgba(0x34D39924).into()
}

#[inline]
pub fn amber() -> Hsla {
    rgb(AMBER_HEX).into()
}

#[inline]
pub fn amber_soft() -> Hsla {
    rgba(0xFBBF2424).into()
}

#[inline]
pub fn red() -> Hsla {
    rgb(RED_HEX).into()
}

#[inline]
pub fn red_soft() -> Hsla {
    rgba(0xF8717124).into()
}

#[inline]
pub fn purple_ai() -> Hsla {
    rgb(PURPLE_AI_HEX).into()
}

#[inline]
pub fn purple_ai_soft() -> Hsla {
    rgba(0xA78BFA24).into()
}

#[inline]
pub fn with_alpha(hex_rgb: u32, alpha: u8) -> Hsla {
    rgba((hex_rgb << 8) | (alpha as u32)).into()
}

pub const CARD_RADIUS: Pixels = px(10.0);
pub const CONTROL_RADIUS: Pixels = px(6.0);

/// Applies the MagicMic warm dark studio theme to `gpui-component`.
pub fn apply_studio_theme(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.colors.background = base_bg();
        theme.colors.foreground = text_primary();
        theme.colors.muted = elevated_bg();
        theme.colors.muted_foreground = text_muted();
        theme.colors.border = border_color();
        theme.colors.input = border_color();
        theme.colors.popover = elevated_bg();
        theme.colors.popover_foreground = text_primary();
        theme.colors.primary = accent_cyan();
        theme.colors.primary_foreground = rgb(0x0B0F14).into();
        theme.colors.secondary = elevated_bg();
        theme.colors.accent = elevated_hover();
        theme.colors.success = green();
        theme.colors.warning = amber();
        theme.colors.danger = red();
        theme.colors.info = accent_cyan();
        theme.radius = px(6.0);
        theme.radius_lg = px(10.0);
        theme.font_size = px(13.0);
    });
}

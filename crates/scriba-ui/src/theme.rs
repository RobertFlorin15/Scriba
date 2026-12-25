use gpui::{Hsla, rgb};

use crate::config::ThemeMode;

/// Delta Dark, Zed Dark (Ayu Dark), Zed Light, and Paper Light theme palettes.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub is_dark: bool,
    pub bg_canvas: Hsla,
    pub bg_panel: Hsla,
    pub bg_toolbar: Hsla,
    pub bg_hover: Hsla,
    pub bg_selected: Hsla,
    pub bg_selected_inactive: Hsla,
    pub bg_input: Hsla,
    pub bg_badge: Hsla,
    pub border: Hsla,
    pub border_subtle: Hsla,
    pub border_focused: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_dir: Hsla,
    pub accent_symlink: Hsla,
    pub accent_exec: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
}

impl Theme {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Auto | ThemeMode::DeltaDark => Self::delta_dark(),
            ThemeMode::ZedDark => Self::zed_dark(),
            ThemeMode::ZedLight => Self::zed_light(),
            ThemeMode::PaperLight => Self::paper_light(),
        }
    }

    /// Delta-inspired deep carbon dark theme.
    pub fn delta_dark() -> Self {
        Self {
            is_dark: true,
            bg_canvas: rgb(0x101315).into(),
            bg_panel: rgb(0x14181a).into(),
            bg_toolbar: rgb(0x141719).into(),
            bg_hover: rgb(0x1c1f22).into(),
            bg_selected: rgb(0x212427).into(),
            bg_selected_inactive: rgb(0x1a1d20).into(),
            bg_input: rgb(0x0d1012).into(),
            bg_badge: rgb(0x1b1f22).into(),
            border: rgb(0x1f2224).into(),
            border_subtle: rgb(0x171a1d).into(),
            border_focused: rgb(0x528bff).into(),
            text_primary: rgb(0xe6e8eb).into(),
            text_secondary: rgb(0x8e949c).into(),
            text_muted: rgb(0x5d636b).into(),
            accent: rgb(0x61afef).into(),
            accent_dir: rgb(0x7e8590).into(),
            accent_symlink: rgb(0x56b6c2).into(),
            accent_exec: rgb(0x98c379).into(),
            danger: rgb(0xe06c75).into(),
            warning: rgb(0xe5c07b).into(),
        }
    }

    /// Zed dark theme sampled from the user's screenshot (Ayu Dark).
    pub fn zed_dark() -> Self {
        Self {
            is_dark: true,
            bg_canvas: rgb(0x0d1016).into(),
            bg_panel: rgb(0x1f2127).into(),
            bg_toolbar: rgb(0x1f2127).into(),
            bg_hover: rgb(0x252830).into(),
            bg_selected: rgb(0x2a2f3a).into(),
            bg_selected_inactive: rgb(0x22262e).into(),
            bg_input: rgb(0x15181e).into(),
            bg_badge: rgb(0x282c34).into(),
            border: rgb(0x313337).into(),
            border_subtle: rgb(0x1c1f26).into(),
            border_focused: rgb(0x59c2ff).into(),
            text_primary: rgb(0xe2e5ea).into(),
            text_secondary: rgb(0x9298a3).into(),
            text_muted: rgb(0x636975).into(),
            accent: rgb(0x59c2ff).into(),
            accent_dir: rgb(0x7e848f).into(),
            accent_symlink: rgb(0x73d0ff).into(),
            accent_exec: rgb(0xaad94c).into(),
            danger: rgb(0xf07178).into(),
            warning: rgb(0xe6b450).into(),
        }
    }

    /// Crisp pure white Zed-style light theme.
    pub fn zed_light() -> Self {
        Self {
            is_dark: false,
            bg_canvas: rgb(0xffffff).into(),
            bg_panel: rgb(0xf3f4f6).into(),
            bg_toolbar: rgb(0xf7f8fa).into(),
            bg_hover: rgb(0xe9ecef).into(),
            bg_selected: rgb(0xdde9fc).into(),
            bg_selected_inactive: rgb(0xe8ecf2).into(),
            bg_input: rgb(0xffffff).into(),
            bg_badge: rgb(0xe5e7eb).into(),
            border: rgb(0xdcdfe4).into(),
            border_subtle: rgb(0xeef0f3).into(),
            border_focused: rgb(0x3b82f6).into(),
            text_primary: rgb(0x1f2328).into(),
            text_secondary: rgb(0x57606a).into(),
            text_muted: rgb(0x8b949e).into(),
            accent: rgb(0x2563eb).into(),
            accent_dir: rgb(0x6b7280).into(),
            accent_symlink: rgb(0x0891b2).into(),
            accent_exec: rgb(0x16a34a).into(),
            danger: rgb(0xdc2626).into(),
            warning: rgb(0xd97706).into(),
        }
    }

    /// Warm off-white / Alabaster-inspired light theme.
    pub fn paper_light() -> Self {
        Self {
            is_dark: false,
            bg_canvas: rgb(0xfcfbf8).into(),
            bg_panel: rgb(0xf3f1eb).into(),
            bg_toolbar: rgb(0xf6f4ee).into(),
            bg_hover: rgb(0xeae7df).into(),
            bg_selected: rgb(0xe3ebf7).into(),
            bg_selected_inactive: rgb(0xece9e2).into(),
            bg_input: rgb(0xffffff).into(),
            bg_badge: rgb(0xe7e4dc).into(),
            border: rgb(0xdcd8ce).into(),
            border_subtle: rgb(0xeeebe3).into(),
            border_focused: rgb(0x399ee6).into(),
            text_primary: rgb(0x2b2d30).into(),
            text_secondary: rgb(0x666a70).into(),
            text_muted: rgb(0x96999e).into(),
            accent: rgb(0x2b7fc3).into(),
            accent_dir: rgb(0x7a7d82).into(),
            accent_symlink: rgb(0x2e9599).into(),
            accent_exec: rgb(0x5c9a1b).into(),
            danger: rgb(0xd94848).into(),
            warning: rgb(0xd4821c).into(),
        }
    }
}

pub const ROW_HEIGHT_PX: f32 = 26.0;
pub const HEADER_HEIGHT_PX: f32 = 26.0;
pub const HEADER_BAR_HEIGHT_PX: f32 = 44.0;
pub const TAB_BAR_HEIGHT_PX: f32 = 30.0;
pub const PATH_BAR_HEIGHT_PX: f32 = 30.0;
pub const STATUS_BAR_HEIGHT_PX: f32 = 24.0;
pub const SIDEBAR_WIDTH_PX: f32 = 224.0;
pub const PREVIEW_WIDTH_PX: f32 = 290.0;
pub const GIT_PANEL_WIDTH_PX: f32 = 340.0;

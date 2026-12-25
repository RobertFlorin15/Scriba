use gpui::{Hsla, rgb};

/// Delta-style carbon dark & Zed-style light theme palettes and layout tokens.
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
    /// Delta-inspired deep carbon dark theme.
    pub fn zed_dark() -> Self {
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
            accent_dir: rgb(0x73b7f2).into(),
            accent_symlink: rgb(0x56b6c2).into(),
            accent_exec: rgb(0x98c379).into(),
            danger: rgb(0xe06c75).into(),
            warning: rgb(0xe5c07b).into(),
        }
    }

    pub fn zed_light() -> Self {
        Self {
            is_dark: false,
            bg_canvas: rgb(0xfafafa).into(),
            bg_panel: rgb(0xf0f1f4).into(),
            bg_toolbar: rgb(0xf0f1f4).into(),
            bg_hover: rgb(0xe6e8ed).into(),
            bg_selected: rgb(0xd4e2f7).into(),
            bg_selected_inactive: rgb(0xe3e6ec).into(),
            bg_input: rgb(0xffffff).into(),
            bg_badge: rgb(0xe4e6eb).into(),
            border: rgb(0xd4d7dd).into(),
            border_subtle: rgb(0xe6e8ec).into(),
            border_focused: rgb(0x3a6fe2).into(),
            text_primary: rgb(0x24292f).into(),
            text_secondary: rgb(0x57606a).into(),
            text_muted: rgb(0x8c959f).into(),
            accent: rgb(0x2b6cb0).into(),
            accent_dir: rgb(0x2b6cb0).into(),
            accent_symlink: rgb(0x0b7285).into(),
            accent_exec: rgb(0x2f855a).into(),
            danger: rgb(0xc53030).into(),
            warning: rgb(0xb7791f).into(),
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

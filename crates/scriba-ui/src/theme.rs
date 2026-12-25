use gpui::{Hsla, rgb};

/// Zed-style dense dark theme palette and layout tokens.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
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
    pub fn zed_dark() -> Self {
        Self {
            bg_canvas: rgb(0x1e2026).into(),
            bg_panel: rgb(0x181a1f).into(),
            bg_toolbar: rgb(0x181a1f).into(),
            bg_hover: rgb(0x282c34).into(),
            bg_selected: rgb(0x263954).into(),
            bg_selected_inactive: rgb(0x252830).into(),
            bg_input: rgb(0x14161b).into(),
            bg_badge: rgb(0x232730).into(),
            border: rgb(0x2d313b).into(),
            border_subtle: rgb(0x242830).into(),
            border_focused: rgb(0x528bff).into(),
            text_primary: rgb(0xdce0e5).into(),
            text_secondary: rgb(0x878a98).into(),
            text_muted: rgb(0x5c6370).into(),
            accent: rgb(0x61afef).into(),
            accent_dir: rgb(0x61afef).into(),
            accent_symlink: rgb(0x56b6c2).into(),
            accent_exec: rgb(0x98c379).into(),
            danger: rgb(0xe06c75).into(),
            warning: rgb(0xe5c07b).into(),
        }
    }
}

pub const ROW_HEIGHT_PX: f32 = 26.0;
pub const HEADER_HEIGHT_PX: f32 = 26.0;
pub const TAB_BAR_HEIGHT_PX: f32 = 32.0;
pub const PATH_BAR_HEIGHT_PX: f32 = 30.0;
pub const STATUS_BAR_HEIGHT_PX: f32 = 24.0;
pub const SIDEBAR_WIDTH_PX: f32 = 212.0;

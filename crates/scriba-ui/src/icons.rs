use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use gpui::{
    AnyElement, Image, ImageFormat, IntoElement, ObjectFit, ParentElement, Styled, StyledImage,
    div, img, px, svg,
};
use scriba_core::{FileKind, VfsEntry};

use crate::theme::Theme;

/// Minimalist Zed-style closed folder outline SVG (tinted dynamically via `text_color`).
pub const ZED_FOLDER_OUTLINE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M1.75 4.25C1.75 3.42157 2.42157 2.75 3.25 2.75H5.92893C6.32676 2.75 6.70829 2.90804 6.98959 3.18934L7.81066 4.01041C8.09196 4.29171 8.47349 4.44975 8.87132 4.44975H12.75C13.5784 4.44975 14.25 5.12132 14.25 5.94975V11.75C14.25 12.5784 13.5784 13.25 12.75 13.25H3.25C2.42157 13.25 1.75 12.5784 1.75 11.75V4.25Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>
</svg>"#;

/// Minimalist Zed-style open folder outline SVG for active sidebar items.
pub const ZED_FOLDER_OPEN_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M1.75 12.25V4.25C1.75 3.42157 2.42157 2.75 3.25 2.75H5.87868C6.2765 2.75 6.65804 2.90804 6.93934 3.18934L7.76066 4.01066C8.04196 4.29196 8.4235 4.45 8.82132 4.45H12.25C13.0784 4.45 13.75 5.12157 13.75 5.95V6.75" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>
  <path d="M1.75 12.25L3.12 7.82C3.31 7.21 3.88 6.79 4.52 6.79H13.38C14.22 6.79 14.81 7.62 14.52 8.41L13.11 12.26C12.9 12.85 12.34 13.25 11.71 13.25H3.25C2.42157 13.25 1.75 12.5784 1.75 11.75V12.25Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>
</svg>"#;

/// Minimal folded-document fallback SVG used only if no system theme icon is found.
pub const FALLBACK_FILE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M3.5 2.25C3.5 1.83579 3.83579 1.5 4.25 1.5H9.25L12.5 4.75V13.75C12.5 14.1642 12.1642 14.5 11.75 14.5H4.25C3.83579 14.5 3.5 14.1642 3.5 13.75V2.25Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/>
  <path d="M9.25 1.5V4.75H12.5" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/>
</svg>"#;

/// Large crisp duotone Zed-style folder rendered in Grid View (dark theme).
const ZED_GRID_FOLDER_DARK_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128" fill="none">
  <path d="M14 34C14 27.3726 19.3726 22 26 22H47.03C50.21 22 53.26 23.26 55.51 25.51L62.49 32.49C64.74 34.74 67.79 36 70.97 36H102C108.627 36 114 41.3726 114 48V94C114 100.627 108.627 106 102 106H26C19.3726 106 14 100.627 14 94V34Z" fill="#283142" stroke="#61afef" stroke-width="5" stroke-linejoin="round"/>
  <path d="M16 50H112" stroke="#3f5473" stroke-width="3.5" stroke-linecap="round"/>
  <path d="M26 30H45.5C47.62 30 49.65 30.84 51.15 32.34L54 35.2" stroke="#85c4f7" stroke-width="2.5" stroke-linecap="round" opacity="0.55"/>
</svg>"##;

/// Large crisp duotone Zed-style folder rendered in Grid View (light theme).
const ZED_GRID_FOLDER_LIGHT_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128" fill="none">
  <path d="M14 34C14 27.3726 19.3726 22 26 22H47.03C50.21 22 53.26 23.26 55.51 25.51L62.49 32.49C64.74 34.74 67.79 36 70.97 36H102C108.627 36 114 41.3726 114 48V94C114 100.627 108.627 106 102 106H26C19.3726 106 14 100.627 14 94V34Z" fill="#e2eaf6" stroke="#3b6cb0" stroke-width="5" stroke-linejoin="round"/>
  <path d="M16 50H112" stroke="#adc2e0" stroke-width="3.5" stroke-linecap="round"/>
  <path d="M26 30H45.5C47.62 30 49.65 30.84 51.15 32.34L54 35.2" stroke="#ffffff" stroke-width="2.5" stroke-linecap="round" opacity="0.8"/>
</svg>"##;

/// Returns a cached `Arc<Image>` for the duotone Zed-style Grid View folder.
pub fn zed_grid_folder_image(is_dark: bool) -> Arc<Image> {
    static DARK: OnceLock<Arc<Image>> = OnceLock::new();
    static LIGHT: OnceLock<Arc<Image>> = OnceLock::new();
    if is_dark {
        DARK.get_or_init(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                ZED_GRID_FOLDER_DARK_SVG.to_vec(),
            ))
        })
        .clone()
    } else {
        LIGHT
            .get_or_init(|| {
                Arc::new(Image::from_bytes(
                    ImageFormat::Svg,
                    ZED_GRID_FOLDER_LIGHT_SVG.to_vec(),
                ))
            })
            .clone()
    }
}

/// Renders a crisp Zed-style outline folder SVG tinted with `color`.
pub fn render_zed_folder_svg(size_px: f32, open: bool, color: gpui::Hsla) -> AnyElement {
    let data = if open {
        ZED_FOLDER_OPEN_SVG
    } else {
        ZED_FOLDER_OUTLINE_SVG
    };
    svg()
        .data(data)
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .text_color(color)
        .into_any_element()
}

/// Renders a Zed folder icon (for directories) or Nautilus full-color MIME icon /
/// shared thumbnail (for files) in either Grid View or List View.
pub fn render_entry_icon(
    entry: &VfsEntry,
    thumb_path: Option<PathBuf>,
    icon_path: Option<PathBuf>,
    is_grid: bool,
    t: Theme,
) -> AnyElement {
    if entry.is_dir_like() {
        if is_grid {
            return img(zed_grid_folder_image(t.is_dark))
                .w(px(68.0))
                .h(px(64.0))
                .object_fit(ObjectFit::Contain)
                .into_any_element();
        }
        let color = match entry.kind {
            FileKind::Symlink { broken: true, .. } => t.danger,
            FileKind::Symlink { .. } => t.accent_symlink,
            _ => t.accent_dir,
        };
        return render_zed_folder_svg(16.0, false, color);
    }

    if let Some(path) = thumb_path {
        if is_grid {
            return div()
                .w(px(80.0))
                .h(px(64.0))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .rounded(px(3.0))
                .child(
                    img(path)
                        .max_w(px(80.0))
                        .max_h(px(64.0))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element();
        }
        return img(path)
            .w(px(18.0))
            .h(px(18.0))
            .flex_shrink_0()
            .object_fit(ObjectFit::Contain)
            .rounded(px(2.0))
            .into_any_element();
    }

    if let Some(path) = icon_path {
        let size = if is_grid { 64.0 } else { 18.0 };
        return img(path)
            .w(px(size))
            .h(px(size))
            .flex_shrink_0()
            .object_fit(ObjectFit::Contain)
            .into_any_element();
    }

    let size = if is_grid { 48.0 } else { 15.0 };
    let color = match entry.kind {
        FileKind::Symlink { broken: true, .. } => t.danger,
        FileKind::Symlink { .. } => t.accent_symlink,
        _ => t.text_muted,
    };
    svg()
        .data(FALLBACK_FILE_SVG)
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .text_color(color)
        .into_any_element()
}

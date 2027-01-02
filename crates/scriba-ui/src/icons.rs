use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use gpui::{
    AnyElement, Image, ImageFormat, IntoElement, ObjectFit, ParentElement, Styled, StyledImage,
    div, img, px, svg,
};
use scriba_core::{FileKind, VfsEntry};

use crate::theme::Theme;

/// Minimalist closed folder outline SVG (tinted dynamically via `text_color`).
pub const FOLDER_OUTLINE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M1.75 4.25C1.75 3.42157 2.42157 2.75 3.25 2.75H5.92893C6.32676 2.75 6.70829 2.90804 6.98959 3.18934L7.81066 4.01041C8.09196 4.29171 8.47349 4.44975 8.87132 4.44975H12.75C13.5784 4.44975 14.25 5.12132 14.25 5.94975V11.75C14.25 12.5784 13.5784 13.25 12.75 13.25H3.25C2.42157 13.25 1.75 12.5784 1.75 11.75V4.25Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>
</svg>"#;

/// Minimalist open folder outline SVG for active sidebar items.
pub const FOLDER_OPEN_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M1.75 12.25V4.25C1.75 3.42157 2.42157 2.75 3.25 2.75H5.87868C6.2765 2.75 6.65804 2.90804 6.93934 3.18934L7.76066 4.01066C8.04196 4.29196 8.4235 4.45 8.82132 4.45H12.25C13.0784 4.45 13.75 5.12157 13.75 5.95V6.75" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>
  <path d="M1.75 12.25L3.12 7.82C3.31 7.21 3.88 6.79 4.52 6.79H13.38C14.22 6.79 14.81 7.62 14.52 8.41L13.11 12.26C12.9 12.85 12.34 13.25 11.71 13.25H3.25C2.42157 13.25 1.75 12.5784 1.75 11.75V12.25Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>
</svg>"#;

/// Minimal folded-document fallback SVG used only if no system theme icon is found.
pub const FALLBACK_FILE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M3.5 2.25C3.5 1.83579 3.83579 1.5 4.25 1.5H9.25L12.5 4.75V13.75C12.5 14.1642 12.1642 14.5 11.75 14.5H4.25C3.83579 14.5 3.5 14.1642 3.5 13.75V2.25Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/>
  <path d="M9.25 1.5V4.75H12.5" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/>
</svg>"#;

/// Ultra-minimal monochrome outline folder SVG scaled for Grid View.
pub const FOLDER_GRID_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none">
  <path d="M2.5 6.25C2.5 5.00736 3.50736 4 4.75 4H8.85C9.52 4 10.16 4.3 10.58 4.82L11.72 6.18C12.14 6.7 12.78 7 13.45 7H19.25C20.4926 7 21.5 8.00736 21.5 9.25V17.75C21.5 18.9926 20.4926 20 19.25 20H4.75C3.50736 20 2.5 18.9926 2.5 17.75V6.25Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

/// Crisp monochrome sidebar icons matching Nautilus's clean navigation grammar.
pub const ICON_HOME_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M2.25 7.25L8 2.25L13.75 7.25V13.25C13.75 13.6642 13.4142 14 13 14H10V10H6V14H3C2.58579 14 2.25 13.6642 2.25 13.25V7.25Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_RECENT_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <circle cx="8" cy="8" r="5.75" stroke="currentColor" stroke-width="1.3"/>
  <path d="M8 4.75V8.25L10.5 9.75" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_NETWORK_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <rect x="2.75" y="2.5" width="10.5" height="7" rx="1.2" stroke="currentColor" stroke-width="1.3"/>
  <path d="M8 9.5V13M4.5 13H11.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>
</svg>"#;

pub const ICON_TRASH_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M3 4.25H13M6.25 4.25V2.75C6.25 2.47386 6.47386 2.25 6.75 2.25H9.25C9.52614 2.25 9.75 2.47386 9.75 2.75V4.25M4.25 4.25L4.85 12.75C4.88 13.31 5.34 13.75 5.9 13.75H10.1C10.66 13.75 11.12 13.31 11.15 12.75L11.75 4.25" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>
  <path d="M6.75 7V11M9.25 7V11" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/>
</svg>"#;

pub const ICON_DOCUMENTS_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M3.75 2.25C3.75 1.83579 4.08579 1.5 4.5 1.5H9.5L12.5 4.5V13.75C12.5 14.1642 12.1642 14.5 11.75 14.5H4.5C4.08579 14.5 3.75 14.1642 3.75 13.75V2.25Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>
  <path d="M9.5 1.5V4.5H12.5" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_MUSIC_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M6 11.75V4.25L12.75 2.75V10.25" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
  <circle cx="4.5" cy="11.75" r="1.75" stroke="currentColor" stroke-width="1.3"/>
  <circle cx="11.25" cy="10.25" r="1.75" stroke="currentColor" stroke-width="1.3"/>
</svg>"#;

pub const ICON_PICTURES_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <rect x="2" y="2.75" width="12" height="10.5" rx="1.4" stroke="currentColor" stroke-width="1.3"/>
  <circle cx="5.5" cy="6" r="1.1" fill="currentColor"/>
  <path d="M2.5 11.5L6 8L9 11L11 9L13.5 11.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_VIDEOS_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <rect x="1.75" y="4" width="8.75" height="8" rx="1.4" stroke="currentColor" stroke-width="1.3"/>
  <path d="M10.5 6.8L14.25 4.75V11.25L10.5 9.2" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_DOWNLOADS_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M8 2.25V10.5M8 10.5L4.75 7.25M8 10.5L11.25 7.25" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>
  <path d="M3 13.25H13" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>
</svg>"#;

pub const ICON_DRIVE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <rect x="2.5" y="2.25" width="11" height="11.5" rx="1.8" stroke="currentColor" stroke-width="1.3"/>
  <rect x="5" y="5" width="6" height="4.5" rx="0.8" fill="currentColor" opacity="0.25" stroke="currentColor" stroke-width="1.1"/>
  <circle cx="8" cy="11.75" r="0.85" fill="currentColor"/>
</svg>"#;

pub const ICON_LOCK_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <rect x="3" y="7" width="10" height="6.75" rx="1.4" stroke="currentColor" stroke-width="1.3"/>
  <path d="M5.25 7V5C5.25 3.48122 6.48122 2.25 8 2.25C9.51878 2.25 10.75 3.48122 10.75 5V7" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>
</svg>"#;

pub const ICON_EJECT_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M8 3.25L12.5 8.5H3.5L8 3.25Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>
  <path d="M3.5 11.75H12.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>
</svg>"#;

/// Minimalist top-right window control SVGs.
pub const ICON_WIN_MIN_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="none">
  <path d="M2.25 6.25H9.75" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/>
</svg>"#;

pub const ICON_WIN_MAX_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="none">
  <rect x="2.25" y="2.25" width="7.5" height="7.5" rx="0.5" stroke="currentColor" stroke-width="1.15"/>
</svg>"#;

pub const ICON_WIN_RESTORE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="none">
  <rect x="1.75" y="3.75" width="6.5" height="6.5" rx="0.5" stroke="currentColor" stroke-width="1.1"/>
  <path d="M4 3.75V2.25C4 2.0 4.2 1.75 4.5 1.75H9.75C10.0 1.75 10.25 2.0 10.25 2.25V7.5C10.25 7.8 10.0 8 9.75 8H8.25" stroke="currentColor" stroke-width="1.1"/>
</svg>"#;

pub const ICON_WIN_CLOSE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="none">
  <path d="M2.5 2.5L9.5 9.5M9.5 2.5L2.5 9.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/>
</svg>"#;

/// Crisp monochrome header bar & tab strip icons matching Nautilus's clean grammar.
pub const ICON_SEARCH_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <circle cx="7" cy="7" r="4.5" stroke="currentColor" stroke-width="1.35"/>
  <path d="M10.4 10.4L13.5 13.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>
</svg>"#;

pub const ICON_MENU_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M2.75 4.25H13.25M2.75 8H13.25M2.75 11.75H13.25" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>
</svg>"#;

pub const ICON_CHEVRON_LEFT_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M10 3.25L5.25 8L10 12.75" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_CHEVRON_RIGHT_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M6 3.25L10.75 8L6 12.75" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_GRID_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <rect x="2.25" y="2.25" width="4.75" height="4.75" rx="1" stroke="currentColor" stroke-width="1.3"/>
  <rect x="9" y="2.25" width="4.75" height="4.75" rx="1" stroke="currentColor" stroke-width="1.3"/>
  <rect x="2.25" y="9" width="4.75" height="4.75" rx="1" stroke="currentColor" stroke-width="1.3"/>
  <rect x="9" y="9" width="4.75" height="4.75" rx="1" stroke="currentColor" stroke-width="1.3"/>
</svg>"#;

pub const ICON_LIST_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <circle cx="3" cy="4" r="1" fill="currentColor"/>
  <circle cx="3" cy="8" r="1" fill="currentColor"/>
  <circle cx="3" cy="12" r="1" fill="currentColor"/>
  <path d="M5.75 4H13.5M5.75 8H13.5M5.75 12H13.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>
</svg>"#;

pub const ICON_GRAPH_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M5.4 5.2L10.6 4.0M5.2 6.8L9.6 11.1M11.6 5.6L10.9 10.2" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>
  <circle cx="3.8" cy="5.6" r="1.75" stroke="currentColor" stroke-width="1.3"/>
  <circle cx="12.2" cy="3.8" r="1.75" stroke="currentColor" stroke-width="1.3"/>
  <circle cx="10.6" cy="12.0" r="1.75" stroke="currentColor" stroke-width="1.3"/>
</svg>"#;

pub const ICON_SIDEBAR_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <rect x="2" y="2.5" width="12" height="11" rx="1.6" stroke="currentColor" stroke-width="1.3"/>
  <path d="M6 2.5V13.5" stroke="currentColor" stroke-width="1.3"/>
</svg>"#;

pub const ICON_STAR_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M8 2.1L9.76 5.66L13.7 6.23L10.85 9.01L11.52 12.93L8 11.08L4.48 12.93L5.15 9.01L2.3 6.23L6.24 5.66L8 2.1Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_STAR_FILLED_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M8 2.1L9.76 5.66L13.7 6.23L10.85 9.01L11.52 12.93L8 11.08L4.48 12.93L5.15 9.01L2.3 6.23L6.24 5.66L8 2.1Z" fill="currentColor" stroke="currentColor" stroke-width="1.1" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_PLUS_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M8 3.25V12.75M3.25 8H12.75" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>
</svg>"#;

pub const ICON_CLOSE_SM_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M4.25 4.25L11.75 11.75M11.75 4.25L4.25 11.75" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>
</svg>"#;

pub const ICON_FOLDER_PLUS_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M2 4.25C2 3.56 2.56 3 3.25 3H6.15L7.6 4.6H12.75C13.44 4.6 14 5.16 14 5.85V11.75C14 12.44 13.44 13 12.75 13H3.25C2.56 13 2 12.44 2 11.75V4.25Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>
  <path d="M8 6.8V10.8M6 8.8H10" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>
</svg>"#;

/// Git inspector monochrome icons.
pub const ICON_GIT_BRANCH_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <circle cx="4.5" cy="3.5" r="1.75" stroke="currentColor" stroke-width="1.3"/>
  <circle cx="4.5" cy="12.5" r="1.75" stroke="currentColor" stroke-width="1.3"/>
  <circle cx="11.5" cy="5.5" r="1.75" stroke="currentColor" stroke-width="1.3"/>
  <path d="M4.5 5.25V10.75M11.5 7.25C11.5 9.25 9.5 10 4.5 10" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>
</svg>"#;

pub const ICON_GIT_PULL_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M8 2.5V11M8 11L4.75 7.75M8 11L11.25 7.75M3.5 13.5H12.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_GIT_PUSH_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M8 13.5V5M8 5L4.75 8.25M8 5L11.25 8.25M3.5 2.5H12.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_REFRESH_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M13 8A5 5 0 1 1 11.4 4.35L13 6M13 2.75V6H9.75" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_CHEVRON_DOWN_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M4.25 6.25L8 10L11.75 6.25" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_GITHUB_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor">
  <path d="M8 1.2a6.8 6.8 0 0 0-2.15 13.25c.34.06.47-.15.47-.33v-1.15c-1.9.41-2.3-.92-2.3-.92-.31-.79-.76-1-.76-1-.62-.42.05-.41.05-.41.68.05 1.04.7 1.04.7.61 1.04 1.6.74 1.99.57.06-.44.24-.74.43-.91-1.52-.17-3.12-.76-3.12-3.38 0-.75.27-1.36.7-1.84-.07-.17-.3-.87.07-1.81 0 0 .57-.18 1.87.7a6.5 6.5 0 0 1 3.4 0c1.3-.88 1.87-.7 1.87-.7.37.94.14 1.64.07 1.81.44.48.7 1.09.7 1.84 0 2.63-1.6 3.21-3.13 3.38.25.21.46.63.46 1.27v1.88c0 .18.12.4.47.33A6.8 6.8 0 0 0 8 1.2Z"/>
</svg>"#;

pub const ICON_GDRIVE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M6.1 2.25h3.8l4.35 7.55-1.9 3.3H3.65L1.75 9.8 6.1 2.25Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/>
  <path d="M6.1 2.25 10.45 9.8H14.25M1.75 9.8h8.7M9.9 2.25 5.55 9.8l-1.9 3.3" stroke="currentColor" stroke-width="1.15" stroke-linejoin="round"/>
</svg>"#;

pub const ICON_EXTERNAL_LINK_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M6.5 3.5H3.75A1.25 1.25 0 0 0 2.5 4.75v7.5A1.25 1.25 0 0 0 3.75 13.5h7.5a1.25 1.25 0 0 0 1.25-1.25V9.5M9.5 2.5h4v4M13.5 2.5 7 9" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"#;

static SCRIBA_MARK_LIGHT: OnceLock<Arc<Image>> = OnceLock::new();
static SCRIBA_MARK_DARK: OnceLock<Arc<Image>> = OnceLock::new();

/// Renders the custom Scriba brand mark adapted for dark or light themes.
pub fn render_scriba_logo(size_px: f32, is_dark: bool) -> AnyElement {
    let image = if is_dark {
        SCRIBA_MARK_LIGHT.get_or_init(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../assets/scriba-mark-light.png").to_vec(),
            ))
        })
    } else {
        SCRIBA_MARK_DARK.get_or_init(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../assets/scriba-mark-dark.png").to_vec(),
            ))
        })
    };
    img(Arc::clone(image))
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

/// Renders a crisp monochrome SVG icon tinted with `color`.
pub fn render_mono_svg(data: &'static [u8], size_px: f32, color: gpui::Hsla) -> AnyElement {
    svg()
        .data(data)
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .text_color(color)
        .into_any_element()
}

/// Chooses the matching Nautilus-style sidebar icon for a user dir or bookmark URI.
pub fn render_sidebar_folder_icon(
    uri: &scriba_core::ScribaUri,
    user_dirs: &scriba_core::UserDirs,
    is_active: bool,
    color: gpui::Hsla,
) -> AnyElement {
    if user_dirs.documents.as_ref() == Some(uri) {
        render_mono_svg(ICON_DOCUMENTS_SVG, 15.0, color)
    } else if user_dirs.music.as_ref() == Some(uri) {
        render_mono_svg(ICON_MUSIC_SVG, 15.0, color)
    } else if user_dirs.pictures.as_ref() == Some(uri) {
        render_mono_svg(ICON_PICTURES_SVG, 15.0, color)
    } else if user_dirs.videos.as_ref() == Some(uri) {
        render_mono_svg(ICON_VIDEOS_SVG, 15.0, color)
    } else if user_dirs.downloads.as_ref() == Some(uri) {
        render_mono_svg(ICON_DOWNLOADS_SVG, 15.0, color)
    } else {
        render_folder_svg(15.0, is_active, color)
    }
}

/// Renders a crisp outline folder SVG tinted with `color`.
pub fn render_folder_svg(size_px: f32, open: bool, color: gpui::Hsla) -> AnyElement {
    let data = if open {
        FOLDER_OPEN_SVG
    } else {
        FOLDER_OUTLINE_SVG
    };
    svg()
        .data(data)
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .text_color(color)
        .into_any_element()
}

/// Renders a minimalist outline folder icon (for directories) or system full-color MIME icon /
/// shared thumbnail (for files) in either Grid View or List View.
pub fn render_entry_icon(
    entry: &VfsEntry,
    thumb_path: Option<PathBuf>,
    icon_path: Option<PathBuf>,
    is_grid: bool,
    grid_box: (f32, f32),
    grid_icon_px: f32,
    t: Theme,
) -> AnyElement {
    let (box_w, box_h) = grid_box;
    if entry.is_dir_like() {
        let color = match entry.kind {
            FileKind::Symlink { broken: true, .. } => t.danger,
            FileKind::Symlink { .. } => t.accent_symlink,
            _ => t.accent_dir,
        };
        if is_grid {
            return svg()
                .data(FOLDER_GRID_SVG)
                .w(px(grid_icon_px))
                .h(px(grid_icon_px))
                .flex_shrink_0()
                .text_color(color)
                .into_any_element();
        }
        return render_folder_svg(16.0, false, color);
    }

    if matches!(entry.kind, FileKind::Symlink { broken: true, .. }) {
        let size = if is_grid { grid_icon_px * 0.75 } else { 15.0 };
        return svg()
            .data(FALLBACK_FILE_SVG)
            .w(px(size))
            .h(px(size))
            .flex_shrink_0()
            .text_color(t.danger)
            .into_any_element();
    }

    if let Some(path) = thumb_path {
        if is_grid {
            return div()
                .w(px(box_w))
                .h(px(box_h))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .rounded(px(3.0))
                .child(
                    img(path)
                        .max_w(px(box_w))
                        .max_h(px(box_h))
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
        let size = if is_grid { grid_icon_px } else { 18.0 };
        return img(path)
            .w(px(size))
            .h(px(size))
            .flex_shrink_0()
            .object_fit(ObjectFit::Contain)
            .into_any_element();
    }

    let size = if is_grid { grid_icon_px * 0.75 } else { 15.0 };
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

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use scriba_core::{SortDirection, SortField, SortSpec};
use serde::{Deserialize, Serialize};

use crate::state::ViewMode;

/// Theme mode selection persisted in `~/.config/scriba/config.toml`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    #[default]
    Auto,
    #[serde(alias = "dark", alias = "delta-dark")]
    CarbonDark,
    #[serde(alias = "zed-dark")]
    SlateDark,
    #[serde(alias = "light", alias = "zed-light")]
    PureLight,
    PaperLight,
}

/// View mode serialized in TOML config.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigViewMode {
    List,
    #[default]
    Grid,
    Graph,
}

impl From<ConfigViewMode> for ViewMode {
    fn from(value: ConfigViewMode) -> Self {
        match value {
            ConfigViewMode::List => Self::List,
            ConfigViewMode::Grid => Self::Grid,
            ConfigViewMode::Graph => Self::Graph,
        }
    }
}

impl From<ViewMode> for ConfigViewMode {
    fn from(value: ViewMode) -> Self {
        match value {
            ViewMode::List => Self::List,
            ViewMode::Grid => Self::Grid,
            ViewMode::Graph => Self::Graph,
        }
    }
}

/// Sort field serialized in TOML config.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigSortField {
    Name,
    Size,
    #[default]
    Modified,
    #[serde(alias = "kind")]
    Type,
}

impl From<ConfigSortField> for SortField {
    fn from(value: ConfigSortField) -> Self {
        match value {
            ConfigSortField::Name => Self::Name,
            ConfigSortField::Size => Self::Size,
            ConfigSortField::Modified => Self::Modified,
            ConfigSortField::Type => Self::Kind,
        }
    }
}

impl From<SortField> for ConfigSortField {
    fn from(value: SortField) -> Self {
        match value {
            SortField::Name => Self::Name,
            SortField::Size => Self::Size,
            SortField::Modified => Self::Modified,
            SortField::Kind => Self::Type,
        }
    }
}

/// Sort direction serialized in TOML config.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigSortDirection {
    #[serde(alias = "ascending")]
    Asc,
    #[default]
    #[serde(alias = "descending")]
    Desc,
}

impl From<ConfigSortDirection> for SortDirection {
    fn from(value: ConfigSortDirection) -> Self {
        match value {
            ConfigSortDirection::Asc => Self::Ascending,
            ConfigSortDirection::Desc => Self::Descending,
        }
    }
}

impl From<SortDirection> for ConfigSortDirection {
    fn from(value: SortDirection) -> Self {
        match value {
            SortDirection::Ascending => Self::Asc,
            SortDirection::Descending => Self::Desc,
        }
    }
}

/// User-facing Scriba configuration (`~/.config/scriba/config.toml`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScribaConfig {
    pub theme_mode: ThemeMode,
    pub show_hidden: bool,
    pub directories_first: bool,
    pub sort_field: ConfigSortField,
    pub sort_direction: ConfigSortDirection,
    pub default_view: ConfigViewMode,
    pub sidebar_visible: bool,
    pub preview_visible: bool,
}

impl Default for ScribaConfig {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Auto,
            show_hidden: false,
            directories_first: true,
            sort_field: ConfigSortField::Modified,
            sort_direction: ConfigSortDirection::Desc,
            default_view: ConfigViewMode::Grid,
            sidebar_visible: true,
            preview_visible: false,
        }
    }
}

impl ScribaConfig {
    pub fn sort_spec(&self) -> SortSpec {
        SortSpec {
            field: self.sort_field.into(),
            direction: self.sort_direction.into(),
            directories_first: self.directories_first,
        }
    }

    pub fn set_sort_spec(&mut self, spec: SortSpec) {
        self.sort_field = spec.field.into();
        self.sort_direction = spec.direction.into();
        self.directories_first = spec.directories_first;
    }

    pub fn config_path() -> PathBuf {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| {
                let home = std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("/"));
                home.join(".config")
            });
        base.join("scriba").join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        toml::from_str(&raw).unwrap_or_else(|err| {
            eprintln!("scriba: failed to parse config {}: {err}", path.display());
            Self::default()
        })
    }

    pub fn save(&self) -> std::io::Result<()> {
        static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = toml::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!("config.toml.tmp.{}.{}", std::process::id(), seq));
        if let Err(err) = std::fs::write(&tmp, body) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        if let Err(err) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_partial_toml_with_defaults() {
        let defaults = ScribaConfig::default();
        assert_eq!(defaults.default_view, ConfigViewMode::Grid);

        let cfg: ScribaConfig = toml::from_str(
            r#"
theme_mode = "light"
show_hidden = true
default_view = "list"
"#,
        )
        .unwrap();
        assert_eq!(cfg.theme_mode, ThemeMode::PureLight);
        assert!(cfg.show_hidden);
        assert!(cfg.directories_first);
        assert_eq!(cfg.default_view, ConfigViewMode::List);
        assert!(cfg.sidebar_visible);

        for (raw, expected) in [
            ("auto", ThemeMode::Auto),
            ("carbon-dark", ThemeMode::CarbonDark),
            ("dark", ThemeMode::CarbonDark),
            ("delta-dark", ThemeMode::CarbonDark),
            ("slate-dark", ThemeMode::SlateDark),
            ("zed-dark", ThemeMode::SlateDark),
            ("pure-light", ThemeMode::PureLight),
            ("light", ThemeMode::PureLight),
            ("zed-light", ThemeMode::PureLight),
            ("paper-light", ThemeMode::PaperLight),
        ] {
            let c: ScribaConfig = toml::from_str(&format!("theme_mode = \"{raw}\"\n")).unwrap();
            assert_eq!(c.theme_mode, expected, "failed for {raw}");
        }

        let g: ScribaConfig = toml::from_str("default_view = \"graph\"\n").unwrap();
        assert_eq!(g.default_view, ConfigViewMode::Graph);
        assert_eq!(ViewMode::from(g.default_view), ViewMode::Graph);
        assert_eq!(ConfigViewMode::from(ViewMode::List), ConfigViewMode::List);
        assert_eq!(ConfigViewMode::from(ViewMode::Grid), ConfigViewMode::Grid);
        assert_eq!(ConfigViewMode::from(ViewMode::Graph), ConfigViewMode::Graph);

        // Sort defaults and backward-compatible partial TOML without sort keys.
        assert_eq!(defaults.sort_field, ConfigSortField::Modified);
        assert_eq!(defaults.sort_direction, ConfigSortDirection::Desc);
        assert_eq!(
            defaults.sort_spec(),
            SortSpec {
                field: SortField::Modified,
                direction: SortDirection::Descending,
                directories_first: true,
            }
        );
        assert_eq!(cfg.sort_spec(), defaults.sort_spec());

        let aliased: ScribaConfig = toml::from_str(
            r#"
sort_field = "kind"
sort_direction = "ascending"
directories_first = false
"#,
        )
        .unwrap();
        assert_eq!(
            aliased.sort_spec(),
            SortSpec {
                field: SortField::Kind,
                direction: SortDirection::Ascending,
                directories_first: false,
            }
        );

        let desc_alias: ScribaConfig =
            toml::from_str("sort_field = \"type\"\nsort_direction = \"descending\"\n").unwrap();
        assert_eq!(desc_alias.sort_field, ConfigSortField::Type);
        assert_eq!(desc_alias.sort_direction, ConfigSortDirection::Desc);
    }
}

//! Persistent user configuration (`~/.decibles/config.toml`).
//!
//! Every field has a `#[serde(default)]`-backed default so configuration
//! written by older versions keeps loading as new fields are added, and
//! missing files fall back to defaults on first launch.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};

/// Application theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Cross-cutting application preferences.
    pub general: GeneralConfig,
    /// Appearance and editor surface settings.
    pub ui: UiConfig,
    /// Built-in terminal behaviour.
    pub terminal: TerminalConfig,
    /// Project history and defaults.
    pub project: ProjectConfig,
    /// Decibles+ package system settings.
    pub packs: PacksConfig,
    /// Security settings for the package system.
    pub security: SecurityConfig,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PacksConfig {
    /// Path to the `registry.toml` consumed by the toolchain browser.
    /// `None` uses `~/.decibles/registry.toml`.
    pub registry_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecurityConfig {
    /// Minisign public key (base64) for registry signature verification.
    /// When set, registry installs verify `registry.toml.minisig` signatures
    /// before downloading; when unset, installs warn instead (checksums on
    /// the archives themselves are always enforced).
    pub trusted_registry_key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    /// UI theme.
    pub theme: Theme,
    /// Local diagnostics only; no telemetry is sent. Kept as a field so the
    /// contract is explicit and future opt-in analytics have a stable key.
    pub telemetry_enabled: bool,
    /// Offer pre-release toolchain packs from the registry.
    pub prerelease_packs: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Base UI font size in points.
    pub font_size: f32,
    /// Optional path to a TTF/OTF font file loaded at startup (e.g. for CJK).
    pub font_path: Option<PathBuf>,
    /// Show line numbers in the editor.
    pub show_line_numbers: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            font_size: 14.0,
            font_path: None,
            show_line_numbers: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalConfig {
    /// Maximum number of output lines kept in the terminal scroll buffer.
    pub max_buffer_lines: usize,
    /// Shell override; platform default is used when unset.
    pub shell: Option<String>,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            max_buffer_lines: 5_000,
            shell: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectConfig {
    /// Most recently opened projects, newest first.
    pub recent_projects: Vec<PathBuf>,
    /// Maximum entries retained in the recent list.
    pub max_recent: usize,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            recent_projects: Vec::new(),
            max_recent: 10,
        }
    }
}

impl Config {
    /// Load configuration from `path`. A missing file yields the defaults;
    /// a malformed file is an error the caller must surface to the user.
    pub fn load(path: &Path) -> CoreResult<Config> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|source| CoreError::ConfigParse {
                path: path.to_path_buf(),
                source,
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(err) => Err(err.into()),
        }
    }

    /// Persist configuration to `path`, creating parent directories.
    pub fn save(&self, path: &Path) -> CoreResult<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self).map_err(|source| CoreError::ConfigWrite {
            path: path.to_path_buf(),
            source,
        })?;
        std::fs::write(path, text)?;
        Ok(())
    }

    /// Add a project to the recent list (deduplicated, newest first, trimmed
    /// to `max_recent`). Persists nothing; callers decide when to save.
    pub fn push_recent(&mut self, project_dir: &Path) {
        let entry = project_dir.to_path_buf();
        self.project.recent_projects.retain(|p| p != &entry);
        self.project.recent_projects.insert(0, entry);
        if self.project.recent_projects.len() > self.project.max_recent {
            self.project
                .recent_projects
                .truncate(self.project.max_recent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_preserves_values() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");

        let mut cfg = Config::default();
        cfg.ui.font_size = 16.0;
        cfg.terminal.max_buffer_lines = 2_000;
        cfg.push_recent(Path::new("/tmp/demo"));
        cfg.save(&path).unwrap();

        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn missing_file_yields_defaults() {
        let missing = Path::new("/nonexistent/decibles/config.toml");
        let cfg = Config::load(missing).unwrap();
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn unknown_fields_and_missing_sections_are_tolerated() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, "[terminal]\nmax_buffer_lines = 77\n").unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.terminal.max_buffer_lines, 77);
        assert_eq!(cfg.ui.font_size, 14.0);
    }

    #[test]
    fn recent_projects_dedup_and_trim() {
        let mut cfg = Config::default();
        cfg.project.max_recent = 3;
        for name in ["a", "b", "c", "a"] {
            cfg.push_recent(Path::new(name));
        }
        assert_eq!(
            cfg.project.recent_projects,
            vec![PathBuf::from("a"), PathBuf::from("c"), PathBuf::from("b")]
        );
    }

    #[test]
    fn malformed_config_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, "not [valid toml").unwrap();
        assert!(matches!(
            Config::load(&path),
            Err(CoreError::ConfigParse { .. })
        ));
    }
}

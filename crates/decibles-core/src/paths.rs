//! The `~/.decibles/` home layout.
//!
//! Directory contract (docs/DECIBLES_HOME.md):
//!
//! ```text
//! ~/.decibles/
//!   config.toml      user configuration
//!   logs/            rolling daily log files
//!   tmp/             staging directories for transactional operations
//!   store/           content-addressed component store
//!   packs/           installed toolchain packs (manifest-driven)
//!   cache/           download cache
//! ```
//!
//! Everything is relocatable via the `DECIBLES_HOME` environment variable.

use std::fs;
use std::path::PathBuf;

/// Resolve the user home directory: explicit override, then `HOME`, then
/// `USERPROFILE` (Windows), then the current directory as a last resort.
pub fn home_dir(override_dir: Option<&str>) -> PathBuf {
    if let Some(dir) = override_dir {
        return PathBuf::from(dir);
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Resolve the Decibles home directory (`~/.decibles` by default), honouring
/// the `DECIBLES_HOME` environment variable.
pub fn decibles_home(home_override: Option<&str>) -> PathBuf {
    if let Some(dir) = std::env::var_os("DECIBLES_HOME") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    home_dir(home_override).join(".decibles")
}

/// Absolute paths for every well-known location under the Decibles home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// `~/.decibles`
    pub home: PathBuf,
    /// `~/.decibles/logs`
    pub logs: PathBuf,
    /// `~/.decibles/tmp`
    pub tmp: PathBuf,
    /// `~/.decibles/store`
    pub store: PathBuf,
    /// `~/.decibles/packs`
    pub packs: PathBuf,
    /// `~/.decibles/cache`
    pub cache: PathBuf,
    /// `~/.decibles/config.toml`
    pub config_file: PathBuf,
}

impl Paths {
    /// Resolve paths from the ambient environment.
    pub fn resolve() -> Self {
        Self::resolve_from(decibles_home(None))
    }

    /// Resolve paths under an explicit home (used by tests and `--home` flags).
    pub fn resolve_from(home: PathBuf) -> Self {
        Self {
            config_file: home.join("config.toml"),
            logs: home.join("logs"),
            tmp: home.join("tmp"),
            store: home.join("store"),
            packs: home.join("packs"),
            cache: home.join("cache"),
            home,
        }
    }

    /// Create every directory in the layout if missing. Missing directories
    /// are not fatal on first launch, so callers log rather than panic here.
    pub fn ensure(&self) -> std::io::Result<()> {
        for dir in [&self.logs, &self.tmp, &self.store, &self.packs, &self.cache] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_override_wins() {
        assert_eq!(home_dir(Some("/tmp/x")), PathBuf::from("/tmp/x"));
    }

    #[test]
    fn layout_is_complete() {
        let home = PathBuf::from("/tmp/fake-home");
        let p = Paths::resolve_from(home.clone());
        assert_eq!(p.logs, home.join("logs"));
        assert_eq!(p.tmp, home.join("tmp"));
        assert_eq!(p.store, home.join("store"));
        assert_eq!(p.packs, home.join("packs"));
        assert_eq!(p.cache, home.join("cache"));
        assert_eq!(p.config_file, home.join("config.toml"));
    }

    #[test]
    fn ensure_creates_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::resolve_from(tmp.path().to_path_buf());
        p.ensure().unwrap();
        for dir in [&p.logs, &p.tmp, &p.store, &p.packs, &p.cache] {
            assert!(dir.is_dir(), "missing {}", dir.display());
        }
    }
}

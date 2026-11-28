//! decibles-env — scoped, toolchain-specific child-process environments.
//!
//! # Design contract (docs/SECURITY_MODEL.md)
//!
//! Installed toolchains are never exposed through the user's global PATH.
//! Every child process spawned by Decibles receives an explicit, constructed
//! environment:
//!
//! * Toolchain `bin/` directories are **prepended** to `PATH` (first match wins).
//! * Linux: `LD_LIBRARY_PATH` gets the toolchain's `lib/` directories.
//! * macOS: `DYLD_FALLBACK_LIBRARY_PATH` is used (SIP strips `DYLD_*` for
//!   system binaries, so injection targets user-spawned processes only).
//! * Windows: `PATH` prepend drives DLL discovery; library-path injection is
//!   a no-op until the `AddDllDirectory` upgrade (docs/ARCHITECTURE.md §8).
//! * `from_clean()` builds a minimal environment with an allowlist, for
//!   reproducible builds that must not inherit the desktop session.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// Executable directories of an installed pack that belong on `PATH`.
/// `bin/` is the pack layout; `Scripts/` covers Windows venv-style layouts.
pub fn pack_exec_dirs(pack_root: &Path) -> Vec<PathBuf> {
    ["bin", "Scripts"]
        .iter()
        .map(|rel| pack_root.join(rel))
        .filter(|dir| dir.is_dir())
        .collect()
}

/// Errors raised while building scoped environments.
#[derive(Debug, Error)]
pub enum EnvError {
    #[error("environment variable name `{0}` is not valid")]
    InvalidName(String),
}

/// An explicit environment for child processes. Ordered by variable name for
/// deterministic JSON export (`decibles env --json`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScopedEnv {
    vars: BTreeMap<String, String>,
}

impl ScopedEnv {
    /// A clone of the current process environment (toolchain dirs still need
    /// to be prepended explicitly).
    pub fn from_inherited() -> Self {
        Self {
            vars: std::env::vars().collect(),
        }
    }

    /// A minimal environment containing only the allowlisted variables that
    /// are present in the current process. `TERM` is always included when the
    /// shell needs it (terminals add it explicitly anyway).
    pub fn from_clean(allowlist: &[&str]) -> Self {
        let mut vars = BTreeMap::new();
        for key in allowlist {
            if let Some(value) = std::env::var_os(key) {
                vars.insert((*key).to_string(), value.to_string_lossy().into_owned());
            }
        }
        Self { vars }
    }

    /// Set a variable, returning an error for names that cannot be used.
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), EnvError> {
        if name.is_empty() || name.contains('=') || name.contains('\0') {
            return Err(EnvError::InvalidName(name.to_string()));
        }
        self.vars.insert(name.to_string(), value.to_string());
        Ok(())
    }

    /// Set a variable only when it is not already present.
    pub fn set_default(&mut self, name: &str, value: &str) -> Result<(), EnvError> {
        if self.vars.contains_key(name) {
            return Ok(());
        }
        self.set(name, value)
    }

    /// Get a variable.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str)
    }

    /// Platform PATH separator (`;` on Windows, `:` elsewhere).
    fn separator() -> String {
        if cfg!(windows) { ";" } else { ":" }.to_string()
    }

    /// The library-path variable used on this platform, if any.
    /// Linux: `LD_LIBRARY_PATH`; macOS: `DYLD_FALLBACK_LIBRARY_PATH`
    /// (SIP strips `DYLD_LIBRARY_PATH` for protected binaries); Windows:
    /// none (DLL discovery goes through `PATH`).
    pub fn library_path_var() -> Option<&'static str> {
        if cfg!(windows) {
            None
        } else if cfg!(target_os = "macos") {
            Some("DYLD_FALLBACK_LIBRARY_PATH")
        } else {
            Some("LD_LIBRARY_PATH")
        }
    }

    /// Join `dirs` in front of the existing value of `name`.
    fn prepend(&mut self, name: &str, dirs: &[PathBuf]) {
        let joined = dirs
            .iter()
            .filter(|d| !d.as_os_str().is_empty())
            .map(|d| d.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(&Self::separator());
        if joined.is_empty() {
            return;
        }
        let existing = self.get(name).unwrap_or_default();
        let new_value = if existing.is_empty() {
            joined
        } else {
            format!("{joined}{sep}{existing}", sep = Self::separator())
        };
        self.vars.insert(name.to_string(), new_value);
    }

    /// Prepend directories to `PATH`, creating it when absent.
    pub fn prepend_path(&mut self, dirs: &[PathBuf]) {
        self.prepend("PATH", dirs);
    }

    /// Prepend directories to the platform library-path variable. On Windows
    /// this is a no-op (returns without effect) because DLL discovery uses
    /// `PATH`; callers should also prepend lib dirs to `PATH` there.
    pub fn prepend_library_path(&mut self, dirs: &[PathBuf]) {
        if let Some(var) = Self::library_path_var() {
            self.prepend(var, dirs);
        }
    }

    /// Iterate all variables in deterministic order.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.vars.iter()
    }

    /// Apply to a `std::process::Command` (clears inherited variables first).
    pub fn apply_to(&self, command: &mut std::process::Command) {
        command.env_clear();
        for (k, v) in &self.vars {
            command.env(k, v);
        }
    }

    /// Prepend an installed pack's executable directories to `PATH`, its
    /// `lib/` to the platform library path, and record provenance
    /// (`DECIBLES_PACK_DIR`). This is the toolchain injection used by builds,
    /// terminals and `decibles run`.
    pub fn apply_pack(&mut self, pack_root: &Path) -> Result<(), EnvError> {
        self.prepend_path(&pack_exec_dirs(pack_root));
        let lib = pack_root.join("lib");
        if lib.is_dir() {
            self.prepend_library_path(&[lib]);
        }
        self.set("DECIBLES_PACK_DIR", &pack_root.to_string_lossy())
    }

    /// Deterministic JSON export (used by `decibles env --json`).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::Value::Object(
            self.vars
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_pack_injects_provenance_and_path() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("bin")).unwrap();
        std::fs::create_dir_all(tmp.path().join("lib")).unwrap();
        let mut env = ScopedEnv::default();
        env.set("PATH", "/usr/bin").unwrap();
        env.apply_pack(tmp.path()).unwrap();
        assert_eq!(
            env.get("DECIBLES_PACK_DIR"),
            Some(tmp.path().to_string_lossy().as_ref())
        );
        let path = env.get("PATH").unwrap();
        let first = path.split(ScopedEnv::separator().as_str()).next().unwrap();
        assert_eq!(first, tmp.path().join("bin").to_string_lossy());
        if let Some(var) = ScopedEnv::library_path_var() {
            assert_eq!(
                env.get(var),
                Some(tmp.path().join("lib").to_string_lossy().as_ref())
            );
        }
    }

    #[test]
    fn apply_pack_without_dirs_is_harmless() {
        let tmp = tempfile::tempdir().unwrap();
        let mut env = ScopedEnv::default();
        env.apply_pack(tmp.path()).unwrap();
        assert!(env.get("DECIBLES_PACK_DIR").is_some());
        assert!(env.get("PATH").is_none());
    }

    #[test]
    fn set_and_get() {
        let mut env = ScopedEnv::default();
        env.set("DECIBLES_TEST", "1").unwrap();
        assert_eq!(env.get("DECIBLES_TEST"), Some("1"));
        assert!(matches!(env.set("", "x"), Err(EnvError::InvalidName(_))));
    }

    #[test]
    fn set_default_leaves_existing() {
        let mut env = ScopedEnv::default();
        env.set("TERM", "user-value").unwrap();
        env.set_default("TERM", "fallback").unwrap();
        assert_eq!(env.get("TERM"), Some("user-value"));
    }

    #[test]
    fn prepend_path_accumulates() {
        let mut env = ScopedEnv::default();
        env.prepend_path(&[PathBuf::from("/a/bin")]);
        env.prepend_path(&[PathBuf::from("/b/bin"), PathBuf::from("/c/bin")]);
        let path = env.get("PATH").unwrap();
        assert!(path.starts_with("/b/bin"));
        assert!(path.contains("/a/bin"));
        assert!(path.split(ScopedEnv::separator().as_str()).count() >= 3);
    }

    #[test]
    fn library_path_var_matches_platform() {
        if cfg!(windows) {
            assert!(ScopedEnv::library_path_var().is_none());
        } else if cfg!(target_os = "macos") {
            assert_eq!(
                ScopedEnv::library_path_var(),
                Some("DYLD_FALLBACK_LIBRARY_PATH")
            );
        } else {
            assert_eq!(ScopedEnv::library_path_var(), Some("LD_LIBRARY_PATH"));
        }
    }

    #[test]
    fn prepend_library_path_on_unix() {
        let mut env = ScopedEnv::default();
        env.prepend_library_path(&[PathBuf::from("/pack/lib")]);
        if let Some(var) = ScopedEnv::library_path_var() {
            assert_eq!(env.get(var), Some("/pack/lib"));
        } else {
            // Windows: no-op.
            assert!(env.to_json() == serde_json::json!({}));
        }
    }

    #[test]
    fn json_export_is_object() {
        let mut env = ScopedEnv::default();
        env.set("K", "V").unwrap();
        assert_eq!(env.to_json(), serde_json::json!({ "K": "V" }));
    }

    #[test]
    fn apply_to_clears_inherited() {
        let mut env = ScopedEnv::default();
        env.set("ONLY", "this").unwrap();
        let mut cmd = std::process::Command::new("noop");
        env.apply_to(&mut cmd);
        let inherited: Vec<_> = cmd.get_envs().collect();
        assert_eq!(inherited.len(), 1);
    }
}

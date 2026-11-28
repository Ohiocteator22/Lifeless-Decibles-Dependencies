//! decibles-core — foundational types shared by every Decibles crate.
//!
//! This crate deliberately has no UI, process, or network logic. It contains
//! only what every other crate needs:
//!
//! * [`error`] — the shared error type and result alias.
//! * [`paths`] — the `~/.decibles/` home layout (see docs/DECIBLES_HOME.md).
//! * [`config`] — persistent user configuration (`config.toml`).
//! * [`logging`] — file-based structured logging via `tracing`.
//!
//! Conventions for all Decibles crates (docs/ARCHITECTURE.md):
//! * Every crate defines its own `thiserror` error enum; cross-crate errors
//!   are converted at the call site, never downcast dynamically.
//! * No crate other than `decibles-app` may mutate process-global state
//!   (environment variables, working directory, log subscriber).

pub mod config;
pub mod error;
pub mod logging;
pub mod paths;

pub use config::{Config, Theme};
pub use error::{CoreError, CoreResult};
pub use paths::Paths;

/// Human-facing product name.
pub const APP_NAME: &str = "Decibles";

/// Crate version, used for `--version` output and diagnostics export.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_matches_workspace() {
        // The workspace pins one version for all crates; pre-1.0 it carries
        // a `-dev` suffix (docs/VERSIONING.md). Format check instead of a
        // literal so milestone bumps stay green.
        let v = version();
        let (numbers, suffix) = v.split_once('-').unwrap_or((v, ""));
        let parts: Vec<&str> = numbers.split('.').collect();
        assert_eq!(parts.len(), 3, "semver triple: {v}");
        assert!(parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit())));
        assert_eq!(suffix, "dev", "pre-1.0 versions are `-dev`");
    }
}

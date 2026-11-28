//! decibles-archive — secure `.tar.zst` extraction for Decibles+ toolchain packs.
//!
//! # Design contract (docs/MANIFEST_SPEC.md, docs/SECURITY_MODEL.md)
//!
//! A Decibles+ pack is a POSIX tar stream compressed with Zstandard. Unlike a
//! general-purpose unarchiver, Decibles *controls the pack format*, so the
//! extractor defends by design rather than by exception:
//!
//! 1. The **first** entry must be `decibles-manifest.toml`, a TOML file that
//!    lists every other entry (path, size, SHA-256) plus a total-size budget.
//! 2. Only regular files and directories are allowed. Symlinks, hardlinks and
//!    device nodes are refused outright (RUSTSEC-2026-0067 / RUSTSEC-2026-0113
//!    show why link-following extraction is a recurring bug class).
//! 3. Every subsequent entry is validated against the manifest: declared,
//!    path-safe, exact size, exact content hash. Nothing undeclared is written.
//! 4. Files are written into a staging directory next to the target and moved
//!    into place at the end, so a failed extraction never leaves a
//!    half-installed pack (transactional install).
//! 5. Extraction can be cancelled and reports progress; both are wired into
//!    the toolchain browser UI.

pub mod extract;

use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use extract::{DefaultExtractor, ExtractOptions, ExtractProgress};

/// Reserved manifest entry name; it must be the first entry in the archive.
pub const MANIFEST_ENTRY: &str = "decibles-manifest.toml";

/// Upper bound on manifest-declared entries; a pack larger than this is a
/// malformed pack, not a legitimate toolchain.
pub const MAX_FILE_COUNT: u64 = 1_000_000;

/// Hard cap on the declared uncompressed budget (8 GiB) independent of the
/// manifest's own `total_bytes`; a pack declaring more is malformed.
pub const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Errors raised during archive validation and extraction.
#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("archive manifest error: {0}")]
    Manifest(String),

    #[error("unsafe archive entry `{path}`: {reason}")]
    UnsafeEntry { path: String, reason: String },

    #[error("integrity failure for `{path}`: {reason}")]
    Integrity { path: String, reason: String },

    #[error("operation cancelled")]
    Cancelled,
}

/// The `decibles-manifest.toml` carried as the first archive entry.
///
/// The manifest is the source of truth for what extraction may write; the
/// archive must match it exactly (no extra, missing, or oversized entries).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackManifest {
    /// Manifest schema version, currently `1`.
    pub schema_version: u32,
    /// Pack identifier, e.g. `python-pack`.
    pub pack_id: String,
    /// Pack version, e.g. `3.12.7-1`.
    pub pack_version: String,
    /// Total uncompressed size budget in bytes; extraction stops once the
    /// budget is reached (decompression-bomb guard).
    pub total_bytes: u64,
    /// Number of declared files.
    pub file_count: u64,
    /// Every file the archive may contain.
    pub files: Vec<PackFileEntry>,
}

/// One declared file in a pack manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackFileEntry {
    /// Relative, slash-separated path inside the pack.
    pub path: String,
    /// Exact size in bytes.
    pub size: u64,
    /// Lowercase hex SHA-256 of the file contents.
    pub sha256: String,
}

impl PackManifest {
    /// Parse and validate a manifest from its TOML representation.
    /// All declared paths are path-safety-checked up front so a malformed
    /// manifest is refused before any byte is written.
    pub fn parse(text: &str) -> Result<Self, ArchiveError> {
        let manifest: PackManifest = toml::from_str(text)
            .map_err(|e| ArchiveError::Manifest(format!("could not parse manifest: {e}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Structural validation of a parsed manifest.
    pub fn validate(&self) -> Result<(), ArchiveError> {
        if self.schema_version != 1 {
            return Err(ArchiveError::Manifest(format!(
                "unsupported schema_version {} (expected 1)",
                self.schema_version
            )));
        }
        if self.file_count != self.files.len() as u64 {
            return Err(ArchiveError::Manifest(format!(
                "file_count {} does not match {} listed files",
                self.file_count,
                self.files.len()
            )));
        }
        if self.file_count > MAX_FILE_COUNT {
            return Err(ArchiveError::Manifest(format!(
                "pack declares {file_count} files, above the {MAX_FILE_COUNT} guard",
                file_count = self.file_count
            )));
        }
        let sum: u64 = self.files.iter().map(|f| f.size).sum();
        if sum != self.total_bytes {
            return Err(ArchiveError::Manifest(format!(
                "total_bytes {total} does not match declared file sizes ({sum})",
                total = self.total_bytes
            )));
        }
        if self.total_bytes > MAX_TOTAL_BYTES {
            return Err(ArchiveError::Manifest(format!(
                "pack budget {} bytes exceeds the hard cap {}",
                self.total_bytes, MAX_TOTAL_BYTES
            )));
        }
        for file in &self.files {
            validate_entry_path(&file.path).map_err(|reason| {
                ArchiveError::Manifest(format!("unsafe declared path `{}`: {reason}", file.path))
            })?;
        }
        Ok(())
    }

    /// Build a lookup table path → declared entry.
    pub fn file_table(&self) -> std::collections::HashMap<String, PackFileEntry> {
        self.files
            .iter()
            .cloned()
            .map(|f| (f.path.clone(), f))
            .collect()
    }
}

/// Summary of a successful extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractReport {
    pub files_extracted: u64,
    pub bytes_written: u64,
}

/// Cooperative cancellation flag shared with the UI.
#[derive(Debug, Clone, Default)]
pub struct CancelFlag(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl CancelFlag {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Extraction engine interface so alternate backends can be swapped in.
pub trait Extractor: Send + Sync {
    /// Extract `archive` into `target` (created atomically via staging).
    fn extract(&self, archive: &Path, target: &Path) -> Result<ExtractReport, ArchiveError>;
}

/// Build a [`PackManifest`] from entries, enforcing the `MAX_FILE_COUNT`
/// guard. Shared by pack CI tooling and tests.
pub fn build_manifest(
    pack_id: &str,
    pack_version: &str,
    files: Vec<PackFileEntry>,
) -> Result<PackManifest, ArchiveError> {
    let file_count = files.len() as u64;
    if file_count > MAX_FILE_COUNT {
        return Err(ArchiveError::Manifest(format!(
            "pack declares {file_count} files, above the {MAX_FILE_COUNT} guard"
        )));
    }
    let total_bytes = files.iter().map(|f| f.size).sum();
    let manifest = PackManifest {
        schema_version: 1,
        pack_id: pack_id.to_string(),
        pack_version: pack_version.to_string(),
        total_bytes,
        file_count,
        files,
    };
    manifest.validate()?;
    Ok(manifest)
}

/// Validate a manifest entry path for safety (see docs/SECURITY_MODEL.md).
///
/// Rules: relative, slash-separated, UTF-8; no `.`/`..`/empty components; no
/// drive letters, backslashes, or characters invalid on Windows; no
/// Windows-reserved device names; no trailing dots or spaces; never the
/// reserved manifest entry name.
pub fn validate_entry_path(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("empty path".to_string());
    }
    if path == MANIFEST_ENTRY {
        return Err("reserved manifest entry name".to_string());
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err("absolute path".to_string());
    }
    if path.contains('\\') {
        return Err("backslash separator".to_string());
    }
    if path.contains(':') {
        return Err("colon (drive-letter or NTFS stream syntax)".to_string());
    }

    // Allow one trailing slash denoting a directory entry.
    let without_slash = path.strip_suffix('/').unwrap_or(path);

    for component in without_slash.split('/') {
        if component.is_empty() {
            return Err("empty path component".to_string());
        }
        if component == "." || component == ".." {
            return Err("`.` or `..` component".to_string());
        }
        if component
            .chars()
            .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*') || c.is_control())
        {
            return Err("character invalid on Windows filesystems".to_string());
        }
        if component.ends_with('.') || component.ends_with(' ') {
            return Err("trailing dot or space".to_string());
        }
        if is_windows_reserved_name(component) {
            return Err("Windows-reserved device name".to_string());
        }
    }
    Ok(())
}

/// `CON`, `PRN`, `AUX`, `NUL`, `COM1-9`, `LPT1-9` — case-insensitive, with
/// or without an extension.
fn is_windows_reserved_name(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or(component);
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    RESERVED.iter().any(|r| stem.eq_ignore_ascii_case(r))
}

#[cfg(test)]
mod tests;

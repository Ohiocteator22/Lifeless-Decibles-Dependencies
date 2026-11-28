//! The manifest-driven extraction engine.
//!
//! See the crate docs for the security contract. Implementation notes:
//! * Entries are validated against the manifest in a single streaming pass —
//!   the manifest entry must be first, and every later entry is matched as it
//!   is read, so a malicious archive cannot "save" its payload for later.
//! * All writes go into a staging directory created next to the target (same
//!   volume, so the final move is atomic on the same filesystem).
//! * Hashing happens while writing (single pass over decompressed bytes).

use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use tar::EntryType;
use tracing::debug;

use crate::{
    ArchiveError, CancelFlag, ExtractReport, Extractor, PackFileEntry, PackManifest, MANIFEST_ENTRY,
};

/// Parameters for one extraction run.
#[derive(Debug, Default)]
pub struct ExtractOptions {
    /// Cooperative cancellation; checked between entries.
    pub cancel: CancelFlag,
    /// Progress reporting; receiver drops are non-fatal.
    pub progress: Option<Sender<ExtractProgress>>,
}

/// Progress events emitted while extracting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractProgress {
    /// Manifest parsed, extraction starting.
    Started { file_count: u64, total_bytes: u64 },
    /// A file was extracted.
    FileDone {
        path: String,
        file_index: u64,
        file_count: u64,
    },
}

impl DefaultExtractor {
    /// Extract with explicit options (cancellation + progress).
    pub fn extract_with_options(
        &self,
        archive: &Path,
        target: &Path,
        options: &ExtractOptions,
    ) -> Result<ExtractReport, ArchiveError> {
        if options.cancel.is_cancelled() {
            return Err(ArchiveError::Cancelled);
        }
        if target.exists() {
            return Err(ArchiveError::Manifest(format!(
                "target path `{}` already exists",
                target.display()
            )));
        }

        let file = File::open(archive)?;
        let zstd_decoder = zstd::stream::Decoder::new(BufReader::new(file))?;
        let mut tar_archive = tar::Archive::new(zstd_decoder);
        let mut entries = tar_archive.entries()?;

        // --- pass 1: the manifest must be the very first entry -------------
        let first = entries
            .next()
            .ok_or_else(|| ArchiveError::Manifest("archive is empty".into()))??;
        let manifest_path = first.path()?.to_string_lossy().into_owned();
        if manifest_path != MANIFEST_ENTRY {
            return Err(ArchiveError::Manifest(format!(
                "first entry is `{manifest_path}`, expected `{MANIFEST_ENTRY}`"
            )));
        }
        if first.header().entry_type() != EntryType::Regular {
            return Err(ArchiveError::Manifest(
                "manifest entry is not a regular file".into(),
            ));
        }
        let mut manifest_text = String::new();
        BufReader::new(first).read_to_string(&mut manifest_text)?;
        let manifest = PackManifest::parse(&manifest_text)?;
        let mut table = manifest.file_table();
        let file_count = manifest.file_count;
        let total_bytes = manifest.total_bytes;

        let staging = create_staging_dir(target)?;
        let mut files_extracted: u64 = 0;
        let mut bytes_written: u64 = 0;

        let result = (|| {
            if let Some(tx) = &options.progress {
                let _ = tx.send(ExtractProgress::Started {
                    file_count,
                    total_bytes,
                });
            }

            // --- pass 2: stream every remaining entry ----------------------
            for entry in entries {
                if options.cancel.is_cancelled() {
                    return Err(ArchiveError::Cancelled);
                }
                let mut entry = entry?;
                let entry_type = entry.header().entry_type();
                let entry_path = entry.path()?.to_string_lossy().into_owned();

                match entry_type {
                    EntryType::Directory => {
                        // Directories must be prefixes of some declared file.
                        ensure_dir_declared(&entry_path, &manifest.files)?;
                        let dir = staging.join(&entry_path);
                        std::fs::create_dir_all(dir)?;
                        continue;
                    }
                    EntryType::Regular => {}
                    other => {
                        return Err(ArchiveError::UnsafeEntry {
                            path: entry_path,
                            reason: format!(
                                "{other:?} entries (symlinks, hardlinks, devices) are not permitted in packs"
                            ),
                        });
                    }
                }

                let declared =
                    table
                        .remove(&entry_path)
                        .ok_or_else(|| ArchiveError::UnsafeEntry {
                            path: entry_path.clone(),
                            reason: "entry is not declared in the pack manifest".into(),
                        })?;

                let actual_size = entry.header().size()?;
                if actual_size != declared.size {
                    return Err(ArchiveError::Integrity {
                        path: entry_path.clone(),
                        reason: format!(
                            "size {actual_size} does not match declared {}",
                            declared.size
                        ),
                    });
                }
                if bytes_written + declared.size > manifest.total_bytes {
                    return Err(ArchiveError::Manifest(format!(
                        "size budget exceeded while writing `{entry_path}`"
                    )));
                }

                let dest = staging.join(&entry_path);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let written = write_hashed(&mut entry, &dest, &declared.sha256)?;
                apply_entry_mode(&mut entry, &dest);
                bytes_written += written;
                files_extracted += 1;

                if let Some(tx) = &options.progress {
                    let _ = tx.send(ExtractProgress::FileDone {
                        path: entry_path,
                        file_index: files_extracted,
                        file_count,
                    });
                }
            }

            // Every declared file must have been present.
            if !table.is_empty() {
                let missing = table.keys().next().cloned().unwrap_or_default();
                return Err(ArchiveError::Integrity {
                    path: missing,
                    reason: format!(
                        "declared in the manifest but missing from the archive ({} total)",
                        table.len()
                    ),
                });
            }

            // --- publish: move the staging directory into place ------------
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            move_dir(&staging, target)?;
            Ok(ExtractReport {
                files_extracted,
                bytes_written,
            })
        })();

        match result {
            Ok(report) => {
                debug!(
                    "extracted {} files ({} bytes) from {}",
                    report.files_extracted,
                    report.bytes_written,
                    archive.display()
                );
                Ok(report)
            }
            Err(err) => {
                // Transactional guarantee: remove the staging dir on failure.
                let _ = std::fs::remove_dir_all(&staging);
                Err(err)
            }
        }
    }
}

impl Extractor for DefaultExtractor {
    fn extract(&self, archive: &Path, target: &Path) -> Result<ExtractReport, ArchiveError> {
        self.extract_with_options(archive, target, &ExtractOptions::default())
    }
}

/// Apply the tar header's permission mode to the extracted file. Toolchain
/// binaries must stay executable on Unix (Windows modes are ignored).
#[cfg(unix)]
fn apply_entry_mode<R: Read>(entry: &mut tar::Entry<R>, dest: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(mode) = entry.header().mode() {
        let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(mode & 0o7777));
    }
}

#[cfg(windows)]
fn apply_entry_mode<R: Read>(_entry: &mut tar::Entry<R>, _dest: &Path) {}

/// Write the entry to `dest` while hashing; verify the hash afterwards.
fn write_hashed<R: Read>(
    entry: &mut R,
    dest: &Path,
    expected_sha256: &str,
) -> Result<u64, ArchiveError> {
    struct HashingWriter<W: Write> {
        inner: W,
        hasher: Sha256,
        count: u64,
    }
    impl<W: Write> Write for HashingWriter<W> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.inner.write_all(buf)?;
            self.hasher.update(buf);
            self.count += buf.len() as u64;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }

    let out = File::create(dest)?;
    let mut writer = HashingWriter {
        inner: std::io::BufWriter::new(out),
        hasher: Sha256::new(),
        count: 0,
    };
    std::io::copy(entry, &mut writer).map_err(|e| ArchiveError::Integrity {
        path: dest.display().to_string(),
        reason: format!("failed to write entry: {e}"),
    })?;

    let actual = hex::encode(writer.hasher.finalize());
    if actual != expected_sha256.to_ascii_lowercase() {
        return Err(ArchiveError::Integrity {
            path: dest.display().to_string(),
            reason: format!("sha256 mismatch (expected {expected_sha256}, got {actual})"),
        });
    }
    Ok(writer.count)
}

/// Directory entries must be prefixes of at least one declared file path.
fn ensure_dir_declared(
    dir_path: &str,
    declared_files: &[PackFileEntry],
) -> Result<(), ArchiveError> {
    crate::validate_entry_path(dir_path).map_err(|reason| ArchiveError::UnsafeEntry {
        path: dir_path.to_string(),
        reason,
    })?;
    let prefix = dir_path.strip_suffix('/').unwrap_or(dir_path);
    for declared in declared_files {
        if declared.path.starts_with(prefix)
            && declared.path.as_bytes().get(prefix.len()) == Some(&b'/')
        {
            return Ok(());
        }
    }
    Err(ArchiveError::UnsafeEntry {
        path: dir_path.to_string(),
        reason: "directory is not a prefix of any declared file".into(),
    })
}

/// Create a unique staging directory next to `target` (same volume → the
/// final move is a rename).
fn create_staging_dir(target: &Path) -> Result<PathBuf, ArchiveError> {
    let parent = target
        .parent()
        .ok_or_else(|| ArchiveError::Manifest("target has no parent directory".into()))?;
    std::fs::create_dir_all(parent)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let staging = parent.join(format!(
        ".decibles-stage-{}-{:x}",
        nanos,
        std::process::id()
    ));
    std::fs::create_dir(&staging)?;
    Ok(staging)
}

/// Move `from` onto `to`; falls back to a recursive copy when a rename is
/// impossible (e.g. cross-device staging parent chosen by an embedder).
fn move_dir(from: &Path, to: &Path) -> Result<(), ArchiveError> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_dir_recursive(from, to)?;
    std::fs::remove_dir_all(from)?;
    Ok(())
}

fn copy_dir_recursive(from: &Path, to: &Path) -> Result<(), ArchiveError> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

/// The default extractor.
#[derive(Debug, Default)]
pub struct DefaultExtractor;

#[cfg(test)]
mod tests;

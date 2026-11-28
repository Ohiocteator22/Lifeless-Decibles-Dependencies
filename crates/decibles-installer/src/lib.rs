//! decibles-installer — the Decibles+ package installer.
//!
//! # Design contract (docs/SECURITY_MODEL.md, docs/DECIBLES_HOME.md)
//!
//! Installing a pack is a transaction with three independently verifiable
//! layers (docs/SECURITY_MODEL.md §2):
//!
//! 1. the source archive is checksummed (SHA-256, against the registry
//!    release entry or the caller-provided value),
//! 2. extraction is manifest-driven — the archive's own
//!    `decibles-manifest.toml` is enforced 1:1 by `decibles-archive`,
//! 3. the extracted tree is content-hashed into the store
//!    (`decibles-store`) and the pack directory is **hardlinked** from it,
//!    so identical content is stored once and refcounted across packs.
//!
//! An install record (`.decibles-install.json`) is written into the pack
//! directory only after every step succeeded; uninstalling decrements the
//! store reference and removes the tree. Failures at any point leave no
//! half-installed pack behind.
//!
//! Install sources: local paths, `file://` URLs and `https://` URLs
//! (streaming download with progress and cooperative cancellation).

pub mod download;
pub mod registry_sync;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use decibles_archive::{DefaultExtractor, ExtractOptions};
use decibles_core::Paths;
use decibles_store::{ComponentStore, FileStore, StoreKey};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::debug;

pub use decibles_archive::CancelFlag;
pub use download::fetch;

/// The install record file name, written into every pack directory.
pub const INSTALL_RECORD_FILE: &str = ".decibles-install.json";

/// Errors raised by installer operations.
#[derive(Debug, Error)]
pub enum InstallError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("archive error: {0}")]
    Archive(#[from] decibles_archive::ArchiveError),

    #[error("store error: {0}")]
    Store(#[from] decibles_store::StoreError),

    #[error("install record error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("download error: {0}")]
    Download(String),

    #[error("pack `{pack}` {version} is already installed")]
    AlreadyInstalled { pack: String, version: String },

    #[error("pack `{pack}` {version} is not installed")]
    NotInstalled { pack: String, version: String },

    #[error("integrity failure: {0}")]
    Integrity(String),

    #[error("signature verification failed: {0}")]
    Signature(String),

    #[error("operation cancelled")]
    Cancelled,

    #[error("toolchain `{pack}` is not installed ({detail})")]
    ToolchainMissing { pack: String, detail: String },

    #[error("another operation on {pack} {version} is in progress (waited {waited_secs}s)")]
    Busy {
        pack: String,
        version: String,
        waited_secs: u64,
    },
}

/// Progress events emitted during an install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallEvent {
    /// Downloading the source archive (bytes done, total when known).
    Downloading { downloaded: u64, total: Option<u64> },
    /// Hashing the downloaded archive.
    Verifying,
    /// Extracting entries (forwarded from `decibles-archive`).
    Extracting { file_index: u64, file_count: u64 },
    /// Content-hashing the tree into the store.
    Storing { key: String },
    /// Hardlinking the pack directory out of the store.
    Linking,
    /// Installation committed (record written).
    Done,
}

/// One component of an installed pack, as recorded at install time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentRecord {
    /// Component identifier (e.g. `cpython`).
    pub id: String,
    /// Component version as declared by the pack manifest.
    pub version: String,
    /// Store key of the component content, when component-partitioned.
    pub store_key: Option<String>,
    /// True when identical content was already in the store.
    pub reused: bool,
}

/// The JSON install record persisted inside every pack directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRecord {
    /// Record schema version, currently `1`.
    pub schema_version: u32,
    pub pack_id: String,
    pub pack_version: String,
    /// Unix timestamp of the install.
    pub installed_at: u64,
    /// SHA-256 of the source archive (dedup + provenance).
    pub archive_sha256: String,
    /// Store key of the installed tree.
    pub store_key: String,
    /// Components declared at install time (may be empty for monolithic packs).
    pub components: Vec<ComponentRecord>,
}

/// Summary of a successful install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    pub record: InstallRecord,
    /// Pack directory that now holds the hardlinked tree.
    pub pack_dir: PathBuf,
    /// True when identical content was already in the store (shared reuse).
    pub reused: bool,
}

/// Disk usage of the Decibles+ data directories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StorageUsage {
    /// Bytes under `~/.decibles/packs`.
    pub packs_bytes: u64,
    /// Bytes under `~/.decibles/store` (the single copy of all content).
    pub store_bytes: u64,
}

/// The installer engine.
#[derive(Clone)]
pub struct Installer {
    packs_dir: PathBuf,
    tmp_dir: PathBuf,
    registries_dir: PathBuf,
    store: FileStore,
}

/// Advisory per-pack exclusive lock (roadmap Phase 7: concurrent installs
/// must be safe). The lock file lives in the tmp dir as
/// `decibles-lock-<pack>-<version>`; a holder removes it on drop, and a
/// crashed holder's stale lock (older than `STALE_LOCK_AFTER`) is stolen.
struct InstallLock {
    path: PathBuf,
}

/// Locks older than this are assumed abandoned by a crashed process.
const STALE_LOCK_AFTER: Duration = Duration::from_secs(600);
const LOCK_POLL: Duration = Duration::from_millis(10);

impl InstallLock {
    fn acquire(
        tmp_dir: &Path,
        pack_id: &str,
        pack_version: &str,
        timeout: Duration,
    ) -> Result<Self, InstallError> {
        let path = tmp_dir.join(format!(
            "decibles-lock-{}-{}.lock",
            sanitize_lock_part(pack_id),
            sanitize_lock_part(pack_version)
        ));
        let started = Instant::now();
        loop {
            match fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
            {
                Ok(_) => return Ok(Self { path }),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    // Steal a stale lock left behind by a crashed process.
                    if let Ok(meta) = fs::metadata(&path) {
                        if meta
                            .modified()
                            .ok()
                            .and_then(|age| age.elapsed().ok())
                            .is_some_and(|age| age > STALE_LOCK_AFTER)
                        {
                            let _ = fs::remove_file(&path);
                            continue;
                        }
                    }
                }
                Err(err) => return Err(InstallError::Io(err)),
            }
            if started.elapsed() >= timeout {
                return Err(InstallError::Busy {
                    pack: pack_id.to_string(),
                    version: pack_version.to_string(),
                    waited_secs: timeout.as_secs(),
                });
            }
            std::thread::sleep(LOCK_POLL);
        }
    }
}

impl Drop for InstallLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Lock file names are flat: keep the parts filesystem-safe.
fn sanitize_lock_part(part: &str) -> String {
    part.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

impl Installer {
    /// Build an installer over the standard home layout.
    pub fn new(paths: &Paths) -> Self {
        Self {
            packs_dir: paths.packs.clone(),
            tmp_dir: paths.tmp.clone(),
            registries_dir: paths.home.join("registries"),
            store: FileStore::new(paths.store.clone()),
        }
    }

    /// Directory of one installed pack: `packs/<id>/<version>`.
    pub fn pack_dir(&self, pack_id: &str, pack_version: &str) -> PathBuf {
        self.packs_dir.join(pack_id).join(pack_version)
    }
    /// Install from a local archive. `components` documents what the pack
    /// contains (shown by the browser; used for reuse detection display).
    /// With `force`, an existing install of the same pack/version is
    /// replaced; otherwise [`InstallError::AlreadyInstalled`] is returned.
    #[allow(clippy::too_many_arguments)]
    pub fn install_from_archive(
        &self,
        pack_id: &str,
        pack_version: &str,
        archive: &Path,
        components: &[ComponentRecord],
        force: bool,
        progress: Option<Sender<InstallEvent>>,
        cancel: CancelFlag,
    ) -> Result<InstallReport, InstallError> {
        if cancel.is_cancelled() {
            return Err(InstallError::Cancelled);
        }
        // Serialize concurrent installs of the same pack (Phase 7
        // hardening); the lock is released on drop, however we exit.
        let _lock = InstallLock::acquire(
            &self.tmp_dir,
            pack_id,
            pack_version,
            Duration::from_secs(120),
        )?;
        if !force && self.record_path(pack_id, pack_version).is_some() {
            return Err(InstallError::AlreadyInstalled {
                pack: pack_id.to_string(),
                version: pack_version.to_string(),
            });
        }
        let target = self.pack_dir(pack_id, pack_version);
        if target.exists() {
            if !force {
                return Err(InstallError::Integrity(format!(
                    "pack directory `{}` already exists without an install record — remove it manually",
                    target.display()
                )));
            }
            // Forced replacement: drop the previous pack directory and its
            // store reference before installing the new content.
            if let Ok(Some(old_record)) = self.load_record(pack_id, pack_version) {
                if let Err(err) = self.store.remove_tree(&StoreKey(old_record.store_key)) {
                    tracing::warn!("could not decref the replaced pack content: {err}");
                }
            }
            fs::remove_dir_all(&target)?;
        }

        // Layer 1: hash the source archive. The Verifying event precedes
        // hashing so cooperative cancellers (UI, tests) can stop the
        // transaction before extraction starts.
        if let Some(tx) = &progress {
            let _ = tx.send(InstallEvent::Verifying);
        }
        if cancel.is_cancelled() {
            return Err(InstallError::Cancelled);
        }
        let archive_sha256 = sha256_of(archive)?;
        if cancel.is_cancelled() {
            return Err(InstallError::Cancelled);
        }

        // Layer 2: manifest-driven extraction into a temp tree.
        let extract_dir = self.tmp_dir.join(format!(
            "decibles-extract-{:x}-{:x}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default(),
            std::process::id()
        ));
        fs::create_dir_all(&self.tmp_dir)?;
        let extract_result =
            extract_with_progress(archive, &extract_dir, progress.as_ref(), cancel.clone());
        if let Err(err) = extract_result {
            let _ = fs::remove_dir_all(&extract_dir);
            return Err(err);
        }

        // Layer 3: content-address the tree, hardlink the pack directory.
        let result = self.commit(
            pack_id,
            pack_version,
            &extract_dir,
            &target,
            archive_sha256,
            components,
            progress.as_ref(),
        );
        let _ = fs::remove_dir_all(&extract_dir);
        result
    }

    /// Download `url` (https / file / local path) to temp, then install it.
    /// When `expected_sha256` is given the downloaded archive is verified
    /// against it before anything is extracted.
    ///
    /// The temp file name is derived from the URL, and downloads retry
    /// transient failures and resume partial files (`FetchOptions`), so a
    /// cancelled or dropped install can be resumed by re-running the same
    /// command; the partial file is only removed on success or on a
    /// non-cancellable failure.
    #[allow(clippy::too_many_arguments)]
    pub fn install_from_url(
        &self,
        pack_id: &str,
        pack_version: &str,
        url: &str,
        expected_sha256: Option<&str>,
        components: &[ComponentRecord],
        force: bool,
        progress: Option<Sender<InstallEvent>>,
        cancel: CancelFlag,
    ) -> Result<InstallReport, InstallError> {
        if cancel.is_cancelled() {
            return Err(InstallError::Cancelled);
        }
        fs::create_dir_all(&self.tmp_dir)?;
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        digest.update(url.as_bytes());
        let archive = self.tmp_dir.join(format!(
            "decibles-dl-{:016x}.tar.zst",
            u64::from_be_bytes(
                digest.finalize()[..8]
                    .try_into()
                    .expect("sha256 digest is at least 8 bytes")
            )
        ));
        let options = download::FetchOptions {
            retries: 3,
            resume: true,
        };
        let fetch_result =
            download::fetch_with(url, &archive, progress.as_ref(), &cancel, &options);
        if let Err(err) = fetch_result {
            // A cancelled download keeps its partial file so the next
            // attempt resumes instead of restarting from zero.
            if !matches!(err, InstallError::Cancelled) {
                let _ = fs::remove_file(&archive);
            }
            return Err(err);
        }
        if let Some(expected) = expected_sha256 {
            let actual = sha256_of(&archive)?;
            if !actual.eq_ignore_ascii_case(expected) {
                let _ = fs::remove_file(&archive);
                return Err(InstallError::Integrity(format!(
                    "downloaded archive hash {actual} does not match the registry entry {expected}"
                )));
            }
        }
        let result = self.install_from_archive(
            pack_id,
            pack_version,
            &archive,
            components,
            force,
            progress,
            cancel,
        );
        let _ = fs::remove_file(&archive);
        result
    }

    /// Remove an installed pack: delete the (hardlinked) pack directory and
    /// decrement the store reference; content at zero references is collected.
    pub fn uninstall(&self, pack_id: &str, pack_version: &str) -> Result<(), InstallError> {
        // Serialize against concurrent installs/uninstalls of the same pack.
        let _lock = InstallLock::acquire(
            &self.tmp_dir,
            pack_id,
            pack_version,
            Duration::from_secs(120),
        )?;
        let target = self.pack_dir(pack_id, pack_version);
        let record = self.load_record(pack_id, pack_version)?;
        let Some(record) = record else {
            return Err(InstallError::NotInstalled {
                pack: pack_id.to_string(),
                version: pack_version.to_string(),
            });
        };
        fs::remove_dir_all(&target)?;
        match self.store.remove_tree(&StoreKey(record.store_key.clone())) {
            Ok(_) => {}
            // The store object may already be gone (e.g. collected manually);
            // the pack directory removal is still complete.
            Err(decibles_store::StoreError::InvalidKey { .. }) => {}
            Err(err) => return Err(err.into()),
        }
        // Remove the pack-id directory when it became empty.
        if let Some(id_dir) = target.parent() {
            let empty = fs::read_dir(id_dir)
                .map(|mut d| d.next().is_none())
                .unwrap_or(false);
            if empty {
                let _ = fs::remove_dir(id_dir);
            }
        }
        debug!("uninstalled {pack_id} {pack_version}");
        Ok(())
    }

    /// All installed packs (records scanned from `packs/`).
    pub fn installed(&self) -> Vec<InstallRecord> {
        let mut records = Vec::new();
        let Ok(id_entries) = fs::read_dir(&self.packs_dir) else {
            return records;
        };
        for id_entry in id_entries.filter_map(Result::ok) {
            let Ok(version_entries) = fs::read_dir(id_entry.path()) else {
                continue;
            };
            for version_entry in version_entries.filter_map(Result::ok) {
                let record_file = version_entry.path().join(INSTALL_RECORD_FILE);
                if let Ok(text) = fs::read_to_string(&record_file) {
                    if let Ok(record) = serde_json::from_str::<InstallRecord>(&text) {
                        records.push(record);
                    }
                }
            }
        }
        records.sort_by(|a, b| {
            a.pack_id
                .cmp(&b.pack_id)
                .then_with(|| a.pack_version.cmp(&b.pack_version))
        });
        records
    }

    /// Resolve an installed toolchain pack: the pinned version when given,
    /// otherwise the highest installed version (numeric-aware compare).
    /// Returns the pack root directory.
    pub fn resolve_toolchain(
        &self,
        pack_id: &str,
        pin: Option<&str>,
    ) -> Result<PathBuf, InstallError> {
        let records: Vec<InstallRecord> = self
            .installed()
            .into_iter()
            .filter(|r| r.pack_id == pack_id)
            .collect();
        if records.is_empty() {
            return Err(InstallError::ToolchainMissing {
                pack: pack_id.to_string(),
                detail: if pin.is_some() {
                    "the pinned version is not installed and no other version exists".into()
                } else {
                    "open the Toolchain browser or run `decibles install`".into()
                },
            });
        }
        match pin {
            Some(wanted) => {
                if records.iter().any(|r| r.pack_version == wanted) {
                    Ok(self.pack_dir(pack_id, wanted))
                } else {
                    let mut available: Vec<String> =
                        records.iter().map(|r| r.pack_version.clone()).collect();
                    available.sort();
                    Err(InstallError::ToolchainMissing {
                        pack: pack_id.to_string(),
                        detail: format!("pinned `{wanted}` not found; installed: {available:?}"),
                    })
                }
            }
            None => {
                let best = records
                    .into_iter()
                    .max_by_key(|r| version_sort_key(&r.pack_version))
                    .expect("records is non-empty");
                Ok(self.pack_dir(pack_id, &best.pack_version))
            }
        }
    }

    /// Find any installed pack whose content hash equals `key` — the shared
    /// reuse lookup behind "skip components that are already installed".
    pub fn find_reuse(&self, key: &StoreKey) -> Option<InstallRecord> {
        self.installed()
            .into_iter()
            .find(|record| record.store_key == key.0)
    }

    /// Disk usage of the packs and store directories.
    pub fn storage_usage(&self) -> Result<StorageUsage, InstallError> {
        Ok(StorageUsage {
            packs_bytes: dir_size(&self.packs_dir),
            store_bytes: dir_size(self.store.root.as_path()),
        })
    }

    // ------------------------------------------------------------- internals

    fn record_path(&self, pack_id: &str, pack_version: &str) -> Option<PathBuf> {
        let record_file = self
            .pack_dir(pack_id, pack_version)
            .join(INSTALL_RECORD_FILE);
        record_file.is_file().then_some(record_file)
    }

    fn load_record(
        &self,
        pack_id: &str,
        pack_version: &str,
    ) -> Result<Option<InstallRecord>, InstallError> {
        match self.record_path(pack_id, pack_version) {
            Some(path) => Ok(Some(serde_json::from_str(&fs::read_to_string(path)?)?)),
            None => Ok(None),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn commit(
        &self,
        pack_id: &str,
        pack_version: &str,
        extract_dir: &Path,
        target: &Path,
        archive_sha256: String,
        components: &[ComponentRecord],
        progress: Option<&Sender<InstallEvent>>,
    ) -> Result<InstallReport, InstallError> {
        if let Some(tx) = progress {
            let _ = tx.send(InstallEvent::Storing { key: String::new() });
        }
        let (key, refcount) = self.store.put_tree(extract_dir)?;
        let reused = refcount > 1;
        if let Some(tx) = progress {
            let _ = tx.send(InstallEvent::Storing { key: key.0.clone() });
            let _ = tx.send(InstallEvent::Linking);
        }
        if let Some(existing) = self.find_reuse(&key) {
            debug!(
                "content of {pack_id} {pack_version} is already installed as {} {}",
                existing.pack_id, existing.pack_version
            );
        }

        fs::create_dir_all(target.parent().expect("pack dir has a parent"))?;
        self.store.link_tree(&key, target)?;

        let record = InstallRecord {
            schema_version: 1,
            pack_id: pack_id.to_string(),
            pack_version: pack_version.to_string(),
            installed_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or_default(),
            archive_sha256,
            store_key: key.0.clone(),
            components: components.to_vec(),
        };
        fs::write(
            target.join(INSTALL_RECORD_FILE),
            serde_json::to_string_pretty(&record)?,
        )?;
        if let Some(tx) = progress {
            let _ = tx.send(InstallEvent::Done);
        }
        Ok(InstallReport {
            record,
            pack_dir: target.to_path_buf(),
            reused,
        })
    }
}

/// Run extraction on a worker thread and forward its progress events until
/// it finishes (the sender is dropped when the thread exits).
fn extract_with_progress(
    archive: &Path,
    target: &Path,
    progress: Option<&Sender<InstallEvent>>,
    cancel: CancelFlag,
) -> Result<(), InstallError> {
    let (tx, rx) = std::sync::mpsc::channel::<decibles_archive::ExtractProgress>();
    let archive = archive.to_path_buf();
    let target = target.to_path_buf();
    let handle = std::thread::Builder::new()
        .name("decibles-install-extract".into())
        .spawn(move || {
            DefaultExtractor.extract_with_options(
                &archive,
                &target,
                &ExtractOptions {
                    cancel,
                    progress: Some(tx),
                },
            )
        })
        .map_err(|e| InstallError::Io(std::io::Error::other(e)))?;

    while let Ok(event) = rx.recv() {
        if let (
            Some(tx),
            decibles_archive::ExtractProgress::FileDone {
                file_index,
                file_count,
                ..
            },
        ) = (progress, event)
        {
            let _ = tx.send(InstallEvent::Extracting {
                file_index,
                file_count,
            });
        }
    }
    handle
        .join()
        .map_err(|_| InstallError::Io(std::io::Error::other("extraction thread panicked")))?
        .map_err(InstallError::from)
        .map(|_| ())
}

/// Read the `decibles-manifest.toml` of a pack archive without extracting —
/// used by the browser to show what a local archive contains before install.
pub fn read_pack_manifest(archive: &Path) -> Result<decibles_archive::PackManifest, InstallError> {
    use std::io::Read as IoRead;
    let file = fs::File::open(archive)?;
    let decoder = zstd::stream::Decoder::new(file)?;
    let mut tar_archive = tar::Archive::new(decoder);
    let mut entries = tar_archive.entries()?;
    let first = entries
        .next()
        .ok_or_else(|| InstallError::Integrity("archive is empty".into()))??;
    if first.path()?.to_string_lossy() != decibles_archive::MANIFEST_ENTRY {
        return Err(InstallError::Integrity(format!(
            "first entry is `{}`, expected `{}` — not a Decibles pack",
            first.path()?.to_string_lossy(),
            decibles_archive::MANIFEST_ENTRY
        )));
    }
    let mut text = String::new();
    std::io::BufReader::new(first).read_to_string(&mut text)?;
    Ok(decibles_archive::PackManifest::parse(&text)?)
}

/// SHA-256 of a file, lowercase hex.
pub fn sha256_of(path: &Path) -> Result<String, InstallError> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    let mut file = fs::File::open(path)?;
    std::io::copy(&mut file, &mut digest)?;
    Ok(hex::encode(digest.finalize()))
}

/// Verify a minisign signature over `payload` with a base64 public key.
/// Used for registry verification when a trusted key is configured
/// (docs/SECURITY_MODEL.md §4).
pub fn verify_signature(
    payload: &[u8],
    signature_file: &Path,
    public_key_base64: &str,
) -> Result<(), InstallError> {
    use minisign_verify::{PublicKey, Signature};
    let public_key = PublicKey::from_base64(public_key_base64.trim())
        .map_err(|e| InstallError::Signature(format!("invalid public key: {e}")))?;
    let signature = Signature::from_file(signature_file)
        .map_err(|e| InstallError::Signature(format!("could not read signature: {e}")))?;
    public_key
        .verify(payload, &signature, false)
        .map_err(|e| InstallError::Signature(format!("signature does not match: {e}")))
}

/// Numeric-aware sort key for pack versions: `3.12.16+20261110+0.13.9`
/// becomes `[3, 12, 16, 20261110, 0, 13, 9]`, so `3.12` > `3.9` and build
/// dates break ties.
pub fn version_sort_key(version: &str) -> Vec<u64> {
    version
        .split(['.', '+', '-', '_'])
        .map(|chunk| {
            let digits: String = chunk.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u64>().unwrap_or(0)
        })
        .collect()
}

/// The target triple this build of Decibles runs on.
pub fn current_target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        _ => "unknown",
    }
}

/// Total size of a directory tree in bytes (0 when missing).
fn dir_size(root: &Path) -> u64 {
    walk_bytes(root)
}

fn walk_bytes(root: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(root) else {
        return 0;
    };
    for entry in entries.filter_map(Result::ok) {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            total += walk_bytes(&entry.path());
        } else if file_type.is_file() {
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    total
}

#[cfg(test)]
mod tests;

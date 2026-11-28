//! decibles-store — the content-addressed component store.
//!
//! # Design contract (docs/DECIBLES_HOME.md)
//!
//! Every installed toolchain component is stored once, keyed by the SHA-256
//! hash of its (sorted) file tree:
//!
//! ```text
//! ~/.decibles/store/
//!   objects/<aa>/<sha256>/
//!     tree.json     per-file hash listing
//!     files/...     actual content
//!   refs/<sha256>.json   { "refcount": N }
//! ```
//!
//! Packs never copy content: they hardlink (or copy on cross-device failure)
//! from the store into the pack directory. Installing the same component
//! twice bumps the reference count instead of duplicating bytes — this is
//! the "if you have storage, you have power" principle in code.
//!
//! Implementation notes:
//! * Trees are staged under `objects/.staging-<nanos>-<pid>/` and renamed
//!   into place, so a partially-written object is never visible.
//! * `link_tree` hardlinks when possible and copies when hardlinks fail
//!   (cross-device or filesystems without support); both paths produce
//!   identical content.
//! * Reference counts live in single JSON files; a count reaching zero
//!   removes the object (uninstall is refcount-driven).

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tracing::debug;
use walkdir::WalkDir;

/// Errors raised by store operations.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("store record error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("cannot store an empty tree")]
    EmptyTree,

    #[error("cannot store `{path}`: {reason}")]
    InvalidSource { path: String, reason: String },

    #[error("invalid store key `{key}`: {reason}")]
    InvalidKey { key: String, reason: String },
}

/// Content hash of a stored component tree (lowercase hex SHA-256).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StoreKey(pub String);

impl StoreKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for StoreKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Reference-count record persisted under `store/refs/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefRecord {
    pub refcount: u64,
}

/// Per-file entry of a stored tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeFile {
    /// Slash-separated path relative to the tree root.
    pub path: String,
    pub size: u64,
    /// Lowercase hex SHA-256 of the file contents.
    pub sha256: String,
}

/// `tree.json` describing one stored object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeManifest {
    /// Hash this object is keyed by.
    pub key: String,
    /// Files, sorted by path.
    pub files: Vec<TreeFile>,
}

/// Interface of the content-addressed store.
pub trait ComponentStore: Send + Sync {
    /// Store a directory tree. Idempotent for identical content; returns the
    /// content hash and the (possibly bumped) refcount.
    fn put_tree(&self, source: &Path) -> Result<(StoreKey, u64), StoreError>;

    /// Link a stored tree into `target` using hardlinks, falling back to
    /// copies when hardlinks are impossible (cross-device, filesystem limits).
    fn link_tree(&self, key: &StoreKey, target: &Path) -> Result<(), StoreError>;

    /// Decrease the refcount of a stored tree; at zero the content is removed.
    /// Returns the remaining count.
    fn remove_tree(&self, key: &StoreKey) -> Result<u64, StoreError>;

    /// Read the current refcount for a key (0 when the key is unknown).
    fn refcount(&self, key: &StoreKey) -> Result<u64, StoreError>;
}

/// Filesystem-backed store rooted at `~/.decibles/store`.
#[derive(Debug, Clone)]
pub struct FileStore {
    pub root: PathBuf,
}

impl FileStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn object_dir(&self, key: &StoreKey) -> PathBuf {
        self.root.join("objects").join(&key.0[..2]).join(&key.0)
    }

    fn refs_file(&self, key: &StoreKey) -> PathBuf {
        self.root.join("refs").join(format!("{}.json", key.0))
    }

    fn read_refcount(&self, key: &StoreKey) -> Result<u64, StoreError> {
        let path = self.refs_file(key);
        if !path.exists() {
            return Ok(0);
        }
        let text = fs::read_to_string(path)?;
        let record: RefRecord =
            serde_json::from_str(&text).map_err(|e| StoreError::InvalidKey {
                key: key.0.clone(),
                reason: e.to_string(),
            })?;
        Ok(record.refcount)
    }

    fn write_refcount(&self, key: &StoreKey, count: u64) -> Result<(), StoreError> {
        fs::create_dir_all(self.root.join("refs"))?;
        let path = self.refs_file(key);
        let text = serde_json::to_string_pretty(&RefRecord { refcount: count })?;
        let mut tmp = path.clone();
        tmp.set_extension("json.tmp");
        {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(text.as_bytes())?;
        }
        fs::rename(tmp, path)?;
        Ok(())
    }
}

/// Hash the canonical description of a tree: sorted `path\nsize\nsha256\n`
/// lines hashed together. The same content always produces the same key.
fn tree_hash(files: &[TreeFile]) -> StoreKey {
    let mut hasher = Sha256::new();
    for file in files {
        hasher.update(file.path.as_bytes());
        hasher.update(b"\n");
        hasher.update(file.size.to_string().as_bytes());
        hasher.update(b"\n");
        hasher.update(file.sha256.as_bytes());
        hasher.update(b"\n");
    }
    StoreKey(hex::encode(hasher.finalize()))
}

/// Walk `source` and produce the sorted file list used for hashing.
fn scan_tree(source: &Path) -> Result<Vec<TreeFile>, StoreError> {
    if !source.is_dir() {
        return Err(StoreError::InvalidSource {
            path: source.display().to_string(),
            reason: "not a directory".into(),
        });
    }
    let mut files: Vec<TreeFile> = Vec::new();
    for entry in WalkDir::new(source).follow_links(false) {
        let entry = entry.map_err(|e| StoreError::InvalidSource {
            path: source.display().to_string(),
            reason: e.to_string(),
        })?;
        if !entry.file_type().is_file() {
            continue; // directories and symlinks are not stored
        }
        let rel = entry
            .path()
            .strip_prefix(source)
            .map_err(|e| StoreError::InvalidSource {
                path: source.display().to_string(),
                reason: e.to_string(),
            })?
            .components()
            .collect::<std::path::PathBuf>();
        let rel = rel.to_string_lossy().replace('\\', "/");
        let bytes = fs::read(entry.path())?;
        files.push(TreeFile {
            path: rel,
            size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(&bytes)),
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    if files.is_empty() {
        return Err(StoreError::EmptyTree);
    }
    Ok(files)
}

impl ComponentStore for FileStore {
    fn put_tree(&self, source: &Path) -> Result<(StoreKey, u64), StoreError> {
        let files = scan_tree(source)?;
        let key = tree_hash(&files);
        let object = self.object_dir(&key);

        if !object.exists() {
            // The parent shard directory (`objects/<xx>/`) must exist before
            // the final rename; create it alongside the staging dir.
            fs::create_dir_all(object.parent().expect("object dir has a parent"))?;
            // Stage the object, then rename it into place atomically.
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default();
            let staging = self
                .root
                .join("objects")
                .join(format!(".staging-{nanos:x}-{:x}", std::process::id()));
            fs::create_dir_all(staging.join("files"))?;

            let manifest = TreeManifest {
                key: key.0.clone(),
                files: files.clone(),
            };
            fs::write(
                staging.join("tree.json"),
                serde_json::to_string_pretty(&manifest)?,
            )?;

            for file in &files {
                let src = source.join(&file.path);
                let dest = staging.join("files").join(&file.path);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(src, dest)?;
            }

            match fs::rename(&staging, &object) {
                Ok(()) => {}
                Err(_) if object.exists() => {
                    // Raced with another writer; the existing object wins.
                    fs::remove_dir_all(staging)?;
                }
                Err(e) => {
                    let _ = fs::remove_dir_all(staging);
                    return Err(e.into());
                }
            }
        }

        let count = self.read_refcount(&key)? + 1;
        self.write_refcount(&key, count)?;
        debug!("stored tree {key} (refcount {count})");
        Ok((key, count))
    }

    fn link_tree(&self, key: &StoreKey, target: &Path) -> Result<(), StoreError> {
        let manifest_path = self.object_dir(key).join("tree.json");
        let text = fs::read_to_string(manifest_path).map_err(|e| StoreError::InvalidKey {
            key: key.0.clone(),
            reason: e.to_string(),
        })?;
        let manifest: TreeManifest =
            serde_json::from_str(&text).map_err(|e| StoreError::InvalidKey {
                key: key.0.clone(),
                reason: e.to_string(),
            })?;

        fs::create_dir_all(target)?;
        for file in &manifest.files {
            let src = self.object_dir(key).join("files").join(&file.path);
            let dest = target.join(&file.path);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            if fs::hard_link(&src, &dest).is_err() {
                fs::copy(&src, &dest)?;
            }
        }
        Ok(())
    }

    fn remove_tree(&self, key: &StoreKey) -> Result<u64, StoreError> {
        let current = self.read_refcount(key)?;
        if current == 0 {
            return Err(StoreError::InvalidKey {
                key: key.0.clone(),
                reason: "not present in the store".into(),
            });
        }
        let remaining = current - 1;
        if remaining == 0 {
            fs::remove_file(self.refs_file(key))?;
            fs::remove_dir_all(self.object_dir(key))?;
        } else {
            self.write_refcount(key, remaining)?;
        }
        debug!("removed one reference to {key} (refcount {remaining})");
        Ok(remaining)
    }

    fn refcount(&self, key: &StoreKey) -> Result<u64, StoreError> {
        self.read_refcount(key)
    }
}

/// Validate a key shape (used by diagnostics and future CLI surface).
pub fn validate_key(key: &StoreKey) -> Result<(), StoreError> {
    if key.0.len() != 64
        || !key
            .0
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(StoreError::InvalidKey {
            key: key.0.clone(),
            reason: "expected 64 lowercase hex characters".into(),
        });
    }
    Ok(())
}

/// Ordered view of a tree manifest (helper for tooling/tests).
pub fn tree_files(manifest: &TreeManifest) -> BTreeMap<&str, (u64, &str)> {
    manifest
        .files
        .iter()
        .map(|f| (f.path.as_str(), (f.size, f.sha256.as_str())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_file(base: &Path, rel: &str, contents: &[u8]) {
        let path = base.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    #[test]
    fn put_is_idempotent_and_refcounts() {
        let tmp = tempfile::tempdir().unwrap();
        let store = FileStore::new(tmp.path().join("store"));
        let src = tmp.path().join("src");
        write_file(&src, "bin/tool", b"hello");

        let (key1, count1) = store.put_tree(&src).unwrap();
        assert_eq!(count1, 1);
        let (key2, count2) = store.put_tree(&src).unwrap();
        assert_eq!(key1, key2, "identical content must map to one object");
        assert_eq!(count2, 2);
        assert_eq!(store.refcount(&key1).unwrap(), 2);
    }

    #[test]
    fn link_tree_reproduces_content() {
        let tmp = tempfile::tempdir().unwrap();
        let store = FileStore::new(tmp.path().join("store"));
        let src = tmp.path().join("src");
        write_file(&src, "bin/tool", b"tool-bytes");
        write_file(&src, "lib/data/x.bin", b"\x00\x01\x02");

        let (key, _) = store.put_tree(&src).unwrap();
        let target = tmp.path().join("pack-dir");
        store.link_tree(&key, &target).unwrap();
        assert_eq!(fs::read(target.join("bin/tool")).unwrap(), b"tool-bytes");
        assert_eq!(
            fs::read(target.join("lib/data/x.bin")).unwrap(),
            b"\x00\x01\x02"
        );
    }

    #[test]
    fn different_content_yields_different_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let store = FileStore::new(tmp.path().join("store"));
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        write_file(&a, "f", b"one");
        write_file(&b, "f", b"two");
        assert_ne!(store.put_tree(&a).unwrap().0, store.put_tree(&b).unwrap().0);
    }

    #[test]
    fn removal_is_refcount_driven() {
        let tmp = tempfile::tempdir().unwrap();
        let store = FileStore::new(tmp.path().join("store"));
        let src = tmp.path().join("src");
        write_file(&src, "f", b"data");

        let (key, _) = store.put_tree(&src).unwrap();
        let object = store.object_dir(&key);
        assert!(object.exists());

        assert_eq!(store.remove_tree(&key).unwrap(), 0);
        assert!(!object.exists(), "object must be collected at zero refs");
        assert!(
            store.remove_tree(&key).is_err(),
            "removing an absent key errors"
        );
    }

    #[test]
    fn empty_tree_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let store = FileStore::new(tmp.path().join("store"));
        let empty = tmp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert!(matches!(store.put_tree(&empty), Err(StoreError::EmptyTree)));
    }

    #[test]
    fn key_validation() {
        let key = StoreKey("a".repeat(64));
        assert!(validate_key(&key).is_ok());
        assert!(validate_key(&StoreKey("A".repeat(64))).is_err());
        assert!(validate_key(&StoreKey("short".into())).is_err());
    }
}

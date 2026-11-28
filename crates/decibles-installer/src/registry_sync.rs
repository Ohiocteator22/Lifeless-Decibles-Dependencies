//! Registry synchronization — fetch a remote `registry.toml`, validate it,
//! and cache it under `~/.decibles/registries/` (roadmap Phase 5:
//! "publish registry metadata and support retries/resume").
//!
//! The sync is a small transaction: download (with the shared retry/resume
//! fetcher) → parse/validate with `decibles-registry` → write
//! `<registries>/<name>.toml` plus a `<name>.sync.json` sidecar recording
//! the source URL, SHA-256 and fetch time. Optional minisign verification
//! runs before anything is cached when both a signature source and a
//! trusted key are provided (docs/SECURITY_MODEL.md §4).

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{SystemTime, UNIX_EPOCH};

use decibles_registry::Registry;
use serde::{Deserialize, Serialize};

use crate::download::{fetch_with, FetchOptions};
use crate::{InstallError, Installer};

/// Result of a successful registry sync.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RegistrySyncReport {
    /// Local registry name (file stem, e.g. `main`).
    pub name: String,
    /// Source the registry was fetched from.
    pub source: String,
    /// SHA-256 of the cached registry bytes (lowercase hex).
    pub sha256: String,
    /// Pack ids the registry lists.
    pub packs: Vec<String>,
    /// How many of those packs are `released` (installable).
    pub released: usize,
}

/// A registry previously cached locally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryInfo {
    pub name: String,
    pub source: String,
    pub sha256: String,
    /// Unix seconds of the last successful sync.
    pub fetched_at: u64,
}

/// Sidecar metadata stored next to the cached registry.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SyncSidecar {
    name: String,
    source: String,
    sha256: String,
    fetched_at: u64,
}

impl Installer {
    /// Cached registry file for `name`.
    pub fn registry_path(&self, name: &str) -> PathBuf {
        self.registries_dir.join(format!("{name}.toml"))
    }

    /// Fetch `source` (https / file / local path), validate it as a
    /// registry document, and cache it as `<name>.toml`.
    ///
    /// `signature_source` (optional) is a signature file for minisign
    /// verification; it requires `trusted_key` (path or base64 key).
    pub fn sync_registry(
        &self,
        name: &str,
        source: &str,
        signature_source: Option<&str>,
        trusted_key: Option<&str>,
        progress: Option<&Sender<crate::InstallEvent>>,
        cancel: &crate::CancelFlag,
    ) -> Result<RegistrySyncReport, InstallError> {
        let name = validate_registry_name(name)?;

        // Signature verification requires both halves — fail before any
        // network activity.
        if (signature_source.is_some()) != (trusted_key.is_some()) {
            return Err(InstallError::Integrity(
                "registry signature and trusted key must be provided together".to_string(),
            ));
        }

        // Remote registries must be https; local paths and loopback HTTP
        // (test/dev servers) are fine — plaintext over the network is not
        // (docs/SECURITY_MODEL.md §4).
        if source.starts_with("http://") && !is_loopback_http(source) {
            return Err(InstallError::Download(format!(
                "registry source `{source}` is plain http; registries must be https (or a local path)"
            )));
        }

        let staged = self.tmp_dir.join(format!("decibles-registry-{name}.tmp"));
        let options = FetchOptions {
            retries: 3,
            resume: false,
        };
        let bytes_len =
            fetch_with(source, &staged, progress, cancel, &options).inspect_err(|_err| {
                let _ = fs::remove_file(&staged);
            })?;
        if bytes_len == 0 {
            let _ = fs::remove_file(&staged);
            return Err(InstallError::Download(format!(
                "registry source `{source}` returned no data"
            )));
        }

        if let (Some(sig), Some(key)) = (signature_source, trusted_key) {
            let payload = fs::read(&staged)?;
            let sig_path = staged_source_to_path(sig)?;
            crate::verify_signature(&payload, &sig_path, key)?;
        }

        let text = fs::read_to_string(&staged)?;
        let registry = Registry::parse(&text).map_err(|err| {
            let _ = fs::remove_file(&staged);
            InstallError::Integrity(format!("registry failed validation: {err}"))
        })?;
        let sha256 = crate::sha256_of(&staged)?;

        fs::create_dir_all(&self.registries_dir)?;
        fs::rename(&staged, self.registry_path(&name))?;

        let fetched_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let sidecar = SyncSidecar {
            name: name.clone(),
            source: source.to_string(),
            sha256: sha256.clone(),
            fetched_at,
        };
        fs::write(
            self.registries_dir.join(format!("{name}.sync.json")),
            serde_json::to_string_pretty(&sidecar).unwrap_or_else(|_| "{{}}".to_string()),
        )?;

        let packs = registry.packs.iter().map(|p| p.id.clone()).collect();
        let released = registry
            .packs
            .iter()
            .filter(|p| p.status == decibles_registry::PackStatus::Released)
            .count();
        Ok(RegistrySyncReport {
            name,
            source: source.to_string(),
            sha256,
            packs,
            released,
        })
    }

    /// All locally cached registries (oldest sidecar info first by name).
    pub fn list_registries(&self) -> Vec<RegistryInfo> {
        let Ok(entries) = fs::read_dir(&self.registries_dir) else {
            return Vec::new();
        };
        let mut infos = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(bytes) = fs::read(&path) {
                if let Ok(sidecar) = serde_json::from_slice::<SyncSidecar>(&bytes) {
                    infos.push(RegistryInfo {
                        name: sidecar.name,
                        source: sidecar.source,
                        sha256: sidecar.sha256,
                        fetched_at: sidecar.fetched_at,
                    });
                }
            }
        }
        infos.sort_by(|a, b| a.name.cmp(&b.name));
        infos
    }

    /// Read a cached registry back (parsed + validated).
    pub fn load_registry(&self, name: &str) -> Result<Registry, InstallError> {
        let path = self.registry_path(name);
        let text = fs::read_to_string(&path)
            .map_err(|_| InstallError::Integrity(format!("no cached registry named `{name}`")))?;
        Registry::parse(&text)
            .map_err(|err| InstallError::Integrity(format!("cached registry is invalid: {err}")))
    }
}

/// Names become file names: keep them modest.
fn validate_registry_name(name: &str) -> Result<String, InstallError> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !name.starts_with('.');
    if ok {
        Ok(name.to_string())
    } else {
        Err(InstallError::Integrity(format!(
            "registry name `{name}` is invalid (use 1-64 ASCII letters, digits, `-`, `_`, `.`)"
        )))
    }
}

/// True when an `http://` URL points at the local machine (127.0.0.1,
/// localhost, ::1) — usable for local registry servers without weakening
/// the https rule for anything that leaves the host.
fn is_loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit_once(':')
        .map(|(host, _port)| host)
        .unwrap_or(rest);
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

/// Signature sources may be remote URLs; only local paths are supported for
/// signatures in v0 (they are small, pinned by the registry publisher).
fn staged_source_to_path(source: &str) -> Result<PathBuf, InstallError> {
    let local = source
        .strip_prefix("file://")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(source));
    if local.is_file() {
        Ok(local)
    } else {
        Err(InstallError::Integrity(format!(
            "signature source `{source}` must be a local file in v0"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CancelFlag;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const REGISTRY: &str = r#"schema_version = 1
name = "test registry"

[[packs]]
id = "python-pack"
name = "Python Pack"
description = "d"
status = "released"
manifest_path = "packs/python-pack/manifest.toml"

[[packs]]
id = "go-pack"
name = "Go Pack"
description = "d"
status = "planned"
manifest_path = "packs/go-pack/manifest.toml"
"#;

    /// Serve one payload over HTTP, then shut down.
    fn serve(payload: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok(mut stream) = listener.accept().map(|(s, _)| s) {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(payload.as_bytes());
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        });
        format!("http://{addr}/registry.toml")
    }

    fn installer_at(tmp: &std::path::Path) -> Installer {
        let paths = decibles_core::Paths::resolve_from(tmp.join("home").to_path_buf());
        paths.ensure().unwrap();
        Installer::new(&paths)
    }

    #[test]
    fn syncs_validates_and_caches() {
        let tmp = tempfile::tempdir().unwrap();
        let installer = installer_at(tmp.path());
        let url = serve(REGISTRY);

        let report = installer
            .sync_registry("main", &url, None, None, None, &CancelFlag::new())
            .unwrap();
        assert_eq!(report.packs, vec!["python-pack", "go-pack"]);
        assert_eq!(report.released, 1);
        assert_eq!(report.sha256.len(), 64);

        // Cached on disk with a valid sidecar.
        assert!(installer.registry_path("main").is_file());
        let infos = installer.list_registries();
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].name, "main");
        assert_eq!(infos[0].source, url);

        // Reading it back parses and validates.
        let registry = installer.load_registry("main").unwrap();
        assert_eq!(registry.packs.len(), 2);
    }

    #[test]
    fn rejects_invalid_registry_documents() {
        let tmp = tempfile::tempdir().unwrap();
        let installer = installer_at(tmp.path());
        let url = serve("schema_version = 9\nname = \"bad\"\n");
        let err = installer
            .sync_registry("bad", &url, None, None, None, &CancelFlag::new())
            .unwrap_err();
        assert!(matches!(err, InstallError::Integrity(msg) if msg.contains("schema_version")));
        assert!(!installer.registry_path("bad").exists(), "nothing cached");
    }

    #[test]
    fn refuses_plain_http_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let installer = installer_at(tmp.path());
        let err = installer
            .sync_registry(
                "x",
                "http://example.invalid/r.toml",
                None,
                None,
                None,
                &CancelFlag::new(),
            )
            .unwrap_err();
        assert!(matches!(err, InstallError::Download(msg) if msg.contains("https")));
    }

    #[test]
    fn rejects_bad_registry_names() {
        let tmp = tempfile::tempdir().unwrap();
        let installer = installer_at(tmp.path());
        assert!(installer
            .sync_registry("../evil", "x", None, None, None, &CancelFlag::new())
            .is_err());
        assert!(installer
            .sync_registry("", "x", None, None, None, &CancelFlag::new())
            .is_err());
    }

    #[test]
    fn signature_requires_both_parts() {
        let tmp = tempfile::tempdir().unwrap();
        let installer = installer_at(tmp.path());
        let url = serve(REGISTRY);
        let err = installer
            .sync_registry(
                "sig",
                &url,
                Some("/tmp/sig.minisig"),
                None,
                None,
                &CancelFlag::new(),
            )
            .unwrap_err();
        assert!(matches!(err, InstallError::Integrity(msg) if msg.contains("together")));
    }

    #[test]
    fn local_file_source_syncs() {
        let tmp = tempfile::tempdir().unwrap();
        let installer = installer_at(tmp.path());
        let reg_path = tmp.path().join("local-registry.toml");
        std::fs::write(&reg_path, REGISTRY).unwrap();
        let report = installer
            .sync_registry(
                "local",
                &reg_path.to_string_lossy(),
                None,
                None,
                None,
                &CancelFlag::new(),
            )
            .unwrap();
        assert_eq!(report.packs.len(), 2);
    }
}

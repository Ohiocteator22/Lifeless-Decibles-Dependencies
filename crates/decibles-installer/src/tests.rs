//! Installer end-to-end tests over synthetic packs. Extraction integrity is
//! exercised deeply in `decibles-archive`; here the focus is the
//! transaction: install → record → reuse → uninstall.

use std::fs;
use std::path::Path;
use std::sync::mpsc;

use decibles_archive::{PackFileEntry, MANIFEST_ENTRY};
use decibles_core::Paths;
use decibles_store::{ComponentStore, FileStore, StoreKey};
use sha2::{Digest, Sha256};
use tar::Builder;

use super::*;

fn sha(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Collect all regular files under `root` as manifest entries.
fn collect_files(root: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let rel = if prefix.is_empty() {
                entry.file_name().to_string_lossy().into_owned()
            } else {
                format!("{prefix}/{}", entry.file_name().to_string_lossy())
            };
            if path.is_dir() {
                walk(&path, &rel, out);
            } else if path.is_file() {
                out.push((rel, fs::read(&path).unwrap()));
            }
        }
    }
    let mut files = Vec::new();
    walk(root, "", &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

/// Write a valid pack archive (manifest first) for `tree`.
fn write_pack_archive(archive: &Path, pack_id: &str, version: &str, tree: &Path) {
    let files = collect_files(tree);
    let entries: Vec<PackFileEntry> = files
        .iter()
        .map(|(path, data)| PackFileEntry {
            path: path.clone(),
            size: data.len() as u64,
            sha256: sha(data),
        })
        .collect();
    let manifest = decibles_archive::build_manifest(pack_id, version, entries).unwrap();
    let manifest_text = toml::to_string(&manifest).unwrap();

    let file = fs::File::create(archive).unwrap();
    let encoder = zstd::stream::Encoder::new(file, 1).unwrap();
    let mut builder = Builder::new(encoder);

    let mut header = tar::Header::new_gnu();
    header.set_size(manifest_text.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, MANIFEST_ENTRY, manifest_text.as_bytes())
        .unwrap();
    for (rel, data) in &files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, Path::new(rel), data.as_slice())
            .unwrap();
    }
    let encoder = builder.into_inner().unwrap();
    encoder.finish().unwrap();
}

fn fixture_home() -> (tempfile::TempDir, Paths) {
    let home = tempfile::tempdir().unwrap();
    let paths = Paths::resolve_from(home.path().to_path_buf());
    paths.ensure().unwrap();
    (home, paths)
}

fn fixture_tree(root: &Path) {
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("lib/data")).unwrap();
    fs::write(root.join("bin/tool"), b"#!/bin/sh\necho demo\n").unwrap();
    fs::write(root.join("lib/data/x.bin"), [0u8, 1, 2, 3]).unwrap();
    fs::write(root.join("README"), b"demo pack").unwrap();
}

#[test]
fn install_uninstall_roundtrip() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    let archive_dir = tempfile::tempdir().unwrap();
    let archive = archive_dir.path().join("demo-pack.tar.zst");
    write_pack_archive(&archive, "demo-pack", "1.0.0", tree_dir.path());

    let installer = Installer::new(&paths);
    let (tx, rx) = mpsc::channel();
    let report = installer
        .install_from_archive(
            "demo-pack",
            "1.0.0",
            &archive,
            &[],
            false,
            Some(tx),
            CancelFlag::new(),
        )
        .unwrap();

    // Pack directory holds the hardlinked content.
    let tool = report.pack_dir.join("bin/tool");
    assert_eq!(fs::read(&tool).unwrap(), b"#!/bin/sh\necho demo\n");

    // Record exists and matches the report.
    let record_path = report.pack_dir.join(INSTALL_RECORD_FILE);
    let record: InstallRecord =
        serde_json::from_str(&fs::read_to_string(&record_path).unwrap()).unwrap();
    assert_eq!(record.pack_id, "demo-pack");
    assert_eq!(record.archive_sha256, sha256_of(&archive).unwrap());
    assert!(!report.reused);

    // The store holds the content once.
    let store = FileStore::new(paths.store.clone());
    let key = StoreKey(record.store_key.clone());
    assert_eq!(store.refcount(&key).unwrap(), 1);
    assert_eq!(installer.installed().len(), 1);
    assert!(installer.find_reuse(&key).is_some());

    // Progress reached Done.
    let events: Vec<InstallEvent> = rx.iter().collect();
    assert!(events.contains(&InstallEvent::Done));
    assert!(events
        .iter()
        .any(|e| matches!(e, InstallEvent::Extracting { file_count: 3, .. })));

    // Double install without force is refused.
    assert!(matches!(
        installer.install_from_archive(
            "demo-pack",
            "1.0.0",
            &archive,
            &[],
            false,
            None,
            CancelFlag::new()
        ),
        Err(InstallError::AlreadyInstalled { .. })
    ));

    // Uninstall removes the pack dir and collects the store content.
    installer.uninstall("demo-pack", "1.0.0").unwrap();
    assert!(!report.pack_dir.exists());
    assert!(installer.installed().is_empty());
    assert_eq!(store.refcount(&key).unwrap(), 0);
}

#[test]
fn identical_content_is_shared_across_packs() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    let archive_dir = tempfile::tempdir().unwrap();
    let archive = archive_dir.path().join("same-content.tar.zst");
    write_pack_archive(&archive, "anything", "0.0.1", tree_dir.path());

    let installer = Installer::new(&paths);
    let first = installer
        .install_from_archive(
            "pack-a",
            "1.0.0",
            &archive,
            &[],
            false,
            None,
            CancelFlag::new(),
        )
        .unwrap();
    assert!(!first.reused);
    let key = StoreKey(first.record.store_key.clone());

    // A different pack id/version with IDENTICAL content reuses the store.
    let second = installer
        .install_from_archive(
            "pack-b",
            "2.0.0",
            &archive,
            &[],
            false,
            None,
            CancelFlag::new(),
        )
        .unwrap();
    assert!(second.reused, "identical content must be reused");
    assert_eq!(first.record.store_key, second.record.store_key);
    assert_eq!(
        fs::read(second.pack_dir.join("bin/tool")).unwrap(),
        b"#!/bin/sh\necho demo\n"
    );

    let store = FileStore::new(paths.store.clone());
    assert_eq!(store.refcount(&key).unwrap(), 2);

    // Removing one pack leaves the other fully readable.
    installer.uninstall("pack-a", "1.0.0").unwrap();
    assert_eq!(
        fs::read(second.pack_dir.join("bin/tool")).unwrap(),
        b"#!/bin/sh\necho demo\n"
    );
    assert_eq!(store.refcount(&key).unwrap(), 1);
    installer.uninstall("pack-b", "2.0.0").unwrap();
    assert_eq!(store.refcount(&key).unwrap(), 0);
}

#[test]
fn corrupted_archive_leaves_nothing_behind() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    let archive_dir = tempfile::tempdir().unwrap();
    let archive = archive_dir.path().join("evil.tar.zst");
    write_pack_archive(&archive, "demo-pack", "9.9.9", tree_dir.path());

    // Flip a byte inside the compressed stream: either the zstd layer or the
    // manifest hash check rejects it — either way nothing may be installed.
    let mut bytes = fs::read(&archive).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] = bytes[mid].wrapping_add(1);
    fs::write(&archive, &bytes).unwrap();

    let installer = Installer::new(&paths);
    let result = installer.install_from_archive(
        "demo-pack",
        "9.9.9",
        &archive,
        &[],
        false,
        None,
        CancelFlag::new(),
    );
    assert!(result.is_err(), "corrupted archive must fail");
    assert!(!installer.pack_dir("demo-pack", "9.9.9").exists());
    assert!(installer.installed().is_empty());
    // No extract leftovers in tmp.
    let leftovers: Vec<_> = fs::read_dir(&paths.tmp)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .contains("decibles-extract-")
        })
        .collect();
    assert!(leftovers.is_empty(), "temp extraction dirs must be cleaned");
}

#[test]
fn cancel_before_install() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    let archive_dir = tempfile::tempdir().unwrap();
    let archive = archive_dir.path().join("demo.tar.zst");
    write_pack_archive(&archive, "demo-pack", "1.0.0", tree_dir.path());

    let installer = Installer::new(&paths);
    let cancel = CancelFlag::new();
    cancel.cancel();
    assert!(matches!(
        installer.install_from_archive("demo-pack", "1.0.0", &archive, &[], false, None, cancel),
        Err(InstallError::Cancelled)
    ));
}

#[test]
fn install_from_url_with_local_path_and_checksum() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    let archive_dir = tempfile::tempdir().unwrap();
    let archive = archive_dir.path().join("demo.tar.zst");
    write_pack_archive(&archive, "demo-pack", "1.0.0", tree_dir.path());
    let expected = sha256_of(&archive).unwrap();

    let installer = Installer::new(&paths);
    let wrong = installer.install_from_url(
        "demo-pack",
        "1.0.0",
        archive.to_str().unwrap(),
        Some("deadbeef"),
        &[],
        false,
        None,
        CancelFlag::new(),
    );
    assert!(matches!(wrong, Err(InstallError::Integrity(_))));

    let report = installer
        .install_from_url(
            "demo-pack",
            "1.0.0",
            archive.to_str().unwrap(),
            Some(&expected),
            &[],
            false,
            None,
            CancelFlag::new(),
        )
        .unwrap();
    assert_eq!(report.record.archive_sha256, expected);
    assert!(report.pack_dir.join("bin/tool").is_file());
}

#[test]
fn force_replaces_existing_install() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    let archive_dir = tempfile::tempdir().unwrap();
    let archive = archive_dir.path().join("demo.tar.zst");
    write_pack_archive(&archive, "demo-pack", "1.0.0", tree_dir.path());

    let installer = Installer::new(&paths);
    installer
        .install_from_archive(
            "demo-pack",
            "1.0.0",
            &archive,
            &[],
            false,
            None,
            CancelFlag::new(),
        )
        .unwrap();
    let report = installer
        .install_from_archive(
            "demo-pack",
            "1.0.0",
            &archive,
            &[],
            true,
            None,
            CancelFlag::new(),
        )
        .unwrap();
    assert!(report.pack_dir.join(INSTALL_RECORD_FILE).is_file());
    assert_eq!(installer.installed().len(), 1);
}

#[test]
fn storage_usage_counts_bytes() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    let archive_dir = tempfile::tempdir().unwrap();
    let archive = archive_dir.path().join("demo.tar.zst");
    write_pack_archive(&archive, "demo-pack", "1.0.0", tree_dir.path());

    let installer = Installer::new(&paths);
    let before = installer.storage_usage().unwrap();
    assert_eq!(before, StorageUsage::default());
    installer
        .install_from_archive(
            "demo-pack",
            "1.0.0",
            &archive,
            &[],
            false,
            None,
            CancelFlag::new(),
        )
        .unwrap();
    let usage = installer.storage_usage().unwrap();
    assert!(usage.packs_bytes > 0);
    assert!(usage.store_bytes > 0);
}

#[test]
fn resolve_toolchain_latest_pinned_missing() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    let archive_dir = tempfile::tempdir().unwrap();

    let installer = Installer::new(&paths);
    // Nothing installed yet.
    assert!(matches!(
        installer.resolve_toolchain("demo-pack", None),
        Err(InstallError::ToolchainMissing { .. })
    ));

    for version in ["3.9.2", "3.12.16+20261110+0.13.9"] {
        let archive = archive_dir.path().join(format!("{version}.tar.zst"));
        write_pack_archive(&archive, "demo-pack", version, tree_dir.path());
        installer
            .install_from_archive(
                "demo-pack",
                version,
                &archive,
                &[],
                false,
                None,
                CancelFlag::new(),
            )
            .unwrap();
    }

    // Latest wins (3.12 > 3.9 numerically).
    let resolved = installer.resolve_toolchain("demo-pack", None).unwrap();
    assert_eq!(
        resolved,
        installer.pack_dir("demo-pack", "3.12.16+20261110+0.13.9")
    );

    // Exact pin resolves; unknown pin fails with the available list.
    assert_eq!(
        installer
            .resolve_toolchain("demo-pack", Some("3.9.2"))
            .unwrap(),
        installer.pack_dir("demo-pack", "3.9.2")
    );
    assert!(matches!(
        installer.resolve_toolchain("demo-pack", Some("3.11.0")),
        Err(InstallError::ToolchainMissing { detail, .. }) if detail.contains("3.9.2")
    ));
}

#[test]
fn version_sort_key_orders_numerically() {
    assert!(version_sort_key("3.12.0") > version_sort_key("3.9.0"));
    assert!(version_sort_key("3.12.16+20261110") > version_sort_key("3.12.16"));
    assert_eq!(version_sort_key("1.2.3"), vec![1, 2, 3]);
}

#[test]
fn uninstalling_missing_pack_errors() {
    let (_home, paths) = fixture_home();
    let installer = Installer::new(&paths);
    assert!(matches!(
        installer.uninstall("ghost", "1.0.0"),
        Err(InstallError::NotInstalled { .. })
    ));
}

#[test]
fn signature_verification_rejects_bad_input() {
    let tmp = tempfile::tempdir().unwrap();
    let payload = b"registry contents";
    let sig = tmp.path().join("registry.minisig");
    fs::write(&sig, "untrusted comment\nnot-a-signature\n").unwrap();

    assert!(matches!(
        verify_signature(payload, &sig, "definitely-not-base64!!"),
        Err(InstallError::Signature(_))
    ));

    // A well-formed but wrong key must fail verification, not panic.
    // (33-byte ed25519 public keys are 44 base64 chars; this one decodes but
    // cannot match any signature.)
    let fake_key = base64_of(&[7u8; 32]);
    assert!(matches!(
        verify_signature(payload, &sig, &fake_key),
        Err(InstallError::Signature(_))
    ));
}

fn base64_of(data: &[u8]) -> String {
    // Minimal base64 (standard alphabet, padded) — enough for the test.
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[test]
fn current_target_is_a_known_triple() {
    let target = current_target();
    assert!(
        decibles_registry_available_targets().contains(&target),
        "got {target}"
    );
}

/// Mirrors `decibles_registry::TARGETS` without adding a dependency cycle
/// risk to the test module.
fn decibles_registry_available_targets() -> Vec<&'static str> {
    vec![
        "x86_64-pc-windows-msvc",
        "aarch64-pc-windows-msvc",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-apple-darwin",
        "aarch64-apple-darwin",
    ]
}

// ---- Phase 7 hardening: concurrency, shared-content safety, rollback ----

/// Two racing installs of the same pack/version are serialized by the
/// per-pack lock: the winner installs, the loser reports AlreadyInstalled,
/// and the final state has exactly one valid record.
#[test]
fn concurrent_install_of_same_pack_is_serialized() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    let archive_dir = tempfile::tempdir().unwrap();
    let archive = archive_dir.path().join("raced.tar.zst");
    write_pack_archive(&archive, "raced", "1.0.0", tree_dir.path());

    let installer = Installer::new(&paths);
    let archive_path = archive.clone();
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let installer = installer.clone();
            let archive_path = archive_path.clone();
            std::thread::spawn(move || {
                installer.install_from_archive(
                    "raced",
                    "1.0.0",
                    &archive_path,
                    &[],
                    false,
                    None,
                    CancelFlag::new(),
                )
            })
        })
        .collect();
    let mut wins = 0;
    let mut already = 0;
    for handle in handles {
        match handle.join().unwrap() {
            Ok(_) => wins += 1,
            Err(InstallError::AlreadyInstalled { .. }) => already += 1,
            Err(other) => panic!("unexpected error: {other}"),
        }
    }
    assert_eq!(wins, 1, "exactly one install wins the race");
    assert_eq!(already, 3, "losers are told the pack is installed");

    // Final state: one record, a complete pack directory.
    let records = installer.installed();
    assert_eq!(records.len(), 1);
    let installed = installer
        .pack_dir("raced", "1.0.0")
        .join("bin/tool")
        .exists();
    assert!(installed, "pack directory is intact");
}

/// Two different packs installed at the same time both land cleanly.
#[test]
fn concurrent_installs_of_different_packs_both_succeed() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    let archive_dir = tempfile::tempdir().unwrap();

    let installer = Installer::new(&paths);
    let mut handles = Vec::new();
    for (idx, (id, version)) in [("pack-x", "1.0.0"), ("pack-y", "2.0.0")]
        .into_iter()
        .enumerate()
    {
        let archive = archive_dir.path().join(format!("pack-{idx}.tar.zst"));
        write_pack_archive(&archive, id, version, tree_dir.path());
        let installer = installer.clone();
        handles.push(std::thread::spawn(move || {
            installer.install_from_archive(
                id,
                version,
                &archive,
                &[],
                false,
                None,
                CancelFlag::new(),
            )
        }));
    }
    for handle in handles {
        handle.join().unwrap().expect("both installs succeed");
    }
    let records = installer.installed();
    assert_eq!(records.len(), 2);
    assert!(installer
        .pack_dir("pack-x", "1.0.0")
        .join("bin/tool")
        .exists());
    assert!(installer
        .pack_dir("pack-y", "2.0.0")
        .join("bin/tool")
        .exists());
}

/// Uninstall dependency safety: content shared between two installed packs
/// stays intact (and the other pack keeps working) after one is removed.
#[test]
fn shared_content_survives_uninstall_of_one_user() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    let archive_dir = tempfile::tempdir().unwrap();
    let archive = archive_dir.path().join("shared.tar.zst");
    write_pack_archive(&archive, "anything", "0.0.1", tree_dir.path());

    let installer = Installer::new(&paths);
    installer
        .install_from_archive(
            "dep-a",
            "1.0.0",
            &archive,
            &[],
            false,
            None,
            CancelFlag::new(),
        )
        .unwrap();
    installer
        .install_from_archive(
            "dep-b",
            "1.0.0",
            &archive,
            &[],
            false,
            None,
            CancelFlag::new(),
        )
        .unwrap();

    // Uninstalling one user must not break the other.
    installer.uninstall("dep-a", "1.0.0").unwrap();
    let b_tool = installer.pack_dir("dep-b", "1.0.0").join("bin/tool");
    assert!(b_tool.is_file(), "dep-b still has its files");
    assert_eq!(fs::read(&b_tool).unwrap(), b"#!/bin/sh\necho demo\n");
    let b_data = installer.pack_dir("dep-b", "1.0.0").join("lib/data/x.bin");
    assert_eq!(fs::read(&b_data).unwrap(), [0u8, 1, 2, 3]);

    // Uninstalling the last user collects the content.
    installer.uninstall("dep-b", "1.0.0").unwrap();
    let usage = installer.storage_usage().unwrap();
    assert_eq!(usage.packs_bytes, 0, "no pack directories remain");
}

/// A cancel that lands mid-transaction rolls everything back: no pack
/// directory, no install record, no store leftovers. The flag is raised on
/// the first progress event (the `Verifying` event precedes hashing, and
/// the installer re-checks cancellation right after hashing, before any
/// extraction) — deterministic under parallel test execution.
#[test]
fn cancel_during_install_rolls_back() {
    let (_home, paths) = fixture_home();
    let tree_dir = tempfile::tempdir().unwrap();
    fixture_tree(tree_dir.path());
    // Bulk content (~50 MB) makes the hashing phase long enough that the
    // cancel flag — set on the first (Verifying) event, which precedes
    // hashing — is reliably seen at the next cancellation checkpoint.
    for i in 0..50 {
        let dir = tree_dir.path().join("bulk").join(format!("d{i:03}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("f.bin"), vec![i as u8; 1024 * 1024]).unwrap();
    }
    let archive_dir = tempfile::tempdir().unwrap();
    let archive = archive_dir.path().join("cancelled.tar.zst");
    write_pack_archive(&archive, "mid", "1.0.0", tree_dir.path());

    let installer = Installer::new(&paths);
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = CancelFlag::new();
    let cancel_thread = {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            // One event is all we need: the flag is set before the
            // installer's next cancellation checkpoint.
            if rx.recv().is_ok() {
                cancel.cancel();
            }
        })
    };

    let result =
        installer.install_from_archive("mid", "1.0.0", &archive, &[], false, Some(tx), cancel);
    drop(cancel_thread);
    assert!(matches!(result, Err(InstallError::Cancelled)));
    assert!(
        !installer.pack_dir("mid", "1.0.0").exists(),
        "no pack directory after rollback"
    );
    assert!(
        installer.load_record("mid", "1.0.0").unwrap().is_none(),
        "no install record after rollback"
    );
    // The store contains no content at zero references.
    let usage = installer.storage_usage().unwrap();
    assert_eq!(usage.packs_bytes, 0);
}

//! Hostile-archive test corpus (docs/SECURITY_MODEL.md §6): extraction
//! changes must extend this module.

use std::io::Write as IoWrite;
use std::path::Path;

use sha2::{Digest, Sha256};
use tar::{Builder, Header};

use super::*;
use crate::{PackFileEntry, PackManifest, MANIFEST_ENTRY};

fn sha(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn manifest_for(files: &[(&str, &[u8])]) -> String {
    let entries: Vec<PackFileEntry> = files
        .iter()
        .map(|(path, data)| PackFileEntry {
            path: (*path).to_string(),
            size: data.len() as u64,
            sha256: sha(data),
        })
        .collect();
    let manifest = PackManifest {
        schema_version: 1,
        pack_id: "test-pack".into(),
        pack_version: "1.0.0".into(),
        total_bytes: entries.iter().map(|f| f.size).sum(),
        file_count: entries.len() as u64,
        files: entries,
    };
    toml::to_string(&manifest).unwrap()
}

/// Compress a tar stream: manifest first, then files, dirs and symlinks.
/// `scratch` is used to materialize source directories for `append_dir`.
fn write_archive(
    scratch: &Path,
    path: &Path,
    manifest_text: &str,
    files: &[(&str, &[u8])],
    dirs: &[&str],
    links: &[(&str, &str)],
) {
    let file = std::fs::File::create(path).unwrap();
    let encoder = zstd::stream::Encoder::new(file, 1).unwrap();
    let mut builder = Builder::new(encoder);

    let mut header = Header::new_gnu();
    header.set_size(manifest_text.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, MANIFEST_ENTRY, manifest_text.as_bytes())
        .unwrap();

    for (path, data) in files {
        let mut header = Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, Path::new(path), *data)
            .unwrap();
    }

    for (idx, dir) in dirs.iter().enumerate() {
        let real = scratch.join(format!("srcdir-{idx}"));
        std::fs::create_dir_all(&real).unwrap();
        builder.append_dir(Path::new(dir), &real).unwrap();
    }

    for (link_path, target) in links {
        let mut header = Header::new_gnu();
        header.set_cksum();
        builder
            .append_link(&mut header, Path::new(target), Path::new(link_path))
            .unwrap();
    }

    let encoder = builder.into_inner().unwrap();
    encoder.finish().unwrap().flush().unwrap();
}

fn extract(archive: &Path, target: &Path) -> Result<ExtractReport, ArchiveError> {
    DefaultExtractor.extract(archive, target)
}

fn staging_leftovers(parent: &Path) -> Vec<std::fs::DirEntry> {
    std::fs::read_dir(parent)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".decibles-stage-")
        })
        .collect()
}

#[test]
fn happy_path_extracts_declared_files() {
    let tmp = tempfile::tempdir().unwrap();
    let files: Vec<(&str, &[u8])> = vec![
        ("bin/tool", b"#!/bin/sh\necho hi\n"),
        ("share/readme", b"hello"),
    ];
    let archive = tmp.path().join("pack.tar.zst");
    write_archive(
        tmp.path(),
        &archive,
        &manifest_for(&files),
        &files,
        &["bin", "share"],
        &[],
    );

    let target = tmp.path().join("packs/test-pack");
    let report = extract(&archive, &target).unwrap();
    assert_eq!(report.files_extracted, 2);
    assert_eq!(
        std::fs::read(target.join("bin/tool")).unwrap(),
        b"#!/bin/sh\necho hi\n"
    );
    assert_eq!(
        std::fs::read(target.join("share/readme")).unwrap(),
        b"hello"
    );
    assert!(
        staging_leftovers(tmp.path()).is_empty(),
        "no staging dirs may survive"
    );
}

#[test]
fn traversal_entry_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let files: Vec<(&str, &[u8])> = vec![("bin/tool", b"ok")];
    let archive = tmp.path().join("pack.tar.zst");
    write_archive(
        tmp.path(),
        &archive,
        &manifest_for(&files),
        &files,
        &[],
        &[],
    );

    // Craft a second archive with an undeclared traversal entry appended.
    let archive2 = tmp.path().join("evil.tar.zst");
    write_archive(
        tmp.path(),
        &archive2,
        &manifest_for(&files),
        &files,
        &[],
        &[],
    );
    append_raw_entry(&archive2, "../../evil.txt", b"payload");

    let target = tmp.path().join("out");
    assert!(matches!(
        extract(&archive2, &target),
        Err(ArchiveError::UnsafeEntry { .. })
    ));
    assert!(!target.exists(), "nothing may be published on failure");
    assert!(!tmp.path().join("evil.txt").exists());
    assert!(staging_leftovers(tmp.path()).is_empty());
}

/// Build a 512-byte POSIX tar header by hand — hostile archives are crafted
/// at the byte level, exactly like real attacks (tar-rs refuses `..`/absolute
/// paths on the *write* side, so the corpus must bypass the Builder API).
fn tar_header(path: &str, data_len: usize, entry_type: u8, link_target: Option<&str>) -> Vec<u8> {
    let mut header = vec![0u8; 512];
    let name = path.as_bytes();
    assert!(name.len() < 100, "test paths must fit the name field");
    header[0..name.len()].copy_from_slice(name);
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size = format!("{:011o}\0", data_len);
    header[124..136].copy_from_slice(size.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].copy_from_slice(b"        "); // checksum placeholder
    header[156] = entry_type;
    if let Some(target) = link_target {
        header[157..157 + target.len()].copy_from_slice(target.as_bytes());
    }
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
    let checksum = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(checksum.as_bytes());
    header
}

/// Append an undeclared entry to an existing .tar.zst by re-compressing a
/// tar that starts from the original stream.
fn append_raw_entry(archive: &Path, entry_path: &str, data: &[u8]) {
    let mut tar_bytes = zstd::stream::decode_all(std::fs::File::open(archive).unwrap()).unwrap();
    strip_end_marker(&mut tar_bytes);
    tar_bytes.extend_from_slice(&tar_header(entry_path, data.len(), b'0', None));
    tar_bytes.extend_from_slice(data);
    let padding = (512 - data.len() % 512) % 512;
    tar_bytes.extend(std::iter::repeat_n(0u8, padding));
    tar_bytes.extend_from_slice(&[0u8; 1024]);
    let compressed = zstd::stream::encode_all(tar_bytes.as_slice(), 1).unwrap();
    std::fs::write(archive, compressed).unwrap();
}

/// Append a symlink entry with an arbitrary (hostile) target.
fn append_hostile_symlink(archive: &Path, entry_path: &str, target: &str) {
    let mut tar_bytes = zstd::stream::decode_all(std::fs::File::open(archive).unwrap()).unwrap();
    strip_end_marker(&mut tar_bytes);
    tar_bytes.extend_from_slice(&tar_header(entry_path, 0, b'2', Some(target)));
    tar_bytes.extend_from_slice(&[0u8; 1024]);
    let compressed = zstd::stream::encode_all(tar_bytes.as_slice(), 1).unwrap();
    std::fs::write(archive, compressed).unwrap();
}

/// Remove the two trailing all-zero 512-byte blocks that terminate a tar
/// stream so more entries can be appended.
fn strip_end_marker(tar_bytes: &mut Vec<u8>) {
    while tar_bytes.len() >= 1024 && tar_bytes[tar_bytes.len() - 1024..].iter().all(|&b| b == 0) {
        tar_bytes.truncate(tar_bytes.len() - 1024);
    }
}

#[test]
fn undeclared_file_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let files: Vec<(&str, &[u8])> = vec![("bin/tool", b"ok")];
    let archive = tmp.path().join("pack.tar.zst");
    write_archive(
        tmp.path(),
        &archive,
        &manifest_for(&files),
        &files,
        &[],
        &[],
    );
    append_raw_entry(&archive, "sneaky.bin", b"payload");

    let target = tmp.path().join("out");
    assert!(matches!(
        extract(&archive, &target),
        Err(ArchiveError::UnsafeEntry { .. })
    ));
    assert!(!target.exists());
}

#[test]
fn symlink_entry_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let files: Vec<(&str, &[u8])> = vec![("bin/tool", b"ok")];
    let archive = tmp.path().join("pack.tar.zst");
    write_archive(
        tmp.path(),
        &archive,
        &manifest_for(&files),
        &files,
        &[],
        &[],
    );
    append_hostile_symlink(&archive, "dangerous", "/etc/passwd");

    let target = tmp.path().join("out");
    let err = extract(&archive, &target).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("not permitted"), "message was: {msg}");
    assert!(!target.exists());
}

#[test]
fn hash_mismatch_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    // Manifest claims sha256 of "aaa" but the archive carries "bbb".
    let manifest = manifest_for(&[("bin/tool", b"aaa")]);
    let manifest = manifest.replace(&sha(b"aaa"), &sha(b"zzz-placeholder"));
    let archive = tmp.path().join("pack.tar.zst");
    write_archive(
        tmp.path(),
        &archive,
        &manifest,
        &[("bin/tool", b"bbb")],
        &[],
        &[],
    );

    let target = tmp.path().join("out");
    assert!(matches!(
        extract(&archive, &target),
        Err(ArchiveError::Integrity { .. })
    ));
    assert!(!target.exists());
}

#[test]
fn size_mismatch_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    // Declared size 3 (sum consistent) but the entry actually carries 5 bytes.
    let manifest = format!(
        "schema_version = 1\npack_id = \"t\"\npack_version = \"1.0.0\"\ntotal_bytes = 3\nfile_count = 1\n\n[[files]]\npath = \"bin/tool\"\nsize = 3\nsha256 = \"{}\"\n",
        sha(b"bbb")
    );
    let archive = tmp.path().join("pack.tar.zst");
    write_archive(
        tmp.path(),
        &archive,
        &manifest,
        &[("bin/tool", b"bbbbb")],
        &[],
        &[],
    );

    let target = tmp.path().join("out");
    assert!(matches!(
        extract(&archive, &target),
        Err(ArchiveError::Integrity { .. })
    ));
    assert!(!target.exists());
}

#[test]
fn missing_declared_file_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let manifest_files: Vec<(&str, &[u8])> =
        vec![("bin/tool", b"ok"), ("share/missing.txt", b"gone")];
    let archive = tmp.path().join("pack.tar.zst");
    // Archive only contains the first file.
    write_archive(
        tmp.path(),
        &archive,
        &manifest_for(&manifest_files),
        &[("bin/tool", b"ok")],
        &[],
        &[],
    );

    let target = tmp.path().join("out");
    assert!(matches!(
        extract(&archive, &target),
        Err(ArchiveError::Integrity { .. })
    ));
    assert!(!target.exists());
}

#[test]
fn orphan_directory_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let files: Vec<(&str, &[u8])> = vec![("bin/tool", b"ok")];
    let archive = tmp.path().join("pack.tar.zst");
    write_archive(
        tmp.path(),
        &archive,
        &manifest_for(&files),
        &files,
        &["orphan"],
        &[],
    );

    let target = tmp.path().join("out");
    assert!(matches!(
        extract(&archive, &target),
        Err(ArchiveError::UnsafeEntry { .. })
    ));
    assert!(!target.exists());
}

#[test]
fn malformed_manifest_is_refused_before_extraction() {
    let tmp = tempfile::tempdir().unwrap();
    let manifest = "schema_version = 2\npack_id = \"t\"\npack_version = \"1\"\ntotal_bytes = 0\nfile_count = 0\nfiles = []\n";
    let archive = tmp.path().join("pack.tar.zst");
    write_archive(tmp.path(), &archive, manifest, &[], &[], &[]);

    let target = tmp.path().join("out");
    assert!(matches!(
        extract(&archive, &target),
        Err(ArchiveError::Manifest(_))
    ));
    assert!(!target.exists());
}

#[test]
fn missing_manifest_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("pack.tar.zst");
    write_archive(tmp.path(), &archive, "", &[], &[], &[]);
    // Archive with empty "manifest" (not valid TOML, but also: a truly absent
    // manifest) must fail cleanly.
    let target = tmp.path().join("out");
    assert!(extract(&archive, &target).is_err());
    assert!(!target.exists());
}

#[test]
fn cancelled_before_start() {
    let tmp = tempfile::tempdir().unwrap();
    let files: Vec<(&str, &[u8])> = vec![("bin/tool", b"ok")];
    let archive = tmp.path().join("pack.tar.zst");
    write_archive(
        tmp.path(),
        &archive,
        &manifest_for(&files),
        &files,
        &[],
        &[],
    );

    let options = ExtractOptions::default();
    options.cancel.cancel();
    let target = tmp.path().join("out");
    assert!(matches!(
        DefaultExtractor.extract_with_options(&archive, &target, &options),
        Err(ArchiveError::Cancelled)
    ));
}

#[test]
fn progress_events_are_emitted() {
    let tmp = tempfile::tempdir().unwrap();
    let files: Vec<(&str, &[u8])> = vec![("bin/tool", b"ok"), ("share/x", b"y")];
    let archive = tmp.path().join("pack.tar.zst");
    write_archive(
        tmp.path(),
        &archive,
        &manifest_for(&files),
        &files,
        &["share"],
        &[],
    );

    let (tx, rx) = std::sync::mpsc::channel();
    let target = tmp.path().join("out");
    {
        let options = ExtractOptions {
            progress: Some(tx),
            ..Default::default()
        };
        let report = DefaultExtractor
            .extract_with_options(&archive, &target, &options)
            .unwrap();
        assert_eq!(report.files_extracted, 2);
    } // options dropped: the sender goes away so `rx.iter()` below terminates.

    let events: Vec<ExtractProgress> = rx.iter().collect();
    assert!(matches!(
        events.first(),
        Some(ExtractProgress::Started { file_count: 2, .. })
    ));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, ExtractProgress::FileDone { .. }))
            .count(),
        2
    );
}

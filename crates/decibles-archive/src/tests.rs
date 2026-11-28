use super::*;

#[test]
fn accepts_simple_paths() {
    for path in [
        "bin/tool",
        "python/bin/python3.12",
        "share/doc/readme.md",
        "lib/python3.12/site-packages/pkg/__init__.py",
    ] {
        assert!(
            validate_entry_path(path).is_ok(),
            "{path} should be accepted"
        );
    }
}

#[test]
fn rejects_traversal_and_absolute_paths() {
    for path in [
        "../etc/passwd",
        "a/../../b",
        "..",
        ".",
        "/etc/passwd",
        "bin/../evil",
        "good/../../up",
    ] {
        let reason = validate_entry_path(path).unwrap_err();
        assert!(!reason.is_empty(), "{path}");
    }
}

#[test]
fn rejects_windows_hostile_syntax() {
    for path in [
        "C:/Windows/evil",
        "back\\slash",
        "stream:name",
        "less<than",
        "pipe|name",
        "trailing.",
        "trailing ",
        "CON",
        "com1.exe",
        "NUL.tar",
        "aux",
    ] {
        assert!(
            validate_entry_path(path).is_err(),
            "{path} should be rejected"
        );
    }
}

#[test]
fn rejects_reserved_manifest_name() {
    assert!(validate_entry_path(MANIFEST_ENTRY).is_err());
}

#[test]
fn manifest_validation_rejects_inconsistent_counts() {
    let manifest = PackManifest {
        schema_version: 1,
        pack_id: "p".into(),
        pack_version: "1.0.0".into(),
        total_bytes: 3,
        file_count: 2,
        files: vec![PackFileEntry {
            path: "a.txt".into(),
            size: 3,
            sha256: "00".into(),
        }],
    };
    assert!(matches!(
        manifest.validate(),
        Err(ArchiveError::Manifest(_))
    ));
}

#[test]
fn manifest_validation_rejects_budget_mismatch() {
    let manifest = PackManifest {
        schema_version: 1,
        pack_id: "p".into(),
        pack_version: "1.0.0".into(),
        total_bytes: 999,
        file_count: 1,
        files: vec![PackFileEntry {
            path: "a.txt".into(),
            size: 3,
            sha256: "00".into(),
        }],
    };
    assert!(matches!(
        manifest.validate(),
        Err(ArchiveError::Manifest(_))
    ));
}

#[test]
fn manifest_validation_rejects_unsafe_declared_paths() {
    let manifest = PackManifest {
        schema_version: 1,
        pack_id: "p".into(),
        pack_version: "1.0.0".into(),
        total_bytes: 3,
        file_count: 1,
        files: vec![PackFileEntry {
            path: "../escape".into(),
            size: 3,
            sha256: "00".into(),
        }],
    };
    assert!(matches!(
        manifest.validate(),
        Err(ArchiveError::Manifest(_))
    ));
}

#[test]
fn manifest_validation_rejects_unknown_schema() {
    let manifest = PackManifest {
        schema_version: 9,
        pack_id: "p".into(),
        pack_version: "1.0.0".into(),
        total_bytes: 0,
        file_count: 0,
        files: vec![],
    };
    assert!(matches!(
        manifest.validate(),
        Err(ArchiveError::Manifest(_))
    ));
}

#[test]
fn manifest_parse_roundtrip() {
    let manifest = PackManifest {
        schema_version: 1,
        pack_id: "python-pack".into(),
        pack_version: "3.12.7-1".into(),
        total_bytes: 5,
        file_count: 1,
        files: vec![PackFileEntry {
            path: "bin/py".into(),
            size: 5,
            sha256: "aa".into(),
        }],
    };
    let text = toml::to_string(&manifest).unwrap();
    let parsed = PackManifest::parse(&text).unwrap();
    assert_eq!(parsed, manifest);
}

//! decibles-registry — parsing and validation for `registry.toml` and
//! toolchain manifests.
//!
//! # Design contract (docs/MANIFEST_SPEC.md)
//!
//! Two document types drive the Decibles+ package system:
//!
//! * **Registry** (`registry.toml`, served from the Dependencies repo): an
//!   index of packs, each pointing at manifest files and release metadata.
//! * **Toolchain manifest** (`manifest.toml`, one per pack): metadata,
//!   license info, per-target archives with checksums, and inter-component
//!   dependencies. Dependency graphs are validated here — unknown or cyclic
//!   dependencies make a manifest invalid.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors raised while parsing or validating registry documents.
#[derive(Debug, Error)]
pub enum RegistryError {
    #[error("toml parse error: {0}")]
    Toml(#[from] toml::de::Error),

    #[error("invalid manifest: {0}")]
    Invalid(String),
}

/// Platform targets Decibles distributes packs for.
pub const TARGETS: &[&str] = &[
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
];

/// The `registry.toml` document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    /// Registry schema version, currently `1`.
    pub schema_version: u32,
    /// Human-readable registry name.
    pub name: String,
    /// Pack index.
    #[serde(default)]
    pub packs: Vec<RegistryPack>,
}

impl Registry {
    /// Parse and validate a registry document.
    pub fn parse(text: &str) -> Result<Self, RegistryError> {
        let registry: Registry = toml::from_str(text)?;
        registry.validate()?;
        Ok(registry)
    }

    /// Structural validation.
    pub fn validate(&self) -> Result<(), RegistryError> {
        if self.schema_version != 1 {
            return Err(RegistryError::Invalid(format!(
                "unsupported schema_version {} (expected 1)",
                self.schema_version
            )));
        }
        let mut seen = HashSet::new();
        for pack in &self.packs {
            if !seen.insert(pack.id.as_str()) {
                return Err(RegistryError::Invalid(format!(
                    "duplicate pack id `{}`",
                    pack.id
                )));
            }
            if pack.manifest_path.is_empty() {
                return Err(RegistryError::Invalid(format!(
                    "pack `{}` has no manifest_path",
                    pack.id
                )));
            }
            for (target, release) in &pack.releases {
                if !TARGETS.contains(&target.as_str()) {
                    return Err(RegistryError::Invalid(format!(
                        "pack `{}`: unknown release target `{target}`",
                        pack.id
                    )));
                }
                if !release.url.starts_with("https://") {
                    return Err(RegistryError::Invalid(format!(
                        "pack `{}`: release URL for `{target}` must be https",
                        pack.id
                    )));
                }
                let hex_ok = release.sha256.len() == 64
                    && release
                        .sha256
                        .chars()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
                if !hex_ok {
                    return Err(RegistryError::Invalid(format!(
                        "pack `{}`: release sha256 for `{target}` must be 64 lowercase hex chars",
                        pack.id
                    )));
                }
                if release.size_bytes == 0 {
                    return Err(RegistryError::Invalid(format!(
                        "pack `{}`: release size_bytes for `{target}` must be positive",
                        pack.id
                    )));
                }
                if release.version.trim().is_empty() {
                    return Err(RegistryError::Invalid(format!(
                        "pack `{}`: release for `{target}` needs a version",
                        pack.id
                    )));
                }
            }
        }
        Ok(())
    }
}

/// One pack entry in the registry index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistryPack {
    /// Pack identifier, e.g. `python-pack`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// One-line description.
    pub description: String,
    /// `released` (installable) or `planned` (listed, not yet published).
    pub status: PackStatus,
    /// Path to the pack's `manifest.toml` relative to the registry root.
    pub manifest_path: String,
    /// Published pack archives per target, keyed by target triple. Present
    /// once CI has released builds for that target; `planned` packs usually
    /// have none yet.
    #[serde(default)]
    pub releases: BTreeMap<String, ReleaseArtifact>,
}

/// One released pack archive for a target (the assembled `.tar.zst`, not the
/// per-component upstream archives which live in the toolchain manifest).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReleaseArtifact {
    /// Download URL of the pack archive.
    pub url: String,
    /// SHA-256 of the pack archive as downloaded.
    pub sha256: String,
    /// Archive size in bytes.
    pub size_bytes: u64,
    /// Pack version this release carries.
    pub version: String,
}

/// Publication status of a pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackStatus {
    Released,
    Planned,
}

/// A toolchain pack manifest (`manifest.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolchainManifest {
    /// Manifest schema version, currently `1`.
    pub schema_version: u32,
    /// Pack identifier (must match the registry entry).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Upstream vendor description (e.g. "Python Software Foundation").
    pub vendor: String,
    /// License info for the toolchain as shipped.
    pub license: LicenseInfo,
    /// Components shipped by this pack.
    pub components: Vec<ComponentDecl>,
}

/// License documentation attached to a component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LicenseInfo {
    /// SPDX expression, e.g. `PSF-2.0` or `Apache-2.0 WITH LLVM-exception`.
    pub spdx: String,
    /// Path (relative to the pack) of the full license text shipped in-pack.
    pub license_file: String,
}

/// One component of a toolchain pack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentDecl {
    /// Component identifier, e.g. `cpython`.
    pub id: String,
    /// Component version (upstream scheme; pack revisions use a `-N` suffix).
    pub version: String,
    /// Per-target archives, keyed by Rust-style target triple.
    pub targets: BTreeMap<String, TargetArtifact>,
    /// Component identifiers this component requires.
    #[serde(default)]
    pub depends_on: Vec<String>,
}

/// A downloadable, checksum-pinned archive for one target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TargetArtifact {
    /// Download URL of the `.tar.zst` archive.
    pub url: String,
    /// SHA-256 of the archive as downloaded.
    pub sha256: String,
    /// Size of the upstream archive in bytes (download size shown before
    /// installing; the uncompressed budget lives in the pack's own
    /// `decibles-manifest.toml`).
    pub size_bytes: u64,
}

impl ToolchainManifest {
    /// Parse a manifest from TOML text.
    pub fn parse(text: &str) -> Result<Self, RegistryError> {
        let manifest: ToolchainManifest = toml::from_str(text)?;
        manifest.validate_basic()?;
        manifest.validate_graph()?;
        Ok(manifest)
    }

    /// Structural checks that do not need the dependency graph.
    pub fn validate_basic(&self) -> Result<(), RegistryError> {
        if self.schema_version != 1 {
            return Err(RegistryError::Invalid(format!(
                "unsupported schema_version {}",
                self.schema_version
            )));
        }
        if self.components.is_empty() {
            return Err(RegistryError::Invalid("manifest has no components".into()));
        }
        for component in &self.components {
            if component.targets.is_empty() {
                return Err(RegistryError::Invalid(format!(
                    "component `{}` declares no targets",
                    component.id
                )));
            }
            for target in component.targets.keys() {
                if !TARGETS.contains(&target.as_str()) {
                    return Err(RegistryError::Invalid(format!(
                        "component `{}` references unknown target `{target}`",
                        component.id
                    )));
                }
            }
        }
        Ok(())
    }

    /// Validate the component dependency graph: every dependency must exist,
    /// ids must be unique, and the graph must be acyclic.
    pub fn validate_graph(&self) -> Result<(), RegistryError> {
        let mut index_of: HashMap<&str, usize> = HashMap::new();
        for (idx, component) in self.components.iter().enumerate() {
            if index_of.insert(component.id.as_str(), idx).is_some() {
                return Err(RegistryError::Invalid(format!(
                    "duplicate component id `{}`",
                    component.id
                )));
            }
        }

        let mut edges: Vec<Vec<usize>> = vec![Vec::new(); self.components.len()];
        for component in &self.components {
            let from = index_of[component.id.as_str()];
            for dep in &component.depends_on {
                let Some(&to) = index_of.get(dep.as_str()) else {
                    return Err(RegistryError::Invalid(format!(
                        "component `{}` depends on unknown component `{}`",
                        component.id, dep
                    )));
                };
                edges[from].push(to);
            }
        }

        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            Unvisited,
            InStack,
            Done,
        }
        let mut marks = vec![Mark::Unvisited; self.components.len()];

        fn visit(index: usize, edges: &[Vec<usize>], marks: &mut [Mark]) -> Result<(), ()> {
            match marks[index] {
                Mark::InStack => return Err(()),
                Mark::Done => return Ok(()),
                Mark::Unvisited => {}
            }
            marks[index] = Mark::InStack;
            for dep in edges[index].clone() {
                visit(dep, edges, marks)?;
            }
            marks[index] = Mark::Done;
            Ok(())
        }

        for (index, component) in self.components.iter().enumerate() {
            visit(index, &edges, &mut marks).map_err(|()| {
                RegistryError::Invalid(format!("dependency cycle involving `{}`", component.id))
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPONENT: &str = r#"
schema_version = 1
id = "demo-pack"
name = "Demo Pack"
vendor = "Demo Vendor"

[license]
spdx = "MIT"
license_file = "LICENSE"

[[components]]
id = "demo-core"
version = "1.0.0"

[components.targets.x86_64-unknown-linux-gnu]
url = "https://example.invalid/demo.tar.zst"
sha256 = "00"
size_bytes = 1024
"#;

    #[test]
    fn parses_minimal_manifest() {
        let manifest = ToolchainManifest::parse(COMPONENT).unwrap();
        assert_eq!(manifest.id, "demo-pack");
        assert_eq!(manifest.components.len(), 1);
    }

    #[test]
    fn rejects_unknown_target() {
        let text = COMPONENT.replace("x86_64-unknown-linux-gnu", "not-a-target");
        assert!(matches!(
            ToolchainManifest::parse(&text),
            Err(RegistryError::Invalid(_))
        ));
    }

    #[test]
    fn accepts_valid_dependency_chain() {
        let text = COMPONENT.replace(
            "[[components]]\nid = \"demo-core\"",
            "[[components]]\nid = \"demo-tools\"\nversion = \"2.0.0\"\ndepends_on = [\"demo-core\"]\n\n[components.targets.x86_64-unknown-linux-gnu]\nurl = \"https://example.invalid/tools.tar.zst\"\nsha256 = \"11\"\nsize_bytes = 1\n\n[[components]]\nid = \"demo-core\"",
        );
        let manifest = ToolchainManifest::parse(&text).unwrap();
        assert_eq!(manifest.components.len(), 2);
    }

    #[test]
    fn rejects_unknown_dependency() {
        let text = COMPONENT.replace(
            "id = \"demo-core\"\nversion = \"1.0.0\"",
            "id = \"demo-core\"\nversion = \"1.0.0\"\ndepends_on = [\"ghost\"]",
        );
        assert!(matches!(
            ToolchainManifest::parse(&text),
            Err(RegistryError::Invalid(_))
        ));
    }

    #[test]
    fn rejects_dependency_cycles() {
        let text = COMPONENT.replace(
            "id = \"demo-core\"\nversion = \"1.0.0\"",
            "id = \"demo-core\"\nversion = \"1.0.0\"\ndepends_on = [\"demo-core\"]",
        );
        assert!(matches!(
            ToolchainManifest::parse(&text),
            Err(RegistryError::Invalid(_))
        ));
    }

    #[test]
    fn registry_accepts_and_validates_releases() {
        let base = "schema_version = 1\nname = \"main\"\n\n[[packs]]\nid = \"python-pack\"\nname = \"Python Pack\"\ndescription = \"d\"\nstatus = \"released\"\nmanifest_path = \"packs/python-pack/manifest.toml\"\n";
        let with_release = format!(
            "{base}\n[packs.releases.x86_64-unknown-linux-gnu]\nurl = \"https://cdn.example.invalid/pack.tar.zst\"\nsha256 = \"{}\"\nsize_bytes = 42\nversion = \"1.0.0\"\n",
            "a".repeat(64)
        );
        assert!(Registry::parse(&with_release).is_ok());

        let bad_target = format!(
            "{base}\n[packs.releases.made-up-target]\nurl = \"https://cdn.example.invalid/pack.tar.zst\"\nsha256 = \"{}\"\nsize_bytes = 42\nversion = \"1.0.0\"\n",
            "a".repeat(64)
        );
        assert!(matches!(
            Registry::parse(&bad_target),
            Err(RegistryError::Invalid(_))
        ));

        let bad_hash = format!(
            "{base}\n[packs.releases.x86_64-unknown-linux-gnu]\nurl = \"https://cdn.example.invalid/pack.tar.zst\"\nsha256 = \"nope\"\nsize_bytes = 42\nversion = \"1.0.0\"\n"
        );
        assert!(matches!(
            Registry::parse(&bad_hash),
            Err(RegistryError::Invalid(_))
        ));
    }

    #[test]
    fn registry_parses_and_rejects_duplicates() {
        let ok = "schema_version = 1\nname = \"main\"\n\n[[packs]]\nid = \"python-pack\"\nname = \"Python Pack\"\ndescription = \"d\"\nstatus = \"released\"\nmanifest_path = \"packs/python-pack/manifest.toml\"\n";
        let registry = Registry::parse(ok).unwrap();
        assert_eq!(registry.packs.len(), 1);

        let dup = ok.replace("name = \"main\"", "name = \"main\"\n\n[[packs]]\nid = \"python-pack\"\nname = \"Python Pack\"\ndescription = \"d\"\nstatus = \"released\"\nmanifest_path = \"x\"");
        assert!(matches!(
            Registry::parse(&dup),
            Err(RegistryError::Invalid(_))
        ));
    }
}

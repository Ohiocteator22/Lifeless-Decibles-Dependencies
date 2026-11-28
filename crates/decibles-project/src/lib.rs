//! decibles-project — project creation, detection, and metadata.
//!
//! # Design contract (docs/ARCHITECTURE.md)
//!
//! A Decibles project is any directory containing `decibles.toml`:
//!
//! ```toml
//! [project]
//! name = "my-app"
//! language = "python"        # auto | python | rust | cpp | go
//! toolchain = "python-pack"  # optional: pack id from the Decibles+ registry
//! toolchain_version = "3.12.16+20261110"  # optional exact pin
//!
//! [build]
//! command = "python main.py" # executed through the toolchain's scoped env
//! ```
//!
//! Creating a project scaffolds the manifest plus a language starter template.
//! Opening a project without a manifest offers detection (by file-extension
//! census) and on-demand scaffolding — importing an existing folder never
//! rewrites the user's source files.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::debug;
use walkdir::WalkDir;

/// Errors raised by project operations.
#[derive(Debug, Error)]
pub enum ProjectError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("could not parse {path}: {source}")]
    ManifestParse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("`{path}` is not a Decibles project (no decibles.toml)")]
    NotAProject { path: PathBuf },

    #[error("`{path}` already contains a project")]
    AlreadyExists { path: PathBuf },

    #[error("invalid project name `{name}`: {reason}")]
    InvalidName { name: String, reason: String },

    #[error("`{path}`: {reason}")]
    InvalidManifest { path: PathBuf, reason: String },
}

/// Languages a project may target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Auto,
    Python,
    Rust,
    Cpp,
    Go,
}

impl Language {
    /// Human-readable label for pickers.
    pub fn label(self) -> &'static str {
        match self {
            Language::Auto => "Auto-detect",
            Language::Python => "Python",
            Language::Rust => "Rust",
            Language::Cpp => "C++",
            Language::Go => "Go",
        }
    }

    /// All selectable values, in UI order.
    pub const SELECTABLE: [Language; 5] = [
        Language::Auto,
        Language::Python,
        Language::Rust,
        Language::Cpp,
        Language::Go,
    ];
}

/// The `decibles.toml` project manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectManifest {
    /// `[project]` section.
    pub project: ProjectMeta,
    /// `[build]` section; optional until a toolchain is chosen.
    #[serde(default)]
    pub build: Option<BuildSection>,
}

/// `[project]` metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectMeta {
    /// Project display name.
    pub name: String,
    /// Target language (`auto` allowed).
    pub language: Language,
    /// Pack id of the project toolchain (e.g. `python-pack`); `None` runs
    /// builds with the inherited environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolchain: Option<String>,
    /// Optional exact pack version pin; requires `toolchain`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolchain_version: Option<String>,
}

/// `[build]` configuration.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildSection {
    /// Shell command executed for a build/run.
    pub command: String,
    /// Glob patterns of expected outputs, relative to the project root.
    pub artifacts: Vec<String>,
}

/// The project manifest file name.
pub const MANIFEST_FILE: &str = "decibles.toml";

/// An open project: validated root plus parsed manifest.
#[derive(Debug, Clone)]
pub struct Project {
    /// Project root directory.
    pub root: PathBuf,
    /// Parsed `decibles.toml`.
    pub manifest: ProjectManifest,
}

impl Project {
    /// Open the project rooted at `root` (requires `decibles.toml`).
    pub fn open(root: &Path) -> Result<Self, ProjectError> {
        let manifest_path = root.join(MANIFEST_FILE);
        let text = std::fs::read_to_string(&manifest_path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                ProjectError::NotAProject {
                    path: root.to_path_buf(),
                }
            } else {
                ProjectError::Io(err)
            }
        })?;
        let manifest: ProjectManifest =
            toml::from_str(&text).map_err(|source| ProjectError::ManifestParse {
                path: manifest_path.clone(),
                source,
            })?;
        if manifest.project.toolchain_version.is_some() && manifest.project.toolchain.is_none() {
            return Err(ProjectError::InvalidManifest {
                path: manifest_path,
                reason: "`toolchain_version` requires `toolchain`".into(),
            });
        }
        if let Some(toolchain) = &manifest.project.toolchain {
            if toolchain.trim().is_empty() {
                return Err(ProjectError::InvalidManifest {
                    path: manifest_path,
                    reason: "`toolchain` must not be empty".into(),
                });
            }
        }
        Ok(Self {
            root: root.to_path_buf(),
            manifest,
        })
    }

    /// Set the project toolchain (pack id + optional version pin) and
    /// persist `decibles.toml`. `toolchain = None` clears both fields.
    pub fn set_toolchain(
        &mut self,
        toolchain: Option<String>,
        version_pin: Option<String>,
    ) -> Result<(), ProjectError> {
        if toolchain.is_none() {
            self.manifest.project.toolchain_version = None;
            self.manifest.project.toolchain = None;
        } else {
            self.manifest.project.toolchain = toolchain;
            self.manifest.project.toolchain_version = version_pin;
        }
        self.save()
    }

    /// Write the manifest back to `decibles.toml`.
    pub fn save(&self) -> Result<(), ProjectError> {
        let text = toml::to_string_pretty(&self.manifest)
            .map_err(|e| ProjectError::Io(std::io::Error::other(e)))?;
        std::fs::write(self.root.join(MANIFEST_FILE), text)?;
        Ok(())
    }

    /// Effective language: declared language when explicit, otherwise the
    /// detected one; `Auto` when ambiguous.
    pub fn language(&self) -> Language {
        match self.manifest.project.language {
            Language::Auto => detect_language(&self.root).unwrap_or(Language::Auto),
            declared => declared,
        }
    }

    /// The build command from `[build]`, if any.
    pub fn build_command(&self) -> Option<&str> {
        self.manifest
            .build
            .as_ref()
            .map(|b| b.command.as_str())
            .filter(|c| !c.is_empty())
    }
}

/// Detect the dominant language of a directory by file-extension census.
pub fn detect_language(root: &Path) -> Option<Language> {
    const SIGNATURES: &[(&str, Language)] = &[
        ("py", Language::Python),
        ("rs", Language::Rust),
        ("go", Language::Go),
        ("cpp", Language::Cpp),
        ("cc", Language::Cpp),
        ("cxx", Language::Cpp),
        ("h", Language::Cpp),
        ("hpp", Language::Cpp),
    ];

    let mut counts: [(u64, Option<Language>); 4] = [(0, None); 4];
    let order = [
        Language::Python,
        Language::Rust,
        Language::Cpp,
        Language::Go,
    ];

    for entry in WalkDir::new(root)
        .max_depth(3)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        if let Some(ext) = entry.path().extension().and_then(|e| e.to_str()) {
            for (sig, lang) in SIGNATURES {
                if ext.eq_ignore_ascii_case(sig) {
                    let idx = order.iter().position(|l| l == lang).expect("known order");
                    counts[idx].0 += 1;
                    counts[idx].1 = Some(*lang);
                }
            }
        }
    }

    let (best_count, best_lang) = counts.iter().copied().max_by_key(|(count, _)| *count)?;
    if best_count == 0 {
        None
    } else {
        best_lang
    }
}

/// Validate a project name: non-empty, no separators, not `.`/`..`.
pub fn validate_name(name: &str) -> Result<(), ProjectError> {
    if name.is_empty() {
        return Err(ProjectError::InvalidName {
            name: name.to_string(),
            reason: "must not be empty".into(),
        });
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(ProjectError::InvalidName {
            name: name.to_string(),
            reason: "must not contain path separators".into(),
        });
    }
    Ok(())
}

/// Scaffold a new project: `decibles.toml`, a language starter template,
/// `README.md` and a `.gitignore`. Returns the opened project.
pub fn create_project(
    root: &Path,
    name: &str,
    language: Language,
) -> Result<Project, ProjectError> {
    validate_name(name)?;
    let manifest_path = root.join(MANIFEST_FILE);
    if manifest_path.exists() {
        return Err(ProjectError::AlreadyExists {
            path: root.to_path_buf(),
        });
    }
    std::fs::create_dir_all(root)?;

    let build_command = template_build_command(language);
    let manifest = ProjectManifest {
        project: ProjectMeta {
            name: name.to_string(),
            language,
            toolchain: None,
            toolchain_version: None,
        },
        build: Some(BuildSection {
            command: build_command.to_string(),
            artifacts: Vec::new(),
        }),
    };
    let manifest_text = format!(
        "# Decibles project manifest — docs/MANIFEST_SPEC.md\n{manifest_text}",
        manifest_text = toml::to_string_pretty(&manifest)
            .map_err(|e| ProjectError::Io(std::io::Error::other(e)))?
    );
    std::fs::write(&manifest_path, manifest_text)?;

    for (rel, contents) in template_files(language, name) {
        let path = root.join(&rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, contents)?;
    }
    std::fs::write(
        root.join("README.md"),
        format!("# {name}\n\nCreated with Decibles.\n"),
    )?;
    std::fs::write(root.join(".gitignore"), template_gitignore(language))?;

    debug!(
        "created project `{name}` ({language:?}) at {}",
        root.display()
    );
    Project::open(root)
}

fn template_build_command(language: Language) -> &'static str {
    match language {
        Language::Auto => "",
        Language::Python => "python main.py",
        Language::Rust => "cargo run",
        Language::Cpp => "cmake -S . -B build && cmake --build build",
        Language::Go => "go run .",
    }
}

fn template_gitignore(language: Language) -> &'static str {
    match language {
        Language::Python => "venv/\n__pycache__/\ndist/\nbuild/\n*.spec\n",
        Language::Rust => "target/\n",
        Language::Cpp => "build/\ndist/\n",
        Language::Go => "bin/\n",
        Language::Auto => ".decibles/\n",
    }
}

/// Starter files per language: (relative path, contents).
///
/// Each language ships a paired release-build script (`build-release.sh` for
/// Unix shells, `build-release.ps1` for Windows PowerShell) producing either
/// a single executable or a portable folder — the two output shapes Decibles
/// detects and manages (roadmap Phase 4). Run them through the project
/// toolchain (Build panel, terminal or `decibles run`).
fn template_files(language: Language, name: &str) -> Vec<(String, String)> {
    match language {
        Language::Auto => Vec::new(),
        Language::Python => vec![
            (
                "main.py".into(),
                "def main() -> None:\n    print(\"Hello from Decibles!\")\n\n\nif __name__ == \"__main__\":\n    main()\n".into(),
            ),
            ("requirements.txt".into(), "# project dependencies\n".into()),
            (
                "build-release.sh".into(),
                "#!/bin/sh\n# Single executable (use `--onedir` instead for a portable folder).\nset -e\npython3 -m PyInstaller --noconfirm --clean --onefile \\\n  --distpath dist --workpath build/pyinstaller main.py\n".into(),
            ),
            (
                "build-release.ps1".into(),
                "# Single executable (use `-Command` with --onedir for a portable folder).\n$ErrorActionPreference = \"Stop\"\npython -m PyInstaller --noconfirm --clean --onefile `\n  --distpath dist --workpath build/pyinstaller main.py\n".into(),
            ),
        ],
        Language::Rust => vec![
            (
                "Cargo.toml".into(),
                format!("[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\n", sanitize_crate_name(name)),
            ),
            (
                "src/main.rs".into(),
                "fn main() {\n    println!(\"Hello from Decibles!\");\n}\n".into(),
            ),
            (
                "build-release.sh".into(),
                format!("#!/bin/sh\n# Release build; the executable lands in target/release/.\nset -e\ncargo build --release\necho \"built target/release/{}\"\n", sanitize_crate_name(name)),
            ),
            (
                "build-release.ps1".into(),
                format!("$ErrorActionPreference = \"Stop\"\ncargo build --release\nWrite-Host \"built target/release/{}.exe\"\n", sanitize_crate_name(name)),
            ),
        ],
        Language::Cpp => vec![
            (
                "CMakeLists.txt".into(),
                "cmake_minimum_required(VERSION 3.16)\nproject(decibles_app LANGUAGES CXX)\nset(CMAKE_CXX_STANDARD 17)\nadd_executable(app main.cpp)\n".into(),
            ),
            (
                "main.cpp".into(),
                "#include <iostream>\n\nint main() {\n    std::cout << \"Hello from Decibles!\" << std::endl;\n    return 0;\n}\n".into(),
            ),
            (
                "build-release.sh".into(),
                "#!/bin/sh\n# Release build with the C++ pack's clang/CMake on PATH.\nset -e\ncmake -S . -B build -DCMAKE_BUILD_TYPE=Release\ncmake --build build\necho \"built build/app\"\n".into(),
            ),
            (
                "build-release.ps1".into(),
                "$ErrorActionPreference = \"Stop\"\ncmake -S . -B build -DCMAKE_BUILD_TYPE=Release\ncmake --build build --config Release\nWrite-Host \"built build/app\"\n".into(),
            ),
        ],
        Language::Go => vec![
            (
                "go.mod".into(),
                format!("module {}\n\ngo 1.22\n", sanitize_go_module_name(name)),
            ),
            (
                "main.go".into(),
                "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tfmt.Println(\"Hello from Decibles!\")\n}\n".into(),
            ),
            (
                "build-release.sh".into(),
                format!("#!/bin/sh\n# Single statically-linked executable (single-exe output).\nset -e\nCGO_ENABLED=0 go build -trimpath -ldflags \"-s -w\" -o bin/{} .\necho \"built bin/{}\"\n", sanitize_go_module_name(name), sanitize_go_module_name(name)),
            ),
            (
                "build-release.ps1".into(),
                format!("$env:CGO_ENABLED = \"0\"\ngo build -trimpath -ldflags \"-s -w\" -o bin/{}.exe .\nWrite-Host \"built bin/{}.exe\"\n", sanitize_go_module_name(name), sanitize_go_module_name(name)),
            ),
        ],
    }
}

/// Cargo package names must be kebab-case ASCII.
fn sanitize_crate_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.starts_with('-') {
        format!("app{cleaned}")
    } else {
        cleaned
    }
}

/// Go module names must be identifier-like.
fn sanitize_go_module_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.starts_with('-') {
        format!("app{cleaned}")
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_requires_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            Project::open(tmp.path()),
            Err(ProjectError::NotAProject { .. })
        ));
    }

    #[test]
    fn open_parses_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join(MANIFEST_FILE),
            "[project]\nname = \"demo\"\nlanguage = \"python\"\n\n[build]\ncommand = \"python main.py\"\n",
        )
        .unwrap();
        let project = Project::open(tmp.path()).unwrap();
        assert_eq!(project.manifest.project.name, "demo");
        assert_eq!(project.build_command(), Some("python main.py"));
    }

    #[test]
    fn detection_finds_python() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("main.py"), "print('hi')\n").unwrap();
        assert_eq!(detect_language(tmp.path()), Some(Language::Python));
    }

    #[test]
    fn detection_of_empty_dir_is_none() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(detect_language(tmp.path()), None);
    }

    #[test]
    fn create_python_project_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("my-app");
        let project = create_project(&root, "my-app", Language::Python).unwrap();
        assert_eq!(project.manifest.project.name, "my-app");
        assert!(root.join("main.py").is_file());
        assert!(root.join("requirements.txt").is_file());
        assert!(root.join(".gitignore").is_file());
        assert_eq!(project.build_command(), Some("python main.py"));
        // Re-opening works, re-creating conflicts.
        Project::open(&root).unwrap();
        assert!(matches!(
            create_project(&root, "my-app", Language::Python),
            Err(ProjectError::AlreadyExists { .. })
        ));
    }

    #[test]
    fn create_all_language_templates() {
        let tmp = tempfile::tempdir().unwrap();
        for (idx, language) in [
            Language::Python,
            Language::Rust,
            Language::Cpp,
            Language::Go,
        ]
        .iter()
        .enumerate()
        {
            let root = tmp.path().join(format!("p{idx}"));
            create_project(&root, &format!("p{idx}"), *language).unwrap();
        }
        assert!(tmp.path().join("p0").join("main.py").is_file());
        assert!(tmp.path().join("p1").join("src/main.rs").is_file());
        assert!(tmp.path().join("p2").join("CMakeLists.txt").is_file());
        assert!(tmp.path().join("p3").join("main.go").is_file());
        // Every language ships paired release-build scripts (Phase 4).
        for idx in 0..4 {
            for script in ["build-release.sh", "build-release.ps1"] {
                let path = tmp.path().join(format!("p{idx}")).join(script);
                assert!(path.is_file(), "missing {script} in template p{idx}");
                let body = std::fs::read_to_string(&path).unwrap();
                assert!(
                    !body.contains("{}"),
                    "{script} in template p{idx} has an unexpanded name placeholder"
                );
            }
        }
        let python_release =
            std::fs::read_to_string(tmp.path().join("p0").join("build-release.sh")).unwrap();
        assert!(
            python_release.contains("PyInstaller"),
            "python release script should drive PyInstaller"
        );
        let go_release =
            std::fs::read_to_string(tmp.path().join("p3").join("build-release.sh")).unwrap();
        assert!(
            go_release.contains("go build"),
            "go release script should drive go build"
        );
    }

    #[test]
    fn toolchain_fields_parse_and_validate() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join(MANIFEST_FILE),
            "[project]\nname = \"demo\"\nlanguage = \"python\"\ntoolchain = \"python-pack\"\ntoolchain_version = \"3.12.16\"\n\n[build]\ncommand = \"python main.py\"\n",
        )
        .unwrap();
        let project = Project::open(tmp.path()).unwrap();
        assert_eq!(
            project.manifest.project.toolchain.as_deref(),
            Some("python-pack")
        );
        assert_eq!(
            project.manifest.project.toolchain_version.as_deref(),
            Some("3.12.16")
        );

        // Old manifests without toolchain fields still parse.
        let tmp2 = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp2.path().join(MANIFEST_FILE),
            "[project]\nname = \"old\"\nlanguage = \"auto\"\n",
        )
        .unwrap();
        let project = Project::open(tmp2.path()).unwrap();
        assert!(project.manifest.project.toolchain.is_none());

        // Version pin without toolchain is rejected.
        let tmp3 = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp3.path().join(MANIFEST_FILE),
            "[project]\nname = \"bad\"\nlanguage = \"auto\"\ntoolchain_version = \"1.0\"\n",
        )
        .unwrap();
        assert!(matches!(
            Project::open(tmp3.path()),
            Err(ProjectError::InvalidManifest { .. })
        ));
    }

    #[test]
    fn set_toolchain_persists_and_clears() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("demo");
        let mut project = create_project(&root, "demo", Language::Python).unwrap();
        project
            .set_toolchain(Some("python-pack".into()), Some("3.12.16".into()))
            .unwrap();
        let reopened = Project::open(&root).unwrap();
        assert_eq!(
            reopened.manifest.project.toolchain.as_deref(),
            Some("python-pack")
        );
        assert_eq!(
            reopened.manifest.project.toolchain_version.as_deref(),
            Some("3.12.16")
        );
        let mut project = reopened;
        project.set_toolchain(None, None).unwrap();
        let cleared = Project::open(&root).unwrap();
        assert!(cleared.manifest.project.toolchain.is_none());
        assert!(cleared.manifest.project.toolchain_version.is_none());
        // Neither field appears in the file when unset.
        let text = std::fs::read_to_string(root.join(MANIFEST_FILE)).unwrap();
        assert!(!text.contains("toolchain"));
    }

    #[test]
    fn name_validation() {
        assert!(validate_name("good-name").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("..").is_err());
    }
}

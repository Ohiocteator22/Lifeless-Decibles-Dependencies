//! Project file explorer (flat, cached listing).

use std::path::{Path, PathBuf};

use eframe::egui;
use walkdir::WalkDir;

/// Directories never listed (noise and build outputs).
const SKIP_DIRS: &[&str] = &[
    ".git",
    ".decibles",
    ".hg",
    ".svn",
    "node_modules",
    "__pycache__",
    "target",
    "dist",
    "build",
    "venv",
    ".venv",
    "site-packages",
];

/// One row in the explorer listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplorerEntry {
    /// Path relative to the project root (slash-separated).
    pub rel: String,
    pub is_dir: bool,
    /// Indentation depth (0 = root level).
    pub depth: usize,
}

impl ExplorerEntry {
    /// Display name (last path component, with a folder marker for dirs).
    fn display_name(&self) -> String {
        let base = self.rel.rsplit('/').next().unwrap_or(&self.rel).to_string();
        if self.is_dir {
            format!("▸ {base}")
        } else {
            base
        }
    }
}

/// Cached, flat project listing. Clicking a file returns its absolute path
/// to the caller (the App opens it in the editor).
#[derive(Debug, Default)]
pub struct FileExplorer {
    root: Option<PathBuf>,
    entries: Vec<ExplorerEntry>,
}

impl FileExplorer {
    /// Point the explorer at a new root and scan it.
    pub fn set_root(&mut self, root: &Path) {
        self.root = Some(root.to_path_buf());
        self.refresh();
    }

    /// Rescan the project directory.
    pub fn refresh(&mut self) {
        let Some(root) = &self.root else { return };
        let mut entries = Vec::new();
        let walker = WalkDir::new(root)
            .max_depth(8)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                entry.depth() == 0 || !SKIP_DIRS.contains(&name.as_str())
            });
        for entry in walker.filter_map(Result::ok) {
            if entry.depth() == 0 {
                continue;
            }
            let Ok(rel_path) = entry.path().strip_prefix(root) else {
                continue;
            };
            entries.push(ExplorerEntry {
                rel: rel_path.to_string_lossy().replace('\\', "/"),
                is_dir: entry.file_type().is_dir(),
                depth: entry.depth() - 1,
            });
        }
        entries.sort_by(|a, b| {
            a.is_dir
                .cmp(&b.is_dir)
                .reverse()
                .then_with(|| a.rel.cmp(&b.rel))
        });
        self.entries = entries;
    }

    /// Number of listed entries (diagnostics/tests).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when nothing is listed (diagnostics/tests).
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The listed entries in display order (diagnostics/tests).
    pub fn entries(&self) -> &[ExplorerEntry] {
        &self.entries
    }

    /// Render the panel; returns the absolute path of a clicked file.
    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        ui.horizontal(|ui| {
            ui.strong("Explorer");
            if ui.small_button("refresh").clicked() {
                self.refresh();
            }
        });
        let Some(root) = self.root.clone() else {
            ui.weak("No project open.");
            return None;
        };
        ui.separator();

        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt("explorer_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let row_height = ui.text_style_height(&egui::TextStyle::Body);
                for entry in &self.entries {
                    let name = entry.display_name();
                    let tooltip = entry.rel.clone();
                    let row = ui
                        .horizontal(|ui| {
                            ui.add_space(12.0 * entry.depth as f32);
                            ui.add_sized(
                                [ui.available_width(), row_height],
                                egui::SelectableLabel::new(false, name),
                            )
                            .on_hover_text(tooltip)
                        })
                        .inner;
                    if row.clicked() && !entry.is_dir {
                        clicked = Some(root.join(&entry.rel));
                    }
                }
            });
        clicked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_lists_files_and_skips_noise() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("src/main.py"), "print(1)\n").unwrap();
        std::fs::create_dir_all(tmp.path().join(".git")).unwrap();
        std::fs::write(tmp.path().join(".git/config"), "x").unwrap();

        let mut explorer = FileExplorer::default();
        explorer.set_root(tmp.path());
        assert!(explorer.len() >= 2, "src dir and main.py must be listed");
        let listed: Vec<&str> = explorer.entries().iter().map(|e| e.rel.as_str()).collect();
        assert!(listed.contains(&"src/main.py"));
        assert!(
            !listed.iter().any(|p| p.contains(".git")),
            "skipped dirs stay hidden"
        );
    }

    #[test]
    fn display_name_for_nested_files() {
        let entry = ExplorerEntry {
            rel: "lib/data/x.bin".into(),
            is_dir: false,
            depth: 2,
        };
        assert_eq!(entry.display_name(), "x.bin");
        let dir = ExplorerEntry {
            rel: "lib/data".into(),
            is_dir: true,
            depth: 1,
        };
        assert_eq!(dir.display_name(), "▸ data");
    }
}

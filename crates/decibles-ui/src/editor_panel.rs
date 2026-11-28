//! Open files, tabs, and the syntax-highlighted editing surface.

use std::path::{Path, PathBuf};

use decibles_editor::egui_bridge::code_layout_job;
use decibles_editor::DefaultHighlightEngine;
use eframe::egui;

/// Single-file read limit; larger files open with a notice instead of
/// pulling megabytes into the frame loop.
const MAX_OPEN_FILE_BYTES: u64 = 5 * 1024 * 1024;

/// One open document.
#[derive(Debug, Clone)]
pub struct EditorTab {
    pub path: PathBuf,
    pub text: String,
    pub dirty: bool,
}

impl EditorTab {
    fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

/// The editor surface: tab bar + highlighted `TextEdit`.
pub struct EditorPanel {
    pub tabs: Vec<EditorTab>,
    pub active: Option<usize>,
    engine: DefaultHighlightEngine,
    notice: Option<String>,
}

impl Default for EditorPanel {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            engine: DefaultHighlightEngine::new(),
            notice: None,
        }
    }
}

impl EditorPanel {
    /// Open a file (focuses the existing tab when already open).
    pub fn open_file(&mut self, path: &Path) {
        if let Some(index) = self.tabs.iter().position(|t| t.path == path) {
            self.active = Some(index);
            return;
        }
        match std::fs::metadata(path) {
            Ok(meta) if meta.len() > MAX_OPEN_FILE_BYTES => {
                self.notice = Some(format!(
                    "`{}` is larger than {} MiB and cannot be opened in the editor.",
                    path.display(),
                    MAX_OPEN_FILE_BYTES / (1024 * 1024)
                ));
                return;
            }
            Err(err) => {
                self.notice = Some(format!("could not open `{}`: {err}", path.display()));
                return;
            }
            Ok(_) => {}
        }
        match std::fs::read_to_string(path) {
            Ok(text) => {
                self.tabs.push(EditorTab {
                    path: path.to_path_buf(),
                    text,
                    dirty: false,
                });
                self.active = Some(self.tabs.len() - 1);
            }
            Err(err) => {
                self.notice = Some(format!("could not read `{}`: {err}", path.display()));
            }
        }
    }

    /// Save the active tab. Returns a user-facing message on failure.
    pub fn save_active(&mut self) -> Option<String> {
        let index = self.active?;
        let tab = &self.tabs[index];
        match std::fs::write(&tab.path, &tab.text) {
            Ok(()) => {
                self.tabs[index].dirty = false;
                None
            }
            Err(err) => Some(format!("could not save `{}`: {err}", tab.path.display())),
        }
    }

    /// Save every dirty tab; returns the first failure message, if any.
    pub fn save_all(&mut self) -> Option<String> {
        let mut first_error = None;
        for index in 0..self.tabs.len() {
            if !self.tabs[index].dirty {
                continue;
            }
            let tab = &self.tabs[index];
            if let Err(err) = std::fs::write(&tab.path, &tab.text) {
                first_error.get_or_insert_with(|| {
                    format!("could not save `{}`: {err}", tab.path.display())
                });
            } else {
                self.tabs[index].dirty = false;
            }
        }
        first_error
    }

    /// Close a tab (confirmation for unsaved changes is handled by the caller
    /// through the return value: `Some(message)` when the tab was dirty).
    pub fn close_tab(&mut self, index: usize) -> Option<String> {
        if self.tabs.get(index).map(|t| t.dirty) == Some(true) {
            return Some(format!(
                "`{}` has unsaved changes.",
                self.tabs[index].name()
            ));
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.active = None;
        } else if self.active.map(|a| a >= self.tabs.len()) == Some(true) {
            self.active = Some(self.tabs.len() - 1);
        }
        None
    }

    /// Drop the active tab unconditionally (used after the user confirms).
    pub fn force_close(&mut self, index: usize) {
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.active = None;
        } else if self.active.map(|a| a >= self.tabs.len()) == Some(true) {
            self.active = Some(self.tabs.len() - 1);
        }
    }

    /// Take a pending user-facing notice.
    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    /// Render the editor surface.
    pub fn show(&mut self, ui: &mut egui::Ui, show_line_numbers: bool) {
        egui::ScrollArea::horizontal()
            .id_salt("editor_tab_bar")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for index in 0..self.tabs.len() {
                        let is_active = self.active == Some(index);
                        let name = self.tabs[index].name();
                        let label = if self.tabs[index].dirty {
                            format!("{name} •")
                        } else {
                            name.clone()
                        };
                        if ui.selectable_label(is_active, label).clicked() {
                            self.active = Some(index);
                        }
                        if ui.small_button("x").clicked() {
                            // Dirty close is surfaced as a notice by the App.
                            if self.close_tab(index).is_some() {
                                self.force_close(index);
                            }
                        }
                    }
                });
            });
        ui.separator();

        let Some(index) = self.active else {
            ui.centered_and_justified(|ui| {
                ui.weak("Open a file from the explorer to start editing.");
            });
            return;
        };

        // Disjoint borrows: the tab text (mut) and the highlight engine (ref).
        let mono_size = ui
            .style()
            .text_styles
            .get(&egui::TextStyle::Monospace)
            .map(|f| f.size)
            .unwrap_or(13.0);
        let file_name = self.tabs[index].name();
        let engine = &self.engine;
        let tab = &mut self.tabs[index];

        let mut layouter = move |ui: &egui::Ui, text: &str, _wrap_width: f32| {
            let mut job = code_layout_job(text, &file_name, engine, mono_size);
            // Code keeps horizontal scrolling instead of wrapping.
            job.wrap.max_width = f32::INFINITY;
            ui.painter().layout_job(job)
        };

        egui::ScrollArea::vertical()
            .id_salt("editor_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let output = egui::TextEdit::multiline(&mut tab.text)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(ui.available_width())
                    .layouter(&mut layouter)
                    .show(ui);
                if output.response.changed() {
                    tab.dirty = true;
                }
            });

        if show_line_numbers {
            // Line numbers are rendered inside the highlighter pipeline in a
            // later iteration; the flag is honored for gutter toggling then.
            // Kept in the config now so the schema is stable.
        }
    }

    /// True when the active tab has unsaved changes.
    pub fn has_unsaved_changes(&self) -> bool {
        self.active.map(|i| self.tabs[i].dirty).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_focuses_existing_tab() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.txt");
        std::fs::write(&path, "hello").unwrap();

        let mut panel = EditorPanel::default();
        panel.open_file(&path);
        panel.open_file(&path);
        assert_eq!(panel.tabs.len(), 1);
        assert_eq!(panel.active, Some(0));
    }

    #[test]
    fn save_clears_dirty_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.txt");
        std::fs::write(&path, "v1").unwrap();

        let mut panel = EditorPanel::default();
        panel.open_file(&path);
        panel.tabs[0].text = "v2".into();
        panel.tabs[0].dirty = true;
        assert!(panel.save_active().is_none());
        assert!(!panel.tabs[0].dirty);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "v2");
    }

    #[test]
    fn oversize_files_are_refused_with_notice() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("big.bin");
        std::fs::write(&path, vec![b'x'; MAX_OPEN_FILE_BYTES as usize + 1]).unwrap();

        let mut panel = EditorPanel::default();
        panel.open_file(&path);
        assert!(panel.tabs.is_empty());
        assert!(panel.take_notice().is_some());
    }

    #[test]
    fn close_returns_dirty_warning() {
        let mut panel = EditorPanel::default();
        panel.tabs.push(EditorTab {
            path: PathBuf::from("x.rs"),
            text: String::new(),
            dirty: true,
        });
        panel.active = Some(0);
        assert!(panel.close_tab(0).is_some());
        panel.force_close(0);
        assert!(panel.tabs.is_empty());
    }
}

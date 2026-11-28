//! decibles-editor — the code editor engine.
//!
//! # Design contract (docs/ARCHITECTURE.md §7)
//!
//! The editor is the largest sub-project inside the IDE, so it is isolated
//! behind traits that a better backend can replace without touching the UI:
//!
//! * [`HighlightEngine`] — text + file extension → highlighted ranges.
//!   v1 implements this with `syntect` (pure-Rust `fancy-regex` backend).
//!   v2 candidates: tree-sitter grammars, LSP-driven semantic highlighting.
//! * The [`egui_bridge`] module turns highlight output into an
//!   `egui::text::LayoutJob` for the `TextEdit` layouter callback.
//! * Files above [`HIGHLIGHT_TEXT_LIMIT`] are shown unhighlighted so a huge
//!   paste never freezes the frame loop.

use std::collections::BTreeSet;

use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use thiserror::Error;

/// Files larger than this are rendered without highlighting (bytes).
pub const HIGHLIGHT_TEXT_LIMIT: usize = 200_000;

/// Errors raised by editor engine operations.
#[derive(Debug, Error)]
pub enum EditorError {
    #[error("theme `{0}` is not available")]
    UnknownTheme(String),

    #[error("syntax engine error: {0}")]
    Syntax(String),
}

/// A highlighted text range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightedRange {
    /// Byte offset of the range start.
    pub start: usize,
    /// Byte offset of the range end.
    pub end: usize,
    /// RGB foreground color.
    pub color: [u8; 3],
}

/// Interface for syntax highlighting backends.
pub trait HighlightEngine: Send + Sync {
    /// Highlight `text` (interpreted as `file_extension` source code).
    /// Returns ranges covering the text contiguously.
    fn highlight(
        &self,
        text: &str,
        file_extension: &str,
    ) -> Result<Vec<HighlightedRange>, EditorError>;

    /// Names of the available color themes.
    fn themes(&self) -> Vec<String>;
}

/// The syntect-backed engine (v1 default).
pub struct DefaultHighlightEngine {
    syntax_set: SyntaxSet,
    theme_set: ThemeSet,
    /// Theme used by the UI when none is configured.
    pub default_theme: String,
}

impl DefaultHighlightEngine {
    /// Theme shipped as the v1 default (present in syntect's theme pack).
    pub const DEFAULT_THEME: &'static str = "base16-ocean.dark";

    /// Build the engine, loading syntect's bundled syntax and theme sets.
    pub fn new() -> Self {
        Self {
            syntax_set: SyntaxSet::load_defaults_newlines(),
            theme_set: ThemeSet::load_defaults(),
            default_theme: Self::DEFAULT_THEME.to_string(),
        }
    }

    fn theme(&self, name: &str) -> Result<&Theme, EditorError> {
        self.theme_set
            .themes
            .get(name)
            .ok_or_else(|| EditorError::UnknownTheme(name.to_string()))
    }

    fn syntax_for(&self, extension: &str) -> &SyntaxReference {
        self.syntax_set
            .find_syntax_by_extension(extension)
            .unwrap_or_else(|| self.syntax_set.find_syntax_plain_text())
    }
}

impl Default for DefaultHighlightEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl HighlightEngine for DefaultHighlightEngine {
    fn highlight(
        &self,
        text: &str,
        file_extension: &str,
    ) -> Result<Vec<HighlightedRange>, EditorError> {
        if text.len() > HIGHLIGHT_TEXT_LIMIT {
            return Ok(vec![HighlightedRange {
                start: 0,
                end: text.len(),
                color: [220, 220, 220],
            }]);
        }
        let theme = self.theme(&self.default_theme)?;
        let syntax = self.syntax_for(file_extension);
        let mut highlighter = syntect::easy::HighlightLines::new(syntax, theme);

        let mut ranges = Vec::new();
        let mut offset = 0usize;
        for line in text.split_inclusive('\n') {
            let styled = highlighter
                .highlight_line(line, &self.syntax_set)
                .map_err(|e| EditorError::Syntax(e.to_string()))?;
            for (style, segment) in styled {
                let start = offset;
                offset += segment.len();
                ranges.push(HighlightedRange {
                    start,
                    end: offset,
                    color: [style.foreground.r, style.foreground.g, style.foreground.b],
                });
            }
        }
        Ok(ranges)
    }

    fn themes(&self) -> Vec<String> {
        self.theme_set
            .themes
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

/// Map a file name to its extension, lowercased.
pub fn extension_of(file_name: &str) -> String {
    std::path::Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub mod egui_bridge {
    //! Turn highlight output into egui layout jobs.

    use egui::text::{LayoutJob, TextFormat};
    use egui::{Color32, FontId};

    use crate::{extension_of, HighlightEngine, HIGHLIGHT_TEXT_LIMIT};

    /// Build a monospace `LayoutJob` for `text`, highlighted when the engine
    /// supports its extension. Falls back to plain text on any engine error
    /// or oversized input — rendering must never fail because of highlighter.
    /// `font_size` should be the UI's monospace style size.
    pub fn code_layout_job(
        text: &str,
        file_name: &str,
        engine: &dyn HighlightEngine,
        font_size: f32,
    ) -> LayoutJob {
        let extension = extension_of(file_name);
        let ranges = if text.len() > HIGHLIGHT_TEXT_LIMIT {
            engine
                .highlight(&text[..HIGHLIGHT_TEXT_LIMIT], &extension)
                .ok()
                .map(|mut r| {
                    r.push(crate::HighlightedRange {
                        start: HIGHLIGHT_TEXT_LIMIT,
                        end: text.len(),
                        color: [220, 220, 220],
                    });
                    r
                })
        } else {
            engine.highlight(text, &extension).ok()
        };

        let mut job = LayoutJob::default();
        match ranges {
            Some(ranges) if ranges_cover(ranges.as_slice(), text) => {
                for range in ranges {
                    let segment = &text[range.start..range.end];
                    job.append(
                        segment,
                        0.0,
                        TextFormat::simple(
                            FontId::monospace(font_size),
                            Color32::from_rgb(range.color[0], range.color[1], range.color[2]),
                        ),
                    );
                }
            }
            _ => {
                // Plain fallback: one unstyled segment.
                job.append(
                    text,
                    0.0,
                    TextFormat::simple(
                        FontId::monospace(font_size),
                        Color32::from_rgb(220, 220, 220),
                    ),
                );
            }
        }
        job
    }

    fn ranges_cover(ranges: &[crate::HighlightedRange], text: &str) -> bool {
        let mut cursor = 0usize;
        for range in ranges {
            if range.start != cursor || range.end > text.len() || range.start > range.end {
                return false;
            }
            cursor = range.end;
        }
        cursor == text.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::egui_bridge::code_layout_job;

    #[test]
    fn highlights_rust_and_covers_text() {
        let engine = DefaultHighlightEngine::new();
        let source =
            "fn main() {\n    let greeting = \"hello\";\n    println!(\"{greeting}\");\n}\n";
        let ranges = engine.highlight(source, "rs").unwrap();
        assert!(!ranges.is_empty());
        assert_eq!(ranges.last().unwrap().end, source.len());
        assert!(ranges.iter().any(|r| r.color != [255, 255, 255]));
    }

    #[test]
    fn unknown_extension_falls_back_to_plain_text() {
        let engine = DefaultHighlightEngine::new();
        let ranges = engine
            .highlight("just text\n", "definitely-not-an-extension")
            .unwrap();
        assert_eq!(ranges.last().unwrap().end, 10);
    }

    #[test]
    fn unknown_theme_is_an_error() {
        let engine = DefaultHighlightEngine::new();
        let mut broken = DefaultHighlightEngine::new();
        broken.default_theme = "no-such-theme".into();
        let _ = engine; // proves construction works
        assert!(matches!(
            broken.highlight("x", "rs"),
            Err(EditorError::UnknownTheme(_))
        ));
    }

    #[test]
    fn themes_include_default() {
        let engine = DefaultHighlightEngine::new();
        assert!(engine
            .themes()
            .iter()
            .any(|t| t == DefaultHighlightEngine::DEFAULT_THEME));
    }

    #[test]
    fn oversized_text_is_rendered_unhighlighted() {
        let engine = DefaultHighlightEngine::new();
        let big = "fn main() {}\n".repeat(HIGHLIGHT_TEXT_LIMIT / 12 + 10);
        let ranges = engine.highlight(&big, "rs").unwrap();
        assert_eq!(ranges.len(), 1, "oversized text collapses to one range");
    }

    #[test]
    fn layout_job_covers_text() {
        let engine = DefaultHighlightEngine::new();
        let source = "print('hello')\n";
        let job = code_layout_job(source, "main.py", &engine, 13.0);
        assert_eq!(job.text.len(), source.len());
    }

    #[test]
    fn extension_mapping() {
        assert_eq!(extension_of("main.rs"), "rs");
        assert_eq!(extension_of("MAIN.PY"), "py");
        assert_eq!(extension_of("Makefile"), "");
    }
}

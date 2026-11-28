//! decibles-ui — the Decibles application shell.
//!
//! This crate owns everything on screen: menus, panels, tabs, the terminal
//! panel and the build output view. It depends on the platform crates
//! (core, project, terminal, runtime, editor, env) and contains no
//! language-specific logic — the "platform, not integrations" rule made
//! physical. Panel modules:
//!
//! * [`file_explorer`] — project tree (flat listing, cached walkdir scan)
//! * [`editor_panel`] — open files, tabs, syntax-highlighted editing
//! * [`terminal_panel`] — PTY-backed terminal panel with input line
//! * [`build_panel`] — build execution, live output, cancellation, history
//! * [`dialogs`] — new-project wizard, directory picker, about window

pub mod app;
pub mod build_panel;
pub mod dialogs;
pub mod editor_panel;
pub mod file_explorer;
pub mod terminal_panel;
pub mod toolchain_browser;

pub use app::run;

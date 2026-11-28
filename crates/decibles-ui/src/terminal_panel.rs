//! PTY-backed terminal panel with an input line.

use std::path::PathBuf;

use decibles_terminal::{SessionConfig, TerminalSession};
use eframe::egui;

/// Output kept before trimming (display buffer, bytes).
const OUTPUT_TRIM_BYTES: usize = 512 * 1024;

/// User actions collected during layout, applied after drawing.
enum Action {
    Spawn,
    Interrupt,
    Kill,
    Send(String),
    Clear,
}

/// One terminal session plus its display state.
pub struct TerminalPanel {
    session: Option<TerminalSession>,
    /// Accumulated, drained output (display text).
    output: String,
    /// Current input line.
    input: String,
    /// Session label shown in the panel header.
    label: String,
    /// Error/notice to surface to the app this frame.
    pending: Option<String>,
}

impl Default for TerminalPanel {
    fn default() -> Self {
        Self {
            session: None,
            output: String::new(),
            input: String::new(),
            label: "terminal".to_string(),
            pending: None,
        }
    }
}

impl TerminalPanel {
    /// Spawn a fresh session (replacing any existing one).
    pub fn spawn(&mut self, config: SessionConfig) -> Option<String> {
        match TerminalSession::spawn(config) {
            Ok(session) => {
                if self.session.is_some() {
                    self.output.push_str("\u{2500} previous session closed\n");
                }
                self.session = Some(session);
                self.output.push_str("\u{2500} session started\n");
                None
            }
            Err(err) => Some(format!("could not start the terminal: {err}")),
        }
    }

    /// Drain the session buffer into the display text (call once per frame).
    pub fn pump(&mut self) {
        if let Some(session) = &self.session {
            for line in session.drain() {
                self.output.push_str(&line);
                self.output.push('\n');
            }
        }
        if self.output.len() > OUTPUT_TRIM_BYTES {
            self.output = trim_from_middle(&self.output, OUTPUT_TRIM_BYTES);
        }
    }

    /// Whether the shell process is alive.
    pub fn is_alive(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.is_alive())
    }

    /// Whether a session exists at all.
    pub fn has_session(&self) -> bool {
        self.session.is_some()
    }

    /// Kill the current session.
    pub fn kill(&mut self) -> Option<String> {
        match &self.session {
            Some(session) => session.kill().err().map(|e| e.to_string()),
            None => None,
        }
    }

    /// Clear the display text.
    pub fn clear(&mut self) {
        self.output.clear();
    }

    /// Render the panel; returns an error/notice for the app's toast area.
    pub fn show(&mut self, ui: &mut egui::Ui, spawn_params: &SpawnParams) -> Option<String> {
        let mut action = None;

        // Header row: state + controls.
        ui.horizontal(|ui| {
            let state = if self.is_alive() {
                "running"
            } else if self.has_session() {
                "exited"
            } else {
                "not started"
            };
            ui.weak(&self.label);
            ui.label(state);
            if ui.small_button("new terminal").clicked() {
                action = Some(Action::Spawn);
            }
            if ui.small_button("interrupt").clicked() {
                action = Some(Action::Interrupt);
            }
            if ui.small_button("kill").clicked() {
                action = Some(Action::Kill);
            }
            if ui.small_button("clear").clicked() {
                action = Some(Action::Clear);
            }
        });
        ui.separator();

        // Output (read-only).
        egui::ScrollArea::vertical()
            .id_salt("terminal_scroll")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                let mut display = self.output.clone();
                egui::TextEdit::multiline(&mut display)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(ui.available_width())
                    .interactive(false)
                    .show(ui);
            });

        // Input line.
        ui.horizontal(|ui| {
            let send = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .desired_width(ui.available_width() - 90.0)
                    .hint_text("$ command")
                    .font(egui::TextStyle::Monospace),
            );
            let mut send_now = ui.small_button("send").clicked();
            send_now |= send.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if send_now {
                let command = std::mem::take(&mut self.input);
                action = Some(Action::Send(command));
            }
            if send.clicked() || send_now {
                send.request_focus();
            }
        });

        // Apply actions outside the layout closures (no double borrows).
        match action {
            Some(Action::Spawn) => {
                let config = SessionConfig {
                    cwd: spawn_params.cwd.clone(),
                    env: (spawn_params.env_factory)(),
                    shell: spawn_params.shell.clone(),
                    args: Vec::new(),
                    max_buffer_lines: spawn_params.max_buffer_lines,
                };
                self.pending = self.spawn(config);
            }
            Some(Action::Interrupt) => {
                if let Some(session) = &self.session {
                    if let Err(err) = session.interrupt() {
                        self.pending = Some(format!("could not interrupt: {err}"));
                    }
                }
            }
            Some(Action::Kill) => {
                self.pending = self.kill();
            }
            Some(Action::Send(command)) => {
                if !self.is_alive() {
                    self.pending = Some("the terminal session is not running".into());
                } else if let Some(session) = &self.session {
                    if let Err(err) = session.write(&format!("{command}\n")) {
                        self.pending = Some(format!("could not write to the terminal: {err}"));
                    }
                }
            }
            Some(Action::Clear) => self.clear(),
            None => {}
        }

        self.pending.take()
    }
}

/// Parameters used when (re)spawning a session.
#[derive(Clone)]
pub struct SpawnParams {
    /// Working directory for the shell.
    pub cwd: PathBuf,
    /// Scoped environment factory (called at spawn time).
    pub env_factory: std::sync::Arc<dyn Fn() -> decibles_env::ScopedEnv + Send + Sync>,
    /// Shell override.
    pub shell: Option<String>,
    /// Terminal ring-buffer capacity in lines.
    pub max_buffer_lines: usize,
}

impl std::fmt::Debug for SpawnParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpawnParams")
            .field("cwd", &self.cwd)
            .field("shell", &self.shell)
            .field("max_buffer_lines", &self.max_buffer_lines)
            .finish_non_exhaustive()
    }
}

/// Keep the newest `keep_bytes` of the buffer, cutting at a char boundary
/// and the following newline.
fn trim_from_middle(buffer: &str, keep_bytes: usize) -> String {
    let cut = buffer.len().saturating_sub(keep_bytes);
    let mut cut = cut.min(buffer.len());
    while cut < buffer.len() && !buffer.is_char_boundary(cut) {
        cut += 1;
    }
    let rest = &buffer[cut..];
    let offset = rest.find('\n').map(|i| i + 1).unwrap_or(0);
    format!(
        "\u{2500} \u{2026} older output trimmed \u{2500}\n{}",
        &rest[offset..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pump_accumulates_and_trims() {
        let mut panel = TerminalPanel::default();
        let huge = "x".repeat(OUTPUT_TRIM_BYTES + 10_000);
        panel.output = huge;
        panel.pump(); // no session: still applies trim
        assert!(panel.output.len() <= OUTPUT_TRIM_BYTES + 200);
        assert!(panel.output.contains("older output trimmed"));
    }

    #[test]
    fn trim_cuts_on_char_boundary() {
        let buffer = "héllo ".repeat(50_000); // multi-byte content
        let trimmed = trim_from_middle(&buffer, 1_000);
        assert!(trimmed.len() <= 2_100);
        assert!(trimmed.contains("older output trimmed"));
    }

    #[cfg(unix)]
    #[test]
    fn spawn_and_pump_roundtrip() {
        let mut panel = TerminalPanel::default();
        let err = panel.spawn(SessionConfig {
            cwd: PathBuf::from("."),
            env: decibles_env::ScopedEnv::default(),
            shell: Some("/bin/sh".into()),
            args: vec!["-c".into(), "echo ui-terminal-check".into()],
            max_buffer_lines: 500,
        });
        assert!(err.is_none());
        for _ in 0..100 {
            panel.pump();
            if panel.output.contains("ui-terminal-check") {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("output never contained the marker: {}", panel.output);
    }
}

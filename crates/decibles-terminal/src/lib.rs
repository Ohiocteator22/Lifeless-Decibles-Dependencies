//! decibles-terminal — the built-in terminal.
//!
//! # Design contract (docs/ARCHITECTURE.md §4)
//!
//! v1 scope (deliberately honest about terminal complexity):
//!
//! * A PTY is allocated per session via `portable-pty` (ConPTY on Windows,
//!   openpty elsewhere); a reader thread streams output into a bounded ring
//!   buffer, normalizing `\r\n` for display.
//! * The program name is resolved by the shell; the session receives the
//!   scoped environment from `decibles-env` plus a `TERM` default.
//! * Input is forwarded to the PTY; resize is forwarded to the PTY; kill
//!   terminates the process group by PID (the child handle is owned by the
//!   exit-watcher thread).
//! * Full VT/xterm state-machine emulation (TUI apps inside the panel) is
//!   explicitly **out of scope for v1**; the [`Buffer`] abstraction is where
//!   an `alacritty_terminal`-based engine will slot in later.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize};
use thiserror::Error;
use tracing::debug;

/// Errors raised by terminal sessions.
#[derive(Debug, Error)]
pub enum TerminalError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("pty error: {0}")]
    Pty(#[from] anyhow::Error),

    #[error("session has already exited")]
    SessionDead,

    #[error("failed to resolve a shell: {0}")]
    NoShell(String),
}

/// Parameters for a new terminal session.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Working directory (usually the project root).
    pub cwd: PathBuf,
    /// Explicit child environment (`decibles-env::ScopedEnv`).
    pub env: decibles_env::ScopedEnv,
    /// Shell override; platform default when `None`.
    pub shell: Option<String>,
    /// Shell arguments; empty spawns an interactive shell.
    pub args: Vec<String>,
    /// Ring-buffer capacity in lines.
    pub max_buffer_lines: usize,
}

/// Resolve the platform default shell.
/// Windows: PowerShell; Unix: `$SHELL` when set, otherwise `/bin/sh`.
pub fn default_shell() -> String {
    if cfg!(windows) {
        "powershell.exe".to_string()
    } else {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".to_string())
    }
}

/// The platform PTY system (ConPTY on Windows, openpty elsewhere). Exposed
/// so tests and future terminal engines share one allocation point.
pub fn pty_system() -> Box<dyn portable_pty::PtySystem + Send> {
    portable_pty::native_pty_system()
}

/// Bounded line buffer with incremental drain support.
#[derive(Debug)]
struct Buffer {
    lines: VecDeque<String>,
    max: usize,
    /// Lines already drained by the UI.
    cursor: usize,
    /// Partial line waiting for its newline.
    pending: String,
    /// Bytes of an incomplete UTF-8 sequence.
    raw: Vec<u8>,
}

impl Buffer {
    fn new(max: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            max: max.max(1),
            cursor: 0,
            pending: String::new(),
            raw: Vec::new(),
        }
    }

    /// Feed raw PTY bytes; decodes incrementally so a chunk boundary inside a
    /// multi-byte character does not corrupt output.
    fn feed(&mut self, chunk: &[u8]) {
        self.raw.extend_from_slice(chunk);
        loop {
            if self.raw.is_empty() {
                break;
            }
            match std::str::from_utf8(&self.raw) {
                Ok(_) => {
                    let text = String::from_utf8_lossy(&self.raw).into_owned();
                    self.raw.clear();
                    self.push_text(&text);
                }
                Err(err) => {
                    let valid = err.valid_up_to();
                    if valid > 0 {
                        let text = String::from_utf8_lossy(&self.raw[..valid]).into_owned();
                        self.raw.drain(..valid);
                        self.push_text(&text);
                    }
                    match err.error_len() {
                        Some(bad) => {
                            // Invalid sequence: drop it (documented v1 limit).
                            debug!("terminal: dropped {} invalid bytes", bad);
                            self.raw.drain(..bad);
                        }
                        None => {
                            // Incomplete sequence: wait for more bytes, but
                            // never hold more than 3 (longest UTF-8 seq).
                            if self.raw.len() > 3 {
                                let keep = self.raw.split_off(self.raw.len() - 3);
                                self.raw = keep;
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Push decoded text: normalize carriage returns and split on newlines.
    fn push_text(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let combined = format!("{}{normalized}", self.pending);
        let mut lines = combined.split('\n');
        let last = lines.next_back().unwrap_or_default();
        for line in lines {
            self.push_line(line.to_string());
        }
        self.pending = last.to_string();
    }

    fn push_line(&mut self, line: String) {
        if self.lines.len() >= self.max {
            self.lines.pop_front();
            self.cursor = self.cursor.saturating_sub(1);
        }
        self.lines.push_back(line);
    }

    /// System-generated status line (session start/exit markers).
    fn push_system(&mut self, text: &str) {
        self.push_line(format!("\u{2500} {text}"));
    }

    /// Return lines produced since the previous drain.
    fn drain(&mut self) -> Vec<String> {
        let new_lines: Vec<String> = self.lines.iter().skip(self.cursor).cloned().collect();
        self.cursor = self.lines.len();
        new_lines
    }
}

/// A live terminal session.
pub struct TerminalSession {
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    buffer: Arc<Mutex<Buffer>>,
    alive: Arc<AtomicBool>,
    pid: Option<u32>,
}

impl TerminalSession {
    /// Spawn a shell in a new PTY.
    pub fn spawn(config: SessionConfig) -> Result<Self, TerminalError> {
        let pty = pty_system();
        let pair = pty.openpty(PtySize {
            rows: 30,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let shell = config.shell.clone().unwrap_or_else(default_shell);
        if shell.is_empty() {
            return Err(TerminalError::NoShell("empty shell override".into()));
        }

        let mut cmd = CommandBuilder::new(&shell);
        cmd.args(&config.args);
        cmd.cwd(&config.cwd);
        cmd.env_clear();
        for (key, value) in config.env.iter() {
            cmd.env(key, value);
        }
        // Terminals need TERM even in `from_clean` environments.
        if config.env.get("TERM").is_none() {
            cmd.env("TERM", "xterm-256color");
        }

        let mut child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave); // EOF flows to the reader when the child exits

        let pid = child.process_id();
        let reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        let buffer = Arc::new(Mutex::new(Buffer::new(config.max_buffer_lines)));
        let alive = Arc::new(AtomicBool::new(true));
        buffer.lock().unwrap().push_system(&format!(
            "session started ({shell}{})",
            if config.args.is_empty() {
                String::new()
            } else {
                format!(" {}", config.args.join(" "))
            }
        ));

        // Reader thread: PTY → buffer.
        {
            let buffer = Arc::clone(&buffer);
            std::thread::Builder::new()
                .name("decibles-term-reader".into())
                .spawn(move || {
                    let mut reader = reader;
                    let mut chunk = [0u8; 8192];
                    loop {
                        match reader.read(&mut chunk) {
                            Ok(0) => break,
                            Ok(n) => buffer.lock().unwrap().feed(&chunk[..n]),
                            Err(_) => break, // EIO once the child is gone
                        }
                    }
                })?;
        }

        // Watcher thread: mark the session dead when the child exits.
        {
            let buffer = Arc::clone(&buffer);
            let alive = Arc::clone(&alive);
            std::thread::Builder::new()
                .name("decibles-term-watch".into())
                .spawn(move || {
                    let _status = Child::wait(&mut *child);
                    alive.store(false, Ordering::SeqCst);
                    buffer.lock().unwrap().push_system("session exited");
                })?;
        }

        Ok(Self {
            master: Arc::new(Mutex::new(pair.master)),
            writer: Arc::new(Mutex::new(writer)),
            buffer,
            alive,
            pid,
        })
    }

    /// Whether the shell process is still running.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Send text (a command line including its newline) to the shell.
    pub fn write(&self, text: &str) -> Result<(), TerminalError> {
        let mut writer = self.writer.lock().unwrap();
        writer.write_all(text.as_bytes())?;
        writer.flush()?;
        Ok(())
    }

    /// Send an interrupt (Ctrl+C) to the foreground process.
    pub fn interrupt(&self) -> Result<(), TerminalError> {
        self.write("\u{3}")
    }

    /// Resize the PTY.
    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), TerminalError> {
        let master = self.master.lock().unwrap();
        master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        Ok(())
    }

    /// Kill the shell process (and its children where possible).
    pub fn kill(&self) -> Result<(), TerminalError> {
        let Some(pid) = self.pid else {
            return Err(TerminalError::SessionDead);
        };
        let status = if cfg!(windows) {
            std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/F", "/T"])
                .status()
        } else {
            std::process::Command::new("kill")
                .args(["-9", &pid.to_string()])
                .status()
        };
        status.map_err(TerminalError::Io)?;
        Ok(())
    }

    /// Lines produced since the previous call (UI drains every frame).
    pub fn drain(&self) -> Vec<String> {
        self.buffer.lock().unwrap().drain()
    }
}

/// Poll `session.drain()` until `needle` appears (test helper semantics).
#[cfg(test)]
fn wait_for(session: &TerminalSession, needle: &str, timeout: std::time::Duration) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < timeout {
        if session.drain().iter().any(|line| line.contains(needle)) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn default_shell_resolves() {
        let shell = default_shell();
        assert!(!shell.is_empty());
    }

    #[test]
    fn pty_system_is_available() {
        let _pty = pty_system();
    }

    #[test]
    fn buffer_normalizes_and_bounds() {
        let mut buffer = Buffer::new(3);
        buffer.feed(b"line1\r\nline2\rline3\npartial");
        buffer.push_line("extra".into()); // force eviction
        let drained = buffer.drain();
        assert!(drained.iter().any(|l| l == "line2"), "got {drained:?}");
        assert!(buffer.lines.len() <= 4);
    }

    #[test]
    fn buffer_handles_split_multibyte() {
        let mut buffer = Buffer::new(100);
        // "héllo" — é is two bytes; split across feeds.
        buffer.feed(b"h\xc3");
        buffer.feed(b"\xa9llo\n");
        assert!(buffer.drain().iter().any(|l| l.contains("héllo")));
    }

    #[cfg(unix)]
    #[test]
    fn session_runs_a_command_and_exits() {
        let config = SessionConfig {
            cwd: PathBuf::from("."),
            env: decibles_env::ScopedEnv::default(),
            shell: Some("/bin/sh".into()),
            args: vec!["-c".into(), "echo decibles-pty-ok".into()],
            max_buffer_lines: 1000,
        };
        let session = TerminalSession::spawn(config).unwrap();
        assert!(
            wait_for(&session, "decibles-pty-ok", Duration::from_secs(10)),
            "PTY output must contain the marker"
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while session.is_alive() && std::time::Instant::now() < deadline {
            let _ = session.drain();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!session.is_alive(), "sh -c must exit");
    }

    #[cfg(unix)]
    #[test]
    fn session_accepts_input_and_can_be_killed() {
        let config = SessionConfig {
            cwd: PathBuf::from("."),
            env: decibles_env::ScopedEnv::default(),
            shell: Some("/bin/sh".into()),
            args: vec![],
            max_buffer_lines: 1000,
        };
        let session = TerminalSession::spawn(config).unwrap();
        session.write("echo pty-echo-check\n").unwrap();
        assert!(
            wait_for(&session, "pty-echo-check", Duration::from_secs(10)),
            "interactive echo must round-trip through the PTY"
        );
        session.kill().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while session.is_alive() && std::time::Instant::now() < deadline {
            let _ = session.drain();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!session.is_alive(), "killed session must die");
    }

    #[cfg(windows)]
    #[test]
    fn session_runs_a_command_and_exits() {
        let config = SessionConfig {
            cwd: PathBuf::from("."),
            env: decibles_env::ScopedEnv::default(),
            shell: Some("powershell.exe".into()),
            args: vec![
                "-NoProfile".into(),
                "-Command".into(),
                "echo decibles-pty-ok".into(),
            ],
            max_buffer_lines: 1000,
        };
        let session = TerminalSession::spawn(config).unwrap();
        assert!(
            wait_for(&session, "decibles-pty-ok", Duration::from_secs(15)),
            "PTY output must contain the marker"
        );
    }
}

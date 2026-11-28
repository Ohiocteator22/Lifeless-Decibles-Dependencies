//! decibles-runtime — build-process execution.
//!
//! # Design contract (docs/ARCHITECTURE.md §4)
//!
//! * Builds run in child processes with a [`decibles_env::ScopedEnv`]; the
//!   parent never mutates its own environment.
//! * stdout and stderr are captured line-by-line and published as
//!   [`BuildEvent`]s over a channel; the UI renders them live.
//! * Cancellation is cooperative: [`CancelFlag`] terminates the process.
//! * The program name is resolved against the **scoped** `PATH`, not the
//!   parent's — `std::process::Command` resolves programs using the parent
//!   environment, which would silently pick the wrong toolchain.
//! * Every finished build appends one JSON line to the project's
//!   `.decibles/build-history.jsonl` (build history).
//! * A process-global Tokio runtime is provided for future async work
//!   (registry downloads, Phase 2/5); build execution itself uses blocking
//!   reader threads, which is the correct tool for pipe I/O.

/// WSL2 bridge — Linux builds from a Windows host (docs/SUPPORT_MATRIX.md).
pub mod wsl;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::debug;

/// Errors raised by build execution.
#[derive(Debug, Error)]
pub enum BuildError {
    #[error("program `{program}` not found in the scoped environment: {source}")]
    ProgramNotFound {
        program: String,
        #[source]
        source: std::io::Error,
    },

    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("failed to spawn `{program}`: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },

    #[error("operation cancelled")]
    Cancelled,
}

/// Which output stream a captured line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Stdout,
    Stderr,
}

/// Events published while a build runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BuildEvent {
    /// The process started.
    Started { pid: u32 },
    /// One line of output.
    Line { stream: Stream, text: String },
    /// The process exited.
    Finished { code: i32, cancelled: bool },
}

/// Fully-specified command for one build step.
#[derive(Debug, Clone)]
pub struct BuildCommand {
    /// Program to execute (resolved through the scoped `PATH`).
    pub program: String,
    /// Arguments.
    pub args: Vec<String>,
    /// Working directory (usually the project root).
    pub cwd: PathBuf,
    /// Explicit child environment.
    pub env: decibles_env::ScopedEnv,
}

impl BuildCommand {
    /// Parse a shell-style command line (`shell-words` rules) into a
    /// `BuildCommand` with the given environment.
    pub fn parse(
        line: &str,
        cwd: PathBuf,
        env: decibles_env::ScopedEnv,
    ) -> Result<Self, BuildError> {
        let parts = shell_words::split(line).map_err(|e| BuildError::Spawn {
            program: line.to_string(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidInput, e),
        })?;
        let (program, args) = parts.split_first().ok_or_else(|| BuildError::Spawn {
            program: line.to_string(),
            source: std::io::Error::new(std::io::ErrorKind::InvalidInput, "empty command"),
        })?;
        Ok(Self {
            program: program.clone(),
            args: args.to_vec(),
            cwd,
            env,
        })
    }
}

/// Cooperative cancellation shared with the UI.
#[derive(Debug, Clone, Default)]
pub struct CancelFlag(Arc<std::sync::atomic::AtomicBool>);

impl CancelFlag {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Build executor interface.
pub trait BuildRunner: Send + Sync {
    /// Run `command`, streaming events into `events`, until completion or
    /// cancellation. Returns `(exit_code, cancelled)`.
    fn run(
        &self,
        command: &BuildCommand,
        events: Sender<BuildEvent>,
        cancel: CancelFlag,
    ) -> Result<(i32, bool), BuildError>;
}

/// The default runner: scoped resolution, pipe capture, cooperative cancel.
#[derive(Debug, Default)]
pub struct DefaultRunner;

impl BuildRunner for DefaultRunner {
    fn run(
        &self,
        command: &BuildCommand,
        events: Sender<BuildEvent>,
        cancel: CancelFlag,
    ) -> Result<(i32, bool), BuildError> {
        let resolved = resolve_program(&command.program, command.env.get("PATH"), &command.cwd)?;

        let mut cmd = Command::new(&resolved);
        cmd.args(&command.args)
            .current_dir(&command.cwd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.env.apply_to(&mut cmd);

        let mut child = cmd.spawn().map_err(|source| BuildError::Spawn {
            program: resolved.display().to_string(),
            source,
        })?;
        let _ = events.send(BuildEvent::Started { pid: child.id() });

        let pipes: [(Stream, Option<Box<dyn std::io::Read + Send>>); 2] = [
            (
                Stream::Stdout,
                child
                    .stdout
                    .take()
                    .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            ),
            (
                Stream::Stderr,
                child
                    .stderr
                    .take()
                    .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            ),
        ];
        let mut readers = Vec::new();
        for (stream, pipe) in pipes {
            if let Some(pipe) = pipe {
                let events = events.clone();
                readers.push(std::thread::spawn(move || {
                    let reader = std::io::BufReader::new(pipe);
                    for line in std::io::BufRead::lines(reader) {
                        match line {
                            Ok(text) => {
                                let _ = events.send(BuildEvent::Line { stream, text });
                            }
                            Err(_) => break,
                        }
                    }
                }));
            }
        }

        // Poll for completion / cancellation.
        let cancelled;
        let code;
        loop {
            if cancel.is_cancelled() {
                cancelled = true;
                let _ = child.kill();
                code = child.wait()?.code().unwrap_or(-1);
                break;
            }
            match child.try_wait()? {
                Some(status) => {
                    cancelled = false;
                    code = status.code().unwrap_or(-1);
                    break;
                }
                None => std::thread::sleep(Duration::from_millis(100)),
            }
        }

        for reader in readers {
            let _ = reader.join();
        }
        debug!("build finished: code={code} cancelled={cancelled}");
        let _ = events.send(BuildEvent::Finished { code, cancelled });
        Ok((code, cancelled))
    }
}

/// Resolve `program` against the **scoped** `PATH` (falling back to the
/// current directory only for path-qualified names).
pub fn resolve_program(
    program: &str,
    scoped_path: Option<&str>,
    cwd: &Path,
) -> Result<PathBuf, BuildError> {
    let candidate = Path::new(program);
    let path_qualified = candidate.is_absolute()
        || program.contains('/')
        || program.contains('\\')
        || program.contains(std::path::MAIN_SEPARATOR);

    if path_qualified {
        let full = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            cwd.join(candidate)
        };
        if full.exists() {
            return Ok(full);
        }
        return Err(BuildError::ProgramNotFound {
            program: program.to_string(),
            source: std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "path-qualified program missing",
            ),
        });
    }

    let path_var = scoped_path.unwrap_or_default();
    for dir in path_var.split(if cfg!(windows) { ';' } else { ':' }) {
        if dir.is_empty() {
            continue;
        }
        let full = Path::new(dir).join(program);
        if is_executable(&full) {
            return Ok(full);
        }
    }
    Err(BuildError::ProgramNotFound {
        program: program.to_string(),
        source: std::io::Error::new(std::io::ErrorKind::NotFound, "not found in scoped PATH"),
    })
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.is_file()
            && std::fs::metadata(path)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        let _ = path;
        path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| {
                    let e = e.to_ascii_lowercase();
                    e == "exe" || e == "bat" || e == "cmd"
                })
                .unwrap_or(false)
    }
}

/// A lazily-initialized, process-global Tokio runtime reserved for async
/// work (registry downloads, signature fetches). Build execution does not
/// use it — pipe I/O belongs on dedicated threads.
pub fn global_executor() -> &'static tokio::runtime::Runtime {
    use std::sync::OnceLock;
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("decibles-async")
            .build()
            .expect("failed to build global tokio runtime")
    })
}

/// Append one build record to a JSONL history file.
pub fn append_history(history_file: &Path, record: &serde_json::Value) -> Result<(), BuildError> {
    use std::io::Write;
    if let Some(parent) = history_file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(history_file)?;
    writeln!(file, "{record}")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(receiver: &std::sync::mpsc::Receiver<BuildEvent>) -> Vec<BuildEvent> {
        let mut events = Vec::new();
        while let Ok(event) = receiver.try_recv() {
            events.push(event);
        }
        events
    }

    #[cfg(unix)]
    #[test]
    fn runs_command_and_captures_output() {
        let runner = DefaultRunner;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut env = decibles_env::ScopedEnv::default();
        env.set("PATH", "/usr/bin:/bin").unwrap();
        let command = BuildCommand {
            program: "sh".into(),
            args: vec!["-c".into(), "echo build-output-check".into()],
            cwd: PathBuf::from("."),
            env,
        };
        let (code, cancelled) = runner.run(&command, tx, CancelFlag::new()).unwrap();
        assert_eq!(code, 0);
        assert!(!cancelled);

        let events = collect(&rx);
        assert!(events.iter().any(|e| matches!(
            e,
            BuildEvent::Line { stream: Stream::Stdout, text } if text.contains("build-output-check")
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            BuildEvent::Finished {
                code: 0,
                cancelled: false
            }
        )));
    }

    #[cfg(windows)]
    #[test]
    fn runs_command_and_captures_output() {
        let runner = DefaultRunner;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut env = decibles_env::ScopedEnv::default();
        env.set("PATH", std::env::var("PATH").unwrap()).unwrap();
        let command = BuildCommand {
            program: "cmd".into(),
            args: vec!["/C".into(), "echo build-output-check".into()],
            cwd: PathBuf::from("."),
            env,
        };
        let (code, cancelled) = runner.run(&command, tx, CancelFlag::new()).unwrap();
        assert_eq!(code, 0);
        assert!(!cancelled);
        assert!(collect(&rx).iter().any(|e| matches!(
            e,
            BuildEvent::Line { stream: Stream::Stdout, text } if text.contains("build-output-check")
        )));
    }

    #[cfg(unix)]
    #[test]
    fn propagates_exit_codes() {
        let runner = DefaultRunner;
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut env = decibles_env::ScopedEnv::default();
        env.set("PATH", "/usr/bin:/bin").unwrap();
        let command = BuildCommand {
            program: "sh".into(),
            args: vec!["-c".into(), "exit 7".into()],
            cwd: PathBuf::from("."),
            env,
        };
        let (code, cancelled) = runner.run(&command, tx, CancelFlag::new()).unwrap();
        assert_eq!(code, 7);
        assert!(!cancelled);
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_kills_the_process() {
        let runner = DefaultRunner;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut env = decibles_env::ScopedEnv::default();
        env.set("PATH", "/usr/bin:/bin").unwrap();
        let command = BuildCommand {
            program: "sleep".into(),
            args: vec!["30".into()],
            cwd: PathBuf::from("."),
            env,
        };
        let started = std::time::Instant::now();
        let cancel = CancelFlag::new();
        let cancel2 = cancel.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            cancel2.cancel();
        });
        let (_code, cancelled) = runner.run(&command, tx, cancel).unwrap();
        handle.join().unwrap();
        assert!(cancelled);
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "kill must be prompt"
        );
        assert!(collect(&rx).iter().any(|e| matches!(
            e,
            BuildEvent::Finished {
                cancelled: true,
                ..
            }
        )));
    }

    #[cfg(unix)]
    #[test]
    fn scoped_env_is_injected() {
        let runner = DefaultRunner;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut env = decibles_env::ScopedEnv::default();
        env.set("PATH", "/usr/bin:/bin").unwrap();
        env.set("DECIBLES_TEST", "injected-value").unwrap();
        let command = BuildCommand {
            program: "sh".into(),
            args: vec!["-c".into(), "echo $DECIBLES_TEST".into()],
            cwd: PathBuf::from("."),
            env,
        };
        runner.run(&command, tx, CancelFlag::new()).unwrap();
        assert!(collect(&rx).iter().any(|e| matches!(
            e,
            BuildEvent::Line { stream: Stream::Stdout, text } if text.contains("injected-value")
        )));
    }

    #[test]
    fn resolve_program_uses_scoped_path() {
        #[cfg(unix)]
        let dir = "/usr/bin";
        #[cfg(windows)]
        let dir = "C:\\Windows\\System32";
        #[cfg(unix)]
        let program = "sh";
        #[cfg(windows)]
        let program = "cmd.exe";

        let resolved =
            resolve_program(program, Some(dir), Path::new(".")).expect("program must resolve");
        assert!(resolved.is_file());
        assert!(
            resolve_program("definitely-not-a-real-tool-xyz", Some(dir), Path::new(".")).is_err()
        );
    }

    #[test]
    fn parse_build_command() {
        let cmd = BuildCommand::parse(
            "python -m tool \"two words\"",
            PathBuf::from("/proj"),
            decibles_env::ScopedEnv::default(),
        )
        .unwrap();
        assert_eq!(cmd.program, "python");
        assert_eq!(cmd.args, vec!["-m", "tool", "two words"]);
        assert_eq!(cmd.cwd, PathBuf::from("/proj"));
        assert!(BuildCommand::parse(
            "   ",
            PathBuf::from("."),
            decibles_env::ScopedEnv::default()
        )
        .is_err());
    }

    #[test]
    fn global_executor_runs_a_task() {
        let result = global_executor().block_on(async { 7 * 6 });
        assert_eq!(result, 42);
    }

    #[test]
    fn history_append_writes_jsonl() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("history/build-history.jsonl");
        append_history(&file, &serde_json::json!({ "exit_code": 0 })).unwrap();
        append_history(&file, &serde_json::json!({ "exit_code": 2 })).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.lines().count(), 2);
    }
}

//! Build execution panel: run, stream, cancel, and record builds.

use std::sync::mpsc::Receiver;

use decibles_runtime::{BuildCommand, BuildEvent, BuildRunner, CancelFlag, DefaultRunner};
use eframe::egui;

/// A running or finished build plus its captured output.
pub struct BuildController {
    receiver: Option<Receiver<BuildEvent>>,
    worker: Option<std::thread::JoinHandle<()>>,
    cancel: CancelFlag,
    /// Display lines with their kinds for coloring.
    lines: Vec<Line>,
    running: bool,
    last_exit: Option<(i32, bool)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LineKind {
    Command,
    Stdout,
    Stderr,
    Info,
    Success,
    Failure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    kind: LineKind,
    text: String,
}

impl Default for BuildController {
    fn default() -> Self {
        Self {
            receiver: None,
            worker: None,
            cancel: CancelFlag::new(),
            lines: Vec::new(),
            running: false,
            last_exit: None,
        }
    }
}

impl BuildController {
    /// Start a build in a worker thread (one at a time).
    pub fn start(&mut self, command: &BuildCommand) -> Option<String> {
        if self.running {
            return Some("a build is already running".into());
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let runner = DefaultRunner;
        let original = command.clone();
        let command = command.clone();
        let cancel = CancelFlag::new();
        self.cancel = cancel.clone();
        let worker = std::thread::Builder::new()
            .name("decibles-build".into())
            .spawn(move || {
                let _ = runner.run(&command, sender, cancel);
            })
            .expect("failed to spawn the build worker thread");
        self.worker = Some(worker);
        self.receiver = Some(receiver);
        self.running = true;
        self.last_exit = None;
        self.lines.push(Line {
            kind: LineKind::Command,
            text: format!("$ {} {}", original.program, original.args.join(" ")),
        });
        None
    }

    /// Drain events from the worker (call once per frame). Returns
    /// `(finished_code, cancelled)` when the build just completed.
    pub fn poll(&mut self) -> Option<(i32, bool)> {
        let mut finished = None;
        if let Some(receiver) = &self.receiver {
            while let Ok(event) = receiver.try_recv() {
                match event {
                    BuildEvent::Started { pid } => self.lines.push(Line {
                        kind: LineKind::Info,
                        text: format!("[started pid {pid}]"),
                    }),
                    BuildEvent::Line { stream, text } => {
                        let kind = match stream {
                            decibles_runtime::Stream::Stdout => LineKind::Stdout,
                            decibles_runtime::Stream::Stderr => LineKind::Stderr,
                        };
                        self.lines.push(Line { kind, text });
                    }
                    BuildEvent::Finished { code, cancelled } => {
                        self.lines.push(Line {
                            kind: if code == 0 && !cancelled {
                                LineKind::Success
                            } else {
                                LineKind::Failure
                            },
                            text: format!(
                                "[finished: exit code {code}{}]",
                                if cancelled { ", cancelled" } else { "" }
                            ),
                        });
                        self.running = false;
                        self.last_exit = Some((code, cancelled));
                        finished = Some((code, cancelled));
                    }
                }
            }
        }
        finished
    }

    /// Request cancellation of the running build.
    pub fn cancel(&mut self) {
        self.cancel.cancel();
    }

    /// Whether a build is currently running.
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Push an informational line into the output view (e.g. the active
    /// toolchain when a build starts).
    pub fn note(&mut self, text: &str) {
        self.lines.push(Line {
            kind: LineKind::Info,
            text: text.to_string(),
        });
    }

    /// The last build result (exit code, cancelled).
    pub fn last_exit(&self) -> Option<(i32, bool)> {
        self.last_exit
    }

    /// Clear the output view.
    pub fn clear(&mut self) {
        self.lines.clear();
    }

    /// Render the output view; returns clicked actions for the app.
    /// `toolchain_label` names the toolchain the next build will use.
    pub fn show(&mut self, ui: &mut egui::Ui, toolchain_label: Option<&str>) {
        ui.horizontal(|ui| {
            ui.strong("Build output");
            if let Some(label) = toolchain_label {
                ui.weak(format!("toolchain: {label}"));
            }
            if ui.small_button("clear").clicked() {
                self.clear();
            }
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("build_scroll")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for line in &self.lines {
                    let color = match line.kind {
                        LineKind::Command => egui::Color32::from_rgb(140, 170, 255),
                        LineKind::Stdout => ui.visuals().text_color(),
                        LineKind::Stderr => egui::Color32::from_rgb(255, 140, 130),
                        LineKind::Info => ui.visuals().weak_text_color(),
                        LineKind::Success => egui::Color32::from_rgb(140, 220, 160),
                        LineKind::Failure => egui::Color32::from_rgb(255, 190, 120),
                    };
                    ui.label(egui::RichText::new(&line.text).color(color).monospace());
                }
                if self.lines.is_empty() {
                    ui.weak("Run a build from the Build menu.");
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use decibles_env::ScopedEnv;
    use std::path::PathBuf;

    #[cfg(unix)]
    #[test]
    fn run_capture_and_finish() {
        let mut controller = BuildController::default();
        let mut env = ScopedEnv::default();
        env.set("PATH", "/usr/bin:/bin").unwrap();
        let command = BuildCommand {
            program: "sh".into(),
            args: vec!["-c".into(), "echo panel-build-check".into()],
            cwd: PathBuf::from("."),
            env,
        };
        assert!(controller.start(&command).is_none());
        for _ in 0..100 {
            controller.poll();
            if !controller.is_running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!controller.is_running(), "build must finish");
        let (code, cancelled) = controller.last_exit.unwrap();
        assert_eq!(code, 0);
        assert!(!cancelled);
        assert!(controller
            .lines
            .iter()
            .any(|l| l.text.contains("panel-build-check")));
    }

    #[cfg(unix)]
    #[test]
    fn cancel_flow_reports_finished() {
        let mut controller = BuildController::default();
        let mut env = ScopedEnv::default();
        env.set("PATH", "/usr/bin:/bin").unwrap();
        let command = BuildCommand {
            program: "sleep".into(),
            args: vec!["30".into()],
            cwd: PathBuf::from("."),
            env,
        };
        assert!(controller.start(&command).is_none(), "start must succeed");
        std::thread::sleep(std::time::Duration::from_millis(200));
        controller.cancel();
        for _ in 0..200 {
            if controller.poll().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let (_, cancelled) = controller.last_exit.expect("build must finish");
        assert!(cancelled);
    }

    #[test]
    fn start_rejects_concurrent_builds() {
        // A controller that believes a build is running refuses to start one.
        let mut controller = BuildController {
            running: true,
            ..Default::default()
        };
        let command = BuildCommand {
            program: "noop".into(),
            args: vec![],
            cwd: PathBuf::from("."),
            env: ScopedEnv::default(),
        };
        assert!(controller.start(&command).is_some());
    }
}

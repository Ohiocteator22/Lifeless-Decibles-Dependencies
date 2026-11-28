//! Decibles+ toolchain browser: registry listing, installs, uninstall, and
//! storage overview.
//!
//! The browser is a window over the package system:
//! * packs come from the configured `registry.toml`
//!   ([`decibles_registry::Registry`]),
//! * installs run on a worker thread and stream [`InstallEvent`]s back,
//! * "Install from archive…" reads a local `.tar.zst` pack (the same format
//!   the Dependencies-repo CI produces),
//! * uninstalls are refcount-driven (`decibles-installer`).

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use decibles_installer::{
    current_target, InstallError, InstallEvent, InstallRecord, Installer, StorageUsage,
};
use decibles_registry::{PackStatus, Registry};
use eframe::egui;

/// Background install/uninstall job.
struct Job {
    handle: JoinHandle<()>,
    receiver: Receiver<InstallEvent>,
    label: String,
    kind: JobKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Install,
    Uninstall,
}

/// Actions collected during layout, applied after drawing.
enum Action {
    InstallRelease(usize),
    Uninstall(String, String),
}

/// The toolchain browser window state.
pub struct ToolchainBrowser {
    /// Whether the window is open.
    pub open: bool,
    /// Set when the user clicks "Install from archive…"; the app opens its
    /// file picker and calls [`Self::begin_install_from_archive`].
    pub open_archive_picker: bool,
    registry: Option<Registry>,
    registry_error: Option<String>,
    loaded_from: Option<PathBuf>,
    installer: Option<Installer>,
    installed: Vec<InstallRecord>,
    selected_pack: usize,
    job: Option<Job>,
    job_error: Arc<Mutex<Option<String>>>,
    lines: Vec<String>,
    downloaded: u64,
    download_total: Option<u64>,
    extracted: u64,
    extract_total: u64,
    storage: Option<StorageUsage>,
    notice: Option<String>,
}

impl Default for ToolchainBrowser {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolchainBrowser {
    pub fn new() -> Self {
        Self {
            open: false,
            open_archive_picker: false,
            registry: None,
            registry_error: None,
            loaded_from: None,
            installer: None,
            installed: Vec::new(),
            selected_pack: 0,
            job: None,
            job_error: Arc::new(Mutex::new(None)),
            lines: Vec::new(),
            downloaded: 0,
            download_total: None,
            extracted: 0,
            extract_total: 0,
            storage: None,
            notice: None,
        }
    }

    /// Load (or reload) the registry from `path`.
    pub fn load_registry(&mut self, path: &PathBuf) {
        self.loaded_from = Some(path.clone());
        match std::fs::read_to_string(path) {
            Ok(text) => match Registry::parse(&text) {
                Ok(registry) => {
                    self.selected_pack = self
                        .selected_pack
                        .min(registry.packs.len().saturating_sub(1));
                    self.registry = Some(registry);
                    self.registry_error = None;
                }
                Err(err) => {
                    self.registry = None;
                    self.registry_error = Some(format!("invalid registry: {err}"));
                }
            },
            Err(err) => {
                self.registry = None;
                self.registry_error = Some(format!(
                    "could not read {}: {err} — set a registry path in Settings",
                    path.display()
                ));
            }
        }
    }

    /// Attach the installer and refresh the installed list.
    pub fn set_installer(&mut self, installer: Installer) {
        self.installer = Some(installer);
        self.refresh_installed();
    }

    /// Refresh installed packs and storage numbers.
    pub fn refresh_installed(&mut self) {
        if let Some(installer) = &self.installer {
            self.installed = installer.installed();
            self.storage = installer.storage_usage().ok();
        }
    }

    /// Begin installing a local pack archive (id/version come from the
    /// archive's own manifest).
    pub fn begin_install_from_archive(&mut self, archive: PathBuf) {
        let Ok(manifest) = decibles_installer::read_pack_manifest(&archive) else {
            self.notice = Some("not a valid Decibles pack archive".into());
            return;
        };
        let pack_id = manifest.pack_id.clone();
        let pack_version = manifest.pack_version.clone();
        let files = manifest.file_count;
        self.start_job(
            JobKind::Install,
            format!("{pack_id} {pack_version} (local archive, {files} files)"),
            move |installer, tx, cancel| {
                installer.install_from_archive(
                    &pack_id,
                    &pack_version,
                    &archive,
                    &[],
                    false,
                    Some(tx),
                    cancel,
                )
            },
        );
    }

    fn start_job(
        &mut self,
        kind: JobKind,
        label: String,
        job: impl FnOnce(
                &Installer,
                mpsc::Sender<InstallEvent>,
                decibles_installer::CancelFlag,
            ) -> Result<decibles_installer::InstallReport, InstallError>
            + Send
            + 'static,
    ) {
        if self.job.is_some() {
            self.notice = Some("another install is already running".into());
            return;
        }
        let Some(installer) = self.installer.clone() else {
            self.notice = Some("installer unavailable".into());
            return;
        };
        let (tx, rx) = mpsc::channel();
        let error_slot = Arc::clone(&self.job_error);
        *error_slot.lock().unwrap() = None;
        self.lines.clear();
        self.downloaded = 0;
        self.download_total = None;
        self.extracted = 0;
        self.extract_total = 0;
        let handle = std::thread::Builder::new()
            .name("decibles-install-job".into())
            .spawn(move || {
                let result = job(
                    &installer,
                    tx.clone(),
                    decibles_installer::CancelFlag::new(),
                );
                if let Err(err) = result {
                    *error_slot.lock().unwrap() = Some(err.to_string());
                }
            })
            .expect("failed to spawn the install job thread");
        self.job = Some(Job {
            handle,
            receiver: rx,
            label,
            kind,
        });
    }

    fn start_install_release(&mut self, pack_index: usize) {
        let Some(registry) = self.registry.as_ref() else {
            return;
        };
        let Some(pack) = registry.packs.get(pack_index) else {
            return;
        };
        let Some(release) = pack.releases.get(current_target()) else {
            self.notice = Some(format!(
                "no release of `{}` for this platform ({}) yet",
                pack.id,
                current_target()
            ));
            return;
        };
        let pack_id = pack.id.clone();
        let version = release.version.clone();
        let url = release.url.clone();
        let sha256 = release.sha256.clone();
        self.start_job(
            JobKind::Install,
            format!("{pack_id} {version}"),
            move |installer, tx, cancel| {
                installer.install_from_url(
                    &pack_id,
                    &version,
                    &url,
                    Some(&sha256),
                    &[],
                    false,
                    Some(tx),
                    cancel,
                )
            },
        );
    }

    fn start_uninstall(&mut self, pack_id: String, version: String) {
        self.start_job(
            JobKind::Uninstall,
            format!("uninstall {pack_id} {version}"),
            {
                move |installer, _tx, _cancel| {
                    installer.uninstall(&pack_id, &version)?;
                    Ok(decibles_installer::InstallReport {
                        record: InstallRecord {
                            schema_version: 1,
                            pack_id,
                            pack_version: version,
                            installed_at: 0,
                            archive_sha256: String::new(),
                            store_key: String::new(),
                            components: Vec::new(),
                        },
                        pack_dir: PathBuf::new(),
                        reused: false,
                    })
                }
            },
        );
    }

    /// Drain job progress and finish finished jobs. Call once per frame.
    pub fn pump(&mut self) {
        if let Some(job) = &mut self.job {
            while let Ok(event) = job.receiver.try_recv() {
                match event {
                    InstallEvent::Downloading { downloaded, total } => {
                        self.downloaded = downloaded;
                        self.download_total = total;
                    }
                    InstallEvent::Verifying => self.lines.push("verifying archive…".into()),
                    InstallEvent::Extracting {
                        file_index,
                        file_count,
                    } => {
                        self.extracted = file_index;
                        self.extract_total = file_count;
                    }
                    InstallEvent::Storing { key } => {
                        if !key.is_empty() {
                            let short = &key[..key.len().min(12)];
                            self.lines
                                .push(format!("stored in content store as {short}…"));
                        }
                    }
                    InstallEvent::Linking => self.lines.push("linking pack directory…".into()),
                    InstallEvent::Done => self.lines.push("done".into()),
                }
            }
        }
        let finished = self
            .job
            .as_ref()
            .is_some_and(|job| job.handle.is_finished());
        if finished {
            if let Some(job) = self.job.take() {
                let _ = job.handle.join();
                if let Some(err) = self.job_error.lock().unwrap().take() {
                    self.notice = Some(err);
                } else if job.kind == JobKind::Install {
                    self.notice = Some("install finished".into());
                } else {
                    self.notice = Some("uninstall finished".into());
                }
                self.refresh_installed();
            }
        }
    }

    /// Whether an install or uninstall is currently running.
    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    /// Take a pending notice for the app's toast area.
    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    /// Render the browser window.
    pub fn show(&mut self, ctx: &egui::Context) {
        let mut action = None;
        let mut archive_picker_clicked = false;
        let mut window_open = self.open;

        egui::Window::new("Decibles+ Toolchains")
            .open(&mut window_open)
            .default_width(640.0)
            .default_height(480.0)
            .show(ctx, |ui| {
                // Registry section.
                ui.horizontal(|ui| {
                    ui.strong("Registry");
                    if let Some(path) = &self.loaded_from {
                        ui.weak(path.display().to_string());
                    }
                    if ui.small_button("reload").clicked() {
                        if let Some(path) = self.loaded_from.clone() {
                            self.load_registry(&path);
                        }
                    }
                });
                ui.separator();

                match (&self.registry, &self.registry_error) {
                    (Some(registry), _) => {
                        ui.add_space(2.0);
                        // Pack list.
                        for (index, pack) in registry.packs.iter().enumerate() {
                            let status = match pack.status {
                                PackStatus::Released => "released",
                                PackStatus::Planned => "planned",
                            };
                            let label = format!("{} ({status})", pack.name);
                            if ui
                                .selectable_label(self.selected_pack == index, label)
                                .clicked()
                            {
                                self.selected_pack = index;
                            }
                        }
                        ui.separator();

                        // Details of the selected pack.
                        if let Some(pack) = registry.packs.get(self.selected_pack) {
                            ui.horizontal(|ui| {
                                ui.strong(&pack.name);
                                ui.weak(&pack.id);
                            });
                            ui.label(&pack.description);
                            match pack.releases.get(current_target()) {
                                Some(release) => {
                                    ui.label(format!(
                                        "release for {}: v{} — {} MiB download",
                                        current_target(),
                                        release.version,
                                        release.size_bytes / (1024 * 1024)
                                    ));
                                    if ui
                                        .add_enabled(!self.is_busy(), egui::Button::new("Install"))
                                        .clicked()
                                    {
                                        action = Some(Action::InstallRelease(self.selected_pack));
                                    }
                                }
                                None => {
                                    ui.weak(format!(
                                        "no release for {} yet — use “Install from archive…” for local packs",
                                        current_target()
                                    ));
                                }
                            }
                        }
                        ui.separator();
                    }
                    (None, Some(error)) => {
                        ui.colored_label(egui::Color32::from_rgb(255, 140, 130), error);
                    }
                    (None, None) => {
                        ui.weak("No registry loaded.");
                    }
                }

                // Installed packs.
                ui.strong(format!(
                    "Installed packs ({})",
                    self.installed.len()
                ));
                let target = current_target();
                for record in &self.installed {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} {}", record.pack_id, record.pack_version));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    !self.is_busy(),
                                    egui::Button::new("uninstall").small(),
                                )
                                .clicked()
                            {
                                action = Some(Action::Uninstall(
                                    record.pack_id.clone(),
                                    record.pack_version.clone(),
                                ));
                            }
                            ui.weak(target);
                        });
                    });
                }
                if self.installed.is_empty() {
                    ui.weak("none — install a pack to get started");
                }
                ui.separator();

                // Progress area.
                if let Some(job) = &self.job {
                    ui.strong(format!("running: {}", job.label));
                    match job.kind {
                        JobKind::Install => {
                            if let Some(total) = self.download_total {
                                let fraction = if total > 0 {
                                    self.downloaded as f32 / total as f32
                                } else {
                                    0.0
                                };
                                ui.add(
                                    egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).text(format!(
                                        "downloading {} / {} KiB",
                                        self.downloaded / 1024,
                                        total / 1024
                                    )),
                                );
                            }
                            if self.extract_total > 0 {
                                ui.add(
                                    egui::ProgressBar::new(self.extracted as f32
                                        / self.extract_total.max(1) as f32)
                                    .text(format!(
                                        "extracting {}/{} files",
                                        self.extracted, self.extract_total
                                    )),
                                );
                            }
                        }
                        JobKind::Uninstall => {
                            ui.weak("removing pack…");
                        }
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("browser_progress")
                        .max_height(120.0)
                        .show(ui, |ui| {
                            for line in &self.lines {
                                ui.label(egui::RichText::new(line).monospace().weak());
                            }
                        });
                    ui.separator();
                }

                // Footer: storage + archive install.
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.is_busy(), egui::Button::new("Install from archive…"))
                        .clicked()
                    {
                        archive_picker_clicked = true;
                    }
                    if let Some(usage) = &self.storage {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.weak(format!(
                                "packs {:.1} MiB · store {:.1} MiB (shared content, stored once)",
                                usage.packs_bytes as f32 / (1024.0 * 1024.0),
                                usage.store_bytes as f32 / (1024.0 * 1024.0)
                            ));
                        });
                    }
                });
            });

        // Apply actions outside the layout closures.
        self.open = window_open;
        if archive_picker_clicked {
            self.open_archive_picker = true;
        }
        match action {
            Some(Action::InstallRelease(index)) => self.start_install_release(index),
            Some(Action::Uninstall(pack_id, version)) => self.start_uninstall(pack_id, version),
            None => {}
        }
    }
}

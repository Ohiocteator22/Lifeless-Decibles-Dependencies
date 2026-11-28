//! The Decibles application: panel layout, menus, dialogs, and wiring.

use std::path::{Path, PathBuf};
use std::time::Instant;

use decibles_core::{Config, Paths, Theme};
use decibles_env::ScopedEnv;
use decibles_project::Project;
use decibles_runtime::{append_history, BuildCommand};
use decibles_terminal::SessionConfig;
use eframe::egui;

use crate::build_panel::BuildController;
use crate::dialogs::{show_about, DirPicker, NewProjectDialog};
use crate::editor_panel::EditorPanel;
use crate::file_explorer::FileExplorer;
use crate::terminal_panel::{SpawnParams, TerminalPanel};
use crate::toolchain_browser::ToolchainBrowser;
use decibles_installer::Installer;

/// How long a toast stays visible.
const TOAST_LIFETIME_SECS: u64 = 4;

/// Which content the bottom panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BottomTab {
    Terminal,
    BuildOutput,
}

/// Why the directory picker is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerReason {
    NewProjectParent,
    OpenProject,
    InstallArchive,
}

/// The eframe application state.
pub struct App {
    config: Config,
    config_path: PathBuf,
    project: Option<Project>,
    editor: EditorPanel,
    explorer: FileExplorer,
    terminal: TerminalPanel,
    build: BuildController,
    toasts: Vec<(String, Instant)>,
    // UI state
    explorer_visible: bool,
    bottom_visible: bool,
    bottom_tab: BottomTab,
    settings_open: bool,
    about_open: bool,
    new_project: NewProjectDialog,
    picker: DirPicker,
    picker_reason: Option<PickerReason>,
    browser: ToolchainBrowser,
    installer: Installer,
    settings_registry_buffer: String,
    settings_key_buffer: String,
    /// Path passed on the command line, handled once on the first frame.
    start_path: Option<PathBuf>,
}

/// Launch the UI.
pub fn run(start_path: Option<PathBuf>) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([940.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        decibles_core::APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, start_path)))),
    )
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, start_path: Option<PathBuf>) -> Self {
        let paths = Paths::resolve();
        let _ = paths.ensure();
        let config = Config::load(&paths.config_file).unwrap_or_default();
        config.save(&paths.config_file).ok(); // normalize the file on first run

        apply_theme(cc.egui_ctx.clone(), config.general.theme);
        apply_font_size(cc.egui_ctx.clone(), config.ui.font_size);
        if let Some(font_path) = &config.ui.font_path {
            apply_custom_font(&cc.egui_ctx, font_path);
        }

        let default_parent = config
            .project
            .recent_projects
            .first()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| decibles_core::paths::home_dir(None));

        let registry_buffer = config
            .packs
            .registry_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let key_buffer = config
            .security
            .trusted_registry_key
            .clone()
            .unwrap_or_default();

        let installer = Installer::new(&paths);
        let mut browser = ToolchainBrowser::new();
        browser.set_installer(installer.clone());
        let default_registry = config
            .packs
            .registry_path
            .clone()
            .unwrap_or_else(|| paths.home.join("registry.toml"));
        browser.load_registry(&default_registry);

        Self {
            config_path: paths.config_file,
            config,
            project: None,
            editor: EditorPanel::default(),
            explorer: FileExplorer::default(),
            terminal: TerminalPanel::default(),
            build: BuildController::default(),
            toasts: Vec::new(),
            explorer_visible: true,
            bottom_visible: true,
            bottom_tab: BottomTab::Terminal,
            settings_open: false,
            about_open: false,
            new_project: NewProjectDialog::new(&default_parent),
            picker: DirPicker::new("Select directory", &default_parent),
            picker_reason: None,
            browser,
            installer,
            settings_registry_buffer: registry_buffer,
            settings_key_buffer: key_buffer,
            start_path,
        }
    }

    // ---------------------------------------------------------------- state

    fn toast(&mut self, message: impl Into<String>) {
        self.toasts.push((message.into(), Instant::now()));
    }

    fn save_config(&mut self) {
        if let Err(err) = self.config.save(&self.config_path) {
            self.toast(format!("could not save settings: {err}"));
        }
    }

    fn open_project(&mut self, root: &Path) {
        match Project::open(root) {
            Ok(project) => {
                self.config.push_recent(root);
                self.save_config();
                self.explorer.set_root(root);
                self.project = Some(project);
                self.toast(format!("opened project {}", root.display()));
            }
            Err(err) => self.toast(format!("could not open project: {err}")),
        }
    }

    fn run_build(&mut self) {
        let Some(project) = &self.project else {
            self.toast("open a project first");
            return;
        };
        let Some(command) = project.build_command() else {
            self.toast("no [build] command in decibles.toml");
            return;
        };
        // Toolchain injection: the configured pack's bin dirs lead PATH.
        let mut env = ScopedEnv::from_inherited();
        let toolchain_label = match self.active_toolchain() {
            Ok(Some((pack_root, label))) => {
                if let Err(err) = env.apply_pack(&pack_root) {
                    self.toast(format!("could not inject toolchain: {err}"));
                    return;
                }
                Some(label)
            }
            Ok(None) => None,
            Err(err) => {
                self.toast(err);
                return;
            }
        };
        let build_command = BuildCommand::parse(command, project.root.clone(), env);
        match build_command {
            Ok(build_command) => {
                if let Some(label) = &toolchain_label {
                    self.build.note(&format!("[toolchain: {label}]"));
                }
                if let Some(error) = self.build.start(&build_command) {
                    self.toast(error);
                }
            }
            Err(err) => self.toast(format!("invalid build command: {err}")),
        }
    }

    fn record_build_history(&mut self, code: i32, cancelled: bool) {
        let Some(project) = &self.project else { return };
        let record = serde_json::json!({
            "ts": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or_default(),
            "exit_code": code,
            "cancelled": cancelled,
        });
        let history = project.root.join(".decibles/build-history.jsonl");
        if let Err(err) = append_history(&history, &record) {
            self.toast(format!("could not write build history: {err}"));
        }
    }

    // ------------------------------------------------------------- rendering

    fn render_menu(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("menu_bar").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("New Project…").clicked() {
                        self.new_project.open = true;
                        ui.close_menu();
                    }
                    if ui.button("Open Project…").clicked() {
                        let start = self
                            .project
                            .as_ref()
                            .map(|p| p.root.clone())
                            .unwrap_or_else(|| decibles_core::paths::home_dir(None));
                        self.picker = DirPicker::new("Open project directory", &start);
                        self.picker_reason = Some(PickerReason::OpenProject);
                        ui.close_menu();
                    }
                    ui.menu_button("Open Recent", |ui| {
                        let recent = self.config.project.recent_projects.clone();
                        if recent.is_empty() {
                            ui.weak("(none yet)");
                        }
                        for path in recent {
                            if ui.button(path.display().to_string()).clicked() {
                                self.open_project(&path);
                                ui.close_menu();
                            }
                        }
                    });
                    ui.separator();
                    if ui.button("Save  (Ctrl+S)").clicked() {
                        self.save_active_tab();
                        ui.close_menu();
                    }
                    if ui.button("Save All").clicked() {
                        if let Some(error) = self.editor.save_all() {
                            self.toast(error);
                        } else {
                            self.toast("all files saved");
                        }
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Exit").clicked() {
                        ui.close_menu();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });

                ui.menu_button("View", |ui| {
                    ui.checkbox(&mut self.explorer_visible, "File explorer");
                    ui.checkbox(&mut self.bottom_visible, "Terminal / build panel");
                });

                ui.menu_button("Build", |ui| {
                    let installed = self.installer.installed();
                    let can_run = self.project.is_some() && !self.build.is_running();
                    if ui
                        .add_enabled(can_run, egui::Button::new("Run Build"))
                        .clicked()
                    {
                        self.run_build();
                        self.bottom_tab = BottomTab::BuildOutput;
                        ui.close_menu();
                    }
                    if ui
                        .add_enabled(self.build.is_running(), egui::Button::new("Cancel Build"))
                        .clicked()
                    {
                        self.build.cancel();
                        ui.close_menu();
                    }
                    ui.separator();
                    ui.menu_button("Set Toolchain", |ui| {
                        if ui.button("(inherit system PATH)").clicked() {
                            if let Some(project) = self.project.as_mut() {
                                match project.set_toolchain(None, None) {
                                    Ok(()) => {
                                        self.toast("toolchain cleared — builds use the system PATH")
                                    }
                                    Err(err) => {
                                        self.toast(format!("could not update decibles.toml: {err}"))
                                    }
                                }
                            } else {
                                self.toast("open a project first");
                            }
                            ui.close_menu();
                        }
                        if installed.is_empty() {
                            ui.weak("(no packs installed — use the Toolchain browser)");
                        }
                        for record in &installed {
                            if ui
                                .button(format!("{} {}", record.pack_id, record.pack_version))
                                .clicked()
                            {
                                if let Some(project) = self.project.as_mut() {
                                    match project.set_toolchain(
                                        Some(record.pack_id.clone()),
                                        Some(record.pack_version.clone()),
                                    ) {
                                        Ok(()) => self.toast(format!(
                                            "toolchain set: {} {}",
                                            record.pack_id, record.pack_version
                                        )),
                                        Err(err) => self.toast(format!(
                                            "could not update decibles.toml: {err}"
                                        )),
                                    }
                                } else {
                                    self.toast("open a project first");
                                }
                                ui.close_menu();
                            }
                        }
                    });
                    if ui.button("Clear Output").clicked() {
                        self.build.clear();
                        ui.close_menu();
                    }
                });

                ui.menu_button("Terminal", |ui| {
                    if ui.button("New Terminal").clicked() {
                        // Spawn with the project root (or home) as cwd.
                        let config = SessionConfig {
                            cwd: self.terminal_cwd(),
                            env: ScopedEnv::from_inherited(),
                            shell: self.config.terminal.shell.clone(),
                            args: Vec::new(),
                            max_buffer_lines: self.config.terminal.max_buffer_lines,
                        };
                        if let Some(error) = self.terminal.spawn(config) {
                            self.toast(error);
                        }
                        self.bottom_tab = BottomTab::Terminal;
                        self.bottom_visible = true;
                        ui.close_menu();
                    }
                    if ui.button("Kill Terminal").clicked() {
                        if let Some(error) = self.terminal.kill() {
                            self.toast(error);
                        }
                        ui.close_menu();
                    }
                    if ui.button("Clear").clicked() {
                        self.terminal.clear();
                        ui.close_menu();
                    }
                });

                ui.menu_button("Toolchains", |ui| {
                    if ui.button("Browse Decibles+…").clicked() {
                        self.browser.open = true;
                        self.browser.refresh_installed();
                        ui.close_menu();
                    }
                    if ui.button("Reload Registry").clicked() {
                        let path = self.browser_registry_path();
                        self.browser.load_registry(&path);
                        ui.close_menu();
                    }
                });

                ui.menu_button("Help", |ui| {
                    if ui.button("About").clicked() {
                        self.about_open = true;
                        ui.close_menu();
                    }
                });
            });
        });
    }

    /// Resolve the project's configured toolchain to an installed pack root.
    /// `Ok(None)` = no toolchain configured (inherit system PATH);
    /// `Err` = configured but not installed (fail fast with guidance).
    fn active_toolchain(&self) -> Result<Option<(PathBuf, String)>, String> {
        let Some(project) = &self.project else {
            return Ok(None);
        };
        let Some(pack_id) = &project.manifest.project.toolchain else {
            return Ok(None);
        };
        let pack_root = self
            .installer
            .resolve_toolchain(
                pack_id,
                project.manifest.project.toolchain_version.as_deref(),
            )
            .map_err(|err| format!("{err}"))?;
        let version = pack_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Some((pack_root, format!("{pack_id} {version}"))))
    }

    fn browser_registry_path(&self) -> PathBuf {
        self.config
            .packs
            .registry_path
            .clone()
            .unwrap_or_else(|| Paths::resolve().home.join("registry.toml"))
    }

    fn terminal_cwd(&self) -> PathBuf {
        self.project
            .as_ref()
            .map(|p| p.root.clone())
            .unwrap_or_else(|| decibles_core::paths::home_dir(None))
    }

    fn save_active_tab(&mut self) {
        if let Some(error) = self.editor.save_active() {
            self.toast(error);
        } else if self.editor.has_unsaved_changes() {
            self.toast("saved");
        }
    }

    fn render_welcome(&mut self, ui: &mut egui::Ui) {
        ui.centered_and_justified(|ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(48.0);
                ui.heading(decibles_core::APP_NAME);
                ui.label(format!(
                    "Code-to-Executable Studio — version {}",
                    decibles_core::version()
                ));
                ui.add_space(16.0);
                ui.weak("Open or create a project to begin. Projects are ordinary");
                ui.weak("directories with a decibles.toml manifest (see docs/ARCHITECTURE.md).");
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    if ui.button("New Project…").clicked() {
                        self.new_project.open = true;
                    }
                    if ui.button("Open Project…").clicked() {
                        let start = decibles_core::paths::home_dir(None);
                        self.picker = DirPicker::new("Open project directory", &start);
                        self.picker_reason = Some(PickerReason::OpenProject);
                    }
                    if ui.button("Browse Toolchains…").clicked() {
                        self.browser.open = true;
                        self.browser.refresh_installed();
                    }
                });
            });
        });
    }

    fn render_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let mut window_open = true;
        egui::Window::new("Settings")
            .open(&mut window_open)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.heading("Appearance");
                let theme = self.config.general.theme;
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.config.general.theme, Theme::Dark, "Dark");
                    ui.radio_value(&mut self.config.general.theme, Theme::Light, "Light");
                });
                if self.config.general.theme != theme {
                    apply_theme(ctx.clone(), self.config.general.theme);
                }

                let size_before = self.config.ui.font_size;
                ui.add(
                    egui::Slider::new(&mut self.config.ui.font_size, 11.0..=26.0).text("Font size"),
                );
                if (self.config.ui.font_size - size_before).abs() > f32::EPSILON {
                    apply_font_size(ctx.clone(), self.config.ui.font_size);
                }

                ui.checkbox(&mut self.config.ui.show_line_numbers, "Line numbers");

                ui.separator();
                ui.heading("Terminal");
                ui.add(
                    egui::DragValue::new(&mut self.config.terminal.max_buffer_lines)
                        .range(100..=100_000)
                        .suffix(" lines"),
                );
                let shell_field = self.config.terminal.shell.get_or_insert_with(String::new);
                ui.add(
                    egui::TextEdit::singleline(shell_field)
                        .hint_text("shell override (blank = platform default)"),
                );

                ui.separator();
                ui.heading("Decibles+ packages");
                let registry_changed = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.settings_registry_buffer)
                            .hint_text("registry.toml path (blank = ~/.decibles/registry.toml)"),
                    )
                    .changed();
                let key_changed = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.settings_key_buffer)
                            .hint_text("trusted minisign public key (blank = checksums only)"),
                    )
                    .changed();
                if registry_changed || key_changed {
                    self.config.packs.registry_path =
                        if self.settings_registry_buffer.trim().is_empty() {
                            None
                        } else {
                            Some(PathBuf::from(self.settings_registry_buffer.trim()))
                        };
                    self.config.security.trusted_registry_key =
                        if self.settings_key_buffer.trim().is_empty() {
                            None
                        } else {
                            Some(self.settings_key_buffer.trim().to_string())
                        };
                }

                ui.separator();
                ui.heading("General");
                if ui
                    .checkbox(&mut self.config.general.telemetry_enabled, "Telemetry")
                    .changed()
                    && self.config.general.telemetry_enabled
                {
                    // Contract per docs/ARCHITECTURE.md: local-only today.
                    self.config.general.telemetry_enabled = false;
                    self.toast("telemetry stays disabled in this version");
                }
            });
        if !window_open {
            self.settings_open = false;
            self.save_config();
        }
    }

    fn render_dialogs(&mut self, ctx: &egui::Context) {
        if self.about_open {
            show_about(ctx, &mut self.about_open);
        }

        if let Some((root, language)) = self.new_project.show(ctx) {
            match decibles_project::create_project(
                &root,
                root.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default(),
                language,
            ) {
                Ok(_project) => self.open_project(&root),
                Err(err) => self.toast(format!("could not create the project: {err}")),
            }
        }

        if self.new_project.picking_parent {
            self.picker_reason = Some(PickerReason::NewProjectParent);
        }
        if let Some(reason) = self.picker_reason {
            self.picker.pick_files = reason == PickerReason::InstallArchive;
            let mut picker_open = true;
            self.picker.show(ctx, &mut picker_open);
            if let Some(selected) = self.picker.take_selected() {
                match reason {
                    PickerReason::NewProjectParent => {
                        self.new_project.parent = selected;
                        self.new_project.picking_parent = false;
                        self.picker_reason = None;
                    }
                    PickerReason::OpenProject => {
                        self.open_project(&selected);
                        self.picker_reason = None;
                    }
                    PickerReason::InstallArchive => {
                        self.browser.begin_install_from_archive(selected);
                        self.picker_reason = None;
                    }
                }
            }
            if !picker_open {
                self.picker_reason = None;
                self.new_project.picking_parent = false;
            }
        }
    }

    fn render_toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts
            .retain(|(_, seen)| now.duration_since(*seen).as_secs() < TOAST_LIFETIME_SECS);
        egui::Area::new(egui::Id::new("toast_area"))
            .anchor(egui::Align2::RIGHT_BOTTOM, [-14.0, -44.0])
            .show(ctx, |ui| {
                for (message, _) in &self.toasts {
                    egui::Frame::group(ui.style())
                        .fill(ui.visuals().window_fill)
                        .show(ui, |ui| {
                            ui.label(message);
                        });
                    ui.add_space(6.0);
                }
            });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // One-time command-line path handling.
        if let Some(path) = self.start_path.take() {
            if path.is_dir() {
                self.open_project(&path);
            } else {
                self.editor.open_file(&path);
                if let Some(parent) = path.parent() {
                    self.explorer.set_root(parent);
                }
            }
        }

        // Pump background work.
        self.terminal.pump();
        self.browser.pump();
        if let Some(notice) = self.browser.take_notice() {
            self.toast(notice);
        }
        if self.browser.open_archive_picker {
            self.browser.open_archive_picker = false;
            let start = decibles_core::paths::home_dir(None);
            self.picker = DirPicker::new("Select a pack archive (.tar.zst)", &start);
            self.picker.pick_files = true;
            self.picker_reason = Some(PickerReason::InstallArchive);
        }
        if let Some((code, cancelled)) = self.build.poll() {
            self.record_build_history(code, cancelled);
            if cancelled {
                self.toast("build cancelled");
            } else if code != 0 {
                self.toast(format!("build failed (exit code {code})"));
            } else {
                self.toast("build finished");
            }
        }

        // Keyboard shortcut: Ctrl+S / Cmd+S.
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            self.save_active_tab();
        }

        // Status bar first → stays at the very bottom.
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let project_label = self
                    .project
                    .as_ref()
                    .map(|p| p.manifest.project.name.clone())
                    .unwrap_or_else(|| "no project".into());
                ui.label(egui::RichText::new(project_label).weak());
                ui.separator();
                ui.label(
                    egui::RichText::new(if self.terminal.is_alive() {
                        "terminal: running"
                    } else {
                        "terminal: stopped"
                    })
                    .weak(),
                );
                ui.separator();
                ui.label(
                    egui::RichText::new(if self.build.is_running() {
                        "build: running".to_string()
                    } else {
                        match self.build.last_exit() {
                            Some((0, _)) => "build: ok".to_string(),
                            Some((code, false)) => format!("build: exit {code}"),
                            Some((_, true)) => "build: cancelled".to_string(),
                            None => "build: idle".to_string(),
                        }
                    })
                    .weak(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("decibles {}", decibles_core::version()))
                            .weak(),
                    );
                });
            });
        });

        // Bottom panel (terminal / build output).
        if self.bottom_visible {
            egui::TopBottomPanel::bottom("bottom_panel")
                .resizable(true)
                .default_height(260.0)
                .min_height(120.0)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.bottom_tab, BottomTab::Terminal, "Terminal");
                        ui.selectable_value(
                            &mut self.bottom_tab,
                            BottomTab::BuildOutput,
                            "Build Output",
                        );
                        ui.separator();
                        if ui
                            .selectable_label(
                                false,
                                format!("config: {}", self.config_path.display()),
                            )
                            .clicked()
                        {
                            self.settings_open = true;
                        }
                    });
                    ui.separator();
                    match self.bottom_tab {
                        BottomTab::Terminal => {
                            // Terminals get the project toolchain on PATH too.
                            let env_factory: std::sync::Arc<dyn Fn() -> ScopedEnv + Send + Sync> =
                                match self.active_toolchain() {
                                    Ok(Some((pack_root, _label))) => {
                                        std::sync::Arc::new(move || {
                                            let mut env = ScopedEnv::from_inherited();
                                            let _ = env.apply_pack(&pack_root);
                                            env
                                        })
                                    }
                                    Ok(None) => std::sync::Arc::new(ScopedEnv::from_inherited),
                                    Err(err) => {
                                        self.toast(err);
                                        std::sync::Arc::new(ScopedEnv::from_inherited)
                                    }
                                };
                            let spawn_params = SpawnParams {
                                cwd: self.terminal_cwd(),
                                env_factory,
                                shell: self.config.terminal.shell.clone(),
                                max_buffer_lines: self.config.terminal.max_buffer_lines,
                            };
                            if let Some(error) = self.terminal.show(ui, &spawn_params) {
                                self.toast(error);
                            }
                        }
                        BottomTab::BuildOutput => {
                            let label = self
                                .active_toolchain()
                                .ok()
                                .flatten()
                                .map(|(_, label)| label);
                            self.build.show(ui, label.as_deref());
                        }
                    }
                });
        }

        // Explorer.
        if self.explorer_visible {
            egui::SidePanel::left("explorer_panel")
                .resizable(true)
                .default_width(230.0)
                .min_width(140.0)
                .show(ctx, |ui| {
                    if let Some(path) = self.explorer.show(ui) {
                        self.editor.open_file(&path);
                    }
                });
        }

        // Central editor or welcome screen.
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.project.is_none() {
                self.render_welcome(ui);
            } else {
                self.editor.show(ui, self.config.ui.show_line_numbers);
            }
        });

        // Menus, dialogs, toasts.
        self.render_menu(ctx);
        self.render_settings(ctx);
        self.render_dialogs(ctx);
        self.render_toasts(ctx);
    }
}

/// Apply the configured theme.
fn apply_theme(ctx: egui::Context, theme: Theme) {
    ctx.set_visuals(match theme {
        Theme::Dark => egui::Visuals::dark(),
        Theme::Light => egui::Visuals::light(),
    });
}

/// Scale every text style to the configured base size.
fn apply_font_size(ctx: egui::Context, font_size: f32) {
    ctx.style_mut(|style| {
        for font_id in style.text_styles.values_mut() {
            font_id.size = font_size;
        }
    });
}

/// Load an optional user font (e.g. CJK coverage) ahead of the defaults.
fn apply_custom_font(ctx: &egui::Context, path: &Path) {
    match std::fs::read(path) {
        Ok(data) => {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("user".to_string(), egui::FontData::from_owned(data));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                if let Some(list) = fonts.families.get_mut(&family) {
                    list.insert(0, "user".to_string());
                }
            }
            ctx.set_fonts(fonts);
        }
        Err(err) => {
            tracing::warn!("could not load font {}: {err}", path.display());
        }
    }
}

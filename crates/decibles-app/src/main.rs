//! Decibles application entry point.
//!
//! CLI surface:
//! ```text
//! decibles                      launch the IDE
//! decibles [PATH]               launch the IDE and open the project (or file) at PATH
//! decibles env                  print the scoped child environment as key=value lines
//! decibles env --json           print it as JSON
//! decibles env --toolchain PACK [--version V]
//!                               print it with an installed pack injected
//! decibles run [--project PATH] -- CMD ARGS...
//!                               run CMD inside the project's toolchain environment
//! decibles install SOURCE       install a pack archive (path, file:// or https://)
//! decibles install URL --pack ID --version V [--force]
//! decibles uninstall PACK VERSION
//! decibles packs                list installed packs
//! decibles registry add NAME SOURCE [--signature SIG --key KEYFILE]
//!                               fetch, validate and cache a registry index
//! decibles registry list | show NAME
//! decibles doctor [--json]      platform and installation health report
//! decibles --version            print version and exit
//! ```

use std::path::PathBuf;

use decibles_core::logging::WorkerGuard;
use decibles_core::{logging, Paths};
use decibles_env::ScopedEnv;

mod doctor;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    match args.first().map(String::as_str) {
        Some("--version" | "-V") => {
            println!("decibles {}", decibles_core::version());
            Ok(())
        }
        Some("doctor") => run_doctor(&args[1..]),
        Some("registry") => run_registry(&args[1..]),
        Some("install") => run_install(&args[1..]),
        Some("uninstall") => run_uninstall(&args[1..]),
        Some("packs") => run_packs(),
        Some("env") => run_env(&args[1..]),
        Some("run") => run_run(&args[1..]),
        Some(path) if path.starts_with('-') => {
            eprintln!("unknown flag `{path}` — usage: decibles [PATH] | decibles env | decibles --version");
            std::process::exit(2);
        }
        Some(_) => {
            let paths = Paths::resolve();
            let _log_guard = launch(paths);
            let start_path = args.first().map(PathBuf::from);
            decibles_ui::run(start_path)
        }
        None => {
            let paths = Paths::resolve();
            let _log_guard = launch(paths);
            decibles_ui::run(None)
        }
    }
}

/// `decibles registry add NAME SOURCE [--signature SIG --key KEYFILE]`
/// `decibles registry list`
/// `decibles registry show NAME`
fn run_registry(args: &[String]) -> eframe::Result<()> {
    let paths = Paths::resolve();
    let _log_guard = launch(paths.clone());
    let installer = decibles_installer::Installer::new(&paths);

    match args.first().map(String::as_str) {
        Some("add") => {
            let mut source = None;
            let mut name = None;
            let mut signature = None;
            let mut key = None;
            let mut iter = args[1..].iter();
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--signature" => signature = iter.next().cloned(),
                    "--key" => key = iter.next().cloned(),
                    other if other.starts_with('-') => {
                        eprintln!("unknown flag {other}");
                        std::process::exit(2);
                    }
                    other => {
                        if name.is_none() {
                            name = Some(other.to_string());
                        } else if source.is_none() {
                            source = Some(other.to_string());
                        } else {
                            eprintln!("usage: decibles registry add NAME SOURCE [--signature SIG --key KEY]");
                            std::process::exit(2);
                        }
                    }
                }
            }
            let (Some(name), Some(source)) = (name, source) else {
                eprintln!("usage: decibles registry add NAME SOURCE [--signature SIG --key KEY]");
                std::process::exit(2);
            };
            let report = installer
                .sync_registry(
                    &name,
                    &source,
                    signature.as_deref(),
                    key.as_deref(),
                    None,
                    &decibles_installer::CancelFlag::new(),
                )
                .unwrap_or_else(|err| {
                    eprintln!("registry sync failed: {err}");
                    std::process::exit(1);
                });
            println!(
                "synced registry `{}` from {} ({} packs, {} released)\n  sha256 {}\n  cached at {}",
                report.name,
                report.source,
                report.packs.len(),
                report.released,
                report.sha256,
                installer.registry_path(&report.name).display()
            );
        }
        Some("list") => {
            let infos = installer.list_registries();
            if infos.is_empty() {
                println!("no cached registries (add one with `decibles registry add NAME URL`)");
                return Ok(());
            }
            for info in infos {
                println!(
                    "{}  from {}  fetched {}  sha256 {}",
                    info.name, info.source, info.fetched_at, info.sha256
                );
            }
        }
        Some("show") => {
            let Some(name) = args.get(1) else {
                eprintln!("usage: decibles registry show NAME");
                std::process::exit(2);
            };
            let registry = installer.load_registry(name).unwrap_or_else(|err| {
                eprintln!("{err}");
                std::process::exit(1);
            });
            for pack in &registry.packs {
                println!(
                    "{:<14} {:<9} {}",
                    pack.id,
                    match pack.status {
                        decibles_registry::PackStatus::Released => "released",
                        decibles_registry::PackStatus::Planned => "planned",
                    },
                    pack.description
                );
            }
        }
        _ => {
            eprintln!("usage: decibles registry add NAME SOURCE | list | show NAME");
            std::process::exit(2);
        }
    }
    Ok(())
}

/// `decibles doctor [--json]` — platform and installation health report.
fn run_doctor(args: &[String]) -> eframe::Result<()> {
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            other => {
                eprintln!("unknown argument {other} (usage: decibles doctor [--json])");
                std::process::exit(2);
            }
        }
    }
    let paths = Paths::resolve();
    let report = doctor::collect(&paths);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report)
                .map_err(|e| {
                    eprintln!("could not serialize report: {e}");
                    std::process::exit(1);
                })
                .unwrap()
        );
    } else {
        print!("{}", doctor::render(&report));
    }
    Ok(())
}

/// `decibles env [--json] [--toolchain PACK [--version V]]`
fn run_env(args: &[String]) -> eframe::Result<()> {
    let paths = Paths::resolve();
    let _log_guard = launch(paths.clone());
    let mut json = false;
    let mut toolchain = None;
    let mut pin = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--toolchain" => toolchain = iter.next().cloned(),
            "--version" => pin = iter.next().cloned(),
            other => {
                eprintln!("unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    let mut env = ScopedEnv::from_inherited();
    if let Some(pack_id) = &toolchain {
        let installer = decibles_installer::Installer::new(&paths);
        let pack_root = installer
            .resolve_toolchain(pack_id, pin.as_deref())
            .unwrap_or_else(|err| {
                eprintln!("{err}");
                std::process::exit(1);
            });
        env.apply_pack(&pack_root).unwrap_or_else(|err| {
            eprintln!("could not inject {pack_root:?}: {err}");
            std::process::exit(1);
        });
    }
    if json {
        println!("{}", env.to_json());
    } else {
        for (key, value) in env.iter() {
            println!("{key}={value}");
        }
    }
    Ok(())
}

/// `decibles run [--project PATH] -- CMD ARGS...`
///
/// Runs CMD inside the project's toolchain environment (decibles.toml
/// `toolchain` / `toolchain_version`); without a project it is a plain
/// inherited-environment exec. The child's exit code is propagated.
fn run_run(args: &[String]) -> eframe::Result<()> {
    let paths = Paths::resolve();
    let _log_guard = launch(paths.clone());

    let mut project_arg = None;
    let mut command: Vec<String> = Vec::new();
    let mut after_separator = false;
    for arg in args {
        if after_separator {
            command.push(arg.clone());
        } else if arg == "--" {
            after_separator = true;
        } else if arg == "--project" {
            project_arg = Some(String::new());
        } else if project_arg.as_deref() == Some("") {
            project_arg = Some(arg.clone());
        } else {
            eprintln!("usage: decibles run [--project PATH] -- CMD ARGS...");
            std::process::exit(2);
        }
    }
    if command.is_empty() {
        eprintln!("usage: decibles run [--project PATH] -- CMD ARGS...");
        std::process::exit(2);
    }

    // Project context (optional): root, toolchain env.
    let project_root = project_arg
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let mut env = ScopedEnv::from_inherited();
    let cwd = if project_root.join(decibles_project::MANIFEST_FILE).is_file() {
        let project = decibles_project::Project::open(&project_root).unwrap_or_else(|err| {
            eprintln!("{err}");
            std::process::exit(1);
        });
        if let Some(pack_id) = &project.manifest.project.toolchain {
            let installer = decibles_installer::Installer::new(&paths);
            let pack_root = installer
                .resolve_toolchain(
                    pack_id,
                    project.manifest.project.toolchain_version.as_deref(),
                )
                .unwrap_or_else(|err| {
                    eprintln!(
                        "{err}\n  (install it with `decibles install …` or the toolchain browser)"
                    );
                    std::process::exit(1);
                });
            env.apply_pack(&pack_root).unwrap_or_else(|err| {
                eprintln!("could not inject {pack_root:?}: {err}");
                std::process::exit(1);
            });
        }
        project.root.clone()
    } else {
        project_root.clone()
    };

    let program = &command[0];
    let resolved = decibles_runtime::resolve_program(program, env.get("PATH"), &cwd)
        .unwrap_or_else(|err| {
            eprintln!("program `{program}` not found in the scoped environment: {err}");
            std::process::exit(127);
        });

    let mut cmd = std::process::Command::new(resolved);
    cmd.args(&command[1..]);
    cmd.current_dir(&cwd);
    env.apply_to(&mut cmd);
    let status = cmd.status().unwrap_or_else(|err| {
        eprintln!("could not run {program}: {err}");
        std::process::exit(1);
    });
    std::process::exit(status.code().unwrap_or(1));
}

/// `decibles install SOURCE [--pack ID --version V] [--force]`
fn run_install(args: &[String]) -> eframe::Result<()> {
    let paths = Paths::resolve();
    let _log_guard = launch(paths.clone());

    let mut force = false;
    let mut pack = None;
    let mut version = None;
    let mut source = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--force" => force = true,
            "--pack" => pack = iter.next().cloned(),
            "--version" => version = iter.next().cloned(),
            other if other.starts_with('-') => {
                eprintln!("unknown flag {other}");
                std::process::exit(2);
            }
            other => source = Some(other.to_string()),
        }
    }
    let Some(source) = source else {
        eprintln!("usage: decibles install SOURCE [--pack ID --version V] [--force]");
        std::process::exit(2);
    };

    // Local archives carry their own manifest; remote URLs need explicit ids.
    let local = source
        .strip_prefix("file://")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&source));
    let (pack_id, pack_version) = if local.is_file() {
        let manifest = decibles_installer::read_pack_manifest(&local).unwrap_or_else(|err| {
            eprintln!("not a valid Decibles pack: {err}");
            std::process::exit(1);
        });
        (manifest.pack_id, manifest.pack_version)
    } else {
        match (pack, version) {
            (Some(p), Some(v)) => (p, v),
            _ => {
                eprintln!("remote installs need --pack ID and --version V");
                std::process::exit(2);
            }
        }
    };

    let installer = decibles_installer::Installer::new(&paths);
    let report = installer
        .install_from_url(
            &pack_id,
            &pack_version,
            &source,
            None,
            &[],
            force,
            None,
            decibles_installer::CancelFlag::new(),
        )
        .unwrap_or_else(|err| {
            eprintln!("install failed: {err}");
            std::process::exit(1);
        });
    println!(
        "installed {} {} -> {} ({})",
        report.record.pack_id,
        report.record.pack_version,
        report.pack_dir.display(),
        if report.reused {
            "content reused from store"
        } else {
            "new content"
        }
    );
    Ok(())
}

/// `decibles uninstall PACK VERSION`
fn run_uninstall(args: &[String]) -> eframe::Result<()> {
    let paths = Paths::resolve();
    let _log_guard = launch(paths.clone());
    if args.len() != 2 {
        eprintln!("usage: decibles uninstall PACK VERSION");
        std::process::exit(2);
    }
    let installer = decibles_installer::Installer::new(&paths);
    installer
        .uninstall(&args[0], &args[1])
        .unwrap_or_else(|err| {
            eprintln!("uninstall failed: {err}");
            std::process::exit(1);
        });
    println!("uninstalled {} {}", args[0], args[1]);
    Ok(())
}

/// `decibles packs`
fn run_packs() -> eframe::Result<()> {
    let paths = Paths::resolve();
    let _log_guard = launch(paths.clone());
    let installer = decibles_installer::Installer::new(&paths);
    let records = installer.installed();
    if records.is_empty() {
        println!("no packs installed");
        return Ok(());
    }
    let usage = installer.storage_usage().unwrap_or_default();
    for record in &records {
        println!(
            "{} {}  (installed {}, {} component(s))",
            record.pack_id,
            record.pack_version,
            record.installed_at,
            record.components.len()
        );
    }
    println!(
        "storage: packs {:.1} MiB, store {:.1} MiB",
        usage.packs_bytes as f64 / (1024.0 * 1024.0),
        usage.store_bytes as f64 / (1024.0 * 1024.0)
    );
    Ok(())
}

/// Prepare the home layout and logging; returns the log guard.
fn launch(paths: Paths) -> Option<WorkerGuard> {
    if let Err(err) = paths.ensure() {
        eprintln!(
            "failed to prepare the Decibles home directory {}: {err}",
            paths.home.display()
        );
        std::process::exit(1);
    }
    let guard = logging::init_logging(&paths);
    tracing::info!("Decibles {} starting", decibles_core::version());
    guard
}

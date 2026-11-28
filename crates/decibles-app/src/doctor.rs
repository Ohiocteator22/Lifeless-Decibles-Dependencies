//! `decibles doctor` — platform and installation health report
//! (roadmap Phase 6/7 support tooling).
//!
//! The report is one serializable struct so the CLI can print either a
//! human-readable checklist or `--json` for issue reports and CI.

use std::path::{Path, PathBuf};

use decibles_core::Paths;
use serde::Serialize;

use decibles_runtime::wsl::{self, WslDetection};

/// Outcome of a single diagnostic check.
#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: String,
    /// `ok`, `warn` or `fail`.
    pub status: String,
    pub detail: String,
}

/// One installed pack as reported by the doctor.
#[derive(Debug, Clone, Serialize)]
pub struct DoctorPack {
    pub id: String,
    pub version: String,
    pub components: usize,
}

/// Full doctor report.
#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub version: String,
    pub target: String,
    pub os: String,
    pub arch: String,
    pub home: PathBuf,
    /// Paths that do not exist yet (warnings; created on first use).
    pub missing_dirs: Vec<String>,
    pub packs: Vec<DoctorPack>,
    pub packs_bytes: u64,
    pub store_bytes: u64,
    pub wsl: WslStatus,
    pub checks: Vec<Check>,
}

/// WSL2 availability (only meaningful on Windows).
#[derive(Debug, Clone, Serialize)]
pub struct WslStatus {
    /// `available`, `unavailable` or `not-applicable`.
    pub state: String,
    pub default_distro: Option<String>,
    pub reason: String,
}

/// Collect the health report for `paths`. Never mutates anything outside
/// creating missing directories; safe to run anytime.
pub fn collect(paths: &Paths) -> DoctorReport {
    let mut checks: Vec<Check> = Vec::new();

    // Home directory: must exist or be creatable.
    let home_ok = if paths.home.exists() {
        true
    } else {
        paths.ensure().is_ok()
    };
    checks.push(Check {
        name: "home-directory".to_string(),
        status: if home_ok { "ok" } else { "fail" }.to_string(),
        detail: format!(
            "{} ({})",
            paths.home.display(),
            if home_ok {
                "writable"
            } else {
                "cannot be created"
            }
        ),
    });

    let missing_dirs: Vec<String> = [
        ("logs", &paths.logs),
        ("tmp", &paths.tmp),
        ("store", &paths.store),
        ("packs", &paths.packs),
        ("cache", &paths.cache),
    ]
    .into_iter()
    .filter(|(_, dir)| !dir.is_dir())
    .map(|(name, _)| name.to_string())
    .collect();
    if !missing_dirs.is_empty() {
        checks.push(Check {
            name: "layout".to_string(),
            status: "warn".to_string(),
            detail: format!("directories not created yet: {}", missing_dirs.join(", ")),
        });
    } else {
        checks.push(Check {
            name: "layout".to_string(),
            status: "ok".to_string(),
            detail: "all Decibles home directories present".to_string(),
        });
    }

    // Logs writable: probe-write into the logs directory.
    let logs_ok = paths.logs.is_dir() && probe_write(&paths.logs);
    checks.push(Check {
        name: "logs-writable".to_string(),
        status: if logs_ok { "ok" } else { "warn" }.to_string(),
        detail: paths.logs.display().to_string(),
    });

    let installer = decibles_installer::Installer::new(paths);
    let records = installer.installed();
    let packs: Vec<DoctorPack> = records
        .iter()
        .map(|record| DoctorPack {
            id: record.pack_id.clone(),
            version: record.pack_version.clone(),
            components: record.components.len(),
        })
        .collect();
    checks.push(Check {
        name: "packs".to_string(),
        status: "ok".to_string(),
        detail: if packs.is_empty() {
            "no packs installed (see the Toolchain browser or `decibles install`)".to_string()
        } else {
            let ids: Vec<String> = packs
                .iter()
                .map(|p| format!("{} {}", p.id, p.version))
                .collect();
            ids.join(", ")
        },
    });

    let usage = installer.storage_usage().unwrap_or_default();
    let wsl_status = match wsl::detect() {
        WslDetection::Available { default_distro } => WslStatus {
            state: "available".to_string(),
            default_distro,
            reason: String::new(),
        },
        WslDetection::Unavailable { reason } => {
            let state = if cfg!(windows) {
                checks.push(Check {
                    name: "wsl".to_string(),
                    status: "warn".to_string(),
                    detail: format!("WSL2 unavailable: {reason} (Linux builds need it)"),
                });
                "unavailable"
            } else {
                "not-applicable"
            };
            WslStatus {
                state: state.to_string(),
                default_distro: None,
                reason,
            }
        }
    };

    DoctorReport {
        version: decibles_core::version().to_string(),
        target: decibles_installer::current_target().to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        home: paths.home.clone(),
        missing_dirs,
        packs,
        packs_bytes: usage.packs_bytes,
        store_bytes: usage.store_bytes,
        wsl: wsl_status,
        checks,
    }
}

fn probe_write(dir: &Path) -> bool {
    let probe = dir.join(".doctor-probe");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Render the report as a human-readable checklist.
pub fn render(report: &DoctorReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Decibles {} — {} ({})\n",
        report.version, report.target, report.os
    ));
    out.push_str(&format!("home: {}\n", report.home.display()));
    if !report.missing_dirs.is_empty() {
        out.push_str(&format!(
            "not created yet: {}\n",
            report.missing_dirs.join(", ")
        ));
    }
    out.push_str(&format!(
        "storage: packs {:.1} MiB, store {:.1} MiB\n",
        report.packs_bytes as f64 / (1024.0 * 1024.0),
        report.store_bytes as f64 / (1024.0 * 1024.0)
    ));
    out.push_str(&format!(
        "wsl: {}{}\n",
        report.wsl.state,
        report
            .wsl
            .default_distro
            .as_deref()
            .map(|d| format!(" ({d})"))
            .unwrap_or_default()
    ));
    if !report.packs.is_empty() {
        out.push_str("packs:\n");
        for pack in &report.packs {
            out.push_str(&format!(
                "  - {} {} ({} component(s))\n",
                pack.id, pack.version, pack.components
            ));
        }
    }
    out.push_str("checks:\n");
    for check in &report.checks {
        out.push_str(&format!(
            "  [{}] {} — {}\n",
            check.status, check.name, check.detail
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_collects_and_renders() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::resolve_from(tmp.path().to_path_buf());
        let report = collect(&paths);

        assert!(report.home == paths.home);
        assert!(report.version.starts_with("0."));
        assert!(!report.target.is_empty());
        // On any platform the home check must succeed for a temp dir.
        let home = report
            .checks
            .iter()
            .find(|c| c.name == "home-directory")
            .unwrap();
        assert_eq!(home.status, "ok");

        // WSL is reported for every platform (not-applicable off-Windows).
        assert!(["available", "unavailable", "not-applicable"].contains(&report.wsl.state.as_str()));

        // Rendering mentions the checks and storage lines.
        let text = render(&report);
        assert!(text.contains("checks:"));
        assert!(text.contains("storage:"));
        assert!(text.contains("home:"));
    }

    #[test]
    fn missing_layout_is_a_warning_not_a_failure() {
        let tmp = tempfile::tempdir().unwrap();
        // Home exists (so collect() does not create the layout), but the
        // sub-directories were never created — a warn, not a failure.
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let paths = Paths::resolve_from(home);
        let report = collect(&paths);
        let layout = report.checks.iter().find(|c| c.name == "layout").unwrap();
        assert_eq!(layout.status, "warn");
        assert!(!report.missing_dirs.is_empty());
    }
}

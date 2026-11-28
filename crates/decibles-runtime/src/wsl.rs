//! WSL2 bridge — run Linux builds from a Windows host inside the Windows
//! Subsystem for Linux (roadmap Phase 6).
//!
//! Decibles on Windows drives a Linux toolchain by wrapping commands in
//! `wsl.exe`: the project directory is translated to its `/mnt/<drive>`
//! form, the command is executed through `sh -lc`, and selected
//! environment variables are forwarded using `WSLENV`. Detection is
//! Windows-only; the pure logic (path translation, command wrapping,
//! script building) is unit-tested on every platform so the Windows code
//! path stays thin.

use std::path::Path;

/// Outcome of probing the Windows Subsystem for Linux.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WslDetection {
    /// WSL is installed; carries the default distro name when reported.
    Available { default_distro: Option<String> },
    /// WSL is not installed, or the probe failed.
    Unavailable { reason: String },
}

/// Environment variables forwarded into the WSL session via `WSLENV`
/// (`/u` suffix: forward only when set, treat as a Unix path).
pub const FORWARDED_VARS: &[&str] = &["DECIBLES_PACK_DIR"];

/// Errors produced while building a WSL-wrapped command.
#[derive(Debug, thiserror::Error)]
pub enum WslError {
    #[error("`{0}` is not translatable to a WSL path (UNC/relative paths are not supported)")]
    PathNotTranslatable(String),
}

/// Translate a Windows absolute path to its WSL mount form:
/// `C:\Users\me` / `C:/Users/me` → `/mnt/c/Users/me`. POSIX-style input is
/// passed through unchanged; UNC paths (`\\server\share`) are rejected.
pub fn windows_to_wsl_path(path: &str) -> Result<String, WslError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(WslError::PathNotTranslatable(path.to_string()));
    }

    // Already a POSIX path (WSL or Cygwin style) — pass through.
    if trimmed.starts_with('/') {
        return Ok(trimmed.to_string());
    }

    // UNC paths cannot be reached from inside WSL in a portable way.
    if trimmed.starts_with(r"\\") {
        return Err(WslError::PathNotTranslatable(path.to_string()));
    }

    let (drive, rest) = match trimmed.as_bytes() {
        // Drive letter with backslash separators: C:\Users\me
        [d, b':', b'\\', ..] => (*d, &trimmed[3..]),
        // Drive letter with forward slashes: C:/Users/me
        [d, b':', b'/', ..] => (*d, &trimmed[3..]),
        // Bare drive root: C:\ or C:/
        [d, b':'] => (*d, ""),
        _ => return Err(WslError::PathNotTranslatable(path.to_string())),
    };

    if !drive.is_ascii_alphabetic() {
        return Err(WslError::PathNotTranslatable(path.to_string()));
    }

    let mut wsl = format!("/mnt/{}", drive.to_ascii_lowercase() as char);
    let rest = rest.replace('\\', "/");
    if !rest.is_empty() {
        wsl.push('/');
        wsl.push_str(&rest);
    }
    // Collapse duplicate separators that mixed inputs can produce.
    Ok(collapse_slashes(&wsl))
}

fn collapse_slashes(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut last_was_slash = false;
    for ch in path.chars() {
        if ch == '/' {
            if !last_was_slash {
                out.push('/');
            }
            last_was_slash = true;
        } else {
            out.push(ch);
            last_was_slash = false;
        }
    }
    out
}

/// Single-quote escape for POSIX `sh`: `'` becomes `'\''`.
fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// The command Decibles would spawn to run `command` inside WSL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslCommand {
    pub program: String,
    pub args: Vec<String>,
}

/// Build the wsl.exe invocation for a Linux build:
///
/// ```text
/// wsl.exe [-d DISTRO] -- sh -lc "cd '<wsl cwd>' && <command>"
/// ```
///
/// Environment variables that must reach the Linux side are forwarded by
/// setting `WSLENV` on the spawned process — see [`build_wslenv`].
pub fn build_wsl_command(
    detection: &WslDetection,
    cwd: &Path,
    command: &str,
) -> Result<WslCommand, WslError> {
    let wsl_cwd = windows_to_wsl_path(&cwd.to_string_lossy())?;
    let mut script = format!("cd {}", sh_quote(&wsl_cwd));
    if !command.trim().is_empty() {
        script.push_str(" && ");
        script.push_str(command);
    }

    let mut args: Vec<String> = Vec::new();
    if let WslDetection::Available {
        default_distro: Some(distro),
    } = detection
    {
        args.push("-d".to_string());
        args.push(distro.clone());
    }
    args.push("--".to_string());
    args.push("sh".to_string());
    args.push("-lc".to_string());
    args.push(script);

    Ok(WslCommand {
        program: "wsl.exe".to_string(),
        args,
    })
}

/// Build the value of `WSLENV` that forwards the standard Decibles
/// variables plus any caller-requested extras into the WSL session.
pub fn build_wslenv(extra_env: &[&str]) -> String {
    let mut entries: Vec<String> = FORWARDED_VARS
        .iter()
        .map(|name| format!("{name}/u"))
        .collect();
    for name in extra_env {
        entries.push(format!("{name}/u"));
    }
    entries.join(":")
}

/// Probe for WSL availability (Windows only). On other platforms this is
/// always `Unavailable` with a platform note.
pub fn detect() -> WslDetection {
    #[cfg(windows)]
    {
        detect_with(|| {
            let output = std::process::Command::new("wsl.exe")
                .arg("--status")
                .output()
                .ok()?;
            if !output.status.success() {
                return None;
            }
            Some(String::from_utf16_lossy(&output.stdout))
        })
    }
    #[cfg(not(windows))]
    {
        WslDetection::Unavailable {
            reason: "not running on Windows".to_string(),
        }
    }
}

/// Detection with an injectable probe (used by tests and by callers that
/// already know their platform). The probe returns the decoded
/// `wsl.exe --status` output when WSL answered successfully.
pub fn detect_with<F>(probe: F) -> WslDetection
where
    F: FnOnce() -> Option<String>,
{
    let Some(text) = probe() else {
        return WslDetection::Unavailable {
            reason: "wsl.exe is not installed or not answering".to_string(),
        };
    };
    // `wsl.exe --status` reports lines like "Default Distribution: Ubuntu".
    let default_distro = text
        .lines()
        .find_map(|line| {
            let line = line.trim();
            let (key, value) = line.split_once(':')?;
            if key.trim().eq_ignore_ascii_case("default distribution") {
                let value = value.trim();
                if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                }
            } else {
                None
            }
        })
        .or_else(|| {
            text.lines()
                .map(str::trim)
                .find(|line| !line.is_empty() && !line.contains(':'))
                .map(str::to_string)
        });
    WslDetection::Available { default_distro }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn translates_windows_paths() {
        assert_eq!(
            windows_to_wsl_path(r"C:\Users\me\project").unwrap(),
            "/mnt/c/Users/me/project"
        );
        assert_eq!(
            windows_to_wsl_path("D:/work/toolchains").unwrap(),
            "/mnt/d/work/toolchains"
        );
        assert_eq!(windows_to_wsl_path(r"C:\").unwrap(), "/mnt/c");
        assert_eq!(windows_to_wsl_path(r"c:\x").unwrap(), "/mnt/c/x");
    }

    #[test]
    fn passes_posix_paths_through() {
        assert_eq!(
            windows_to_wsl_path("/home/me/project").unwrap(),
            "/home/me/project"
        );
    }

    #[test]
    fn rejects_unusable_paths() {
        assert!(windows_to_wsl_path(r"\\server\share\dir").is_err());
        assert!(windows_to_wsl_path("relative/path").is_err());
        assert!(windows_to_wsl_path("").is_err());
    }

    #[test]
    fn builds_wrapped_commands() {
        let detection = WslDetection::Available {
            default_distro: Some("Ubuntu-24.04".to_string()),
        };
        let cmd = build_wsl_command(&detection, &PathBuf::from(r"C:\proj"), "cargo build").unwrap();
        assert_eq!(cmd.program, "wsl.exe");
        assert_eq!(
            cmd.args,
            vec![
                "-d".to_string(),
                "Ubuntu-24.04".to_string(),
                "--".to_string(),
                "sh".to_string(),
                "-lc".to_string(),
                "cd '/mnt/c/proj' && cargo build".to_string(),
            ]
        );
    }

    #[test]
    fn omits_distro_flag_when_unknown() {
        let detection = WslDetection::Available {
            default_distro: None,
        };
        let cmd = build_wsl_command(&detection, &PathBuf::from(r"C:\proj"), "make").unwrap();
        assert_eq!(
            cmd.args,
            vec![
                "--".to_string(),
                "sh".to_string(),
                "-lc".to_string(),
                "cd '/mnt/c/proj' && make".to_string(),
            ]
        );
    }

    #[test]
    fn quotes_shell_metacharacters() {
        let detection = WslDetection::Available {
            default_distro: None,
        };
        let cmd = build_wsl_command(
            &detection,
            &PathBuf::from(r"C:\my dir"),
            "echo 'hello' && ls",
        )
        .unwrap();
        let script = cmd.args.last().unwrap();
        // The cd path we introduce is quoted; the user's command text is
        // passed through verbatim (it is already shell syntax).
        assert!(script.contains("cd '/mnt/c/my dir'"));
        assert!(script.contains("&& echo 'hello' && ls"));
    }

    #[test]
    fn wslenv_forwards_decibles_variables() {
        let value = build_wslenv(&["MY_TOOLCHAIN"]);
        assert_eq!(value, "DECIBLES_PACK_DIR/u:MY_TOOLCHAIN/u");
    }

    #[test]
    fn detection_parses_status_output() {
        let decoded = "Default Version: 2\r\nDefault Distribution: Ubuntu-24.04\r\n";
        assert_eq!(
            detect_with(|| Some(decoded.to_string())),
            WslDetection::Available {
                default_distro: Some("Ubuntu-24.04".to_string())
            }
        );
        assert_eq!(
            detect_with(|| None),
            WslDetection::Unavailable {
                reason: "wsl.exe is not installed or not answering".to_string()
            }
        );
    }
}

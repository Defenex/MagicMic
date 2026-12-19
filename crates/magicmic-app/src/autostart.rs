use std::path::Path;

#[cfg(target_os = "windows")]
const RUN_KEY_PATH: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(target_os = "windows")]
const VALUE_NAME: &str = "MagicMic";
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Formats the Windows Run registry command line pointing at `exe` with `--minimized`.
pub fn format_command_line(exe: &Path) -> String {
    format!("\"{}\" --minimized", exe.display())
}

/// Parses the value data from `reg query <key> /v <value_name>` output.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn parse_reg_query_value(stdout: &str, value_name: &str) -> Option<String> {
    for line in stdout.lines() {
        let trimmed = line.trim();
        let mut rest = None;
        for reg_type in ["REG_SZ", "REG_EXPAND_SZ"] {
            if let Some(idx) = trimmed.find(reg_type) {
                let name_part = trimmed[..idx].trim();
                if name_part.eq_ignore_ascii_case(value_name) {
                    rest = Some(trimmed[idx + reg_type.len()..].trim().to_string());
                    break;
                }
            }
        }
        if rest.is_some() {
            return rest;
        }
    }
    None
}

/// Returns true when the registered Run command matches the given executable path.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn command_matches_exe(registered_cmd: &str, exe: &Path) -> bool {
    registered_cmd
        .trim()
        .eq_ignore_ascii_case(&format_command_line(exe))
}

#[cfg(target_os = "windows")]
fn registered_command() -> Option<String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let out = Command::new("reg")
        .args(["query", RUN_KEY_PATH, "/v", VALUE_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_reg_query_value(&stdout, VALUE_NAME)
}

#[cfg(target_os = "windows")]
#[allow(dead_code)]
pub fn is_enabled() -> bool {
    registered_command().is_some()
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
pub fn is_enabled() -> bool {
    false
}

/// Checks whether autostart is enabled and, if the executable has moved or been
/// renamed since it was registered, updates the Run key to the current path.
#[cfg(target_os = "windows")]
pub fn sync_if_enabled() -> bool {
    let Some(existing) = registered_command() else {
        return false;
    };
    if let Ok(exe) = std::env::current_exe() {
        if !command_matches_exe(&existing, &exe) {
            match set_enabled(true) {
                Ok(()) => tracing::info!(
                    "Updated Windows startup entry to current executable path: {}",
                    exe.display()
                ),
                Err(err) => tracing::warn!(
                    "Failed to update stale Windows startup entry: {err}"
                ),
            }
        }
    }
    true
}

#[cfg(not(target_os = "windows"))]
pub fn sync_if_enabled() -> bool {
    false
}

#[cfg(target_os = "windows")]
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("failed to resolve current executable path: {e}"))?;
        let cmd = format_command_line(&exe);
        let out = Command::new("reg")
            .args([
                "add",
                RUN_KEY_PATH,
                "/v",
                VALUE_NAME,
                "/t",
                "REG_SZ",
                "/d",
                &cmd,
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("failed to launch reg.exe: {e}"))?;

        if out.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if stderr.is_empty() {
                "reg add failed".to_string()
            } else {
                stderr
            })
        }
    } else {
        let out = Command::new("reg")
            .args(["delete", RUN_KEY_PATH, "/v", VALUE_NAME, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("failed to launch reg.exe: {e}"))?;

        // Ignore failure if the value was already absent.
        if out.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).to_ascii_lowercase();
            if stderr.contains("unable to find") {
                Ok(())
            } else {
                Err(stderr.trim().to_string())
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_enabled(_enabled: bool) -> Result<(), String> {
    Err("autostart registry helper is only supported on Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn command_line_quotes_executable_and_passes_minimized_flag() {
        let exe = PathBuf::from(r"C:\Program Files\MagicMic\magicmic-app.exe");
        let cmd = format_command_line(&exe);
        assert_eq!(cmd, r#""C:\Program Files\MagicMic\magicmic-app.exe" --minimized"#);
    }

    #[test]
    fn parse_reg_query_value_extracts_quoted_command_with_spaces() {
        let stdout = r#"
HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run
    MagicMic    REG_SZ    "C:\My Apps\MagicMic\MagicMic.exe" --minimized
"#;
        assert_eq!(
            parse_reg_query_value(stdout, "MagicMic").as_deref(),
            Some(r#""C:\My Apps\MagicMic\MagicMic.exe" --minimized"#)
        );
        assert_eq!(parse_reg_query_value(stdout, "OtherApp"), None);
    }

    #[test]
    fn command_matches_exe_is_case_insensitive_and_detects_moved_path() {
        let current = PathBuf::from(r"C:\Apps\MagicMic\MagicMic.exe");
        assert!(command_matches_exe(
            r#""c:\apps\magicmic\magicmic.exe" --minimized"#,
            &current
        ));
        assert!(!command_matches_exe(
            r#""C:\Downloads\MagicMic.exe" --minimized"#,
            &current
        ));
    }
}

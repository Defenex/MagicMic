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

#[cfg(target_os = "windows")]
pub fn is_enabled() -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    match Command::new("reg")
        .args(["query", RUN_KEY_PATH, "/v", VALUE_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        Ok(out) => out.status.success(),
        Err(_) => false,
    }
}

#[cfg(not(target_os = "windows"))]
pub fn is_enabled() -> bool {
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
}

use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/Defenex/MagicMic/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/Defenex/MagicMic/releases";
const MAX_METADATA_BYTES: usize = 1024 * 1024;
#[cfg(target_os = "windows")]
const PROGRESS_STEP_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub html_url: String,
    pub asset_name: String,
    pub asset_url: String,
    pub checksums_url: String,
    pub asset_size: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading {
        info: ReleaseInfo,
        downloaded: u64,
        total: Option<u64>,
    },
    Error {
        message: String,
        release_url: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub enum UpdateEvent {
    CheckFinished {
        manual: bool,
        result: Result<Option<ReleaseInfo>, String>,
    },
    DownloadProgress {
        info: ReleaseInfo,
        downloaded: u64,
        total: Option<u64>,
    },
    DownloadFinished {
        info: ReleaseInfo,
        result: Result<PathBuf, String>,
    },
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: Option<u64>,
}

pub fn parse_semver(version_or_tag: &str) -> Option<Version> {
    let trimmed = version_or_tag.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    Version::parse(stripped).ok()
}

pub fn is_dev_version(version_or_tag: &str) -> bool {
    let trimmed = version_or_tag.trim();
    if let Some(v) = parse_semver(trimmed) {
        !v.pre.is_empty()
    } else {
        trimmed.ends_with("-dev")
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

pub fn parse_https_url(url: &str) -> Result<(String, u16, String), String> {
    let trimmed = url.trim();
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!("URL contains invalid whitespace or control characters: {trimmed}"));
    }
    let rest = trimmed
        .strip_prefix("https://")
        .ok_or_else(|| format!("refusing non-HTTPS URL: {trimmed}"))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err(format!("URL is missing host: {trimmed}"));
    }
    let (host, port) = if let Some(colon) = authority.rfind(':') {
        let port_str = &authority[colon + 1..];
        let port = port_str
            .parse::<u16>()
            .map_err(|_| format!("invalid port in URL: {trimmed}"))?;
        (&authority[..colon], port)
    } else {
        (authority, 443)
    };
    if host.is_empty() {
        return Err(format!("URL is missing host: {trimmed}"));
    }
    Ok((host.to_string(), port, path.to_string()))
}

fn is_github_release_page_url(url: &str) -> Result<(), String> {
    let (host, _port, _path) = parse_https_url(url)?;
    let lower = host.to_ascii_lowercase();
    if lower != "github.com" && !lower.ends_with(".github.com") {
        return Err(format!("unexpected release page host: {host}"));
    }
    if url.contains('&') || url.contains('"') || url.contains('\'') || url.contains('|') {
        return Err(format!("release page URL contains unexpected characters: {url}"));
    }
    Ok(())
}

pub fn parse_github_release(json_text: &str) -> Result<ReleaseInfo, String> {
    let rel: GhRelease =
        serde_json::from_str(json_text).map_err(|e| format!("invalid release JSON: {e}"))?;
    if rel.draft || rel.prerelease {
        return Err("latest release is a draft or pre-release".to_string());
    }
    is_github_release_page_url(&rel.html_url)?;
    let parsed_ver = parse_semver(&rel.tag_name)
        .ok_or_else(|| format!("invalid release version tag: {}", rel.tag_name))?;

    let exact_exe_name = format!("MagicMic-{}-windows-x64.exe", rel.tag_name);
    let exe_asset = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(&exact_exe_name))
        .or_else(|| {
            rel.assets.iter().find(|a| {
                let lower = a.name.to_ascii_lowercase();
                lower.ends_with(".exe") && lower.contains("windows-x64")
            })
        })
        .ok_or_else(|| format!("release {} is missing Windows x64 executable", rel.tag_name))?;

    let checksums_asset = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .ok_or_else(|| format!("release {} is missing SHA256SUMS.txt", rel.tag_name))?;

    parse_https_url(&exe_asset.browser_download_url)?;
    parse_https_url(&checksums_asset.browser_download_url)?;

    Ok(ReleaseInfo {
        tag: rel.tag_name,
        version: parsed_ver.to_string(),
        html_url: rel.html_url,
        asset_name: exe_asset.name.clone(),
        asset_url: exe_asset.browser_download_url.clone(),
        checksums_url: checksums_asset.browser_download_url.clone(),
        asset_size: exe_asset.size,
    })
}

pub fn parse_sha256sums(contents: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.trim().to_ascii_lowercase();
    for (idx, raw_line) in contents.lines().enumerate() {
        let line = if idx == 0 {
            raw_line.trim_start_matches('\u{feff}').trim()
        } else {
            raw_line.trim()
        };
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let (Some(hash), Some(file)) = (parts.next(), parts.next()) else {
            continue;
        };
        let hash = hash.trim();
        let file = file.trim().trim_start_matches('*');
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && file.to_ascii_lowercase() == target
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn with_appended_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".");
    name.push(suffix);
    path.with_file_name(name)
}

#[cfg(any(test, not(target_os = "windows")))]
#[allow(dead_code)]
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<(), String> {
    use std::io::Read;
    let mut file = File::open(path).map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual_hex = format_hex(&hasher.finalize());
    if !actual_hex.eq_ignore_ascii_case(expected_hex.trim()) {
        return Err(
            "Downloaded file failed SHA-256 integrity verification.".to_string(),
        );
    }
    Ok(())
}

#[cfg(any(test, target_os = "windows", not(target_os = "windows")))]
fn format_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn cleanup_old_binary() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    for suffix in ["old", "new"] {
        let path = with_appended_suffix(&exe, suffix);
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
    }
}

pub fn check_latest_release(current_version: &str) -> Result<Option<ReleaseInfo>, String> {
    let bytes = winhttp_get_bytes(RELEASES_API_URL, true, MAX_METADATA_BYTES)?;
    let text = String::from_utf8(bytes)
        .map_err(|e| format!("GitHub release response was not valid UTF-8: {e}"))?;
    let info = parse_github_release(&text)?;
    if is_newer_version(current_version, &info.tag) {
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

pub fn download_and_verify_update(
    info: &ReleaseInfo,
    on_progress: impl Fn(u64, Option<u64>),
) -> Result<PathBuf, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("failed to locate current executable: {e}"))?;
    let new_path = with_appended_suffix(&exe, "new");

    // Fetch and parse SHA256SUMS.txt first so we fail fast before downloading the binary.
    let sums_bytes = winhttp_get_bytes(&info.checksums_url, false, MAX_METADATA_BYTES)?;
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|e| format!("SHA256SUMS.txt was not valid UTF-8: {e}"))?;
    let expected_hex = parse_sha256sums(&sums_text, &info.asset_name).ok_or_else(|| {
        format!(
            "SHA256SUMS.txt does not contain a valid SHA-256 entry for {}",
            info.asset_name
        )
    })?;

    let actual_hex = winhttp_download_to_file(&info.asset_url, &new_path, on_progress)?;
    if !actual_hex.eq_ignore_ascii_case(&expected_hex) {
        let _ = fs::remove_file(&new_path);
        return Err("Downloaded file failed SHA-256 integrity verification.".to_string());
    }

    Ok(new_path)
}

pub(crate) fn swap_binaries(exe: &Path, staged_new_path: &Path) -> Result<(), String> {
    let old_path = with_appended_suffix(exe, "old");

    if old_path.exists() {
        let _ = fs::remove_file(&old_path);
    }

    fs::rename(exe, &old_path).map_err(|e| {
        let _ = fs::remove_file(staged_new_path);
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            format!(
                "No permission to replace {} — download manually from the release page.",
                exe.display()
            )
        } else {
            format!("failed to back up current executable: {e}")
        }
    })?;

    if let Err(err) = fs::rename(staged_new_path, exe) {
        let _ = fs::rename(&old_path, exe);
        let _ = fs::remove_file(staged_new_path);
        return Err(format!("failed to install updated executable: {err}"));
    }

    Ok(())
}

pub fn swap_and_relaunch(
    staged_new_path: &Path,
    prepare_for_relaunch: impl FnOnce(),
) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("failed to locate current executable: {e}"))?;

    // Perform the file swap FIRST so that if renaming fails (e.g., PermissionDenied or AV lock),
    // the caller's audio engine and UI polling remain untouched and running.
    swap_binaries(&exe, staged_new_path)?;

    prepare_for_relaunch();

    std::process::Command::new(&exe)
        .spawn()
        .map_err(|e| format!("updated successfully, but failed to relaunch: {e}"))?;

    Ok(())
}

#[cfg(target_os = "windows")]
mod winhttp {
    use super::*;
    use core::ffi::c_void;
    use std::io::Write;

    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
    const WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP: u32 = 1;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(
            psz_agent_w: *const u16,
            dw_access_type: u32,
            psz_proxy_w: *const u16,
            psz_proxy_bypass_w: *const u16,
            dw_flags: u32,
        ) -> *mut c_void;
        fn WinHttpConnect(
            h_session: *mut c_void,
            pswz_server_name: *const u16,
            n_server_port: u16,
            dw_reserved: u32,
        ) -> *mut c_void;
        fn WinHttpOpenRequest(
            h_connect: *mut c_void,
            pwsz_verb: *const u16,
            pwsz_object_name: *const u16,
            pwsz_version: *const u16,
            pwsz_referrer: *const u16,
            ppwsz_accept_types: *const *const u16,
            dw_flags: u32,
        ) -> *mut c_void;
        fn WinHttpSendRequest(
            h_request: *mut c_void,
            lpsz_headers: *const u16,
            dw_headers_length: u32,
            lp_optional: *const c_void,
            dw_optional_length: u32,
            dw_total_length: u32,
            dw_context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(h_request: *mut c_void, lp_reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            h_request: *mut c_void,
            dw_info_level: u32,
            pwsz_name: *const u16,
            lp_buffer: *mut c_void,
            lpdw_buffer_length: *mut u32,
            lpdw_index: *mut u32,
        ) -> i32;
        fn WinHttpReadData(
            h_request: *mut c_void,
            lp_buffer: *mut c_void,
            dw_number_of_bytes_to_read: u32,
            lpdw_number_of_bytes_read: *mut u32,
        ) -> i32;
        fn WinHttpSetOption(
            h_internet: *mut c_void,
            dw_option: u32,
            lp_buffer: *const c_void,
            dw_buffer_length: u32,
        ) -> i32;
        fn WinHttpSetTimeouts(
            h_internet: *mut c_void,
            n_resolve_timeout: i32,
            n_connect_timeout: i32,
            n_send_timeout: i32,
            n_receive_timeout: i32,
        ) -> i32;
        fn WinHttpCloseHandle(h_internet: *mut c_void) -> i32;
    }

    struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn last_os_error(ctx: &str) -> String {
        format!("{ctx}: {}", std::io::Error::last_os_error())
    }

    struct OpenRequest {
        _session: Handle,
        _connect: Handle,
        request: Handle,
        content_length: Option<u64>,
    }

    fn open_https_get(url: &str, accept_github_json: bool) -> Result<OpenRequest, String> {
        let (host, port, path) = parse_https_url(url)?;
        let agent = to_wide(&format!("MagicMic/{}", crate::APP_VERSION));

        let raw_session = unsafe {
            let h = WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            );
            if h.is_null() {
                WinHttpOpen(
                    agent.as_ptr(),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                )
            } else {
                h
            }
        };
        if raw_session.is_null() {
            return Err(last_os_error("failed to initialize WinHTTP session"));
        }
        let session = Handle(raw_session);

        unsafe {
            let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
            let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
            let _ = WinHttpSetOption(
                session.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&policy as *const u32).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            );
        }

        let host_w = to_wide(&host);
        let raw_connect = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
        if raw_connect.is_null() {
            return Err(last_os_error("failed to connect to GitHub"));
        }
        let connect = Handle(raw_connect);

        let verb_w = to_wide("GET");
        let path_w = to_wide(&path);
        let raw_request = unsafe {
            WinHttpOpenRequest(
                connect.0,
                verb_w.as_ptr(),
                path_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        };
        if raw_request.is_null() {
            return Err(last_os_error("failed to open HTTPS request"));
        }
        let request = Handle(raw_request);

        let headers = if accept_github_json {
            Some(to_wide(
                "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n",
            ))
        } else {
            None
        };
        let (hdr_ptr, hdr_len) = match &headers {
            Some(w) => (w.as_ptr(), (w.len() - 1) as u32),
            None => (std::ptr::null(), 0),
        };

        let sent = unsafe {
            WinHttpSendRequest(request.0, hdr_ptr, hdr_len, std::ptr::null(), 0, 0, 0)
        };
        if sent == 0 {
            return Err(last_os_error("HTTPS request failed"));
        }

        let recv = unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) };
        if recv == 0 {
            return Err(last_os_error("failed to receive HTTPS response"));
        }

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let ok_status = unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&mut status as *mut u32).cast::<c_void>(),
                &mut status_len,
                std::ptr::null_mut(),
            )
        };
        if ok_status == 0 {
            return Err(last_os_error("failed to read HTTP status code"));
        }
        if status != 200 {
            let msg = match status {
                403 => "GitHub API rate limit reached (HTTP 403). Try again later.".to_string(),
                404 => "No published release found on GitHub (HTTP 404).".to_string(),
                _ => format!("GitHub returned HTTP {status}."),
            };
            return Err(msg);
        }

        let mut cl: u32 = 0;
        let mut cl_len = std::mem::size_of::<u32>() as u32;
        let content_length = unsafe {
            let ok_cl = WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&mut cl as *mut u32).cast::<c_void>(),
                &mut cl_len,
                std::ptr::null_mut(),
            );
            if ok_cl != 0 && cl > 0 {
                Some(cl as u64)
            } else {
                None
            }
        };

        Ok(OpenRequest {
            _session: session,
            _connect: connect,
            request,
            content_length,
        })
    }

    pub(super) fn get_bytes(
        url: &str,
        accept_github_json: bool,
        max_bytes: usize,
    ) -> Result<Vec<u8>, String> {
        let req = open_https_get(url, accept_github_json)?;
        let mut out = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            let mut read: u32 = 0;
            let ok = unsafe {
                WinHttpReadData(
                    req.request.0,
                    buf.as_mut_ptr().cast::<c_void>(),
                    buf.len() as u32,
                    &mut read,
                )
            };
            if ok == 0 {
                return Err(last_os_error("failed reading HTTPS response"));
            }
            if read == 0 {
                break;
            }
            if out.len() + read as usize > max_bytes {
                return Err("HTTPS response exceeded size limit".to_string());
            }
            out.extend_from_slice(&buf[..read as usize]);
        }
        Ok(out)
    }

    pub(super) fn download_to_file(
        url: &str,
        dest: &Path,
        on_progress: impl Fn(u64, Option<u64>),
    ) -> Result<String, String> {
        let req = open_https_get(url, false)?;
        let mut file = File::create(dest).map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                format!(
                    "No permission to write to {} — download manually from the release page.",
                    dest.display()
                )
            } else {
                format!("failed to create update file {}: {e}", dest.display())
            }
        })?;

        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut total_read = 0u64;
        let mut next_report = PROGRESS_STEP_BYTES;

        let result = (|| -> Result<String, String> {
            loop {
                let mut read: u32 = 0;
                let ok = unsafe {
                    WinHttpReadData(
                        req.request.0,
                        buf.as_mut_ptr().cast::<c_void>(),
                        buf.len() as u32,
                        &mut read,
                    )
                };
                if ok == 0 {
                    return Err(last_os_error("download interrupted"));
                }
                if read == 0 {
                    break;
                }
                let slice = &buf[..read as usize];
                file.write_all(slice)
                    .map_err(|e| format!("failed writing update file: {e}"))?;
                hasher.update(slice);
                total_read += read as u64;
                if total_read >= next_report {
                    on_progress(total_read, req.content_length);
                    next_report = total_read + PROGRESS_STEP_BYTES;
                }
            }
            file.flush()
                .map_err(|e| format!("failed flushing update file: {e}"))?;
            on_progress(total_read, req.content_length.or(Some(total_read)));
            Ok(format_hex(&hasher.finalize()))
        })();

        drop(file);
        if result.is_err() {
            let _ = fs::remove_file(dest);
        }
        result
    }
}

#[cfg(target_os = "windows")]
fn winhttp_get_bytes(url: &str, accept_github_json: bool, max_bytes: usize) -> Result<Vec<u8>, String> {
    winhttp::get_bytes(url, accept_github_json, max_bytes)
}

#[cfg(target_os = "windows")]
fn winhttp_download_to_file(
    url: &str,
    dest: &Path,
    on_progress: impl Fn(u64, Option<u64>),
) -> Result<String, String> {
    winhttp::download_to_file(url, dest, on_progress)
}

#[cfg(not(target_os = "windows"))]
fn winhttp_get_bytes(
    _url: &str,
    _accept_github_json: bool,
    _max_bytes: usize,
) -> Result<Vec<u8>, String> {
    Err("Auto-update is only supported on Windows.".to_string())
}

#[cfg(not(target_os = "windows"))]
fn winhttp_download_to_file(
    _url: &str,
    _dest: &Path,
    _on_progress: impl Fn(u64, Option<u64>),
) -> Result<String, String> {
    Err("Auto-update is only supported on Windows.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn semver_comparison_handles_dev_and_stable_versions() {
        assert!(is_newer_version("v0.4.0", "v0.5.0-dev"));
        assert!(is_newer_version("v0.5.0-dev", "v0.5.0"));
        assert!(is_newer_version("0.4.0", "v0.4.1"));
        assert!(!is_newer_version("v0.4.0", "0.4.0"));
        assert!(!is_newer_version("v0.5.0", "v0.4.9"));
        assert!(is_dev_version("v0.5.0-dev"));
        assert!(!is_dev_version("v0.4.0"));
    }

    #[test]
    fn parse_https_url_accepts_https_and_rejects_http() {
        let (host, port, path) =
            parse_https_url("https://api.github.com/repos/Defenex/MagicMic/releases/latest")
                .expect("https URL should parse");
        assert_eq!(host, "api.github.com");
        assert_eq!(port, 443);
        assert_eq!(path, "/repos/Defenex/MagicMic/releases/latest");

        let (host2, port2, path2) =
            parse_https_url("https://example.com:8443").expect("https with port");
        assert_eq!(host2, "example.com");
        assert_eq!(port2, 8443);
        assert_eq!(path2, "/");

        assert!(parse_https_url("http://github.com/foo").is_err());
        assert!(parse_https_url("https:///nohost").is_err());
    }

    #[test]
    fn parse_github_release_extracts_exe_and_checksums_and_skips_prerelease() {
        let valid = r#"{
            "tag_name": "v0.5.0",
            "html_url": "https://github.com/Defenex/MagicMic/releases/tag/v0.5.0",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "MagicMic-v0.5.0-windows-x64.exe",
                    "browser_download_url": "https://github.com/Defenex/MagicMic/releases/download/v0.5.0/MagicMic-v0.5.0-windows-x64.exe",
                    "size": 61234567
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/Defenex/MagicMic/releases/download/v0.5.0/SHA256SUMS.txt",
                    "size": 256
                }
            ]
        }"#;
        let info = parse_github_release(valid).expect("valid release should parse");
        assert_eq!(info.tag, "v0.5.0");
        assert_eq!(info.version, "0.5.0");
        assert_eq!(info.asset_name, "MagicMic-v0.5.0-windows-x64.exe");
        assert_eq!(info.asset_size, Some(61_234_567));

        let pre = valid.replace("\"prerelease\": false", "\"prerelease\": true");
        assert!(parse_github_release(&pre).is_err());

        let no_sums = r#"{
            "tag_name": "v0.5.0",
            "html_url": "https://github.com/Defenex/MagicMic/releases/tag/v0.5.0",
            "assets": [
                {
                    "name": "MagicMic-v0.5.0-windows-x64.exe",
                    "browser_download_url": "https://github.com/Defenex/MagicMic/releases/download/v0.5.0/MagicMic-v0.5.0-windows-x64.exe"
                }
            ]
        }"#;
        assert!(parse_github_release(no_sums).is_err());

        let evil_host = valid.replace(
            "https://github.com/Defenex/MagicMic/releases/tag/v0.5.0",
            "https://evil.example/releases/tag/v0.5.0",
        );
        assert!(parse_github_release(&evil_host).is_err());

        let cmd_inj = valid.replace(
            "https://github.com/Defenex/MagicMic/releases/tag/v0.5.0",
            "https://github.com/Defenex/MagicMic/releases/tag/v0.5.0&calc",
        );
        assert!(parse_github_release(&cmd_inj).is_err());
    }

    #[test]
    fn parse_sha256sums_handles_bom_and_crlf() {
        let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let text = format!(
            "\u{feff}#comment_without_whitespace\r\nmalformedline\r\n{hash}  MagicMic-v0.5.0-windows-x64.exe\r\n{hash}  MagicMic-v0.5.0-windows-x64.zip\r\n"
        );
        assert_eq!(
            parse_sha256sums(&text, "MagicMic-v0.5.0-windows-x64.exe"),
            Some(hash.to_string())
        );
        assert!(parse_sha256sums(&text, "other.exe").is_none());
    }

    #[test]
    fn swap_binaries_swaps_and_rolls_back_on_missing_staged_file() {
        let dir = std::env::temp_dir().join(format!("magicmic_swap_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let exe = dir.join("MagicMic.exe");
        let staged = dir.join("MagicMic.exe.new");
        let old = with_appended_suffix(&exe, "old");

        fs::write(&exe, b"v1").expect("write v1");
        // Missing staged file must roll back v1 into place and return Err.
        assert!(swap_binaries(&exe, &staged).is_err());
        assert_eq!(fs::read(&exe).expect("read rolled back exe"), b"v1");
        assert!(!old.exists());

        // Valid staged file swaps cleanly.
        fs::write(&staged, b"v2").expect("write v2");
        swap_binaries(&exe, &staged).expect("swap should succeed");
        assert_eq!(fs::read(&exe).expect("read swapped exe"), b"v2");
        assert_eq!(fs::read(&old).expect("read backup exe"), b"v1");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_file_sha256_accepts_matching_and_rejects_mismatch() {
        let path = std::env::temp_dir().join(format!("magicmic_sha256_test_{}.bin", std::process::id()));
        {
            let mut f = File::create(&path).expect("create temp file");
            f.write_all(b"hello magicmic").expect("write temp file");
        }
        let mut hasher = Sha256::new();
        hasher.update(b"hello magicmic");
        let good = format_hex(&hasher.finalize());
        assert!(verify_file_sha256(&path, &good).is_ok());
        assert!(verify_file_sha256(&path, &"0".repeat(64)).is_err());
        let _ = fs::remove_file(&path);
    }
}

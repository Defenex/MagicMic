/// Outcome of requesting an elevated Windows PnP USB device restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsbResetOutcome {
    Restarted { instance_id: String },
    RebootRequired { instance_id: String },
    Cancelled,
}

/// Extracts the uppercase `VID_XXXX&PID_YYYY` pair from a `USB\...` PnP instance ID.
/// Returns `None` for non-USB devices or hubs/root hubs lacking both `VID_` and `PID_`.
pub fn extract_usb_vid_pid(instance_id: &str) -> Option<String> {
    let trimmed = instance_id.trim();
    if !trimmed
        .as_bytes()
        .get(..4)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"USB\\"))
    {
        return None;
    }
    let hardware_part = trimmed[4..].split('\\').next()?.to_ascii_uppercase();
    let mut vid: Option<&str> = None;
    let mut pid: Option<&str> = None;
    for seg in hardware_part.split('&') {
        if let Some(rest) = seg.strip_prefix("VID_") {
            if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_hexdigit()) {
                vid = Some(seg);
            }
        } else if let Some(rest) = seg.strip_prefix("PID_") {
            if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_hexdigit()) {
                pid = Some(seg);
            }
        }
    }
    match (vid, pid) {
        (Some(v), Some(p)) => Some(format!("{v}&{p}")),
        _ => None,
    }
}

/// Walks ancestor PnP instance IDs (ordered child -> parent -> root) and returns the
/// exact USB device instance ID for the microphone — promoting composite interfaces
/// (e.g., `USB\VID_2708&PID_0006&MI_00\...`) to their matching composite root
/// (`USB\VID_2708&PID_0006\...`) while never selecting a parent USB hub or controller.
pub fn select_usb_device_from_ancestors(ancestors: &[String]) -> Option<String> {
    let mut selected: Option<(String, String)> = None;
    for anc in ancestors {
        match extract_usb_vid_pid(anc) {
            Some(vid_pid) => match &selected {
                None => {
                    selected = Some((anc.clone(), vid_pid));
                }
                Some((_, current_vid_pid)) if *current_vid_pid == vid_pid => {
                    // Same VID/PID parent: composite USB root of the same device.
                    selected = Some((anc.clone(), vid_pid));
                }
                Some(_) => {
                    // Different VID/PID means we crossed into a USB hub — stop immediately!
                    break;
                }
            },
            None => {
                if selected.is_some() {
                    // Crossed into a root hub, PCI bridge, or ACPI node — stop immediately!
                    break;
                }
            }
        }
    }
    selected.map(|(id, _)| id)
}

/// Ensures a PnP instance ID contains only safe characters before passing it to `pnputil`.
pub fn is_safe_pnp_instance_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '\\' | '&' | '_' | '-' | '.' | '{' | '}')
        })
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use core::ffi::c_void;

    const CR_SUCCESS: u32 = 0;
    const CM_LOCATE_DEVNODE_NORMAL: u32 = 0;
    const CM_LOCATE_DEVNODE_PHANTOM: u32 = 1;
    const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
    const ERROR_CANCELLED: i32 = 1223;
    const ERROR_SUCCESS_REBOOT_REQUIRED: u32 = 3010;
    const SW_HIDE: i32 = 0;
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 0x0000_0102;
    const WAIT_TIMEOUT_MS: u32 = 15_000;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const COINIT_DISABLE_OLE1DDE: u32 = 0x4;
    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;

    #[repr(C)]
    struct ShellExecuteInfoW {
        cb_size: u32,
        f_mask: u32,
        hwnd: *mut c_void,
        lp_verb: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show: i32,
        h_inst_app: *mut c_void,
        lp_id_list: *mut c_void,
        lp_class: *const u16,
        hkey_class: *mut c_void,
        dw_hot_key: u32,
        h_icon_or_monitor: *mut c_void,
        h_process: *mut c_void,
    }

    #[link(name = "cfgmgr32")]
    extern "system" {
        fn CM_Locate_DevNodeW(
            pdn_dev_inst: *mut u32,
            p_device_id: *const u16,
            ul_flags: u32,
        ) -> u32;
        fn CM_Get_Parent(pdn_dev_inst: *mut u32, dn_dev_inst: u32, ul_flags: u32) -> u32;
        fn CM_Get_Device_IDW(
            dn_dev_inst: u32,
            buffer: *mut u16,
            buffer_len: u32,
            ul_flags: u32,
        ) -> u32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteExW(p_exec_info: *mut ShellExecuteInfoW) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemDirectoryW(lp_buffer: *mut u16, u_size: u32) -> u32;
        fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
        fn GetExitCodeProcess(h_process: *mut c_void, lp_exit_code: *mut u32) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
    }

    struct ComStaGuard {
        should_uninit: bool,
    }

    impl ComStaGuard {
        fn init() -> Self {
            let hr = unsafe {
                CoInitializeEx(
                    std::ptr::null_mut(),
                    COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
                )
            };
            let should_uninit = hr >= 0 && hr != RPC_E_CHANGED_MODE;
            Self { should_uninit }
        }
    }

    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn system32_pnputil_path() -> Result<String, String> {
        let mut buf = [0u16; 260];
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
        if len == 0 || len as usize >= buf.len() {
            return Err("Could not resolve Windows System32 directory.".to_string());
        }
        let sys_dir = String::from_utf16_lossy(&buf[..len as usize]);
        Ok(format!(r"{sys_dir}\pnputil.exe"))
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn get_device_id(dev_inst: u32) -> Option<String> {
        let mut buf = [0u16; 512];
        let cr = unsafe { CM_Get_Device_IDW(dev_inst, buf.as_mut_ptr(), buf.len() as u32, 0) };
        if cr != CR_SUCCESS {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    pub(super) fn resolve_usb_pnp_instance_id(wasapi_endpoint_id: &str) -> Result<String, String> {
        let swd_id = format!("SWD\\MMDEVAPI\\{wasapi_endpoint_id}");
        let swd_w = to_wide(&swd_id);
        let mut dev_inst: u32 = 0;

        let cr = unsafe {
            let first = CM_Locate_DevNodeW(&mut dev_inst, swd_w.as_ptr(), CM_LOCATE_DEVNODE_NORMAL);
            if first == CR_SUCCESS {
                first
            } else {
                CM_Locate_DevNodeW(&mut dev_inst, swd_w.as_ptr(), CM_LOCATE_DEVNODE_PHANTOM)
            }
        };
        if cr != CR_SUCCESS {
            return Err(format!(
                "Could not locate Windows audio endpoint in device tree (cfgmgr32 error 0x{cr:x})."
            ));
        }

        let mut ancestors = Vec::new();
        let mut current = dev_inst;
        for _ in 0..8 {
            let mut parent: u32 = 0;
            let parent_cr = unsafe { CM_Get_Parent(&mut parent, current, 0) };
            if parent_cr != CR_SUCCESS || parent == 0 {
                break;
            }
            if let Some(id) = get_device_id(parent) {
                ancestors.push(id);
            }
            current = parent;
        }

        tracing::info!("Resolved audio endpoint ancestors for {wasapi_endpoint_id}: {ancestors:?}");

        select_usb_device_from_ancestors(&ancestors).ok_or_else(|| {
            "Selected microphone does not appear to be a USB device (no USB parent found)."
                .to_string()
        })
    }

    pub(super) fn restart_mic_usb_device_elevated(
        wasapi_endpoint_id: &str,
    ) -> Result<UsbResetOutcome, String> {
        let instance_id = resolve_usb_pnp_instance_id(wasapi_endpoint_id)?;
        if !is_safe_pnp_instance_id(&instance_id) {
            return Err(format!(
                "Refusing to reset unexpected PnP instance ID: {instance_id}"
            ));
        }

        let _com = ComStaGuard::init();
        let pnputil_path = system32_pnputil_path()?;
        let verb = to_wide("runas");
        let file = to_wide(&pnputil_path);
        let params = to_wide(&format!("/restart-device \"{instance_id}\""));
        let mut sei = ShellExecuteInfoW {
            cb_size: std::mem::size_of::<ShellExecuteInfoW>() as u32,
            f_mask: SEE_MASK_NOCLOSEPROCESS,
            hwnd: std::ptr::null_mut(),
            lp_verb: verb.as_ptr(),
            lp_file: file.as_ptr(),
            lp_parameters: params.as_ptr(),
            lp_directory: std::ptr::null(),
            n_show: SW_HIDE,
            h_inst_app: std::ptr::null_mut(),
            lp_id_list: std::ptr::null_mut(),
            lp_class: std::ptr::null(),
            hkey_class: std::ptr::null_mut(),
            dw_hot_key: 0,
            h_icon_or_monitor: std::ptr::null_mut(),
            h_process: std::ptr::null_mut(),
        };

        let ok = unsafe { ShellExecuteExW(&mut sei) };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_CANCELLED) {
                return Ok(UsbResetOutcome::Cancelled);
            }
            return Err(format!("Failed to launch elevated USB device reset: {err}"));
        }

        if sei.h_process.is_null() {
            return Ok(UsbResetOutcome::Restarted { instance_id });
        }

        let wait = unsafe { WaitForSingleObject(sei.h_process, WAIT_TIMEOUT_MS) };
        if wait != WAIT_OBJECT_0 {
            unsafe {
                CloseHandle(sei.h_process);
            }
            return if wait == WAIT_TIMEOUT {
                Err(format!(
                    "Timed out waiting for pnputil to restart {instance_id}."
                ))
            } else {
                Err(format!(
                    "Failed waiting for pnputil (WaitForSingleObject returned 0x{wait:x})."
                ))
            };
        }

        let mut exit_code: u32 = u32::MAX;
        let got_code = unsafe { GetExitCodeProcess(sei.h_process, &mut exit_code) };
        unsafe {
            CloseHandle(sei.h_process);
        }

        if got_code == 0 {
            return Err("Launched pnputil, but could not read its exit code.".to_string());
        }
        tracing::info!("pnputil /restart-device \"{instance_id}\" exited with code {exit_code}");
        match exit_code {
            0 => Ok(UsbResetOutcome::Restarted { instance_id }),
            ERROR_SUCCESS_REBOOT_REQUIRED => Ok(UsbResetOutcome::RebootRequired { instance_id }),
            other => Err(format!(
                "pnputil exited with code {other} while restarting {instance_id}"
            )),
        }
    }
}

#[cfg(target_os = "windows")]
pub fn restart_mic_usb_device_elevated(
    wasapi_endpoint_id: &str,
) -> Result<UsbResetOutcome, String> {
    win::restart_mic_usb_device_elevated(wasapi_endpoint_id)
}

#[cfg(not(target_os = "windows"))]
pub fn restart_mic_usb_device_elevated(
    _wasapi_endpoint_id: &str,
) -> Result<UsbResetOutcome, String> {
    Err("USB device reset is only supported on Windows.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_usb_device_promotes_composite_interface_without_touching_hub() {
        let ancestors = vec![
            r"USB\VID_2708&PID_0006&MI_00\7&12345678&0&0000".to_string(),
            r"USB\VID_2708&PID_0006\EVO4-SERIAL".to_string(),
            r"USB\VID_0BDA&PID_5411\6&AABBCCDD&0&1".to_string(),
            r"USB\ROOT_HUB30\5&11223344&0&0".to_string(),
            r"PCI\VEN_1022&DEV_149C&SUBSYS_00000000&REV_00\4&0&0".to_string(),
        ];
        assert_eq!(
            select_usb_device_from_ancestors(&ancestors).as_deref(),
            Some(r"USB\VID_2708&PID_0006\EVO4-SERIAL")
        );
    }

    #[test]
    fn select_usb_device_handles_custom_driver_node_and_non_composite_usb() {
        let custom = vec![
            r"EVOAUDIO\AUDIO_NODE\8&11111111&0&0".to_string(),
            r"USB\VID_2708&PID_0006&MI_00\7&12345678&0&0000".to_string(),
            r"USB\VID_2708&PID_0006\EVO4-SERIAL".to_string(),
            r"USB\ROOT_HUB30\5&11223344&0&0".to_string(),
        ];
        assert_eq!(
            select_usb_device_from_ancestors(&custom).as_deref(),
            Some(r"USB\VID_2708&PID_0006\EVO4-SERIAL")
        );

        let single = vec![
            r"USB\VID_0FD9&PID_0070\0123456789".to_string(),
            r"USB\ROOT_HUB30\5&11223344&0&0".to_string(),
        ];
        assert_eq!(
            select_usb_device_from_ancestors(&single).as_deref(),
            Some(r"USB\VID_0FD9&PID_0070\0123456789")
        );
    }

    #[test]
    fn select_usb_device_rejects_non_usb_hdaudio_and_root_hubs() {
        let hdaudio = vec![
            r"HDAUDIO\FUNC_01&VEN_10EC&DEV_1220&SUBSYS_00000000\5&123456&0&0001".to_string(),
            r"PCI\VEN_1022&DEV_1487\4&0&0".to_string(),
        ];
        assert!(select_usb_device_from_ancestors(&hdaudio).is_none());

        let hub_only = vec![
            r"USB\ROOT_HUB30\5&11223344&0&0".to_string(),
            r"PCI\VEN_1022&DEV_149C\4&0&0".to_string(),
        ];
        assert!(select_usb_device_from_ancestors(&hub_only).is_none());
    }

    #[test]
    fn safe_pnp_instance_id_rejects_shell_metacharacters() {
        assert!(is_safe_pnp_instance_id(r"USB\VID_2708&PID_0006\EVO4-SERIAL"));
        assert!(is_safe_pnp_instance_id(
            r"USB\VID_0FD9&PID_0070&MI_00\6&12AB&0&0000"
        ));
        assert!(!is_safe_pnp_instance_id(""));
        assert!(!is_safe_pnp_instance_id(r#"USB\VID_1234&PID_5678\" ; calc"#));
        assert!(!is_safe_pnp_instance_id(r"USB\VID_1234&PID_5678\A B"));
        assert!(!is_safe_pnp_instance_id(r"USB\VID_1234&PID_5678\A|B"));
    }

    #[test]
    fn extract_usb_vid_pid_handles_non_ascii_without_panicking() {
        assert_eq!(extract_usb_vid_pid("éaé"), None);
        assert_eq!(extract_usb_vid_pid("USB\\é"), None);
        assert_eq!(extract_usb_vid_pid("🦀"), None);
    }
}

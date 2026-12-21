use crate::{AudioDeviceInfo, AudioError, DeviceDiscoveryReport};
use magicmic_core::HardwareCatalog;
use tracing::{debug, warn};
use wasapi::{Device, DeviceEnumerator, DeviceState, Direction};

/// Known virtual audio cable name fragments (matched case-insensitively).
const VIRTUAL_CABLE_PATTERNS: &[&str] = &[
    "cable input",
    "vb-audio",
    "voicemeeter",
    "virtual audio cable",
];

/// Returns `true` if the Windows audio endpoint friendly name matches a known
/// virtual audio cable (VB-Cable, Voicemeeter, Virtual Audio Cable, etc.).
pub fn is_virtual_cable_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    VIRTUAL_CABLE_PATTERNS.iter().any(|p| lower.contains(p))
}

/// RAII guard for per-thread COM initialization (Multithreaded Apartment).
///
/// Must be declared *before* any COM/WASAPI objects in the same scope so that
/// Rust's reverse drop order drops all COM interfaces prior to `CoUninitialize`.
pub(crate) struct ComGuard {
    should_uninitialize: bool,
}

impl ComGuard {
    /// Initializes COM in MTA mode on the current thread.
    ///
    /// Safe to call even if COM was already initialized in MTA or STA mode on
    /// this thread: `S_OK`/`S_FALSE` are balanced with `CoUninitialize` on drop,
    /// while `RPC_E_CHANGED_MODE` leaves the existing apartment untouched.
    pub(crate) fn init_mta() -> Self {
        const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;
        let hr = wasapi::initialize_mta();
        if hr.is_ok() {
            Self {
                should_uninitialize: true,
            }
        } else if hr.0 == RPC_E_CHANGED_MODE {
            debug!("COM already initialized with a different apartment mode on this thread");
            Self {
                should_uninitialize: false,
            }
        } else {
            warn!("CoInitializeEx(COINIT_MULTITHREADED) failed: {hr:?}");
            Self {
                should_uninitialize: false,
            }
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninitialize {
            // SAFETY: Balanced with a successful `initialize_mta()` call on the
            // same thread, and callers declare `ComGuard` before any WASAPI objects
            // so all COM pointers are released before this runs.
            unsafe {
                wasapi::deinitialize();
            }
        }
    }
}

/// RAII guard registering the current thread with Windows MMCSS (`"Pro Audio"`)
/// so real-time audio capture, DSP, and render threads are prioritized by the scheduler.
pub(crate) struct MmcssGuard {
    #[cfg(target_os = "windows")]
    handle: *mut core::ffi::c_void,
}

impl MmcssGuard {
    pub(crate) fn pro_audio() -> Self {
        #[cfg(target_os = "windows")]
        {
            #[link(name = "avrt")]
            extern "system" {
                fn AvSetMmThreadCharacteristicsW(
                    task_name: *const u16,
                    task_index: *mut u32,
                ) -> *mut core::ffi::c_void;
            }
            let name: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
            let mut task_index: u32 = 0;
            let handle = unsafe { AvSetMmThreadCharacteristicsW(name.as_ptr(), &mut task_index) };
            if handle.is_null() {
                debug!(
                    "AvSetMmThreadCharacteristicsW(\"Pro Audio\") unavailable on this thread"
                );
            }
            Self { handle }
        }
        #[cfg(not(target_os = "windows"))]
        {
            Self {}
        }
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "windows")]
        if !self.handle.is_null() {
            #[link(name = "avrt")]
            extern "system" {
                fn AvRevertMmThreadCharacteristics(avrt_handle: *mut core::ffi::c_void) -> i32;
            }
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(self.handle);
            }
        }
    }
}

fn friendly_name(device: &Device, fallback_id: &str) -> String {
    device
        .get_friendlyname()
        .or_else(|_| device.get_description())
        .unwrap_or_else(|_| fallback_id.to_string())
}

fn enumerate_direction(
    enumerator: &DeviceEnumerator,
    direction: Direction,
    catalog: &HardwareCatalog,
) -> Vec<AudioDeviceInfo> {
    let default_id = enumerator
        .get_default_device(direction)
        .and_then(|d| d.get_id())
        .ok();

    let collection = match enumerator.get_device_collection(direction) {
        Ok(c) => c,
        Err(err) => {
            debug!("No {direction} audio endpoints available: {err}");
            return Vec::new();
        }
    };

    let mut devices = Vec::new();
    for item in &collection {
        let device = match item {
            Ok(d) => d,
            Err(err) => {
                debug!("Skipping unreadable {direction} endpoint: {err}");
                continue;
            }
        };

        let id = match device.get_id() {
            Ok(id) => id,
            Err(err) => {
                debug!("Skipping {direction} endpoint with missing ID: {err}");
                continue;
            }
        };

        let name = friendly_name(&device, &id);
        let is_default = default_id.as_deref() == Some(id.as_str());
        let is_virtual_cable = is_virtual_cable_name(&name);
        let suggested_mic_id = if direction == Direction::Capture {
            catalog.suggest_mic_for_device(&name).map(|m| m.id.clone())
        } else {
            None
        };

        devices.push(AudioDeviceInfo {
            id,
            name,
            is_default,
            is_virtual_cable,
            suggested_mic_id,
        });
    }

    devices
}

/// Picks the preferred virtual cable endpoint ID from enumerated render devices.
pub(crate) fn select_virtual_cable_id(outputs: &[AudioDeviceInfo]) -> Option<String> {
    // Prefer an explicit VB-Cable "CABLE Input" endpoint if present.
    outputs
        .iter()
        .find(|d| d.is_virtual_cable && d.name.to_ascii_lowercase().contains("cable input"))
        .or_else(|| outputs.iter().find(|d| d.is_virtual_cable))
        .map(|d| d.id.clone())
}

/// Enumerates active Windows WASAPI capture and render audio endpoints.
///
/// Never panics when COM returns errors or when zero endpoints are present.
pub fn discover_devices() -> DeviceDiscoveryReport {
    let _com = ComGuard::init_mta();
    let enumerator = match DeviceEnumerator::new() {
        Ok(e) => e,
        Err(err) => {
            warn!("Failed to create WASAPI DeviceEnumerator: {err}");
            return DeviceDiscoveryReport::default();
        }
    };

    let catalog = HardwareCatalog::load_embedded();
    let inputs = enumerate_direction(&enumerator, Direction::Capture, &catalog);
    let outputs = enumerate_direction(&enumerator, Direction::Render, &catalog);
    let detected_virtual_cable_id = select_virtual_cable_id(&outputs);

    DeviceDiscoveryReport {
        inputs,
        outputs,
        detected_virtual_cable_id,
    }
}

/// Normalizes a Windows audio endpoint friendly name for fallback matching
/// across USB port moves (e.g., strips a leading `"2- "` numeric prefix).
pub(crate) fn normalize_device_name(name: &str) -> String {
    let trimmed = name.trim();
    let stripped = if let Some(dash_idx) = trimmed.find("- ") {
        let prefix = &trimmed[..dash_idx];
        if !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()) {
            trimmed[dash_idx + 2..].trim()
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    stripped.to_ascii_lowercase()
}

/// Selects a matching capture endpoint from active inputs.
///
/// Matching order when a preference is given:
/// 1. Exact endpoint ID match.
/// 2. Exact case-insensitive friendly name match.
/// 3. Unique normalized friendly name match (ignoring Windows `"N- "` prefixes).
///
/// Never falls back to an unrelated microphone when a specific device is preferred.
pub(crate) fn select_matching_input(
    inputs: &[AudioDeviceInfo],
    preferred_id: Option<&str>,
    preferred_name: Option<&str>,
) -> Option<AudioDeviceInfo> {
    if preferred_id.is_none() && preferred_name.is_none() {
        return inputs
            .iter()
            .find(|d| d.is_default)
            .or_else(|| inputs.first())
            .cloned();
    }

    if let Some(id) = preferred_id {
        if let Some(found) = inputs.iter().find(|d| d.id == id) {
            return Some(found.clone());
        }
    }

    if let Some(name) = preferred_name {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            if let Some(found) = inputs
                .iter()
                .find(|d| d.name.trim().eq_ignore_ascii_case(trimmed))
            {
                return Some(found.clone());
            }

            let target = normalize_device_name(trimmed);
            if !target.is_empty() {
                let matches: Vec<&AudioDeviceInfo> = inputs
                    .iter()
                    .filter(|d| normalize_device_name(&d.name) == target)
                    .collect();
                if matches.len() == 1 {
                    return Some(matches[0].clone());
                }
            }
        }
    }

    None
}

/// Resolves an active WASAPI capture endpoint matching the preferred ID/name
/// (or the system default when both are `None`).
///
/// Always verifies `DeviceState::Active` because `IMMDeviceEnumerator::GetDevice`
/// succeeds even for unplugged or disabled endpoints.
pub(crate) fn resolve_capture_device(
    enumerator: &DeviceEnumerator,
    preferred_id: Option<&str>,
    preferred_name: Option<&str>,
) -> Result<Option<(Device, String, String)>, AudioError> {
    // 1. Direct ID lookup (must verify direction and Active state).
    if let Some(id) = preferred_id.filter(|s| !s.is_empty()) {
        if let Ok(dev) = enumerator.get_device(id) {
            if dev.get_direction() == Direction::Capture
                && matches!(dev.get_state(), Ok(DeviceState::Active))
            {
                let fallback = preferred_name
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Input Device");
                let name = friendly_name(&dev, fallback);
                return Ok(Some((dev, id.to_string(), name)));
            }
        }
    }

    // 2. Default capture endpoint when no specific device is requested.
    if preferred_id.is_none() && preferred_name.is_none() {
        if let Ok(dev) = enumerator.get_default_device(Direction::Capture) {
            if matches!(dev.get_state(), Ok(DeviceState::Active)) {
                if let Ok(id) = dev.get_id() {
                    let name = friendly_name(&dev, "Input Device");
                    return Ok(Some((dev, id, name)));
                }
            }
        }
    }

    // 3. Enumerate active capture endpoints and run deterministic fallback matching.
    let default_id = enumerator
        .get_default_device(Direction::Capture)
        .and_then(|d| d.get_id())
        .ok();

    let collection = match enumerator.get_device_collection(Direction::Capture) {
        Ok(c) => c,
        Err(err) => {
            debug!("No Capture audio endpoints available while resolving: {err}");
            return Ok(None);
        }
    };

    let mut active_inputs = Vec::new();
    for item in &collection {
        let device = match item {
            Ok(d) => d,
            Err(err) => {
                debug!("Skipping unreadable Capture endpoint: {err}");
                continue;
            }
        };
        if !matches!(device.get_state(), Ok(DeviceState::Active)) {
            continue;
        }
        let id = match device.get_id() {
            Ok(id) => id,
            Err(err) => {
                debug!("Skipping Capture endpoint with missing ID: {err}");
                continue;
            }
        };
        let name = friendly_name(&device, &id);
        let is_default = default_id.as_deref() == Some(id.as_str());
        let is_virtual_cable = is_virtual_cable_name(&name);
        active_inputs.push(AudioDeviceInfo {
            id,
            name,
            is_default,
            is_virtual_cable,
            suggested_mic_id: None,
        });
    }

    if let Some(matched) = select_matching_input(&active_inputs, preferred_id, preferred_name) {
        if let Ok(dev) = enumerator.get_device(&matched.id) {
            if dev.get_direction() == Direction::Capture
                && matches!(dev.get_state(), Ok(DeviceState::Active))
            {
                return Ok(Some((dev, matched.id, matched.name)));
            }
        }
    }

    Ok(None)
}

/// Resolves a specific endpoint ID or falls back to the system default endpoint.
pub(crate) fn open_device(
    enumerator: &DeviceEnumerator,
    direction: Direction,
    device_id: Option<&str>,
) -> Result<Device, AudioError> {
    match device_id {
        Some(id) if !id.is_empty() => {
            let dev = enumerator.get_device(id).map_err(|e| {
                AudioError::DeviceUnavailable(format!("{direction} device '{id}' not found: {e}"))
            })?;
            if dev.get_direction() != direction {
                return Err(AudioError::DeviceUnavailable(format!(
                    "device '{id}' has direction {:?}, expected {direction:?}",
                    dev.get_direction()
                )));
            }
            Ok(dev)
        }
        _ => enumerator.get_default_device(direction).map_err(|e| {
            AudioError::DeviceUnavailable(format!("no default {direction} device available: {e}"))
        }),
    }
}

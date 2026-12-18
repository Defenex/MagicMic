use crate::{AudioDeviceInfo, AudioError, DeviceDiscoveryReport};
use magicmic_core::HardwareCatalog;
use tracing::{debug, warn};
use wasapi::{Device, DeviceEnumerator, Direction};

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

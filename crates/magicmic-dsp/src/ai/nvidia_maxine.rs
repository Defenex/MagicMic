use std::ffi::{c_char, c_void, CString};
use std::path::{Path, PathBuf};

use libloading::Library;
use magicmic_core::{AiBackendId, MaxineStatus};
use tracing::{debug, info, warn};

use crate::{AiAudioEnhancer, AiError, FRAME_SIZE, SAMPLE_RATE};

const NVAFX_STATUS_SUCCESS: i32 = 0;

// Canonical NVIDIA Maxine Audio Effects SDK identifiers.
pub const NVAFX_EFFECT_DENOISER: &str = "denoiser";
pub const NVAFX_EFFECT_DEREVERB: &str = "dereverb";
pub const NVAFX_EFFECT_DEREVERB_DENOISER: &str = "dereverb_denoiser";

const NVAFX_PARAM_MODEL_PATH: &str = "model_path";
const NVAFX_PARAM_INPUT_SAMPLE_RATE: &str = "input_sample_rate";
const NVAFX_PARAM_OUTPUT_SAMPLE_RATE: &str = "output_sample_rate";
const NVAFX_PARAM_SAMPLE_RATE: &str = "sample_rate";
const NVAFX_PARAM_NUM_STREAMS: &str = "num_streams";
const NVAFX_PARAM_NUM_INPUT_SAMPLES_PER_FRAME: &str = "num_input_samples_per_frame";
const NVAFX_PARAM_NUM_SAMPLES_PER_FRAME: &str = "num_samples_per_frame";
const NVAFX_PARAM_INTENSITY_RATIO: &str = "intensity_ratio";

type NvAfxHandle = *mut c_void;
type NvAfxStatus = i32;

type FnCreateEffect = unsafe extern "C" fn(code: *const c_char, effect: *mut NvAfxHandle) -> NvAfxStatus;
type FnSetString = unsafe extern "C" fn(effect: NvAfxHandle, param: *const c_char, val: *const c_char) -> NvAfxStatus;
type FnSetU32 = unsafe extern "C" fn(effect: NvAfxHandle, param: *const c_char, val: u32) -> NvAfxStatus;
type FnSetFloat = unsafe extern "C" fn(effect: NvAfxHandle, param: *const c_char, val: f32) -> NvAfxStatus;
type FnLoad = unsafe extern "C" fn(effect: NvAfxHandle) -> NvAfxStatus;
type FnRun = unsafe extern "C" fn(
    effect: NvAfxHandle,
    input: *const *const f32,
    output: *mut *mut f32,
    num_samples: u32,
    num_channels: u32,
) -> NvAfxStatus;
type FnDestroyEffect = unsafe extern "C" fn(effect: NvAfxHandle) -> NvAfxStatus;

/// Which Maxine effect graph to instantiate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaxineEffectKind {
    Denoiser,
    Dereverb,
    DereverbDenoiser,
}

impl MaxineEffectKind {
    pub fn from_strengths(denoise: f32, dereverb: f32) -> Self {
        match (denoise > 0.001, dereverb > 0.001) {
            (true, true) => Self::DereverbDenoiser,
            (false, true) => Self::Dereverb,
            _ => Self::Denoiser,
        }
    }

    pub fn sdk_name(self) -> &'static str {
        match self {
            Self::Denoiser => NVAFX_EFFECT_DENOISER,
            Self::Dereverb => NVAFX_EFFECT_DEREVERB,
            Self::DereverbDenoiser => NVAFX_EFFECT_DEREVERB_DENOISER,
        }
    }

    fn model_filenames(self) -> &'static [&'static str] {
        match self {
            Self::Denoiser => &["denoiser_48k.trtpkg", "denoiser.trtpkg"],
            Self::Dereverb => &["dereverb_48k.trtpkg", "dereverb.trtpkg"],
            Self::DereverbDenoiser => &[
                "dereverb_denoiser_48k.trtpkg",
                "dereverb_denoiser.trtpkg",
            ],
        }
    }
}

/// Candidate search directories for `NVAudioEffects.dll`.
fn candidate_dll_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();

    // 1. App-local libs/nvafx/ relative to executable.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join("libs").join("nvafx").join("NVAudioEffects.dll"));
        }
    }
    // Also check relative to current working directory for dev runs.
    paths.push(PathBuf::from("libs").join("nvafx").join("NVAudioEffects.dll"));

    // 2. %AFX_SDK_ROOT%
    if let Ok(root) = std::env::var("AFX_SDK_ROOT") {
        let root_path = PathBuf::from(root);
        paths.push(root_path.join("NVAudioEffects.dll"));
        paths.push(root_path.join("bin").join("NVAudioEffects.dll"));
    }

    // 3. Default NVIDIA Audio Effects SDK installation location.
    let default_root = PathBuf::from(r"C:\Program Files\NVIDIA Corporation\NVIDIA Audio Effects SDK");
    paths.push(default_root.join("NVAudioEffects.dll"));
    paths.push(default_root.join("bin").join("NVAudioEffects.dll"));

    paths
}

fn find_model_path(dll_path: &Path, kind: MaxineEffectKind) -> Option<PathBuf> {
    let mut search_dirs = Vec::new();
    let mut sdk_roots = Vec::new();

    if let Some(dir) = dll_path.parent() {
        search_dirs.push(dir.join("models"));
        search_dirs.push(dir.to_path_buf());
        sdk_roots.push(dir.to_path_buf());
        if let Some(parent) = dir.parent() {
            search_dirs.push(parent.join("models"));
            sdk_roots.push(parent.to_path_buf());
        }
    }
    if let Ok(root) = std::env::var("AFX_SDK_ROOT") {
        let root_path = PathBuf::from(root);
        search_dirs.push(root_path.join("models"));
        sdk_roots.push(root_path);
    }
    let default_root = PathBuf::from(r"C:\Program Files\NVIDIA Corporation\NVIDIA Audio Effects SDK");
    search_dirs.push(default_root.join("models"));
    sdk_roots.push(default_root);

    // Also scan NGC / SDK v1.6+ `features/<effect>/` and `features/<effect>/models/` layouts.
    for root in sdk_roots {
        let features_dir = root.join("features");
        if let Ok(entries) = std::fs::read_dir(features_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    search_dirs.push(p.join("models"));
                    search_dirs.push(p);
                }
            }
        }
    }

    for dir in search_dirs {
        for name in kind.model_filenames() {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Checks whether `NVAudioEffects.dll` is discoverable on this machine.
/// Never panics even when the DLL, SDK, or NVIDIA RTX GPU is absent.
pub fn detect_maxine_status() -> MaxineStatus {
    for path in candidate_dll_paths() {
        if path.is_file() {
            return MaxineStatus::Available {
                dll_path: path.to_string_lossy().into_owned(),
            };
        }
    }

    MaxineStatus::UnsupportedOrNotFound {
        reason: "NVAudioEffects.dll not found in libs/nvafx/, %AFX_SDK_ROOT%, or Program Files NVIDIA Audio Effects SDK."
            .to_string(),
    }
}

struct MaxineApi {
    create_effect: FnCreateEffect,
    set_string: FnSetString,
    set_u32: FnSetU32,
    set_float: FnSetFloat,
    load: FnLoad,
    run: FnRun,
    destroy_effect: FnDestroyEffect,
    // Kept last so all symbols remain valid until Drop destroys the effect handle.
    _lib: Library,
}

impl MaxineApi {
    fn load(dll_path: &Path) -> Result<Self, AiError> {
        // SAFETY: Loading a vendor-provided native DLL from a verified file path.
        // On Windows, `LOAD_WITH_ALTERED_SEARCH_PATH` (0x0000_0008) lets Windows
        // resolve companion CUDA/TensorRT DLLs from the same SDK directory.
        #[cfg(windows)]
        let lib = unsafe {
            use libloading::os::windows::Library as WinLibrary;
            const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x0000_0008;
            WinLibrary::load_with_flags(dll_path, LOAD_WITH_ALTERED_SEARCH_PATH).map(Library::from)
        };
        #[cfg(not(windows))]
        let lib = unsafe { Library::new(dll_path) };

        let lib = lib.map_err(|e| {
            AiError::Unavailable(format!(
                "Failed to load {}: {e}",
                dll_path.display()
            ))
        })?;

        // SAFETY: Function signatures match the official NVIDIA Audio Effects SDK C API.
        // Function pointers are copied out while `_lib` stays alive inside `Self`.
        unsafe {
            let create_effect: FnCreateEffect = *lib
                .get::<FnCreateEffect>(b"NvAFX_CreateEffect\0")
                .map_err(|e| AiError::Unavailable(format!("Missing NvAFX_CreateEffect: {e}")))?;
            let set_string: FnSetString = *lib
                .get::<FnSetString>(b"NvAFX_SetString\0")
                .map_err(|e| AiError::Unavailable(format!("Missing NvAFX_SetString: {e}")))?;
            let set_u32: FnSetU32 = *lib
                .get::<FnSetU32>(b"NvAFX_SetU32\0")
                .map_err(|e| AiError::Unavailable(format!("Missing NvAFX_SetU32: {e}")))?;
            let set_float: FnSetFloat = *lib
                .get::<FnSetFloat>(b"NvAFX_SetFloat\0")
                .map_err(|e| AiError::Unavailable(format!("Missing NvAFX_SetFloat: {e}")))?;
            let load: FnLoad = *lib
                .get::<FnLoad>(b"NvAFX_Load\0")
                .map_err(|e| AiError::Unavailable(format!("Missing NvAFX_Load: {e}")))?;
            let run: FnRun = *lib
                .get::<FnRun>(b"NvAFX_Run\0")
                .map_err(|e| AiError::Unavailable(format!("Missing NvAFX_Run: {e}")))?;
            let destroy_effect: FnDestroyEffect = *lib
                .get::<FnDestroyEffect>(b"NvAFX_DestroyEffect\0")
                .map_err(|e| AiError::Unavailable(format!("Missing NvAFX_DestroyEffect: {e}")))?;

            Ok(Self {
                create_effect,
                set_string,
                set_u32,
                set_float,
                load,
                run,
                destroy_effect,
                _lib: lib,
            })
        }
    }
}

/// Dynamic NVIDIA Maxine Audio Effects enhancer (`NVAudioEffects.dll`).
pub struct NvidiaMaxineEnhancer {
    api: MaxineApi,
    dll_path: PathBuf,
    handle: NvAfxHandle,
    effect_kind: MaxineEffectKind,
    target_intensity: f32,
    current_wet: f32,
    target_wet: f32,
    dry_buf: [f32; FRAME_SIZE],
    wet_buf: [f32; FRAME_SIZE],
}

// SAFETY: The opaque `NvAfxHandle` and `Library` are owned exclusively by this
// struct with no shared mutable aliasing across threads.
unsafe impl Send for NvidiaMaxineEnhancer {}

impl NvidiaMaxineEnhancer {
    /// Attempt to load `NVAudioEffects.dll` and initialize the requested Maxine effect.
    pub fn try_new(denoise_strength: f32, dereverb_strength: f32) -> Result<Self, AiError> {
        let dll_path = match detect_maxine_status() {
            MaxineStatus::Available { dll_path } => PathBuf::from(dll_path),
            MaxineStatus::LoadFailed { error, .. } => {
                return Err(AiError::Unavailable(error));
            }
            MaxineStatus::RedistributableMissingOnRtx => {
                return Err(AiError::Unavailable(
                    "NVIDIA Maxine redistributable missing on RTX GPU.".to_string(),
                ));
            }
            MaxineStatus::UnsupportedOrNotFound { reason } => {
                return Err(AiError::Unavailable(reason));
            }
        };

        Self::from_dll_path(dll_path, denoise_strength, dereverb_strength)
    }

    pub fn from_dll_path(
        dll_path: PathBuf,
        denoise_strength: f32,
        dereverb_strength: f32,
    ) -> Result<Self, AiError> {
        let api = MaxineApi::load(&dll_path)?;
        let kind = MaxineEffectKind::from_strengths(denoise_strength, dereverb_strength);
        let intensity = denoise_strength.max(dereverb_strength).clamp(0.0, 1.0);
        let handle = Self::create_and_load_effect(&api, &dll_path, kind, intensity)?;

        info!(
            "Initialized NVIDIA Maxine ({}) from {}",
            kind.sdk_name(),
            dll_path.display()
        );

        Ok(Self {
            api,
            dll_path,
            handle,
            effect_kind: kind,
            target_intensity: intensity,
            current_wet: intensity,
            target_wet: intensity,
            dry_buf: [0.0; FRAME_SIZE],
            wet_buf: [0.0; FRAME_SIZE],
        })
    }

    fn create_and_load_effect(
        api: &MaxineApi,
        dll_path: &Path,
        kind: MaxineEffectKind,
        intensity: f32,
    ) -> Result<NvAfxHandle, AiError> {
        let effect_c = CString::new(kind.sdk_name())
            .map_err(|e| AiError::Runtime(format!("Invalid effect name: {e}")))?;
        let mut handle: NvAfxHandle = std::ptr::null_mut();

        let status = unsafe { (api.create_effect)(effect_c.as_ptr(), &mut handle) };
        if status != NVAFX_STATUS_SUCCESS || handle.is_null() {
            return Err(AiError::Unavailable(format!(
                "NvAFX_CreateEffect({}) failed with status {status}",
                kind.sdk_name()
            )));
        }

        let init_result = (|| -> Result<(), AiError> {
            let model_path = find_model_path(dll_path, kind).ok_or_else(|| {
                AiError::Unavailable(format!(
                    "No matching model ({}) found near {} (checked models/ and features/).",
                    kind.model_filenames().join(" or "),
                    dll_path.display()
                ))
            })?;
            let param = CString::new(NVAFX_PARAM_MODEL_PATH).unwrap();
            let val = CString::new(model_path.to_string_lossy().as_bytes())
                .map_err(|e| AiError::Runtime(format!("Invalid model path: {e}")))?;
            let st = unsafe { (api.set_string)(handle, param.as_ptr(), val.as_ptr()) };
            if st != NVAFX_STATUS_SUCCESS {
                return Err(AiError::Runtime(format!(
                    "NvAFX_SetString(model_path={}) failed with status {st}",
                    model_path.display()
                )));
            }

            // Set both v0.x/v1.x and v2.x parameter names; unsupported legacy names are non-fatal.
            for (name, value) in [
                (NVAFX_PARAM_INPUT_SAMPLE_RATE, SAMPLE_RATE),
                (NVAFX_PARAM_OUTPUT_SAMPLE_RATE, SAMPLE_RATE),
                (NVAFX_PARAM_SAMPLE_RATE, SAMPLE_RATE),
                (NVAFX_PARAM_NUM_STREAMS, 1),
                (NVAFX_PARAM_NUM_INPUT_SAMPLES_PER_FRAME, FRAME_SIZE as u32),
                (NVAFX_PARAM_NUM_SAMPLES_PER_FRAME, FRAME_SIZE as u32),
            ] {
                let p = CString::new(name).unwrap();
                let st = unsafe { (api.set_u32)(handle, p.as_ptr(), value) };
                if st != NVAFX_STATUS_SUCCESS {
                    debug!("NvAFX_SetU32({name}={value}) returned status {st}");
                }
            }

            let int_param = CString::new(NVAFX_PARAM_INTENSITY_RATIO).unwrap();
            let st = unsafe { (api.set_float)(handle, int_param.as_ptr(), intensity) };
            if st != NVAFX_STATUS_SUCCESS {
                debug!("NvAFX_SetFloat(intensity_ratio) returned status {st}");
            }

            let st = unsafe { (api.load)(handle) };
            if st != NVAFX_STATUS_SUCCESS {
                return Err(AiError::Unavailable(format!(
                    "NvAFX_Load({}) failed with status {st}",
                    kind.sdk_name()
                )));
            }
            Ok(())
        })();

        if let Err(err) = init_result {
            unsafe {
                (api.destroy_effect)(handle);
            }
            return Err(err);
        }

        Ok(handle)
    }

    fn set_intensity(&mut self, intensity: f32) {
        let clamped = intensity.clamp(0.0, 1.0);
        if (clamped - self.target_intensity).abs() < 1e-3 {
            return;
        }
        self.target_intensity = clamped;
        let param = CString::new(NVAFX_PARAM_INTENSITY_RATIO).unwrap();
        let st = unsafe { (self.api.set_float)(self.handle, param.as_ptr(), clamped) };
        if st != NVAFX_STATUS_SUCCESS {
            debug!("NvAFX_SetFloat(intensity_ratio) returned status {st}");
        }
    }
}

impl AiAudioEnhancer for NvidiaMaxineEnhancer {
    fn backend_id(&self) -> AiBackendId {
        AiBackendId::NvidiaMaxine
    }

    fn supports_dereverb(&self) -> bool {
        true
    }

    fn configure(&mut self, denoise_strength: f32, dereverb_strength: f32) -> Result<(), AiError> {
        let denoise = denoise_strength.clamp(0.0, 1.0);
        let dereverb = dereverb_strength.clamp(0.0, 1.0);
        let desired_kind = MaxineEffectKind::from_strengths(denoise, dereverb);
        let intensity = denoise.max(dereverb);
        self.target_wet = intensity;

        if desired_kind != self.effect_kind {
            // Recreate the graph when switching between denoiser / dereverb / combined.
            match Self::create_and_load_effect(&self.api, &self.dll_path, desired_kind, intensity) {
                Ok(new_handle) => {
                    let old = self.handle;
                    self.handle = new_handle;
                    self.effect_kind = desired_kind;
                    self.target_intensity = intensity;
                    unsafe {
                        (self.api.destroy_effect)(old);
                    }
                }
                Err(e) => {
                    warn!("Failed to switch Maxine effect to {}: {e}", desired_kind.sdk_name());
                    return Err(e);
                }
            }
        } else {
            self.set_intensity(intensity);
        }

        Ok(())
    }

    fn process_frame(&mut self, samples: &mut [f32; FRAME_SIZE]) {
        self.dry_buf.copy_from_slice(samples);

        if self.target_wet <= 0.001 && self.current_wet <= 0.001 {
            return;
        }

        let in_ptr: *const f32 = self.dry_buf.as_ptr();
        let mut out_ptr: *mut f32 = self.wet_buf.as_mut_ptr();
        let status = unsafe {
            (self.api.run)(
                self.handle,
                &in_ptr,
                &mut out_ptr,
                FRAME_SIZE as u32,
                1,
            )
        };

        if status != NVAFX_STATUS_SUCCESS {
            // Gracefully pass dry audio on transient runtime failure.
            return;
        }

        // Smooth per-sample wet/dry blend to avoid zipper noise on slider drags.
        let step = (self.target_wet - self.current_wet) / FRAME_SIZE as f32;
        let mut wet = self.current_wet;
        for i in 0..FRAME_SIZE {
            wet = (wet + step).clamp(0.0, 1.0);
            let w = self.wet_buf[i];
            let safe_w = if w.is_finite() { w.clamp(-4.0, 4.0) } else { 0.0 };
            samples[i] = self.dry_buf[i] * (1.0 - wet) + safe_w * wet;
        }
        self.current_wet = self.target_wet;
    }
}

impl Drop for NvidiaMaxineEnhancer {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                (self.api.destroy_effect)(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

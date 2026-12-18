pub mod deepfilter;
pub mod nvidia_maxine;

use magicmic_core::{AiBackendId, AiBackendPreference, MaxineStatus};
use thiserror::Error;
use tracing::{info, warn};

use crate::FRAME_SIZE;

pub use deepfilter::DeepFilterEnhancer;
pub use nvidia_maxine::{detect_maxine_status, NvidiaMaxineEnhancer};

#[derive(Debug, Error)]
pub enum AiError {
    #[error("AI backend unavailable: {0}")]
    Unavailable(String),
    #[error("AI backend error: {0}")]
    Runtime(String),
}

pub trait AiAudioEnhancer: Send {
    fn backend_id(&self) -> AiBackendId;
    fn supports_dereverb(&self) -> bool;
    /// Algorithmic processing delay in samples (used to time-align Raw/Pre-AI audition taps).
    fn latency_samples(&self) -> usize {
        0
    }
    fn configure(&mut self, denoise_strength: f32, dereverb_strength: f32) -> Result<(), AiError>;
    fn process_frame(&mut self, samples: &mut [f32; FRAME_SIZE]);
}

/// Phase-2 hook for Speaker Acoustic Echo Cancellation (WASAPI loopback reference).
pub trait AecProcessor: Send {
    fn process_with_reference(
        &mut self,
        mic: &mut [f32; FRAME_SIZE],
        speaker_ref: &[f32; FRAME_SIZE],
    );
}

#[derive(Debug, Clone)]
pub struct AiBackendStatus {
    pub active: AiBackendId,
    pub maxine: MaxineStatus,
}

/// Pass-through enhancer used when AI processing is explicitly bypassed.
pub struct BypassEnhancer;

impl AiAudioEnhancer for BypassEnhancer {
    fn backend_id(&self) -> AiBackendId {
        AiBackendId::Bypass
    }

    fn supports_dereverb(&self) -> bool {
        false
    }

    fn configure(&mut self, _denoise_strength: f32, _dereverb_strength: f32) -> Result<(), AiError> {
        Ok(())
    }

    fn process_frame(&mut self, _samples: &mut [f32; FRAME_SIZE]) {}
}

/// Selects and constructs the appropriate AI audio enhancer for the requested preference.
///
/// - `Auto` / `NvidiaMaxine`: tries NVIDIA Maxine first; gracefully falls back to
///   lazy-initialized CPU `DeepFilterEnhancer` when the DLL or RTX GPU is unavailable.
/// - `DeepFilterNet`: uses CPU `DeepFilterEnhancer` directly (lazy non-blocking init).
pub fn create_enhancer(
    preference: AiBackendPreference,
    denoise_strength: f32,
    dereverb_strength: f32,
) -> (Box<dyn AiAudioEnhancer>, MaxineStatus) {
    let maxine_status = detect_maxine_status();

    match preference {
        AiBackendPreference::Auto | AiBackendPreference::NvidiaMaxine => {
            if let MaxineStatus::Available { dll_path } = &maxine_status {
                match NvidiaMaxineEnhancer::try_new(denoise_strength, dereverb_strength) {
                    Ok(mut maxine) => {
                        let _ = maxine.configure(denoise_strength, dereverb_strength);
                        info!("Selected AI backend: NVIDIA Maxine RTX");
                        return (Box::new(maxine), maxine_status);
                    }
                    Err(e) => {
                        let err_str = e.to_string();
                        warn!("NVIDIA Maxine load failed, falling back to DeepFilterNet CPU: {err_str}");
                        let mut df = DeepFilterEnhancer::new_lazy();
                        let _ = df.configure(denoise_strength, dereverb_strength);
                        return (
                            Box::new(df),
                            MaxineStatus::LoadFailed {
                                dll_path: dll_path.clone(),
                                error: err_str,
                            },
                        );
                    }
                }
            } else if preference == AiBackendPreference::NvidiaMaxine {
                warn!("NVIDIA Maxine requested but unavailable; falling back to DeepFilterNet CPU");
            }
        }
        AiBackendPreference::DeepFilterNet => {}
    }

    let mut df = DeepFilterEnhancer::new_lazy();
    let _ = df.configure(denoise_strength, dereverb_strength);
    (Box::new(df), maxine_status)
}

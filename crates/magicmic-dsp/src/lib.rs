use magicmic_core::{
    AiBackendId, AuditionTap, ChainParams, MaxineStatus, MeterSnapshot, SharedMeters, StageId,
};
use std::sync::Arc;
use thiserror::Error;

pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAME_SIZE: usize = 480;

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

pub fn detect_maxine_status() -> MaxineStatus {
    MaxineStatus::UnsupportedOrNotFound {
        reason: "stub".to_string(),
    }
}

pub struct VoiceChain {
    params: ChainParams,
    meters: Option<Arc<SharedMeters>>,
    maxine: MaxineStatus,
}

impl VoiceChain {
    pub fn new(params: ChainParams, meters: Option<Arc<SharedMeters>>) -> Self {
        Self {
            params,
            meters,
            maxine: detect_maxine_status(),
        }
    }

    pub fn update_params(&mut self, params: ChainParams) {
        self.params = params;
    }

    pub fn params(&self) -> &ChainParams {
        &self.params
    }

    pub fn process_frame(&mut self, frame: &mut [f32; FRAME_SIZE]) {
        self.process_frame_with_tap(frame, AuditionTap::AfterStage(StageId::Limiter));
    }

    pub fn process_frame_with_tap(&mut self, _frame: &mut [f32; FRAME_SIZE], _tap: AuditionTap) {
        if let Some(m) = &self.meters {
            m.update(&MeterSnapshot::default());
        }
    }

    pub fn eq_magnitude_db(&self, _freq_hz: f32) -> f32 {
        0.0
    }

    pub fn active_ai_backend(&self) -> AiBackendId {
        AiBackendId::Bypass
    }

    pub fn maxine_status(&self) -> &MaxineStatus {
        &self.maxine
    }

    pub fn reset(&mut self) {}
}

pub struct AuditionPlayer {
    chain: VoiceChain,
    buffer: Arc<Vec<f32>>,
    cursor: usize,
    tap: AuditionTap,
    playing: bool,
    looping: bool,
}

impl AuditionPlayer {
    pub fn new(params: ChainParams) -> Self {
        Self {
            chain: VoiceChain::new(params, None),
            buffer: Arc::new(Vec::new()),
            cursor: 0,
            tap: AuditionTap::AfterStage(StageId::Limiter),
            playing: false,
            looping: true,
        }
    }

    pub fn update_params(&mut self, params: ChainParams) {
        self.chain.update_params(params);
    }

    pub fn set_buffer(&mut self, buffer: Arc<Vec<f32>>) {
        self.buffer = buffer;
        self.cursor = 0;
    }

    pub fn set_tap(&mut self, tap: AuditionTap) {
        self.tap = tap;
    }

    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
    }

    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }

    pub fn set_eq_ab_override(&mut self, _gains_db: Option<[f32; 5]>) {}

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn progress(&self) -> f32 {
        if self.buffer.is_empty() {
            0.0
        } else {
            self.cursor as f32 / self.buffer.len() as f32
        }
    }

    pub fn next_frame(&mut self, out: &mut [f32; FRAME_SIZE]) {
        out.fill(0.0);
        let _ = (self.looping, self.tap);
        self.chain.process_frame(out);
    }
}

use std::thread::JoinHandle;

use deep_filter_rt::tract::{DfParams, DfTract, RuntimeParams};
use magicmic_core::AiBackendId;
use ndarray::Array2;
use tracing::{info, warn};

use crate::biquad::{db_to_lin, time_coeff};
use crate::{AiAudioEnhancer, AiError, FRAME_SIZE, SAMPLE_RATE};

enum InitState {
    Uninitialized,
    Loading(JoinHandle<Result<Box<DfTract>, String>>),
    Ready(Box<DfTract>),
    Failed(String),
}

/// Lightweight envelope-based room-tail attenuator used as a gentle CPU dereverb helper
/// when `dereverb_strength > 0`. Zero allocations, strictly bounded gain.
#[derive(Debug, Clone)]
struct GentleDereverbHelper {
    fast_env: f32,
    slow_env: f32,
    gain: f32,
    fast_atk: f32,
    fast_rel: f32,
    slow_atk: f32,
    slow_rel: f32,
    gain_atk: f32,
    gain_rel: f32,
}

impl GentleDereverbHelper {
    fn new(sample_rate: f32) -> Self {
        Self {
            fast_env: 0.0,
            slow_env: 0.0,
            gain: 1.0,
            fast_atk: time_coeff(2.0, sample_rate),
            fast_rel: time_coeff(18.0, sample_rate),
            slow_atk: time_coeff(15.0, sample_rate),
            slow_rel: time_coeff(160.0, sample_rate),
            gain_atk: time_coeff(8.0, sample_rate),
            gain_rel: time_coeff(45.0, sample_rate),
        }
    }

    fn process(&mut self, samples: &mut [f32; FRAME_SIZE], strength: f32) {
        let s = strength.clamp(0.0, 1.0);
        if s <= 0.001 {
            self.gain = 1.0;
            return;
        }
        let max_floor = db_to_lin(-9.0 * s);

        for sample in samples.iter_mut() {
            let level = sample.abs();
            let fc = if level > self.fast_env {
                self.fast_atk
            } else {
                self.fast_rel
            };
            self.fast_env = fc * self.fast_env + (1.0 - fc) * level;

            let sc = if level > self.slow_env {
                self.slow_atk
            } else {
                self.slow_rel
            };
            self.slow_env = sc * self.slow_env + (1.0 - sc) * level;

            // When the fast envelope falls noticeably below the slow tail energy,
            // gently tuck the diffuse reverb tail down without clipping transients.
            let ratio = if self.slow_env > 1e-5 {
                (self.fast_env / self.slow_env).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let target_gain =
                (max_floor + (1.0 - max_floor) * ratio.powf(1.2 * s)).clamp(max_floor, 1.0);
            let gc = if target_gain < self.gain {
                self.gain_atk
            } else {
                self.gain_rel
            };
            self.gain = gc * self.gain + (1.0 - gc) * target_gain;
            *sample *= self.gain;
        }
    }

    fn reset(&mut self) {
        self.fast_env = 0.0;
        self.slow_env = 0.0;
        self.gain = 1.0;
    }
}

/// Maps perceptual denoise strength (`0.0..=1.0`) to DeepFilterNet3's native
/// STFT-domain attenuation limit in dB (zero comb-filtering or delayed echo).
fn strength_to_atten_lim_db(strength: f32) -> f32 {
    let s = strength.clamp(0.0, 1.0);
    if s <= 0.001 {
        0.0
    } else if s >= 0.99 {
        100.0
    } else {
        0.5 + s.powf(1.35) * 44.5
    }
}

/// Real-time pure-Rust DeepFilterNet3 CPU noise suppressor with off-audio-thread
/// initialization and zero per-frame wrapper allocations.
pub struct DeepFilterEnhancer {
    state: InitState,
    denoise_target: f32,
    applied_atten_db: f32,
    dereverb_strength: f32,
    // Pre-allocated ndarray buffers (shape: [1, FRAME_SIZE]) so the hot path never allocates.
    input_arr: Array2<f32>,
    output_arr: Array2<f32>,
    dereverb: GentleDereverbHelper,
}

impl DeepFilterEnhancer {
    /// Creates an enhancer without blocking the caller; call `start_background_init()`
    /// or `init_blocking()` to load the embedded DeepFilterNet3 ONNX model.
    pub fn new_lazy() -> Self {
        Self {
            state: InitState::Uninitialized,
            denoise_target: 0.55,
            applied_atten_db: -1.0,
            dereverb_strength: 0.30,
            input_arr: Array2::zeros((1, FRAME_SIZE)),
            output_arr: Array2::zeros((1, FRAME_SIZE)),
            dereverb: GentleDereverbHelper::new(SAMPLE_RATE as f32),
        }
    }

    /// Creates an enhancer and immediately loads DeepFilterNet3 on the current thread.
    pub fn new_blocking() -> Result<Self, AiError> {
        let mut enhancer = Self::new_lazy();
        enhancer.init_blocking()?;
        Ok(enhancer)
    }

    fn build_model() -> Result<Box<DfTract>, String> {
        let df_params = DfParams::default();
        let rt_params = RuntimeParams::default_with_ch(1).with_atten_lim(40.0);
        let model = DfTract::new(df_params, &rt_params).map_err(|e| e.to_string())?;
        Ok(Box::new(model))
    }

    /// Spawns background initialization of DeepFilterNet3 so the audio thread is never blocked.
    pub fn start_background_init(&mut self) {
        if !matches!(self.state, InitState::Uninitialized) {
            return;
        }
        let handle = std::thread::Builder::new()
            .name("magicmic-df-init".to_string())
            .spawn(Self::build_model);
        match handle {
            Ok(h) => {
                self.state = InitState::Loading(h);
            }
            Err(e) => {
                let msg = format!("Failed to spawn DeepFilterNet init thread: {e}");
                warn!("{msg}");
                self.state = InitState::Failed(msg);
            }
        }
    }

    /// Synchronously loads the model on the calling thread (useful for tests or offline init).
    pub fn init_blocking(&mut self) -> Result<(), AiError> {
        match &self.state {
            InitState::Ready(_) => return Ok(()),
            InitState::Failed(msg) => return Err(AiError::Unavailable(msg.clone())),
            _ => {}
        }
        match Self::build_model() {
            Ok(model) => {
                info!(
                    "Loaded DeepFilterNet3 CPU model (hop={}, delay={} samples)",
                    model.hop_size,
                    model.delay()
                );
                self.state = InitState::Ready(model);
                Ok(())
            }
            Err(msg) => {
                warn!("DeepFilterNet3 failed to initialize: {msg}");
                self.state = InitState::Failed(msg.clone());
                Err(AiError::Unavailable(msg))
            }
        }
    }

    /// Non-blocking poll that transitions `Loading -> Ready` once the background thread finishes.
    fn poll_ready(&mut self) {
        let finished = matches!(&self.state, InitState::Loading(h) if h.is_finished());
        if !finished {
            return;
        }
        if let InitState::Loading(handle) =
            std::mem::replace(&mut self.state, InitState::Uninitialized)
        {
            match handle.join() {
                Ok(Ok(model)) => {
                    info!(
                        "DeepFilterNet3 CPU model ready (hop={}, delay={} samples)",
                        model.hop_size,
                        model.delay()
                    );
                    self.state = InitState::Ready(model);
                }
                Ok(Err(msg)) => {
                    warn!("DeepFilterNet3 background init failed: {msg}");
                    self.state = InitState::Failed(msg);
                }
                Err(_) => {
                    warn!("DeepFilterNet3 background init thread panicked");
                    self.state = InitState::Failed("init thread panicked".to_string());
                }
            }
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self.state, InitState::Ready(_))
    }

    pub fn reset(&mut self) {
        self.dereverb.reset();
    }
}

impl AiAudioEnhancer for DeepFilterEnhancer {
    fn backend_id(&self) -> AiBackendId {
        AiBackendId::DeepFilterNet
    }

    fn supports_dereverb(&self) -> bool {
        // Dedicated neural dereverb is Maxine-native; CPU fallback uses a gentle tail attenuator.
        false
    }

    fn latency_samples(&self) -> usize {
        if let InitState::Ready(ref model) = self.state {
            model.delay()
        } else {
            0
        }
    }

    fn configure(&mut self, denoise_strength: f32, dereverb_strength: f32) -> Result<(), AiError> {
        self.denoise_target = denoise_strength.clamp(0.0, 1.0);
        self.dereverb_strength = dereverb_strength.clamp(0.0, 1.0);
        let desired_atten_db = strength_to_atten_lim_db(self.denoise_target);
        if let InitState::Ready(ref mut model) = self.state {
            if (desired_atten_db - self.applied_atten_db).abs() > 0.05 {
                model.set_atten_lim(desired_atten_db);
                self.applied_atten_db = desired_atten_db;
            }
        }
        Ok(())
    }

    fn process_frame(&mut self, samples: &mut [f32; FRAME_SIZE]) {
        self.poll_ready();

        if let InitState::Ready(ref mut model) = self.state {
            let desired_atten_db = strength_to_atten_lim_db(self.denoise_target);
            if (desired_atten_db - self.applied_atten_db).abs() > 0.05 {
                model.set_atten_lim(desired_atten_db);
                self.applied_atten_db = desired_atten_db;
            }

            if let Some(in_slice) = self.input_arr.as_slice_mut() {
                in_slice.copy_from_slice(samples);
            }

            let run_ok = model
                .process(self.input_arr.view(), self.output_arr.view_mut())
                .is_ok();

            if run_ok {
                if let Some(out_slice) = self.output_arr.as_slice() {
                    // Use DeepFilterNet3's native STFT attenuation-limit output directly:
                    // avoids any time-domain wet/dry phase mismatch or delayed echo.
                    for i in 0..FRAME_SIZE {
                        let raw_y = out_slice[i];
                        samples[i] = if raw_y.is_finite() {
                            raw_y.clamp(-4.0, 4.0)
                        } else {
                            0.0
                        };
                    }
                }
            }
        } else if matches!(self.state, InitState::Uninitialized) {
            // Trigger off-audio-thread initialization lazily on first processed frame.
            self.start_background_init();
        }

        if self.dereverb_strength > 0.001 {
            self.dereverb.process(samples, self.dereverb_strength);
        }
    }
}

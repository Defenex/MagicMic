use std::sync::Arc;
use std::time::Instant;

use magicmic_core::{
    AiBackendId, AiBackendPreference, AuditionTap, ChainParams, MaxineStatus, MeterSnapshot,
    SharedMeters, StageId,
};

use crate::ai::{create_enhancer, AiAudioEnhancer};
use crate::biquad::{peak_and_rms_db, HighPassFilter};
use crate::compressor::Compressor;
use crate::deesser::DeEsser;
use crate::eq::ParametricEq;
use crate::gate::NoiseGate;
use crate::limiter::PeakLimiter;
use crate::{FRAME_SIZE, SAMPLE_RATE};

/// Maximum AI lookahead delay we align pre-AI audition taps against (2048 samples ≈ 42.6 ms).
const MAX_AI_DELAY: usize = 2048;

/// Simple zero-allocation ring buffer for sample-accurate pre-AI tap alignment.
struct TapDelayLine {
    buf: [f32; MAX_AI_DELAY],
    write_pos: usize,
}

impl TapDelayLine {
    fn new() -> Self {
        Self {
            buf: [0.0; MAX_AI_DELAY],
            write_pos: 0,
        }
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.write_pos = 0;
    }

    /// Writes `input` into the ring buffer and writes the signal delayed by `delay_samples` into `out`.
    fn push_and_read(&mut self, input: &[f32; FRAME_SIZE], delay_samples: usize, out: &mut [f32; FRAME_SIZE]) {
        let d = delay_samples.min(MAX_AI_DELAY - 1);
        for i in 0..FRAME_SIZE {
            self.buf[self.write_pos] = input[i];
            let read_pos = (self.write_pos + MAX_AI_DELAY - d) % MAX_AI_DELAY;
            out[i] = self.buf[read_pos];
            self.write_pos += 1;
            if self.write_pos >= MAX_AI_DELAY {
                self.write_pos = 0;
            }
        }
    }
}

/// Real-time 48 kHz / 480-sample voice DSP chain:
/// `HPF -> AI -> Gate -> EQ -> DeEsser -> Compressor -> Limiter`.
///
/// Designed for zero per-frame heap allocations on the audio thread.
pub struct VoiceChain {
    params: ChainParams,
    meters: Option<Arc<SharedMeters>>,
    maxine: MaxineStatus,
    ai_preference: AiBackendPreference,
    hpf: HighPassFilter,
    ai: Box<dyn AiAudioEnhancer>,
    gate: NoiseGate,
    eq: ParametricEq,
    deesser: DeEsser,
    compressor: Compressor,
    limiter: PeakLimiter,
    // Pre-allocated tap scratch & AI-latency alignment buffers (zero hot-path allocs).
    tap_buf_a: [f32; FRAME_SIZE],
    tap_buf_b: [f32; FRAME_SIZE],
    raw_aligned: [f32; FRAME_SIZE],
    pre_ai_aligned: [f32; FRAME_SIZE],
    raw_delay: TapDelayLine,
    pre_ai_delay: TapDelayLine,
    // Cached meters when master bypass is active or stage is bypassed.
    last_snapshot: MeterSnapshot,
}

impl VoiceChain {
    pub fn new(params: ChainParams, meters: Option<Arc<SharedMeters>>) -> Self {
        let sr = SAMPLE_RATE as f32;
        let (ai, maxine) = create_enhancer(
            params.advanced.ai.preference,
            params.advanced.ai.denoise_strength,
            params.advanced.ai.dereverb_strength,
        );
        let hpf = HighPassFilter::new(sr, params.advanced.hpf.cutoff_hz, params.advanced.hpf.order);
        let gate = NoiseGate::new(sr, params.advanced.gate.clone());
        let eq = ParametricEq::new(sr, params.advanced.eq.clone());
        let deesser = DeEsser::new(sr, params.advanced.deesser.clone());
        let compressor = Compressor::new(sr, params.advanced.compressor.clone());
        let limiter = PeakLimiter::new(sr, params.advanced.limiter.clone());
        let ai_preference = params.advanced.ai.preference;

        Self {
            params,
            meters,
            maxine,
            ai_preference,
            hpf,
            ai,
            gate,
            eq,
            deesser,
            compressor,
            limiter,
            tap_buf_a: [0.0; FRAME_SIZE],
            tap_buf_b: [0.0; FRAME_SIZE],
            raw_aligned: [0.0; FRAME_SIZE],
            pre_ai_aligned: [0.0; FRAME_SIZE],
            raw_delay: TapDelayLine::new(),
            pre_ai_delay: TapDelayLine::new(),
            last_snapshot: MeterSnapshot::default(),
        }
    }

    pub fn update_params(&mut self, params: ChainParams) {
        if params.advanced.ai.preference != self.ai_preference {
            self.ai_preference = params.advanced.ai.preference;
            let (ai, maxine) = create_enhancer(
                params.advanced.ai.preference,
                params.advanced.ai.denoise_strength,
                params.advanced.ai.dereverb_strength,
            );
            self.ai = ai;
            self.maxine = maxine;
        } else {
            let _ = self.ai.configure(
                params.advanced.ai.denoise_strength,
                params.advanced.ai.dereverb_strength,
            );
        }

        self.hpf
            .configure(params.advanced.hpf.cutoff_hz, params.advanced.hpf.order);
        self.gate.configure(&params.advanced.gate);
        self.eq.configure(&params.advanced.eq);
        self.deesser.configure(&params.advanced.deesser);
        self.compressor.configure(&params.advanced.compressor);
        self.limiter.configure(&params.advanced.limiter);

        self.params = params;
    }

    pub fn params(&self) -> &ChainParams {
        &self.params
    }

    pub fn set_eq_ab_override(&mut self, gains_db: Option<[f32; 5]>) {
        self.eq.set_override_gains(gains_db);
    }

    pub fn process_frame(&mut self, frame: &mut [f32; FRAME_SIZE]) {
        self.process_frame_with_tap(frame, AuditionTap::AfterStage(StageId::Limiter));
    }

    /// Processes `frame` through the full DSP chain and writes the signal captured at `tap`
    /// into `frame`. Honors `master_bypass` cleanly.
    pub fn process_frame_with_tap(&mut self, frame: &mut [f32; FRAME_SIZE], tap: AuditionTap) {
        let captured = self.run_stages(frame, tap, None);
        if captured {
            frame.copy_from_slice(&self.tap_buf_a);
        }
        self.update_output_meters(frame);
    }

    /// Processes `frame` once through the DSP chain and writes the exact signals at `tap`
    /// (into `frame`) and `alt_tap` (into `alt_out`). Used by `AuditionPlayer` for
    /// phase-coherent equal-power crossfades when switching taps.
    pub(crate) fn process_frame_with_dual_tap(
        &mut self,
        frame: &mut [f32; FRAME_SIZE],
        tap: AuditionTap,
        alt_tap: AuditionTap,
        alt_out: &mut [f32; FRAME_SIZE],
    ) {
        let captured_primary = self.run_stages(frame, tap, Some(alt_tap));
        if captured_primary {
            frame.copy_from_slice(&self.tap_buf_a);
        }
        alt_out.copy_from_slice(&self.tap_buf_b);
        self.update_output_meters(frame);
    }

    fn capture_if_match(
        buf: &[f32; FRAME_SIZE],
        tap: AuditionTap,
        point: AuditionTap,
        dst: &mut [f32; FRAME_SIZE],
        captured: &mut bool,
    ) {
        if tap == point {
            dst.copy_from_slice(buf);
            *captured = true;
        }
    }

    fn run_stages(
        &mut self,
        frame: &mut [f32; FRAME_SIZE],
        primary_tap: AuditionTap,
        alt_tap: Option<AuditionTap>,
    ) -> bool {
        let start = Instant::now();
        let (input_peak_db, input_rms_db) = peak_and_rms_db(frame);

        if self.params.master_bypass {
            self.tap_buf_a.copy_from_slice(frame);
            if alt_tap.is_some() {
                self.tap_buf_b.copy_from_slice(frame);
            }
            let elapsed_us = start.elapsed().as_micros().min(u32::MAX as u128) as u32;
            self.last_snapshot = MeterSnapshot {
                input_peak_db,
                input_rms_db,
                output_peak_db: input_peak_db,
                output_rms_db: input_rms_db,
                gate_open: true,
                gate_attenuation_db: 0.0,
                compressor_gr_db: 0.0,
                deesser_gr_db: 0.0,
                active_ai_backend: AiBackendId::Bypass,
                frame_time_us: elapsed_us,
                xruns: self.last_snapshot.xruns,
                had_disconnect_since_reset: self.last_snapshot.had_disconnect_since_reset,
            };
            return false;
        }

        let mut cap_a = false;
        let mut cap_b = false;
        let mut gate_open = true;
        let mut gate_attenuation_db = 0.0_f32;
        let mut deesser_gr_db = 0.0_f32;
        let mut compressor_gr_db = 0.0_f32;

        macro_rules! tap_point {
            ($point:expr) => {
                Self::capture_if_match(frame, primary_tap, $point, &mut self.tap_buf_a, &mut cap_a);
                if let Some(alt) = alt_tap {
                    Self::capture_if_match(frame, alt, $point, &mut self.tap_buf_b, &mut cap_b);
                }
            };
        }

        // Keep every stage (including AI STFT state) continuously warm so switching
        // audition taps never causes a cold-buffer glitch, and delay pre-AI taps by
        // `ai.latency_samples()` so Raw/Pre-AI and Processed taps crossfade in phase!
        let ai_delay = if self.params.advanced.ai.enabled {
            self.ai.latency_samples().min(MAX_AI_DELAY - 1)
        } else {
            0
        };

        // Raw input tap (time-aligned to post-AI latency).
        self.raw_delay
            .push_and_read(frame, ai_delay, &mut self.raw_aligned);
        Self::capture_if_match(
            &self.raw_aligned,
            primary_tap,
            AuditionTap::Unfiltered,
            &mut self.tap_buf_a,
            &mut cap_a,
        );
        if let Some(alt) = alt_tap {
            Self::capture_if_match(
                &self.raw_aligned,
                alt,
                AuditionTap::Unfiltered,
                &mut self.tap_buf_b,
                &mut cap_b,
            );
        }

        // 1. High-Pass Filter
        Self::capture_if_match(
            &self.raw_aligned,
            primary_tap,
            AuditionTap::BeforeStage(StageId::Hpf),
            &mut self.tap_buf_a,
            &mut cap_a,
        );
        if let Some(alt) = alt_tap {
            Self::capture_if_match(
                &self.raw_aligned,
                alt,
                AuditionTap::BeforeStage(StageId::Hpf),
                &mut self.tap_buf_b,
                &mut cap_b,
            );
        }
        if self.params.advanced.hpf.enabled {
            self.hpf.process_frame(frame);
        }
        self.pre_ai_delay
            .push_and_read(frame, ai_delay, &mut self.pre_ai_aligned);
        Self::capture_if_match(
            &self.pre_ai_aligned,
            primary_tap,
            AuditionTap::AfterStage(StageId::Hpf),
            &mut self.tap_buf_a,
            &mut cap_a,
        );
        if let Some(alt) = alt_tap {
            Self::capture_if_match(
                &self.pre_ai_aligned,
                alt,
                AuditionTap::AfterStage(StageId::Hpf),
                &mut self.tap_buf_b,
                &mut cap_b,
            );
        }

        // 2. AI Denoise & Dereverb
        Self::capture_if_match(
            &self.pre_ai_aligned,
            primary_tap,
            AuditionTap::BeforeStage(StageId::AiEnhance),
            &mut self.tap_buf_a,
            &mut cap_a,
        );
        if let Some(alt) = alt_tap {
            Self::capture_if_match(
                &self.pre_ai_aligned,
                alt,
                AuditionTap::BeforeStage(StageId::AiEnhance),
                &mut self.tap_buf_b,
                &mut cap_b,
            );
        }
        let active_ai = if self.params.advanced.ai.enabled {
            self.ai.process_frame(frame);
            self.ai.backend_id()
        } else {
            AiBackendId::Bypass
        };
        tap_point!(AuditionTap::AfterStage(StageId::AiEnhance));

        // 3. Noise Gate
        tap_point!(AuditionTap::BeforeStage(StageId::Gate));
        if self.params.advanced.gate.enabled {
            self.gate.process_frame(frame);
            gate_open = self.gate.is_open();
            gate_attenuation_db = self.gate.attenuation_db();
        }
        tap_point!(AuditionTap::AfterStage(StageId::Gate));

        // 4. Parametric Voice EQ
        tap_point!(AuditionTap::BeforeStage(StageId::Eq));
        if self.params.advanced.eq.enabled {
            self.eq.process_frame(frame);
        }
        tap_point!(AuditionTap::AfterStage(StageId::Eq));

        // 5. De-Esser
        tap_point!(AuditionTap::BeforeStage(StageId::DeEsser));
        if self.params.advanced.deesser.enabled {
            self.deesser.process_frame(frame);
            deesser_gr_db = self.deesser.gr_db();
        }
        tap_point!(AuditionTap::AfterStage(StageId::DeEsser));

        // 6. Compressor
        tap_point!(AuditionTap::BeforeStage(StageId::Compressor));
        if self.params.advanced.compressor.enabled {
            self.compressor.process_frame(frame);
            compressor_gr_db = self.compressor.gr_db();
        }
        tap_point!(AuditionTap::AfterStage(StageId::Compressor));

        // 7. Brickwall Peak Limiter
        tap_point!(AuditionTap::BeforeStage(StageId::Limiter));
        if self.params.advanced.limiter.enabled {
            self.limiter.process_frame(frame);
        }
        tap_point!(AuditionTap::AfterStage(StageId::Limiter));

        // Fallback in case a caller passed a tap that didn't trigger above (all StageIds are covered).
        if alt_tap.is_some() && !cap_b {
            self.tap_buf_b.copy_from_slice(frame);
        }

        let elapsed_us = start.elapsed().as_micros().min(u32::MAX as u128) as u32;
        self.last_snapshot = MeterSnapshot {
            input_peak_db,
            input_rms_db,
            output_peak_db: input_peak_db,
            output_rms_db: input_rms_db,
            gate_open,
            gate_attenuation_db,
            compressor_gr_db,
            deesser_gr_db,
            active_ai_backend: active_ai,
            frame_time_us: elapsed_us,
            xruns: self.last_snapshot.xruns,
            had_disconnect_since_reset: self.last_snapshot.had_disconnect_since_reset,
        };

        cap_a
    }

    fn update_output_meters(&mut self, output_frame: &[f32; FRAME_SIZE]) {
        if let Some(m) = &self.meters {
            let (out_peak_db, out_rms_db) = peak_and_rms_db(output_frame);
            let snap = m.snapshot();
            self.last_snapshot.output_peak_db = out_peak_db;
            self.last_snapshot.output_rms_db = out_rms_db;
            self.last_snapshot.xruns = snap.xruns;
            self.last_snapshot.had_disconnect_since_reset = snap.had_disconnect_since_reset;
            m.update(&self.last_snapshot);
        }
    }

    pub fn eq_magnitude_db(&self, freq_hz: f32) -> f32 {
        if !self.params.advanced.eq.enabled || self.params.master_bypass {
            0.0
        } else {
            self.eq.magnitude_db(freq_hz)
        }
    }

    pub fn active_ai_backend(&self) -> AiBackendId {
        if self.params.master_bypass || !self.params.advanced.ai.enabled {
            AiBackendId::Bypass
        } else {
            self.ai.backend_id()
        }
    }

    pub fn maxine_status(&self) -> &MaxineStatus {
        &self.maxine
    }

    pub fn reset(&mut self) {
        self.hpf.reset();
        self.gate.reset();
        self.eq.reset();
        self.deesser.reset();
        self.compressor.reset();
        self.limiter.reset();
        self.raw_delay.reset();
        self.pre_ai_delay.reset();
    }
}

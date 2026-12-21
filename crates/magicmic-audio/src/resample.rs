use crate::AudioError;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};
use std::collections::VecDeque;
use wasapi::SampleType;

/// Real-time mono `f32` resampler built on `rubato = "5.1.1"`.
///
/// Bypasses resampling with zero overhead when `in_rate == out_rate`.
pub struct MonoResampler {
    in_rate: u32,
    out_rate: u32,
    inner: Option<Async<f32>>,
    pending_in: Vec<f32>,
    scratch_out: Vec<f32>,
}

impl MonoResampler {
    /// Creates a mono resampler between any two positive sample rates
    /// (e.g. 44.1 kHz, 48 kHz, 88.2 kHz, 96 kHz, 192 kHz).
    pub fn new(in_rate: u32, out_rate: u32) -> Result<Self, AudioError> {
        if in_rate == 0 || out_rate == 0 {
            return Err(AudioError::Backend(format!(
                "invalid sample rate conversion: {in_rate} Hz -> {out_rate} Hz"
            )));
        }

        if in_rate == out_rate {
            return Ok(Self {
                in_rate,
                out_rate,
                inner: None,
                pending_in: Vec::new(),
                scratch_out: Vec::new(),
            });
        }

        let ratio = out_rate as f64 / in_rate as f64;
        // ~10 ms chunk size keeps latency low while batching efficiently.
        let chunk_size = (in_rate as usize / 100).max(64);
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: None,
            oversampling_factor: 128,
            interpolation: SincInterpolationType::Cubic,
            window: WindowFunction::BlackmanHarris2,
        };

        let inner = Async::<f32>::new_sinc(
            ratio,
            1.05,
            &params,
            chunk_size,
            1,
            FixedAsync::Input,
        )
        .map_err(|e| AudioError::Backend(format!("failed to create resampler: {e}")))?;

        let max_out = inner.output_frames_max();
        let pending_cap = inner.input_frames_max() * 4;

        Ok(Self {
            in_rate,
            out_rate,
            inner: Some(inner),
            pending_in: Vec::with_capacity(pending_cap),
            scratch_out: vec![0.0; max_out],
        })
    }

    pub fn in_rate(&self) -> u32 {
        self.in_rate
    }

    pub fn out_rate(&self) -> u32 {
        self.out_rate
    }

    pub fn is_bypass(&self) -> bool {
        self.inner.is_none()
    }

    pub fn pending_input_len(&self) -> usize {
        self.pending_in.len()
    }

    pub fn input_delay_frames(&self) -> usize {
        self.inner
            .as_ref()
            .map(|r| r.output_delay())
            .unwrap_or(0)
    }

    pub fn reset(&mut self) {
        self.pending_in.clear();
        if let Some(r) = &mut self.inner {
            r.reset();
        }
    }

    /// Processes `input` mono samples and appends resampled mono samples to `output`.
    ///
    /// In bypass mode (`in_rate == out_rate`), this copies directly with zero delay.
    /// When resampling, samples are accumulated until a full chunk is ready so no
    /// per-call heap allocations are required once `output` has sufficient capacity.
    pub fn process_append(
        &mut self,
        input: &[f32],
        output: &mut Vec<f32>,
    ) -> Result<(), AudioError> {
        let Some(resampler) = &mut self.inner else {
            output.extend_from_slice(input);
            return Ok(());
        };

        if !input.is_empty() {
            self.pending_in.extend_from_slice(input);
        }

        loop {
            let needed = resampler.input_frames_next();
            if self.pending_in.len() < needed {
                break;
            }
            let out_frames = resampler.output_frames_next();
            if self.scratch_out.len() < out_frames {
                self.scratch_out.resize(out_frames, 0.0);
            }

            let in_adapter = InterleavedSlice::new(&self.pending_in[..needed], 1, needed)
                .map_err(|e| AudioError::Backend(format!("resampler input adapter error: {e}")))?;
            let mut out_adapter =
                InterleavedSlice::new_mut(&mut self.scratch_out[..out_frames], 1, out_frames)
                    .map_err(|e| {
                        AudioError::Backend(format!("resampler output adapter error: {e}"))
                    })?;

            let (consumed, written) = resampler
                .process_into_buffer(&in_adapter, &mut out_adapter, None)
                .map_err(|e| AudioError::Backend(format!("resample error: {e}")))?;

            output.extend_from_slice(&self.scratch_out[..written]);
            self.pending_in.drain(..consumed);
        }

        Ok(())
    }

    /// Flushes remaining buffered samples by padding with silence (useful for offline tests).
    pub fn flush_append(&mut self, output: &mut Vec<f32>) -> Result<(), AudioError> {
        if self.inner.is_none() || self.pending_in.is_empty() {
            return Ok(());
        }
        let needed = self.inner.as_ref().unwrap().input_frames_next();
        if self.pending_in.len() < needed {
            self.pending_in.resize(needed, 0.0);
        }
        self.process_append(&[], output)
    }
}

/// Mixes interleaved multi-channel `f32` audio down to mono (averaging channels).
/// Clears `out` before writing.
pub fn mixdown_to_mono(interleaved: &[f32], channels: usize, out: &mut Vec<f32>) {
    out.clear();
    if channels == 0 {
        return;
    }
    if channels == 1 {
        out.extend_from_slice(interleaved);
        return;
    }
    let inv = 1.0 / channels as f32;
    let frames = interleaved.len() / channels;
    out.reserve(frames);
    for frame in interleaved.chunks_exact(channels) {
        let sum: f32 = frame.iter().copied().sum();
        out.push(sum * inv);
    }
}

/// Expands mono `f32` audio to interleaved multi-channel audio by duplicating
/// each sample across all channels. Clears `out` before writing.
pub fn expand_mono_to_interleaved(mono: &[f32], channels: usize, out: &mut Vec<f32>) {
    out.clear();
    if channels == 0 {
        return;
    }
    if channels == 1 {
        out.extend_from_slice(mono);
        return;
    }
    out.reserve(mono.len() * channels);
    for &sample in mono {
        for _ in 0..channels {
            out.push(sample);
        }
    }
}

/// Decodes raw interleaved WASAPI capture bytes into mono `f32` samples.
///
/// Supports IEEE Float32, PCM Int16, PCM Int24 (packed), and PCM Int32
/// (including 24-bit valid audio left-justified in 32-bit containers).
pub fn decode_wasapi_bytes_to_mono(
    bytes: &[u8],
    channels: usize,
    bits_per_sample: u16,
    sample_type: SampleType,
    out_mono: &mut Vec<f32>,
) {
    out_mono.clear();
    if channels == 0 {
        return;
    }
    let bytes_per_sample = (bits_per_sample as usize) / 8;
    let frame_bytes = bytes_per_sample * channels;
    if bytes_per_sample == 0 || frame_bytes == 0 {
        return;
    }
    let inv_ch = 1.0 / channels as f32;
    let frames = bytes.len() / frame_bytes;
    out_mono.reserve(frames);

    for frame in bytes.chunks_exact(frame_bytes) {
        let mut sum = 0.0_f32;
        for sample_bytes in frame.chunks_exact(bytes_per_sample) {
            let s = match (sample_type, bits_per_sample) {
                (SampleType::Float, 32) => {
                    f32::from_le_bytes([
                        sample_bytes[0],
                        sample_bytes[1],
                        sample_bytes[2],
                        sample_bytes[3],
                    ])
                }
                (SampleType::Int, 16) => {
                    let v = i16::from_le_bytes([sample_bytes[0], sample_bytes[1]]);
                    v as f32 / 32_768.0_f32
                }
                (SampleType::Int, 24) => {
                    // Sign-extend 24-bit little-endian integer.
                    let raw = ((sample_bytes[2] as i32) << 24)
                        | ((sample_bytes[1] as i32) << 16)
                        | ((sample_bytes[0] as i32) << 8);
                    raw as f32 / 2_147_483_648.0_f32
                }
                (SampleType::Int, 32) => {
                    let v = i32::from_le_bytes([
                        sample_bytes[0],
                        sample_bytes[1],
                        sample_bytes[2],
                        sample_bytes[3],
                    ]);
                    v as f32 / 2_147_483_648.0_f32
                }
                _ => 0.0,
            };
            sum += s;
        }
        out_mono.push(sum * inv_ch);
    }
}

/// Encodes mono `f32` samples as duplicated interleaved WASAPI render bytes.
///
/// Supports IEEE Float32, PCM Int16, PCM Int24 (packed), and PCM Int32
/// (including 24-in-32 containers when `valid_bits == 24`).
pub fn encode_mono_to_wasapi_bytes(
    mono: &[f32],
    channels: usize,
    bits_per_sample: u16,
    valid_bits: u16,
    sample_type: SampleType,
    out_bytes: &mut Vec<u8>,
) -> Result<(), AudioError> {
    out_bytes.clear();
    if channels == 0 {
        return Ok(());
    }
    let bytes_per_sample = (bits_per_sample as usize) / 8;
    out_bytes.reserve(mono.len() * channels * bytes_per_sample);

    match (sample_type, bits_per_sample) {
        (SampleType::Float, 32) => {
            for &s in mono {
                let b = s.clamp(-1.0, 1.0).to_le_bytes();
                for _ in 0..channels {
                    out_bytes.extend_from_slice(&b);
                }
            }
        }
        (SampleType::Int, 16) => {
            for &s in mono {
                let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
                let b = v.to_le_bytes();
                for _ in 0..channels {
                    out_bytes.extend_from_slice(&b);
                }
            }
        }
        (SampleType::Int, 24) => {
            for &s in mono {
                let v = (s.clamp(-1.0, 1.0) * 8_388_607.0_f32).round() as i32;
                let b = v.to_le_bytes();
                for _ in 0..channels {
                    out_bytes.extend_from_slice(&b[..3]);
                }
            }
        }
        (SampleType::Int, 32) => {
            let mask = if valid_bits == 24 { !0xFFi32 } else { !0i32 };
            for &s in mono {
                let v = ((s.clamp(-1.0, 1.0) as f64 * 2_147_483_647.0_f64).round() as i32) & mask;
                let b = v.to_le_bytes();
                for _ in 0..channels {
                    out_bytes.extend_from_slice(&b);
                }
            }
        }
        other => {
            return Err(AudioError::Backend(format!(
                "unsupported WASAPI sample format: {:?} {}-bit",
                other.0, other.1
            )));
        }
    }

    Ok(())
}

/// Adaptive PI-controlled cubic drift compensator operating at the internal 48 kHz rate.
///
/// Compensates slight hardware quartz mismatches between the capture microphone and the
/// virtual output endpoint (typically 20–200 ppm) without introducing audible pitch shift
/// or periodic underruns/overflows.
pub struct DriftCompensator {
    history: VecDeque<f32>,
    phase: f64,
    primed: bool,
    ratio: f64,
    smoothed_buf_48k: Option<f64>,
    integral_err: f64,
}

impl DriftCompensator {
    const MAX_DRIFT_RATIO: f64 = 0.005;
    const PI_KP: f64 = 0.25;
    const PI_KI: f64 = 0.015;
    const SMOOTH_ALPHA: f64 = 0.05;

    pub fn new() -> Self {
        Self {
            history: VecDeque::with_capacity(1024),
            phase: 1.0,
            primed: false,
            ratio: 1.0,
            smoothed_buf_48k: None,
            integral_err: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.history.clear();
        self.phase = 1.0;
        self.primed = false;
        self.ratio = 1.0;
        self.smoothed_buf_48k = None;
        self.integral_err = 0.0;
    }

    pub fn seed_buffer_estimate(&mut self, buffered_48k: f64) {
        self.smoothed_buf_48k = Some(buffered_48k);
        self.integral_err = 0.0;
    }

    pub fn ratio(&self) -> f64 {
        self.ratio
    }

    #[cfg(test)]
    pub fn set_ratio(&mut self, ratio: f64) {
        self.ratio = ratio.clamp(1.0 - Self::MAX_DRIFT_RATIO, 1.0 + Self::MAX_DRIFT_RATIO);
    }

    pub fn pending_input_len(&self) -> usize {
        self.history.len().saturating_sub(1)
    }

    /// Updates the resampling ratio from the current total buffered depth (48 kHz samples)
    /// relative to `target_48k` over interval `dt_s`.
    pub fn update_control(&mut self, buffered_48k: f64, target_48k: f64, dt_s: f64) {
        if dt_s <= 0.0 || !dt_s.is_finite() {
            return;
        }
        let smoothed = match self.smoothed_buf_48k {
            Some(prev) => prev + Self::SMOOTH_ALPHA * (buffered_48k - prev),
            None => buffered_48k,
        };
        self.smoothed_buf_48k = Some(smoothed);

        let err_s = (smoothed - target_48k) / 48_000.0;
        let max_integral = Self::MAX_DRIFT_RATIO / Self::PI_KI;
        self.integral_err = (self.integral_err + err_s * dt_s).clamp(-max_integral, max_integral);
        let adj = (Self::PI_KP * err_s + Self::PI_KI * self.integral_err)
            .clamp(-Self::MAX_DRIFT_RATIO, Self::MAX_DRIFT_RATIO);
        self.ratio = 1.0 + adj;
    }

    /// Appends mono 48 kHz input samples and emits drift-compensated samples via 4-point
    /// Catmull-Rom cubic interpolation.
    pub fn process_append(&mut self, input: &[f32], output: &mut Vec<f32>) {
        if !input.is_empty() {
            if !self.primed {
                self.history.push_back(0.0);
                self.phase = 1.0;
                self.primed = true;
            }
            self.history.extend(input.iter().copied());
        }

        while self.history.len() >= 4 {
            let p0 = self.history[0];
            let p1 = self.history[1];
            let p2 = self.history[2];
            let p3 = self.history[3];
            let t = (self.phase - 1.0) as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let sample = 0.5
                * ((2.0 * p1)
                    + (-p0 + p2) * t
                    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                    + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
            output.push(sample);

            self.phase += self.ratio;
            while self.phase >= 2.0 && !self.history.is_empty() {
                self.history.pop_front();
                self.phase -= 1.0;
            }
        }
    }
}

impl Default for DriftCompensator {
    fn default() -> Self {
        Self::new()
    }
}

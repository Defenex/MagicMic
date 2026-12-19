use crate::params::AiBackendId;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

/// Value snapshot polled by the GPUI UI at 60/120 FPS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterSnapshot {
    pub input_peak_db: f32,
    pub input_rms_db: f32,
    pub output_peak_db: f32,
    pub output_rms_db: f32,
    pub gate_open: bool,
    /// Negative or zero dB attenuation applied by the noise gate.
    pub gate_attenuation_db: f32,
    /// Negative or zero dB gain reduction applied by the compressor.
    pub compressor_gr_db: f32,
    /// Negative or zero dB gain reduction applied by the de-esser.
    pub deesser_gr_db: f32,
    pub active_ai_backend: AiBackendId,
    /// Processing time of the most recent 10 ms frame in microseconds.
    pub frame_time_us: u32,
    pub xruns: u64,
}

impl Default for MeterSnapshot {
    fn default() -> Self {
        Self {
            input_peak_db: -90.0,
            input_rms_db: -90.0,
            output_peak_db: -90.0,
            output_rms_db: -90.0,
            gate_open: false,
            gate_attenuation_db: 0.0,
            compressor_gr_db: 0.0,
            deesser_gr_db: 0.0,
            active_ai_backend: AiBackendId::Bypass,
            frame_time_us: 0,
            xruns: 0,
        }
    }
}

/// Lock-free atomic meter bus written by the DSP thread and read by the UI thread.
pub struct SharedMeters {
    input_peak_db: AtomicU32,
    input_rms_db: AtomicU32,
    output_peak_db: AtomicU32,
    output_rms_db: AtomicU32,
    gate_open: AtomicBool,
    gate_attenuation_db: AtomicU32,
    compressor_gr_db: AtomicU32,
    deesser_gr_db: AtomicU32,
    active_ai_backend: AtomicU8,
    frame_time_us: AtomicU32,
    xruns: AtomicU64,
}

impl Default for SharedMeters {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedMeters {
    pub fn new() -> Self {
        let d = MeterSnapshot::default();
        Self {
            input_peak_db: AtomicU32::new(d.input_peak_db.to_bits()),
            input_rms_db: AtomicU32::new(d.input_rms_db.to_bits()),
            output_peak_db: AtomicU32::new(d.output_peak_db.to_bits()),
            output_rms_db: AtomicU32::new(d.output_rms_db.to_bits()),
            gate_open: AtomicBool::new(d.gate_open),
            gate_attenuation_db: AtomicU32::new(d.gate_attenuation_db.to_bits()),
            compressor_gr_db: AtomicU32::new(d.compressor_gr_db.to_bits()),
            deesser_gr_db: AtomicU32::new(d.deesser_gr_db.to_bits()),
            active_ai_backend: AtomicU8::new(d.active_ai_backend as u8),
            frame_time_us: AtomicU32::new(d.frame_time_us),
            xruns: AtomicU64::new(d.xruns),
        }
    }

    pub fn update(&self, s: &MeterSnapshot) {
        self.input_peak_db.store(s.input_peak_db.to_bits(), Ordering::Relaxed);
        self.input_rms_db.store(s.input_rms_db.to_bits(), Ordering::Relaxed);
        self.output_peak_db.store(s.output_peak_db.to_bits(), Ordering::Relaxed);
        self.output_rms_db.store(s.output_rms_db.to_bits(), Ordering::Relaxed);
        self.gate_open.store(s.gate_open, Ordering::Relaxed);
        self.gate_attenuation_db
            .store(s.gate_attenuation_db.to_bits(), Ordering::Relaxed);
        self.compressor_gr_db
            .store(s.compressor_gr_db.to_bits(), Ordering::Relaxed);
        self.deesser_gr_db.store(s.deesser_gr_db.to_bits(), Ordering::Relaxed);
        self.active_ai_backend
            .store(s.active_ai_backend as u8, Ordering::Relaxed);
        self.frame_time_us.store(s.frame_time_us, Ordering::Relaxed);
    }

    pub fn increment_xruns(&self) {
        self.xruns.fetch_add(1, Ordering::Relaxed);
    }

    pub fn reset_xruns(&self) {
        self.xruns.store(0, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> MeterSnapshot {
        MeterSnapshot {
            input_peak_db: f32::from_bits(self.input_peak_db.load(Ordering::Relaxed)),
            input_rms_db: f32::from_bits(self.input_rms_db.load(Ordering::Relaxed)),
            output_peak_db: f32::from_bits(self.output_peak_db.load(Ordering::Relaxed)),
            output_rms_db: f32::from_bits(self.output_rms_db.load(Ordering::Relaxed)),
            gate_open: self.gate_open.load(Ordering::Relaxed),
            gate_attenuation_db: f32::from_bits(
                self.gate_attenuation_db.load(Ordering::Relaxed),
            ),
            compressor_gr_db: f32::from_bits(self.compressor_gr_db.load(Ordering::Relaxed)),
            deesser_gr_db: f32::from_bits(self.deesser_gr_db.load(Ordering::Relaxed)),
            active_ai_backend: AiBackendId::from_u8(
                self.active_ai_backend.load(Ordering::Relaxed),
            ),
            frame_time_us: self.frame_time_us.load(Ordering::Relaxed),
            xruns: self.xruns.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_meters_round_trips_atomically() {
        let m = SharedMeters::new();
        let snap = MeterSnapshot {
            input_peak_db: -6.5,
            input_rms_db: -18.2,
            output_peak_db: -1.1,
            output_rms_db: -14.0,
            gate_open: true,
            gate_attenuation_db: 0.0,
            compressor_gr_db: -3.4,
            deesser_gr_db: -1.2,
            active_ai_backend: AiBackendId::NvidiaMaxine,
            frame_time_us: 820,
            xruns: 2,
        };
        m.increment_xruns();
        m.update(&snap);
        let read = m.snapshot();
        assert_eq!(read.xruns, 1);
        assert_eq!(read.active_ai_backend, AiBackendId::NvidiaMaxine);
        assert!((read.output_peak_db - (-1.1)).abs() < 1e-6);
        assert!(read.gate_open);

        m.reset_xruns();
        assert_eq!(m.snapshot().xruns, 0);
    }
}

use std::f64::consts::{FRAC_1_SQRT_2, PI};

/// Floor value in dBFS used for silence / zero amplitude.
pub const DB_FLOOR: f32 = -90.0;

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    if !db.is_finite() {
        return 0.0;
    }
    10.0f32.powf(db * 0.05)
}

#[inline]
pub fn lin_to_db(lin: f32) -> f32 {
    if !lin.is_finite() || lin <= 1e-6 {
        DB_FLOOR
    } else {
        (20.0 * lin.log10()).max(DB_FLOOR)
    }
}

/// One-pole exponential smoothing coefficient for a given time constant in ms.
#[inline]
pub fn time_coeff(ms: f32, sample_rate: f32) -> f32 {
    if ms <= 0.0 || !ms.is_finite() {
        0.0
    } else {
        (-1.0 / (ms * 0.001 * sample_rate)).exp()
    }
}

/// Compute peak and RMS levels in dBFS for a slice of mono samples.
pub fn peak_and_rms_db(samples: &[f32]) -> (f32, f32) {
    if samples.is_empty() {
        return (DB_FLOOR, DB_FLOOR);
    }
    let mut peak = 0.0f32;
    let mut sum_sq = 0.0f64;
    for &s in samples {
        let a = s.abs();
        if a > peak {
            peak = a;
        }
        let d = s as f64;
        sum_sq += d * d;
    }
    let rms = (sum_sq / samples.len() as f64).sqrt() as f32;
    (lin_to_db(peak), lin_to_db(rms))
}

/// Normalized biquad coefficients (`a0 = 1.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self::identity()
    }
}

impl BiquadCoeffs {
    #[inline]
    pub const fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }

    #[inline]
    fn sanitize_freq(freq_hz: f32, sample_rate: f32) -> f64 {
        let sr = sample_rate.max(1000.0) as f64;
        (freq_hz as f64).clamp(10.0, 0.49 * sr)
    }

    #[inline]
    fn sanitize_q(q: f32) -> f64 {
        if !q.is_finite() {
            FRAC_1_SQRT_2
        } else {
            (q as f64).clamp(0.1, 20.0)
        }
    }

    pub fn highpass(freq_hz: f32, q: f32, sample_rate: f32) -> Self {
        let sr = sample_rate.max(1000.0) as f64;
        let f0 = Self::sanitize_freq(freq_hz, sample_rate);
        let q = Self::sanitize_q(q);
        let w0 = 2.0 * PI * f0 / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        let inv_a0 = 1.0 / a0;
        let half = 0.5 * (1.0 + cos_w0);
        Self {
            b0: half * inv_a0,
            b1: -(1.0 + cos_w0) * inv_a0,
            b2: half * inv_a0,
            a1: (-2.0 * cos_w0) * inv_a0,
            a2: (1.0 - alpha) * inv_a0,
        }
    }

    pub fn low_shelf(freq_hz: f32, gain_db: f32, q: f32, sample_rate: f32) -> Self {
        let sr = sample_rate.max(1000.0) as f64;
        let f0 = Self::sanitize_freq(freq_hz, sample_rate);
        let q = Self::sanitize_q(q);
        let gain_db = (gain_db as f64).clamp(-24.0, 24.0);
        if gain_db.abs() < 1e-4 {
            return Self::identity();
        }
        let a = 10.0f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f0 / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        let inv_a0 = 1.0 / a0;
        Self {
            b0: b0 * inv_a0,
            b1: b1 * inv_a0,
            b2: b2 * inv_a0,
            a1: a1 * inv_a0,
            a2: a2 * inv_a0,
        }
    }

    pub fn high_shelf(freq_hz: f32, gain_db: f32, q: f32, sample_rate: f32) -> Self {
        let sr = sample_rate.max(1000.0) as f64;
        let f0 = Self::sanitize_freq(freq_hz, sample_rate);
        let q = Self::sanitize_q(q);
        let gain_db = (gain_db as f64).clamp(-24.0, 24.0);
        if gain_db.abs() < 1e-4 {
            return Self::identity();
        }
        let a = 10.0f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f0 / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        let inv_a0 = 1.0 / a0;
        Self {
            b0: b0 * inv_a0,
            b1: b1 * inv_a0,
            b2: b2 * inv_a0,
            a1: a1 * inv_a0,
            a2: a2 * inv_a0,
        }
    }

    pub fn peaking(freq_hz: f32, gain_db: f32, q: f32, sample_rate: f32) -> Self {
        let sr = sample_rate.max(1000.0) as f64;
        let f0 = Self::sanitize_freq(freq_hz, sample_rate);
        let q = Self::sanitize_q(q);
        let gain_db = (gain_db as f64).clamp(-24.0, 24.0);
        if gain_db.abs() < 1e-4 {
            return Self::identity();
        }
        let a = 10.0f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * f0 / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;
        let inv_a0 = 1.0 / a0;
        Self {
            b0: b0 * inv_a0,
            b1: b1 * inv_a0,
            b2: b2 * inv_a0,
            a1: a1 * inv_a0,
            a2: a2 * inv_a0,
        }
    }

    /// Constant 0 dB peak gain RBJ bandpass filter.
    pub fn bandpass(freq_hz: f32, q: f32, sample_rate: f32) -> Self {
        let sr = sample_rate.max(1000.0) as f64;
        let f0 = Self::sanitize_freq(freq_hz, sample_rate);
        let q = Self::sanitize_q(q);
        let w0 = 2.0 * PI * f0 / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        let inv_a0 = 1.0 / a0;
        Self {
            b0: alpha * inv_a0,
            b1: 0.0,
            b2: -alpha * inv_a0,
            a1: (-2.0 * cos_w0) * inv_a0,
            a2: (1.0 - alpha) * inv_a0,
        }
    }

    /// Exact analytical magnitude response in dB at `freq_hz`.
    pub fn magnitude_db(&self, freq_hz: f32, sample_rate: f32) -> f32 {
        let sr = sample_rate.max(1000.0) as f64;
        let f = (freq_hz as f64).clamp(1.0, 0.4999 * sr);
        let w = 2.0 * PI * f / sr;
        let cw = w.cos();
        let sw = w.sin();
        let c2w = (2.0 * w).cos();
        let s2w = (2.0 * w).sin();

        let num_re = self.b0 + self.b1 * cw + self.b2 * c2w;
        let num_im = -(self.b1 * sw + self.b2 * s2w);
        let den_re = 1.0 + self.a1 * cw + self.a2 * c2w;
        let den_im = -(self.a1 * sw + self.a2 * s2w);

        let num_sq = num_re * num_re + num_im * num_im;
        let den_sq = (den_re * den_re + den_im * den_im).max(1e-24);
        let mag_sq = (num_sq / den_sq).max(1e-18);
        (10.0 * mag_sq.log10()) as f32
    }

    #[inline]
    fn approx_eq(&self, other: &Self) -> bool {
        (self.b0 - other.b0).abs() < 1e-7
            && (self.b1 - other.b1).abs() < 1e-7
            && (self.b2 - other.b2).abs() < 1e-7
            && (self.a1 - other.a1).abs() < 1e-7
            && (self.a2 - other.a2).abs() < 1e-7
    }
}

/// Direct Form II Transposed biquad filter with click-free coefficient ramping.
#[derive(Debug, Clone)]
pub struct Biquad {
    current: BiquadCoeffs,
    target: BiquadCoeffs,
    step: BiquadCoeffs,
    ramp_samples: usize,
    ramp_remaining: usize,
    z1: f64,
    z2: f64,
}

impl Default for Biquad {
    fn default() -> Self {
        Self::new(BiquadCoeffs::identity(), 128)
    }
}

impl Biquad {
    /// Creates a new biquad initialized immediately to `coeffs`, using `ramp_samples`
    /// linear interpolation steps for subsequent parameter updates.
    pub fn new(coeffs: BiquadCoeffs, ramp_samples: usize) -> Self {
        Self {
            current: coeffs,
            target: coeffs,
            step: BiquadCoeffs {
                b0: 0.0,
                b1: 0.0,
                b2: 0.0,
                a1: 0.0,
                a2: 0.0,
            },
            ramp_samples: ramp_samples.max(1),
            ramp_remaining: 0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn set_immediate(&mut self, coeffs: BiquadCoeffs) {
        self.current = coeffs;
        self.target = coeffs;
        self.ramp_remaining = 0;
    }

    pub fn set_target(&mut self, coeffs: BiquadCoeffs) {
        if self.target.approx_eq(&coeffs) {
            return;
        }
        self.target = coeffs;
        let inv_n = 1.0 / self.ramp_samples as f64;
        self.step = BiquadCoeffs {
            b0: (coeffs.b0 - self.current.b0) * inv_n,
            b1: (coeffs.b1 - self.current.b1) * inv_n,
            b2: (coeffs.b2 - self.current.b2) * inv_n,
            a1: (coeffs.a1 - self.current.a1) * inv_n,
            a2: (coeffs.a2 - self.current.a2) * inv_n,
        };
        self.ramp_remaining = self.ramp_samples;
    }

    #[inline]
    pub fn process_sample(&mut self, x: f32) -> f32 {
        if self.ramp_remaining > 0 {
            self.ramp_remaining -= 1;
            if self.ramp_remaining == 0 {
                self.current = self.target;
            } else {
                self.current.b0 += self.step.b0;
                self.current.b1 += self.step.b1;
                self.current.b2 += self.step.b2;
                self.current.a1 += self.step.a1;
                self.current.a2 += self.step.a2;
            }
        }
        let c = self.current;
        let xd = x as f64;
        let y = c.b0 * xd + self.z1;
        let mut z1 = c.b1 * xd - c.a1 * y + self.z2;
        let mut z2 = c.b2 * xd - c.a2 * y;
        if z1.abs() < 1e-20 {
            z1 = 0.0;
        }
        if z2.abs() < 1e-20 {
            z2 = 0.0;
        }
        self.z1 = z1;
        self.z2 = z2;
        y as f32
    }

    pub fn process_slice(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            *s = self.process_sample(*s);
        }
    }

    /// Analytical magnitude response in dB at `freq_hz` for the target coefficients.
    pub fn magnitude_db(&self, freq_hz: f32, sample_rate: f32) -> f32 {
        self.target.magnitude_db(freq_hz, sample_rate)
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
        self.current = self.target;
        self.ramp_remaining = 0;
    }
}

/// Butterworth high-pass filter supporting 2nd-order (12 dB/oct) and 4th-order (24 dB/oct).
#[derive(Debug, Clone)]
pub struct HighPassFilter {
    sample_rate: f32,
    cutoff_hz: f32,
    order: u8,
    stage1: Biquad,
    stage2: Biquad,
}

impl HighPassFilter {
    // Exact 4th-order Butterworth pole Q factors: 1 / (2 * cos((2k-1)*pi / 8)).
    const BW4_Q1: f32 = 0.541_196_1;
    const BW4_Q2: f32 = 1.306_563;

    pub fn new(sample_rate: f32, cutoff_hz: f32, order: u8) -> Self {
        let mut hpf = Self {
            sample_rate,
            cutoff_hz,
            order: if order >= 4 { 4 } else { 2 },
            stage1: Biquad::new(BiquadCoeffs::identity(), 128),
            stage2: Biquad::new(BiquadCoeffs::identity(), 128),
        };
        hpf.apply_immediate(cutoff_hz, order);
        hpf
    }

    fn apply_immediate(&mut self, cutoff_hz: f32, order: u8) {
        self.cutoff_hz = cutoff_hz;
        self.order = if order >= 4 { 4 } else { 2 };
        if self.order == 4 {
            self.stage1
                .set_immediate(BiquadCoeffs::highpass(cutoff_hz, Self::BW4_Q1, self.sample_rate));
            self.stage2
                .set_immediate(BiquadCoeffs::highpass(cutoff_hz, Self::BW4_Q2, self.sample_rate));
        } else {
            self.stage1.set_immediate(BiquadCoeffs::highpass(
                cutoff_hz,
                FRAC_1_SQRT_2 as f32,
                self.sample_rate,
            ));
            self.stage2.set_immediate(BiquadCoeffs::identity());
        }
    }

    pub fn configure(&mut self, cutoff_hz: f32, order: u8) {
        let norm_order = if order >= 4 { 4 } else { 2 };
        if (cutoff_hz - self.cutoff_hz).abs() < 1e-3 && norm_order == self.order {
            return;
        }
        self.cutoff_hz = cutoff_hz;
        self.order = norm_order;
        if self.order == 4 {
            self.stage1
                .set_target(BiquadCoeffs::highpass(cutoff_hz, Self::BW4_Q1, self.sample_rate));
            self.stage2
                .set_target(BiquadCoeffs::highpass(cutoff_hz, Self::BW4_Q2, self.sample_rate));
        } else {
            self.stage1.set_target(BiquadCoeffs::highpass(
                cutoff_hz,
                FRAC_1_SQRT_2 as f32,
                self.sample_rate,
            ));
            self.stage2.set_target(BiquadCoeffs::identity());
        }
    }

    pub fn process_frame(&mut self, samples: &mut [f32]) {
        if self.order == 4 {
            for s in samples.iter_mut() {
                let y = self.stage1.process_sample(*s);
                *s = self.stage2.process_sample(y);
            }
        } else {
            self.stage1.process_slice(samples);
        }
    }

    pub fn magnitude_db(&self, freq_hz: f32) -> f32 {
        let m1 = self.stage1.magnitude_db(freq_hz, self.sample_rate);
        if self.order == 4 {
            m1 + self.stage2.magnitude_db(freq_hz, self.sample_rate)
        } else {
            m1
        }
    }

    pub fn reset(&mut self) {
        self.stage1.reset();
        self.stage2.reset();
    }
}

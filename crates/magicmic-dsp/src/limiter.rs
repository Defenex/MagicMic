use magicmic_core::LimiterParams;

use crate::biquad::{db_to_lin, time_coeff};

/// Fast transparent brickwall peak limiter.
///
/// Instantaneously pulls gain down whenever a sample would exceed `ceiling_db`,
/// then releases smoothly according to `release_ms`.
#[derive(Debug, Clone)]
pub struct PeakLimiter {
    sample_rate: f32,
    params: LimiterParams,
    gain: f32,
    release_coeff: f32,
}

impl PeakLimiter {
    pub fn new(sample_rate: f32, params: LimiterParams) -> Self {
        let mut lim = Self {
            sample_rate,
            params,
            gain: 1.0,
            release_coeff: 0.0,
        };
        lim.update_coeffs();
        lim
    }

    fn update_coeffs(&mut self) {
        self.release_coeff = time_coeff(self.params.release_ms.max(5.0), self.sample_rate);
    }

    pub fn configure(&mut self, params: &LimiterParams) {
        self.params = params.clone();
        self.update_coeffs();
    }

    pub fn process_frame(&mut self, samples: &mut [f32]) {
        let ceiling = db_to_lin(self.params.ceiling_db).max(1e-4);

        for s in samples.iter_mut() {
            let x = *s;
            let abs_x = x.abs();
            let required_gain = if abs_x > ceiling {
                ceiling / abs_x
            } else {
                1.0
            };

            if required_gain < self.gain {
                // Instant attack guarantees strict brickwall ceiling enforcement.
                self.gain = required_gain;
            } else {
                self.gain =
                    self.release_coeff * self.gain + (1.0 - self.release_coeff) * required_gain;
            }

            let y = x * self.gain;
            // Final safety clamp against floating-point rounding overshoot.
            *s = y.clamp(-ceiling, ceiling);
        }
    }

    pub fn reset(&mut self) {
        self.gain = 1.0;
    }
}

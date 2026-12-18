use magicmic_core::CompressorParams;

use crate::biquad::{db_to_lin, lin_to_db, time_coeff};

/// Soft-knee feed-forward RMS/peak-hybrid voice compressor with makeup gain.
#[derive(Debug, Clone)]
pub struct Compressor {
    sample_rate: f32,
    params: CompressorParams,
    gr_env_db: f32,
    attack_coeff: f32,
    release_coeff: f32,
    last_gr_db: f32,
}

impl Compressor {
    pub fn new(sample_rate: f32, params: CompressorParams) -> Self {
        let mut comp = Self {
            sample_rate,
            params,
            gr_env_db: 0.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
            last_gr_db: 0.0,
        };
        comp.update_coeffs();
        comp
    }

    fn update_coeffs(&mut self) {
        self.attack_coeff = time_coeff(self.params.attack_ms.max(0.2), self.sample_rate);
        self.release_coeff = time_coeff(self.params.release_ms.max(5.0), self.sample_rate);
    }

    pub fn configure(&mut self, params: &CompressorParams) {
        self.params = params.clone();
        self.update_coeffs();
    }

    /// Static gain-computer curve: returns target gain reduction in dB (<= 0.0).
    #[inline]
    fn compute_gr_db(&self, input_db: f32) -> f32 {
        let threshold = self.params.threshold_db;
        let ratio = self.params.ratio.max(1.0);
        let knee = self.params.knee_db.max(0.0);
        let slope = 1.0 - 1.0 / ratio;

        let over = input_db - threshold;
        if knee > 1e-3 {
            let half_knee = 0.5 * knee;
            if over <= -half_knee {
                0.0
            } else if over >= half_knee {
                -slope * over
            } else {
                let x = over + half_knee;
                -slope * (x * x) / (2.0 * knee)
            }
        } else if over > 0.0 {
            -slope * over
        } else {
            0.0
        }
    }

    pub fn process_frame(&mut self, samples: &mut [f32]) {
        let makeup_lin = db_to_lin(self.params.makeup_gain_db);
        let mut min_gr_db = 0.0f32;

        for s in samples.iter_mut() {
            let level_db = lin_to_db(s.abs());
            let target_gr_db = self.compute_gr_db(level_db);

            // Smooth directly in the dB gain domain (more negative = more compression = attack).
            let coeff = if target_gr_db < self.gr_env_db {
                self.attack_coeff
            } else {
                self.release_coeff
            };
            self.gr_env_db = coeff * self.gr_env_db + (1.0 - coeff) * target_gr_db;
            if self.gr_env_db < min_gr_db {
                min_gr_db = self.gr_env_db;
            }

            *s *= db_to_lin(self.gr_env_db) * makeup_lin;
        }

        self.last_gr_db = min_gr_db;
    }

    /// Most recent peak gain reduction in dB (0.0 or negative).
    pub fn gr_db(&self) -> f32 {
        self.last_gr_db.min(0.0)
    }

    pub fn reset(&mut self) {
        self.gr_env_db = 0.0;
        self.last_gr_db = 0.0;
    }
}

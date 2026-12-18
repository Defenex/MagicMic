use magicmic_core::GateParams;

use crate::biquad::{db_to_lin, lin_to_db, time_coeff};

/// Smooth downward expander / noise gate with dual-threshold hysteresis.
#[derive(Debug, Clone)]
pub struct NoiseGate {
    sample_rate: f32,
    params: GateParams,
    env: f32,
    gain_db: f32,
    open: bool,
    hold_counter: usize,
    det_attack_coeff: f32,
    det_release_coeff: f32,
    attack_coeff: f32,
    release_coeff: f32,
    hold_samples: usize,
}

impl NoiseGate {
    pub fn new(sample_rate: f32, params: GateParams) -> Self {
        let mut gate = Self {
            sample_rate,
            params: params.clone(),
            env: 0.0,
            gain_db: params.range_db.min(0.0),
            open: false,
            hold_counter: 0,
            det_attack_coeff: 0.0,
            det_release_coeff: 0.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
            hold_samples: 0,
        };
        gate.update_coeffs();
        gate
    }

    pub fn configure(&mut self, params: &GateParams) {
        self.params = params.clone();
        self.update_coeffs();
    }

    fn update_coeffs(&mut self) {
        // Fast level detector to react cleanly to speech onsets without chattering.
        self.det_attack_coeff = time_coeff(1.0, self.sample_rate);
        self.det_release_coeff = time_coeff(25.0, self.sample_rate);
        self.attack_coeff = time_coeff(self.params.attack_ms.max(0.2), self.sample_rate);
        self.release_coeff = time_coeff(self.params.release_ms.max(5.0), self.sample_rate);
        self.hold_samples = ((self.params.hold_ms.max(0.0) * 0.001) * self.sample_rate) as usize;
    }

    pub fn process_frame(&mut self, samples: &mut [f32]) {
        let open_db = self.params.open_threshold_db;
        let close_db = self.params.close_threshold_db.min(open_db - 0.5);
        let floor_db = self.params.range_db.min(0.0);

        for s in samples.iter_mut() {
            let level = s.abs();
            if level > self.env {
                self.env = self.det_attack_coeff * self.env + (1.0 - self.det_attack_coeff) * level;
            } else {
                self.env =
                    self.det_release_coeff * self.env + (1.0 - self.det_release_coeff) * level;
            }

            let env_db = lin_to_db(self.env);
            if self.open {
                if env_db >= close_db {
                    self.hold_counter = self.hold_samples;
                } else if self.hold_counter > 0 {
                    self.hold_counter -= 1;
                } else {
                    self.open = false;
                }
            } else if env_db >= open_db {
                self.open = true;
                self.hold_counter = self.hold_samples;
            }

            let target_gain_db = if self.open { 0.0 } else { floor_db };
            let coeff = if target_gain_db > self.gain_db {
                self.attack_coeff
            } else {
                self.release_coeff
            };
            self.gain_db = coeff * self.gain_db + (1.0 - coeff) * target_gain_db;
            if (self.gain_db - target_gain_db).abs() < 1e-4 {
                self.gain_db = target_gain_db;
            }

            *s *= db_to_lin(self.gain_db);
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Current attenuation in dB (0.0 when fully open, negative when attenuating).
    pub fn attenuation_db(&self) -> f32 {
        self.gain_db.min(0.0)
    }

    pub fn reset(&mut self) {
        self.env = 0.0;
        self.gain_db = self.params.range_db.min(0.0);
        self.open = false;
        self.hold_counter = 0;
    }
}

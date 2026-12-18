use magicmic_core::DeEsserParams;

use crate::biquad::{Biquad, BiquadCoeffs, lin_to_db, time_coeff};

/// Split-band dynamic sibilance tamer.
///
/// Uses a bandpass sidechain detector centered at `center_hz` / `q` to drive a
/// dynamic peaking cut up to `max_cut_db` only when sibilant energy exceeds `threshold_db`.
#[derive(Debug, Clone)]
pub struct DeEsser {
    sample_rate: f32,
    params: DeEsserParams,
    sidechain: Biquad,
    cut_filter: Biquad,
    env: f32,
    attack_coeff: f32,
    release_coeff: f32,
    current_gr_db: f32,
    last_cut_db: f32,
}

impl DeEsser {
    pub fn new(sample_rate: f32, params: DeEsserParams) -> Self {
        let sc = BiquadCoeffs::bandpass(params.center_hz, params.q, sample_rate);
        let mut de = Self {
            sample_rate,
            params,
            sidechain: Biquad::new(sc, 128),
            cut_filter: Biquad::new(BiquadCoeffs::identity(), 32),
            env: 0.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
            current_gr_db: 0.0,
            last_cut_db: 0.0,
        };
        de.update_coeffs();
        de
    }

    fn update_coeffs(&mut self) {
        self.sidechain.set_target(BiquadCoeffs::bandpass(
            self.params.center_hz,
            self.params.q,
            self.sample_rate,
        ));
        self.attack_coeff = time_coeff(self.params.attack_ms.max(0.2), self.sample_rate);
        self.release_coeff = time_coeff(self.params.release_ms.max(5.0), self.sample_rate);
    }

    pub fn configure(&mut self, params: &DeEsserParams) {
        self.params = params.clone();
        self.update_coeffs();
    }

    pub fn process_frame(&mut self, samples: &mut [f32]) {
        let threshold = self.params.threshold_db;
        let max_cut = self.params.max_cut_db.max(0.0);
        let center_hz = self.params.center_hz;
        let q = self.params.q.max(0.5);
        let mut max_gr = 0.0f32;

        // Update the dynamic peaking filter in tiny sub-blocks for low CPU & smooth response.
        let mut block_counter = 0usize;
        for s in samples.iter_mut() {
            let dry = *s;
            let sib = self.sidechain.process_sample(dry).abs();
            if sib > self.env {
                self.env = self.attack_coeff * self.env + (1.0 - self.attack_coeff) * sib;
            } else {
                self.env = self.release_coeff * self.env + (1.0 - self.release_coeff) * sib;
            }

            // Compensate sine peak-vs-RMS expectation slightly so threshold matches typical dBFS intuition.
            let env_db = lin_to_db(self.env);
            let over = (env_db - threshold).max(0.0);
            // Smooth 2:1-style progressive dynamic cut capped at max_cut_db.
            let cut_db = (over * 0.75).min(max_cut);
            let gr_db = -cut_db;
            if gr_db < max_gr {
                max_gr = gr_db;
            }

            if block_counter == 0 {
                if (cut_db - self.last_cut_db).abs() > 0.05 || cut_db == 0.0 && self.last_cut_db != 0.0 {
                    self.last_cut_db = cut_db;
                    let coeffs = if cut_db > 0.02 {
                        BiquadCoeffs::peaking(center_hz, -cut_db, q, self.sample_rate)
                    } else {
                        BiquadCoeffs::identity()
                    };
                    self.cut_filter.set_target(coeffs);
                }
            }
            block_counter = (block_counter + 1) & 15; // every 16 samples (~0.33 ms)

            *s = self.cut_filter.process_sample(dry);
        }

        self.current_gr_db = max_gr;
    }

    /// Most recent peak gain reduction in dB (0.0 or negative).
    pub fn gr_db(&self) -> f32 {
        self.current_gr_db.min(0.0)
    }

    pub fn reset(&mut self) {
        self.sidechain.reset();
        self.cut_filter.reset();
        self.cut_filter.set_immediate(BiquadCoeffs::identity());
        self.env = 0.0;
        self.current_gr_db = 0.0;
        self.last_cut_db = 0.0;
    }
}

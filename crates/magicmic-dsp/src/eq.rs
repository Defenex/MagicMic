use magicmic_core::{EqBandKind, EqBandParams, EqParams};

use crate::biquad::{Biquad, BiquadCoeffs};

/// 5-band parametric voice EQ (`LowShelf`, `MudCut`, `Body`, `Presence`, `Air`).
#[derive(Debug, Clone)]
pub struct ParametricEq {
    sample_rate: f32,
    bands: [Biquad; 5],
    params: EqParams,
    override_gains_db: Option<[f32; 5]>,
}

impl ParametricEq {
    pub fn new(sample_rate: f32, params: EqParams) -> Self {
        let bands = std::array::from_fn(|i| {
            Biquad::new(Self::band_coeffs(&params.bands[i], None, sample_rate), 128)
        });
        Self {
            sample_rate,
            bands,
            params,
            override_gains_db: None,
        }
    }

    fn band_coeffs(band: &EqBandParams, gain_override: Option<f32>, sr: f32) -> BiquadCoeffs {
        let gain_db = gain_override.unwrap_or(band.gain_db);
        match band.kind {
            EqBandKind::LowShelf => BiquadCoeffs::low_shelf(band.freq_hz, gain_db, band.q, sr),
            EqBandKind::Peaking => BiquadCoeffs::peaking(band.freq_hz, gain_db, band.q, sr),
            EqBandKind::HighShelf => BiquadCoeffs::high_shelf(band.freq_hz, gain_db, band.q, sr),
        }
    }

    fn refresh_targets(&mut self) {
        for i in 0..5 {
            let gain_override = self.override_gains_db.map(|g| g[i]);
            let c = Self::band_coeffs(&self.params.bands[i], gain_override, self.sample_rate);
            self.bands[i].set_target(c);
        }
    }

    pub fn configure(&mut self, params: &EqParams) {
        self.params = params.clone();
        self.refresh_targets();
    }

    /// Temporarily override the 5 band gains (dB) for wizard A/B blind taste comparisons.
    pub fn set_override_gains(&mut self, gains_db: Option<[f32; 5]>) {
        self.override_gains_db = gains_db;
        self.refresh_targets();
    }

    pub fn override_gains(&self) -> Option<[f32; 5]> {
        self.override_gains_db
    }

    pub fn process_frame(&mut self, samples: &mut [f32]) {
        for s in samples.iter_mut() {
            let mut x = *s;
            for band in &mut self.bands {
                x = band.process_sample(x);
            }
            *s = x;
        }
    }

    /// Composite analytical magnitude response in dB across all 5 bands.
    pub fn magnitude_db(&self, freq_hz: f32) -> f32 {
        let mut total = 0.0f32;
        for band in &self.bands {
            total += band.magnitude_db(freq_hz, self.sample_rate);
        }
        total
    }

    pub fn reset(&mut self) {
        for band in &mut self.bands {
            band.reset();
        }
    }
}

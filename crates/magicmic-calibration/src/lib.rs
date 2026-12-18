use magicmic_core::{ChainParams, StageId};
use serde::{Deserialize, Serialize};

pub const SAMPLE_RATE: u32 = 48_000;

pub const CALIBRATION_PHRASE: &str =
    "She sells crisp studio podcasts with smooth, bright voices and punchy bass, while quiet pauses stay completely clean.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GainStatus {
    TooQuiet,
    Optimal,
    Clipping,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GainCheckReport {
    pub rms_db: f32,
    pub peak_db: f32,
    pub status: GainStatus,
    pub suggested_delta_db: f32,
    pub advice: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SilenceReport {
    pub rms_db: f32,
    pub peak_db: f32,
    pub hum_ratio: f32,
    pub rumble_ratio: f32,
    pub hiss_ratio: f32,
    pub duration_secs: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeechReport {
    pub active_rms_db: f32,
    pub p10_quiet_db: f32,
    pub p95_loud_db: f32,
    pub snr_db: f32,
    pub boominess_ratio: f32,
    pub spectral_tilt_db: f32,
    pub sibilance_ratio: f32,
    pub duration_secs: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibrationInsight {
    pub stage: StageId,
    pub headline: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqTastePair {
    pub option_a_label: String,
    pub option_a_gains_db: [f32; 5],
    pub option_b_label: String,
    pub option_b_gains_db: [f32; 5],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibrationResult {
    pub params: ChainParams,
    pub insights: Vec<CalibrationInsight>,
    pub eq_taste_pair: EqTastePair,
}

pub fn analyze_gain_check(_samples: &[f32]) -> GainCheckReport {
    GainCheckReport {
        rms_db: -20.0,
        peak_db: -6.0,
        status: GainStatus::Optimal,
        suggested_delta_db: 0.0,
        advice: "Stub gain check.".to_string(),
    }
}

pub fn analyze_silence(samples: &[f32]) -> SilenceReport {
    SilenceReport {
        rms_db: -55.0,
        peak_db: -48.0,
        hum_ratio: 0.0,
        rumble_ratio: 0.0,
        hiss_ratio: 0.0,
        duration_secs: samples.len() as f32 / SAMPLE_RATE as f32,
    }
}

pub fn analyze_speech(samples: &[f32], _silence: &SilenceReport) -> SpeechReport {
    SpeechReport {
        active_rms_db: -18.0,
        p10_quiet_db: -28.0,
        p95_loud_db: -6.0,
        snr_db: 37.0,
        boominess_ratio: 1.0,
        spectral_tilt_db: 0.0,
        sibilance_ratio: 0.1,
        duration_secs: samples.len() as f32 / SAMPLE_RATE as f32,
    }
}

pub fn calibrate_chain(
    baseline: &ChainParams,
    _silence: &SilenceReport,
    _speech: &SpeechReport,
) -> CalibrationResult {
    CalibrationResult {
        params: baseline.clone(),
        insights: Vec::new(),
        eq_taste_pair: EqTastePair {
            option_a_label: "Warm & Broadcast".to_string(),
            option_a_gains_db: baseline.eq_baseline_gains_db,
            option_b_label: "Crisp & Airy".to_string(),
            option_b_gains_db: baseline.eq_baseline_gains_db,
        },
    }
}

use magicmic_core::StageId;
use serde::{Deserialize, Serialize};

mod analyzer;
mod solver;

pub use analyzer::{analyze_gain_check, analyze_silence, analyze_speech, analyze_typing};
pub use solver::{calibrate_chain, calibrate_chain_with_typing};

pub const SAMPLE_RATE: u32 = 48_000;

pub const CALIBRATION_PHRASE: &str =
    "She sells crisp studio podcasts with smooth, bright voices and punchy bass, while quiet pauses stay completely clean.";

pub const TYPING_PROMPTS: [&str; 3] = [
    "Quick call check: clacking keys stay quiet while my voice cuts through.",
    "Typing fast in Discord should never trigger my mic between callouts!",
    "Mechanical switches click loudly, yet this noise gate keeps chat calm.",
];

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
pub struct TypingReport {
    pub rms_db: f32,
    pub peak_db: f32,
    pub p95_click_db: f32,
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
    pub params: magicmic_core::ChainParams,
    pub insights: Vec<CalibrationInsight>,
    pub eq_taste_pair: EqTastePair,
}

#[cfg(test)]
mod tests {
    use super::*;
    use magicmic_core::ChainParams;
    use std::f32::consts::PI;

    /// Simple deterministic LCG pseudo-random noise in [-1.0, 1.0].
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next_f32(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let bits = ((self.0 >> 32) as u32) as f32 / (u32::MAX as f32);
            bits * 2.0 - 1.0
        }
    }

    fn db_to_lin(db: f32) -> f32 {
        10.0_f32.powf(db / 20.0)
    }

    fn sine(freq_hz: f32, amp: f32, n: usize, sr: u32) -> Vec<f32> {
        (0..n)
            .map(|i| amp * (2.0 * PI * freq_hz * i as f32 / sr as f32).sin())
            .collect()
    }

    /// Generates a simple synthetic speech-like signal with alternating voiced phrases and pauses.
    fn make_speech_signal(
        duration_secs: f32,
        amp_db: f32,
        noise_db: f32,
        low_weight: f32,
        mid_weight: f32,
        high_weight: f32,
        sibilance_burst_amp: f32,
    ) -> Vec<f32> {
        let n = (duration_secs * SAMPLE_RATE as f32) as usize;
        let mut rng = Rng::new(0x1234_5678_9abc_def0);
        let base_amp = db_to_lin(amp_db);
        let noise_amp = db_to_lin(noise_db);
        let norm = (low_weight * low_weight + mid_weight * mid_weight + high_weight * high_weight)
            .sqrt()
            .max(1.0);

        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f32 / SAMPLE_RATE as f32;
            // Repeat 1.0 s cycle: 0.72 s active phrase, 0.28 s pause.
            let phase = t % 1.0;
            let mut sample = rng.next_f32() * noise_amp;

            if phase < 0.72 {
                // Modulate syllable envelope gently to create realistic dynamic range.
                let syl_env = 0.45 + 0.55 * (2.0 * PI * 3.5 * phase).sin().abs();
                let voiced = (low_weight * (2.0 * PI * 150.0 * t).sin()
                    + low_weight * 0.6 * (2.0 * PI * 210.0 * t).sin()
                    + mid_weight * (2.0 * PI * 520.0 * t).sin()
                    + mid_weight * 0.7 * (2.0 * PI * 1100.0 * t).sin()
                    + high_weight * 0.6 * (2.0 * PI * 4200.0 * t).sin()
                    + high_weight * 0.5 * (2.0 * PI * 5800.0 * t).sin())
                    / norm;
                sample += base_amp * syl_env * voiced;

                // Optional sharp sibilant burst at 6.5 kHz in the tail of each phrase.
                if sibilance_burst_amp > 0.0 && (0.52..0.64).contains(&phase) {
                    sample += base_amp * sibilance_burst_amp * (2.0 * PI * 6500.0 * t).sin();
                }
            }
            out.push(sample);
        }
        out
    }

    fn assert_params_finite(params: &ChainParams) {
        assert!(params.simple.denoise_strength.is_finite());
        assert!(params.simple.dereverb_strength.is_finite());
        assert!(params.simple.gate_sensitivity.is_finite());
        assert!(params.simple.eq_warmth.is_finite());
        assert!(params.simple.eq_clarity.is_finite());
        assert!(params.simple.eq_brightness.is_finite());
        assert!(params.simple.deess_amount.is_finite());
        assert!(params.simple.comp_evenness.is_finite());
        assert!(params.simple.output_gain_db.is_finite());

        assert!(params.advanced.hpf.cutoff_hz.is_finite());
        assert!(params.advanced.ai.denoise_strength.is_finite());
        assert!(params.advanced.ai.dereverb_strength.is_finite());
        assert!(params.advanced.gate.open_threshold_db.is_finite());
        assert!(params.advanced.gate.close_threshold_db.is_finite());
        assert!(params.advanced.gate.range_db.is_finite());
        for band in &params.advanced.eq.bands {
            assert!(band.gain_db.is_finite());
            assert!(band.freq_hz.is_finite());
            assert!(band.q.is_finite());
        }
        assert!(params.advanced.deesser.threshold_db.is_finite());
        assert!(params.advanced.deesser.max_cut_db.is_finite());
        assert!(params.advanced.compressor.threshold_db.is_finite());
        assert!(params.advanced.compressor.ratio.is_finite());
        assert!(params.advanced.compressor.makeup_gain_db.is_finite());
        assert!(params.advanced.limiter.ceiling_db.is_finite());
        assert!(params.gate_baseline_open_db.is_finite());
        assert!(params.comp_baseline_threshold_db.is_finite());
        for g in params.eq_baseline_gains_db {
            assert!(g.is_finite());
        }
    }

    fn assert_insights_complete(result: &CalibrationResult) {
        let required = [
            StageId::Hpf,
            StageId::AiEnhance,
            StageId::Gate,
            StageId::Eq,
            StageId::DeEsser,
            StageId::Compressor,
        ];
        for stage in required {
            assert!(
                result.insights.iter().any(|i| i.stage == stage && !i.headline.is_empty()),
                "missing insight for {stage:?}"
            );
        }
    }

    #[test]
    fn fixture_1_noisy_laptop_room_with_60hz_hum_and_hiss() {
        let n = 2 * SAMPLE_RATE as usize;
        let mut rng = Rng::new(42);
        let hum_amp = db_to_lin(-38.0);
        let hiss_amp = db_to_lin(-39.0);
        let silence_buf: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / SAMPLE_RATE as f32;
                hum_amp * (2.0 * PI * 60.0 * t).sin() + hiss_amp * rng.next_f32()
            })
            .collect();

        let silence = analyze_silence(&silence_buf);
        assert!(silence.hum_ratio > 0.25, "expected high hum_ratio, got {}", silence.hum_ratio);
        assert!(silence.rumble_ratio > 0.25, "expected high rumble_ratio, got {}", silence.rumble_ratio);
        assert!(silence.hiss_ratio > 0.15, "expected elevated hiss_ratio, got {}", silence.hiss_ratio);
        assert!((silence.duration_secs - 2.0).abs() < 1e-3);

        let speech_buf = make_speech_signal(3.0, -18.0, -39.0, 0.7, 1.0, 0.25, 0.0);
        let speech = analyze_speech(&speech_buf, &silence);
        assert!(speech.snr_db < 30.0, "expected low SNR in noisy room, got {}", speech.snr_db);

        let baseline = ChainParams::default();
        let result = calibrate_chain(&baseline, &silence, &speech);
        assert_params_finite(&result.params);
        assert_insights_complete(&result);

        assert!(result.params.advanced.hpf.cutoff_hz >= 110.0, "expected bumped HPF for 60 Hz hum");
        assert!(result.params.advanced.ai.denoise_strength >= 0.65, "expected strong AI denoise");
        assert!(result.params.advanced.gate.open_threshold_db >= -46.0);
        let hyst = result.params.advanced.gate.open_threshold_db
            - result.params.advanced.gate.close_threshold_db;
        assert!((4.5..=5.1).contains(&hyst), "unexpected hysteresis: {hyst}");

        // apply_simple_controls must preserve coherent non-NaN state.
        let mut reapplied = result.params.clone();
        reapplied.apply_simple_controls();
        assert_eq!(reapplied.advanced, result.params.advanced);
    }

    #[test]
    fn fixture_2_quiet_low_noise_dynamic_mic() {
        let n = 2 * SAMPLE_RATE as usize;
        let mut rng = Rng::new(7);
        let silence_buf: Vec<f32> = (0..n)
            .map(|_| db_to_lin(-68.0) * rng.next_f32())
            .collect();

        let silence = analyze_silence(&silence_buf);
        assert!(silence.rms_db < -65.0);
        assert!(silence.hum_ratio < 0.05);

        let speech_buf = make_speech_signal(3.0, -19.0, -68.0, 0.8, 1.0, 0.2, 0.0);
        let speech = analyze_speech(&speech_buf, &silence);
        assert!(speech.snr_db > 45.0, "expected high SNR, got {}", speech.snr_db);

        let baseline = ChainParams::default();
        let result = calibrate_chain(&baseline, &silence, &speech);
        assert_params_finite(&result.params);
        assert_insights_complete(&result);

        assert!(
            result.params.advanced.hpf.cutoff_hz <= baseline.advanced.hpf.cutoff_hz + 1.0,
            "clean room should keep baseline HPF"
        );
        assert!(
            result.params.advanced.ai.denoise_strength <= 0.30,
            "clean room should avoid over-processing, got {}",
            result.params.advanced.ai.denoise_strength
        );
        assert!(result.params.gate_baseline_open_db < -40.0);
        assert!(result.params.gate_baseline_open_db >= -64.0);
        assert!(result.params.gate_baseline_open_db <= speech.p10_quiet_db - 2.0);
    }

    #[test]
    fn fixture_3_boomy_proximity_effect_speech() {
        let n = SAMPLE_RATE as usize;
        let mut rng = Rng::new(99);
        let silence_buf: Vec<f32> = (0..n).map(|_| db_to_lin(-62.0) * rng.next_f32()).collect();
        let silence = analyze_silence(&silence_buf);

        // Strong 150-210 Hz energy compared to 520-1100 Hz mids.
        let boomy_buf = make_speech_signal(3.0, -16.0, -62.0, 2.2, 0.6, 0.15, 0.0);
        let balanced_buf = make_speech_signal(3.0, -16.0, -62.0, 0.5, 1.0, 0.25, 0.0);

        let boomy_speech = analyze_speech(&boomy_buf, &silence);
        let balanced_speech = analyze_speech(&balanced_buf, &silence);
        assert!(
            boomy_speech.boominess_ratio > balanced_speech.boominess_ratio * 3.0,
            "expected boomy ratio ({}) >> balanced ratio ({})",
            boomy_speech.boominess_ratio,
            balanced_speech.boominess_ratio
        );

        let baseline = ChainParams::default();
        let boomy_res = calibrate_chain(&baseline, &silence, &boomy_speech);
        let balanced_res = calibrate_chain(&baseline, &silence, &balanced_speech);
        assert_params_finite(&boomy_res.params);
        assert_insights_complete(&boomy_res);

        assert!(
            boomy_res.params.eq_baseline_gains_db[1] < balanced_res.params.eq_baseline_gains_db[1],
            "boomy voice should receive stronger 280 Hz mud cut"
        );
        // Verify contrasting A/B taste pair centered around calibrated EQ.
        let pair = &boomy_res.eq_taste_pair;
        assert_eq!(pair.option_a_label, "Option A: Warm & Broadcast");
        assert_eq!(pair.option_b_label, "Option B: Crisp & Airy");
        assert!(pair.option_a_gains_db[0] > pair.option_b_gains_db[0]);
        assert!(pair.option_b_gains_db[4] > pair.option_a_gains_db[4]);
    }

    #[test]
    fn fixture_4_sibilant_condenser_voice() {
        let n = SAMPLE_RATE as usize;
        let mut rng = Rng::new(123);
        let silence_buf: Vec<f32> = (0..n).map(|_| db_to_lin(-60.0) * rng.next_f32()).collect();
        let silence = analyze_silence(&silence_buf);

        let sibilant_buf = make_speech_signal(3.0, -17.0, -60.0, 0.5, 1.0, 0.65, 1.4);
        let soft_buf = make_speech_signal(3.0, -17.0, -60.0, 0.6, 1.0, 0.15, 0.0);

        let sibilant_speech = analyze_speech(&sibilant_buf, &silence);
        let soft_speech = analyze_speech(&soft_buf, &silence);
        assert!(
            sibilant_speech.sibilance_ratio > soft_speech.sibilance_ratio * 3.0,
            "expected sibilant ratio ({}) >> soft ratio ({})",
            sibilant_speech.sibilance_ratio,
            soft_speech.sibilance_ratio
        );
        assert!(sibilant_speech.spectral_tilt_db > soft_speech.spectral_tilt_db);

        let baseline = ChainParams::default();
        let sib_res = calibrate_chain(&baseline, &silence, &sibilant_speech);
        let soft_res = calibrate_chain(&baseline, &silence, &soft_speech);
        assert_params_finite(&sib_res.params);
        assert_insights_complete(&sib_res);

        assert!(
            sib_res.params.simple.deess_amount > soft_res.params.simple.deess_amount + 0.25,
            "sibilant condenser should get stronger de-essing"
        );
        assert!(
            sib_res.params.advanced.deesser.threshold_db
                < soft_res.params.advanced.deesser.threshold_db
        );
        assert!(
            sib_res.params.advanced.deesser.max_cut_db > soft_res.params.advanced.deesser.max_cut_db
        );
    }

    #[test]
    fn fixture_5_gain_check_clipping_optimal_and_quiet() {
        let n = SAMPLE_RATE as usize;

        // Clipping / too hot: peak >= -1.5 dBFS (0.98 linear ≈ -0.18 dBFS)
        let clip_buf = sine(440.0, 0.98, n, SAMPLE_RATE);
        let clip_rep = analyze_gain_check(&clip_buf);
        assert_eq!(clip_rep.status, GainStatus::Clipping);
        assert!(clip_rep.peak_db >= -1.5);
        assert!(clip_rep.suggested_delta_db < 0.0);
        assert!(clip_rep.peak_db + clip_rep.suggested_delta_db <= -3.0 + 1e-3);

        // Optimal (VoIP/Discord-friendly target -24 dBFS RMS)
        let opt_amp = db_to_lin(-24.0) * 2.0_f32.sqrt();
        let opt_buf = sine(440.0, opt_amp, n, SAMPLE_RATE);
        let opt_rep = analyze_gain_check(&opt_buf);
        assert_eq!(opt_rep.status, GainStatus::Optimal);
        assert!((-25.0..=-23.0).contains(&opt_rep.rms_db));
        assert!(opt_rep.peak_db < -1.5);
        assert!(opt_rep.suggested_delta_db.abs() < 1.0);

        // A comfortable -30 dBFS call level is also Optimal now.
        let comfy_amp = db_to_lin(-30.0) * 2.0_f32.sqrt();
        let comfy_buf = sine(440.0, comfy_amp, n, SAMPLE_RATE);
        let comfy_rep = analyze_gain_check(&comfy_buf);
        assert_eq!(comfy_rep.status, GainStatus::Optimal);

        // Too quiet: RMS around -42 dBFS
        let quiet_amp = db_to_lin(-42.0) * 2.0_f32.sqrt();
        let quiet_buf = sine(440.0, quiet_amp, n, SAMPLE_RATE);
        let quiet_rep = analyze_gain_check(&quiet_buf);
        assert_eq!(quiet_rep.status, GainStatus::TooQuiet);
        assert!(quiet_rep.rms_db < -36.0);
        assert!(quiet_rep.suggested_delta_db > 10.0);
        assert!(quiet_rep.peak_db + quiet_rep.suggested_delta_db <= -3.0 + 1e-3);
    }

    #[test]
    fn fixture_6_empty_silent_short_and_nonfinite_safety() {
        let empty: [f32; 0] = [];
        let g = analyze_gain_check(&empty);
        assert_eq!(g.status, GainStatus::TooQuiet);
        assert!(g.rms_db.is_finite() && g.peak_db.is_finite() && g.suggested_delta_db.is_finite());

        let s = analyze_silence(&empty);
        assert!(s.rms_db.is_finite() && s.peak_db.is_finite());
        assert_eq!(s.hum_ratio, 0.0);
        assert_eq!(s.rumble_ratio, 0.0);
        assert_eq!(s.hiss_ratio, 0.0);
        assert_eq!(s.duration_secs, 0.0);

        let sp = analyze_speech(&empty, &s);
        assert!(sp.active_rms_db.is_finite());
        assert!(sp.p10_quiet_db.is_finite());
        assert!(sp.p95_loud_db.is_finite());
        assert!(sp.snr_db.is_finite());
        assert!(sp.boominess_ratio.is_finite());
        assert!(sp.spectral_tilt_db.is_finite());
        assert!(sp.sibilance_ratio.is_finite());

        let baseline = ChainParams::default();
        let res = calibrate_chain(&baseline, &s, &sp);
        assert_params_finite(&res.params);
        assert_insights_complete(&res);

        // Short silent buffer + NaN/Inf buffer
        let zeros = vec![0.0_f32; 256];
        let gs = analyze_gain_check(&zeros);
        assert_eq!(gs.status, GainStatus::TooQuiet);
        assert_eq!(gs.suggested_delta_db, 0.0);

        let ss = analyze_silence(&zeros);
        assert!(ss.rms_db.is_finite() && ss.hum_ratio == 0.0);

        let mut dirty = vec![0.0_f32; 1024];
        dirty[10] = f32::NAN;
        dirty[20] = f32::INFINITY;
        dirty[30] = f32::NEG_INFINITY;
        let gd = analyze_gain_check(&dirty);
        assert!(gd.rms_db.is_finite() && gd.peak_db.is_finite() && gd.suggested_delta_db.is_finite());
        let sd = analyze_silence(&dirty);
        assert!(sd.rms_db.is_finite() && sd.hum_ratio.is_finite());
        let spd = analyze_speech(&dirty, &sd);
        assert!(spd.active_rms_db.is_finite() && spd.spectral_tilt_db.is_finite());
    }

    #[test]
    fn compressor_ratio_scales_with_dynamic_range_and_respects_limiter_ceiling() {
        let baseline = ChainParams::default();
        let silence = SilenceReport {
            rms_db: -60.0,
            peak_db: -52.0,
            hum_ratio: 0.01,
            rumble_ratio: 0.02,
            hiss_ratio: 0.05,
            duration_secs: 2.0,
        };
        let dynamic_speech = SpeechReport {
            active_rms_db: -20.0,
            p10_quiet_db: -34.0,
            p95_loud_db: -7.0,
            snr_db: 40.0,
            boominess_ratio: 0.9,
            spectral_tilt_db: -14.0,
            sibilance_ratio: 0.15,
            duration_secs: 4.0,
        };
        let even_speech = SpeechReport {
            active_rms_db: -20.0,
            p10_quiet_db: -24.0,
            p95_loud_db: -15.0,
            snr_db: 40.0,
            boominess_ratio: 0.9,
            spectral_tilt_db: -14.0,
            sibilance_ratio: 0.15,
            duration_secs: 4.0,
        };

        let dyn_res = calibrate_chain(&baseline, &silence, &dynamic_speech);
        let even_res = calibrate_chain(&baseline, &silence, &even_speech);

        assert!(
            dyn_res.params.advanced.compressor.ratio > even_res.params.advanced.compressor.ratio + 1.0
        );
        assert!((dyn_res.params.comp_baseline_threshold_db - (-23.0)).abs() < 1e-4);
        assert!((dyn_res.params.advanced.limiter.ceiling_db - (-1.0)).abs() < 1e-4);

        // Estimated post-comp p95 peak + makeup must not exceed -1.0 dBFS ceiling.
        let eff_t = dyn_res.params.advanced.compressor.threshold_db;
        let eff_r = dyn_res.params.advanced.compressor.ratio;
        let est_peak_gr = (dynamic_speech.p95_loud_db - eff_t).max(0.0) * (1.0 - 1.0 / eff_r);
        let est_out_peak = dynamic_speech.p95_loud_db
            - est_peak_gr
            + dyn_res.params.advanced.compressor.makeup_gain_db;
        assert!(
            est_out_peak <= -1.0 + 1e-2,
            "estimated output peak {est_out_peak:.2} dBFS exceeds -1.0 ceiling"
        );
    }

    #[test]
    fn typing_test_raises_gate_above_key_clicks_safely() {
        let silence = SilenceReport {
            rms_db: -60.0,
            peak_db: -54.0,
            hum_ratio: 0.01,
            rumble_ratio: 0.01,
            hiss_ratio: 0.02,
            duration_secs: 4.0,
        };
        let speech = SpeechReport {
            active_rms_db: -22.0,
            p10_quiet_db: -30.0,
            p95_loud_db: -10.0,
            snr_db: 38.0,
            boominess_ratio: 0.9,
            spectral_tilt_db: -14.0,
            sibilance_ratio: 0.15,
            duration_secs: 5.0,
        };

        // Synthesize 2 seconds of -60 dB floor with periodic -40 dBFS mechanical clicks.
        let n = 2 * SAMPLE_RATE as usize;
        let mut typing_buf = vec![db_to_lin(-60.0); n];
        for start in (0..n).step_by(4800) {
            for k in 0..480 {
                if start + k < n {
                    typing_buf[start + k] = db_to_lin(-40.0) * (2.0 * PI * 1800.0 * k as f32 / SAMPLE_RATE as f32).sin();
                }
            }
        }
        let typing = analyze_typing(&typing_buf, &silence);
        assert!(typing.p95_click_db > -44.0 && typing.p95_click_db < -36.0);

        let baseline = ChainParams::default();
        let no_typing = calibrate_chain(&baseline, &silence, &speech);
        let with_typing = calibrate_chain_with_typing(&baseline, &silence, Some(&typing), &speech);
        assert_params_finite(&with_typing.params);
        assert!(
            with_typing.params.gate_baseline_open_db > no_typing.params.gate_baseline_open_db + 3.0,
            "typing gate ({}) should sit higher than silence-only gate ({})",
            with_typing.params.gate_baseline_open_db,
            no_typing.params.gate_baseline_open_db
        );
        assert!(with_typing.params.gate_baseline_open_db <= speech.p10_quiet_db - 2.0);
        assert!(analyze_typing(&[], &silence).duration_secs == 0.0);
    }
}

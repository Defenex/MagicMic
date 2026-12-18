use crate::{CalibrationInsight, CalibrationResult, EqTastePair, SilenceReport, SpeechReport};
use magicmic_core::{ChainParams, StageId};

#[inline]
fn sanitize(x: f32, fallback: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        fallback
    }
}

/// Computes a balanced, ready-to-audition `ChainParams` starting from `baseline`
/// using the measured ambient silence floor and spoken voice profile.
pub fn calibrate_chain(
    baseline: &ChainParams,
    silence: &SilenceReport,
    speech: &SpeechReport,
) -> CalibrationResult {
    let mut params = baseline.clone();
    let mut insights = Vec::with_capacity(6);

    // Sanitize all analyzer inputs defensively.
    let noise_floor_db = sanitize(silence.rms_db, -60.0).clamp(-120.0, 0.0);
    let hum_ratio = sanitize(silence.hum_ratio, 0.0).clamp(0.0, 1.0);
    let rumble_ratio = sanitize(silence.rumble_ratio, 0.0).clamp(0.0, 1.0);
    let hiss_ratio = sanitize(silence.hiss_ratio, 0.0).clamp(0.0, 1.0);

    let active_rms_db = sanitize(speech.active_rms_db, -18.0).clamp(-80.0, 0.0);
    let p10_quiet_db = sanitize(speech.p10_quiet_db, active_rms_db - 10.0).clamp(-90.0, active_rms_db);
    let p95_loud_db = sanitize(speech.p95_loud_db, active_rms_db + 8.0).clamp(active_rms_db, 12.0);
    let snr_db = sanitize(speech.snr_db, (active_rms_db - noise_floor_db).max(0.0)).clamp(0.0, 120.0);
    let boominess = sanitize(speech.boominess_ratio, 0.9).clamp(0.0, 100.0);
    let tilt_db = sanitize(speech.spectral_tilt_db, -14.0).clamp(-60.0, 60.0);
    let sibilance = sanitize(speech.sibilance_ratio, 0.15).clamp(0.0, 10.0);

    // Ensure calibrated simple controls drive advanced stages cleanly.
    params.overrides.ai = false;
    params.overrides.gate = false;
    params.overrides.eq = false;
    params.overrides.deesser = false;
    params.overrides.compressor = false;

    // 1. High-Pass Filter (HPF)
    let base_cutoff = sanitize(baseline.advanced.hpf.cutoff_hz, 80.0).clamp(50.0, 130.0);
    let mut hpf_cutoff = base_cutoff;
    let mut hpf_order = if baseline.advanced.hpf.order == 4 { 4 } else { 2 };

    if hum_ratio >= 0.30 {
        hpf_cutoff = hpf_cutoff.max(120.0);
        hpf_order = 4;
    } else if hum_ratio >= 0.15 {
        hpf_cutoff = hpf_cutoff.max(110.0);
        hpf_order = 4;
    }

    if rumble_ratio >= 0.40 {
        hpf_cutoff = hpf_cutoff.max(115.0);
    } else if rumble_ratio >= 0.25 {
        let bump = ((rumble_ratio - 0.25) / 0.15).clamp(0.0, 1.0) * 25.0;
        hpf_cutoff = hpf_cutoff.max((base_cutoff + bump).min(115.0));
    }

    hpf_cutoff = hpf_cutoff.clamp(60.0, 120.0);
    params.advanced.hpf.enabled = true;
    params.advanced.hpf.cutoff_hz = hpf_cutoff;
    params.advanced.hpf.order = hpf_order;

    let hpf_headline = if hum_ratio >= 0.15 {
        format!("Cut mains hum at {hpf_cutoff:.0} Hz")
    } else if hpf_cutoff > base_cutoff + 5.0 {
        format!("Raised rumble filter to {hpf_cutoff:.0} Hz")
    } else {
        format!("Clean low-end filter at {hpf_cutoff:.0} Hz")
    };
    let hpf_detail = if hum_ratio >= 0.15 {
        format!(
            "Detected {:.0}% low-frequency AC hum energy. Steep 24 dB/oct roll-off removes hum without thinning vocal warmth.",
            hum_ratio * 100.0
        )
    } else if hpf_cutoff > base_cutoff + 5.0 {
        format!(
            "Detected {:.0}% sub-100 Hz rumble. Raised the high-pass cutoff to clear desk thumps and air-conditioning noise.",
            rumble_ratio * 100.0
        )
    } else {
        "Room rumble is already well controlled; keeping the natural vocal high-pass cutoff."
            .to_string()
    };
    insights.push(CalibrationInsight {
        stage: StageId::Hpf,
        headline: hpf_headline,
        detail: hpf_detail,
    });

    // 2. AI Denoise & Dereverb
    let snr_factor = ((50.0 - snr_db) / 38.0).clamp(0.0, 1.0);
    // Weight spectral hiss/hum boosts by noise floor audibility so ultra-quiet thermal
    // preamp floors (e.g. -68 dBFS) are never over-processed despite broadband ratios.
    let noise_audibility = ((noise_floor_db + 64.0) / 24.0).clamp(0.0, 1.0);
    let hiss_boost = ((hiss_ratio - 0.18) * 0.6).clamp(0.0, 0.25) * noise_audibility;
    let hum_boost = ((hum_ratio - 0.15) * 0.35).clamp(0.0, 0.15) * noise_audibility;
    let denoise_strength = (0.15 + snr_factor * 0.65 + hiss_boost + hum_boost).clamp(0.12, 0.95);
    let dereverb_strength = (0.12 + snr_factor * 0.28).clamp(0.10, 0.50);

    params.advanced.ai.enabled = true;
    params.simple.denoise_strength = denoise_strength;
    params.simple.dereverb_strength = dereverb_strength;

    let ai_headline = if snr_db >= 44.0 && hiss_ratio < 0.20 {
        "Light AI cleanup for a quiet room".to_string()
    } else if denoise_strength >= 0.72 {
        "Strong AI noise reduction engaged".to_string()
    } else {
        "Balanced AI denoise & echo trim".to_string()
    };
    let ai_detail = format!(
        "Measured {snr_db:.0} dB SNR (hiss {:.0}%). Set denoise to {:.0}% and dereverb to {:.0}% to keep speech natural.",
        hiss_ratio * 100.0,
        denoise_strength * 100.0,
        dereverb_strength * 100.0
    );
    insights.push(CalibrationInsight {
        stage: StageId::AiEnhance,
        headline: ai_headline,
        detail: ai_detail,
    });

    // 3. Noise Gate (hysteresis of 5.0 dB via ChainParams::apply_simple_controls with neutral 0.5 sensitivity)
    let est_post_denoise_floor_db = noise_floor_db - denoise_strength * 8.0;
    let floor_margin_db = est_post_denoise_floor_db + 7.0;
    let quiet_speech_limit_db = p10_quiet_db - 2.0;

    let gate_open_db = if floor_margin_db < quiet_speech_limit_db {
        floor_margin_db + (quiet_speech_limit_db - floor_margin_db) * 0.35
    } else {
        quiet_speech_limit_db
    }
    .clamp(-64.0, -24.0);

    params.advanced.gate.enabled = true;
    params.gate_baseline_open_db = gate_open_db;
    params.simple.gate_sensitivity = 0.5;
    let gate_close_db = (gate_open_db - 5.0).max(-75.0);

    insights.push(CalibrationInsight {
        stage: StageId::Gate,
        headline: format!("Gate set at {gate_open_db:.1} dB"),
        detail: format!(
            "Opens at {gate_open_db:.1} dB and closes at {gate_close_db:.1} dB (5 dB hysteresis) — comfortably above the post-denoise floor and below soft syllables ({p10_quiet_db:.1} dBFS)."
        ),
    });

    // 4. 5-Band Voice EQ (centered around eq_baseline_gains_db with simple offsets zeroed)
    let mut eq = baseline.eq_baseline_gains_db;
    for g in &mut eq {
        *g = sanitize(*g, 0.0);
    }

    let mut mud_cut_applied = 0.0_f32;
    if boominess > 1.2 {
        mud_cut_applied = ((boominess - 1.2) * 2.2).clamp(0.0, 4.5);
        eq[1] -= mud_cut_applied;
        if boominess > 1.8 {
            eq[0] -= ((boominess - 1.8) * 1.2).clamp(0.0, 2.5);
        }
    }

    // Balanced conversational broadcast speech sits around -14 dB (3–8 kHz vs 200–1000 Hz).
    let tilt_err = -14.0 - tilt_db;
    let presence_adj = (tilt_err * 0.16).clamp(-2.5, 3.0);
    let air_adj = (tilt_err * 0.20).clamp(-3.0, 3.5);
    eq[3] += presence_adj;
    eq[4] += air_adj;

    eq[0] = eq[0].clamp(-6.0, 6.0);
    eq[1] = eq[1].clamp(-7.5, 3.0);
    eq[2] = eq[2].clamp(-4.0, 4.0);
    eq[3] = eq[3].clamp(-6.0, 6.0);
    eq[4] = eq[4].clamp(-6.0, 6.0);

    params.advanced.eq.enabled = true;
    params.eq_baseline_gains_db = eq;
    params.simple.eq_warmth = 0.0;
    params.simple.eq_clarity = 0.0;
    params.simple.eq_brightness = 0.0;

    let eq_taste_pair = EqTastePair {
        option_a_label: "Option A: Warm & Broadcast".to_string(),
        option_a_gains_db: [
            (eq[0] + 2.0).clamp(-9.0, 9.0),
            (eq[1] + 0.3).clamp(-9.0, 6.0),
            (eq[2] + 0.5).clamp(-6.0, 6.0),
            (eq[3] - 1.0).clamp(-9.0, 9.0),
            (eq[4] - 1.5).clamp(-9.0, 9.0),
        ],
        option_b_label: "Option B: Crisp & Airy".to_string(),
        option_b_gains_db: [
            (eq[0] - 1.2).clamp(-9.0, 9.0),
            (eq[1] - 1.0).clamp(-9.0, 6.0),
            (eq[2] - 0.3).clamp(-6.0, 6.0),
            (eq[3] + 1.8).clamp(-9.0, 9.0),
            (eq[4] + 2.5).clamp(-9.0, 9.0),
        ],
    };

    let eq_headline = if mud_cut_applied >= 1.5 {
        format!("Tamed low-mid mud ({:.1} dB at 280 Hz)", -mud_cut_applied)
    } else if presence_adj >= 1.0 {
        "Added gentle presence & air".to_string()
    } else if presence_adj <= -1.0 {
        "Smoothed bright top end".to_string()
    } else {
        "Polished balanced voice tone".to_string()
    };
    let eq_detail = format!(
        "Low-mid boominess ratio {:.2}, spectral tilt {tilt_db:+.1} dB. Balanced 280 Hz mud ({:+.1} dB), 3.5 kHz presence ({:+.1} dB), and 10 kHz air ({:+.1} dB).",
        boominess, eq[1], eq[3], eq[4]
    );
    insights.push(CalibrationInsight {
        stage: StageId::Eq,
        headline: eq_headline,
        detail: eq_detail,
    });

    // 5. De-Esser
    let sib_severity = ((sibilance - 0.12) / 0.55).clamp(0.0, 1.0);
    let level_nudge = ((-18.0 - active_rms_db) * 0.015).clamp(-0.10, 0.15);
    let deess_amount = (0.18 + sib_severity * 0.68 + level_nudge).clamp(0.12, 0.92);
    params.advanced.deesser.enabled = true;
    params.simple.deess_amount = deess_amount;

    let deess_thresh_db = (-12.0 - deess_amount * 22.0).clamp(-40.0, -6.0);
    let deess_max_cut_db = (2.0 + deess_amount * 10.0).clamp(0.0, 14.0);
    let deess_headline = if sibilance >= 0.45 {
        "Active de-essing for crisp 'S' sounds".to_string()
    } else if sibilance >= 0.22 {
        "Gentle sibilance smoothing".to_string()
    } else {
        "Light protective de-esser".to_string()
    };
    let deess_detail = format!(
        "90th-percentile 5–8 kHz sibilance ratio {sibilance:.2}. Threshold at {deess_thresh_db:.1} dB with up to {deess_max_cut_db:.1} dB dynamic cut."
    );
    insights.push(CalibrationInsight {
        stage: StageId::DeEsser,
        headline: deess_headline,
        detail: deess_detail,
    });

    // 6. Compressor & Limiter
    let dynamic_range_db = (p95_loud_db - p10_quiet_db).clamp(0.0, 60.0);
    let comp_baseline_threshold_db = (active_rms_db - 3.0).clamp(-34.0, -8.0);
    let target_ratio = (2.0 + (dynamic_range_db - 10.0) * 0.16).clamp(1.8, 5.0);
    let comp_evenness = ((target_ratio - 1.5) / 4.5).clamp(0.12, 0.85);

    params.advanced.limiter.enabled = true;
    params.advanced.limiter.ceiling_db = -1.0;

    let eff_thresh_db = (comp_baseline_threshold_db + (0.5 - comp_evenness) * 8.0).clamp(-36.0, -6.0);
    let eff_ratio = (1.5 + comp_evenness * 4.5).clamp(1.2, 8.0);
    let rms_overshoot = (active_rms_db - eff_thresh_db).max(0.0);
    let est_rms_gr_db = rms_overshoot * (1.0 - 1.0 / eff_ratio);
    let est_post_comp_rms_db = active_rms_db - est_rms_gr_db;

    let peak_overshoot = (p95_loud_db - eff_thresh_db).max(0.0);
    let est_peak_gr_db = peak_overshoot * (1.0 - 1.0 / eff_ratio);
    let est_post_comp_peak_db = p95_loud_db - est_peak_gr_db;

    // Target -16 dBFS active RMS while keeping 95th-percentile peaks under the -1.0 dBFS limiter ceiling.
    let makeup_for_target = -16.0 - est_post_comp_rms_db;
    let max_safe_makeup = -1.0 - est_post_comp_peak_db;
    let desired_makeup_db = makeup_for_target.min(max_safe_makeup).clamp(-6.0, 14.0);
    let output_gain_db = (desired_makeup_db - comp_evenness * 5.0).clamp(-12.0, 12.0);

    params.advanced.compressor.enabled = true;
    params.comp_baseline_threshold_db = comp_baseline_threshold_db;
    params.simple.comp_evenness = comp_evenness;
    params.simple.output_gain_db = output_gain_db;

    // Apply simple controls so every advanced parameter matches the calibrated baselines coherently.
    params.apply_simple_controls();

    insights.push(CalibrationInsight {
        stage: StageId::Compressor,
        headline: format!(
            "Even broadcast level ({:.1}:1 compression)",
            params.advanced.compressor.ratio
        ),
        detail: format!(
            "Dynamic range {dynamic_range_db:.1} dB. Threshold {:.1} dB with {:+.1} dB auto makeup targeting -16 dBFS RMS safely below the -1.0 dBFS limiter.",
            params.advanced.compressor.threshold_db,
            params.advanced.compressor.makeup_gain_db
        ),
    });

    CalibrationResult {
        params,
        insights,
        eq_taste_pair,
    }
}

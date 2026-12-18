use crate::{
    CalibrationInsight, CalibrationResult, EqTastePair, SilenceReport, SpeechReport, TypingReport,
};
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
    calibrate_chain_with_typing(baseline, silence, None, speech)
}

/// Same as `calibrate_chain`, optionally factoring in a measured keyboard-typing capture
/// so the noise gate and AI denoiser keep keystroke clicks out between sentences.
pub fn calibrate_chain_with_typing(
    baseline: &ChainParams,
    silence: &SilenceReport,
    typing: Option<&TypingReport>,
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

    let hpf_slope = if hpf_order == 4 { 24 } else { 12 };
    let hpf_headline = format!("High-Pass set to {hpf_cutoff:.0} Hz ({hpf_slope} dB/oct)");
    let hpf_detail = if hum_ratio >= 0.15 {
        format!(
            "Measured {:.0}% AC hum and {:.0}% sub-100 Hz rumble during room silence — applied steep roll-off to remove hum without thinning your voice.",
            hum_ratio * 100.0,
            rumble_ratio * 100.0
        )
    } else if hpf_cutoff > base_cutoff + 5.0 {
        format!(
            "Measured {:.0}% sub-100 Hz rumble in room silence — raised cutoff from {base_cutoff:.0} Hz to clear desk thumps and AC rumble.",
            rumble_ratio * 100.0
        )
    } else {
        format!(
            "Measured only {:.0}% sub-100 Hz rumble and {:.0}% AC hum — kept the {base_cutoff:.0} Hz mic baseline cutoff.",
            rumble_ratio * 100.0,
            hum_ratio * 100.0
        )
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
    let mut denoise_strength = (0.15 + snr_factor * 0.65 + hiss_boost + hum_boost).clamp(0.12, 0.95);
    let dereverb_strength = (0.12 + snr_factor * 0.28).clamp(0.10, 0.50);

    // 3. Noise Gate (hysteresis of 5.0 dB via ChainParams::apply_simple_controls with neutral 0.5 sensitivity)
    let est_post_denoise_floor_db = noise_floor_db - denoise_strength * 8.0;
    let floor_margin_db = est_post_denoise_floor_db + 7.0;
    let quiet_speech_limit_db = p10_quiet_db - 2.0;

    let mut gate_open_db = if floor_margin_db < quiet_speech_limit_db {
        floor_margin_db + (quiet_speech_limit_db - floor_margin_db) * 0.35
    } else {
        quiet_speech_limit_db
    }
    .clamp(-64.0, -24.0);

    let mut typing_overlap_boost = false;
    let mut typing_note = String::new();
    if let Some(t) = typing {
        let click_db = sanitize(t.p95_click_db, -120.0);
        if t.duration_secs >= 0.3 && click_db > noise_floor_db + 3.0 {
            let typing_clear_db = click_db + 2.5;
            if typing_clear_db > quiet_speech_limit_db {
                // Keystrokes nearly overlap quiet speech: lift gate right up to the safe
                // speech limit and boost AI denoise to suppress transient clicks.
                gate_open_db = quiet_speech_limit_db.clamp(-64.0, -22.0);
                denoise_strength = (denoise_strength + 0.12).clamp(0.12, 0.95);
                typing_overlap_boost = true;
                typing_note = format!(
                    " and keyboard clicks {click_db:.1} dB (close to soft speech — boosted AI denoise +12%)"
                );
            } else {
                gate_open_db = gate_open_db.max(typing_clear_db).clamp(-64.0, -22.0);
                typing_note = format!(" and keyboard clicks {click_db:.1} dB");
            }
        }
    }

    params.advanced.ai.enabled = true;
    params.simple.denoise_strength = denoise_strength;
    params.simple.dereverb_strength = dereverb_strength;

    let ai_headline = format!(
        "AI Denoise set to {:.0}% · Room Echo {:.0}%",
        denoise_strength * 100.0,
        dereverb_strength * 100.0
    );
    let ai_detail = if typing_overlap_boost {
        format!(
            "Measured room floor {noise_floor_db:.1} dB, {snr_db:.0} dB SNR (hiss {:.0}%). Bumped denoise to help reject loud keystroke clicks near soft speech.",
            hiss_ratio * 100.0
        )
    } else {
        format!(
            "Measured room floor {noise_floor_db:.1} dB and {snr_db:.0} dB SNR (hiss {:.0}%) to balance noise removal with natural voice tone.",
            hiss_ratio * 100.0
        )
    };
    insights.push(CalibrationInsight {
        stage: StageId::AiEnhance,
        headline: ai_headline,
        detail: ai_detail,
    });

    params.advanced.gate.enabled = true;
    params.gate_baseline_open_db = gate_open_db;
    params.simple.gate_sensitivity = 0.5;
    let gate_close_db = (gate_open_db - 5.0).max(-75.0);

    insights.push(CalibrationInsight {
        stage: StageId::Gate,
        headline: format!("Gate set to {gate_open_db:.1} dB open / {gate_close_db:.1} dB close"),
        detail: format!(
            "Measured room floor {noise_floor_db:.1} dB{typing_note}, quietest speech {p10_quiet_db:.1} dB (5 dB hysteresis keeps soft word tails smooth)."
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

    let eq_headline = format!(
        "EQ set: Mud {:+.1} dB · Presence {:+.1} dB · Air {:+.1} dB",
        eq[1], eq[3], eq[4]
    );
    let eq_detail = format!(
        "Measured boominess ratio {boominess:.2} and spectral tilt {tilt_db:+.1} dB from your speech sample (mud cut {:.1} dB applied).",
        mud_cut_applied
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
    let deess_headline = format!(
        "De-Esser set to {:.0}% (threshold {deess_thresh_db:.1} dB, max -{deess_max_cut_db:.1} dB)",
        deess_amount * 100.0
    );
    let deess_detail = format!(
        "Measured 90th-percentile 5–8 kHz sibilance ratio {sibilance:.2} across your 'S' sounds."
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

    // Target -20 dBFS active RMS (comfortable Discord/call level) while keeping 95th-percentile peaks under -1.5 dBFS.
    let makeup_for_target = -20.0 - est_post_comp_rms_db;
    let max_safe_makeup = -1.5 - est_post_comp_peak_db;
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
            "Compressor set to {:.1}:1 @ {:.1} dB ({:+.1} dB makeup)",
            params.advanced.compressor.ratio,
            params.advanced.compressor.threshold_db,
            params.advanced.compressor.makeup_gain_db
        ),
        detail: format!(
            "Measured {active_rms_db:.1} dB average speech ({dynamic_range_db:.1} dB dynamic range) → targeting comfortable -20 dBFS Discord/call level below the -1.0 dB limiter."
        ),
    });

    CalibrationResult {
        params,
        insights,
        eq_taste_pair,
    }
}

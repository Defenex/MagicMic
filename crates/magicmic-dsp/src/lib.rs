pub mod ai;
pub mod audition;
pub mod biquad;
pub mod chain;
pub mod compressor;
pub mod deesser;
pub mod eq;
pub mod gate;
pub mod limiter;

pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAME_SIZE: usize = 480;

pub use ai::{
    detect_maxine_status, AecProcessor, AiAudioEnhancer, AiBackendStatus, AiError,
};
pub use audition::AuditionPlayer;
pub use chain::VoiceChain;

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;
    use std::sync::Arc;

    use magicmic_core::{
        AiBackendId, AuditionTap, ChainParams, MaxineStatus, SharedMeters, StageId,
    };

    use crate::ai::deepfilter::DeepFilterEnhancer;
    use crate::biquad::{db_to_lin, lin_to_db, peak_and_rms_db, HighPassFilter};
    use crate::compressor::Compressor;
    use crate::deesser::DeEsser;
    use crate::eq::ParametricEq;
    use crate::gate::NoiseGate;
    use crate::limiter::PeakLimiter;

    fn sine_rms_db(freq_hz: f32, amp: f32, num_frames: usize, mut process: impl FnMut(&mut [f32; FRAME_SIZE])) -> f32 {
        let mut phase = 0.0f64;
        let phase_inc = 2.0 * std::f64::consts::PI * freq_hz as f64 / SAMPLE_RATE as f64;
        let measure_frames = num_frames.min(10).max(1);
        let measure_start = num_frames - measure_frames;
        let mut sum_sq = 0.0f64;
        let mut count = 0usize;
        let mut buf = [0.0f32; FRAME_SIZE];
        for f in 0..num_frames {
            for s in buf.iter_mut() {
                *s = (phase.sin() as f32) * amp;
                phase += phase_inc;
            }
            process(&mut buf);
            if f >= measure_start {
                for &s in &buf {
                    let d = s as f64;
                    sum_sq += d * d;
                }
                count += FRAME_SIZE;
            }
        }
        lin_to_db((sum_sq / count as f64).sqrt() as f32)
    }

    #[test]
    fn hpf_attenuates_sub_bass_and_preserves_midrange() {
        let mut hpf_40 = HighPassFilter::new(SAMPLE_RATE as f32, 80.0, 2);
        let in_40_db = lin_to_db(0.5 * std::f32::consts::FRAC_1_SQRT_2);
        let out_40_db = sine_rms_db(40.0, 0.5, 40, |b| hpf_40.process_frame(b));
        let atten_40 = in_40_db - out_40_db;
        assert!(
            atten_40 > 12.0,
            "Expected >12 dB attenuation at 40 Hz for 80 Hz HPF, got {atten_40:.2} dB"
        );

        let mut hpf_1k = HighPassFilter::new(SAMPLE_RATE as f32, 80.0, 2);
        let out_1k_db = sine_rms_db(1000.0, 0.5, 20, |b| hpf_1k.process_frame(b));
        assert!(
            (out_1k_db - in_40_db).abs() < 0.2,
            "Expected ~0 dB change at 1 kHz, got {:.2} dB",
            out_1k_db - in_40_db
        );

        // 4th-order Butterworth should attenuate >23 dB at 40 Hz (one octave below 80 Hz).
        let mut hpf4 = HighPassFilter::new(SAMPLE_RATE as f32, 80.0, 4);
        let out_40_bw4 = sine_rms_db(40.0, 0.5, 40, |b| hpf4.process_frame(b));
        assert!(
            in_40_db - out_40_bw4 > 23.0,
            "Expected >23 dB attenuation for 4th-order HPF at 40 Hz, got {:.2} dB",
            in_40_db - out_40_bw4
        );
    }

    #[test]
    fn gate_hysteresis_and_floor_attenuation() {
        let mut params = ChainParams::default().advanced.gate;
        params.open_threshold_db = -30.0;
        params.close_threshold_db = -38.0;
        params.attack_ms = 1.0;
        params.hold_ms = 0.0;
        params.release_ms = 10.0;
        params.range_db = -24.0;

        let mut gate = NoiseGate::new(SAMPLE_RATE as f32, params);

        // Quiet signal below open threshold stays closed and attenuated near floor.
        let quiet_amp = db_to_lin(-45.0);
        let out_quiet_db = sine_rms_db(400.0, quiet_amp, 30, |b| gate.process_frame(b));
        assert!(!gate.is_open(), "Gate should remain closed at -45 dBFS");
        assert!(gate.attenuation_db() <= -23.0, "Expected floor attenuation, got {}", gate.attenuation_db());
        assert!(out_quiet_db < -65.0, "Expected attenuated quiet output, got {out_quiet_db:.2}");

        // Loud signal opens gate cleanly.
        let loud_amp = db_to_lin(-20.0);
        let _ = sine_rms_db(400.0, loud_amp, 15, |b| gate.process_frame(b));
        assert!(gate.is_open(), "Gate should open at -20 dBFS");
        assert!(gate.attenuation_db() > -1.0);

        // Signal inside hysteresis band (-34 dBFS) MUST keep gate open.
        let mid_amp = db_to_lin(-34.0);
        let _ = sine_rms_db(400.0, mid_amp, 15, |b| gate.process_frame(b));
        assert!(gate.is_open(), "Gate hysteresis should keep gate open at -34 dBFS");

        // Signal below close threshold (-45 dBFS) closes gate and attenuates.
        let _ = sine_rms_db(400.0, quiet_amp, 40, |b| gate.process_frame(b));
        assert!(!gate.is_open(), "Gate should close below -38 dBFS");
        assert!(gate.attenuation_db() <= -22.0);
    }

    #[test]
    fn eq_matches_analytical_magnitude_response() {
        let mut eq_params = ChainParams::default().advanced.eq;
        eq_params.bands[0].gain_db = 4.0; // LowShelf 120 Hz
        eq_params.bands[1].gain_db = -3.5; // Peaking 280 Hz
        eq_params.bands[2].gain_db = 0.0;
        eq_params.bands[3].gain_db = 3.0; // Peaking 3500 Hz
        eq_params.bands[4].gain_db = -2.5; // HighShelf 10000 Hz

        for &freq in &[60.0f32, 280.0, 1000.0, 3500.0, 12_000.0] {
            let mut eq = ParametricEq::new(SAMPLE_RATE as f32, eq_params.clone());
            let expected_db = eq.magnitude_db(freq);
            let in_amp = 0.25f32;
            let in_db = lin_to_db(in_amp * std::f32::consts::FRAC_1_SQRT_2);
            let out_db = sine_rms_db(freq, in_amp, 60, |b| eq.process_frame(b));
            let measured_db = out_db - in_db;
            assert!(
                (measured_db - expected_db).abs() < 0.35,
                "EQ mismatch at {freq} Hz: measured {measured_db:.2} dB vs analytical {expected_db:.2} dB"
            );
        }

        // Verify A/B override changes analytical magnitude immediately.
        let mut eq = ParametricEq::new(SAMPLE_RATE as f32, eq_params);
        let base_mag = eq.magnitude_db(3500.0);
        eq.set_override_gains(Some([0.0, 0.0, 0.0, -6.0, 0.0]));
        assert!(eq.magnitude_db(3500.0) < base_mag - 5.0);
    }

    #[test]
    fn deesser_selectively_tames_sibilance_over_speech_fundamental() {
        let mut params = ChainParams::default().advanced.deesser;
        params.center_hz = 6500.0;
        params.q = 2.5;
        params.threshold_db = -24.0;
        params.max_cut_db = 10.0;
        params.attack_ms = 1.0;
        params.release_ms = 30.0;

        let amp = db_to_lin(-10.0);
        let in_db = lin_to_db(amp * std::f32::consts::FRAC_1_SQRT_2);

        // 400 Hz speech tone should pass largely untouched.
        let mut de_400 = DeEsser::new(SAMPLE_RATE as f32, params.clone());
        let out_400_db = sine_rms_db(400.0, amp, 30, |b| de_400.process_frame(b));
        assert!(
            (out_400_db - in_db).abs() < 0.5,
            "De-esser should not attenuate 400 Hz tone, delta = {:.2} dB",
            out_400_db - in_db
        );
        assert!(de_400.gr_db() > -0.2);

        // 6.5 kHz sibilant tone should be strongly attenuated.
        let mut de_sib = DeEsser::new(SAMPLE_RATE as f32, params);
        let out_sib_db = sine_rms_db(6500.0, amp, 30, |b| de_sib.process_frame(b));
        let reduction = in_db - out_sib_db;
        assert!(
            reduction > 4.0,
            "De-esser should strongly tame 6.5 kHz sibilance, got {reduction:.2} dB"
        );
        assert!(de_sib.gr_db() < -4.0);
    }

    #[test]
    fn compressor_steady_state_ratio_accuracy() {
        let mut params = ChainParams::default().advanced.compressor;
        params.threshold_db = -20.0;
        params.ratio = 4.0;
        params.knee_db = 0.0; // hard knee for exact analytical check
        params.attack_ms = 2.0;
        params.release_ms = 60.0;
        params.makeup_gain_db = 0.0;

        let mut comp = Compressor::new(SAMPLE_RATE as f32, params);
        // Feed a steady DC-level / square-wave-magnitude signal at -8 dBFS (12 dB over -20 dBFS).
        // At 4:1 ratio, steady-state GR should be -(12 * (1 - 1/4)) = -9.0 dB.
        let amp = db_to_lin(-8.0);
        let mut buf = [amp; FRAME_SIZE];
        for _ in 0..40 {
            buf.fill(amp);
            comp.process_frame(&mut buf);
        }
        let gr = comp.gr_db();
        assert!(
            (gr - (-9.0)).abs() < 0.35,
            "Expected ~-9.0 dB GR for 12 dB over threshold at 4:1, got {gr:.2} dB"
        );
    }

    #[test]
    fn limiter_enforces_strict_brickwall_ceiling() {
        let mut params = ChainParams::default().advanced.limiter;
        params.ceiling_db = -1.0;
        params.release_ms = 50.0;
        let ceiling_lin = db_to_lin(-1.0);

        let mut lim = PeakLimiter::new(SAMPLE_RATE as f32, params);
        let mut buf = [0.0f32; FRAME_SIZE];
        for (i, s) in buf.iter_mut().enumerate() {
            // Transient well above 0 dBFS (+8 dBFS ≈ 2.51).
            *s = if i == 10 || i == 11 {
                2.5
            } else if i == 12 {
                -2.8
            } else {
                (2.0 * PI * 1000.0 * i as f32 / SAMPLE_RATE as f32).sin() * 1.4
            };
        }

        lim.process_frame(&mut buf);
        for &s in &buf {
            assert!(
                s.abs() <= ceiling_lin + 1e-6,
                "Limiter exceeded ceiling: |{s}| > {ceiling_lin}"
            );
        }
    }

    #[test]
    fn voice_chain_taps_and_master_bypass() {
        let mut params = ChainParams::default();
        params.advanced.ai.enabled = false;
        params.advanced.gate.enabled = false;
        params.advanced.eq.bands[3].gain_db = 6.0;
        params.advanced.hpf.cutoff_hz = 120.0;
        params.advanced.hpf.order = 4;

        let meters = Arc::new(SharedMeters::new());
        let mut chain = VoiceChain::new(params.clone(), Some(meters.clone()));

        let mut raw = [0.0f32; FRAME_SIZE];
        for (i, s) in raw.iter_mut().enumerate() {
            *s = (2.0 * PI * 40.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.4;
        }

        let mut unf = raw;
        chain.process_frame_with_tap(&mut unf, AuditionTap::Unfiltered);
        assert_eq!(unf, raw, "Unfiltered tap must match raw input exactly");

        let mut after_hpf = raw;
        chain.process_frame_with_tap(&mut after_hpf, AuditionTap::AfterStage(StageId::Hpf));
        let (_, raw_rms) = peak_and_rms_db(&raw);
        let (_, hpf_rms) = peak_and_rms_db(&after_hpf);
        assert!(hpf_rms < raw_rms - 6.0, "AfterStage(Hpf) should attenuate 40 Hz");

        // Master bypass must output input untouched and report Bypass AI backend.
        params.master_bypass = true;
        chain.update_params(params);
        let mut bypassed = raw;
        chain.process_frame(&mut bypassed);
        assert_eq!(bypassed, raw);
        assert_eq!(chain.active_ai_backend(), AiBackendId::Bypass);
        let snap = meters.snapshot();
        assert!(snap.gate_open);
        assert_eq!(snap.compressor_gr_db, 0.0);
        assert_eq!(snap.deesser_gr_db, 0.0);
    }

    #[test]
    fn audition_player_crossfades_click_free_across_tap_switches() {
        let mut params = ChainParams::default();
        params.advanced.ai.enabled = false;
        params.advanced.gate.enabled = false;
        params.advanced.compressor.makeup_gain_db = 8.0;
        params.advanced.limiter.ceiling_db = -1.0;

        let mut player = AuditionPlayer::new(params);
        let speech: Vec<f32> = (0..(FRAME_SIZE * 10))
            .map(|i| (2.0 * PI * 300.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.15)
            .collect();
        player.set_buffer(Arc::new(speech));
        player.set_playing(true);
        player.set_looping(true);

        let mut frame1 = [0.0f32; FRAME_SIZE];
        let mut frame2 = [0.0f32; FRAME_SIZE];
        player.set_tap(AuditionTap::Unfiltered);
        player.next_frame(&mut frame1);

        // Switch tap to heavily processed output; equal-power crossfade must prevent step clicks.
        player.set_tap(AuditionTap::AfterStage(StageId::Limiter));
        player.next_frame(&mut frame2);

        let boundary_jump = (frame2[0] - frame1[FRAME_SIZE - 1]).abs();
        assert!(
            boundary_jump < 0.08,
            "Expected click-free crossfade across tap switch, got boundary jump {boundary_jump:.4}"
        );
        let mut max_step = 0.0f32;
        for w in frame2.windows(2) {
            max_step = max_step.max((w[1] - w[0]).abs());
        }
        assert!(
            max_step < 0.15,
            "Unexpected discontinuity inside crossfade frame: max_step={max_step:.4}"
        );
        assert!(player.progress() > 0.0 && player.progress() <= 1.0);
    }

    #[test]
    fn maxine_missing_dll_reports_status_gracefully() {
        let status = detect_maxine_status();
        match status {
            MaxineStatus::UnsupportedOrNotFound { reason } => {
                assert!(!reason.is_empty());
            }
            MaxineStatus::RedistributableMissingOnRtx => {}
            MaxineStatus::Available { dll_path } => {
                assert!(!dll_path.is_empty());
            }
            MaxineStatus::LoadFailed { dll_path, error } => {
                assert!(!dll_path.is_empty());
                assert!(!error.is_empty());
            }
        }
    }

    #[test]
    fn deepfilter_processes_frame_with_finite_bounded_output() {
        let mut df = DeepFilterEnhancer::new_blocking()
            .expect("DeepFilterNet3 embedded model should load cleanly");
        df.configure(0.8, 0.2).unwrap();

        let mut frame = [0.0f32; FRAME_SIZE];
        for (i, s) in frame.iter_mut().enumerate() {
            let tone = (2.0 * PI * 440.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.25;
            let hiss = ((i as f32 * 12.9898).sin() * 43758.545).fract() * 0.05;
            *s = tone + hiss;
        }

        // Run a few frames to fill DeepFilterNet3's 3-frame lookahead buffer.
        for _ in 0..5 {
            let mut out = frame;
            df.process_frame(&mut out);
            for &s in &out {
                assert!(s.is_finite(), "DeepFilterNet3 emitted non-finite sample: {s}");
                assert!(s.abs() <= 4.0, "DeepFilterNet3 emitted unbounded sample: {s}");
            }
        }
        assert!(
            df.latency_samples() > 0,
            "DeepFilterNet3 must report its delay for tap alignment"
        );

        // Verify native STFT attenuation-limit control at 50% strength produces no delayed echo
        // (zero secondary pulse ~1440 samples after a short burst).
        let mut df_echo = DeepFilterEnhancer::new_blocking().unwrap();
        df_echo.configure(0.5, 0.0).unwrap();
        let mut burst = frame;
        df_echo.process_frame(&mut burst);
        let mut max_late_tail = 0.0_f32;
        for frame_idx in 1..12 {
            let mut z = [0.0_f32; FRAME_SIZE];
            df_echo.process_frame(&mut z);
            if frame_idx >= 6 {
                for &s in &z {
                    max_late_tail = max_late_tail.max(s.abs());
                }
            }
        }
        assert!(
            max_late_tail < 0.02,
            "Unexpected delayed echo tail after burst: {max_late_tail:.4}"
        );
    }
}

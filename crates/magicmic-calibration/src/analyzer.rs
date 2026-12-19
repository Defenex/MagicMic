use crate::{GainCheckReport, GainStatus, SilenceReport, SpeechReport, TypingReport, SAMPLE_RATE};
use rustfft::num_complex::Complex;
use rustfft::FftPlanner;
use std::f32::consts::PI;

const FRAME_SIZE: usize = 480; // 10 ms at 48 kHz
const GAIN_WINDOW_SIZE: usize = 2400; // 50 ms at 48 kHz
const SILENCE_FFT_SIZE: usize = 4096; // ~11.7 Hz/bin at 48 kHz
const SPEECH_FFT_SIZE: usize = 2048; // ~23.4 Hz/bin at 48 kHz (42.7 ms window)
const MIN_DB: f32 = -120.0;
const EPS_AMP: f32 = 1e-6;
const EPS_PWR: f64 = 1e-12;

#[inline]
fn sanitize(x: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        0.0
    }
}

#[inline]
fn linear_to_db(amp: f32) -> f32 {
    let a = sanitize(amp).max(EPS_AMP);
    (20.0 * a.log10()).max(MIN_DB)
}

#[inline]
fn power_to_db(pwr: f64) -> f32 {
    let p = if pwr.is_finite() {
        pwr.max(EPS_PWR)
    } else {
        EPS_PWR
    };
    ((10.0 * p.log10()) as f32).max(MIN_DB)
}

fn compute_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = sanitize(s) as f64;
            v * v
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

fn compute_peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .map(|&s| sanitize(s).abs())
        .fold(0.0_f32, f32::max)
}

fn hann_window(len: usize) -> Vec<f32> {
    if len == 0 {
        return Vec::new();
    }
    if len == 1 {
        return vec![1.0];
    }
    (0..len)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / len as f32).cos()))
        .collect()
}

fn band_energy(spectrum_pwr: &[f64], bin_hz: f64, lo_hz: f64, hi_hz: f64) -> f64 {
    if spectrum_pwr.len() <= 1 || bin_hz <= 0.0 {
        return 0.0;
    }
    let nyquist_bin = spectrum_pwr.len() - 1;
    let start = (lo_hz / bin_hz).ceil().max(1.0) as usize;
    let end = ((hi_hz / bin_hz).floor() as usize).min(nyquist_bin);
    if start > end || start > nyquist_bin {
        return 0.0;
    }
    spectrum_pwr[start..=end].iter().sum()
}

fn percentile_sorted(sorted: &[f32], q: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let pos = q.clamp(0.0, 1.0) * (sorted.len() - 1) as f32;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        let frac = pos - lo as f32;
        sorted[lo] + (sorted[hi] - sorted[lo]) * frac
    }
}

/// Computes single-sided power spectrum (`fft_size / 2 + 1` bins) from a slice of samples,
/// applying a Hann window of `window.len()` and zero-padding to `fft_size` if shorter.
fn compute_power_spectrum(
    samples: &[f32],
    window: &[f32],
    fft: &std::sync::Arc<dyn rustfft::Fft<f32>>,
    fft_buf: &mut [Complex<f32>],
    out_pwr: &mut [f64],
) {
    let fft_size = fft_buf.len();
    let copy_len = samples.len().min(window.len()).min(fft_size);
    for i in 0..copy_len {
        fft_buf[i] = Complex::new(sanitize(samples[i]) * window[i], 0.0);
    }
    for slot in &mut fft_buf[copy_len..fft_size] {
        *slot = Complex::new(0.0, 0.0);
    }
    fft.process(fft_buf);

    let bins = fft_size / 2 + 1;
    for (k, out) in out_pwr.iter_mut().take(bins).enumerate() {
        let c = fft_buf[k];
        let mut p = (c.re as f64) * (c.re as f64) + (c.im as f64) * (c.im as f64);
        // Double non-DC, non-Nyquist bins to conserve single-sided power.
        if k > 0 && k < fft_size / 2 {
            p *= 2.0;
        }
        *out = if p.is_finite() { p } else { 0.0 };
    }
}

/// Analyzes a short speaking test take to guide hardware/OS input gain staging.
pub fn analyze_gain_check(samples: &[f32]) -> GainCheckReport {
    if samples.is_empty() {
        return GainCheckReport {
            rms_db: MIN_DB,
            peak_db: MIN_DB,
            status: GainStatus::TooQuiet,
            suggested_delta_db: 0.0,
            advice: "No audio captured. Check that your microphone is connected and unmuted."
                .to_string(),
        };
    }

    let peak = compute_peak(samples);
    let peak_db = linear_to_db(peak);

    // Sliding-window RMS (50 ms window, 10 ms hop) so brief pauses don't pull down speech level.
    let mut window_powers: Vec<f64> = Vec::new();
    let mut window_dbs: Vec<f32> = Vec::new();

    if samples.len() >= GAIN_WINDOW_SIZE {
        let mut start = 0;
        while start + GAIN_WINDOW_SIZE <= samples.len() {
            let win = &samples[start..start + GAIN_WINDOW_SIZE];
            let mean_sq: f64 = win
                .iter()
                .map(|&s| {
                    let v = sanitize(s) as f64;
                    v * v
                })
                .sum::<f64>()
                / GAIN_WINDOW_SIZE as f64;
            window_powers.push(mean_sq);
            window_dbs.push(power_to_db(mean_sq));
            start += FRAME_SIZE;
        }
    } else {
        let mean_sq: f64 = samples
            .iter()
            .map(|&s| {
                let v = sanitize(s) as f64;
                v * v
            })
            .sum::<f64>()
            / samples.len() as f64;
        window_powers.push(mean_sq);
        window_dbs.push(power_to_db(mean_sq));
    }

    let max_win_db = window_dbs.iter().copied().fold(MIN_DB, f32::max);
    if max_win_db <= -90.0 {
        let overall_rms_db = linear_to_db(compute_rms(samples));
        return GainCheckReport {
            rms_db: overall_rms_db,
            peak_db,
            status: GainStatus::TooQuiet,
            suggested_delta_db: 0.0,
            advice:
                "Signal is virtually silent. Speak closer to the microphone or check input mute."
                    .to_string(),
        };
    }

    let active_cutoff_db = (max_win_db - 18.0).max(-65.0);
    let mut active_sum = 0.0_f64;
    let mut active_count = 0_usize;
    for (&pwr, &db) in window_powers.iter().zip(window_dbs.iter()) {
        if db >= active_cutoff_db {
            active_sum += pwr;
            active_count += 1;
        }
    }
    let rms_db = if active_count > 0 {
        power_to_db(active_sum / active_count as f64)
    } else {
        linear_to_db(compute_rms(samples))
    };

    // Tuned for everyday Discord / game VoIP / call levels rather than hot studio stems.
    let target_rms_db = -24.0;
    let peak_safe_ceiling_db = -3.0;
    let raw_delta = (target_rms_db - rms_db).min(peak_safe_ceiling_db - peak_db);

    let (status, suggested_delta_db, advice) = if peak_db >= -1.5 || rms_db > -14.0 {
        let delta = raw_delta.clamp(-30.0, 0.0);
        let msg = if peak_db >= -1.5 {
            format!(
                "Peaks hit {peak_db:.1} dBFS (near clipping). Lower mic gain by {:.1} dB for clean headroom.",
                -delta
            )
        } else {
            format!(
                "Input is hotter than typical VoIP/call levels ({rms_db:.1} dBFS RMS). Lower gain by {:.1} dB toward -24 dBFS.",
                -delta
            )
        };
        (GainStatus::Clipping, delta, msg)
    } else if rms_db < -36.0 {
        let delta = raw_delta.clamp(-24.0, 36.0);
        let msg = if delta > 0.5 {
            format!(
                "Input is quite quiet ({rms_db:.1} dBFS RMS). Raise mic gain by ~{delta:.1} dB toward -24 dBFS."
            )
        } else {
            format!(
                "Average level is quiet ({rms_db:.1} dBFS RMS) while peaks hit {peak_db:.1} dBFS. Speak closer or trim gain by {:.1} dB.",
                (-delta).max(0.0)
            )
        };
        (GainStatus::TooQuiet, delta, msg)
    } else {
        let delta = if raw_delta.abs() < 3.0 && peak_db <= peak_safe_ceiling_db {
            0.0
        } else {
            raw_delta.clamp(-12.0, 12.0)
        };
        let msg = if delta.abs() < 0.5 {
            format!(
                "Great Discord / call level ({rms_db:.1} dBFS RMS, peak {peak_db:.1} dBFS). Clean headroom with no clipping!"
            )
        } else if delta > 0.0 {
            format!(
                "Good level ({rms_db:.1} dBFS RMS, peak {peak_db:.1} dBFS). Optional +{delta:.1} dB if friends say you sound quiet."
            )
        } else {
            format!(
                "Good level ({rms_db:.1} dBFS RMS, peak {peak_db:.1} dBFS). Optional {:.1} dB trim for extra laugh/shout headroom.",
                -delta
            )
        };
        (GainStatus::Optimal, delta, msg)
    };

    GainCheckReport {
        rms_db,
        peak_db,
        status,
        suggested_delta_db,
        advice,
    }
}

/// Analyzes a short keyboard-typing capture (no speech) to measure keystroke click peaks
/// so the noise gate can sit cleanly above mechanical/membrane typing noise.
pub fn analyze_typing(samples: &[f32], silence: &SilenceReport) -> TypingReport {
    let duration_secs = samples.len() as f32 / SAMPLE_RATE as f32;
    if samples.is_empty() {
        return TypingReport {
            rms_db: MIN_DB,
            peak_db: MIN_DB,
            p95_click_db: MIN_DB,
            duration_secs: 0.0,
        };
    }

    let rms_db = linear_to_db(compute_rms(samples));
    let peak_db = linear_to_db(compute_peak(samples));
    let floor_thresh_db = sanitize(silence.rms_db) + 3.0;

    let mut all_frame_peaks = Vec::new();
    let mut click_frame_peaks = Vec::new();
    for chunk in samples.as_chunks::<FRAME_SIZE>().0 {
        let p_db = linear_to_db(compute_peak(chunk));
        all_frame_peaks.push(p_db);
        if p_db > floor_thresh_db {
            click_frame_peaks.push(p_db);
        }
    }

    let target = if !click_frame_peaks.is_empty() {
        &mut click_frame_peaks
    } else if !all_frame_peaks.is_empty() {
        &mut all_frame_peaks
    } else {
        return TypingReport {
            rms_db,
            peak_db,
            p95_click_db: peak_db,
            duration_secs,
        };
    };

    target.sort_by(|a, b| a.total_cmp(b));
    let p95_click_db = percentile_sorted(target, 0.95);

    TypingReport {
        rms_db,
        peak_db,
        p95_click_db,
        duration_secs,
    }
}

/// Analyzes an ambient room-silence recording for noise floor, AC hum, rumble, and hiss.
pub fn analyze_silence(samples: &[f32]) -> SilenceReport {
    let duration_secs = samples.len() as f32 / SAMPLE_RATE as f32;
    if samples.is_empty() {
        return SilenceReport {
            rms_db: MIN_DB,
            peak_db: MIN_DB,
            hum_ratio: 0.0,
            rumble_ratio: 0.0,
            hiss_ratio: 0.0,
            duration_secs: 0.0,
        };
    }

    let rms = compute_rms(samples);
    let peak = compute_peak(samples);
    let rms_db = linear_to_db(rms);
    let peak_db = linear_to_db(peak);

    if rms <= EPS_AMP || samples.len() < 16 {
        return SilenceReport {
            rms_db,
            peak_db,
            hum_ratio: 0.0,
            rumble_ratio: 0.0,
            hiss_ratio: 0.0,
            duration_secs,
        };
    }

    let fft_size = SILENCE_FFT_SIZE;
    let bins = fft_size / 2 + 1;
    let win_len = samples.len().min(fft_size);
    let window = hann_window(win_len);
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(fft_size);

    let mut fft_buf = vec![Complex::new(0.0_f32, 0.0_f32); fft_size];
    let mut frame_pwr = vec![0.0_f64; bins];
    let mut avg_pwr = vec![0.0_f64; bins];
    let mut frame_count = 0_usize;

    if samples.len() >= fft_size {
        let hop = fft_size / 2;
        let mut start = 0;
        while start + fft_size <= samples.len() {
            compute_power_spectrum(
                &samples[start..start + fft_size],
                &window,
                &fft,
                &mut fft_buf,
                &mut frame_pwr,
            );
            for (acc, &p) in avg_pwr.iter_mut().zip(frame_pwr.iter()) {
                *acc += p;
            }
            frame_count += 1;
            start += hop;
        }
    } else {
        compute_power_spectrum(samples, &window, &fft, &mut fft_buf, &mut avg_pwr);
        frame_count = 1;
    }

    if frame_count > 1 {
        let inv = 1.0 / frame_count as f64;
        for acc in &mut avg_pwr {
            *acc *= inv;
        }
    }

    let bin_hz = SAMPLE_RATE as f64 / fft_size as f64;
    let total_energy: f64 = avg_pwr[1..].iter().sum();

    if total_energy <= EPS_PWR || !total_energy.is_finite() {
        return SilenceReport {
            rms_db,
            peak_db,
            hum_ratio: 0.0,
            rumble_ratio: 0.0,
            hiss_ratio: 0.0,
            duration_secs,
        };
    }

    // Narrow 50/60 Hz AC mains fundamentals plus their 100/120 Hz second harmonics.
    let hum_energy = band_energy(&avg_pwr, bin_hz, 45.0, 65.0)
        + band_energy(&avg_pwr, bin_hz, 100.0, 125.0);
    let rumble_energy = band_energy(&avg_pwr, bin_hz, 10.0, 100.0);
    let hiss_energy = band_energy(&avg_pwr, bin_hz, 4000.0, SAMPLE_RATE as f64 * 0.5);

    SilenceReport {
        rms_db,
        peak_db,
        hum_ratio: ((hum_energy / total_energy) as f32).clamp(0.0, 1.0),
        rumble_ratio: ((rumble_energy / total_energy) as f32).clamp(0.0, 1.0),
        hiss_ratio: ((hiss_energy / total_energy) as f32).clamp(0.0, 1.0),
        duration_secs,
    }
}

/// Analyzes a spoken calibration recording relative to the captured silence floor.
pub fn analyze_speech(samples: &[f32], silence: &SilenceReport) -> SpeechReport {
    let duration_secs = samples.len() as f32 / SAMPLE_RATE as f32;
    if samples.len() < 16 {
        return SpeechReport {
            active_rms_db: MIN_DB,
            p10_quiet_db: MIN_DB,
            p95_loud_db: MIN_DB,
            snr_db: 0.0,
            boominess_ratio: 0.0,
            spectral_tilt_db: 0.0,
            sibilance_ratio: 0.0,
            duration_secs,
        };
    }

    let noise_floor_db = if silence.rms_db.is_finite() {
        silence.rms_db.max(MIN_DB)
    } else {
        -60.0
    };

    // Frame-based energy tracking using 10 ms (480-sample) frames.
    let mut frame_powers: Vec<f64> = Vec::new();
    let mut frame_dbs: Vec<f32> = Vec::new();

    if samples.len() >= FRAME_SIZE {
        for chunk in samples.as_chunks::<FRAME_SIZE>().0 {
            let pwr: f64 = chunk
                .iter()
                .map(|&s| {
                    let v = sanitize(s) as f64;
                    v * v
                })
                .sum::<f64>()
                / FRAME_SIZE as f64;
            frame_powers.push(pwr);
            frame_dbs.push(power_to_db(pwr));
        }
    } else {
        let pwr: f64 = samples
            .iter()
            .map(|&s| {
                let v = sanitize(s) as f64;
                v * v
            })
            .sum::<f64>()
            / samples.len() as f64;
        frame_powers.push(pwr);
        frame_dbs.push(power_to_db(pwr));
    }

    let max_frame_db = frame_dbs.iter().copied().fold(MIN_DB, f32::max);
    if max_frame_db <= -90.0 {
        return SpeechReport {
            active_rms_db: MIN_DB,
            p10_quiet_db: MIN_DB,
            p95_loud_db: MIN_DB,
            snr_db: 0.0,
            boominess_ratio: 0.0,
            spectral_tilt_db: 0.0,
            sibilance_ratio: 0.0,
            duration_secs,
        };
    }

    let noise_based_thresh = noise_floor_db + 8.0;
    let peak_based_thresh = max_frame_db - 28.0;
    let vad_thresh_db = noise_based_thresh
        .max(peak_based_thresh)
        .min(max_frame_db - 3.0);

    let mut active_mask: Vec<bool> = frame_dbs
        .iter()
        .map(|&db| db >= vad_thresh_db && db > -80.0)
        .collect();

    if !active_mask.iter().any(|&a| a) {
        // Fallback: keep the loudest frames if everything sits barely above the floor.
        let mut sorted = frame_dbs.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let fallback_thresh = percentile_sorted(&sorted, 0.80);
        for (flag, &db) in active_mask.iter_mut().zip(frame_dbs.iter()) {
            *flag = db >= fallback_thresh && db > -85.0;
        }
    }

    let mut active_powers_sum = 0.0_f64;
    let mut active_dbs: Vec<f32> = Vec::new();
    for ((&pwr, &db), &active) in frame_powers
        .iter()
        .zip(frame_dbs.iter())
        .zip(active_mask.iter())
    {
        if active {
            active_powers_sum += pwr;
            active_dbs.push(db);
        }
    }

    if active_dbs.is_empty() {
        return SpeechReport {
            active_rms_db: MIN_DB,
            p10_quiet_db: MIN_DB,
            p95_loud_db: MIN_DB,
            snr_db: 0.0,
            boominess_ratio: 0.0,
            spectral_tilt_db: 0.0,
            sibilance_ratio: 0.0,
            duration_secs,
        };
    }

    let active_rms_db = power_to_db(active_powers_sum / active_dbs.len() as f64);
    active_dbs.sort_by(|a, b| a.total_cmp(b));
    let p10_quiet_db = percentile_sorted(&active_dbs, 0.10);
    let p95_loud_db = percentile_sorted(&active_dbs, 0.95);
    let snr_db = (active_rms_db - noise_floor_db).clamp(0.0, 120.0);

    // Spectral analysis across active frames using a 2048-point Hann-windowed FFT.
    let fft_size = SPEECH_FFT_SIZE;
    let bins = fft_size / 2 + 1;
    let bin_hz = SAMPLE_RATE as f64 / fft_size as f64;
    let win_len = samples.len().min(fft_size);
    let window = hann_window(win_len);
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(fft_size);

    let mut fft_buf = vec![Complex::new(0.0_f32, 0.0_f32); fft_size];
    let mut frame_pwr = vec![0.0_f64; bins];
    let mut avg_pwr = vec![0.0_f64; bins];
    let mut sibilance_samples: Vec<f32> = Vec::with_capacity(active_dbs.len());
    let mut spec_frames = 0_usize;

    if samples.len() >= fft_size {
        for (idx, &active) in active_mask.iter().enumerate() {
            if !active {
                continue;
            }
            let center = idx * FRAME_SIZE + FRAME_SIZE / 2;
            let start = center
                .saturating_sub(fft_size / 2)
                .min(samples.len() - fft_size);
            compute_power_spectrum(
                &samples[start..start + fft_size],
                &window,
                &fft,
                &mut fft_buf,
                &mut frame_pwr,
            );

            let total_e: f64 = frame_pwr[1..].iter().sum();
            if total_e <= EPS_PWR || !total_e.is_finite() {
                continue;
            }

            for (acc, &p) in avg_pwr.iter_mut().zip(frame_pwr.iter()) {
                *acc += p;
            }
            spec_frames += 1;

            let sib_e = band_energy(&frame_pwr, bin_hz, 5000.0, 8000.0);
            let body_e = band_energy(&frame_pwr, bin_hz, 300.0, 3000.0);
            // Floor denominator softly to total frame energy so pure voiceless /s/ bursts stay bounded.
            let denom = body_e.max(total_e * 0.05).max(EPS_PWR);
            sibilance_samples.push(((sib_e / denom) as f32).clamp(0.0, 10.0));
        }
    } else {
        compute_power_spectrum(samples, &window, &fft, &mut fft_buf, &mut avg_pwr);
        spec_frames = 1;
        let total_e: f64 = avg_pwr[1..].iter().sum();
        if total_e > EPS_PWR && total_e.is_finite() {
            let sib_e = band_energy(&avg_pwr, bin_hz, 5000.0, 8000.0);
            let body_e = band_energy(&avg_pwr, bin_hz, 300.0, 3000.0);
            let denom = body_e.max(total_e * 0.05).max(EPS_PWR);
            sibilance_samples.push(((sib_e / denom) as f32).clamp(0.0, 10.0));
        }
    }

    if spec_frames == 0 {
        return SpeechReport {
            active_rms_db,
            p10_quiet_db,
            p95_loud_db,
            snr_db,
            boominess_ratio: 0.0,
            spectral_tilt_db: 0.0,
            sibilance_ratio: 0.0,
            duration_secs,
        };
    }

    let inv = 1.0 / spec_frames as f64;
    for acc in &mut avg_pwr {
        *acc *= inv;
    }

    let boom_e = band_energy(&avg_pwr, bin_hz, 100.0, 250.0);
    let mid_e = band_energy(&avg_pwr, bin_hz, 300.0, 2000.0);
    let boominess_ratio = if mid_e > EPS_PWR {
        ((boom_e / mid_e) as f32).clamp(0.0, 100.0)
    } else if boom_e > EPS_PWR {
        100.0
    } else {
        0.0
    };

    let hi_e = band_energy(&avg_pwr, bin_hz, 3000.0, 8000.0);
    let lo_mid_e = band_energy(&avg_pwr, bin_hz, 200.0, 1000.0);
    let spectral_tilt_db = (10.0 * (hi_e.max(EPS_PWR) / lo_mid_e.max(EPS_PWR)).log10()) as f32;
    let spectral_tilt_db = spectral_tilt_db.clamp(-60.0, 60.0);

    sibilance_samples.sort_by(|a, b| a.total_cmp(b));
    let sibilance_ratio = percentile_sorted(&sibilance_samples, 0.90);

    SpeechReport {
        active_rms_db,
        p10_quiet_db,
        p95_loud_db,
        snr_db,
        boominess_ratio,
        spectral_tilt_db,
        sibilance_ratio,
        duration_secs,
    }
}

pub mod devices;
pub mod engine;
pub mod resample;
pub mod sink;

use arc_swap::ArcSwap;
use crossbeam_channel::Sender;
use magicmic_core::{AiBackendId, AuditionTap, ChainParams, MaxineStatus, SharedMeters};
use std::sync::Arc;
use thiserror::Error;

pub use devices::{discover_devices, is_virtual_cable_name};
pub use sink::WasapiRenderSink;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("audio device unavailable: {0}")]
    DeviceUnavailable(String),
    #[error("audio backend error: {0}")]
    Backend(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub is_virtual_cable: bool,
    pub suggested_mic_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DeviceDiscoveryReport {
    pub inputs: Vec<AudioDeviceInfo>,
    pub outputs: Vec<AudioDeviceInfo>,
    pub detected_virtual_cable_id: Option<String>,
}

/// Zero-cost abstraction over the virtual microphone destination.
/// v1 uses `WasapiRenderSink` (VB-Cable); future versions can plug in a custom kernel driver.
pub trait AudioOutputSink: Send {
    fn sample_rate(&self) -> u32;
    fn write_mono_frame(&mut self, samples: &[f32]) -> Result<(), AudioError>;
}

pub struct NullSink {
    sample_rate: u32,
}

impl NullSink {
    pub fn new(sample_rate: u32) -> Self {
        Self { sample_rate }
    }
}

impl AudioOutputSink for NullSink {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn write_mono_frame(&mut self, _samples: &[f32]) -> Result<(), AudioError> {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureMode {
    Idle,
    RecordingSilence,
    RecordingTyping,
    RecordingSpeech,
}

#[derive(Debug, Clone)]
pub enum EngineCommand {
    SetInputDevice {
        id: Option<String>,
        name: Option<String>,
    },
    SetOutputDevice(Option<String>),
    SetMonitorDevice(Option<String>),
    SetLiveMonitor(bool),
    PauseAudio { reply: Sender<()> },
    ReconnectAudio,
    SetCaptureMode(CaptureMode),
    TakeCapturedBuffer { reply: Sender<Vec<f32>> },
    SetAuditionBuffer(Option<Arc<Vec<f32>>>),
    SetAuditionPlaying(bool),
    SetAuditionTap(AuditionTap),
    SetAuditionEqAbOverride(Option<[f32; 5]>),
    Shutdown,
}

#[derive(Debug, Clone)]
pub struct EngineStatus {
    pub running: bool,
    pub input_active: bool,
    pub input_reconnecting: bool,
    pub active_input_id: Option<String>,
    pub active_input_name: Option<String>,
    pub output_active: bool,
    pub monitor_active: bool,
    pub last_error: Option<String>,
    pub active_ai_backend: AiBackendId,
    pub maxine_status: MaxineStatus,
}

impl Default for EngineStatus {
    fn default() -> Self {
        Self {
            running: false,
            input_active: false,
            input_reconnecting: false,
            active_input_id: None,
            active_input_name: None,
            output_active: false,
            monitor_active: false,
            last_error: None,
            active_ai_backend: AiBackendId::Bypass,
            maxine_status: magicmic_dsp::detect_maxine_status(),
        }
    }
}

pub struct AudioEngineHandle {
    pub commands: Sender<EngineCommand>,
    pub params: Arc<ArcSwap<ChainParams>>,
    pub meters: Arc<SharedMeters>,
    status: Arc<ArcSwap<EngineStatus>>,
}

impl AudioEngineHandle {
    pub fn status(&self) -> EngineStatus {
        self.status.load().as_ref().clone()
    }

    pub fn update_params(&self, params: ChainParams) {
        self.params.store(Arc::new(params));
    }
}

pub struct AudioEngine;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resample::{
        decode_wasapi_bytes_to_mono, encode_mono_to_wasapi_bytes, expand_mono_to_interleaved,
        mixdown_to_mono, MonoResampler,
    };
    use magicmic_core::StageId;
    use magicmic_dsp::{FRAME_SIZE, SAMPLE_RATE};
    use std::f32::consts::PI;
    use std::time::Duration;
    use wasapi::SampleType;

    fn sine_wave(freq_hz: f32, sample_rate: u32, num_samples: usize, amp: f32) -> Vec<f32> {
        (0..num_samples)
            .map(|i| amp * (2.0 * PI * freq_hz * i as f32 / sample_rate as f32).sin())
            .collect()
    }

    #[test]
    fn discover_devices_handles_zero_endpoints_without_panicking() {
        let report = discover_devices();
        // On a headless VM this will normally be empty; verify structural integrity either way.
        if let Some(vc_id) = &report.detected_virtual_cable_id {
            assert!(report
                .outputs
                .iter()
                .any(|o| o.id == *vc_id && o.is_virtual_cable));
        }
    }

    #[test]
    fn virtual_cable_name_matching() {
        assert!(is_virtual_cable_name("CABLE Input (VB-Audio Virtual Cable)"));
        assert!(is_virtual_cable_name("vb-audio point"));
        assert!(is_virtual_cable_name("VoiceMeeter Input (VB-Audio)"));
        assert!(is_virtual_cable_name("Virtual Audio Cable Line 1"));
        assert!(!is_virtual_cable_name("Speakers (Realtek(R) Audio)"));
        assert!(!is_virtual_cable_name("Shure MV7 USB Microphone"));
    }

    #[test]
    fn mono_mixdown_and_expansion_round_trip() {
        let stereo = vec![0.2, 0.6, -0.5, -0.5, 1.0, 0.0, 0.0, 0.0];
        let mut mono = Vec::new();
        mixdown_to_mono(&stereo, 2, &mut mono);
        assert_eq!(mono.len(), 4);
        assert!((mono[0] - 0.4).abs() < 1e-6);
        assert!((mono[1] - (-0.5)).abs() < 1e-6);
        assert!((mono[2] - 0.5).abs() < 1e-6);
        assert!(mono[3].abs() < 1e-6);

        let mut expanded = Vec::new();
        expand_mono_to_interleaved(&mono, 3, &mut expanded);
        assert_eq!(expanded.len(), 12);
        for (i, chunk) in expanded.as_chunks::<3>().0.iter().enumerate() {
            assert_eq!(chunk, &[mono[i], mono[i], mono[i]]);
        }
    }

    #[test]
    fn wasapi_sample_format_encode_decode_helpers() {
        let src = vec![0.0_f32, 0.5, -0.5, 0.25];
        let mut bytes = Vec::new();
        let mut decoded = Vec::new();

        for (sample_type, bits, valid, tol) in [
            (SampleType::Float, 32, 32, 1e-6),
            (SampleType::Int, 16, 16, 1e-4),
            (SampleType::Int, 24, 24, 1e-5),
            (SampleType::Int, 32, 24, 1e-5),
            (SampleType::Int, 32, 32, 1e-6),
        ] {
            encode_mono_to_wasapi_bytes(&src, 2, bits, valid, sample_type, &mut bytes).unwrap();
            decode_wasapi_bytes_to_mono(&bytes, 2, bits, sample_type, &mut decoded);
            assert_eq!(decoded.len(), src.len());
            for (a, b) in src.iter().zip(decoded.iter()) {
                assert!(
                    (a - b).abs() < tol,
                    "format {sample_type:?} {valid}/{bits}: expected {a}, got {b}"
                );
            }
        }
    }

    #[test]
    fn resampler_48k_bypass_is_exact() {
        let input = sine_wave(1000.0, 48_000, 960, 0.5);
        let mut r = MonoResampler::new(48_000, 48_000).unwrap();
        assert!(r.is_bypass());
        let mut out = Vec::new();
        r.process_append(&input, &mut out).unwrap();
        assert_eq!(out, input);
    }

    fn verify_round_trip(device_rate: u32) {
        let freq = 440.0_f32;
        let duration_secs = 0.5_f32;
        let in_len = (device_rate as f32 * duration_secs) as usize;
        let input = sine_wave(freq, device_rate, in_len, 0.5);

        let mut up = MonoResampler::new(device_rate, SAMPLE_RATE).unwrap();
        let mut down = MonoResampler::new(SAMPLE_RATE, device_rate).unwrap();

        let mut mid = Vec::new();
        let mut out = Vec::new();
        for chunk in input.chunks(256) {
            up.process_append(chunk, &mut mid).unwrap();
        }
        up.flush_append(&mut mid).unwrap();
        for chunk in mid.chunks(FRAME_SIZE) {
            down.process_append(chunk, &mut out).unwrap();
        }
        down.flush_append(&mut out).unwrap();

        // Check mid-signal length is close to input length (within chunk/delay tolerance).
        let expected = in_len as isize;
        assert!(
            (out.len() as isize - expected).abs() < (device_rate as isize / 10),
            "unexpected length for {device_rate} Hz round-trip: got {}, expected ~{expected}",
            out.len()
        );

        // Verify steady-state RMS energy is preserved and finite.
        let skip = out.len() / 5;
        let end = out.len() * 4 / 5;
        let slice = &out[skip..end];
        assert!(slice.iter().all(|s| s.is_finite()));
        let rms_in =
            (input[in_len / 5..in_len * 4 / 5].iter().map(|s| s * s).sum::<f32>()
                / (in_len * 3 / 5) as f32)
                .sqrt();
        let rms_out = (slice.iter().map(|s| s * s).sum::<f32>() / slice.len() as f32).sqrt();
        assert!(
            (rms_out - rms_in).abs() < 0.05,
            "RMS mismatch for {device_rate} Hz round-trip: in={rms_in:.4}, out={rms_out:.4}"
        );
    }

    #[test]
    fn resampler_44100_to_48000_round_trip() {
        verify_round_trip(44_100);
    }

    #[test]
    fn resampler_96000_to_48000_round_trip() {
        verify_round_trip(96_000);
    }

    #[test]
    fn null_sink_accepts_frames() {
        let mut sink = NullSink::new(SAMPLE_RATE);
        assert_eq!(sink.sample_rate(), SAMPLE_RATE);
        assert!(sink.write_mono_frame(&[0.0; FRAME_SIZE]).is_ok());
    }

    #[test]
    fn wasapi_render_sink_returns_err_for_missing_device() {
        let res = WasapiRenderSink::open(Some("nonexistent-endpoint-id-12345".to_string()));
        assert!(res.is_err());
    }

    #[test]
    fn engine_starts_and_shuts_down_gracefully_without_endpoints() {
        let handle = AudioEngine::start(
            ChainParams::default(),
            Some("missing-mic-id".to_string()),
            None,
            None,
            None,
        );
        assert!(handle.status().running);

        // Wait (up to 2s) for the capture worker to observe the missing device.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let status = loop {
            let s = handle.status();
            if s.last_error.is_some() || std::time::Instant::now() >= deadline {
                break s;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(status.running);
        assert!(!status.input_active);
        assert!(!status.output_active);
        assert!(status.last_error.is_some());

        // Exercise commands while headless.
        handle.update_params(ChainParams::default());
        handle
            .commands
            .send(EngineCommand::SetCaptureMode(CaptureMode::RecordingSilence))
            .unwrap();
        let (reply_tx, reply_rx) = crossbeam_channel::bounded(1);
        handle
            .commands
            .send(EngineCommand::TakeCapturedBuffer { reply: reply_tx })
            .unwrap();
        let buf = reply_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(buf.is_empty());

        handle
            .commands
            .send(EngineCommand::SetAuditionBuffer(Some(Arc::new(vec![
                0.0;
                FRAME_SIZE * 4
            ]))))
            .unwrap();
        handle
            .commands
            .send(EngineCommand::SetAuditionTap(AuditionTap::AfterStage(
                StageId::Eq,
            )))
            .unwrap();
        handle
            .commands
            .send(EngineCommand::SetAuditionEqAbOverride(Some([0.0; 5])))
            .unwrap();
        handle
            .commands
            .send(EngineCommand::SetAuditionPlaying(true))
            .unwrap();
        std::thread::sleep(Duration::from_millis(30));
        handle
            .commands
            .send(EngineCommand::SetAuditionPlaying(false))
            .unwrap();

        handle.commands.send(EngineCommand::Shutdown).unwrap();
        for _ in 0..200 {
            if !handle.status().running {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!handle.status().running);
    }

    #[test]
    fn engine_headless_capture_record_and_monitor_pipeline() {
        let mut params = ChainParams::default();
        params.advanced.ai.enabled = false;
        let (handle, mut cap_prod, mut out_cons, mut mon_cons, join) =
            engine::start_headless_for_test(params);

        handle
            .commands
            .send(EngineCommand::SetCaptureMode(CaptureMode::RecordingSpeech))
            .unwrap();
        handle
            .commands
            .send(EngineCommand::SetLiveMonitor(true))
            .unwrap();
        // FIFO barrier ensuring worker initialization and both commands have run.
        let (sync_tx, sync_rx) = crossbeam_channel::bounded(1);
        handle
            .commands
            .send(EngineCommand::TakeCapturedBuffer { reply: sync_tx })
            .unwrap();
        let _ = sync_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        let test_samples = sine_wave(440.0, SAMPLE_RATE, FRAME_SIZE * 3, 0.25);
        let (pushed, remaining) = cap_prod.push_partial_slice(&test_samples);
        assert_eq!(pushed.len(), test_samples.len());
        assert!(remaining.is_empty());

        // Poll until output and monitor ring buffers both receive all processed frames.
        let mut out_received = Vec::new();
        let mut mon_received = Vec::new();
        let mut scratch = vec![0.0_f32; FRAME_SIZE * 4];
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while (out_received.len() < test_samples.len() || mon_received.len() < test_samples.len())
            && std::time::Instant::now() < deadline
        {
            let (out_popped, _) = out_cons.pop_partial_slice(&mut scratch);
            if !out_popped.is_empty() {
                out_received.extend_from_slice(out_popped);
            }
            let (mon_popped, _) = mon_cons.pop_partial_slice(&mut scratch);
            if !mon_popped.is_empty() {
                mon_received.extend_from_slice(mon_popped);
            }
            if out_received.len() < test_samples.len() || mon_received.len() < test_samples.len() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert_eq!(out_received.len(), FRAME_SIZE * 3);
        assert_eq!(mon_received.len(), FRAME_SIZE * 3);

        // Recorded buffer must contain exact raw 48 kHz samples.
        let (reply_tx, reply_rx) = crossbeam_channel::bounded(1);
        handle
            .commands
            .send(EngineCommand::TakeCapturedBuffer { reply: reply_tx })
            .unwrap();
        let captured = reply_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(captured, test_samples);

        handle.commands.send(EngineCommand::Shutdown).unwrap();
        join.join().unwrap();
        assert!(!handle.status().running);
    }

    #[test]
    fn audition_loop_is_not_double_clocked_by_capture_packets() {
        let mut params = ChainParams::default();
        params.advanced.ai.enabled = false;
        let (handle, mut cap_prod, _out_cons, mut mon_cons, join) =
            engine::start_headless_for_test(params);

        // Uniquely indexed ramp buffer so we can assert exact sample order & zero drops.
        let total_samples = FRAME_SIZE * 40;
        let phrase: Vec<f32> = (0..total_samples)
            .map(|i| (i as f32) / (total_samples as f32))
            .collect();
        handle
            .commands
            .send(EngineCommand::SetAuditionBuffer(Some(Arc::new(
                phrase.clone(),
            ))))
            .unwrap();
        handle
            .commands
            .send(EngineCommand::SetAuditionTap(AuditionTap::Unfiltered))
            .unwrap();
        handle
            .commands
            .send(EngineCommand::SetAuditionPlaying(true))
            .unwrap();

        let mut received = Vec::new();
        let mut scratch = vec![0.0_f32; FRAME_SIZE * 8];

        // Wait for worker startup & first audition output before starting the clock.
        let init_deadline = std::time::Instant::now() + Duration::from_secs(2);
        while received.is_empty() {
            let (popped, _) = mon_cons.pop_partial_slice(&mut scratch);
            if !popped.is_empty() {
                received.extend_from_slice(popped);
                break;
            }
            assert!(
                std::time::Instant::now() < init_deadline,
                "timed out waiting for audition worker to emit initial frame"
            );
            std::thread::sleep(Duration::from_millis(2));
        }

        // Simulate eager WASAPI render draining monitor ring to 0 while blasting
        // capture packets well faster than 1x realtime over 150 ms.
        let mic_burst = sine_wave(220.0, SAMPLE_RATE, FRAME_SIZE * 6, 0.1);
        let mut pushed_capture_samples = 0usize;
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_millis(150) {
            let (pushed, _) = cap_prod.push_partial_slice(&mic_burst);
            pushed_capture_samples += pushed.len();
            let (popped, _) = mon_cons.pop_partial_slice(&mut scratch);
            if !popped.is_empty() {
                received.extend_from_slice(popped);
            }
            std::thread::sleep(Duration::from_millis(2));
        }

        handle
            .commands
            .send(EngineCommand::SetAuditionPlaying(false))
            .unwrap();
        let (sync_tx, sync_rx) = crossbeam_channel::bounded(1);
        handle
            .commands
            .send(EngineCommand::TakeCapturedBuffer { reply: sync_tx })
            .unwrap();
        let _ = sync_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let elapsed = start.elapsed();

        loop {
            let (tail, _) = mon_cons.pop_partial_slice(&mut scratch);
            if tail.is_empty() {
                break;
            }
            received.extend_from_slice(tail);
        }

        let emitted_frames = received.len() / FRAME_SIZE;
        let pushed_capture_frames = pushed_capture_samples / FRAME_SIZE;
        assert!(
            pushed_capture_frames >= 30,
            "expected capture bursts well above realtime (>=30 frames), pushed {pushed_capture_frames}"
        );
        assert!(
            emitted_frames >= 3,
            "expected audition loop to emit frames actively, got {emitted_frames}"
        );
        let max_realtime_frames = (elapsed.as_millis() / 10) as usize + 8;
        assert!(
            emitted_frames <= max_realtime_frames && emitted_frames < pushed_capture_frames,
            "audition loop appears double-clocked: emitted {emitted_frames} frames in {} ms (max {max_realtime_frames}, pushed {pushed_capture_frames} capture frames)",
            elapsed.as_millis()
        );
        // Verify exact sample-for-sample order after the initial 1-frame tap crossfade
        // (AuditionPlayer defaults to AfterStage(Limiter) and crossfades smoothly into Unfiltered).
        for (idx, &sample) in received.iter().enumerate().skip(FRAME_SIZE) {
            assert!(
                (sample - phrase[idx % total_samples]).abs() < 1e-6,
                "sample mismatch at {idx}: got {sample}, expected {}",
                phrase[idx % total_samples]
            );
        }

        handle.commands.send(EngineCommand::Shutdown).unwrap();
        join.join().unwrap();
    }

    fn test_device(id: &str, name: &str, is_default: bool) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: id.to_string(),
            name: name.to_string(),
            is_default,
            is_virtual_cable: false,
            suggested_mic_id: None,
        }
    }

    #[test]
    fn normalize_device_name_strips_windows_numeric_prefix() {
        assert_eq!(
            devices::normalize_device_name("2- Microphone (Elgato Wave:3)"),
            "microphone (elgato wave:3)"
        );
        assert_eq!(devices::normalize_device_name("12- Shure MV7"), "shure mv7");
        assert_eq!(
            devices::normalize_device_name("Non-Numeric- Mic"),
            "non-numeric- mic"
        );
        assert_eq!(
            devices::normalize_device_name("  Microphone (Elgato Wave:3)  "),
            "microphone (elgato wave:3)"
        );
        assert_eq!(devices::normalize_device_name("- Mic"), "- mic");
    }

    #[test]
    fn select_matching_input_prefers_exact_id_then_name_then_unique_normalized_without_hijacking() {
        // Exact ID wins even if the friendly name changed.
        let inputs = vec![
            test_device("id-1", "Renamed Mic", false),
            test_device("id-2", "Shure MV7", true),
        ];
        assert_eq!(
            devices::select_matching_input(&inputs, Some("id-1"), Some("Shure MV7"))
                .map(|d| d.id),
            Some("id-1".to_string())
        );

        // Exact case-insensitive friendly name matches across port move (new ID).
        assert_eq!(
            devices::select_matching_input(&inputs, Some("old-id"), Some("shure mv7"))
                .map(|d| d.id),
            Some("id-2".to_string())
        );

        // Unique normalized name matches when Windows adds a `"2- "` prefix.
        let prefixed = vec![
            test_device("id-new", "2- Microphone (Elgato Wave:3)", false),
            test_device("id-other", "Headset Microphone", true),
        ];
        assert_eq!(
            devices::select_matching_input(
                &prefixed,
                Some("old-id"),
                Some("Microphone (Elgato Wave:3)")
            )
            .map(|d| d.id),
            Some("id-new".to_string())
        );

        // Ambiguous normalized names return None instead of guessing.
        let ambiguous = vec![
            test_device("id-a", "2- Shure MV7", false),
            test_device("id-b", "3- Shure MV7", true),
        ];
        assert!(devices::select_matching_input(&ambiguous, Some("old-id"), Some("Shure MV7"))
            .is_none());

        // Unrelated microphone is never hijacked when a preferred device is missing.
        let unrelated = vec![test_device("id-webcam", "Webcam Mic", true)];
        assert!(
            devices::select_matching_input(&unrelated, Some("old-id"), Some("Shure MV7")).is_none()
        );

        // When no device is preferred, default wins.
        assert_eq!(
            devices::select_matching_input(&inputs, None, None).map(|d| d.id),
            Some("id-2".to_string())
        );
    }

    #[test]
    fn reconnect_backoff_doubles_and_caps_at_2000ms() {
        let mut b = Duration::from_millis(250);
        b = engine::next_reconnect_backoff(b);
        assert_eq!(b, Duration::from_millis(500));
        b = engine::next_reconnect_backoff(b);
        assert_eq!(b, Duration::from_millis(1000));
        b = engine::next_reconnect_backoff(b);
        assert_eq!(b, Duration::from_millis(2000));
        b = engine::next_reconnect_backoff(b);
        assert_eq!(b, Duration::from_millis(2000));
    }

    #[test]
    fn worker_handle_stop_and_join_wakes_sleeping_worker_quickly() {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(4);
        let join = std::thread::spawn(move || {
            while !stop_worker.load(std::sync::atomic::Ordering::Acquire) {
                let _ = wake_rx.recv_timeout(Duration::from_secs(5));
            }
        });

        let mut worker = engine::WorkerHandle::new_for_test(stop, Some(wake_tx), join);
        let start = std::time::Instant::now();
        worker.stop_and_join();
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "stop_and_join took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn drift_compensator_preserves_sine_at_unity_ratio() {
        let mut drift = resample::DriftCompensator::new();
        drift.set_ratio(1.0);
        let input = sine_wave(1000.0, SAMPLE_RATE, 4800, 0.5);
        let mut output = Vec::with_capacity(4800);
        for chunk in input.chunks(480) {
            drift.process_append(chunk, &mut output);
        }
        assert_eq!(output.len(), input.len() - 2);
        let max_err = output
            .iter()
            .zip(input.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            max_err < 1e-4,
            "unity-ratio sine error too high: {max_err}"
        );
    }

    #[test]
    fn drift_compensator_locks_onto_faster_and_slower_clocks_without_xruns() {
        let target_48k = 1440.0_f64;
        let max_buf_48k = 7200usize;
        let ticks = 6000; // 60 seconds at 10 ms/tick.
        let avail = 480usize;

        for (label, input_rate_hz) in [("faster (+500 ppm)", 48_024.0_f64), ("slower (-500 ppm)", 47_976.0_f64)] {
            let mut drift = resample::DriftCompensator::new();
            drift.seed_buffer_estimate(target_48k);

            let mut upstream = std::collections::VecDeque::<f32>::new();
            for _ in 0..(target_48k as usize) {
                upstream.push_back(0.0);
            }
            let mut staging = std::collections::VecDeque::<f32>::new();
            let mut in_acc = 0.0_f64;
            let mut chunk = Vec::with_capacity(512);
            let mut out_tmp = Vec::with_capacity(1024);
            let mut underruns = 0usize;
            let mut overflows = 0usize;
            let mut last_pre_drain_buf = 0.0_f64;

            for _ in 0..ticks {
                in_acc += input_rate_hz * 0.01;
                let produce = in_acc.floor() as usize;
                in_acc -= produce as f64;
                for _ in 0..produce {
                    upstream.push_back(0.0);
                }

                let total_buf =
                    upstream.len() as f64 + drift.pending_input_len() as f64 + staging.len() as f64;
                last_pre_drain_buf = total_buf;
                drift.update_control(total_buf, target_48k, 0.01);

                let target_staging = avail + 480;
                while staging.len() < target_staging {
                    chunk.clear();
                    for _ in 0..480 {
                        if let Some(s) = upstream.pop_front() {
                            chunk.push(s);
                        } else {
                            break;
                        }
                    }
                    if chunk.is_empty() {
                        break;
                    }
                    out_tmp.clear();
                    drift.process_append(&chunk, &mut out_tmp);
                    staging.extend(out_tmp.iter().copied());
                }

                if staging.len() < avail {
                    underruns += 1;
                    staging.clear();
                } else {
                    staging.drain(..avail);
                }
                if upstream.len() > max_buf_48k {
                    overflows += 1;
                }
            }

            assert_eq!(underruns, 0, "{label}: expected 0 underruns, got {underruns}");
            assert_eq!(overflows, 0, "{label}: expected 0 overflows, got {overflows}");
            assert!(
                (last_pre_drain_buf - target_48k).abs() < 120.0,
                "{label}: final pre-drain buffer {last_pre_drain_buf:.1} drifted from {target_48k:.1}"
            );
            if input_rate_hz > 48_000.0 {
                assert!(
                    drift.ratio() > 1.0003,
                    "{label}: expected ratio > 1.0003, got {:.6}",
                    drift.ratio()
                );
            } else {
                assert!(
                    drift.ratio() < 0.9997,
                    "{label}: expected ratio < 0.9997, got {:.6}",
                    drift.ratio()
                );
            }
        }
    }
}

use crate::devices::{resolve_capture_device, ComGuard, MmcssGuard};
use crate::resample::{decode_wasapi_bytes_to_mono, MonoResampler};
use crate::sink::{run_wasapi_render_loop, RenderWorkerCallbacks};
use crate::{
    AudioEngine, AudioEngineHandle, AudioError, AudioOutputSink, CaptureMode, EngineCommand,
    EngineStatus, NullSink,
};
use arc_swap::ArcSwap;
use crossbeam_channel::{Receiver, RecvTimeoutError};
use magicmic_core::{AiBackendId, AuditionTap, ChainParams, MaxineStatus, SharedMeters};
use magicmic_dsp::{AuditionPlayer, VoiceChain, FRAME_SIZE, SAMPLE_RATE};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};
use wasapi::{
    DeviceEnumerator, DeviceEventCallbacks, DeviceState, Direction, Role, SampleType, StreamMode,
};

/// Shared-mode WASAPI capture buffer duration (50 ms in 100 ns units).
const CAPTURE_BUFFER_HNS: i64 = 500_000;
/// Ring buffer capacity between capture/DSP/render threads (~500 ms at 48 kHz).
const AUDIO_RING_CAPACITY: usize = (SAMPLE_RATE as usize) / 2;
/// Timeout waiting on WASAPI capture events so stop/rebind stays responsive.
const CAPTURE_EVENT_WAIT_MS: u32 = 50;
/// Hard cap on in-memory capture recording buffer (60 seconds at 48 kHz).
const MAX_RECORDED_SAMPLES: usize = (SAMPLE_RATE as usize) * 60;
/// Duration of one 480-sample DSP frame at 48 kHz (10 ms).
const FRAME_DURATION: Duration = Duration::from_millis(10);
/// Initial backoff delay between microphone reconnection attempts.
const RECONNECT_INITIAL_BACKOFF: Duration = Duration::from_millis(250);
/// Maximum backoff delay between microphone reconnection attempts.
const RECONNECT_MAX_BACKOFF: Duration = Duration::from_millis(2000);
/// Settle delay after a PnP notification so Windows finishes initializing USB audio.
const USB_SETTLE_DELAY: Duration = Duration::from_millis(200);
/// Number of consecutive event wait timeouts before checking endpoint state for silent stalls.
const STALL_CHECK_TIMEOUTS: u32 = 20;
/// Number of consecutive event wait timeouts (~3s) before reopening a silently stalled capture stream.
const SILENT_FREEZE_TIMEOUTS: u32 = 60;

pub(crate) fn next_reconnect_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(RECONNECT_MAX_BACKOFF)
}

/// Thread-safe status updater mirrored into `Arc<ArcSwap<EngineStatus>>`.
#[derive(Clone)]
struct StatusReporter {
    target: Arc<ArcSwap<EngineStatus>>,
    state: Arc<Mutex<EngineStatus>>,
    input_active: Arc<AtomicBool>,
    output_active: Arc<AtomicBool>,
    monitor_active: Arc<AtomicBool>,
}

impl StatusReporter {
    fn new(target: Arc<ArcSwap<EngineStatus>>, initial: EngineStatus) -> Self {
        Self {
            target,
            state: Arc::new(Mutex::new(initial)),
            input_active: Arc::new(AtomicBool::new(false)),
            output_active: Arc::new(AtomicBool::new(false)),
            monitor_active: Arc::new(AtomicBool::new(false)),
        }
    }

    fn publish(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.input_active = self.input_active.load(Ordering::Acquire);
            guard.output_active = self.output_active.load(Ordering::Acquire);
            guard.monitor_active = self.monitor_active.load(Ordering::Acquire);
            self.target.store(Arc::new(guard.clone()));
        }
    }

    fn set_running(&self, running: bool) {
        if let Ok(mut guard) = self.state.lock() {
            guard.running = running;
            guard.input_active = self.input_active.load(Ordering::Acquire);
            guard.output_active = self.output_active.load(Ordering::Acquire);
            guard.monitor_active = self.monitor_active.load(Ordering::Acquire);
            self.target.store(Arc::new(guard.clone()));
        }
    }

    fn set_error(&self, err: Option<String>) {
        if let Ok(mut guard) = self.state.lock() {
            guard.last_error = err;
            guard.input_active = self.input_active.load(Ordering::Acquire);
            guard.output_active = self.output_active.load(Ordering::Acquire);
            guard.monitor_active = self.monitor_active.load(Ordering::Acquire);
            self.target.store(Arc::new(guard.clone()));
        }
    }

    fn set_ai_status(&self, active: AiBackendId, maxine: MaxineStatus) {
        if let Ok(mut guard) = self.state.lock() {
            guard.active_ai_backend = active;
            guard.maxine_status = maxine;
            guard.input_active = self.input_active.load(Ordering::Acquire);
            guard.output_active = self.output_active.load(Ordering::Acquire);
            guard.monitor_active = self.monitor_active.load(Ordering::Acquire);
            self.target.store(Arc::new(guard.clone()));
        }
    }

    fn set_input_connected(&self, id: String, name: String) {
        self.input_active.store(true, Ordering::Release);
        if let Ok(mut guard) = self.state.lock() {
            guard.input_active = true;
            guard.input_reconnecting = false;
            guard.active_input_id = Some(id);
            guard.active_input_name = Some(name);
            guard.last_error = None;
            guard.output_active = self.output_active.load(Ordering::Acquire);
            guard.monitor_active = self.monitor_active.load(Ordering::Acquire);
            self.target.store(Arc::new(guard.clone()));
        }
    }

    fn set_input_disconnected(&self, reconnecting: bool, err: Option<String>) {
        self.input_active.store(false, Ordering::Release);
        if let Ok(mut guard) = self.state.lock() {
            guard.input_active = false;
            guard.input_reconnecting = reconnecting;
            guard.last_error = err;
            guard.output_active = self.output_active.load(Ordering::Acquire);
            guard.monitor_active = self.monitor_active.load(Ordering::Acquire);
            self.target.store(Arc::new(guard.clone()));
        }
    }
}

pub(crate) struct WorkerHandle {
    stop: Arc<AtomicBool>,
    pub(crate) wake: Option<crossbeam_channel::Sender<()>>,
    join: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    #[cfg(test)]
    pub(crate) fn new_for_test(
        stop: Arc<AtomicBool>,
        wake: Option<crossbeam_channel::Sender<()>>,
        join: JoinHandle<()>,
    ) -> Self {
        Self {
            stop,
            wake,
            join: Some(join),
        }
    }

    pub(crate) fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(wake) = &self.wake {
            let _ = wake.try_send(());
        }
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

struct OutputRoute {
    producer: Option<rtrb::Producer<f32>>,
    expect_audio: Arc<AtomicBool>,
    null_fallback: NullSink,
    worker: Option<WorkerHandle>,
    last_overflow_log: Option<Instant>,
}

impl OutputRoute {
    fn null() -> Self {
        Self {
            producer: None,
            expect_audio: Arc::new(AtomicBool::new(false)),
            null_fallback: NullSink::new(SAMPLE_RATE),
            worker: None,
            last_overflow_log: None,
        }
    }

    fn set_expect_audio(&self, expecting: bool) {
        self.expect_audio.store(expecting, Ordering::Release);
    }

    fn write_frame(&mut self, samples: &[f32], meters: &SharedMeters) {
        if let Some(prod) = &mut self.producer {
            let (_pushed, remaining) = prod.push_partial_slice(samples);
            if !remaining.is_empty() {
                meters.increment_xruns();
                let now = Instant::now();
                let should_log = match self.last_overflow_log {
                    None => true,
                    Some(prev) => now.saturating_duration_since(prev) >= Duration::from_secs(2),
                };
                if should_log {
                    self.last_overflow_log = Some(now);
                    warn!(
                        "Output ring overflow: dropped {} of {} samples",
                        remaining.len(),
                        samples.len()
                    );
                }
            }
        } else {
            let _ = self.null_fallback.write_mono_frame(samples);
        }
    }

    fn stop(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.stop_and_join();
        }
        self.producer = None;
    }
}

fn spawn_capture_worker(
    device_id: Option<String>,
    device_name: Option<String>,
    producer: rtrb::Producer<f32>,
    capture_wake: crossbeam_channel::Sender<()>,
    meters: Arc<SharedMeters>,
    reporter: StatusReporter,
) -> WorkerHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);
    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(4);
    let wake_for_loop = wake_tx.clone();

    let join = thread::Builder::new()
        .name("magicmic-capture".to_string())
        .spawn(move || {
            run_wasapi_capture_loop(
                device_id,
                device_name,
                producer,
                capture_wake,
                meters,
                stop_clone,
                wake_for_loop,
                wake_rx,
                reporter,
            );
        })
        .ok();

    WorkerHandle {
        stop,
        wake: Some(wake_tx),
        join,
    }
}

fn spawn_render_route(
    name: &'static str,
    device_id: Option<String>,
    allow_default: bool,
    expect_audio_initial: bool,
    active_flag: Arc<AtomicBool>,
    meters: Arc<SharedMeters>,
    reporter: StatusReporter,
) -> OutputRoute {
    if device_id.is_none() && !allow_default {
        active_flag.store(false, Ordering::Release);
        reporter.publish();
        return OutputRoute::null();
    }

    let (producer, consumer) = rtrb::RingBuffer::new(AUDIO_RING_CAPACITY);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);
    let expect_audio = Arc::new(AtomicBool::new(expect_audio_initial));
    let reporter_err = reporter.clone();
    let active_clone = Arc::clone(&active_flag);

    let callbacks = RenderWorkerCallbacks {
        active: active_clone,
        stop: stop_clone,
        expect_audio: Arc::clone(&expect_audio),
        meters: Some(meters),
        on_error: Arc::new(move |msg| {
            warn!("{name} render error: {msg}");
            reporter_err.set_error(Some(msg));
        }),
    };

    let join = thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            run_wasapi_render_loop(device_id, consumer, callbacks, None);
            reporter.publish();
        })
        .ok();

    OutputRoute {
        producer: Some(producer),
        expect_audio,
        null_fallback: NullSink::new(SAMPLE_RATE),
        worker: Some(WorkerHandle {
            stop,
            wake: None,
            join,
        }),
        last_overflow_log: None,
    }
}

fn validate_capture_format(bits: u16, sample_type: SampleType) -> Result<(), AudioError> {
    match (sample_type, bits) {
        (SampleType::Float, 32)
        | (SampleType::Int, 16)
        | (SampleType::Int, 24)
        | (SampleType::Int, 32) => Ok(()),
        _ => Err(AudioError::Backend(format!(
            "unsupported WASAPI capture mix format: {sample_type:?} {bits}-bit"
        ))),
    }
}

fn sleep_interruptible(dur: Duration, stop: &AtomicBool, wake_rx: &Receiver<()>) {
    let deadline = Instant::now() + dur;
    while !stop.load(Ordering::Acquire) {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        match wake_rx.recv_timeout(remaining) {
            Ok(()) => {
                while wake_rx.try_recv().is_ok() {}
            }
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn wait_for_reconnect(backoff: &mut Duration, stop: &AtomicBool, wake_rx: &Receiver<()>) {
    if stop.load(Ordering::Acquire) {
        return;
    }
    match wake_rx.recv_timeout(*backoff) {
        Ok(()) => {
            while wake_rx.try_recv().is_ok() {}
            if !stop.load(Ordering::Acquire) {
                *backoff = RECONNECT_INITIAL_BACKOFF;
                sleep_interruptible(USB_SETTLE_DELAY, stop, wake_rx);
            }
        }
        Err(RecvTimeoutError::Timeout) => {
            *backoff = next_reconnect_backoff(*backoff);
        }
        Err(RecvTimeoutError::Disconnected) => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn run_wasapi_capture_loop(
    preferred_id: Option<String>,
    preferred_name: Option<String>,
    mut producer: rtrb::Producer<f32>,
    capture_wake: crossbeam_channel::Sender<()>,
    meters: Arc<SharedMeters>,
    stop: Arc<AtomicBool>,
    wake_tx: crossbeam_channel::Sender<()>,
    wake_rx: Receiver<()>,
    reporter: StatusReporter,
) {
    // Declare ComGuard FIRST so DeviceEventRegistration, DeviceEnumerator, and all
    // per-stream COM objects drop in reverse order before CoUninitialize.
    let _com = ComGuard::init_mta();
    let _mmcss = MmcssGuard::pro_audio();

    let enumerator = match DeviceEnumerator::new() {
        Ok(e) => e,
        Err(err) => {
            let msg = format!("WASAPI enumerator failed: {err}");
            warn!("{msg}");
            reporter.set_input_disconnected(false, Some(msg));
            return;
        }
    };

    let active_stream_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let stream_invalidated = Arc::new(AtomicBool::new(false));
    let following_default = preferred_id.is_none() && preferred_name.is_none();

    let mut callbacks = DeviceEventCallbacks::new();
    {
        let active_id = Arc::clone(&active_stream_id);
        let invalidated = Arc::clone(&stream_invalidated);
        let wake = wake_tx.clone();
        callbacks.set_device_state_callback(move |device_id, state| {
            if state != DeviceState::Active {
                let guard = active_id.lock().unwrap_or_else(|e| e.into_inner());
                if guard.as_deref() == Some(device_id.as_str()) {
                    invalidated.store(true, Ordering::Release);
                }
            }
            let _ = wake.try_send(());
        });
    }
    {
        let wake = wake_tx.clone();
        callbacks.set_device_added_callback(move |_device_id| {
            let _ = wake.try_send(());
        });
    }
    {
        let active_id = Arc::clone(&active_stream_id);
        let invalidated = Arc::clone(&stream_invalidated);
        let wake = wake_tx.clone();
        callbacks.set_device_removed_callback(move |device_id| {
            let guard = active_id.lock().unwrap_or_else(|e| e.into_inner());
            if guard.as_deref() == Some(device_id.as_str()) {
                invalidated.store(true, Ordering::Release);
            }
            let _ = wake.try_send(());
        });
    }
    {
        let active_id = Arc::clone(&active_stream_id);
        let invalidated = Arc::clone(&stream_invalidated);
        let wake = wake_tx.clone();
        callbacks.set_default_device_callback(move |direction, role, new_id| {
            if direction == Direction::Capture && role == Role::Console && following_default {
                let guard = active_id.lock().unwrap_or_else(|e| e.into_inner());
                if guard.as_deref() != new_id.as_deref() {
                    invalidated.store(true, Ordering::Release);
                    let _ = wake.try_send(());
                }
            }
        });
    }

    let _registration = match enumerator.register_notification_callback(callbacks) {
        Ok(reg) => Some(reg),
        Err(err) => {
            warn!("Failed to register WASAPI device notifications (falling back to timer polling): {err}");
            None
        }
    };

    let mut backoff = RECONNECT_INITIAL_BACKOFF;
    let mut last_resolved_id = preferred_id.clone();
    let mut last_resolved_name = preferred_name.clone();
    let mut logged_disconnect = false;

    while !stop.load(Ordering::Acquire) {
        let resolved = match resolve_capture_device(
            &enumerator,
            last_resolved_id.as_deref(),
            last_resolved_name.as_deref(),
        ) {
            Ok(dev) => dev,
            Err(err) => {
                meters.reset_levels();
                if !logged_disconnect {
                    warn!("Capture device resolution error: {err}");
                    logged_disconnect = true;
                }
                reporter.set_input_disconnected(
                    true,
                    Some("Waiting for microphone to reconnect".to_string()),
                );
                wait_for_reconnect(&mut backoff, &stop, &wake_rx);
                continue;
            }
        };

        let Some((device, resolved_id, resolved_name)) = resolved else {
            meters.reset_levels();
            if !logged_disconnect {
                warn!("Waiting for microphone to reconnect");
                logged_disconnect = true;
            }
            reporter.set_input_disconnected(
                true,
                Some("Waiting for microphone to reconnect".to_string()),
            );
            wait_for_reconnect(&mut backoff, &stop, &wake_rx);
            continue;
        };

        *active_stream_id.lock().unwrap_or_else(|e| e.into_inner()) = Some(resolved_id.clone());
        stream_invalidated.store(false, Ordering::Release);

        let stream_outcome: Result<Option<String>, AudioError> = (|| {
            let mut client = device.get_iaudioclient().map_err(|e| {
                AudioError::DeviceUnavailable(format!("activate capture client: {e}"))
            })?;
            let mix_fmt = client
                .get_mixformat()
                .map_err(|e| AudioError::Backend(format!("get capture mix format: {e}")))?;

            let sample_type = mix_fmt
                .get_subformat()
                .map_err(|e| AudioError::Backend(format!("unsupported capture subformat: {e}")))?;
            let bits = mix_fmt.get_bitspersample();
            let channels = mix_fmt.get_nchannels();
            let device_rate = mix_fmt.get_samplespersec();
            let block_align = mix_fmt.get_blockalign() as usize;
            validate_capture_format(bits, sample_type)?;

            let mode = StreamMode::EventsShared {
                autoconvert: false,
                buffer_duration_hns: CAPTURE_BUFFER_HNS,
            };
            client
                .initialize_client(&mix_fmt, Direction::Capture, mode, None)
                .map_err(|e| AudioError::DeviceUnavailable(format!("init capture client: {e}")))?;

            let event = client
                .set_get_eventhandle()
                .map_err(|e| AudioError::Backend(format!("capture event handle: {e}")))?;
            let capture_client = client
                .get_audiocaptureclient()
                .map_err(|e| AudioError::Backend(format!("get IAudioCaptureClient: {e}")))?;
            let buffer_frames = client
                .get_buffer_size()
                .map_err(|e| AudioError::Backend(format!("get capture buffer size: {e}")))?;

            let mut resampler = MonoResampler::new(device_rate, SAMPLE_RATE)?;

            client
                .start_stream()
                .map_err(|e| AudioError::Backend(format!("start capture stream: {e}")))?;

            backoff = RECONNECT_INITIAL_BACKOFF;
            logged_disconnect = false;
            if preferred_id.is_some() || preferred_name.is_some() {
                last_resolved_id = Some(resolved_id.clone());
                last_resolved_name = Some(resolved_name.clone());
            }

            info!(
                "WASAPI capture active ({resolved_name}): {} Hz, {} ch, {:?} {}-bit",
                device_rate, channels, sample_type, bits
            );
            reporter.set_input_connected(resolved_id.clone(), resolved_name.clone());

            let mut raw_buf = vec![0u8; buffer_frames as usize * block_align.max(1) * 2];
            let mut mono_buf = Vec::with_capacity(buffer_frames as usize * 2);
            let mut resampled_buf = Vec::with_capacity(FRAME_SIZE * 4);
            let mut consecutive_timeouts: u32 = 0;
            let mut last_discontinuity_log: Option<Instant> = None;
            let mut disconnect_reason: Option<String> = None;

            while !stop.load(Ordering::Acquire) {
                if stream_invalidated.load(Ordering::Acquire) {
                    disconnect_reason =
                        Some("Microphone disconnected — waiting to reconnect".to_string());
                    break;
                }

                if event.wait_for_event(CAPTURE_EVENT_WAIT_MS).is_err() {
                    if stream_invalidated.load(Ordering::Acquire) {
                        disconnect_reason =
                            Some("Microphone disconnected — waiting to reconnect".to_string());
                        break;
                    }
                    consecutive_timeouts += 1;
                    if consecutive_timeouts.is_multiple_of(STALL_CHECK_TIMEOUTS)
                        && !matches!(device.get_state(), Ok(DeviceState::Active))
                    {
                        disconnect_reason =
                            Some("Microphone disconnected — waiting to reconnect".to_string());
                        break;
                    }
                    if consecutive_timeouts >= SILENT_FREEZE_TIMEOUTS {
                        warn!(
                            "WASAPI capture stream stalled silently for ~3s ({resolved_name}) — reopening"
                        );
                        disconnect_reason =
                            Some("Microphone stream stalled — reconnecting".to_string());
                        break;
                    }
                    continue;
                }

                consecutive_timeouts = 0;
                if stop.load(Ordering::Acquire) {
                    break;
                }
                if stream_invalidated.load(Ordering::Acquire) {
                    disconnect_reason =
                        Some("Microphone disconnected — waiting to reconnect".to_string());
                    break;
                }

                let mut read_failed = false;
                loop {
                    let next_frames = match capture_client.get_next_packet_size() {
                        Ok(Some(n)) => n,
                        Ok(None) => 0,
                        Err(e) => {
                            warn!("Capture device disconnected: {e}");
                            disconnect_reason = Some(format!("capture device disconnected: {e}"));
                            read_failed = true;
                            break;
                        }
                    };
                    if next_frames == 0 {
                        break;
                    }

                    let needed_bytes = next_frames as usize * block_align;
                    if raw_buf.len() < needed_bytes {
                        raw_buf.resize(needed_bytes, 0);
                    }

                    let (frames_read, info) =
                        match capture_client.read_from_device(&mut raw_buf[..needed_bytes]) {
                            Ok(res) => res,
                            Err(e) => {
                                warn!("Capture read error: {e}");
                                disconnect_reason = Some(format!("capture read error: {e}"));
                                read_failed = true;
                                break;
                            }
                        };
                    if frames_read == 0 {
                        break;
                    }
                    if info.flags.data_discontinuity {
                        let now = Instant::now();
                        let should_log = match last_discontinuity_log {
                            None => true,
                            Some(prev) => now.saturating_duration_since(prev) >= Duration::from_secs(2),
                        };
                        if should_log {
                            last_discontinuity_log = Some(now);
                            warn!(
                                "WASAPI capture data discontinuity ({resolved_name}, frames={frames_read})"
                            );
                        }
                    }

                    let bytes_read = frames_read as usize * block_align;
                    if info.flags.silent {
                        mono_buf.clear();
                        mono_buf.resize(frames_read as usize, 0.0);
                    } else {
                        decode_wasapi_bytes_to_mono(
                            &raw_buf[..bytes_read],
                            channels as usize,
                            bits,
                            sample_type,
                            &mut mono_buf,
                        );
                    }

                    resampled_buf.clear();
                    if let Err(e) = resampler.process_append(&mono_buf, &mut resampled_buf) {
                        warn!("Capture resample error: {e}");
                        break;
                    }
                    if !resampled_buf.is_empty() {
                        let _ = producer.push_partial_slice(&resampled_buf);
                        let _ = capture_wake.try_send(());
                    }
                }

                if read_failed {
                    break;
                }
            }

            let _ = client.stop_stream();
            Ok(disconnect_reason)
        })();

        // Clear active stream ID and ensure all per-stream COM objects (including `device`)
        // are dropped before sleeping or reconnecting.
        *active_stream_id.lock().unwrap_or_else(|e| e.into_inner()) = None;
        drop(device);
        meters.reset_levels();

        if stop.load(Ordering::Acquire) {
            break;
        }

        if stream_outcome.is_ok() {
            meters.mark_disconnect();
        }

        let err_msg = match stream_outcome {
            Ok(reason) => {
                reason.unwrap_or_else(|| "Microphone disconnected — waiting to reconnect".to_string())
            }
            Err(err) => err.to_string(),
        };
        if !logged_disconnect {
            warn!("{err_msg}");
            logged_disconnect = true;
        }
        reporter.set_input_disconnected(true, Some(err_msg));
        wait_for_reconnect(&mut backoff, &stop, &wake_rx);
    }

    reporter.set_input_disconnected(false, None);
    debug!("WASAPI capture loop exited cleanly");
}

struct EngineContext {
    cmd_rx: Receiver<EngineCommand>,
    capture_wake_tx: crossbeam_channel::Sender<()>,
    capture_wake_rx: crossbeam_channel::Receiver<()>,
    params: Arc<ArcSwap<ChainParams>>,
    meters: Arc<SharedMeters>,
    reporter: StatusReporter,
    capture_rx: rtrb::Consumer<f32>,
    capture_worker: Option<WorkerHandle>,
    output_route: OutputRoute,
    monitor_route: OutputRoute,
    current_input_id: Option<String>,
    current_input_name: Option<String>,
    current_output_id: Option<String>,
    current_monitor_id: Option<String>,
    use_wasapi: bool,
}

fn run_engine_worker(mut ctx: EngineContext) {
    let _mmcss = if ctx.use_wasapi {
        Some(MmcssGuard::pro_audio())
    } else {
        None
    };
    let mut last_params_ptr = Arc::as_ptr(&ctx.params.load());
    let initial_params = ctx.params.load().as_ref().clone();

    let mut chain = VoiceChain::new(initial_params.clone(), Some(Arc::clone(&ctx.meters)));
    ctx.reporter
        .set_ai_status(chain.active_ai_backend(), chain.maxine_status().clone());
    let mut audition = AuditionPlayer::new(initial_params);
    audition.set_looping(true);

    if ctx.use_wasapi {
        let mut discard = [0.0_f32; FRAME_SIZE];
        let mut discarded = 0usize;
        loop {
            let (popped, _rem) = ctx.capture_rx.pop_partial_slice(&mut discard);
            if popped.is_empty() {
                break;
            }
            discarded += popped.len();
        }
        if discarded > 0 {
            debug!(
                "Discarded {discarded} pre-init capture samples queued during DSP startup"
            );
        }
        while ctx.capture_wake_rx.try_recv().is_ok() {}
    }

    let mut capture_mode = CaptureMode::Idle;
    let mut captured_samples: Vec<f32> = Vec::new();
    let mut live_monitor = false;
    let mut audition_playing = false;
    let mut audition_tap = AuditionTap::AfterStage(magicmic_core::StageId::Limiter);
    let mut frame = [0.0_f32; FRAME_SIZE];
    let mut audition_frame = [0.0_f32; FRAME_SIZE];
    let mut next_audition_tick = Instant::now();
    let mut last_input_active = ctx.reporter.input_active.load(Ordering::Acquire);
    if ctx.use_wasapi {
        ctx.output_route.set_expect_audio(last_input_active);
    }

    let mut running = true;
    while running {
        // 1. Drain all queued control commands promptly.
        while let Ok(cmd) = ctx.cmd_rx.try_recv() {
            if !handle_single_cmd(
                cmd,
                &mut ctx,
                &mut audition,
                &mut capture_mode,
                &mut captured_samples,
                &mut live_monitor,
                &mut audition_playing,
                &mut audition_tap,
                &mut next_audition_tick,
                &mut last_input_active,
            ) {
                running = false;
                break;
            }
        }
        if !running {
            break;
        }

        if ctx.use_wasapi {
            let input_active = ctx.reporter.input_active.load(Ordering::Acquire);
            if input_active != last_input_active {
                last_input_active = input_active;
                ctx.output_route.set_expect_audio(input_active);
            }
        }

        // 2. Pull updated DSP parameters lock-free when swapped by the UI.
        let loaded = ctx.params.load();
        let ptr = Arc::as_ptr(&loaded);
        if ptr != last_params_ptr {
            last_params_ptr = ptr;
            let p = loaded.as_ref().clone();
            chain.update_params(p.clone());
            audition.update_params(p);
            ctx.reporter
                .set_ai_status(chain.active_ai_backend(), chain.maxine_status().clone());
        }

        // 3. Process available 480-sample (10 ms) capture frames.
        // Note: NEVER clock `audition.next_frame()` from mic capture packets — that caused
        // double-clocking/underruns and garbled/robotic audition playback!
        let output_active = ctx.reporter.output_active.load(Ordering::Acquire);
        let run_live_chain = !audition_playing || output_active;
        let mut processed_any = false;
        while ctx.capture_rx.slots() >= FRAME_SIZE {
            let (popped, _rem) = ctx.capture_rx.pop_partial_slice(&mut frame);
            if popped.len() < FRAME_SIZE {
                break;
            }
            processed_any = true;

            if capture_mode != CaptureMode::Idle
                && captured_samples.len() + FRAME_SIZE <= MAX_RECORDED_SAMPLES
            {
                captured_samples.extend_from_slice(&frame);
            }

            if run_live_chain {
                chain.process_frame(&mut frame);
                ctx.output_route.write_frame(&frame, &ctx.meters);
                if live_monitor && !audition_playing {
                    ctx.monitor_route.write_frame(&frame, &ctx.meters);
                }
            }
        }

        // 4. Single-clocked AuditionPlayer feed strictly at 1x realtime (10 ms/frame).
        // Never gate on `rtrb` fill alone because the WASAPI render thread drains it into
        // its internal staging buffer; strict wall-clock pacing guarantees exact 1x speed.
        if audition_playing {
            let now = Instant::now();
            let mut pushed = 0;
            while now >= next_audition_tick && pushed < 4 {
                audition.set_tap(audition_tap);
                audition.next_frame(&mut audition_frame);
                ctx.monitor_route.write_frame(&audition_frame, &ctx.meters);
                next_audition_tick += FRAME_DURATION;
                pushed += 1;
            }
            // If the thread was ever stalled > 60 ms, resync cleanly instead of bursting.
            if now.saturating_duration_since(next_audition_tick) > Duration::from_millis(60) {
                next_audition_tick = now;
            }

            let wait = next_audition_tick
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(4));
            match ctx.cmd_rx.recv_timeout(wait) {
                Ok(cmd) => {
                    if !handle_single_cmd(
                        cmd,
                        &mut ctx,
                        &mut audition,
                        &mut capture_mode,
                        &mut captured_samples,
                        &mut live_monitor,
                        &mut audition_playing,
                        &mut audition_tap,
                        &mut next_audition_tick,
                        &mut last_input_active,
                    ) {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            if processed_any {
                while ctx.capture_wake_rx.try_recv().is_ok() {}
                continue;
            }
            // Wake immediately on commands or newly captured audio frames (no sleep jitter).
            let idle_timeout = if ctx.use_wasapi {
                Duration::from_millis(20)
            } else {
                Duration::from_millis(2)
            };
            crossbeam_channel::select! {
                recv(ctx.cmd_rx) -> res => match res {
                    Ok(cmd) => {
                        if !handle_single_cmd(
                            cmd,
                            &mut ctx,
                            &mut audition,
                            &mut capture_mode,
                            &mut captured_samples,
                            &mut live_monitor,
                            &mut audition_playing,
                            &mut audition_tap,
                            &mut next_audition_tick,
                            &mut last_input_active,
                        ) {
                            break;
                        }
                    }
                    Err(_) => break,
                },
                recv(ctx.capture_wake_rx) -> _ => {
                    while ctx.capture_wake_rx.try_recv().is_ok() {}
                },
                default(idle_timeout) => {}
            }
        }
    }

    if let Some(mut w) = ctx.capture_worker.take() {
        w.stop_and_join();
    }
    ctx.output_route.stop();
    ctx.monitor_route.stop();
    ctx.reporter.input_active.store(false, Ordering::Release);
    ctx.reporter.output_active.store(false, Ordering::Release);
    ctx.reporter.monitor_active.store(false, Ordering::Release);
    ctx.reporter.set_running(false);
    info!("AudioEngine worker shut down cleanly");
}

/// Processes one `EngineCommand`. Returns `false` if the worker should shut down.
#[allow(clippy::too_many_arguments)]
fn handle_single_cmd(
    cmd: EngineCommand,
    ctx: &mut EngineContext,
    audition: &mut AuditionPlayer,
    capture_mode: &mut CaptureMode,
    captured_samples: &mut Vec<f32>,
    live_monitor: &mut bool,
    audition_playing: &mut bool,
    audition_tap: &mut AuditionTap,
    next_audition_tick: &mut Instant,
    last_input_active: &mut bool,
) -> bool {
    match cmd {
        EngineCommand::SetInputDevice { id, name } => {
            ctx.current_input_id = id.clone();
            ctx.current_input_name = name.clone();
            *last_input_active = false;
            if ctx.use_wasapi {
                ctx.output_route.set_expect_audio(false);
            }
            if let Some(mut w) = ctx.capture_worker.take() {
                w.stop_and_join();
            }
            if ctx.use_wasapi {
                let (prod, cons) = rtrb::RingBuffer::new(AUDIO_RING_CAPACITY);
                ctx.capture_rx = cons;
                ctx.capture_worker = Some(spawn_capture_worker(
                    id,
                    name,
                    prod,
                    ctx.capture_wake_tx.clone(),
                    Arc::clone(&ctx.meters),
                    ctx.reporter.clone(),
                ));
            }
        }
        EngineCommand::SetOutputDevice(id) => {
            ctx.current_output_id = id.clone();
            ctx.output_route.stop();
            if ctx.use_wasapi {
                let active = Arc::clone(&ctx.reporter.output_active);
                let expect_audio = ctx.reporter.input_active.load(Ordering::Acquire);
                ctx.output_route = spawn_render_route(
                    "magicmic-output",
                    id,
                    false,
                    expect_audio,
                    active,
                    Arc::clone(&ctx.meters),
                    ctx.reporter.clone(),
                );
            }
        }
        EngineCommand::SetMonitorDevice(id) => {
            ctx.current_monitor_id = id.clone();
            ctx.monitor_route.stop();
            if ctx.use_wasapi {
                let active = Arc::clone(&ctx.reporter.monitor_active);
                ctx.monitor_route = spawn_render_route(
                    "magicmic-monitor",
                    id,
                    true,
                    *live_monitor || *audition_playing,
                    active,
                    Arc::clone(&ctx.meters),
                    ctx.reporter.clone(),
                );
            }
        }
        EngineCommand::PauseAudio { reply } => {
            if ctx.use_wasapi {
                info!("Pausing all audio capture/render streams");
                *last_input_active = false;
                ctx.output_route.set_expect_audio(false);
                if let Some(mut w) = ctx.capture_worker.take() {
                    w.stop_and_join();
                }
                ctx.output_route.stop();
                ctx.monitor_route.stop();
                ctx.meters.reset_levels();
            }
            let _ = reply.send(());
        }
        EngineCommand::ReconnectAudio => {
            if ctx.use_wasapi {
                info!("Reconnecting audio capture and output streams");
                *last_input_active = false;
                ctx.output_route.set_expect_audio(false);
                if let Some(mut w) = ctx.capture_worker.take() {
                    w.stop_and_join();
                }
                ctx.output_route.stop();
                ctx.monitor_route.stop();

                let out_active = Arc::clone(&ctx.reporter.output_active);
                ctx.output_route = spawn_render_route(
                    "magicmic-output",
                    ctx.current_output_id.clone(),
                    false,
                    false,
                    out_active,
                    Arc::clone(&ctx.meters),
                    ctx.reporter.clone(),
                );

                let mon_active = Arc::clone(&ctx.reporter.monitor_active);
                ctx.monitor_route = spawn_render_route(
                    "magicmic-monitor",
                    ctx.current_monitor_id.clone(),
                    true,
                    *live_monitor || *audition_playing,
                    mon_active,
                    Arc::clone(&ctx.meters),
                    ctx.reporter.clone(),
                );

                let (prod, cons) = rtrb::RingBuffer::new(AUDIO_RING_CAPACITY);
                ctx.capture_rx = cons;
                ctx.capture_worker = Some(spawn_capture_worker(
                    ctx.current_input_id.clone(),
                    ctx.current_input_name.clone(),
                    prod,
                    ctx.capture_wake_tx.clone(),
                    Arc::clone(&ctx.meters),
                    ctx.reporter.clone(),
                ));
            }
        }
        EngineCommand::SetLiveMonitor(enabled) => {
            *live_monitor = enabled;
            ctx.monitor_route
                .set_expect_audio(*live_monitor || *audition_playing);
        }
        EngineCommand::SetCaptureMode(mode) => {
            if matches!(
                mode,
                CaptureMode::RecordingSilence
                    | CaptureMode::RecordingTyping
                    | CaptureMode::RecordingSpeech
            ) {
                captured_samples.clear();
            }
            *capture_mode = mode;
        }
        EngineCommand::TakeCapturedBuffer { reply } => {
            let buf = std::mem::take(captured_samples);
            let _ = reply.send(buf);
        }
        EngineCommand::SetAuditionBuffer(opt) => match opt {
            Some(buf) => audition.set_buffer(buf),
            None => {
                audition.set_buffer(Arc::new(Vec::new()));
                audition.set_playing(false);
                *audition_playing = false;
                ctx.monitor_route
                    .set_expect_audio(*live_monitor || *audition_playing);
            }
        },
        EngineCommand::SetAuditionPlaying(playing) => {
            *audition_playing = playing;
            audition.set_playing(playing);
            ctx.monitor_route
                .set_expect_audio(*live_monitor || *audition_playing);
            if playing {
                // Pre-roll 2 frames (20 ms) so WASAPI playback starts without an initial underrun.
                *next_audition_tick = Instant::now()
                    .checked_sub(Duration::from_millis(20))
                    .unwrap_or_else(Instant::now);
            }
        }
        EngineCommand::SetAuditionTap(tap) => {
            *audition_tap = tap;
            audition.set_tap(tap);
        }
        EngineCommand::SetAuditionEqAbOverride(gains) => {
            audition.set_eq_ab_override(gains);
        }
        EngineCommand::Shutdown => return false,
    }
    true
}

pub(crate) fn start_engine(
    initial_params: ChainParams,
    input_device_id: Option<String>,
    input_device_name: Option<String>,
    output_device_id: Option<String>,
    monitor_device_id: Option<String>,
) -> AudioEngineHandle {
    let (tx, rx) = crossbeam_channel::bounded(128);
    let params = Arc::new(ArcSwap::from_pointee(initial_params));
    let meters = Arc::new(SharedMeters::new());

    let initial_status = EngineStatus {
        running: true,
        ..EngineStatus::default()
    };
    let status = Arc::new(ArcSwap::from_pointee(initial_status.clone()));
    let reporter = StatusReporter::new(Arc::clone(&status), initial_status);

    let (cap_prod, cap_cons) = rtrb::RingBuffer::new(AUDIO_RING_CAPACITY);
    let (capture_wake_tx, capture_wake_rx) = crossbeam_channel::bounded::<()>(1);
    let capture_worker = Some(spawn_capture_worker(
        input_device_id.clone(),
        input_device_name.clone(),
        cap_prod,
        capture_wake_tx.clone(),
        Arc::clone(&meters),
        reporter.clone(),
    ));

    let output_route = spawn_render_route(
        "magicmic-output",
        output_device_id.clone(),
        false,
        false,
        Arc::clone(&reporter.output_active),
        Arc::clone(&meters),
        reporter.clone(),
    );

    let monitor_route = spawn_render_route(
        "magicmic-monitor",
        monitor_device_id.clone(),
        true,
        false,
        Arc::clone(&reporter.monitor_active),
        Arc::clone(&meters),
        reporter.clone(),
    );

    let ctx = EngineContext {
        cmd_rx: rx,
        capture_wake_tx,
        capture_wake_rx,
        params: Arc::clone(&params),
        meters: Arc::clone(&meters),
        reporter,
        capture_rx: cap_cons,
        capture_worker,
        output_route,
        monitor_route,
        current_input_id: input_device_id,
        current_input_name: input_device_name,
        current_output_id: output_device_id,
        current_monitor_id: monitor_device_id,
        use_wasapi: true,
    };

    let _ = thread::Builder::new()
        .name("magicmic-dsp".to_string())
        .spawn(move || run_engine_worker(ctx));

    AudioEngineHandle {
        commands: tx,
        params,
        meters,
        status,
    }
}

#[cfg(test)]
pub(crate) fn start_headless_for_test(
    initial_params: ChainParams,
) -> (
    AudioEngineHandle,
    rtrb::Producer<f32>,
    rtrb::Consumer<f32>,
    rtrb::Consumer<f32>,
    JoinHandle<()>,
) {
    let (tx, rx) = crossbeam_channel::bounded(128);
    let params = Arc::new(ArcSwap::from_pointee(initial_params));
    let meters = Arc::new(SharedMeters::new());

    let initial_status = EngineStatus {
        running: true,
        ..EngineStatus::default()
    };
    let status = Arc::new(ArcSwap::from_pointee(initial_status.clone()));
    let reporter = StatusReporter::new(Arc::clone(&status), initial_status);

    let (cap_prod, cap_cons) = rtrb::RingBuffer::new(AUDIO_RING_CAPACITY);
    let (out_prod, out_cons) = rtrb::RingBuffer::new(AUDIO_RING_CAPACITY);
    let (mon_prod, mon_cons) = rtrb::RingBuffer::new(AUDIO_RING_CAPACITY);
    let (capture_wake_tx, capture_wake_rx) = crossbeam_channel::bounded::<()>(1);

    let ctx = EngineContext {
        cmd_rx: rx,
        capture_wake_tx,
        capture_wake_rx,
        params: Arc::clone(&params),
        meters: Arc::clone(&meters),
        reporter,
        capture_rx: cap_cons,
        capture_worker: None,
        output_route: OutputRoute {
            producer: Some(out_prod),
            expect_audio: Arc::new(AtomicBool::new(true)),
            null_fallback: NullSink::new(SAMPLE_RATE),
            worker: None,
            last_overflow_log: None,
        },
        monitor_route: OutputRoute {
            producer: Some(mon_prod),
            expect_audio: Arc::new(AtomicBool::new(false)),
            null_fallback: NullSink::new(SAMPLE_RATE),
            worker: None,
            last_overflow_log: None,
        },
        current_input_id: None,
        current_input_name: None,
        current_output_id: None,
        current_monitor_id: None,
        use_wasapi: false,
    };

    let join = thread::Builder::new()
        .name("magicmic-dsp-test".to_string())
        .spawn(move || run_engine_worker(ctx))
        .expect("spawn test worker");

    (
        AudioEngineHandle {
            commands: tx,
            params,
            meters,
            status,
        },
        cap_prod,
        out_cons,
        mon_cons,
        join,
    )
}

impl AudioEngine {
    pub fn start(
        initial_params: ChainParams,
        input_device_id: Option<String>,
        input_device_name: Option<String>,
        output_device_id: Option<String>,
        monitor_device_id: Option<String>,
    ) -> AudioEngineHandle {
        start_engine(
            initial_params,
            input_device_id,
            input_device_name,
            output_device_id,
            monitor_device_id,
        )
    }
}

use crate::devices::{open_device, ComGuard};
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
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode};

/// Shared-mode WASAPI capture buffer duration (20 ms in 100 ns units).
const CAPTURE_BUFFER_HNS: i64 = 200_000;
/// Ring buffer capacity between capture/DSP/render threads (~500 ms at 48 kHz).
const AUDIO_RING_CAPACITY: usize = (SAMPLE_RATE as usize) / 2;
/// Timeout waiting on WASAPI capture events so stop/rebind stays responsive.
const CAPTURE_EVENT_WAIT_MS: u32 = 50;
/// Hard cap on in-memory capture recording buffer (60 seconds at 48 kHz).
const MAX_RECORDED_SAMPLES: usize = (SAMPLE_RATE as usize) * 60;
/// Duration of one 480-sample DSP frame at 48 kHz (10 ms).
const FRAME_DURATION: Duration = Duration::from_millis(10);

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
}

struct WorkerHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::Release);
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
}

impl OutputRoute {
    fn null() -> Self {
        Self {
            producer: None,
            expect_audio: Arc::new(AtomicBool::new(false)),
            null_fallback: NullSink::new(SAMPLE_RATE),
            worker: None,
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
    producer: rtrb::Producer<f32>,
    reporter: StatusReporter,
) -> WorkerHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);

    let join = thread::Builder::new()
        .name("magicmic-capture".to_string())
        .spawn(move || {
            run_wasapi_capture_loop(device_id, producer, stop_clone, reporter);
        })
        .ok();

    WorkerHandle { stop, join }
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
        worker: Some(WorkerHandle { stop, join }),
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

fn run_wasapi_capture_loop(
    device_id: Option<String>,
    mut producer: rtrb::Producer<f32>,
    stop: Arc<AtomicBool>,
    reporter: StatusReporter,
) {
    // Declare ComGuard FIRST so all COM objects drop before CoUninitialize.
    let _com = ComGuard::init_mta();

    let init = (|| -> Result<_, AudioError> {
        let enumerator = DeviceEnumerator::new()
            .map_err(|e| AudioError::Backend(format!("WASAPI enumerator failed: {e}")))?;
        let device = open_device(&enumerator, Direction::Capture, device_id.as_deref())?;
        let mut client = device
            .get_iaudioclient()
            .map_err(|e| AudioError::DeviceUnavailable(format!("activate capture client: {e}")))?;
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

        let resampler = MonoResampler::new(device_rate, SAMPLE_RATE)?;

        Ok((
            client,
            event,
            capture_client,
            buffer_frames,
            device_rate,
            channels,
            bits,
            sample_type,
            block_align,
            resampler,
        ))
    })();

    let (
        client,
        event,
        capture_client,
        buffer_frames,
        device_rate,
        channels,
        bits,
        sample_type,
        block_align,
        mut resampler,
    ) = match init {
        Ok(parts) => parts,
        Err(err) => {
            reporter.input_active.store(false, Ordering::Release);
            let msg = err.to_string();
            warn!("Capture unavailable: {msg}");
            reporter.set_error(Some(msg));
            return;
        }
    };

    if let Err(e) = client.start_stream() {
        reporter.input_active.store(false, Ordering::Release);
        let msg = format!("start capture stream: {e}");
        warn!("{msg}");
        reporter.set_error(Some(msg));
        return;
    }

    info!(
        "WASAPI capture active: {} Hz, {} ch, {:?} {}-bit",
        device_rate, channels, sample_type, bits
    );
    reporter.input_active.store(true, Ordering::Release);
    reporter.set_error(None);

    let mut raw_buf = vec![0u8; buffer_frames as usize * block_align.max(1) * 2];
    let mut mono_buf = Vec::with_capacity(buffer_frames as usize * 2);
    let mut resampled_buf = Vec::with_capacity(FRAME_SIZE * 4);

    while !stop.load(Ordering::Acquire) {
        if event.wait_for_event(CAPTURE_EVENT_WAIT_MS).is_err() {
            continue;
        }
        if stop.load(Ordering::Acquire) {
            break;
        }

        loop {
            let next_frames = match capture_client.get_next_packet_size() {
                Ok(Some(n)) => n,
                Ok(None) => 0,
                Err(e) => {
                    warn!("Capture device disconnected: {e}");
                    reporter.input_active.store(false, Ordering::Release);
                    reporter.set_error(Some(format!("capture device disconnected: {e}")));
                    let _ = client.stop_stream();
                    return;
                }
            };
            if next_frames == 0 {
                break;
            }

            let needed_bytes = next_frames as usize * block_align;
            if raw_buf.len() < needed_bytes {
                raw_buf.resize(needed_bytes, 0);
            }

            let (frames_read, info) = match capture_client.read_from_device(&mut raw_buf[..needed_bytes]) {
                Ok(res) => res,
                Err(e) => {
                    warn!("Capture read error: {e}");
                    reporter.input_active.store(false, Ordering::Release);
                    reporter.set_error(Some(format!("capture read error: {e}")));
                    let _ = client.stop_stream();
                    return;
                }
            };
            if frames_read == 0 {
                break;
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
            }
        }
    }

    let _ = client.stop_stream();
    reporter.input_active.store(false, Ordering::Release);
    reporter.publish();
    debug!("WASAPI capture loop exited cleanly");
}

struct EngineContext {
    cmd_rx: Receiver<EngineCommand>,
    params: Arc<ArcSwap<ChainParams>>,
    meters: Arc<SharedMeters>,
    reporter: StatusReporter,
    capture_rx: rtrb::Consumer<f32>,
    capture_worker: Option<WorkerHandle>,
    output_route: OutputRoute,
    monitor_route: OutputRoute,
    use_wasapi: bool,
}

fn run_engine_worker(mut ctx: EngineContext) {
    let mut last_params_ptr = Arc::as_ptr(&ctx.params.load());
    let initial_params = ctx.params.load().as_ref().clone();

    let mut chain = VoiceChain::new(initial_params.clone(), Some(Arc::clone(&ctx.meters)));
    ctx.reporter
        .set_ai_status(chain.active_ai_backend(), chain.maxine_status().clone());
    let mut audition = AuditionPlayer::new(initial_params);
    audition.set_looping(true);

    let mut capture_mode = CaptureMode::Idle;
    let mut captured_samples: Vec<f32> = Vec::new();
    let mut live_monitor = false;
    let mut audition_playing = false;
    let mut audition_tap = AuditionTap::AfterStage(magicmic_core::StageId::Limiter);
    let mut frame = [0.0_f32; FRAME_SIZE];
    let mut audition_frame = [0.0_f32; FRAME_SIZE];
    let mut next_audition_tick = Instant::now();

    let mut running = true;
    while running {
        // 1. Drain all queued control commands promptly.
        loop {
            match ctx.cmd_rx.try_recv() {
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
                    ) {
                        running = false;
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        if !running {
            break;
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
                    ) {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            if processed_any {
                continue;
            }
            // Wait gently for commands or incoming capture frames (low idle CPU).
            match ctx.cmd_rx.recv_timeout(Duration::from_millis(5)) {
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
                    ) {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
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
) -> bool {
    match cmd {
        EngineCommand::SetInputDevice(id) => {
            if let Some(mut w) = ctx.capture_worker.take() {
                w.stop_and_join();
            }
            if ctx.use_wasapi {
                let (prod, cons) = rtrb::RingBuffer::new(AUDIO_RING_CAPACITY);
                ctx.capture_rx = cons;
                ctx.capture_worker = Some(spawn_capture_worker(id, prod, ctx.reporter.clone()));
            }
        }
        EngineCommand::SetOutputDevice(id) => {
            ctx.output_route.stop();
            if ctx.use_wasapi {
                let active = Arc::clone(&ctx.reporter.output_active);
                ctx.output_route = spawn_render_route(
                    "magicmic-output",
                    id,
                    false,
                    true,
                    active,
                    Arc::clone(&ctx.meters),
                    ctx.reporter.clone(),
                );
            }
        }
        EngineCommand::SetMonitorDevice(id) => {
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
    let capture_worker = Some(spawn_capture_worker(
        input_device_id,
        cap_prod,
        reporter.clone(),
    ));

    let output_route = spawn_render_route(
        "magicmic-output",
        output_device_id,
        false,
        true,
        Arc::clone(&reporter.output_active),
        Arc::clone(&meters),
        reporter.clone(),
    );

    let monitor_route = spawn_render_route(
        "magicmic-monitor",
        monitor_device_id,
        true,
        false,
        Arc::clone(&reporter.monitor_active),
        Arc::clone(&meters),
        reporter.clone(),
    );

    let ctx = EngineContext {
        cmd_rx: rx,
        params: Arc::clone(&params),
        meters: Arc::clone(&meters),
        reporter,
        capture_rx: cap_cons,
        capture_worker,
        output_route,
        monitor_route,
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

    let ctx = EngineContext {
        cmd_rx: rx,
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
        },
        monitor_route: OutputRoute {
            producer: Some(mon_prod),
            expect_audio: Arc::new(AtomicBool::new(false)),
            null_fallback: NullSink::new(SAMPLE_RATE),
            worker: None,
        },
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
        output_device_id: Option<String>,
        monitor_device_id: Option<String>,
    ) -> AudioEngineHandle {
        start_engine(
            initial_params,
            input_device_id,
            output_device_id,
            monitor_device_id,
        )
    }
}

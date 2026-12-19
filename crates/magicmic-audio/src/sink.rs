use crate::devices::{open_device, ComGuard};
use crate::resample::{encode_mono_to_wasapi_bytes, MonoResampler};
use crate::{AudioError, AudioOutputSink, NullSink};
use magicmic_core::SharedMeters;
use magicmic_dsp::SAMPLE_RATE;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use tracing::{debug, info, warn};
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode};

/// Default shared-mode WASAPI render buffer duration (30 ms in 100 ns units).
const RENDER_BUFFER_HNS: i64 = 300_000;
/// Ring buffer capacity between producer and WASAPI render thread (~500 ms at 48 kHz).
const RENDER_RING_CAPACITY: usize = (SAMPLE_RATE as usize) / 2;
/// Timeout waiting on WASAPI event callbacks so shutdown stays responsive.
const EVENT_WAIT_TIMEOUT_MS: u32 = 50;

/// Metadata reported once a WASAPI render endpoint initializes on its MTA thread.
pub(crate) struct RenderStreamInfo {
    pub(crate) device_id: String,
    pub(crate) sample_rate: u32,
    pub(crate) channels: u16,
}

/// Callback interface for reporting render worker lifecycle back to the engine.
pub(crate) struct RenderWorkerCallbacks {
    pub(crate) active: Arc<AtomicBool>,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) expect_audio: Arc<AtomicBool>,
    pub(crate) meters: Option<Arc<SharedMeters>>,
    pub(crate) on_error: Arc<dyn Fn(String) + Send + Sync>,
}

/// Shared-mode event-driven WASAPI output sink running on a dedicated MTA thread.
///
/// Resamples mono 48 kHz frames to the device's native mix rate, duplicates mono
/// across the device channel count, and encodes IEEE Float32 / PCM Int16 /
/// Int24 / Int32 formats gracefully. Because all COM objects stay on the MTA
/// thread, `WasapiRenderSink` is genuinely `Send`.
pub struct WasapiRenderSink {
    sample_rate: u32,
    channels: u16,
    device_id: String,
    producer: rtrb::Producer<f32>,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl WasapiRenderSink {
    /// Opens a shared-mode event-driven WASAPI render endpoint (or the default
    /// render endpoint when `device_id` is `None`).
    pub fn open(device_id: Option<String>) -> Result<Self, AudioError> {
        let (producer, consumer) = rtrb::RingBuffer::new(RENDER_RING_CAPACITY);
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicBool::new(false));
        let (init_tx, init_rx) = crossbeam_channel::bounded(1);

        let callbacks = RenderWorkerCallbacks {
            active: Arc::clone(&active),
            stop: Arc::clone(&stop),
            expect_audio: Arc::new(AtomicBool::new(true)),
            meters: None,
            on_error: Arc::new(|msg| warn!("WASAPI render sink error: {msg}")),
        };

        let join = thread::Builder::new()
            .name("magicmic-wasapi-sink".to_string())
            .spawn(move || {
                run_wasapi_render_loop(device_id, consumer, callbacks, Some(init_tx));
            })
            .map_err(|e| AudioError::Backend(format!("failed to spawn render thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok(info)) => Ok(Self {
                sample_rate: info.sample_rate,
                channels: info.channels,
                device_id: info.device_id,
                producer,
                stop,
                active,
                join: Some(join),
            }),
            Ok(Err(err)) => {
                stop.store(true, Ordering::Release);
                let _ = join.join();
                Err(err)
            }
            Err(_) => {
                stop.store(true, Ordering::Release);
                let _ = join.join();
                Err(AudioError::Backend(
                    "render thread exited before initialization".to_string(),
                ))
            }
        }
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
}

impl AudioOutputSink for WasapiRenderSink {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn write_mono_frame(&mut self, samples: &[f32]) -> Result<(), AudioError> {
        if !self.active.load(Ordering::Acquire) {
            return Err(AudioError::DeviceUnavailable(format!(
                "render sink '{}' is no longer active",
                self.device_id
            )));
        }
        let (_pushed, remaining) = self.producer.push_partial_slice(samples);
        if !remaining.is_empty() {
            debug!(
                "WASAPI render sink ring full: dropped {} samples",
                remaining.len()
            );
        }
        Ok(())
    }
}

impl Drop for WasapiRenderSink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

fn validate_render_format(bits: u16, sample_type: SampleType) -> Result<(), AudioError> {
    match (sample_type, bits) {
        (SampleType::Float, 32)
        | (SampleType::Int, 16)
        | (SampleType::Int, 24)
        | (SampleType::Int, 32) => Ok(()),
        _ => Err(AudioError::Backend(format!(
            "unsupported WASAPI render mix format: {sample_type:?} {bits}-bit"
        ))),
    }
}

/// Runs a dedicated MTA event-driven WASAPI render loop draining mono 48 kHz
/// samples from `consumer`. All COM interfaces stay strictly on this thread.
pub(crate) fn run_wasapi_render_loop(
    device_id: Option<String>,
    mut consumer: rtrb::Consumer<f32>,
    callbacks: RenderWorkerCallbacks,
    init_tx: Option<crossbeam_channel::Sender<Result<RenderStreamInfo, AudioError>>>,
) {
    // Declare ComGuard FIRST so all COM objects drop before CoUninitialize.
    let _com = ComGuard::init_mta();

    let result = (|| -> Result<_, AudioError> {
        let enumerator = DeviceEnumerator::new()
            .map_err(|e| AudioError::Backend(format!("WASAPI enumerator failed: {e}")))?;
        let device = open_device(&enumerator, Direction::Render, device_id.as_deref())?;
        let resolved_id = device.get_id().unwrap_or_default();

        let mut client = device
            .get_iaudioclient()
            .map_err(|e| AudioError::DeviceUnavailable(format!("activate render client: {e}")))?;
        let mix_fmt = client
            .get_mixformat()
            .map_err(|e| AudioError::Backend(format!("get render mix format: {e}")))?;

        let sample_type = mix_fmt
            .get_subformat()
            .map_err(|e| AudioError::Backend(format!("unsupported render subformat: {e}")))?;
        let bits = mix_fmt.get_bitspersample();
        let valid_bits = mix_fmt.get_validbitspersample();
        let channels = mix_fmt.get_nchannels();
        let device_rate = mix_fmt.get_samplespersec();
        validate_render_format(bits, sample_type)?;

        let mode = StreamMode::EventsShared {
            autoconvert: false,
            buffer_duration_hns: RENDER_BUFFER_HNS,
        };
        client
            .initialize_client(&mix_fmt, Direction::Render, mode, None)
            .map_err(|e| AudioError::DeviceUnavailable(format!("init render client: {e}")))?;

        let event = client
            .set_get_eventhandle()
            .map_err(|e| AudioError::Backend(format!("render event handle: {e}")))?;
        let render_client = client
            .get_audiorenderclient()
            .map_err(|e| AudioError::Backend(format!("get IAudioRenderClient: {e}")))?;
        let buffer_frames = client
            .get_buffer_size()
            .map_err(|e| AudioError::Backend(format!("get render buffer size: {e}")))?;

        let resampler = MonoResampler::new(SAMPLE_RATE, device_rate)?;

        Ok((
            resolved_id,
            client,
            event,
            render_client,
            buffer_frames,
            device_rate,
            channels,
            bits,
            valid_bits,
            sample_type,
            resampler,
        ))
    })();

    let (
        resolved_id,
        client,
        event,
        render_client,
        buffer_frames,
        device_rate,
        channels,
        bits,
        valid_bits,
        sample_type,
        mut resampler,
    ) = match result {
        Ok(parts) => parts,
        Err(err) => {
            callbacks.active.store(false, Ordering::Release);
            let msg = err.to_string();
            if let Some(tx) = init_tx {
                let _ = tx.send(Err(err));
            } else {
                (callbacks.on_error)(msg);
            }
            return;
        }
    };

    info!(
        "WASAPI render active: {} Hz, {} ch, {:?} {}/{} bit",
        device_rate, channels, sample_type, valid_bits, bits
    );

    // Pre-fill initial buffer with silence before starting the stream.
    let mut mono_pull = vec![0.0_f32; 4096];
    let mut resampled_staging: VecDeque<f32> = VecDeque::with_capacity(device_rate as usize / 10);
    let mut resample_tmp = Vec::with_capacity(4096);
    let mut frame_mono = Vec::with_capacity(buffer_frames as usize);
    let mut encode_buf =
        Vec::with_capacity(buffer_frames as usize * channels as usize * (bits as usize / 8));

    frame_mono.resize(buffer_frames as usize, 0.0);
    if encode_mono_to_wasapi_bytes(
        &frame_mono,
        channels as usize,
        bits,
        valid_bits,
        sample_type,
        &mut encode_buf,
    )
    .is_ok()
    {
        let _ = render_client.write_to_device(&encode_buf, None);
    }

    if let Err(e) = client.start_stream() {
        callbacks.active.store(false, Ordering::Release);
        let err = AudioError::Backend(format!("start render stream: {e}"));
        let msg = err.to_string();
        if let Some(tx) = init_tx {
            let _ = tx.send(Err(err));
        } else {
            (callbacks.on_error)(msg);
        }
        return;
    }

    callbacks.active.store(true, Ordering::Release);
    if let Some(tx) = init_tx {
        let _ = tx.send(Ok(RenderStreamInfo {
            device_id: resolved_id,
            sample_rate: device_rate,
            channels,
        }));
    }

    let mut had_audio = false;

    while !callbacks.stop.load(Ordering::Acquire) {
        if event.wait_for_event(EVENT_WAIT_TIMEOUT_MS).is_err() {
            continue;
        }
        if callbacks.stop.load(Ordering::Acquire) {
            break;
        }

        let avail = match client.get_available_space_in_frames() {
            Ok(n) => n as usize,
            Err(e) => {
                (callbacks.on_error)(format!("render device disconnected: {e}"));
                break;
            }
        };
        if avail == 0 {
            continue;
        }

        let expecting = callbacks.expect_audio.load(Ordering::Acquire);
        if !expecting {
            had_audio = false;
            // Discard any stale queued audio so toggling monitoring back on doesn't burst.
            loop {
                let (popped, _rem) = consumer.pop_partial_slice(&mut mono_pull);
                if popped.is_empty() {
                    break;
                }
            }
            resampled_staging.clear();
            frame_mono.clear();
            frame_mono.resize(avail, 0.0);
        } else {
            // Pull only enough 48 kHz mono samples to keep staging comfortably ahead of `avail`
            // so the upstream `rtrb` ring buffers naturally without ballooning staging.
            let target_staging = avail + 480;
            while resampled_staging.len() < target_staging {
                let want = target_staging
                    .saturating_sub(resampled_staging.len())
                    .min(mono_pull.len());
                if want == 0 {
                    break;
                }
                let (popped, _rem) = consumer.pop_partial_slice(&mut mono_pull[..want]);
                if popped.is_empty() {
                    break;
                }
                had_audio = true;
                resample_tmp.clear();
                if resampler
                    .process_append(popped, &mut resample_tmp)
                    .is_ok()
                {
                    resampled_staging.extend(resample_tmp.iter().copied());
                }
            }

            frame_mono.clear();
            let take = resampled_staging.len().min(avail);
            if take > 0 {
                frame_mono.extend(resampled_staging.drain(..take));
            }
            if frame_mono.len() < avail {
                if had_audio {
                    if let Some(m) = &callbacks.meters {
                        m.increment_xruns();
                    }
                }
                frame_mono.resize(avail, 0.0);
            }

            // Keep staging bounded if clock drift causes slow buildup (~200 ms guard).
            let max_staging = (device_rate as usize / 5).max(avail * 6);
            if resampled_staging.len() > max_staging {
                let drop_n = resampled_staging.len() - max_staging / 2;
                resampled_staging.drain(..drop_n);
                if let Some(m) = &callbacks.meters {
                    m.increment_xruns();
                }
            }
        }

        if let Err(e) = encode_mono_to_wasapi_bytes(
            &frame_mono,
            channels as usize,
            bits,
            valid_bits,
            sample_type,
            &mut encode_buf,
        ) {
            (callbacks.on_error)(e.to_string());
            break;
        }

        if let Err(e) = render_client.write_to_device(&encode_buf, None) {
            (callbacks.on_error)(format!("render write failed: {e}"));
            break;
        }
    }

    let _ = client.stop_stream();
    callbacks.active.store(false, Ordering::Release);
    debug!("WASAPI render loop exited cleanly");
}

/// Convenience helper returning a `NullSink` at MagicMic's internal 48 kHz rate.
#[allow(dead_code)]
pub(crate) fn null_sink_48k() -> NullSink {
    NullSink::new(SAMPLE_RATE)
}

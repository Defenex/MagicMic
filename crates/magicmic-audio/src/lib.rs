use arc_swap::ArcSwap;
use crossbeam_channel::Sender;
use magicmic_core::{AuditionTap, ChainParams, MaxineStatus, SharedMeters};
use std::sync::Arc;
use thiserror::Error;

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

pub struct WasapiRenderSink;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureMode {
    Idle,
    RecordingSilence,
    RecordingSpeech,
}

#[derive(Debug, Clone)]
pub enum EngineCommand {
    SetInputDevice(Option<String>),
    SetOutputDevice(Option<String>),
    SetMonitorDevice(Option<String>),
    SetLiveMonitor(bool),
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
    pub output_active: bool,
    pub monitor_active: bool,
    pub last_error: Option<String>,
    pub maxine_status: MaxineStatus,
}

impl Default for EngineStatus {
    fn default() -> Self {
        Self {
            running: false,
            input_active: false,
            output_active: false,
            monitor_active: false,
            last_error: None,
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

pub fn discover_devices() -> DeviceDiscoveryReport {
    DeviceDiscoveryReport::default()
}

pub struct AudioEngine;

impl AudioEngine {
    pub fn start(
        initial_params: ChainParams,
        _input_device_id: Option<String>,
        _output_device_id: Option<String>,
        _monitor_device_id: Option<String>,
    ) -> AudioEngineHandle {
        let (tx, _rx) = crossbeam_channel::bounded(64);
        AudioEngineHandle {
            commands: tx,
            params: Arc::new(ArcSwap::from_pointee(initial_params)),
            meters: Arc::new(SharedMeters::new()),
            status: Arc::new(ArcSwap::from_pointee(EngineStatus::default())),
        }
    }
}

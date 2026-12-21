use crate::autostart;
use crate::components::downsample_waveform;
use crate::tray::TrayHandle;
use gpui::{Bounds, Context, Pixels, Task};
use magicmic_audio::{
    AudioEngineHandle, CaptureMode, DeviceDiscoveryReport, EngineCommand, EngineStatus,
    discover_devices,
};
use magicmic_calibration::{
    CalibrationResult, GainCheckReport, SilenceReport, SpeechReport, TYPING_PROMPTS, TypingReport,
    analyze_gain_check, analyze_silence, analyze_speech, analyze_typing, calibrate_chain_with_typing,
};
use magicmic_core::{
    AiBackendPreference, AuditionTap, ChainParams, HardwareCatalog, HardwareSelection,
    InterfaceKind, MeterSnapshot, MicArchetype, StageId, UserProfile,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppScreen {
    Dashboard,
    Wizard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverKind {
    InputDevice,
    OutputDevice,
    AiInfo,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingCloseAction {
    HideToTray,
    QuitApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardStep {
    Hardware,
    CaptureGain,
    CaptureSilence,
    CaptureTyping,
    CaptureSpeech,
    TuneNoise,
    TuneGate,
    TuneEqDeEsser,
    TuneCompressor,
    Finish,
}

impl WizardStep {
    pub fn next(self) -> Self {
        match self {
            WizardStep::Hardware => WizardStep::CaptureGain,
            WizardStep::CaptureGain => WizardStep::CaptureSilence,
            WizardStep::CaptureSilence => WizardStep::CaptureTyping,
            WizardStep::CaptureTyping => WizardStep::CaptureSpeech,
            // Streamlined main flow jumps straight from Step 2d to Review & Apply.
            WizardStep::CaptureSpeech => WizardStep::Finish,
            WizardStep::TuneNoise => WizardStep::TuneGate,
            WizardStep::TuneGate => WizardStep::TuneEqDeEsser,
            WizardStep::TuneEqDeEsser => WizardStep::TuneCompressor,
            WizardStep::TuneCompressor => WizardStep::Finish,
            WizardStep::Finish => WizardStep::Finish,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            WizardStep::Hardware => WizardStep::Hardware,
            WizardStep::CaptureGain => WizardStep::Hardware,
            WizardStep::CaptureSilence => WizardStep::CaptureGain,
            WizardStep::CaptureTyping => WizardStep::CaptureSilence,
            WizardStep::CaptureSpeech => WizardStep::CaptureTyping,
            WizardStep::TuneNoise => WizardStep::Finish,
            WizardStep::TuneGate => WizardStep::TuneNoise,
            WizardStep::TuneEqDeEsser => WizardStep::TuneGate,
            WizardStep::TuneCompressor => WizardStep::TuneEqDeEsser,
            WizardStep::Finish => WizardStep::CaptureSpeech,
        }
    }

    pub fn is_advanced_tune(self) -> bool {
        matches!(
            self,
            WizardStep::TuneNoise
                | WizardStep::TuneGate
                | WizardStep::TuneEqDeEsser
                | WizardStep::TuneCompressor
        )
    }

    /// Maps main wizard steps onto the clean 3-step progress stepper.
    pub fn stepper_index(self) -> usize {
        match self {
            WizardStep::Hardware => 0,
            WizardStep::CaptureGain
            | WizardStep::CaptureSilence
            | WizardStep::CaptureTyping
            | WizardStep::CaptureSpeech => 1,
            WizardStep::Finish
            | WizardStep::TuneNoise
            | WizardStep::TuneGate
            | WizardStep::TuneEqDeEsser
            | WizardStep::TuneCompressor => 2,
        }
    }

    /// Sub-step index when inside the optional Advanced Fine-Tune flow.
    pub fn advanced_tune_index(self) -> Option<usize> {
        match self {
            WizardStep::TuneNoise => Some(0),
            WizardStep::TuneGate => Some(1),
            WizardStep::TuneEqDeEsser => Some(2),
            WizardStep::TuneCompressor => Some(3),
            _ => None,
        }
    }

    pub fn has_audition_bar(self) -> bool {
        matches!(
            self,
            WizardStep::TuneNoise
                | WizardStep::TuneGate
                | WizardStep::TuneEqDeEsser
                | WizardStep::TuneCompressor
                | WizardStep::Finish
        )
    }

    pub fn title(self) -> &'static str {
        match self {
            WizardStep::Hardware => "1. Hardware Selection",
            WizardStep::CaptureGain => "2a. Gain Check",
            WizardStep::CaptureSilence => "2b. Room Silence Capture (4s)",
            WizardStep::CaptureTyping => "2c. Keyboard Typing Test",
            WizardStep::CaptureSpeech => "2d. Speech Phrase Capture",
            WizardStep::Finish => "3. Review & Apply",
            WizardStep::TuneNoise => "Advanced: Noise & Room Echo",
            WizardStep::TuneGate => "Advanced: Noise Gate",
            WizardStep::TuneEqDeEsser => "Advanced: Voice EQ & De-Esser",
            WizardStep::TuneCompressor => "Advanced: Compressor & Limiter",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditionChoice {
    Unfiltered,
    BeforeStep,
    AfterStep,
}

impl AuditionChoice {
    pub fn index(self) -> usize {
        match self {
            AuditionChoice::Unfiltered => 0,
            AuditionChoice::BeforeStep => 1,
            AuditionChoice::AfterStep => 2,
        }
    }

    pub fn from_index(idx: usize) -> Self {
        match idx {
            0 => AuditionChoice::Unfiltered,
            1 => AuditionChoice::BeforeStep,
            _ => AuditionChoice::AfterStep,
        }
    }
}

/// Computes the exact DSP audition tap for a given wizard step and A/B/C toggle choice.
pub fn tap_for_choice(step: WizardStep, choice: AuditionChoice) -> AuditionTap {
    if choice == AuditionChoice::Unfiltered {
        return AuditionTap::Unfiltered;
    }

    match (step, choice) {
        (WizardStep::TuneNoise, AuditionChoice::BeforeStep) => {
            AuditionTap::BeforeStage(StageId::Hpf)
        }
        (WizardStep::TuneNoise, AuditionChoice::AfterStep) => {
            AuditionTap::AfterStage(StageId::AiEnhance)
        }
        (WizardStep::TuneGate, AuditionChoice::BeforeStep) => {
            AuditionTap::BeforeStage(StageId::Gate)
        }
        (WizardStep::TuneGate, AuditionChoice::AfterStep) => {
            AuditionTap::AfterStage(StageId::Gate)
        }
        (WizardStep::TuneEqDeEsser, AuditionChoice::BeforeStep) => {
            AuditionTap::BeforeStage(StageId::Eq)
        }
        (WizardStep::TuneEqDeEsser, AuditionChoice::AfterStep) => {
            AuditionTap::AfterStage(StageId::DeEsser)
        }
        (WizardStep::TuneCompressor, AuditionChoice::BeforeStep) => {
            AuditionTap::BeforeStage(StageId::Compressor)
        }
        (WizardStep::TuneCompressor, AuditionChoice::AfterStep) => {
            AuditionTap::AfterStage(StageId::Limiter)
        }
        (WizardStep::Finish, AuditionChoice::BeforeStep) => AuditionTap::Unfiltered,
        (WizardStep::Finish, AuditionChoice::AfterStep) => {
            AuditionTap::AfterStage(StageId::Limiter)
        }
        _ => AuditionTap::AfterStage(StageId::Limiter),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SliderKey {
    // Simple dashboard/wizard controls
    Denoise,
    Dereverb,
    GateSensitivity,
    EqWarmth,
    EqClarity,
    EqBrightness,
    DeEssAmount,
    CompEvenness,
    OutputGain,
    // Advanced controls
    HpfCutoff,
    GateOpen,
    GateClose,
    GateAttack,
    GateHold,
    GateRelease,
    GateRange,
    EqBandFreq(usize),
    EqBandGain(usize),
    EqBandQ(usize),
    DeEssCenter,
    DeEssQ,
    DeEssThresh,
    DeEssMaxCut,
    CompThresh,
    CompRatio,
    CompKnee,
    CompAttack,
    CompRelease,
    CompMakeup,
    LimiterCeiling,
}

#[derive(Debug, Clone)]
pub struct ActiveDrag {
    pub key: SliderKey,
    pub bounds: Bounds<Pixels>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqTasteChoice {
    Calibrated,
    OptionA,
    OptionB,
}

#[derive(Debug, Clone, Default)]
pub struct ExpandedCards {
    pub noise: bool,
    pub gate: bool,
    pub eq: bool,
    pub deesser: bool,
    pub comp: bool,
}

pub struct MagicMicApp {
    pub screen: AppScreen,
    pub profile: UserProfile,
    pub devices: DeviceDiscoveryReport,
    pub catalog: HardwareCatalog,
    pub engine: Arc<AudioEngineHandle>,
    pub tray: Rc<TrayHandle>,
    pub meters: MeterSnapshot,
    pub input_peak_hold_db: f32,
    pub output_peak_hold_db: f32,
    pub input_hold_at: Instant,
    pub output_hold_at: Instant,
    pub engine_status: EngineStatus,
    pub saw_input_disconnect: bool,
    pub live_monitor: bool,
    pub autostart_active: bool,
    pub open_popover: Option<PopoverKind>,
    pub expanded: ExpandedCards,
    pub status_toast: Option<(String, Instant)>,

    // Unsaved changes / close confirmation state
    pub saved_chain: ChainParams,
    pub pending_close_action: Option<PendingCloseAction>,
    pub allow_close_without_prompt: bool,
    pub show_first_launch_modal: bool,

    // Slider drag state
    pub active_drag: Option<ActiveDrag>,
    pub slider_bounds: HashMap<SliderKey, Rc<Cell<Bounds<Pixels>>>>,

    // Wizard state
    pub wizard_step: WizardStep,
    pub wizard_hardware: HardwareSelection,
    pub wizard_baseline_notes: Vec<String>,
    pub mic_search_query: String,
    pub mic_search_focused: bool,
    pub wizard_chain_draft: ChainParams,

    // Capture state
    pub gain_checking: bool,
    pub gain_report: Option<GainCheckReport>,
    pub recording_silence: bool,
    pub silence_started_at: Option<Instant>,
    pub silence_report: Option<SilenceReport>,
    pub typing_prompt_index: usize,
    pub typing_input: String,
    pub typing_active: bool,
    pub typing_started_at: Option<Instant>,
    pub typing_finished_at: Option<Instant>,
    pub typing_report: Option<TypingReport>,
    pub recording_speech: bool,
    pub speech_started_at: Option<Instant>,
    pub speech_buffer: Option<Arc<Vec<f32>>>,
    pub speech_waveform: Arc<Vec<f32>>,
    pub speech_report: Option<SpeechReport>,
    pub calibration_result: Option<CalibrationResult>,

    // Audition state
    pub audition_choice: AuditionChoice,
    pub audition_playing: bool,
    pub audition_started_at: Option<Instant>,
    pub eq_taste: EqTasteChoice,
    pub wizard_advanced_open: bool,

    // Background polling task kept alive while window is open
    pub poll_task: Option<Task<()>>,
    pub window_focus_handle: gpui::FocusHandle,
}

impl MagicMicApp {
    pub fn new(
        profile: UserProfile,
        devices: DeviceDiscoveryReport,
        engine: Arc<AudioEngineHandle>,
        tray: Rc<TrayHandle>,
        cx: &mut Context<Self>,
    ) -> Self {
        let catalog = HardwareCatalog::load_embedded();
        let initial_hardware = profile.hardware.clone();
        let baseline = catalog.compute_baseline(&initial_hardware);
        let engine_status = engine.status();
        let saw_input_disconnect = engine_status.input_reconnecting;
        let saved_chain = profile.chain.clone();
        let draft = profile.chain.clone();
        let show_first_launch_modal =
            !profile.onboarding_prompt_seen && !profile.calibration_completed;
        let now = Instant::now();

        let mut this = Self {
            screen: AppScreen::Dashboard,
            profile,
            devices,
            catalog,
            engine,
            tray,
            meters: MeterSnapshot::default(),
            input_peak_hold_db: -90.0,
            output_peak_hold_db: -90.0,
            input_hold_at: now,
            output_hold_at: now,
            engine_status,
            saw_input_disconnect,
            live_monitor: false,
            autostart_active: autostart::sync_if_enabled(),
            open_popover: None,
            expanded: ExpandedCards::default(),
            status_toast: None,

            saved_chain,
            pending_close_action: None,
            allow_close_without_prompt: false,
            show_first_launch_modal,

            active_drag: None,
            slider_bounds: HashMap::new(),

            wizard_step: WizardStep::Hardware,
            wizard_hardware: initial_hardware,
            wizard_baseline_notes: baseline.notes,
            mic_search_query: String::new(),
            mic_search_focused: false,
            wizard_chain_draft: draft,

            gain_checking: false,
            gain_report: None,
            recording_silence: false,
            silence_started_at: None,
            silence_report: None,
            typing_prompt_index: 0,
            typing_input: String::new(),
            typing_active: false,
            typing_started_at: None,
            typing_finished_at: None,
            typing_report: None,
            recording_speech: false,
            speech_started_at: None,
            speech_buffer: None,
            speech_waveform: Arc::new(Vec::new()),
            speech_report: None,
            calibration_result: None,

            audition_choice: AuditionChoice::AfterStep,
            audition_playing: false,
            audition_started_at: None,
            eq_taste: EqTasteChoice::Calibrated,
            wizard_advanced_open: false,

            poll_task: None,
            window_focus_handle: cx.focus_handle(),
        };

        this.auto_select_devices_if_missing();
        this
    }

    pub fn slider_bounds_cell(&mut self, key: SliderKey) -> Rc<Cell<Bounds<Pixels>>> {
        self.slider_bounds
            .entry(key)
            .or_insert_with(|| Rc::new(Cell::new(Bounds::default())))
            .clone()
    }

    pub fn start_meter_polling(&mut self, cx: &mut Context<Self>) {
        self.poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                let keep_going = this
                    .update(cx, |app, cx| {
                        app.tick_telemetry();
                        cx.notify();
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
            }
        }));
    }

    pub fn stop_meter_polling(&mut self) {
        self.poll_task = None;
    }

    pub fn tick_telemetry(&mut self) {
        let snap = self.engine.meters.snapshot();
        let now = Instant::now();

        if snap.input_peak_db >= self.input_peak_hold_db
            || now.duration_since(self.input_hold_at) > Duration::from_millis(1200)
        {
            self.input_peak_hold_db = snap.input_peak_db;
            self.input_hold_at = now;
        }
        if snap.output_peak_db >= self.output_peak_hold_db
            || now.duration_since(self.output_hold_at) > Duration::from_millis(1200)
        {
            self.output_peak_hold_db = snap.output_peak_db;
            self.output_hold_at = now;
        }

        self.meters = snap;
        let prev_reconnecting = self.engine_status.input_reconnecting;
        let status = self.engine.status();
        self.engine_status = status.clone();
        self.tray.set_mic_disconnected(status.input_reconnecting);

        if status.input_reconnecting && !prev_reconnecting {
            self.saw_input_disconnect = true;
            self.input_peak_hold_db = -90.0;
            self.output_peak_hold_db = -90.0;
            if self.cancel_active_wizard_recording_on_disconnect() {
                self.set_toast("Microphone disconnected — recording cancelled. Reconnect to retry.");
            } else if self.screen == AppScreen::Wizard {
                let msg = {
                    let mic_name = self
                        .profile
                        .input_device_name
                        .as_deref()
                        .unwrap_or("microphone");
                    format!("Microphone disconnected — waiting for {mic_name} to reconnect...")
                };
                self.set_toast(msg);
            }
        } else if status.input_active && self.saw_input_disconnect {
            self.saw_input_disconnect = false;
            self.refresh_devices_silently();
            self.sync_reconnected_input_device(&status);
            let msg = {
                let name = status
                    .active_input_name
                    .as_deref()
                    .or(self.profile.input_device_name.as_deref())
                    .unwrap_or("microphone");
                format!("Reconnected to {name}")
            };
            self.set_toast(msg);
        } else if status.input_active && self.sync_reconnected_input_device(&status) {
            self.refresh_devices_silently();
        }

        // Auto-finish 4-second room silence capture.
        if self.recording_silence {
            if let Some(started) = self.silence_started_at {
                if now.duration_since(started) >= Duration::from_secs(4) {
                    self.finish_silence_capture();
                }
            }
        }

        // Expire transient toast message.
        if let Some((_, at)) = &self.status_toast {
            if now.duration_since(*at) > Duration::from_secs(4) {
                self.status_toast = None;
            }
        }
    }

    pub fn set_toast(&mut self, msg: impl Into<String>) {
        self.status_toast = Some((msg.into(), Instant::now()));
    }

    pub fn active_params(&self) -> &ChainParams {
        if self.screen == AppScreen::Wizard {
            &self.wizard_chain_draft
        } else {
            &self.profile.chain
        }
    }

    pub fn active_params_mut(&mut self) -> &mut ChainParams {
        if self.screen == AppScreen::Wizard {
            &mut self.wizard_chain_draft
        } else {
            &mut self.profile.chain
        }
    }

    pub fn push_params_to_engine(&self) {
        let params = self.active_params().clone();
        self.engine.update_params(params);
        self.tray
            .set_bypass_checked(self.profile.chain.master_bypass);
    }

    pub fn has_unsaved_changes(&self) -> bool {
        !self.profile.chain.approx_eq_effects(&self.saved_chain)
    }

    pub fn save_profile(&mut self) {
        if let Err(err) = self.profile.save() {
            tracing::warn!("Failed to save profile: {err}");
            self.set_toast(format!("Could not save settings: {err}"));
        }
    }

    /// Saves ONLY metadata/device/bypass changes to disk while keeping any unsaved
    /// dashboard effect tweaks untouched inside the saved file.
    pub fn save_profile_metadata_only(&mut self) {
        let mut to_save = self.profile.clone();
        to_save.chain = self.saved_chain.clone();
        to_save.chain.master_bypass = self.profile.chain.master_bypass;
        if let Err(err) = to_save.save() {
            tracing::warn!("Failed to save settings: {err}");
            self.set_toast(format!("Could not save settings: {err}"));
        }
    }

    pub fn save_dashboard_changes(&mut self) {
        self.saved_chain = self.profile.chain.clone();
        self.profile.ai_preference = self.profile.chain.advanced.ai.preference;
        self.save_profile();
        self.set_toast("Changes saved");
    }

    pub fn revert_unsaved_changes(&mut self) {
        let bypass = self.profile.chain.master_bypass;
        self.profile.chain = self.saved_chain.clone();
        self.profile.chain.master_bypass = bypass;
        self.profile.ai_preference = self.profile.chain.advanced.ai.preference;
        self.push_params_to_engine();
        self.set_toast("Reverted unsaved changes");
    }

    pub fn reset_to_calibrated_setup(&mut self) {
        if let Some(cal) = self.profile.calibrated_chain.clone() {
            let bypass = self.profile.chain.master_bypass;
            let pref = self.profile.chain.advanced.ai.preference;
            self.profile.chain = cal;
            self.profile.chain.master_bypass = bypass;
            self.profile.chain.advanced.ai.preference = pref;
            self.push_params_to_engine();
            self.set_toast("Loaded calibrated setup values (click Save to keep)");
        }
    }

    pub fn reset_to_hardware_baseline(&mut self) {
        let bypass = self.profile.chain.master_bypass;
        let pref = self.profile.chain.advanced.ai.preference;
        let baseline = self.catalog.compute_baseline(&self.profile.hardware);
        self.profile.chain = baseline.params;
        self.profile.chain.master_bypass = bypass;
        self.profile.chain.advanced.ai.preference = pref;
        self.push_params_to_engine();
        self.set_toast("Loaded mic baseline preset (click Save to keep)");
    }

    pub fn refresh_devices_silently(&mut self) {
        self.devices = discover_devices();
    }

    pub fn sync_reconnected_input_device(&mut self, status: &EngineStatus) -> bool {
        if !status.input_active
            || (self.profile.input_device_id.is_none() && self.profile.input_device_name.is_none())
        {
            return false;
        }
        if let (Some(active_id), Some(active_name)) =
            (&status.active_input_id, &status.active_input_name)
        {
            if self.profile.input_device_id.as_deref() != Some(active_id.as_str())
                || self.profile.input_device_name.as_deref() != Some(active_name.as_str())
            {
                self.profile.input_device_id = Some(active_id.clone());
                self.profile.input_device_name = Some(active_name.clone());
                self.save_profile_metadata_only();
                return true;
            }
        }
        false
    }

    fn cancel_active_wizard_recording_on_disconnect(&mut self) -> bool {
        if self.gain_checking
            || self.recording_silence
            || self.typing_active
            || self.recording_speech
        {
            self.gain_checking = false;
            self.recording_silence = false;
            self.silence_started_at = None;
            self.typing_active = false;
            self.typing_started_at = None;
            self.typing_input.clear();
            self.recording_speech = false;
            self.speech_started_at = None;
            let _ = self
                .engine
                .commands
                .try_send(EngineCommand::SetCaptureMode(CaptureMode::Idle));
            return true;
        }
        false
    }

    pub fn rescan_devices(&mut self) {
        self.devices = discover_devices();
        self.auto_select_devices_if_missing();
        self.set_toast(format!(
            "Found {} mic(s), {} output(s)",
            self.devices.inputs.len(),
            self.devices.outputs.len()
        ));
    }

    fn auto_select_devices_if_missing(&mut self) {
        if self.profile.input_device_id.is_none() {
            if let Some(dev) = self
                .devices
                .inputs
                .iter()
                .find(|d| d.is_default)
                .or_else(|| self.devices.inputs.first())
            {
                self.profile.input_device_id = Some(dev.id.clone());
                self.profile.input_device_name = Some(dev.name.clone());
                let _ = self.engine.commands.try_send(EngineCommand::SetInputDevice {
                    id: Some(dev.id.clone()),
                    name: Some(dev.name.clone()),
                });
            }
        }
        if self.profile.output_device_id.is_none() {
            if let Some(vc_id) = self.devices.detected_virtual_cable_id.clone() {
                if let Some(dev) = self.devices.outputs.iter().find(|d| d.id == vc_id) {
                    self.profile.output_device_id = Some(dev.id.clone());
                    self.profile.output_device_name = Some(dev.name.clone());
                    let _ = self
                        .engine
                        .commands
                        .try_send(EngineCommand::SetOutputDevice(Some(dev.id.clone())));
                }
            }
        }
    }

    pub fn select_input_device(&mut self, id: String, name: String) {
        self.profile.input_device_id = Some(id.clone());
        self.profile.input_device_name = Some(name.clone());
        self.saw_input_disconnect = false;
        let _ = self.engine.commands.try_send(EngineCommand::SetInputDevice {
            id: Some(id),
            name: Some(name),
        });
        self.open_popover = None;
        self.save_profile();
    }

    pub fn select_output_device(&mut self, id: Option<String>, name: Option<String>) {
        self.profile.output_device_id = id.clone();
        self.profile.output_device_name = name;
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetOutputDevice(id));
        self.open_popover = None;
        self.save_profile();
    }

    pub fn select_monitor_device(&mut self, id: Option<String>, name: Option<String>) {
        self.profile.monitor_device_id = id.clone();
        self.profile.monitor_device_name = name;
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetMonitorDevice(id));
        self.save_profile();
    }

    pub fn toggle_master_bypass(&mut self) {
        self.profile.chain.master_bypass = !self.profile.chain.master_bypass;
        self.engine.update_params(self.profile.chain.clone());
        self.tray
            .set_bypass_checked(self.profile.chain.master_bypass);
        self.save_profile_metadata_only();
    }

    pub fn toggle_live_monitor(&mut self) {
        self.live_monitor = !self.live_monitor;
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetLiveMonitor(self.live_monitor));
    }

    pub fn set_ai_preference(&mut self, pref: AiBackendPreference) {
        self.profile.chain.advanced.ai.preference = pref;
        self.wizard_chain_draft.advanced.ai.preference = pref;
        if self.screen == AppScreen::Wizard {
            self.profile.ai_preference = pref;
        }
        self.push_params_to_engine();
        self.engine_status = self.engine.status();
    }

    pub fn toggle_start_with_windows(&mut self) {
        let target = !self.autostart_active;
        match autostart::set_enabled(target) {
            Ok(()) => {
                self.autostart_active = target;
                self.profile.start_with_windows = target;
                self.save_profile();
                self.set_toast(if target {
                    "MagicMic will start minimized with Windows"
                } else {
                    "Start with Windows disabled"
                });
            }
            Err(err) => {
                self.set_toast(format!("Autostart update failed: {err}"));
            }
        }
    }

    pub fn dismiss_first_launch_modal(&mut self) {
        self.show_first_launch_modal = false;
        self.profile.onboarding_prompt_seen = true;
        self.save_profile();
    }

    pub fn accept_first_launch_guided_setup(&mut self) {
        self.show_first_launch_modal = false;
        self.profile.onboarding_prompt_seen = true;
        self.save_profile();
        self.open_wizard();
    }

    pub fn open_wizard(&mut self) {
        self.show_first_launch_modal = false;
        self.open_popover = None;
        self.screen = AppScreen::Wizard;
        self.wizard_step = WizardStep::Hardware;
        self.wizard_hardware = self.profile.hardware.clone();

        // Auto-detect USB mic if user hasn't picked a specific mic yet.
        if self.wizard_hardware.mic_id.is_none() {
            if let Some(dev_id) = &self.profile.input_device_id {
                if let Some(dev) = self.devices.inputs.iter().find(|d| &d.id == dev_id) {
                    if let Some(suggested) = &dev.suggested_mic_id {
                        if let Some(mic) = self.catalog.mic_by_id(suggested) {
                            self.wizard_hardware.mic_id = Some(mic.id.clone());
                            self.wizard_hardware.archetype = mic.archetype;
                        }
                    }
                }
            }
        }

        let baseline = self.catalog.compute_baseline(&self.wizard_hardware);
        self.wizard_baseline_notes = baseline.notes;
        self.wizard_chain_draft = baseline.params;
        self.wizard_chain_draft.advanced.ai.preference = self.profile.ai_preference;
        self.gain_checking = false;
        self.gain_report = None;
        self.recording_silence = false;
        self.typing_input.clear();
        self.typing_active = false;
        self.typing_started_at = None;
        self.typing_finished_at = None;
        self.typing_report = None;
        self.recording_speech = false;
        self.audition_playing = false;
        self.eq_taste = EqTasteChoice::Calibrated;
        self.wizard_advanced_open = false;
        self.mic_search_focused = false;
    }

    pub fn cancel_wizard(&mut self) {
        self.stop_all_capture_and_audition();
        self.screen = AppScreen::Dashboard;
        self.engine.update_params(self.profile.chain.clone());
    }

    pub fn finish_wizard_and_save(&mut self) {
        self.stop_all_capture_and_audition();
        self.profile.hardware = self.wizard_hardware.clone();
        self.profile.chain = self.wizard_chain_draft.clone();
        self.profile.chain.master_bypass = false;
        self.profile.calibrated_chain = Some(self.profile.chain.clone());
        self.profile.ai_preference = self.profile.chain.advanced.ai.preference;
        self.profile.calibration_completed = true;
        self.profile.onboarding_prompt_seen = true;
        self.saved_chain = self.profile.chain.clone();
        self.screen = AppScreen::Dashboard;
        self.engine.update_params(self.profile.chain.clone());
        self.tray.set_bypass_checked(false);
        self.save_profile();
        self.set_toast("Setup applied & saved");
    }

    fn stop_all_capture_and_audition(&mut self) {
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetCaptureMode(CaptureMode::Idle));
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetAuditionPlaying(false));
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetAuditionEqAbOverride(None));
        self.gain_checking = false;
        self.recording_silence = false;
        self.typing_active = false;
        self.recording_speech = false;
        self.audition_playing = false;
        self.audition_started_at = None;
    }

    pub fn select_wizard_mic(&mut self, mic_id: Option<String>, archetype: MicArchetype) {
        self.wizard_hardware.mic_id = mic_id;
        self.wizard_hardware.archetype = archetype;
        let baseline = self.catalog.compute_baseline(&self.wizard_hardware);
        self.wizard_baseline_notes = baseline.notes;
        self.wizard_chain_draft = baseline.params;
        self.wizard_chain_draft.advanced.ai.preference = self.profile.ai_preference;
        self.push_params_to_engine();
    }

    pub fn set_wizard_interface(&mut self, kind: InterfaceKind) {
        self.wizard_hardware.interface.kind = kind;
        let baseline = self.catalog.compute_baseline(&self.wizard_hardware);
        self.wizard_baseline_notes = baseline.notes;
        self.wizard_chain_draft = baseline.params;
        self.wizard_chain_draft.advanced.ai.preference = self.profile.ai_preference;
        self.push_params_to_engine();
    }

    pub fn toggle_wizard_inline_preamp(&mut self) {
        self.wizard_hardware.interface.has_inline_preamp =
            !self.wizard_hardware.interface.has_inline_preamp;
        let baseline = self.catalog.compute_baseline(&self.wizard_hardware);
        self.wizard_baseline_notes = baseline.notes;
        self.wizard_chain_draft = baseline.params;
        self.wizard_chain_draft.advanced.ai.preference = self.profile.ai_preference;
        self.push_params_to_engine();
    }

    pub fn set_wizard_step(&mut self, step: WizardStep) {
        self.wizard_step = step;
        if step.has_audition_bar() {
            self.set_audition_choice(AuditionChoice::AfterStep);
        } else {
            let _ = self
                .engine
                .commands
                .try_send(EngineCommand::SetAuditionPlaying(false));
            self.audition_playing = false;
            self.audition_started_at = None;
        }
        if step != WizardStep::TuneEqDeEsser {
            let _ = self
                .engine
                .commands
                .try_send(EngineCommand::SetAuditionEqAbOverride(None));
        }
        self.push_params_to_engine();
    }

    pub fn set_audition_choice(&mut self, choice: AuditionChoice) {
        self.audition_choice = choice;
        let tap = tap_for_choice(self.wizard_step, choice);
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetAuditionTap(tap));
    }

    pub fn toggle_audition_playing(&mut self) {
        if self.speech_buffer.is_none() {
            self.set_toast("Record a speech sample in Step 2d first");
            return;
        }
        self.audition_playing = !self.audition_playing;
        self.audition_started_at = if self.audition_playing {
            Some(Instant::now())
        } else {
            None
        };
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetAuditionPlaying(self.audition_playing));
    }

    pub fn audition_progress(&self) -> f32 {
        if !self.audition_playing {
            return 0.0;
        }
        let Some(buf) = &self.speech_buffer else {
            return 0.0;
        };
        let dur_secs = (buf.len() as f32 / 48_000.0).max(0.25);
        let Some(started) = self.audition_started_at else {
            return 0.0;
        };
        (started.elapsed().as_secs_f32() % dur_secs) / dur_secs
    }

    pub fn set_eq_taste(&mut self, choice: EqTasteChoice) {
        self.eq_taste = choice;
        let Some(cal) = &self.calibration_result else {
            return;
        };
        let override_gains = match choice {
            EqTasteChoice::Calibrated => None,
            EqTasteChoice::OptionA => Some(cal.eq_taste_pair.option_a_gains_db),
            EqTasteChoice::OptionB => Some(cal.eq_taste_pair.option_b_gains_db),
        };
        if let Some(gains) = override_gains {
            self.wizard_chain_draft.eq_baseline_gains_db = gains;
            self.wizard_chain_draft.overrides.eq = false;
            self.wizard_chain_draft.apply_simple_controls();
            self.push_params_to_engine();
        } else {
            self.wizard_chain_draft.eq_baseline_gains_db = cal.params.eq_baseline_gains_db;
            self.wizard_chain_draft.overrides.eq = false;
            self.wizard_chain_draft.apply_simple_controls();
            self.push_params_to_engine();
        }
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetAuditionEqAbOverride(override_gains));
    }

    fn take_captured_buffer_now(&self) -> Vec<f32> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::TakeCapturedBuffer { reply: tx });
        rx.recv_timeout(Duration::from_millis(250))
            .unwrap_or_default()
    }

    pub fn toggle_gain_check(&mut self) {
        if self.gain_checking {
            self.gain_checking = false;
            let _ = self
                .engine
                .commands
                .try_send(EngineCommand::SetCaptureMode(CaptureMode::Idle));
            let buf = self.take_captured_buffer_now();
            self.gain_report = Some(analyze_gain_check(&buf));
        } else {
            self.gain_checking = true;
            self.gain_report = None;
            let _ = self
                .engine
                .commands
                .try_send(EngineCommand::SetCaptureMode(CaptureMode::RecordingSpeech));
        }
    }

    pub fn start_silence_capture(&mut self) {
        self.recording_silence = true;
        self.silence_started_at = Some(Instant::now());
        self.silence_report = None;
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetCaptureMode(CaptureMode::RecordingSilence));
    }

    pub fn finish_silence_capture(&mut self) {
        if !self.recording_silence {
            return;
        }
        self.recording_silence = false;
        self.silence_started_at = None;
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetCaptureMode(CaptureMode::Idle));
        let buf = self.take_captured_buffer_now();
        self.silence_report = Some(analyze_silence(&buf));
    }

    pub fn toggle_speech_capture(&mut self) {
        if self.recording_speech {
            self.recording_speech = false;
            self.speech_started_at = None;
            let _ = self
                .engine
                .commands
                .try_send(EngineCommand::SetCaptureMode(CaptureMode::Idle));
            let buf = self.take_captured_buffer_now();
            self.apply_speech_buffer(buf);
        } else {
            self.recording_speech = true;
            self.speech_started_at = Some(Instant::now());
            let _ = self
                .engine
                .commands
                .try_send(EngineCommand::SetCaptureMode(CaptureMode::RecordingSpeech));
        }
    }

    pub fn current_typing_prompt(&self) -> &'static str {
        TYPING_PROMPTS[self.typing_prompt_index % TYPING_PROMPTS.len()]
    }

    pub fn reset_typing_test(&mut self) {
        self.typing_input.clear();
        self.typing_active = false;
        self.typing_started_at = None;
        self.typing_finished_at = None;
        self.typing_report = None;
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetCaptureMode(CaptureMode::Idle));
    }

    pub fn cycle_typing_prompt(&mut self) {
        self.typing_prompt_index = (self.typing_prompt_index + 1) % TYPING_PROMPTS.len();
        self.reset_typing_test();
    }

    pub fn start_typing_test(&mut self) {
        self.typing_input.clear();
        self.typing_active = true;
        self.typing_started_at = Some(Instant::now());
        self.typing_finished_at = None;
        self.typing_report = None;
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetCaptureMode(CaptureMode::RecordingTyping));
    }

    pub fn handle_typing_char(&mut self, ch: char) {
        if !self.typing_active && self.typing_finished_at.is_none() {
            self.start_typing_test();
        }
        if !self.typing_active {
            return;
        }
        let target_len = self.current_typing_prompt().chars().count();
        if self.typing_input.chars().count() < target_len {
            self.typing_input.push(ch);
        }
        if self.typing_input.chars().count() >= target_len {
            self.finish_typing_test();
        }
    }

    pub fn handle_typing_backspace(&mut self) {
        if self.typing_active {
            self.typing_input.pop();
        }
    }

    pub fn finish_typing_test(&mut self) {
        if !self.typing_active {
            return;
        }
        self.typing_active = false;
        self.typing_finished_at = Some(Instant::now());
        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetCaptureMode(CaptureMode::Idle));
        let buf = self.take_captured_buffer_now();
        let silence = self
            .silence_report
            .clone()
            .unwrap_or_else(|| analyze_silence(&[]));
        self.typing_report = Some(analyze_typing(&buf, &silence));
    }

    pub fn typing_wpm(&self) -> f32 {
        let Some(started) = self.typing_started_at else {
            return 0.0;
        };
        let elapsed = self
            .typing_finished_at
            .unwrap_or_else(Instant::now)
            .duration_since(started)
            .as_secs_f32()
            .max(0.25);
        let chars = self.typing_input.chars().count() as f32;
        (chars / 5.0) / (elapsed / 60.0)
    }

    pub fn typing_accuracy(&self) -> f32 {
        if self.typing_input.is_empty() {
            return 100.0;
        }
        let prompt = self.current_typing_prompt();
        let mut total = 0usize;
        let mut correct = 0usize;
        for (typed, expected) in self.typing_input.chars().zip(prompt.chars()) {
            total += 1;
            if typed == expected {
                correct += 1;
            }
        }
        if total == 0 {
            100.0
        } else {
            (correct as f32 / total as f32) * 100.0
        }
    }

    fn apply_speech_buffer(&mut self, buf: Vec<f32>) {
        let silence = self
            .silence_report
            .clone()
            .unwrap_or_else(|| analyze_silence(&[]));
        let speech = analyze_speech(&buf, &silence);
        let cal = calibrate_chain_with_typing(
            &self.wizard_chain_draft,
            &silence,
            self.typing_report.as_ref(),
            &speech,
        );

        self.speech_waveform = Arc::new(downsample_waveform(&buf, 96));
        let arc_buf = Arc::new(buf);
        self.speech_buffer = Some(arc_buf.clone());
        self.speech_report = Some(speech);
        self.wizard_chain_draft = cal.params.clone();
        self.wizard_chain_draft.advanced.ai.preference = self.profile.ai_preference;
        self.calibration_result = Some(cal);
        self.eq_taste = EqTasteChoice::Calibrated;

        let _ = self
            .engine
            .commands
            .try_send(EngineCommand::SetAuditionBuffer(Some(arc_buf)));
        self.push_params_to_engine();
    }

    pub fn reset_eq_to_baseline(&mut self) {
        let p = self.active_params_mut();
        p.simple.eq_warmth = 0.0;
        p.simple.eq_clarity = 0.0;
        p.simple.eq_brightness = 0.0;
        p.reset_stage_override(StageId::Eq);
        self.push_params_to_engine();
    }

    pub fn apply_slider_norm(&mut self, key: SliderKey, norm: f32) {
        let n = norm.clamp(0.0, 1.0);
        let p = self.active_params_mut();

        match key {
            SliderKey::Denoise => {
                p.simple.denoise_strength = n;
                p.overrides.ai = false;
                p.apply_simple_controls();
            }
            SliderKey::Dereverb => {
                p.simple.dereverb_strength = n;
                p.overrides.ai = false;
                p.apply_simple_controls();
            }
            SliderKey::GateSensitivity => {
                p.simple.gate_sensitivity = n;
                p.overrides.gate = false;
                p.apply_simple_controls();
            }
            SliderKey::EqWarmth => {
                p.simple.eq_warmth = n * 2.0 - 1.0;
                p.overrides.eq = false;
                p.apply_simple_controls();
            }
            SliderKey::EqClarity => {
                p.simple.eq_clarity = n * 2.0 - 1.0;
                p.overrides.eq = false;
                p.apply_simple_controls();
            }
            SliderKey::EqBrightness => {
                p.simple.eq_brightness = n * 2.0 - 1.0;
                p.overrides.eq = false;
                p.apply_simple_controls();
            }
            SliderKey::DeEssAmount => {
                p.simple.deess_amount = n;
                p.overrides.deesser = false;
                p.apply_simple_controls();
            }
            SliderKey::CompEvenness => {
                p.simple.comp_evenness = n;
                p.overrides.compressor = false;
                p.apply_simple_controls();
            }
            SliderKey::OutputGain => {
                p.simple.output_gain_db = n * 24.0 - 12.0;
                p.overrides.compressor = false;
                p.apply_simple_controls();
            }
            SliderKey::HpfCutoff => {
                p.advanced.hpf.cutoff_hz = 40.0 + n * 160.0;
                p.overrides.hpf = true;
            }
            SliderKey::GateOpen => {
                p.advanced.gate.open_threshold_db = -68.0 + n * 50.0;
                p.overrides.gate = true;
            }
            SliderKey::GateClose => {
                p.advanced.gate.close_threshold_db = -75.0 + n * 55.0;
                p.overrides.gate = true;
            }
            SliderKey::GateAttack => {
                p.advanced.gate.attack_ms = 0.5 + n * 49.5;
                p.overrides.gate = true;
            }
            SliderKey::GateHold => {
                p.advanced.gate.hold_ms = n * 500.0;
                p.overrides.gate = true;
            }
            SliderKey::GateRelease => {
                p.advanced.gate.release_ms = 10.0 + n * 490.0;
                p.overrides.gate = true;
            }
            SliderKey::GateRange => {
                p.advanced.gate.range_db = -60.0 + n * 54.0;
                p.overrides.gate = true;
            }
            SliderKey::EqBandFreq(i) if i < 5 => {
                let min_f = 40.0_f32.ln();
                let max_f = 16_000.0_f32.ln();
                p.advanced.eq.bands[i].freq_hz = (min_f + n * (max_f - min_f)).exp();
                p.overrides.eq = true;
            }
            SliderKey::EqBandGain(i) if i < 5 => {
                p.advanced.eq.bands[i].gain_db = n * 24.0 - 12.0;
                p.overrides.eq = true;
            }
            SliderKey::EqBandQ(i) if i < 5 => {
                p.advanced.eq.bands[i].q = 0.3 + n * 7.7;
                p.overrides.eq = true;
            }
            SliderKey::DeEssCenter => {
                p.advanced.deesser.center_hz = 3500.0 + n * 6500.0;
                p.overrides.deesser = true;
            }
            SliderKey::DeEssQ => {
                p.advanced.deesser.q = 0.5 + n * 5.5;
                p.overrides.deesser = true;
            }
            SliderKey::DeEssThresh => {
                p.advanced.deesser.threshold_db = -42.0 + n * 36.0;
                p.overrides.deesser = true;
            }
            SliderKey::DeEssMaxCut => {
                p.advanced.deesser.max_cut_db = n * 16.0;
                p.overrides.deesser = true;
            }
            SliderKey::CompThresh => {
                p.advanced.compressor.threshold_db = -40.0 + n * 36.0;
                p.overrides.compressor = true;
            }
            SliderKey::CompRatio => {
                p.advanced.compressor.ratio = 1.0 + n * 11.0;
                p.overrides.compressor = true;
            }
            SliderKey::CompKnee => {
                p.advanced.compressor.knee_db = n * 18.0;
                p.overrides.compressor = true;
            }
            SliderKey::CompAttack => {
                p.advanced.compressor.attack_ms = 0.5 + n * 59.5;
                p.overrides.compressor = true;
            }
            SliderKey::CompRelease => {
                p.advanced.compressor.release_ms = 15.0 + n * 485.0;
                p.overrides.compressor = true;
            }
            SliderKey::CompMakeup => {
                p.advanced.compressor.makeup_gain_db = -6.0 + n * 24.0;
                p.overrides.compressor = true;
            }
            SliderKey::LimiterCeiling => {
                p.advanced.limiter.ceiling_db = -6.0 + n * 6.0;
                p.overrides.limiter = true;
            }
            _ => {}
        }

        self.push_params_to_engine();
    }

    pub fn slider_norm(&self, key: SliderKey) -> f32 {
        let p = self.active_params();
        match key {
            SliderKey::Denoise => p.simple.denoise_strength,
            SliderKey::Dereverb => p.simple.dereverb_strength,
            SliderKey::GateSensitivity => p.simple.gate_sensitivity,
            SliderKey::EqWarmth => (p.simple.eq_warmth + 1.0) * 0.5,
            SliderKey::EqClarity => (p.simple.eq_clarity + 1.0) * 0.5,
            SliderKey::EqBrightness => (p.simple.eq_brightness + 1.0) * 0.5,
            SliderKey::DeEssAmount => p.simple.deess_amount,
            SliderKey::CompEvenness => p.simple.comp_evenness,
            SliderKey::OutputGain => (p.simple.output_gain_db + 12.0) / 24.0,
            SliderKey::HpfCutoff => (p.advanced.hpf.cutoff_hz - 40.0) / 160.0,
            SliderKey::GateOpen => (p.advanced.gate.open_threshold_db + 68.0) / 50.0,
            SliderKey::GateClose => (p.advanced.gate.close_threshold_db + 75.0) / 55.0,
            SliderKey::GateAttack => (p.advanced.gate.attack_ms - 0.5) / 49.5,
            SliderKey::GateHold => p.advanced.gate.hold_ms / 500.0,
            SliderKey::GateRelease => (p.advanced.gate.release_ms - 10.0) / 490.0,
            SliderKey::GateRange => (p.advanced.gate.range_db + 60.0) / 54.0,
            SliderKey::EqBandFreq(i) if i < 5 => {
                let min_f = 40.0_f32.ln();
                let max_f = 16_000.0_f32.ln();
                (p.advanced.eq.bands[i].freq_hz.max(40.0).ln() - min_f) / (max_f - min_f)
            }
            SliderKey::EqBandGain(i) if i < 5 => (p.advanced.eq.bands[i].gain_db + 12.0) / 24.0,
            SliderKey::EqBandQ(i) if i < 5 => (p.advanced.eq.bands[i].q - 0.3) / 7.7,
            SliderKey::DeEssCenter => (p.advanced.deesser.center_hz - 3500.0) / 6500.0,
            SliderKey::DeEssQ => (p.advanced.deesser.q - 0.5) / 5.5,
            SliderKey::DeEssThresh => (p.advanced.deesser.threshold_db + 42.0) / 36.0,
            SliderKey::DeEssMaxCut => p.advanced.deesser.max_cut_db / 16.0,
            SliderKey::CompThresh => (p.advanced.compressor.threshold_db + 40.0) / 36.0,
            SliderKey::CompRatio => (p.advanced.compressor.ratio - 1.0) / 11.0,
            SliderKey::CompKnee => p.advanced.compressor.knee_db / 18.0,
            SliderKey::CompAttack => (p.advanced.compressor.attack_ms - 0.5) / 59.5,
            SliderKey::CompRelease => (p.advanced.compressor.release_ms - 15.0) / 485.0,
            SliderKey::CompMakeup => (p.advanced.compressor.makeup_gain_db + 6.0) / 24.0,
            SliderKey::LimiterCeiling => (p.advanced.limiter.ceiling_db + 6.0) / 6.0,
            _ => 0.0,
        }
        .clamp(0.0, 1.0)
    }

    pub fn open_url(url: &str) {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new("cmd")
                .args(["/C", "start", "", url])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = url;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wizard_step_navigation_covers_all_steps_cleanly() {
        // Default streamlined flow jumps straight from Step 2d to Review & Apply.
        let mut s = WizardStep::Hardware;
        let main_flow = [
            WizardStep::Hardware,
            WizardStep::CaptureGain,
            WizardStep::CaptureSilence,
            WizardStep::CaptureTyping,
            WizardStep::CaptureSpeech,
            WizardStep::Finish,
        ];
        for e in main_flow {
            assert_eq!(s, e);
            s = s.next();
        }
        assert_eq!(s, WizardStep::Finish);
        assert_eq!(WizardStep::Finish.prev(), WizardStep::CaptureSpeech);
        assert_eq!(WizardStep::Hardware.prev(), WizardStep::Hardware);
        assert_eq!(WizardStep::Hardware.stepper_index(), 0);
        assert_eq!(WizardStep::CaptureGain.stepper_index(), 1);
        assert_eq!(WizardStep::CaptureSilence.stepper_index(), 1);
        assert_eq!(WizardStep::CaptureTyping.stepper_index(), 1);
        assert_eq!(WizardStep::CaptureSpeech.stepper_index(), 1);
        assert_eq!(WizardStep::Finish.stepper_index(), 2);

        // Optional Advanced Fine-Tune loop starts at TuneNoise and returns to Finish.
        let mut t = WizardStep::TuneNoise;
        let adv_flow = [
            WizardStep::TuneNoise,
            WizardStep::TuneGate,
            WizardStep::TuneEqDeEsser,
            WizardStep::TuneCompressor,
            WizardStep::Finish,
        ];
        for e in adv_flow {
            assert_eq!(t, e);
            t = t.next();
        }
        assert_eq!(WizardStep::TuneNoise.prev(), WizardStep::Finish);
        assert!(WizardStep::TuneNoise.is_advanced_tune());
        assert!(!WizardStep::Finish.is_advanced_tune());
        assert_eq!(WizardStep::TuneEqDeEsser.advanced_tune_index(), Some(2));
        assert!(!WizardStep::Hardware.has_audition_bar());
        assert!(WizardStep::TuneEqDeEsser.has_audition_bar());
        assert!(WizardStep::Finish.has_audition_bar());
    }

    #[test]
    fn audition_tap_mapping_matches_signal_flow_stages() {
        assert_eq!(
            tap_for_choice(WizardStep::TuneNoise, AuditionChoice::Unfiltered),
            AuditionTap::Unfiltered
        );
        assert_eq!(
            tap_for_choice(WizardStep::TuneNoise, AuditionChoice::BeforeStep),
            AuditionTap::BeforeStage(StageId::Hpf)
        );
        assert_eq!(
            tap_for_choice(WizardStep::TuneNoise, AuditionChoice::AfterStep),
            AuditionTap::AfterStage(StageId::AiEnhance)
        );
        assert_eq!(
            tap_for_choice(WizardStep::TuneGate, AuditionChoice::BeforeStep),
            AuditionTap::BeforeStage(StageId::Gate)
        );
        assert_eq!(
            tap_for_choice(WizardStep::TuneGate, AuditionChoice::AfterStep),
            AuditionTap::AfterStage(StageId::Gate)
        );
        assert_eq!(
            tap_for_choice(WizardStep::TuneEqDeEsser, AuditionChoice::BeforeStep),
            AuditionTap::BeforeStage(StageId::Eq)
        );
        assert_eq!(
            tap_for_choice(WizardStep::TuneEqDeEsser, AuditionChoice::AfterStep),
            AuditionTap::AfterStage(StageId::DeEsser)
        );
        assert_eq!(
            tap_for_choice(WizardStep::TuneCompressor, AuditionChoice::BeforeStep),
            AuditionTap::BeforeStage(StageId::Compressor)
        );
        assert_eq!(
            tap_for_choice(WizardStep::TuneCompressor, AuditionChoice::AfterStep),
            AuditionTap::AfterStage(StageId::Limiter)
        );
        assert_eq!(
            tap_for_choice(WizardStep::Finish, AuditionChoice::BeforeStep),
            AuditionTap::Unfiltered
        );
        assert_eq!(
            tap_for_choice(WizardStep::Finish, AuditionChoice::AfterStep),
            AuditionTap::AfterStage(StageId::Limiter)
        );
    }
}

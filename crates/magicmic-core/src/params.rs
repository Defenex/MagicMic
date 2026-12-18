use serde::{Deserialize, Serialize};

/// Canonical processing stages in signal-flow order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StageId {
    Hpf,
    AiEnhance,
    Gate,
    Eq,
    DeEsser,
    Compressor,
    Limiter,
}

impl StageId {
    pub const ALL: [StageId; 7] = [
        StageId::Hpf,
        StageId::AiEnhance,
        StageId::Gate,
        StageId::Eq,
        StageId::DeEsser,
        StageId::Compressor,
        StageId::Limiter,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            StageId::Hpf => "High-Pass Filter",
            StageId::AiEnhance => "AI Noise & Echo",
            StageId::Gate => "Noise Gate",
            StageId::Eq => "Voice EQ",
            StageId::DeEsser => "De-Esser",
            StageId::Compressor => "Compressor",
            StageId::Limiter => "Limiter",
        }
    }
}

/// Tap point used by the Guided Setup audition player for A/B/C comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AuditionTap {
    Unfiltered,
    BeforeStage(StageId),
    AfterStage(StageId),
}

impl Default for AuditionTap {
    fn default() -> Self {
        Self::AfterStage(StageId::Limiter)
    }
}

/// Runtime AI backend currently active in the DSP chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum AiBackendId {
    Bypass = 0,
    #[default]
    DeepFilterNet = 1,
    NvidiaMaxine = 2,
}

impl AiBackendId {
    pub fn from_u8(v: u8) -> Self {
        match v {
            2 => AiBackendId::NvidiaMaxine,
            1 => AiBackendId::DeepFilterNet,
            _ => AiBackendId::Bypass,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            AiBackendId::NvidiaMaxine => "NVIDIA Maxine RTX",
            AiBackendId::DeepFilterNet => "DeepFilterNet CPU",
            AiBackendId::Bypass => "Bypassed",
        }
    }
}

/// User preference for AI noise/echo engine selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AiBackendPreference {
    #[default]
    Auto,
    NvidiaMaxine,
    DeepFilterNet,
}

impl AiBackendPreference {
    pub fn display_name(self) -> &'static str {
        match self {
            AiBackendPreference::Auto => "Auto (Prefer RTX Maxine)",
            AiBackendPreference::NvidiaMaxine => "NVIDIA Maxine (RTX)",
            AiBackendPreference::DeepFilterNet => "DeepFilterNet (CPU)",
        }
    }
}

/// Discovery status of the optional NVIDIA Maxine Audio Effects redistributable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MaxineStatus {
    Available { dll_path: String },
    LoadFailed { dll_path: String, error: String },
    RedistributableMissingOnRtx,
    UnsupportedOrNotFound { reason: String },
}

impl MaxineStatus {
    pub fn is_available(&self) -> bool {
        matches!(self, MaxineStatus::Available { .. })
    }
}

/// High-level perceptual controls presented on the default dashboard and wizard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SimpleControls {
    /// 0.0 (off) ..= 1.0 (maximum background noise suppression).
    pub denoise_strength: f32,
    /// 0.0 (off) ..= 1.0 (maximum room echo / dereverb suppression).
    pub dereverb_strength: f32,
    /// 0.0 (very permissive) ..= 1.0 (aggressive gating).
    pub gate_sensitivity: f32,
    /// -1.0 (thinner) ..= 1.0 (warmer low-end body).
    pub eq_warmth: f32,
    /// -1.0 (relaxed) ..= 1.0 (more vocal presence/clarity).
    pub eq_clarity: f32,
    /// -1.0 (darker/softer) ..= 1.0 (brighter/airier top end).
    pub eq_brightness: f32,
    /// 0.0 (off) ..= 1.0 (strong sibilance taming).
    pub deess_amount: f32,
    /// 0.0 (dynamic/natural) ..= 1.0 (very even broadcast compression).
    pub comp_evenness: f32,
    /// -12.0 ..= 12.0 dB final output trim.
    pub output_gain_db: f32,
}

impl Default for SimpleControls {
    fn default() -> Self {
        Self {
            denoise_strength: 0.55,
            dereverb_strength: 0.30,
            gate_sensitivity: 0.45,
            eq_warmth: 0.15,
            eq_clarity: 0.20,
            eq_brightness: 0.15,
            deess_amount: 0.35,
            comp_evenness: 0.45,
            output_gain_db: 0.0,
        }
    }
}

impl SimpleControls {
    pub fn clamp(&mut self) {
        self.denoise_strength = self.denoise_strength.clamp(0.0, 1.0);
        self.dereverb_strength = self.dereverb_strength.clamp(0.0, 1.0);
        self.gate_sensitivity = self.gate_sensitivity.clamp(0.0, 1.0);
        self.eq_warmth = self.eq_warmth.clamp(-1.0, 1.0);
        self.eq_clarity = self.eq_clarity.clamp(-1.0, 1.0);
        self.eq_brightness = self.eq_brightness.clamp(-1.0, 1.0);
        self.deess_amount = self.deess_amount.clamp(0.0, 1.0);
        self.comp_evenness = self.comp_evenness.clamp(0.0, 1.0);
        self.output_gain_db = self.output_gain_db.clamp(-12.0, 12.0);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HpfParams {
    pub enabled: bool,
    pub cutoff_hz: f32,
    /// Slope order: 2 = 12 dB/oct, 4 = 24 dB/oct.
    pub order: u8,
}

impl Default for HpfParams {
    fn default() -> Self {
        Self {
            enabled: true,
            cutoff_hz: 80.0,
            order: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiParams {
    pub enabled: bool,
    pub denoise_strength: f32,
    pub dereverb_strength: f32,
    pub preference: AiBackendPreference,
}

impl Default for AiParams {
    fn default() -> Self {
        Self {
            enabled: true,
            denoise_strength: 0.55,
            dereverb_strength: 0.30,
            preference: AiBackendPreference::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GateParams {
    pub enabled: bool,
    pub open_threshold_db: f32,
    pub close_threshold_db: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
    /// Maximum attenuation applied when closed (negative dB, e.g., -30.0).
    pub range_db: f32,
}

impl Default for GateParams {
    fn default() -> Self {
        Self {
            enabled: true,
            open_threshold_db: -42.0,
            close_threshold_db: -47.0,
            attack_ms: 4.0,
            hold_ms: 110.0,
            release_ms: 160.0,
            range_db: -30.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EqBandKind {
    LowShelf,
    Peaking,
    HighShelf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqBandParams {
    pub kind: EqBandKind,
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

/// 5-band voice parametric EQ: LowShelf, MudCut, Body, Presence, Air.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqParams {
    pub enabled: bool,
    pub bands: [EqBandParams; 5],
}

impl Default for EqParams {
    fn default() -> Self {
        Self {
            enabled: true,
            bands: [
                EqBandParams {
                    kind: EqBandKind::LowShelf,
                    freq_hz: 120.0,
                    gain_db: 0.5,
                    q: 0.707,
                },
                EqBandParams {
                    kind: EqBandKind::Peaking,
                    freq_hz: 280.0,
                    gain_db: -1.5,
                    q: 1.4,
                },
                EqBandParams {
                    kind: EqBandKind::Peaking,
                    freq_hz: 900.0,
                    gain_db: 0.0,
                    q: 1.0,
                },
                EqBandParams {
                    kind: EqBandKind::Peaking,
                    freq_hz: 3500.0,
                    gain_db: 1.5,
                    q: 1.0,
                },
                EqBandParams {
                    kind: EqBandKind::HighShelf,
                    freq_hz: 10_000.0,
                    gain_db: 1.0,
                    q: 0.707,
                },
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeEsserParams {
    pub enabled: bool,
    pub center_hz: f32,
    pub q: f32,
    pub threshold_db: f32,
    pub max_cut_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

impl Default for DeEsserParams {
    fn default() -> Self {
        Self {
            enabled: true,
            center_hz: 6800.0,
            q: 2.2,
            threshold_db: -24.0,
            max_cut_db: 6.0,
            attack_ms: 1.5,
            release_ms: 45.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompressorParams {
    pub enabled: bool,
    pub threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_gain_db: f32,
}

impl Default for CompressorParams {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_db: -18.0,
            ratio: 3.0,
            knee_db: 6.0,
            attack_ms: 8.0,
            release_ms: 120.0,
            makeup_gain_db: 3.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimiterParams {
    pub enabled: bool,
    pub ceiling_db: f32,
    pub release_ms: f32,
}

impl Default for LimiterParams {
    fn default() -> Self {
        Self {
            enabled: true,
            ceiling_db: -1.0,
            release_ms: 60.0,
        }
    }
}

/// Complete low-level DSP parameters for every stage in `VoiceChain`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AdvancedParams {
    pub hpf: HpfParams,
    pub ai: AiParams,
    pub gate: GateParams,
    pub eq: EqParams,
    pub deesser: DeEsserParams,
    pub compressor: CompressorParams,
    pub limiter: LimiterParams,
}

/// Tracks which stages have manual Advanced tweaks that shouldn't be clobbered
/// when a user drags a Simple perceptual slider.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StageOverrides {
    pub hpf: bool,
    pub ai: bool,
    pub gate: bool,
    pub eq: bool,
    pub deesser: bool,
    pub compressor: bool,
    pub limiter: bool,
}

impl StageOverrides {
    pub fn is_overridden(&self, stage: StageId) -> bool {
        match stage {
            StageId::Hpf => self.hpf,
            StageId::AiEnhance => self.ai,
            StageId::Gate => self.gate,
            StageId::Eq => self.eq,
            StageId::DeEsser => self.deesser,
            StageId::Compressor => self.compressor,
            StageId::Limiter => self.limiter,
        }
    }

    pub fn set(&mut self, stage: StageId, value: bool) {
        match stage {
            StageId::Hpf => self.hpf = value,
            StageId::AiEnhance => self.ai = value,
            StageId::Gate => self.gate = value,
            StageId::Eq => self.eq = value,
            StageId::DeEsser => self.deesser = value,
            StageId::Compressor => self.compressor = value,
            StageId::Limiter => self.limiter = value,
        }
    }
}

/// Dual-layer parameter state consumed lock-free by the real-time DSP thread.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChainParams {
    pub master_bypass: bool,
    pub simple: SimpleControls,
    pub advanced: AdvancedParams,
    /// Baseline 5-band EQ gains (dB) produced by the hardware profile + calibration,
    /// around which the Simple warmth/clarity/brightness sliders apply offsets.
    pub eq_baseline_gains_db: [f32; 5],
    /// Baseline gate open threshold (dB) produced by calibration or hardware preset.
    pub gate_baseline_open_db: f32,
    /// Baseline compressor threshold (dB) produced by calibration or hardware preset.
    pub comp_baseline_threshold_db: f32,
    pub overrides: StageOverrides,
}

impl Default for ChainParams {
    fn default() -> Self {
        let mut p = Self {
            master_bypass: false,
            simple: SimpleControls::default(),
            advanced: AdvancedParams::default(),
            eq_baseline_gains_db: [0.0, -1.5, 0.0, 0.5, 0.5],
            gate_baseline_open_db: -42.0,
            comp_baseline_threshold_db: -18.0,
            overrides: StageOverrides::default(),
        };
        p.apply_simple_controls();
        p
    }
}

impl ChainParams {
    /// Recomputes `advanced` parameters from `simple` controls and calibrated
    /// baselines for every stage that does not currently have an Advanced override.
    pub fn apply_simple_controls(&mut self) {
        self.simple.clamp();

        if !self.overrides.ai {
            self.advanced.ai.denoise_strength = self.simple.denoise_strength;
            self.advanced.ai.dereverb_strength = self.simple.dereverb_strength;
        }

        if !self.overrides.gate {
            // Higher sensitivity raises the threshold so more quiet noise is gated.
            let offset_db = (self.simple.gate_sensitivity - 0.5) * 20.0;
            let open_db = (self.gate_baseline_open_db + offset_db).clamp(-68.0, -18.0);
            self.advanced.gate.open_threshold_db = open_db;
            self.advanced.gate.close_threshold_db = (open_db - 5.0).max(-75.0);
            self.advanced.gate.range_db = -18.0 - self.simple.gate_sensitivity * 24.0;
        }

        if !self.overrides.eq {
            let b = self.eq_baseline_gains_db;
            // Warmth boosts low shelf and gently relaxes mud slightly less.
            self.advanced.eq.bands[0].gain_db = (b[0] + self.simple.eq_warmth * 4.5).clamp(-9.0, 9.0);
            self.advanced.eq.bands[1].gain_db = (b[1] + self.simple.eq_warmth * 1.5 - self.simple.eq_clarity * 1.5).clamp(-9.0, 6.0);
            self.advanced.eq.bands[2].gain_db = (b[2] + self.simple.eq_warmth * 0.5).clamp(-6.0, 6.0);
            self.advanced.eq.bands[3].gain_db = (b[3] + self.simple.eq_clarity * 4.5).clamp(-9.0, 9.0);
            self.advanced.eq.bands[4].gain_db = (b[4] + self.simple.eq_brightness * 5.0).clamp(-9.0, 9.0);
        }

        if !self.overrides.deesser {
            let amt = self.simple.deess_amount;
            self.advanced.deesser.threshold_db = (-12.0 - amt * 22.0).clamp(-40.0, -6.0);
            self.advanced.deesser.max_cut_db = (2.0 + amt * 10.0).clamp(0.0, 14.0);
        }

        if !self.overrides.compressor {
            let ev = self.simple.comp_evenness;
            // More evenness lowers threshold slightly, increases ratio, and adds gentle makeup.
            let threshold = (self.comp_baseline_threshold_db + (0.5 - ev) * 8.0).clamp(-36.0, -6.0);
            self.advanced.compressor.threshold_db = threshold;
            self.advanced.compressor.ratio = (1.5 + ev * 4.5).clamp(1.2, 8.0);
            self.advanced.compressor.makeup_gain_db = (ev * 5.0 + self.simple.output_gain_db).clamp(-12.0, 18.0);
        }
    }

    pub fn stage_enabled(&self, stage: StageId) -> bool {
        match stage {
            StageId::Hpf => self.advanced.hpf.enabled,
            StageId::AiEnhance => self.advanced.ai.enabled,
            StageId::Gate => self.advanced.gate.enabled,
            StageId::Eq => self.advanced.eq.enabled,
            StageId::DeEsser => self.advanced.deesser.enabled,
            StageId::Compressor => self.advanced.compressor.enabled,
            StageId::Limiter => self.advanced.limiter.enabled,
        }
    }

    pub fn set_stage_enabled(&mut self, stage: StageId, enabled: bool) {
        match stage {
            StageId::Hpf => self.advanced.hpf.enabled = enabled,
            StageId::AiEnhance => self.advanced.ai.enabled = enabled,
            StageId::Gate => self.advanced.gate.enabled = enabled,
            StageId::Eq => self.advanced.eq.enabled = enabled,
            StageId::DeEsser => self.advanced.deesser.enabled = enabled,
            StageId::Compressor => self.advanced.compressor.enabled = enabled,
            StageId::Limiter => self.advanced.limiter.enabled = enabled,
        }
    }

    pub fn reset_stage_override(&mut self, stage: StageId) {
        self.overrides.set(stage, false);
        self.apply_simple_controls();
    }

    /// Compares all effect parameters (ignoring `master_bypass`) within float tolerance
    /// for reliable unsaved-changes tracking on the dashboard.
    pub fn approx_eq_effects(&self, other: &Self) -> bool {
        const EPS: f32 = 1e-4;
        let eq_f = |a: f32, b: f32| (a - b).abs() <= EPS;

        eq_f(self.simple.denoise_strength, other.simple.denoise_strength)
            && eq_f(self.simple.dereverb_strength, other.simple.dereverb_strength)
            && eq_f(self.simple.gate_sensitivity, other.simple.gate_sensitivity)
            && eq_f(self.simple.eq_warmth, other.simple.eq_warmth)
            && eq_f(self.simple.eq_clarity, other.simple.eq_clarity)
            && eq_f(self.simple.eq_brightness, other.simple.eq_brightness)
            && eq_f(self.simple.deess_amount, other.simple.deess_amount)
            && eq_f(self.simple.comp_evenness, other.simple.comp_evenness)
            && eq_f(self.simple.output_gain_db, other.simple.output_gain_db)
            && self.advanced.hpf.enabled == other.advanced.hpf.enabled
            && eq_f(self.advanced.hpf.cutoff_hz, other.advanced.hpf.cutoff_hz)
            && self.advanced.hpf.order == other.advanced.hpf.order
            && self.advanced.ai.enabled == other.advanced.ai.enabled
            && eq_f(self.advanced.ai.denoise_strength, other.advanced.ai.denoise_strength)
            && eq_f(self.advanced.ai.dereverb_strength, other.advanced.ai.dereverb_strength)
            && self.advanced.ai.preference == other.advanced.ai.preference
            && self.advanced.gate.enabled == other.advanced.gate.enabled
            && eq_f(self.advanced.gate.open_threshold_db, other.advanced.gate.open_threshold_db)
            && eq_f(self.advanced.gate.close_threshold_db, other.advanced.gate.close_threshold_db)
            && eq_f(self.advanced.gate.attack_ms, other.advanced.gate.attack_ms)
            && eq_f(self.advanced.gate.hold_ms, other.advanced.gate.hold_ms)
            && eq_f(self.advanced.gate.release_ms, other.advanced.gate.release_ms)
            && eq_f(self.advanced.gate.range_db, other.advanced.gate.range_db)
            && self.advanced.eq.enabled == other.advanced.eq.enabled
            && self.advanced.eq.bands.iter().zip(other.advanced.eq.bands.iter()).all(|(a, b)| {
                a.kind == b.kind
                    && eq_f(a.freq_hz, b.freq_hz)
                    && eq_f(a.gain_db, b.gain_db)
                    && eq_f(a.q, b.q)
            })
            && self.advanced.deesser.enabled == other.advanced.deesser.enabled
            && eq_f(self.advanced.deesser.center_hz, other.advanced.deesser.center_hz)
            && eq_f(self.advanced.deesser.q, other.advanced.deesser.q)
            && eq_f(self.advanced.deesser.threshold_db, other.advanced.deesser.threshold_db)
            && eq_f(self.advanced.deesser.max_cut_db, other.advanced.deesser.max_cut_db)
            && eq_f(self.advanced.deesser.attack_ms, other.advanced.deesser.attack_ms)
            && eq_f(self.advanced.deesser.release_ms, other.advanced.deesser.release_ms)
            && self.advanced.compressor.enabled == other.advanced.compressor.enabled
            && eq_f(self.advanced.compressor.threshold_db, other.advanced.compressor.threshold_db)
            && eq_f(self.advanced.compressor.ratio, other.advanced.compressor.ratio)
            && eq_f(self.advanced.compressor.knee_db, other.advanced.compressor.knee_db)
            && eq_f(self.advanced.compressor.attack_ms, other.advanced.compressor.attack_ms)
            && eq_f(self.advanced.compressor.release_ms, other.advanced.compressor.release_ms)
            && eq_f(self.advanced.compressor.makeup_gain_db, other.advanced.compressor.makeup_gain_db)
            && self.advanced.limiter.enabled == other.advanced.limiter.enabled
            && eq_f(self.advanced.limiter.ceiling_db, other.advanced.limiter.ceiling_db)
            && eq_f(self.advanced.limiter.release_ms, other.advanced.limiter.release_ms)
            && self.eq_baseline_gains_db
                .iter()
                .zip(other.eq_baseline_gains_db.iter())
                .all(|(a, b)| eq_f(*a, *b))
            && eq_f(self.gate_baseline_open_db, other.gate_baseline_open_db)
            && eq_f(self.comp_baseline_threshold_db, other.comp_baseline_threshold_db)
            && self.overrides == other.overrides
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_controls_map_monotonically() {
        let mut params = ChainParams::default();

        params.simple.denoise_strength = 0.2;
        params.apply_simple_controls();
        let low_dn = params.advanced.ai.denoise_strength;
        params.simple.denoise_strength = 0.9;
        params.apply_simple_controls();
        assert!(params.advanced.ai.denoise_strength > low_dn);

        params.simple.gate_sensitivity = 0.1;
        params.apply_simple_controls();
        let low_gate = params.advanced.gate.open_threshold_db;
        params.simple.gate_sensitivity = 0.9;
        params.apply_simple_controls();
        assert!(params.advanced.gate.open_threshold_db > low_gate);
        assert!(params.advanced.gate.close_threshold_db < params.advanced.gate.open_threshold_db);

        params.simple.eq_warmth = -0.8;
        params.apply_simple_controls();
        let cold = params.advanced.eq.bands[0].gain_db;
        params.simple.eq_warmth = 0.8;
        params.apply_simple_controls();
        assert!(params.advanced.eq.bands[0].gain_db > cold);

        params.simple.comp_evenness = 0.1;
        params.apply_simple_controls();
        let low_ratio = params.advanced.compressor.ratio;
        params.simple.comp_evenness = 0.9;
        params.apply_simple_controls();
        assert!(params.advanced.compressor.ratio > low_ratio);
    }

    #[test]
    fn stage_override_protects_advanced_tweaks() {
        let mut params = ChainParams::default();
        params.overrides.eq = true;
        params.advanced.eq.bands[0].gain_db = 3.25;
        params.simple.eq_warmth = -1.0;
        params.apply_simple_controls();
        assert!((params.advanced.eq.bands[0].gain_db - 3.25).abs() < 1e-6);

        params.reset_stage_override(StageId::Eq);
        assert!(params.advanced.eq.bands[0].gain_db < 0.0);
    }

    #[test]
    fn approx_eq_effects_ignores_master_bypass_and_detects_changes() {
        let a = ChainParams::default();
        let mut b = a.clone();
        b.master_bypass = true;
        assert!(a.approx_eq_effects(&b));

        b.simple.denoise_strength += 0.00005;
        assert!(a.approx_eq_effects(&b));

        b.simple.denoise_strength += 0.05;
        assert!(!a.approx_eq_effects(&b));
    }
}

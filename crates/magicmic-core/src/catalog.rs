use crate::params::ChainParams;
use serde::{Deserialize, Serialize};

const EMBEDDED_CATALOG: &str = include_str!("../data/hardware_catalog.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MicArchetype {
    DynamicXlr,
    Condenser,
    Headset,
    LaptopWebcam,
}

impl MicArchetype {
    pub const ALL: [MicArchetype; 4] = [
        MicArchetype::DynamicXlr,
        MicArchetype::Condenser,
        MicArchetype::Headset,
        MicArchetype::LaptopWebcam,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            MicArchetype::DynamicXlr => "Dynamic Mic",
            MicArchetype::Condenser => "Condenser Mic",
            MicArchetype::Headset => "Headset / Boom",
            MicArchetype::LaptopWebcam => "Laptop / Webcam",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MicCategory {
    DynamicXlr,
    CondenserXlr,
    Usb,
    Headset,
    LaptopWebcam,
}

impl MicCategory {
    pub fn display_name(self) -> &'static str {
        match self {
            MicCategory::DynamicXlr => "Dynamic XLR",
            MicCategory::CondenserXlr => "Condenser XLR",
            MicCategory::Usb => "USB Mic",
            MicCategory::Headset => "Headset",
            MicCategory::LaptopWebcam => "Laptop / Webcam",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum InterfaceKind {
    #[default]
    UsbDirect,
    Motherboard35mm,
    XlrEntry,
    XlrPro,
}

impl InterfaceKind {
    pub const ALL: [InterfaceKind; 4] = [
        InterfaceKind::UsbDirect,
        InterfaceKind::Motherboard35mm,
        InterfaceKind::XlrEntry,
        InterfaceKind::XlrPro,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            InterfaceKind::UsbDirect => "USB Direct",
            InterfaceKind::Motherboard35mm => "3.5mm PC Jack",
            InterfaceKind::XlrEntry => "Budget XLR Interface",
            InterfaceKind::XlrPro => "Clean Desktop / Pro XLR",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            InterfaceKind::UsbDirect => "USB Direct",
            InterfaceKind::Motherboard35mm => "3.5mm Jack",
            InterfaceKind::XlrEntry => "Budget XLR",
            InterfaceKind::XlrPro => "Desktop / Pro XLR",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            InterfaceKind::UsbDirect => {
                "USB microphone plugged straight into your PC (e.g., Blue Yeti, Elgato Wave:3, HyperX QuadCast, Shure MV7 USB)."
            }
            InterfaceKind::Motherboard35mm => {
                "Headset or mic plugged into a motherboard or case 3.5mm jack (typically has a higher hum and noise floor)."
            }
            InterfaceKind::XlrEntry => {
                "Entry-level XLR interfaces (~45–55 dB gain, noisier near max dial — e.g., Behringer UM2, M-Audio M-Track, Scarlett Gen 1–3)."
            }
            InterfaceKind::XlrPro => {
                "Low-noise desktop & studio XLR interfaces (~58+ dB clean gain — e.g., Audient EVO 4 / iD4, Scarlett 4th Gen, MOTU M2, Wave XLR, GoXLR, SSL 2)."
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InterfaceSelection {
    pub kind: InterfaceKind,
    /// Inline preamp/booster such as Cloudlifter CL-1 or FetHead (+25 dB clean gain).
    pub has_inline_preamp: bool,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HardwareSelection {
    /// Specific mic ID from the catalog, if selected.
    pub mic_id: Option<String>,
    /// Fallback archetype (also populated when a specific mic is chosen).
    pub archetype: MicArchetype,
    pub interface: InterfaceSelection,
}

impl Default for HardwareSelection {
    fn default() -> Self {
        Self {
            mic_id: None,
            archetype: MicArchetype::Condenser,
            interface: InterfaceSelection::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchetypeEntry {
    pub id: MicArchetype,
    pub label: String,
    pub description: String,
    pub hpf_hz: f32,
    pub eq_gains_db: [f32; 5],
    pub denoise: f32,
    pub dereverb: f32,
    pub gate_open_db: f32,
    pub deess_amount: f32,
    pub comp_evenness: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MicEntry {
    pub id: String,
    pub name: String,
    pub brand: String,
    pub category: MicCategory,
    pub archetype: MicArchetype,
    #[serde(default)]
    pub match_tokens: Vec<String>,
    #[serde(default)]
    pub low_sensitivity: bool,
    pub hpf_hz: f32,
    pub eq_gains_db: [f32; 5],
    pub denoise: f32,
    pub dereverb: f32,
    pub gate_open_db: f32,
    pub deess_amount: f32,
    pub comp_evenness: f32,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BaselineResult {
    pub params: ChainParams,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct CatalogFile {
    archetypes: Vec<ArchetypeEntry>,
    mics: Vec<MicEntry>,
}

#[derive(Debug, Clone)]
pub struct HardwareCatalog {
    pub archetypes: Vec<ArchetypeEntry>,
    pub mics: Vec<MicEntry>,
}

impl HardwareCatalog {
    pub fn load_embedded() -> Self {
        let parsed: CatalogFile = toml::from_str(EMBEDDED_CATALOG)
            .expect("embedded hardware_catalog.toml must be valid TOML");
        Self {
            archetypes: parsed.archetypes,
            mics: parsed.mics,
        }
    }

    pub fn mic_by_id(&self, id: &str) -> Option<&MicEntry> {
        self.mics.iter().find(|m| m.id == id)
    }

    pub fn archetype_entry(&self, archetype: MicArchetype) -> Option<&ArchetypeEntry> {
        self.archetypes.iter().find(|a| a.id == archetype)
    }

    /// Case-insensitive substring search across mic name, brand, and category.
    pub fn search_mics(&self, query: &str) -> Vec<&MicEntry> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return self.mics.iter().collect();
        }
        let terms: Vec<&str> = q.split_whitespace().collect();
        self.mics
            .iter()
            .filter(|m| {
                let haystack = format!(
                    "{} {} {}",
                    m.name.to_ascii_lowercase(),
                    m.brand.to_ascii_lowercase(),
                    m.category.display_name().to_ascii_lowercase()
                );
                terms.iter().all(|t| haystack.contains(t))
            })
            .collect()
    }

    /// Matches a Windows WASAPI capture endpoint friendly name to the best
    /// catalog entry (preferring the longest matching token for specificity).
    pub fn suggest_mic_for_device(&self, device_name: &str) -> Option<&MicEntry> {
        let lower = device_name.to_ascii_lowercase();
        let mut best: Option<(usize, &MicEntry)> = None;
        for mic in &self.mics {
            for token in &mic.match_tokens {
                let t = token.to_ascii_lowercase();
                if !t.is_empty() && lower.contains(&t) {
                    let score = t.len();
                    if best.map_or(true, |(b_score, _)| score > b_score) {
                        best = Some((score, mic));
                    }
                }
            }
        }
        best.map(|(_, mic)| mic)
    }

    /// Computes a baseline `ChainParams` and helpful setup notes for the given
    /// microphone/archetype and interface combination.
    pub fn compute_baseline(&self, selection: &HardwareSelection) -> BaselineResult {
        let mut params = ChainParams::default();
        let mut notes = Vec::new();

        let (hpf_hz, eq_gains_db, mut denoise, dereverb, mut gate_open_db, deess, comp, low_sens) =
            if let Some(mic) = selection.mic_id.as_deref().and_then(|id| self.mic_by_id(id)) {
                if let Some(note) = &mic.note {
                    notes.push(note.clone());
                }
                (
                    mic.hpf_hz,
                    mic.eq_gains_db,
                    mic.denoise,
                    mic.dereverb,
                    mic.gate_open_db,
                    mic.deess_amount,
                    mic.comp_evenness,
                    mic.low_sensitivity,
                )
            } else if let Some(arch) = self.archetype_entry(selection.archetype) {
                notes.push(arch.description.clone());
                (
                    arch.hpf_hz,
                    arch.eq_gains_db,
                    arch.denoise,
                    arch.dereverb,
                    arch.gate_open_db,
                    arch.deess_amount,
                    arch.comp_evenness,
                    selection.archetype == MicArchetype::DynamicXlr,
                )
            } else {
                (80.0, [0.0, -1.5, 0.0, 0.5, 0.5], 0.55, 0.30, -42.0, 0.35, 0.45, false)
            };

        match selection.interface.kind {
            InterfaceKind::Motherboard35mm => {
                denoise = (denoise + 0.15).clamp(0.0, 1.0);
                gate_open_db = (gate_open_db + 3.0).clamp(-60.0, -28.0);
                notes.push(
                    "3.5mm motherboard jacks tend to have a higher noise floor; AI denoise was bumped slightly."
                        .to_string(),
                );
            }
            InterfaceKind::XlrEntry => {
                if low_sens && !selection.interface.has_inline_preamp {
                    denoise = (denoise + 0.10).clamp(0.0, 1.0);
                    notes.push(
                        "Low-sensitivity XLR mic on an entry interface without an inline preamp: avoid pushing preamp gain past ~80% to keep self-noise low."
                            .to_string(),
                    );
                } else if selection.interface.has_inline_preamp {
                    notes.push(
                        "Inline preamp detected: you can keep your interface preamp dial lower for a cleaner noise floor."
                            .to_string(),
                    );
                }
            }
            InterfaceKind::XlrPro => {
                if selection.interface.has_inline_preamp {
                    notes.push(
                        "Pro XLR interface + inline preamp provides generous clean headroom."
                            .to_string(),
                    );
                }
            }
            InterfaceKind::UsbDirect => {}
        }

        params.eq_baseline_gains_db = eq_gains_db;
        params.gate_baseline_open_db = gate_open_db;
        params.advanced.hpf.cutoff_hz = hpf_hz;
        params.simple.denoise_strength = denoise;
        params.simple.dereverb_strength = dereverb;
        params.simple.gate_sensitivity = 0.50;
        params.simple.eq_warmth = 0.0;
        params.simple.eq_clarity = 0.0;
        params.simple.eq_brightness = 0.0;
        params.simple.deess_amount = deess;
        params.simple.comp_evenness = comp;
        params.overrides = Default::default();
        params.apply_simple_controls();

        BaselineResult { params, notes }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_catalog_loads_rich_set() {
        let cat = HardwareCatalog::load_embedded();
        assert_eq!(cat.archetypes.len(), 4);
        assert!(cat.mics.len() >= 38, "expected ~40 mics, got {}", cat.mics.len());
    }

    #[test]
    fn usb_friendly_name_matching_prefers_specific_tokens() {
        let cat = HardwareCatalog::load_embedded();
        assert_eq!(
            cat.suggest_mic_for_device("Microphone (Yeti X)").map(|m| m.id.as_str()),
            Some("blue-yeti-x")
        );
        assert_eq!(
            cat.suggest_mic_for_device("Microphone (HyperX QuadCast S)").map(|m| m.id.as_str()),
            Some("hyperx-quadcast-s")
        );
        assert_eq!(
            cat.suggest_mic_for_device("Mic In (Elgato Wave:3)").map(|m| m.id.as_str()),
            Some("elgato-wave-3")
        );
        assert!(cat.suggest_mic_for_device("Unknown Mystery Mic 9000").is_none());
    }

    #[test]
    fn sm7b_without_cloudlifter_gets_headroom_note() {
        let cat = HardwareCatalog::load_embedded();
        let sel = HardwareSelection {
            mic_id: Some("shure-sm7b".into()),
            archetype: MicArchetype::DynamicXlr,
            interface: InterfaceSelection {
                kind: InterfaceKind::XlrEntry,
                has_inline_preamp: false,
                name: Some("Focusrite Scarlett Solo".into()),
            },
        };
        let baseline = cat.compute_baseline(&sel);
        assert!(baseline.notes.iter().any(|n| n.contains("80%")));
    }

    #[test]
    fn search_mics_filters_by_tokens() {
        let cat = HardwareCatalog::load_embedded();
        let hits = cat.search_mics("shure sm");
        assert!(hits.len() >= 3);
        assert!(hits.iter().any(|m| m.id == "shure-sm7b"));
    }
}

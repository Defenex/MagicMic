use crate::state::SliderKey;
use gpui::{AnyView, App, SharedString, StatefulInteractiveElement, Styled, Window, px};
use gpui_component::tooltip::Tooltip;
use magicmic_core::StageId;

/// Builds a wrapped, studio-styled tooltip view.
pub fn build_tooltip(
    text: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    Tooltip::new(text.into())
        .max_w(px(300.0))
        .text_xs()
        .py(px(5.0))
        .px(px(8.0))
        .build(window, cx)
}

/// Extension trait for attaching concise text tooltips to stateful GPUI elements.
pub trait TooltipExt: StatefulInteractiveElement + Sized {
    fn text_tooltip(self, text: impl Into<SharedString>) -> Self {
        let text: SharedString = text.into();
        self.tooltip(move |window, cx| build_tooltip(text.clone(), window, cx))
    }
}

impl<E: StatefulInteractiveElement> TooltipExt for E {}

pub const AI_PREFERENCE_TOOLTIPS: [&str; 3] = [
    "Automatically uses NVIDIA Maxine on RTX GPUs when installed, or DeepFilterNet on CPU.",
    "Uses NVIDIA RTX GPU acceleration for noise and echo removal (requires NVIDIA Audio Effects SDK).",
    "Uses built-in DeepFilterNet3 on your CPU — works on any PC without an RTX GPU.",
];

pub fn stage_toggle_tooltip(stage: StageId, enabled: bool) -> &'static str {
    match (stage, enabled) {
        (StageId::Hpf, true) => "High-Pass Filter is on (cuts low rumble). Click to bypass.",
        (StageId::Hpf, false) => "High-Pass Filter is off. Click to cut deep low-frequency rumble.",
        (StageId::AiEnhance, true) => "AI Noise & Room Echo removal is on. Click to turn off.",
        (StageId::AiEnhance, false) => {
            "AI Noise & Room Echo removal is off. Click to reduce background noise and echo."
        }
        (StageId::Gate, true) => {
            "Noise Gate is on (silences pauses between words). Click to turn off."
        }
        (StageId::Gate, false) => {
            "Noise Gate is off. Click to mute background noise during pauses."
        }
        (StageId::Eq, true) => "Voice EQ tone shaping is on. Click to turn off.",
        (StageId::Eq, false) => {
            "Voice EQ is off. Click to shape vocal warmth, clarity, and brightness."
        }
        (StageId::DeEsser, true) => {
            "De-Esser is on (softens harsh 'S' and 'T' sounds). Click to turn off."
        }
        (StageId::DeEsser, false) => "De-Esser is off. Click to tame sharp sibilance.",
        (StageId::Compressor, true) => {
            "Compressor is on (keeps quiet and loud speech balanced). Click to turn off."
        }
        (StageId::Compressor, false) => "Compressor is off. Click to even out your vocal volume.",
        (StageId::Limiter, true) => "Safety Limiter is on (prevents clipping). Click to turn off.",
        (StageId::Limiter, false) => "Safety Limiter is off. Click to protect against loud clipping.",
    }
}

pub fn slider_tooltip(key: SliderKey) -> &'static str {
    match key {
        SliderKey::Denoise => "Reduces steady background noise like PC fans, AC hum, and room hiss. Higher values remove more noise.",
        SliderKey::Dereverb => "Reduces boxy room echo and hollow reverb so your voice sounds closer and clearer.",
        SliderKey::GateSensitivity => "Controls how easily the gate blocks quiet sounds. Higher blocks more clicks and room noise; lower lets softer speech through.",
        SliderKey::EqWarmth => "Adjusts low-end fullness and richness. Turn up for deeper radio warmth, or down if your voice sounds boomy.",
        SliderKey::EqClarity => "Adjusts vocal presence and trims muddiness so your words stand out clearly in calls and streams.",
        SliderKey::EqBrightness => "Adjusts crisp high-frequency sparkle and air. Turn down if your mic sounds overly sharp.",
        SliderKey::DeEssAmount => "How strongly harsh 'S', 'SH', and 'T' sounds are tamed. Too high can make speech sound slightly dull.",
        SliderKey::CompEvenness => "Balances quiet and loud speech for a smooth broadcast sound so you stay easy to hear without shouting.",
        SliderKey::OutputGain => "Adjusts your final processed voice volume sent to Discord, OBS, or Zoom.",
        SliderKey::HpfCutoff => "Cuts deep low-frequency rumble below this pitch (desk bumps, AC hum, wind) without affecting your voice.",
        SliderKey::GateOpen => "Loudness level your voice must reach to open the gate and let sound through.",
        SliderKey::GateClose => "Loudness level where the gate closes again. Keeping it below Open prevents choppy cutting.",
        SliderKey::GateAttack => "How fast the gate opens when you start talking. Lower values prevent clipping the start of words.",
        SliderKey::GateHold => "How long the gate stays open after you pause so word endings are not cut off.",
        SliderKey::GateRelease => "How smoothly the gate fades down to quiet after Hold finishes.",
        SliderKey::GateRange => "How much quieter background noise becomes when the gate closes. Moderate values sound more natural than dead silence.",
        SliderKey::EqBandFreq(0) => "Cutoff frequency for the Low Shelf band (controls deep vocal warmth and bass fullness).",
        SliderKey::EqBandFreq(1) => "Center frequency for the Mud Cut band (targets boxy or muffled lower-mid tones).",
        SliderKey::EqBandFreq(2) => "Center frequency for the Body band (shapes core vocal weight and midrange tone).",
        SliderKey::EqBandFreq(3) => "Center frequency for the Presence band (controls speech clarity and consonant definition).",
        SliderKey::EqBandFreq(4) => "Cutoff frequency for the Air high-shelf band (controls crisp high-end sheen and sparkle).",
        SliderKey::EqBandFreq(_) => "Target frequency (Hz) for this EQ band.",
        SliderKey::EqBandGain(0) => "Boosts (+) or cuts (-) deep vocal warmth in the Low Shelf band.",
        SliderKey::EqBandGain(1) => "Cuts (-) boxy muddiness or boosts (+) lower-mid fullness in the Mud Cut band.",
        SliderKey::EqBandGain(2) => "Boosts (+) or cuts (-) core vocal midrange weight in the Body band.",
        SliderKey::EqBandGain(3) => "Boosts (+) or cuts (-) vocal presence so speech cuts through clearly.",
        SliderKey::EqBandGain(4) => "Boosts (+) or cuts (-) crisp high-end sparkle and air.",
        SliderKey::EqBandGain(_) => "Boosts (+) or cuts (-) loudness in dB for this EQ band.",
        SliderKey::EqBandQ(_) => "Controls how narrow or wide this EQ band is. Higher Q targets a tighter slice of frequencies; lower Q is broader.",
        SliderKey::DeEssCenter => "The high pitch where your sharpest 'S' sounds live (typically 5,500–8,000 Hz).",
        SliderKey::DeEssQ => "How narrow the sibilance detector is. Higher Q focuses tightly on 'S' sounds without dulling your voice.",
        SliderKey::DeEssThresh => "How loud an 'S' sound must get before the De-Esser activates. Lower values trigger more easily.",
        SliderKey::DeEssMaxCut => "Maximum volume reduction allowed on harsh 'S' sounds so speech never sounds muffled.",
        SliderKey::CompThresh => "Loudness level where the compressor begins gently turning down louder speech peaks.",
        SliderKey::CompRatio => "How strongly volume above the threshold is compressed (e.g. 3:1 is gentle broadcast speech; higher is firmer).",
        SliderKey::CompKnee => "How gradually compression engages around the threshold. Higher values sound smoother and more natural.",
        SliderKey::CompAttack => "How fast the compressor reacts to loud speech. Slower values keep initial consonants crisp.",
        SliderKey::CompRelease => "How quickly volume recovers after a loud word. Too fast can create audible pumping.",
        SliderKey::CompMakeup => "Restores overall loudness after compression reduces loud peaks.",
        SliderKey::LimiterCeiling => "Hard safety ceiling that prevents distortion or clipping if you laugh, cough, or shout.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_tooltips_are_non_empty_and_concise() {
        let mut keys = vec![
            SliderKey::Denoise,
            SliderKey::Dereverb,
            SliderKey::GateSensitivity,
            SliderKey::EqWarmth,
            SliderKey::EqClarity,
            SliderKey::EqBrightness,
            SliderKey::DeEssAmount,
            SliderKey::CompEvenness,
            SliderKey::OutputGain,
            SliderKey::HpfCutoff,
            SliderKey::GateOpen,
            SliderKey::GateClose,
            SliderKey::GateAttack,
            SliderKey::GateHold,
            SliderKey::GateRelease,
            SliderKey::GateRange,
            SliderKey::DeEssCenter,
            SliderKey::DeEssQ,
            SliderKey::DeEssThresh,
            SliderKey::DeEssMaxCut,
            SliderKey::CompThresh,
            SliderKey::CompRatio,
            SliderKey::CompKnee,
            SliderKey::CompAttack,
            SliderKey::CompRelease,
            SliderKey::CompMakeup,
            SliderKey::LimiterCeiling,
        ];
        for i in [0, 1, 2, 3, 4, 99] {
            keys.push(SliderKey::EqBandFreq(i));
            keys.push(SliderKey::EqBandGain(i));
            keys.push(SliderKey::EqBandQ(i));
        }

        for key in keys {
            let tip = slider_tooltip(key);
            assert!(!tip.trim().is_empty(), "empty tooltip for {key:?}");
            assert!(
                tip.chars().count() <= 180,
                "tooltip too long ({} chars) for {key:?}: {tip}",
                tip.chars().count()
            );
        }
    }

    #[test]
    fn stage_toggle_tooltips_cover_all_stages() {
        for stage in StageId::ALL {
            for enabled in [true, false] {
                let tip = stage_toggle_tooltip(stage, enabled);
                assert!(
                    !tip.trim().is_empty(),
                    "empty tooltip for {stage:?} enabled={enabled}"
                );
                assert!(
                    tip.chars().count() <= 180,
                    "tooltip too long ({} chars) for {stage:?} enabled={enabled}: {tip}",
                    tip.chars().count()
                );
            }
        }
    }

    #[test]
    fn ai_preference_tooltips_are_populated() {
        assert_eq!(AI_PREFERENCE_TOOLTIPS.len(), 3);
        for tip in AI_PREFERENCE_TOOLTIPS {
            assert!(!tip.trim().is_empty());
        }
    }
}

use crate::components::{
    TooltipExt, badge, eq_curve_canvas, level_meter, segmented_control, waveform_bar,
};
use crate::state::{AuditionChoice, EqTasteChoice, MagicMicApp, SliderKey, WizardStep};
use crate::theme;
use crate::views::dashboard::make_slider;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use magicmic_calibration::{CALIBRATION_PHRASE, GainStatus};
use magicmic_core::{InterfaceKind, MicArchetype, StageId, UserProfile};

const MAIN_STEPPER_LABELS: [&str; 3] = ["Hardware", "Capture", "Review & Apply"];
const ADV_STEPPER_LABELS: [&str; 4] = ["Noise", "Gate", "EQ / De-Ess", "Dynamics"];

pub fn render_wizard(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let step = app.wizard_step;
    let body = match step {
        WizardStep::Hardware => render_step_hardware(app, cx),
        WizardStep::CaptureGain => render_step_capture_gain(app, cx),
        WizardStep::CaptureSilence => render_step_capture_silence(app, cx),
        WizardStep::CaptureTyping => render_step_capture_typing(app, cx),
        WizardStep::CaptureSpeech => render_step_capture_speech(app, cx),
        WizardStep::TuneNoise => render_step_tune_noise(app, cx),
        WizardStep::TuneGate => render_step_tune_gate(app, cx),
        WizardStep::TuneEqDeEsser => render_step_tune_eq_deesser(app, cx),
        WizardStep::TuneCompressor => render_step_tune_compressor(app, cx),
        WizardStep::Finish => render_step_finish(app, cx),
    };

    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(theme::base_bg())
        .text_color(theme::text_primary())
        .child(render_wizard_header(step, cx))
        .child(
            div()
                .id("wizard-scroll")
                .flex_1()
                .overflow_y_scroll()
                .px(px(20.0))
                .py(px(14.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(body),
        )
        .when(step.has_audition_bar(), |d| {
            d.child(render_audition_bar(app, cx))
        })
        .child(render_wizard_footer(step, cx))
        .into_any_element()
}

fn render_wizard_header(step: WizardStep, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    let (labels, active_idx): (&[&str], usize) = if let Some(adv_idx) = step.advanced_tune_index() {
        (&ADV_STEPPER_LABELS, adv_idx)
    } else {
        (&MAIN_STEPPER_LABELS, step.stepper_index())
    };
    let mut stepper = div().flex().items_center().gap(px(8.0));
    for (i, &label) in labels.iter().enumerate() {
        let done = i < active_idx;
        let current = i == active_idx;
        stepper = stepper.child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .w(px(18.0))
                        .h(px(18.0))
                        .rounded(px(9.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::BOLD)
                        .bg(if current {
                            theme::accent_cyan()
                        } else if done {
                            theme::green_soft()
                        } else {
                            theme::elevated_bg()
                        })
                        .text_color(if current {
                            theme::base_bg()
                        } else if done {
                            theme::green()
                        } else {
                            theme::text_dim()
                        })
                        .child(if done { "✓".to_string() } else { format!("{}", i + 1) }),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(if current {
                            theme::text_primary()
                        } else if done {
                            theme::text_muted()
                        } else {
                            theme::text_dim()
                        })
                        .font_weight(if current {
                            gpui::FontWeight::SEMIBOLD
                        } else {
                            gpui::FontWeight::NORMAL
                        })
                        .child(label),
                ),
        );
    }

    div()
        .w_full()
        .px(px(16.0))
        .py(px(10.0))
        .bg(theme::card_bg())
        .border_b_1()
        .border_color(theme::border_color())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child("Guided Setup Wizard"),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme::accent_cyan())
                        .child(step.title()),
                ),
        )
        .child(stepper)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(step.is_advanced_tune(), |d| {
                    d.child(
                        div()
                            .id("wizard-back-review-btn")
                            .px(px(9.0))
                            .py(px(5.0))
                            .rounded(theme::CONTROL_RADIUS)
                            .border_1()
                            .border_color(theme::accent_cyan())
                            .bg(theme::accent_cyan_soft())
                            .text_xs()
                            .text_color(theme::accent_cyan())
                            .cursor_pointer()
                            .text_tooltip("Return to the Review & Apply summary screen with your current fine-tune adjustments.")
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.set_wizard_step(WizardStep::Finish);
                                cx.notify();
                            }))
                            .child("← Back to Review"),
                    )
                })
                .child(
                    div()
                        .id("wizard-cancel-btn")
                        .px(px(9.0))
                        .py(px(5.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .border_1()
                        .border_color(theme::border_color())
                        .bg(theme::elevated_bg())
                        .text_xs()
                        .text_color(theme::text_muted())
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme::text_primary()))
                        .text_tooltip("Leave Guided Setup without overwriting your saved dashboard settings.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.cancel_wizard();
                            cx.notify();
                        }))
                        .child("Exit Setup"),
                ),
        )
}

fn render_step_hardware(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let selected_mic_id = app.wizard_hardware.mic_id.clone();
    let selected_arch = app.wizard_hardware.archetype;
    let interface_kind = app.wizard_hardware.interface.kind;
    let inline_preamp = app.wizard_hardware.interface.has_inline_preamp;
    let search_query = app.mic_search_query.clone();
    let search_focused = app.mic_search_focused;
    let hits = app.catalog.search_mics(&search_query);

    let suggested_id = app
        .profile
        .input_device_id
        .as_deref()
        .and_then(|id| app.devices.inputs.iter().find(|d| d.id == id))
        .and_then(|d| d.suggested_mic_id.clone());

    let mut mic_grid = div().flex().flex_wrap().gap(px(6.0));
    for (i, mic) in hits.iter().take(24).enumerate() {
        let is_selected = selected_mic_id.as_deref() == Some(mic.id.as_str());
        let is_suggested = suggested_id.as_deref() == Some(mic.id.as_str());
        let mic_id = mic.id.clone();
        let arch = mic.archetype;
        let mic_tooltip = mic.note.clone().unwrap_or_else(|| {
            format!(
                "Apply tailored starting EQ and noise settings for {} ({}).",
                mic.name,
                mic.category.display_name()
            )
        });
        mic_grid = mic_grid.child(
            div()
                .id(SharedString::from(format!("wiz-mic-{i}")))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(if is_selected {
                    theme::accent_cyan_soft()
                } else {
                    theme::elevated_bg()
                })
                .border_1()
                .border_color(if is_selected {
                    theme::accent_cyan()
                } else {
                    theme::border_subtle()
                })
                .cursor_pointer()
                .hover(|s| s.border_color(theme::border_color()))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_tooltip(mic_tooltip)
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.select_wizard_mic(Some(mic_id.clone()), arch);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(if is_selected {
                                    theme::accent_cyan()
                                } else {
                                    theme::text_primary()
                                })
                                .child(mic.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(9.5))
                                .text_color(theme::text_dim())
                                .child(mic.category.display_name()),
                        ),
                )
                .when(is_suggested, |d| {
                    d.child(badge("USB Match", theme::green(), theme::green_soft()))
                }),
        );
    }

    let mut arch_row = div().flex().gap(px(8.0));
    for (i, &arch) in MicArchetype::ALL.iter().enumerate() {
        let active = selected_mic_id.is_none() && selected_arch == arch;
        let arch_tooltip = app
            .catalog
            .archetype_entry(arch)
            .map(|a| a.description.clone())
            .unwrap_or_else(|| format!("Use general starting settings for {}.", arch.display_name()));
        arch_row = arch_row.child(
            div()
                .id(SharedString::from(format!("wiz-arch-{i}")))
                .flex_1()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(if active {
                    theme::accent_cyan_soft()
                } else {
                    theme::elevated_bg()
                })
                .border_1()
                .border_color(if active {
                    theme::accent_cyan()
                } else {
                    theme::border_subtle()
                })
                .cursor_pointer()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if active {
                    theme::accent_cyan()
                } else {
                    theme::text_primary()
                })
                .text_tooltip(arch_tooltip)
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.select_wizard_mic(None, arch);
                    cx.notify();
                }))
                .child(arch.display_name()),
        );
    }

    let iface_idx = match interface_kind {
        InterfaceKind::UsbDirect => 0,
        InterfaceKind::Motherboard35mm => 1,
        InterfaceKind::XlrEntry => 2,
        InterfaceKind::XlrPro => 3,
    };

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .p(px(14.0))
                .rounded(theme::CARD_RADIUS)
                .bg(theme::card_bg())
                .border_1()
                .border_color(theme::border_color())
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("Choose your microphone (40+ curated studio & USB presets)"),
                        )
                        .when_some(suggested_id, |d, _| {
                            d.child(badge("USB mic auto-detected", theme::green(), theme::green_soft()))
                        }),
                )
                .child(
                    div()
                        .id("wiz-mic-search")
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(theme::base_bg())
                        .border_1()
                        .border_color(if search_focused {
                            theme::accent_cyan()
                        } else {
                            theme::border_color()
                        })
                        .cursor_text()
                        .flex()
                        .items_center()
                        .justify_between()
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.mic_search_focused = true;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .id("wiz-mic-search-input")
                                .flex_1()
                                .text_xs()
                                .text_color(if search_query.is_empty() {
                                    theme::text_dim()
                                } else {
                                    theme::text_primary()
                                })
                                .when(!search_focused, |d| {
                                    d.text_tooltip("Click and type a microphone brand or model name to filter presets. Press Esc to clear.")
                                })
                                .child(if search_query.is_empty() {
                                    "Click & type to filter mics (e.g. Shure, Wave, Yeti, Rode)..."
                                        .to_string()
                                } else {
                                    search_query.clone()
                                }),
                        )
                        .when(!search_query.is_empty(), |d| {
                            d.child(
                                div()
                                    .id("wiz-search-clear")
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .cursor_pointer()
                                    .text_tooltip("Clear the search filter and show all microphones.")
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.mic_search_query.clear();
                                        cx.notify();
                                    }))
                                    .child("Clear"),
                            )
                        }),
                )
                .child(mic_grid)
                .child(
                    div()
                        .pt(px(6.0))
                        .border_t_1()
                        .border_color(theme::border_subtle())
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child("Don't see your exact model? Pick the closest archetype:"),
                        )
                        .child(arch_row),
                ),
        )
        .child(
            div()
                .p(px(14.0))
                .rounded(theme::CARD_RADIUS)
                .bg(theme::card_bg())
                .border_1()
                .border_color(theme::border_color())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::text_muted())
                                .child("Connection / Audio Interface"),
                        )
                        .child(segmented_control(
                            "wiz-iface",
                            &[
                                InterfaceKind::UsbDirect.short_label(),
                                InterfaceKind::Motherboard35mm.short_label(),
                                InterfaceKind::XlrEntry.short_label(),
                                InterfaceKind::XlrPro.short_label(),
                            ],
                            iface_idx,
                            &[
                                InterfaceKind::UsbDirect.description(),
                                InterfaceKind::Motherboard35mm.description(),
                                InterfaceKind::XlrEntry.description(),
                                InterfaceKind::XlrPro.description(),
                            ],
                            cx.listener(|app, idx: &usize, _, cx| {
                                let kind = match *idx {
                                    0 => InterfaceKind::UsbDirect,
                                    1 => InterfaceKind::Motherboard35mm,
                                    2 => InterfaceKind::XlrEntry,
                                    _ => InterfaceKind::XlrPro,
                                };
                                app.set_wizard_interface(kind);
                                cx.notify();
                            }),
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .max_w(px(560.0))
                                .child(interface_kind.description()),
                        ),
                )
                .child(
                    div()
                        .id("wiz-preamp-btn")
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(if inline_preamp {
                            theme::green_soft()
                        } else {
                            theme::elevated_bg()
                        })
                        .border_1()
                        .border_color(if inline_preamp {
                            theme::green()
                        } else {
                            theme::border_color()
                        })
                        .cursor_pointer()
                        .text_xs()
                        .text_color(if inline_preamp {
                            theme::green()
                        } else {
                            theme::text_muted()
                        })
                        .text_tooltip("Enable if you use an inline gain booster (like a Cloudlifter CL-1 or FetHead) between your XLR mic and interface.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.toggle_wizard_inline_preamp();
                            cx.notify();
                        }))
                        .child(if inline_preamp {
                            "✓ Inline Preamp / Cloudlifter"
                        } else {
                            "Inline Preamp / Cloudlifter"
                        }),
                ),
        )
        .when(!app.wizard_baseline_notes.is_empty(), |d| {
            let mut notes = div()
                .p(px(12.0))
                .rounded(theme::CARD_RADIUS)
                .bg(theme::elevated_bg())
                .border_1()
                .border_color(theme::border_subtle())
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::accent_cyan())
                        .child("Baseline Notes"),
                );
            for n in &app.wizard_baseline_notes {
                notes = notes.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(format!("• {n}")),
                );
            }
            d.child(notes)
        })
        .into_any_element()
}

fn render_step_capture_gain(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let checking = app.gain_checking;
    let m = app.meters;

    div()
        .p(px(18.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border_color())
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .text_base()
                .font_weight(gpui::FontWeight::BOLD)
                .child("Step 2a: Check Your Input Gain"),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child("Speak at your normal Discord / call volume for a few seconds. Anywhere between -36 dB and -14 dB RMS (with peaks below -1.5 dB) works great—no studio shouting needed!"),
        )
        .child(
            level_meter(
                "LIVE MICROPHONE INPUT",
                m.input_rms_db,
                m.input_peak_db,
                app.input_peak_hold_db,
                None,
            )
            .id("wiz-gain-meter")
            .text_tooltip("Live raw mic loudness. Aim for steady green/yellow while talking and keep peaks out of the red."),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .id("wiz-gain-check-btn")
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(if checking { theme::red() } else { theme::accent_cyan() })
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::base_bg())
                        .cursor_pointer()
                        .text_tooltip(if checking {
                            "Stop listening and analyze your speaking volume and headroom."
                        } else {
                            "Listen while you speak normally for a few seconds to check if your mic gain is too quiet, optimal, or clipping."
                        })
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.toggle_gain_check();
                            cx.notify();
                        }))
                        .child(if checking {
                            "Stop & Analyze Gain"
                        } else {
                            "Start Gain Check"
                        }),
                ),
        )
        .when_some(app.gain_report.clone(), |d, report| {
            let (label, fg, bg) = match report.status {
                GainStatus::TooQuiet => ("Too Quiet", theme::amber(), theme::amber_soft()),
                GainStatus::Optimal => ("Optimal", theme::green(), theme::green_soft()),
                GainStatus::Clipping => ("Clipping!", theme::red(), theme::red_soft()),
            };
            d.child(
                div()
                    .p(px(12.0))
                    .rounded(theme::CONTROL_RADIUS)
                    .bg(bg)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(badge(label, fg, bg))
                            .child(
                                div()
                                    .id("wiz-gain-metrics")
                                    .text_xs()
                                    .text_color(theme::text_primary())
                                    .text_tooltip("RMS is average speaking volume, Peak is the loudest spike (stay below 0 dBFS to avoid clipping), and Suggested delta is the recommended mic gain adjustment.")
                                    .child(format!(
                                        "RMS {:.1} dBFS  •  Peak {:.1} dBFS  •  Suggested delta {:+.1} dB",
                                        report.rms_db, report.peak_db, report.suggested_delta_db
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_primary())
                            .child(report.advice),
                    ),
            )
        })
        .into_any_element()
}

fn render_step_capture_silence(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let rec = app.recording_silence;
    let progress = if rec {
        app.silence_started_at
            .map(|t| (t.elapsed().as_secs_f32() / 4.0).clamp(0.0, 1.0))
            .unwrap_or(0.0)
    } else if app.silence_report.is_some() {
        1.0
    } else {
        0.0
    };

    div()
        .p(px(18.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border_color())
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .text_base()
                .font_weight(gpui::FontWeight::BOLD)
                .child("Step 2b: Capture 4 Seconds of Room Silence"),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child("Stay quiet and let MagicMic listen to your room's baseline noise floor (PC fans, AC hum, desk rumble)."),
        )
        .child(
            div()
                .w_full()
                .h(px(14.0))
                .rounded(px(7.0))
                .bg(theme::base_bg())
                .border_1()
                .border_color(theme::border_subtle())
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(progress))
                        .bg(if rec {
                            theme::accent_cyan()
                        } else {
                            theme::green()
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .id("wiz-silence-btn")
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(if rec { theme::amber() } else { theme::accent_cyan() })
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::base_bg())
                        .cursor_pointer()
                        .text_tooltip(if rec {
                            "Stop early and analyze the room silence captured so far."
                        } else {
                            "Record 4 seconds of quiet room noise so MagicMic can measure fan noise, hum, and hiss."
                        })
                        .on_click(cx.listener(|app, _, _, cx| {
                            if app.recording_silence {
                                app.finish_silence_capture();
                            } else {
                                app.start_silence_capture();
                            }
                            cx.notify();
                        }))
                        .child(if rec {
                            format!("Listening... {:.1}s left (click to stop)", (1.0 - progress) * 4.0)
                        } else if app.silence_report.is_some() {
                            "Re-capture 4s Room Silence".to_string()
                        } else {
                            "Capture 4s Room Silence".to_string()
                        }),
                ),
        )
        .when_some(app.silence_report.clone(), |d, rep| {
            d.child(
                div()
                    .p(px(12.0))
                    .rounded(theme::CONTROL_RADIUS)
                    .bg(theme::elevated_bg())
                    .flex()
                    .gap(px(16.0))
                    .child(
                        metric_chip("Noise Floor RMS", format!("{:.1} dB", rep.rms_db))
                            .id("wiz-sil-rms")
                            .text_tooltip("Average loudness of your quiet room. Lower (more negative) means a quieter room and mic."),
                    )
                    .child(
                        metric_chip("AC Hum Ratio", format!("{:.0}%", rep.hum_ratio * 100.0))
                            .id("wiz-sil-hum")
                            .text_tooltip("Share of room noise coming from electrical 50/60 Hz hum (power supplies, grounding, or lights)."),
                    )
                    .child(
                        metric_chip("Rumble (<100 Hz)", format!("{:.0}%", rep.rumble_ratio * 100.0))
                            .id("wiz-sil-rumble")
                            .text_tooltip("Low-frequency noise below 100 Hz (PC fans, AC vents, desk bumps) removed by the High-Pass Filter."),
                    )
                    .child(
                        metric_chip("Hiss (>4 kHz)", format!("{:.0}%", rep.hiss_ratio * 100.0))
                            .id("wiz-sil-hiss")
                            .text_tooltip("High-frequency hiss above 4 kHz (preamp self-noise or air noise) cleaned up by AI denoise."),
                    ),
            )
        })
        .into_any_element()
}

fn render_step_capture_typing(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let prompt = app.current_typing_prompt();
    let prompt_chars: Vec<char> = prompt.chars().collect();
    let typed_chars: Vec<char> = app.typing_input.chars().collect();
    let total = prompt_chars.len().max(1);
    let progress = (typed_chars.len() as f32 / total as f32).clamp(0.0, 1.0);
    let wpm = app.typing_wpm();
    let acc = app.typing_accuracy();
    let active = app.typing_active;
    let done = app.typing_finished_at.is_some();
    let m = app.meters;

    // Render prompt as word-wrapped per-character spans (green=correct, red=typo, cyan=cursor).
    let mut char_row = div()
        .p(px(14.0))
        .rounded(theme::CONTROL_RADIUS)
        .bg(theme::base_bg())
        .border_1()
        .border_color(if active {
            theme::accent_cyan()
        } else if done {
            theme::green()
        } else {
            theme::border_color()
        })
        .flex()
        .flex_wrap()
        .gap_x(px(0.5))
        .gap_y(px(4.0));

    let mut word_start = 0usize;
    while word_start < prompt_chars.len() {
        let mut word_end = word_start;
        while word_end < prompt_chars.len() && prompt_chars[word_end] != ' ' {
            word_end += 1;
        }
        // Include trailing space in the same group so lines wrap cleanly on word boundaries.
        let group_end = if word_end < prompt_chars.len() {
            word_end + 1
        } else {
            word_end
        };
        let mut word_el = div().flex().items_center();
        for (idx, &expected) in prompt_chars[word_start..group_end].iter().enumerate() {
            let abs_idx = word_start + idx;
            let disp = if expected == ' ' {
                "\u{00A0}".to_string()
            } else {
                expected.to_string()
            };
            let is_cursor = abs_idx == typed_chars.len() && !done;
            let (fg, bg) = if let Some(&typed) = typed_chars.get(abs_idx) {
                if typed == expected {
                    (theme::green(), gpui::transparent_black())
                } else {
                    (theme::red(), theme::red_soft())
                }
            } else if is_cursor {
                (theme::base_bg(), theme::accent_cyan())
            } else {
                (theme::text_dim(), gpui::transparent_black())
            };
            word_el = word_el.child(
                div()
                    .px(px(0.5))
                    .rounded(px(2.0))
                    .bg(bg)
                    .text_sm()
                    .font_weight(if is_cursor {
                        gpui::FontWeight::BOLD
                    } else {
                        gpui::FontWeight::MEDIUM
                    })
                    .text_color(fg)
                    .child(disp),
            );
        }
        char_row = char_row.child(word_el);
        word_start = group_end;
    }

    div()
        .p(px(18.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border_color())
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_base()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child("Step 2c: Mini Type-Racer (Keyboard Noise Test)"),
                )
                .child(badge("Optional", theme::accent_cyan(), theme::accent_cyan_soft())),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child("Type the sentence below normally WITHOUT speaking — MagicMic listens to your keystroke clicks so your noise gate stays closed while you type in calls or games. Starts recording automatically on your first key!"),
        )
        .child(char_row)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(16.0))
                .child(metric_chip("Progress", format!("{:.0}%", progress * 100.0)))
                .child(metric_chip("Speed", format!("{wpm:.0} WPM")))
                .child(metric_chip("Accuracy", format!("{acc:.0}%")))
                .child(
                    div()
                        .flex_1()
                        .child(
                            level_meter(
                                "KEYBOARD CLICK LEVEL",
                                m.input_rms_db,
                                m.input_peak_db,
                                app.input_peak_hold_db,
                                None,
                            )
                            .id("wiz-typing-meter")
                            .text_tooltip("Shows how loudly your microphone picks up keystrokes while you type."),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .id("wiz-typing-reset-btn")
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(theme::elevated_bg())
                        .border_1()
                        .border_color(theme::border_color())
                        .text_xs()
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .text_tooltip("Clear your typed progress and start this keyboard noise test over.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.reset_typing_test();
                            cx.notify();
                        }))
                        .child("Reset"),
                )
                .child(
                    div()
                        .id("wiz-typing-prompt-btn")
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(theme::elevated_bg())
                        .border_1()
                        .border_color(theme::border_color())
                        .text_xs()
                        .text_color(theme::text_muted())
                        .cursor_pointer()
                        .text_tooltip("Switch to a different practice sentence and restart the typing test.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.cycle_typing_prompt();
                            cx.notify();
                        }))
                        .child("New Sentence"),
                )
                .child(
                    div()
                        .id("wiz-typing-skip-btn")
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(theme::elevated_bg())
                        .text_xs()
                        .text_color(theme::text_dim())
                        .cursor_pointer()
                        .text_tooltip("Skip measuring keyboard noise and continue straight to the speech recording step.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.reset_typing_test();
                            app.set_wizard_step(WizardStep::CaptureSpeech);
                            cx.notify();
                        }))
                        .child("Skip Typing Test →"),
                ),
        )
        .when_some(app.typing_report.clone(), |d, rep| {
            d.child(
                div()
                    .p(px(10.0))
                    .rounded(theme::CONTROL_RADIUS)
                    .bg(theme::green_soft())
                    .border_1()
                    .border_color(theme::with_alpha(theme::GREEN_HEX, 90))
                    .flex()
                    .items_center()
                    .gap(px(16.0))
                    .child(badge("Captured!", theme::green(), theme::base_bg()))
                    .child(
                        metric_chip("Key Click 95th %", format!("{:.1} dB", rep.p95_click_db))
                            .id("wiz-type-p95")
                            .text_tooltip("Loudness of your louder keystrokes (95th percentile). Used to keep the Noise Gate closed while you type."),
                    )
                    .child(
                        metric_chip("Peak", format!("{:.1} dB", rep.peak_db))
                            .id("wiz-type-peak")
                            .text_tooltip("Loudest single keystroke spike recorded during the typing test."),
                    )
                    .child(metric_chip("Duration", format!("{:.1}s", rep.duration_secs))),
            )
        })
        .into_any_element()
}

fn render_step_capture_speech(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let rec = app.recording_speech;
    let has_buf = app.speech_buffer.is_some();

    div()
        .p(px(18.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border_color())
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .text_base()
                .font_weight(gpui::FontWeight::BOLD)
                .child("Step 2d: Record Calibration Phrase"),
        )
        .child(
            div()
                .p(px(14.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::elevated_bg())
                .border_1()
                .border_color(theme::with_alpha(theme::ACCENT_CYAN_HEX, 90))
                .text_sm()
                .text_color(theme::text_primary())
                .child(format!("\"{CALIBRATION_PHRASE}\"")),
        )
        .child(
            div()
                .id("wiz-speech-waveform")
                .w_full()
                .text_tooltip("Waveform of your recorded calibration phrase used for voice analysis and A/B auditioning.")
                .child(waveform_bar(
                    app.speech_waveform.clone(),
                    if has_buf { 1.0 } else { 0.0 },
                    74.0,
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .id("wiz-speech-btn")
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(if rec { theme::red() } else { theme::accent_cyan() })
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::base_bg())
                        .cursor_pointer()
                        .text_tooltip(if rec {
                            "Finish recording and automatically calibrate your voice effects from this sample."
                        } else {
                            "Record yourself reading the phrase above at your normal speaking volume to auto-tune your voice chain."
                        })
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.toggle_speech_capture();
                            cx.notify();
                        }))
                        .child(if rec {
                            "Stop Recording & Analyze"
                        } else if has_buf {
                            "Re-record Phrase"
                        } else {
                            "Record Speech Phrase"
                        }),
                )
                .when_some(app.speech_report.clone(), |d, rep| {
                    d.child(
                        div()
                            .id("wiz-speech-report")
                            .text_xs()
                            .text_color(theme::green())
                            .text_tooltip("Active RMS is your average speaking volume; SNR (Signal-to-Noise Ratio) measures how much louder your voice is than room noise (higher is cleaner).")
                            .child(format!(
                                "Analyzed {:.1}s  •  Active RMS {:.1} dB  •  SNR {:.1} dB",
                                rep.duration_secs, rep.active_rms_db, rep.snr_db
                            )),
                    )
                }),
        )
        .into_any_element()
}

fn insight_banner(app: &MagicMicApp, stages: &[StageId]) -> Option<AnyElement> {
    let cal = app.calibration_result.as_ref()?;
    let matched: Vec<_> = cal.insights.iter().filter(|i| stages.contains(&i.stage)).collect();
    if matched.is_empty() {
        return None;
    }
    let mut box_el = div()
        .p(px(11.0))
        .rounded(theme::CONTROL_RADIUS)
        .bg(theme::accent_cyan_soft())
        .border_1()
        .border_color(theme::with_alpha(theme::ACCENT_CYAN_HEX, 95))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(10.0))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::accent_cyan())
                .child("AUTO-CALCULATED FROM YOUR CAPTURE"),
        );
    for ins in matched {
        box_el = box_el.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(badge(ins.stage.display_name(), theme::accent_cyan(), theme::base_bg()))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::text_primary())
                                .child(ins.headline.clone()),
                        ),
                )
                .child(
                    div()
                        .pl(px(2.0))
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(ins.detail.clone()),
                ),
        );
    }
    Some(box_el.into_any_element())
}

fn render_step_tune_noise(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let p = app.wizard_chain_draft.clone();
    let insight = insight_banner(app, &[StageId::Hpf, StageId::AiEnhance]);
    let s1 = make_slider(app, SliderKey::Denoise, "wiz-dn", "Background Noise", format!("{:.0}%", p.simple.denoise_strength * 100.0), theme::purple_ai(), cx);
    let s2 = make_slider(app, SliderKey::Dereverb, "wiz-dr", "Room Echo", format!("{:.0}%", p.simple.dereverb_strength * 100.0), theme::purple_ai(), cx);
    let s3 = make_slider(app, SliderKey::HpfCutoff, "wiz-hpf", "High-Pass Filter", format!("{:.0} Hz", p.advanced.hpf.cutoff_hz), theme::accent_cyan(), cx);

    div()
        .p(px(16.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border_color())
        .flex()
        .flex_col()
        .gap(px(12.0))
        .when_some(insight, |d, el| d.child(el))
        .child(s1)
        .child(s2)
        .child(s3)
        .into_any_element()
}

fn render_step_tune_gate(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let p = app.wizard_chain_draft.clone();
    let insight = insight_banner(app, &[StageId::Gate]);
    let s1 = make_slider(app, SliderKey::GateSensitivity, "wiz-gate-sens", "Gate Sensitivity", format!("{:.0}%", p.simple.gate_sensitivity * 100.0), theme::accent_cyan(), cx);
    let adv_open = app.wizard_advanced_open;
    let adv = if adv_open {
        let a1 = make_slider(app, SliderKey::GateOpen, "wiz-g-open", "Open Threshold", format!("{:.1} dB", p.advanced.gate.open_threshold_db), theme::accent_cyan(), cx);
        let a2 = make_slider(app, SliderKey::GateClose, "wiz-g-close", "Close Threshold", format!("{:.1} dB", p.advanced.gate.close_threshold_db), theme::accent_cyan(), cx);
        let a3 = make_slider(app, SliderKey::GateRange, "wiz-g-range", "Floor Range", format!("{:.0} dB", p.advanced.gate.range_db), theme::accent_cyan(), cx);
        Some(div().flex().flex_col().gap(px(6.0)).child(a1).child(a2).child(a3))
    } else {
        None
    };

    div()
        .p(px(16.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border_color())
        .flex()
        .flex_col()
        .gap(px(12.0))
        .when_some(insight, |d, el| d.child(el))
        .child(s1)
        .child(wizard_adv_toggle(adv_open, cx))
        .when_some(adv, |d, el| d.child(el))
        .into_any_element()
}

fn render_step_tune_eq_deesser(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let p = app.wizard_chain_draft.clone();
    let insight = insight_banner(app, &[StageId::Eq, StageId::DeEsser]);
    let eq_taste_pair = app.calibration_result.as_ref().map(|c| c.eq_taste_pair.clone());
    let cur_taste = app.eq_taste;

    let s1 = make_slider(app, SliderKey::EqWarmth, "wiz-eq-w", "Warmth", format!("{:+.2}", p.simple.eq_warmth), theme::accent_cyan(), cx);
    let s2 = make_slider(app, SliderKey::EqClarity, "wiz-eq-c", "Clarity", format!("{:+.2}", p.simple.eq_clarity), theme::accent_cyan(), cx);
    let s3 = make_slider(app, SliderKey::EqBrightness, "wiz-eq-b", "Brightness", format!("{:+.2}", p.simple.eq_brightness), theme::accent_cyan(), cx);
    let s4 = make_slider(app, SliderKey::DeEssAmount, "wiz-deess", "De-Esser (Sibilance)", format!("{:.0}%", p.simple.deess_amount * 100.0), theme::red(), cx);

    div()
        .p(px(16.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border_color())
        .flex()
        .flex_col()
        .gap(px(12.0))
        .when_some(insight, |d, el| d.child(el))
        .when_some(eq_taste_pair, |d, pair| {
            let idx = match cur_taste {
                EqTasteChoice::Calibrated => 0,
                EqTasteChoice::OptionA => 1,
                EqTasteChoice::OptionB => 2,
            };
            d.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p(px(8.0))
                    .rounded(theme::CONTROL_RADIUS)
                    .bg(theme::elevated_bg())
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::text_primary())
                            .child("Optional A/B EQ Taste Compare"),
                    )
                    .child(segmented_control(
                        "wiz-eq-ab",
                        &["Calibrated", &pair.option_a_label, &pair.option_b_label],
                        idx,
                        &[
                            "Balanced EQ curve automatically calculated from your speech recording.",
                            "Richer low-end body and softer highs for a smooth radio/podcast sound.",
                            "Tighter lows with extra vocal presence and crisp top-end sparkle.",
                        ],
                        cx.listener(|app, i: &usize, _, cx| {
                            let choice = match *i {
                                1 => EqTasteChoice::OptionA,
                                2 => EqTasteChoice::OptionB,
                                _ => EqTasteChoice::Calibrated,
                            };
                            app.set_eq_taste(choice);
                            cx.notify();
                        }),
                    )),
            )
        })
        .child(
            div()
                .id("wiz-eq-curve")
                .w_full()
                .text_tooltip("Live frequency response curve from deep lows (20 Hz) to crisp highs (20 kHz). Updates as you adjust EQ sliders.")
                .child(eq_curve_canvas(p.advanced.eq.clone(), 110.0)),
        )
        .child(div().flex().gap(px(12.0)).child(s1).child(s2).child(s3))
        .child(s4)
        .into_any_element()
}

fn render_step_tune_compressor(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let p = app.wizard_chain_draft.clone();
    let insight = insight_banner(app, &[StageId::Compressor, StageId::Limiter]);
    let s1 = make_slider(app, SliderKey::CompEvenness, "wiz-comp-ev", "Voice Evenness", format!("{:.0}%", p.simple.comp_evenness * 100.0), theme::amber(), cx);
    let s2 = make_slider(app, SliderKey::OutputGain, "wiz-out-g", "Output Level", format!("{:+.1} dB", p.simple.output_gain_db), theme::green(), cx);
    let adv_open = app.wizard_advanced_open;
    let adv = if adv_open {
        let a1 = make_slider(app, SliderKey::CompThresh, "wiz-c-thr", "Threshold", format!("{:.1} dB", p.advanced.compressor.threshold_db), theme::amber(), cx);
        let a2 = make_slider(app, SliderKey::CompRatio, "wiz-c-ratio", "Ratio", format!("{:.1}:1", p.advanced.compressor.ratio), theme::amber(), cx);
        let a3 = make_slider(app, SliderKey::LimiterCeiling, "wiz-l-ceil", "Limiter Ceiling", format!("{:.1} dB", p.advanced.limiter.ceiling_db), theme::red(), cx);
        Some(div().flex().flex_col().gap(px(6.0)).child(a1).child(a2).child(a3))
    } else {
        None
    };

    div()
        .p(px(16.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border_color())
        .flex()
        .flex_col()
        .gap(px(12.0))
        .when_some(insight, |d, el| d.child(el))
        .child(s1)
        .child(s2)
        .child(wizard_adv_toggle(adv_open, cx))
        .when_some(adv, |d, el| d.child(el))
        .into_any_element()
}

fn render_step_finish(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let is_final = app.audition_choice != AuditionChoice::Unfiltered;
    let insights = app
        .calibration_result
        .as_ref()
        .map(|c| c.insights.clone())
        .unwrap_or_default();

    div()
        .p(px(18.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border_color())
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(badge("Ready", theme::green(), theme::green_soft()))
                .child(
                    div()
                        .text_base()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child("Your voice setup is calibrated and ready!"),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .p(px(10.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::elevated_bg())
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_primary())
                        .child("Compare Raw Mic vs Processed Voice using the audition bar below:"),
                )
                .child(segmented_control(
                    "wiz-raw-final",
                    &["Raw Mic", "Processed Voice"],
                    if is_final { 1 } else { 0 },
                    &[
                        "Listen to your original unfiltered microphone recording (hotkey: 1).",
                        "Listen to your recording through the full calibrated voice chain (hotkey: 2).",
                    ],
                    cx.listener(|app, idx: &usize, _, cx| {
                        app.set_audition_choice(if *idx == 0 {
                            AuditionChoice::Unfiltered
                        } else {
                            AuditionChoice::AfterStep
                        });
                        cx.notify();
                    }),
                )),
        )
        .when(!insights.is_empty(), |d| {
            let mut list = div()
                .p(px(12.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::accent_cyan_soft())
                .border_1()
                .border_color(theme::with_alpha(theme::ACCENT_CYAN_HEX, 90))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::accent_cyan())
                        .child("AUTO-CALCULATED SUMMARY"),
                );
            for ins in insights {
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(badge(ins.stage.display_name(), theme::accent_cyan(), theme::base_bg()))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme::text_primary())
                                .child(ins.headline),
                        ),
                );
            }
            d.child(list)
        })
        .child(
            div()
                .p(px(12.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::base_bg())
                .border_1()
                .border_color(theme::border_subtle())
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::accent_cyan())
                        .child("Quick tip for Discord / OBS / Zoom"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("Select \"CABLE Output (VB-Audio Virtual Cable)\" as your microphone input in Discord, OBS, or Zoom to send your processed voice everywhere."),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(10.0))
                .child(
                    div()
                        .id("wiz-save-activate-btn")
                        .px(px(18.0))
                        .py(px(9.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(theme::green())
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::base_bg())
                        .cursor_pointer()
                        .text_tooltip("Save this calibrated setup to your profile, activate it live, and return to the main screen.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.finish_wizard_and_save();
                            cx.notify();
                        }))
                        .child("Apply"),
                )
                .child(
                    div()
                        .id("wiz-fine-tune-btn")
                        .px(px(13.0))
                        .py(px(8.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(theme::elevated_bg())
                        .border_1()
                        .border_color(theme::border_color())
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .hover(|s| s.border_color(theme::accent_cyan()))
                        .text_tooltip("Adjust Noise, Gate, EQ, De-Esser, and Compressor one stage at a time with live A/B auditioning.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.set_wizard_step(WizardStep::TuneNoise);
                            cx.notify();
                        }))
                        .child("Fine-Tune Individual Effects (Advanced) →"),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme::text_dim())
                        .child(format!(
                            "Stored at {}",
                            UserProfile::default_path()
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|_| "%APPDATA%\\MagicMic\\profile.toml".to_string())
                        )),
                ),
        )
        .into_any_element()
}

fn render_audition_bar(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    let playing = app.audition_playing;
    let progress = app.audition_progress();

    div()
        .w_full()
        .px(px(16.0))
        .py(px(9.0))
        .bg(theme::card_bg())
        .border_t_1()
        .border_color(theme::border_color())
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(
            div()
                .id("audition-play-btn")
                .px(px(12.0))
                .py(px(6.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(if playing {
                    theme::amber()
                } else {
                    theme::accent_cyan()
                })
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::base_bg())
                .cursor_pointer()
                .flex_shrink_0()
                .text_tooltip(if app.speech_buffer.is_none() {
                    "Record a speech sample in Step 2d first to audition your voice."
                } else if playing {
                    "Pause looping playback of your recorded voice sample (hotkey: Space)."
                } else {
                    "Loop your recorded voice sample so you can hear effect changes in real time (hotkey: Space)."
                })
                .on_click(cx.listener(|app, _, _, cx| {
                    app.toggle_audition_playing();
                    cx.notify();
                }))
                .child(if playing { "Pause Loop" } else { "Play Loop" }),
        )
        .child(
            div()
                .id("wiz-audition-waveform")
                .flex_1()
                .text_tooltip("Playback progress of your looping recorded speech sample.")
                .child(waveform_bar(app.speech_waveform.clone(), progress, 36.0)),
        )
        .child(if app.wizard_step == WizardStep::Finish {
            segmented_control(
                "audition-tap-finish",
                &["Raw Mic (1)", "Processed Voice (2)"],
                if app.audition_choice == AuditionChoice::Unfiltered {
                    0
                } else {
                    1
                },
                &[
                    "Hear your completely unprocessed microphone recording (hotkey: 1).",
                    "Hear your voice with the full calibrated processing chain applied (hotkey: 2).",
                ],
                cx.listener(|app, idx: &usize, _, cx| {
                    app.set_audition_choice(if *idx == 0 {
                        AuditionChoice::Unfiltered
                    } else {
                        AuditionChoice::AfterStep
                    });
                    cx.notify();
                }),
            )
            .into_any_element()
        } else {
            segmented_control(
                "audition-tap",
                &["Unfiltered (1)", "Before step (2)", "After step (3)"],
                app.audition_choice.index(),
                &[
                    "Hear your completely raw microphone recording with no effects (hotkey: 1).",
                    "Hear all earlier effects right before this step to isolate what this step changes (hotkey: 2).",
                    "Hear your voice right after this step's processing is applied (hotkey: 3).",
                ],
                cx.listener(|app, idx: &usize, _, cx| {
                    app.set_audition_choice(AuditionChoice::from_index(*idx));
                    cx.notify();
                }),
            )
            .into_any_element()
        })
}

fn render_wizard_footer(step: WizardStep, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    div()
        .w_full()
        .px(px(16.0))
        .py(px(9.0))
        .bg(theme::card_bg())
        .border_t_1()
        .border_color(theme::border_subtle())
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .id("wiz-back-btn")
                .px(px(12.0))
                .py(px(6.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::elevated_bg())
                .border_1()
                .border_color(theme::border_color())
                .text_xs()
                .text_color(if step == WizardStep::Hardware {
                    theme::text_dim()
                } else {
                    theme::text_primary()
                })
                .cursor_pointer()
                .when(step != WizardStep::Hardware, |d| {
                    d.text_tooltip(if step == WizardStep::TuneNoise {
                        "Return to the Review & Apply summary screen."
                    } else {
                        "Go back to the previous setup step."
                    })
                })
                .on_click(cx.listener(|app, _, _, cx| {
                    if app.wizard_step != WizardStep::Hardware {
                        let prev = app.wizard_step.prev();
                        app.set_wizard_step(prev);
                        cx.notify();
                    }
                }))
                .child("← Back"),
        )
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text_dim())
                .child(if step == WizardStep::Finish {
                    "Tip: Press 1 / 2 to compare Raw vs Processed, or Space to play/pause."
                } else if step.is_advanced_tune() {
                    "Tip: Press 1 / 2 / 3 during Audition to compare stages instantly."
                } else {
                    ""
                }),
        )
        .child(if step == WizardStep::Finish {
            div()
                .id("wiz-footer-save")
                .px(px(14.0))
                .py(px(6.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::green())
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::base_bg())
                .cursor_pointer()
                .text_tooltip("Save this calibrated setup to your profile, activate it live, and return to the main screen.")
                .on_click(cx.listener(|app, _, _, cx| {
                    app.finish_wizard_and_save();
                    cx.notify();
                }))
                .child("Apply")
        } else {
            div()
                .id("wiz-next-btn")
                .px(px(14.0))
                .py(px(6.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::accent_cyan())
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::base_bg())
                .cursor_pointer()
                .text_tooltip(match step {
                    WizardStep::CaptureSpeech => {
                        "Proceed to Review & Apply to compare Raw vs Processed voice and save your setup."
                    }
                    WizardStep::TuneCompressor => "Finish fine-tuning and return to Review & Apply.",
                    _ => "Continue to the next setup step.",
                })
                .on_click(cx.listener(|app, _, _, cx| {
                    let next = app.wizard_step.next();
                    app.set_wizard_step(next);
                    cx.notify();
                }))
                .child(match step {
                    WizardStep::CaptureSpeech => "Review & Apply →",
                    WizardStep::TuneCompressor => "Done Fine-Tuning →",
                    _ => "Next →",
                })
        })
}

fn wizard_adv_toggle(open: bool, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    div()
        .id("wiz-adv-toggle")
        .self_start()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .bg(theme::elevated_bg())
        .text_xs()
        .text_color(if open {
            theme::accent_cyan()
        } else {
            theme::text_muted()
        })
        .cursor_pointer()
        .text_tooltip(if open {
            "Hide fine-grained audio controls for this step."
        } else {
            "Show fine-grained audio controls for this step."
        })
        .on_click(cx.listener(|app, _, _, cx| {
            app.wizard_advanced_open = !app.wizard_advanced_open;
            cx.notify();
        }))
        .child(if open { "Hide Advanced ▴" } else { "Show Advanced ▾" })
}

fn metric_chip(label: &'static str, value: String) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(div().text_size(px(10.0)).text_color(theme::text_dim()).child(label))
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_primary())
                .child(value),
        )
}

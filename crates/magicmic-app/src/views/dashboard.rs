use crate::components::meters::slider_with_bounds;
use crate::components::{
    AI_PREFERENCE_TOOLTIPS, TooltipExt, badge, eq_curve_canvas, gr_meter, level_meter,
    segmented_control, slider_tooltip, stage_toggle_tooltip, studio_toggle,
};
use crate::state::{ActiveDrag, MagicMicApp, PendingCloseAction, PopoverKind, SliderKey};
use crate::theme;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};
use magicmic_core::{AiBackendId, AiBackendPreference, MaxineStatus, StageId};

pub fn make_slider(
    app: &mut MagicMicApp,
    key: SliderKey,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    value_text: impl Into<SharedString>,
    accent: Hsla,
    cx: &mut Context<MagicMicApp>,
) -> AnyElement {
    let norm = app.slider_norm(key);
    let bounds_cell = app.slider_bounds_cell(key);
    let bounds_for_drag = bounds_cell.clone();
    let tooltip = if app.active_drag.is_none() {
        Some(SharedString::from(slider_tooltip(key)))
    } else {
        None
    };
    let entity = cx.entity().downgrade();
    slider_with_bounds(
        id,
        label,
        value_text,
        norm,
        accent,
        bounds_cell,
        move |frac, _window, cx| {
            let bounds = bounds_for_drag.get();
            let _ = entity.update(cx, |app, cx| {
                app.active_drag = Some(ActiveDrag { key, bounds });
                app.apply_slider_norm(key, frac);
                cx.notify();
            });
        },
    )
    .when_some(tooltip, |d, tip| d.text_tooltip(tip))
    .into_any_element()
}

pub fn render_dashboard(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let show_vb_banner = app.devices.detected_virtual_cable_id.is_none();
    let show_mic_disconnected_banner = app.engine_status.input_reconnecting;
    let disconnected_mic_name = app
        .profile
        .input_device_name
        .clone()
        .unwrap_or_else(|| "your microphone".to_string());
    let bypassed = app.profile.chain.master_bypass;
    let popover = app.open_popover;
    let pending_close = app.pending_close_action;

    let mut root = div()
        .size_full()
        .relative()
        .flex()
        .flex_col()
        .bg(theme::base_bg())
        .text_color(theme::text_primary())
        .child(render_top_bar(app, cx))
        .child(
            div()
                .id("dashboard-scroll")
                .flex_1()
                .overflow_y_scroll()
                .px(px(16.0))
                .py(px(12.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .when(show_vb_banner, |d| d.child(render_vb_cable_banner(cx)))
                .when(show_mic_disconnected_banner, |d| {
                    d.child(render_mic_disconnected_banner(&disconnected_mic_name, cx))
                })
                .when(app.should_show_update_banner(), |d| {
                    d.child(render_update_banner(app, cx))
                })
                .child(render_meter_strip(app, cx))
                .child(render_save_revert_bar(app, cx))
                .when(bypassed, |d| {
                    d.child(
                        div()
                            .px(px(12.0))
                            .py(px(7.0))
                            .rounded(theme::CONTROL_RADIUS)
                            .bg(theme::amber_soft())
                            .border_1()
                            .border_color(theme::with_alpha(theme::AMBER_HEX, 90))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::amber())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child("Master Bypass is active — raw microphone audio is passing straight through."),
                            )
                            .child(
                                div()
                                    .id("bypass-resume-btn")
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(4.0))
                                    .bg(theme::amber())
                                    .text_color(theme::base_bg())
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .text_tooltip("Turns Master Bypass off and resumes all voice effects immediately.")
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.toggle_master_bypass();
                                        cx.notify();
                                    }))
                                    .child("Resume Processing"),
                            ),
                    )
                })
                .child(render_effect_cards(app, cx))
                .when_some(app.status_toast.clone(), |d, (msg, _)| {
                    d.child(
                        div()
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(theme::CONTROL_RADIUS)
                            .bg(theme::elevated_bg())
                            .border_1()
                            .border_color(theme::border_color())
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(msg),
                    )
                }),
        );

    if let Some(kind) = popover {
        root = root.child(render_popover_layer(app, kind, cx));
    }
    if app.show_first_launch_modal && pending_close.is_none() {
        root = root.child(render_first_launch_modal(cx));
    }
    if let Some(action) = pending_close {
        root = root.child(render_unsaved_changes_modal(action, cx));
    }

    root.into_any_element()
}

pub fn render_first_launch_modal(cx: &mut Context<MagicMicApp>) -> AnyElement {
    div()
        .id("first-launch-modal-backdrop")
        .absolute()
        .inset_0()
        .bg(theme::with_alpha(0x000000, 165))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .on_click(|_, _, _| {})
        .child(
            div()
                .id("first-launch-modal-card")
                .w(px(440.0))
                .p(px(22.0))
                .rounded(theme::CARD_RADIUS)
                .bg(theme::card_bg())
                .border_1()
                .border_color(theme::accent_cyan())
                .flex()
                .flex_col()
                .gap(px(14.0))
                .on_click(|_, _, _| {})
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(badge("Welcome", theme::accent_cyan(), theme::accent_cyan_soft()))
                        .child(
                            div()
                                .text_base()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::text_primary())
                                .child("Welcome to MagicMic"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme::text_primary())
                                .child("It looks like it's your first time launching MagicMic. Would you like to follow the Guided Setup?"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child("Guided Setup calibrates your microphone, room noise, and voice effects in about a minute. You can also run it anytime from the top bar."),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("first-launch-no-btn")
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(theme::CONTROL_RADIUS)
                                .bg(theme::elevated_bg())
                                .border_1()
                                .border_color(theme::border_color())
                                .text_xs()
                                .text_color(theme::text_muted())
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme::text_primary()))
                                .text_tooltip("Skip for now and go straight to the main screen (you can run Guided Setup anytime).")
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.dismiss_first_launch_modal();
                                    cx.notify();
                                }))
                                .child("No"),
                        )
                        .child(
                            div()
                                .id("first-launch-yes-btn")
                                .px(px(14.0))
                                .py(px(6.0))
                                .rounded(theme::CONTROL_RADIUS)
                                .bg(theme::accent_cyan())
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::base_bg())
                                .cursor_pointer()
                                .text_tooltip("Launch the 1-minute wizard to measure your mic, room noise, and voice.")
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.accept_first_launch_guided_setup();
                                    cx.notify();
                                }))
                                .child("Yes, Start Guided Setup"),
                        ),
                ),
        )
        .into_any_element()
}

fn render_save_revert_bar(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    let dirty = app.has_unsaved_changes();
    let has_setup = app.profile.calibrated_chain.is_some();

    div()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(theme::CONTROL_RADIUS)
        .bg(if dirty {
            theme::amber_soft()
        } else {
            theme::card_bg()
        })
        .border_1()
        .border_color(if dirty {
            theme::with_alpha(theme::AMBER_HEX, 130)
        } else {
            theme::border_color()
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(if dirty {
                    badge("Unsaved changes", theme::amber(), theme::base_bg())
                } else {
                    badge("Saved", theme::green(), theme::green_soft())
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(if dirty {
                            theme::text_primary()
                        } else {
                            theme::text_muted()
                        })
                        .child(if dirty {
                            "Tweaks are live right now — click Save to keep them or Revert to undo."
                        } else if has_setup {
                            "Active settings match your saved setup."
                        } else {
                            "Active settings are saved."
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(has_setup, |d| {
                    d.child(
                        div()
                            .id("dash-reset-setup-btn")
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(theme::elevated_bg())
                            .border_1()
                            .border_color(theme::border_color())
                            .text_xs()
                            .text_color(theme::text_muted())
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme::text_primary()))
                            .text_tooltip("Restores the calibrated settings from your last Guided Setup run (click Save to keep).")
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.reset_to_calibrated_setup();
                                cx.notify();
                            }))
                            .child("Reset to Setup"),
                    )
                })
                .child(
                    div()
                        .id("dash-reset-baseline-btn")
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(4.0))
                        .bg(theme::elevated_bg())
                        .border_1()
                        .border_color(theme::border_color())
                        .text_xs()
                        .text_color(theme::text_muted())
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme::text_primary()))
                        .text_tooltip("Resets effects to the default starting preset for your selected microphone (click Save to keep).")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.reset_to_hardware_baseline();
                            cx.notify();
                        }))
                        .child("Reset to Baseline"),
                )
                .when(dirty, |d| {
                    d.child(
                        div()
                            .id("dash-revert-btn")
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(theme::elevated_bg())
                            .border_1()
                            .border_color(theme::border_color())
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme::text_primary())
                            .cursor_pointer()
                            .hover(|s| s.border_color(theme::amber()))
                            .text_tooltip("Undoes your unsaved tweaks and returns to your last saved settings.")
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.revert_unsaved_changes();
                                cx.notify();
                            }))
                            .child("Revert"),
                    )
                    .child(
                        div()
                            .id("dash-save-btn")
                            .px(px(12.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(theme::green())
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::base_bg())
                            .cursor_pointer()
                            .text_tooltip("Saves your current effect tweaks to disk so they persist next time MagicMic starts.")
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.save_dashboard_changes();
                                cx.notify();
                            }))
                            .child("Save"),
                    )
                }),
        )
}

pub fn render_unsaved_changes_modal(
    action: PendingCloseAction,
    cx: &mut Context<MagicMicApp>,
) -> AnyElement {
    let (title, body, save_label, discard_label, save_tooltip, discard_tooltip) = match action {
        PendingCloseAction::HideToTray => (
            "Save changes before closing?",
            "You have unsaved effect tweaks from the main screen. Closing without saving will revert MagicMic back to your last saved setup values.",
            "Save & Close",
            "Discard & Revert",
            "Save your current tweaks and keep MagicMic running in the system tray.",
            "Undo unsaved tweaks back to your last saved setup and minimize to the system tray.",
        ),
        PendingCloseAction::QuitApp => (
            "Save changes before quitting?",
            "You have unsaved effect tweaks from the main screen. Quitting without saving will revert your saved settings to the last applied setup.",
            "Save & Quit",
            "Discard & Quit",
            "Save your current tweaks and exit MagicMic.",
            "Undo unsaved tweaks back to your last saved setup and exit MagicMic.",
        ),
        PendingCloseAction::UpdateAndRestart => (
            "Save changes before updating?",
            "You have unsaved effect tweaks from the main screen. Updating will restart MagicMic into the new version.",
            "Save & Update",
            "Discard & Update",
            "Save your current tweaks, download the verified update, and restart MagicMic.",
            "Revert unsaved tweaks to your last saved setup, download the verified update, and restart MagicMic.",
        ),
    };

    div()
        .id("unsaved-modal-backdrop")
        .absolute()
        .inset_0()
        .bg(theme::with_alpha(0x000000, 160))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .on_click(cx.listener(|app, _, _, cx| {
            app.pending_close_action = None;
            cx.notify();
        }))
        .child(
            div()
                .id("unsaved-modal-card")
                .w(px(430.0))
                .p(px(20.0))
                .rounded(theme::CARD_RADIUS)
                .bg(theme::card_bg())
                .border_1()
                .border_color(theme::amber())
                .flex()
                .flex_col()
                .gap(px(14.0))
                .on_click(|_, _, _| {})
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(badge("Unsaved", theme::amber(), theme::amber_soft()))
                        .child(
                            div()
                                .text_base()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::text_primary())
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(body),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("modal-cancel-btn")
                                .px(px(11.0))
                                .py(px(6.0))
                                .rounded(theme::CONTROL_RADIUS)
                                .bg(theme::elevated_bg())
                                .border_1()
                                .border_color(theme::border_color())
                                .text_xs()
                                .text_color(theme::text_muted())
                                .cursor_pointer()
                                .text_tooltip("Stay on the main screen without closing or discarding your tweaks.")
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.pending_close_action = None;
                                    cx.notify();
                                }))
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("modal-discard-btn")
                                .px(px(11.0))
                                .py(px(6.0))
                                .rounded(theme::CONTROL_RADIUS)
                                .bg(theme::red_soft())
                                .border_1()
                                .border_color(theme::red())
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::red())
                                .cursor_pointer()
                                .text_tooltip(discard_tooltip)
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.revert_unsaved_changes();
                                    app.pending_close_action = None;
                                    match action {
                                        PendingCloseAction::HideToTray => {
                                            app.allow_close_without_prompt = true;
                                            app.stop_meter_polling();
                                            window.remove_window();
                                        }
                                        PendingCloseAction::QuitApp => {
                                            app.allow_close_without_prompt = true;
                                            app.stop_meter_polling();
                                            let _ = app
                                                .engine
                                                .commands
                                                .try_send(magicmic_audio::EngineCommand::Shutdown);
                                            cx.quit();
                                        }
                                        PendingCloseAction::UpdateAndRestart => {
                                            app.start_update_download();
                                            cx.notify();
                                        }
                                    }
                                }))
                                .child(discard_label),
                        )
                        .child(
                            div()
                                .id("modal-save-btn")
                                .px(px(13.0))
                                .py(px(6.0))
                                .rounded(theme::CONTROL_RADIUS)
                                .bg(theme::green())
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::base_bg())
                                .cursor_pointer()
                                .text_tooltip(save_tooltip)
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.save_dashboard_changes();
                                    app.pending_close_action = None;
                                    match action {
                                        PendingCloseAction::HideToTray => {
                                            app.allow_close_without_prompt = true;
                                            app.stop_meter_polling();
                                            window.remove_window();
                                        }
                                        PendingCloseAction::QuitApp => {
                                            app.allow_close_without_prompt = true;
                                            app.stop_meter_polling();
                                            let _ = app
                                                .engine
                                                .commands
                                                .try_send(magicmic_audio::EngineCommand::Shutdown);
                                            cx.quit();
                                        }
                                        PendingCloseAction::UpdateAndRestart => {
                                            app.start_update_download();
                                            cx.notify();
                                        }
                                    }
                                }))
                                .child(save_label),
                        ),
                ),
        )
        .into_any_element()
}

fn render_top_bar(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    let input_tooltip = if app.engine_status.input_reconnecting {
        match &app.profile.input_device_name {
            Some(name) => format!(
                "Input mic ({name}) is disconnected — waiting to reconnect automatically. Click to switch microphones."
            ),
            None => "Selected microphone is disconnected — waiting to reconnect automatically. Click to switch microphones.".to_string(),
        }
    } else {
        match &app.profile.input_device_name {
            Some(name) => {
                format!("Input mic: {name}. Click to choose which microphone MagicMic listens to.")
            }
            None => "No microphone selected. Click to choose which physical microphone MagicMic listens to.".to_string(),
        }
    };
    let (input_dot_color, input_show_dot) = if app.engine_status.input_active {
        (theme::green(), true)
    } else if app.engine_status.input_reconnecting {
        (theme::amber(), true)
    } else {
        (theme::text_dim(), false)
    };
    let output_tooltip = match &app.profile.output_device_name {
        Some(name) => format!("Output device: {name}. Click to choose where processed voice audio is sent."),
        None => "Audition-only mode. Click to choose a virtual cable output (like VB-Cable Input) for Discord, OBS, or Zoom.".to_string(),
    };
    let input_label = app
        .profile
        .input_device_name
        .clone()
        .unwrap_or_else(|| "No mic detected".to_string());
    let output_label = app
        .profile
        .output_device_name
        .clone()
        .unwrap_or_else(|| "Audition Only (No VB-Cable)".to_string());
    let output_connected = app.profile.output_device_id.is_some() && app.engine_status.output_active;
    let output_dot_color = if output_connected {
        theme::green()
    } else if app.devices.detected_virtual_cable_id.is_some() {
        theme::accent_cyan()
    } else {
        theme::amber()
    };

    let active_ai = if !app.profile.chain.advanced.ai.enabled || app.profile.chain.master_bypass {
        AiBackendId::Bypass
    } else if app.engine_status.active_ai_backend != AiBackendId::Bypass {
        app.engine_status.active_ai_backend
    } else {
        app.meters.active_ai_backend
    };
    let (ai_label, ai_fg, ai_bg) = match active_ai {
        AiBackendId::NvidiaMaxine => ("AI: NVIDIA Maxine", theme::green(), theme::green_soft()),
        AiBackendId::DeepFilterNet => {
            ("AI: DeepFilterNet CPU", theme::purple_ai(), theme::purple_ai_soft())
        }
        AiBackendId::Bypass => ("AI: Off", theme::text_muted(), theme::elevated_bg()),
    };

    let bypassed = app.profile.chain.master_bypass;
    let monitor_on = app.live_monitor;

    div()
        .w_full()
        .px(px(14.0))
        .py(px(9.0))
        .bg(theme::card_bg())
        .border_b_1()
        .border_color(theme::border_color())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            // Left: Brand + Device Selectors + AI Status Pill
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .pr(px(4.0))
                        .child(
                            div()
                                .w(px(8.0))
                                .h(px(8.0))
                                .rounded(px(4.0))
                                .bg(theme::accent_cyan()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::text_primary())
                                .child("MagicMic"),
                        ),
                )
                .child(
                    selector_button(
                        "input-selector-btn",
                        "IN",
                        input_label,
                        input_dot_color,
                        input_show_dot,
                        app.open_popover == Some(PopoverKind::InputDevice),
                        cx.listener(|app, _, _, cx| {
                            if app.open_popover == Some(PopoverKind::InputDevice) {
                                app.open_popover = None;
                            } else {
                                app.refresh_devices_silently();
                                app.open_popover = Some(PopoverKind::InputDevice);
                            }
                            cx.notify();
                        }),
                    )
                    .text_tooltip(input_tooltip),
                )
                .child(
                    selector_button(
                        "output-selector-btn",
                        "OUT",
                        output_label,
                        output_dot_color,
                        true,
                        app.open_popover == Some(PopoverKind::OutputDevice),
                        cx.listener(|app, _, _, cx| {
                            if app.open_popover == Some(PopoverKind::OutputDevice) {
                                app.open_popover = None;
                            } else {
                                app.refresh_devices_silently();
                                app.open_popover = Some(PopoverKind::OutputDevice);
                            }
                            cx.notify();
                        }),
                    )
                    .text_tooltip(output_tooltip),
                )
                .child(
                    div()
                        .id("ai-status-pill")
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(99.0))
                        .bg(ai_bg)
                        .border_1()
                        .border_color(if app.open_popover == Some(PopoverKind::AiInfo) {
                            ai_fg
                        } else {
                            gpui::transparent_black()
                        })
                        .cursor_pointer()
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(ai_fg)
                        .text_tooltip("Shows which AI noise & echo engine is active. Click to view status or switch engines.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.open_popover = if app.open_popover == Some(PopoverKind::AiInfo) {
                                None
                            } else {
                                Some(PopoverKind::AiInfo)
                            };
                            cx.notify();
                        }))
                        .child(ai_label),
                ),
        )
        .child(
            // Right: Master Bypass, Live Monitor, Guided Setup, Settings
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(
                    div()
                        .id("master-bypass-btn")
                        .px(px(9.0))
                        .py(px(5.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .border_1()
                        .border_color(if bypassed {
                            theme::amber()
                        } else {
                            theme::border_color()
                        })
                        .bg(if bypassed {
                            theme::amber_soft()
                        } else {
                            theme::elevated_bg()
                        })
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(if bypassed {
                            theme::amber()
                        } else {
                            theme::text_primary()
                        })
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::elevated_hover()))
                        .text_tooltip(if bypassed {
                            "Processing is paused — raw mic audio is passing straight through. Click to resume effects."
                        } else {
                            "Temporarily turn off all effects to compare or pass your raw mic straight through."
                        })
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.toggle_master_bypass();
                            cx.notify();
                        }))
                        .child(if bypassed { "Bypassed" } else { "Bypass" }),
                )
                .child(
                    div()
                        .id("live-monitor-btn")
                        .px(px(9.0))
                        .py(px(5.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .border_1()
                        .border_color(if monitor_on {
                            theme::accent_cyan()
                        } else {
                            theme::border_color()
                        })
                        .bg(if monitor_on {
                            theme::accent_cyan_soft()
                        } else {
                            theme::elevated_bg()
                        })
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if monitor_on {
                            theme::accent_cyan()
                        } else {
                            theme::text_muted()
                        })
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme::text_primary()))
                        .text_tooltip(if monitor_on {
                            "Live headphone monitoring is on. Click to stop hearing your processed voice."
                        } else {
                            "Hear your processed voice live in your headphones (use headphones to avoid feedback)."
                        })
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.toggle_live_monitor();
                            cx.notify();
                        }))
                        .child(if monitor_on {
                            "Monitor On (🎧)"
                        } else {
                            "Monitor (🎧)"
                        }),
                )
                .child(
                    div()
                        .id("open-wizard-btn")
                        .px(px(11.0))
                        .py(px(5.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(theme::accent_cyan())
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::base_bg())
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .text_tooltip("Step-by-step wizard that measures your mic, room noise, and voice to auto-tune effects.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.open_wizard();
                            cx.notify();
                        }))
                        .child("Run Guided Setup"),
                )
                .child(
                    div()
                        .id("settings-popover-btn")
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .border_1()
                        .border_color(if app.open_popover == Some(PopoverKind::Settings) {
                            theme::accent_cyan()
                        } else {
                            theme::border_color()
                        })
                        .bg(theme::elevated_bg())
                        .text_xs()
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::elevated_hover()))
                        .text_tooltip("Configure headphone monitor output, Windows startup, AI engine, and device scanning.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            if app.open_popover == Some(PopoverKind::Settings) {
                                app.open_popover = None;
                            } else {
                                app.refresh_devices_silently();
                                app.open_popover = Some(PopoverKind::Settings);
                            }
                            cx.notify();
                        }))
                        .child("Settings"),
                ),
        )
}

fn selector_button(
    id: &'static str,
    prefix: &'static str,
    label: String,
    dot_color: Hsla,
    show_bright_dot: bool,
    open: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let display = if label.chars().count() > 22 {
        let mut s: String = label.chars().take(21).collect();
        s.push('…');
        s
    } else {
        label
    };
    div()
        .id(id)
        .px(px(8.0))
        .py(px(4.0))
        .rounded(theme::CONTROL_RADIUS)
        .bg(theme::elevated_bg())
        .border_1()
        .border_color(if open {
            theme::accent_cyan()
        } else {
            theme::border_color()
        })
        .flex()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .hover(|s| s.bg(theme::elevated_hover()))
        .on_click(on_click)
        .child(
            div()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(3.0))
                .bg(if show_bright_dot {
                    dot_color
                } else {
                    theme::text_dim()
                }),
        )
        .child(
            div()
                .text_size(px(10.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_dim())
                .child(prefix),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme::text_primary())
                .child(display),
        )
        .child(div().text_size(px(9.5)).text_color(theme::text_dim()).child("▾"))
}

fn render_mic_disconnected_banner(
    mic_name: &str,
    cx: &mut Context<MagicMicApp>,
) -> impl IntoElement {
    div()
        .w_full()
        .px(px(12.0))
        .py(px(7.0))
        .rounded(theme::CONTROL_RADIUS)
        .bg(theme::amber_soft())
        .border_1()
        .border_color(theme::with_alpha(theme::AMBER_HEX, 90))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .text_xs()
                .text_color(theme::amber())
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(format!(
                    "Microphone disconnected — waiting for {mic_name} to reconnect automatically."
                )),
        )
        .child(
            div()
                .id("mic-disconnected-switch-btn")
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(4.0))
                .bg(theme::amber())
                .text_color(theme::base_bg())
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .cursor_pointer()
                .flex_shrink_0()
                .text_tooltip("Choose a different microphone instead of waiting for the disconnected one to return.")
                .on_click(cx.listener(|app, _, _, cx| {
                    app.refresh_devices_silently();
                    app.open_popover = Some(PopoverKind::InputDevice);
                    cx.notify();
                }))
                .child("Switch Mic"),
        )
}

fn render_vb_cable_banner(cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::elevated_bg())
        .border_1()
        .border_color(theme::with_alpha(theme::AMBER_HEX, 100))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(badge("Virtual Cable Needed for Apps", theme::amber(), theme::amber_soft()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child("Audition & Guided Setup work right away without it."),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_primary())
                        .child("1. Install free VB-Cable from vb-audio.com/Cable/   2. Click Re-scan Devices, then pick \"CABLE Output (VB-Audio Virtual Cable)\" in Discord / OBS / Zoom."),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(
                    div()
                        .id("vb-cable-download-btn")
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(theme::amber())
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::base_bg())
                        .cursor_pointer()
                        .text_tooltip("Opens vb-audio.com to download the free virtual mic cable needed by Discord, OBS, and Zoom.")
                        .on_click(|_, _, _| {
                            MagicMicApp::open_url("https://vb-audio.com/Cable/");
                        })
                        .child("Download VB-Cable"),
                )
                .child(
                    div()
                        .id("vb-cable-rescan-btn")
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .border_1()
                        .border_color(theme::border_color())
                        .bg(theme::card_bg())
                        .text_xs()
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::elevated_hover()))
                        .text_tooltip("Re-checks connected microphones and audio outputs after installing VB-Cable or plugging in gear.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.rescan_devices();
                            cx.notify();
                        }))
                        .child("Re-scan"),
                ),
        )
}

fn render_update_banner(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    use crate::updater::UpdateState;

    match &app.update_state {
        UpdateState::Available(info) => {
            let tag = info.tag.clone();
            let notes_url = info.html_url.clone();
            div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::accent_cyan_soft())
                .border_1()
                .border_color(theme::with_alpha(theme::ACCENT_CYAN_HEX, 110))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(badge("Update", theme::accent_cyan(), theme::elevated_bg()))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme::text_primary())
                                .child(format!("MagicMic {tag} is available.")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .child(
                            div()
                                .id("update-install-btn")
                                .px(px(9.0))
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .bg(theme::accent_cyan())
                                .text_color(theme::base_bg())
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .cursor_pointer()
                                .text_tooltip("Downloads the release, verifies its SHA-256 checksum, replaces the executable, and restarts MagicMic.")
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.request_update_and_restart();
                                    cx.notify();
                                }))
                                .child("Update & Restart"),
                        )
                        .child(
                            div()
                                .id("update-notes-btn")
                                .px(px(9.0))
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .bg(theme::card_bg())
                                .border_1()
                                .border_color(theme::border_color())
                                .text_xs()
                                .text_color(theme::text_primary())
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::elevated_hover()))
                                .text_tooltip("Opens the GitHub release page to review what changed in this version.")
                                .on_click(move |_, _, _| {
                                    MagicMicApp::open_url(&notes_url);
                                })
                                .child("Release Notes"),
                        )
                        .child(
                            div()
                                .id("update-dismiss-btn")
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .text_xs()
                                .text_color(theme::text_muted())
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme::text_primary()))
                                .text_tooltip("Hides this banner for this version. You can still update anytime from Settings.")
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.dismiss_available_update();
                                    cx.notify();
                                }))
                                .child("Dismiss"),
                        ),
                )
                .into_any_element()
        }
        UpdateState::Downloading {
            info,
            downloaded,
            total,
        } => {
            let progress_text = match total {
                Some(t) if *t > 0 => {
                    let pct = ((*downloaded as f64 / *t as f64) * 100.0).clamp(0.0, 100.0);
                    format!(
                        "Downloading MagicMic {}... {:.0}% ({:.1} / {:.1} MB)",
                        info.tag,
                        pct,
                        *downloaded as f64 / 1_048_576.0,
                        *t as f64 / 1_048_576.0
                    )
                }
                _ => format!(
                    "Downloading MagicMic {}... {:.1} MB",
                    info.tag,
                    *downloaded as f64 / 1_048_576.0
                ),
            };
            div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::accent_cyan_soft())
                .border_1()
                .border_color(theme::with_alpha(theme::ACCENT_CYAN_HEX, 110))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::accent_cyan())
                        .child(progress_text),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("Audio continues normally until restart."),
                )
                .into_any_element()
        }
        UpdateState::Error {
            message,
            release_url,
        } => {
            let url = release_url.clone();
            div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::amber_soft())
                .border_1()
                .border_color(theme::with_alpha(theme::AMBER_HEX, 100))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::amber())
                        .child(format!("Update failed: {message}")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .when_some(url, |d, u| {
                            d.child(
                                div()
                                    .id("update-error-open-btn")
                                    .px(px(9.0))
                                    .py(px(4.0))
                                    .rounded(px(4.0))
                                    .bg(theme::amber())
                                    .text_color(theme::base_bg())
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .text_tooltip("Opens the GitHub release page so you can download the update manually.")
                                    .on_click(move |_, _, _| {
                                        MagicMicApp::open_url(&u);
                                    })
                                    .child("Open Release Page"),
                            )
                        })
                        .child(
                            div()
                                .id("update-error-dismiss-btn")
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .text_xs()
                                .text_color(theme::text_muted())
                                .cursor_pointer()
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.update_state = UpdateState::Idle;
                                    cx.notify();
                                }))
                                .child("Dismiss"),
                        ),
                )
                .into_any_element()
        }
        _ => div().into_any_element(),
    }
}

fn render_meter_strip(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    let m = app.meters;
    let gate_thresh = if app.profile.chain.advanced.gate.enabled {
        Some(app.profile.chain.advanced.gate.open_threshold_db)
    } else {
        None
    };
    let latency_ms = m.frame_time_us as f32 / 1000.0;

    div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::card_bg())
        .border_1()
        .border_color(theme::border_color())
        .flex()
        .items_center()
        .gap(px(16.0))
        .child(
            level_meter(
                "INPUT (MIC)",
                m.input_rms_db,
                m.input_peak_db,
                app.input_peak_hold_db,
                gate_thresh,
            )
            .id("meter-input-level")
            .text_tooltip(if gate_thresh.is_some() {
                "Live raw mic loudness before effects. Aim for green/yellow speech; the blue line marks the Noise Gate open threshold."
            } else {
                "Live raw mic loudness before effects. Aim for green/yellow while speaking and avoid red clipping."
            }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .px(px(12.0))
                .border_x_1()
                .border_color(theme::border_subtle())
                .child(
                    div()
                        .id("meter-gate-status")
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(3.0))
                        .w(px(66.0))
                        .text_tooltip("Shows whether the Noise Gate is OPEN (letting your voice through) or CLOSED (muting background noise during pauses).")
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme::text_dim())
                                .child("GATE"),
                        )
                        .child(if m.gate_open {
                            badge("OPEN", theme::green(), theme::green_soft())
                        } else {
                            badge("CLOSED", theme::text_muted(), theme::elevated_bg())
                        }),
                )
                .child(
                    gr_meter("COMP GR", m.compressor_gr_db, 18.0, theme::amber())
                        .id("meter-comp-gr")
                        .text_tooltip("Compressor Gain Reduction — how much loud voice peaks are gently turned down to keep volume even."),
                )
                .child(
                    gr_meter("DE-ESS GR", m.deesser_gr_db, 12.0, theme::red())
                        .id("meter-deess-gr")
                        .text_tooltip("De-Esser Gain Reduction — how much harsh 'S' and 'T' sounds are currently being softened."),
                ),
        )
        .child(
            level_meter(
                "OUTPUT (VIRTUAL MIC)",
                m.output_rms_db,
                m.output_peak_db,
                app.output_peak_hold_db,
                None,
            )
            .id("meter-output-level")
            .text_tooltip("Live processed voice loudness sent to your virtual mic. Stays safely below 0 dB thanks to the limiter."),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(2.0))
                .w(px(76.0))
                .flex_shrink_0()
                .child(
                    div()
                        .id("meter-dsp-latency")
                        .text_size(px(10.5))
                        .text_color(if latency_ms > 8.0 {
                            theme::red()
                        } else {
                            theme::text_primary()
                        })
                        .text_tooltip("Audio processing time per 10 ms frame. Stay under 8 ms to avoid crackles or dropouts.")
                        .child(format!("{latency_ms:.2} ms")),
                )
                .child(
                    div()
                        .id("meter-audio-drops")
                        .text_size(px(10.0))
                        .text_color(if m.xruns > 0 {
                            theme::amber()
                        } else {
                            theme::text_dim()
                        })
                        .text_tooltip(if m.xruns > 0 && m.had_disconnect_since_reset {
                            "Audio dropouts detected — at least one mic disconnect occurred since last reset, which can cause brief drops. Click to reset counter."
                        } else if m.xruns > 0 {
                            "Audio dropouts detected (your CPU/GPU or audio device briefly fell behind). Click to reset counter."
                        } else {
                            "Audio dropouts count. Should stay at 0; spikes mean your PC or audio device briefly fell behind."
                        })
                        .when(m.xruns > 0, |d| {
                            d.cursor_pointer().on_click(cx.listener(|app, _, _, cx| {
                                app.engine.meters.reset_xruns();
                                app.meters.xruns = 0;
                                app.meters.had_disconnect_since_reset = false;
                                cx.notify();
                            }))
                        })
                        .child(if m.xruns == 1 {
                            "1 drop".to_string()
                        } else {
                            format!("{} drops", m.xruns)
                        }),
                ),
        )
}

fn render_effect_cards(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .gap(px(10.0))
                .child(render_noise_card(app, cx))
                .child(render_gate_card(app, cx)),
        )
        .child(render_eq_card(app, cx))
        .child(
            div()
                .flex()
                .gap(px(10.0))
                .child(render_deesser_card(app, cx))
                .child(render_comp_card(app, cx)),
        )
}

struct CardShellProps {
    title: &'static str,
    subtitle: &'static str,
    enabled: bool,
    stage: StageId,
    expanded: bool,
    expand_id: &'static str,
    toggle_id: &'static str,
}

fn card_shell(
    props: CardShellProps,
    on_expand: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    cx: &mut Context<MagicMicApp>,
    body: impl IntoElement,
    advanced: Option<AnyElement>,
    extra_header: Option<AnyElement>,
) -> AnyElement {
    let CardShellProps {
        title,
        subtitle,
        enabled,
        stage,
        expanded,
        expand_id,
        toggle_id,
    } = props;
    div()
        .flex_1()
        .min_w(px(280.0))
        .p(px(13.0))
        .rounded(theme::CARD_RADIUS)
        .bg(theme::card_bg())
        .border_1()
        .border_color(if enabled {
            theme::border_color()
        } else {
            theme::border_subtle()
        })
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            studio_toggle(
                                toggle_id,
                                enabled,
                                theme::accent_cyan(),
                                cx.listener(move |app, _, _, cx| {
                                    let cur = app.profile.chain.stage_enabled(stage);
                                    app.profile.chain.set_stage_enabled(stage, !cur);
                                    app.push_params_to_engine();
                                    cx.notify();
                                }),
                            )
                            .text_tooltip(stage_toggle_tooltip(stage, enabled)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(if enabled {
                                            theme::text_primary()
                                        } else {
                                            theme::text_dim()
                                        })
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme::text_dim())
                                        .child(subtitle),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(extra_header, |d, el| d.child(el))
                        .child(
                            div()
                                .id(expand_id)
                                .px(px(7.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(theme::elevated_bg())
                                .text_size(px(10.5))
                                .text_color(if expanded {
                                    theme::accent_cyan()
                                } else {
                                    theme::text_muted()
                                })
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme::text_primary()))
                                .text_tooltip(if expanded {
                                    "Hide fine-grained audio controls for this effect."
                                } else {
                                    "Show fine-grained controls for customizing this effect in detail."
                                })
                                .on_click(on_expand)
                                .child(if expanded { "Advanced ▴" } else { "Advanced ▾" }),
                        ),
                ),
        )
        .child(body)
        .when_some(advanced, |d, adv| {
            d.child(
                div()
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(theme::border_subtle())
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(adv),
            )
        })
        .into_any_element()
}

fn render_noise_card(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let enabled = app.profile.chain.advanced.ai.enabled;
    let expanded = app.expanded.noise;
    let dn_pct = (app.profile.chain.simple.denoise_strength * 100.0).round() as i32;
    let dr_pct = (app.profile.chain.simple.dereverb_strength * 100.0).round() as i32;
    let hpf_hz = app.profile.chain.advanced.hpf.cutoff_hz;
    let pref = app.profile.chain.advanced.ai.preference;

    let s1 = make_slider(app, SliderKey::Denoise, "dash-denoise", "Background Noise", format!("{dn_pct}%"), theme::purple_ai(), cx);
    let s2 = make_slider(app, SliderKey::Dereverb, "dash-dereverb", "Room Echo", format!("{dr_pct}%"), theme::purple_ai(), cx);

    let adv = if expanded {
        let hpf_s = make_slider(app, SliderKey::HpfCutoff, "dash-hpf-cutoff", "High-Pass Filter", format!("{hpf_hz:.0} Hz"), theme::accent_cyan(), cx);
        let pref_idx = match pref {
            AiBackendPreference::Auto => 0,
            AiBackendPreference::NvidiaMaxine => 1,
            AiBackendPreference::DeepFilterNet => 2,
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(hpf_s)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_xs().text_color(theme::text_muted()).child("AI Engine"))
                        .child(segmented_control(
                            "dash-ai-pref",
                            &["Auto", "Maxine RTX", "DeepFilter CPU"],
                            pref_idx,
                            &AI_PREFERENCE_TOOLTIPS,
                            cx.listener(|app, idx: &usize, _, cx| {
                                let p = match *idx {
                                    0 => AiBackendPreference::Auto,
                                    1 => AiBackendPreference::NvidiaMaxine,
                                    _ => AiBackendPreference::DeepFilterNet,
                                };
                                app.set_ai_preference(p);
                                cx.notify();
                            }),
                        )),
                )
                .into_any_element(),
        )
    } else {
        None
    };

    card_shell(
        CardShellProps {
            title: "Noise & Room Echo",
            subtitle: "AI voice isolation & dereverb",
            enabled,
            stage: StageId::AiEnhance,
            expanded,
            expand_id: "expand-noise",
            toggle_id: "toggle-noise",
        },
        cx.listener(|app, _, _, cx| {
            app.expanded.noise = !app.expanded.noise;
            cx.notify();
        }),
        cx,
        div().flex().flex_col().gap(px(8.0)).child(s1).child(s2),
        adv,
        None,
    )
}

fn render_gate_card(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let enabled = app.profile.chain.advanced.gate.enabled;
    let expanded = app.expanded.gate;
    let sens_pct = (app.profile.chain.simple.gate_sensitivity * 100.0).round() as i32;
    let g = app.profile.chain.advanced.gate.clone();
    let gate_open = app.meters.gate_open;

    let s1 = make_slider(
        app,
        SliderKey::GateSensitivity,
        "dash-gate-sens",
        "Sensitivity",
        format!("{sens_pct}%"),
        theme::accent_cyan(),
        cx,
    );

    let gate_pill = if gate_open {
        badge("OPEN", theme::green(), theme::green_soft())
    } else {
        badge("CLOSED", theme::text_muted(), theme::elevated_bg())
    }
    .id("card-gate-status")
    .text_tooltip("Shows whether your voice is currently loud enough to open the Noise Gate.");

    let adv = if expanded {
        let a1 = make_slider(app, SliderKey::GateOpen, "dash-gate-open", "Open Threshold", format!("{:.1} dB", g.open_threshold_db), theme::accent_cyan(), cx);
        let a2 = make_slider(app, SliderKey::GateClose, "dash-gate-close", "Close Threshold", format!("{:.1} dB", g.close_threshold_db), theme::accent_cyan(), cx);
        let a3 = make_slider(app, SliderKey::GateAttack, "dash-gate-atk", "Attack", format!("{:.1} ms", g.attack_ms), theme::accent_cyan(), cx);
        let a4 = make_slider(app, SliderKey::GateHold, "dash-gate-hold", "Hold", format!("{:.0} ms", g.hold_ms), theme::accent_cyan(), cx);
        let a5 = make_slider(app, SliderKey::GateRelease, "dash-gate-rel", "Release", format!("{:.0} ms", g.release_ms), theme::accent_cyan(), cx);
        let a6 = make_slider(app, SliderKey::GateRange, "dash-gate-range", "Floor Range", format!("{:.0} dB", g.range_db), theme::accent_cyan(), cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().flex().gap(px(10.0)).child(a1).child(a2))
                .child(div().flex().gap(px(10.0)).child(a3).child(a4))
                .child(div().flex().gap(px(10.0)).child(a5).child(a6))
                .into_any_element(),
        )
    } else {
        None
    };

    card_shell(
        CardShellProps {
            title: "Noise Gate",
            subtitle: "Silences pauses between sentences",
            enabled,
            stage: StageId::Gate,
            expanded,
            expand_id: "expand-gate",
            toggle_id: "toggle-gate",
        },
        cx.listener(|app, _, _, cx| {
            app.expanded.gate = !app.expanded.gate;
            cx.notify();
        }),
        cx,
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(s1)
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme::text_dim())
                    .child(format!(
                        "Opens at {:.1} dB  •  Closes at {:.1} dB  •  Floor {:.0} dB",
                        g.open_threshold_db, g.close_threshold_db, g.range_db
                    )),
            ),
        adv,
        Some(gate_pill.into_any_element()),
    )
}

fn render_eq_card(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let enabled = app.profile.chain.advanced.eq.enabled;
    let expanded = app.expanded.eq;
    let eq = app.profile.chain.advanced.eq.clone();
    let warmth = app.profile.chain.simple.eq_warmth;
    let clarity = app.profile.chain.simple.eq_clarity;
    let brightness = app.profile.chain.simple.eq_brightness;

    let s1 = make_slider(app, SliderKey::EqWarmth, "dash-eq-warmth", "Warmth", format!("{warmth:+.2}"), theme::accent_cyan(), cx);
    let s2 = make_slider(app, SliderKey::EqClarity, "dash-eq-clarity", "Clarity", format!("{clarity:+.2}"), theme::accent_cyan(), cx);
    let s3 = make_slider(app, SliderKey::EqBrightness, "dash-eq-bright", "Brightness", format!("{brightness:+.2}"), theme::accent_cyan(), cx);

    let reset_btn = div()
        .id("dash-eq-reset")
        .px(px(7.0))
        .py(px(3.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(theme::border_color())
        .text_size(px(10.5))
        .text_color(theme::text_muted())
        .cursor_pointer()
        .hover(|s| s.text_color(theme::text_primary()))
        .text_tooltip("Resets Warmth, Clarity, Brightness, and band gain tweaks back to your baseline EQ.")
        .on_click(cx.listener(|app, _, _, cx| {
            app.reset_eq_to_baseline();
            cx.notify();
        }))
        .child("Reset to Baseline")
        .into_any_element();

    let adv = if expanded {
        const BAND_NAMES: [&str; 5] = ["Low Shelf", "Mud Cut", "Body", "Presence", "Air"];
        const EQ_F_IDS: [&str; 5] = ["eq-f-0", "eq-f-1", "eq-f-2", "eq-f-3", "eq-f-4"];
        const EQ_G_IDS: [&str; 5] = ["eq-g-0", "eq-g-1", "eq-g-2", "eq-g-3", "eq-g-4"];
        const EQ_Q_IDS: [&str; 5] = ["eq-q-0", "eq-q-1", "eq-q-2", "eq-q-3", "eq-q-4"];
        let mut band_rows = div().flex().flex_col().gap(px(6.0));
        for i in 0..5 {
            let b = &eq.bands[i];
            let f_text = if b.freq_hz >= 1000.0 {
                format!("{:.1} kHz", b.freq_hz / 1000.0)
            } else {
                format!("{:.0} Hz", b.freq_hz)
            };
            let sf = make_slider(app, SliderKey::EqBandFreq(i), EQ_F_IDS[i], format!("{} Freq", BAND_NAMES[i]), f_text, theme::accent_cyan(), cx);
            let sg = make_slider(app, SliderKey::EqBandGain(i), EQ_G_IDS[i], "Gain", format!("{:+.1} dB", b.gain_db), theme::green(), cx);
            let sq = make_slider(app, SliderKey::EqBandQ(i), EQ_Q_IDS[i], "Q", format!("{:.2}", b.q), theme::text_muted(), cx);
            band_rows = band_rows.child(div().flex().gap(px(10.0)).child(sf).child(sg).child(sq));
        }

        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .id("dash-eq-curve")
                        .w_full()
                        .text_tooltip("Live frequency response curve from deep lows (20 Hz) to crisp highs (20 kHz). Dots mark the 5 adjustable EQ bands.")
                        .child(eq_curve_canvas(eq.clone(), 120.0)),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_size(px(9.5))
                        .text_color(theme::text_dim())
                        .child("20 Hz")
                        .child("100 Hz")
                        .child("500 Hz")
                        .child("1 kHz")
                        .child("5 kHz")
                        .child("20 kHz"),
                )
                .child(band_rows)
                .into_any_element(),
        )
    } else {
        None
    };

    card_shell(
        CardShellProps {
            title: "Voice EQ",
            subtitle: "5-band tonal shaping around your mic baseline",
            enabled,
            stage: StageId::Eq,
            expanded,
            expand_id: "expand-eq",
            toggle_id: "toggle-eq",
        },
        cx.listener(|app, _, _, cx| {
            app.expanded.eq = !app.expanded.eq;
            cx.notify();
        }),
        cx,
        div().flex().gap(px(14.0)).child(s1).child(s2).child(s3),
        adv,
        Some(reset_btn),
    )
}

fn render_deesser_card(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let enabled = app.profile.chain.advanced.deesser.enabled;
    let expanded = app.expanded.deesser;
    let amt_pct = (app.profile.chain.simple.deess_amount * 100.0).round() as i32;
    let d = app.profile.chain.advanced.deesser.clone();

    let s1 = make_slider(
        app,
        SliderKey::DeEssAmount,
        "dash-deess-amt",
        "Sibilance Control",
        format!("{amt_pct}%"),
        theme::red(),
        cx,
    );

    let adv = if expanded {
        let a1 = make_slider(app, SliderKey::DeEssCenter, "dash-deess-hz", "Center Freq", format!("{:.0} Hz", d.center_hz), theme::red(), cx);
        let a2 = make_slider(app, SliderKey::DeEssQ, "dash-deess-q", "Q Width", format!("{:.2}", d.q), theme::red(), cx);
        let a3 = make_slider(app, SliderKey::DeEssThresh, "dash-deess-thr", "Threshold", format!("{:.1} dB", d.threshold_db), theme::red(), cx);
        let a4 = make_slider(app, SliderKey::DeEssMaxCut, "dash-deess-cut", "Max Cut", format!("{:.1} dB", d.max_cut_db), theme::red(), cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().flex().gap(px(10.0)).child(a1).child(a2))
                .child(div().flex().gap(px(10.0)).child(a3).child(a4))
                .into_any_element(),
        )
    } else {
        None
    };

    card_shell(
        CardShellProps {
            title: "De-Esser",
            subtitle: "Tames harsh 'S' and 'T' sounds",
            enabled,
            stage: StageId::DeEsser,
            expanded,
            expand_id: "expand-deesser",
            toggle_id: "toggle-deesser",
        },
        cx.listener(|app, _, _, cx| {
            app.expanded.deesser = !app.expanded.deesser;
            cx.notify();
        }),
        cx,
        div().flex().flex_col().gap(px(8.0)).child(s1).child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text_dim())
                .child(format!(
                    "Targeting {:.0} Hz  •  Max cut {:.1} dB",
                    d.center_hz, d.max_cut_db
                )),
        ),
        adv,
        None,
    )
}

fn render_comp_card(app: &mut MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    let enabled = app.profile.chain.advanced.compressor.enabled;
    let expanded = app.expanded.comp;
    let even_pct = (app.profile.chain.simple.comp_evenness * 100.0).round() as i32;
    let out_db = app.profile.chain.simple.output_gain_db;
    let c = app.profile.chain.advanced.compressor.clone();
    let lim = app.profile.chain.advanced.limiter.clone();

    let s1 = make_slider(
        app,
        SliderKey::CompEvenness,
        "dash-comp-even",
        "Voice Evenness",
        format!("{even_pct}%"),
        theme::amber(),
        cx,
    );
    let s2 = make_slider(
        app,
        SliderKey::OutputGain,
        "dash-out-gain",
        "Output Level",
        format!("{out_db:+.1} dB"),
        theme::green(),
        cx,
    );

    let adv = if expanded {
        let a1 = make_slider(app, SliderKey::CompThresh, "dash-comp-thr", "Threshold", format!("{:.1} dB", c.threshold_db), theme::amber(), cx);
        let a2 = make_slider(app, SliderKey::CompRatio, "dash-comp-ratio", "Ratio", format!("{:.1}:1", c.ratio), theme::amber(), cx);
        let a3 = make_slider(app, SliderKey::CompKnee, "dash-comp-knee", "Knee", format!("{:.1} dB", c.knee_db), theme::amber(), cx);
        let a4 = make_slider(app, SliderKey::CompAttack, "dash-comp-atk", "Attack", format!("{:.1} ms", c.attack_ms), theme::amber(), cx);
        let a5 = make_slider(app, SliderKey::CompRelease, "dash-comp-rel", "Release", format!("{:.0} ms", c.release_ms), theme::amber(), cx);
        let a6 = make_slider(app, SliderKey::CompMakeup, "dash-comp-mk", "Makeup Gain", format!("{:+.1} dB", c.makeup_gain_db), theme::green(), cx);
        let a7 = make_slider(app, SliderKey::LimiterCeiling, "dash-lim-ceil", "Limiter Ceiling", format!("{:.1} dB", lim.ceiling_db), theme::red(), cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().flex().gap(px(10.0)).child(a1).child(a2))
                .child(div().flex().gap(px(10.0)).child(a3).child(a4))
                .child(div().flex().gap(px(10.0)).child(a5).child(a6))
                .child(a7)
                .into_any_element(),
        )
    } else {
        None
    };

    card_shell(
        CardShellProps {
            title: "Compressor & Limiter",
            subtitle: "Broadcast consistency with peak protection",
            enabled,
            stage: StageId::Compressor,
            expanded,
            expand_id: "expand-comp",
            toggle_id: "toggle-comp",
        },
        cx.listener(|app, _, _, cx| {
            app.expanded.comp = !app.expanded.comp;
            cx.notify();
        }),
        cx,
        div().flex().flex_col().gap(px(8.0)).child(s1).child(s2),
        adv,
        None,
    )
}

fn render_popover_layer(
    app: &MagicMicApp,
    kind: PopoverKind,
    cx: &mut Context<MagicMicApp>,
) -> impl IntoElement {
    let panel = match kind {
        PopoverKind::InputDevice => render_input_device_popover(app, cx).into_any_element(),
        PopoverKind::OutputDevice => render_output_device_popover(app, cx).into_any_element(),
        PopoverKind::AiInfo => render_ai_info_popover(app, cx).into_any_element(),
        PopoverKind::Settings => render_settings_popover(app, cx).into_any_element(),
    };

    div()
        .id("popover-backdrop")
        .absolute()
        .top(px(46.0))
        .left(px(0.0))
        .right(px(0.0))
        .bottom(px(0.0))
        .bg(theme::with_alpha(0x000000, 90))
        .occlude()
        .on_click(cx.listener(|app, _, _, cx| {
            app.open_popover = None;
            cx.notify();
        }))
        .child(
            div()
                .id("popover-panel")
                .absolute()
                .top(px(6.0))
                .left(if matches!(kind, PopoverKind::InputDevice | PopoverKind::OutputDevice | PopoverKind::AiInfo) {
                    px(110.0)
                } else {
                    px(600.0)
                })
                .right(if matches!(kind, PopoverKind::Settings) {
                    px(14.0)
                } else {
                    px(320.0)
                })
                .max_w(px(380.0))
                .p(px(12.0))
                .rounded(theme::CARD_RADIUS)
                .bg(theme::card_bg())
                .border_1()
                .border_color(theme::border_color())
                .shadow_lg()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(panel),
        )
}

fn render_input_device_popover(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    let mut list = div().flex().flex_col().gap(px(4.0));
    list = list.child(
        div()
            .text_xs()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme::text_muted())
            .pb(px(4.0))
            .child("Select Input Microphone"),
    );
    if app.devices.inputs.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(theme::text_dim())
                .py(px(8.0))
                .child("No active microphones detected."),
        );
    } else {
        for (i, dev) in app.devices.inputs.iter().enumerate() {
            let active = app.profile.input_device_id.as_deref() == Some(dev.id.as_str());
            let id = dev.id.clone();
            let name = dev.name.clone();
            let has_match = dev.suggested_mic_id.is_some();
            list = list.child(
                div()
                    .id(SharedString::from(format!("pick-in-{i}")))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .bg(if active {
                        theme::accent_cyan_soft()
                    } else {
                        theme::elevated_bg()
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::elevated_hover()))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_tooltip(if has_match {
                        "Use this microphone as input. Matches a built-in MagicMic hardware preset."
                    } else {
                        "Use this microphone as MagicMic's live audio input."
                    })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.select_input_device(id.clone(), name.clone());
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(if active {
                                theme::accent_cyan()
                            } else {
                                theme::text_primary()
                            })
                            .child(dev.name.clone()),
                    )
                    .when(has_match, |d| {
                        d.child(badge("Auto", theme::green(), theme::green_soft()))
                    }),
            );
        }
    }
    list
}

fn render_output_device_popover(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    let mut list = div().flex().flex_col().gap(px(4.0));
    list = list.child(
        div()
            .text_xs()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme::text_muted())
            .pb(px(4.0))
            .child("Select Virtual Output (VB-Cable)"),
    );
    let none_active = app.profile.output_device_id.is_none();
    list = list.child(
        div()
            .id("pick-out-none")
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(5.0))
            .bg(if none_active {
                theme::accent_cyan_soft()
            } else {
                theme::elevated_bg()
            })
            .cursor_pointer()
            .hover(|s| s.bg(theme::elevated_hover()))
            .text_tooltip("Processes audio for audition and monitoring only, without sending it to a virtual microphone.")
            .on_click(cx.listener(|app, _, _, cx| {
                app.select_output_device(None, None);
                cx.notify();
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(if none_active {
                        theme::accent_cyan()
                    } else {
                        theme::text_muted()
                    })
                    .child("None — Audition Only (Null Sink)"),
            ),
    );
    for (i, dev) in app.devices.outputs.iter().enumerate() {
        let active = app.profile.output_device_id.as_deref() == Some(dev.id.as_str());
        let id = dev.id.clone();
        let name = dev.name.clone();
        let is_vc = dev.is_virtual_cable;
        list = list.child(
            div()
                .id(SharedString::from(format!("pick-out-{i}")))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(5.0))
                .bg(if active {
                    theme::accent_cyan_soft()
                } else {
                    theme::elevated_bg()
                })
                .cursor_pointer()
                .hover(|s| s.bg(theme::elevated_hover()))
                .flex()
                .items_center()
                .justify_between()
                .text_tooltip(if is_vc {
                    "Recommended: sends processed voice to this virtual cable so Discord, OBS, or Zoom can use it as a mic."
                } else {
                    "Sends processed voice to this output device (pick a Virtual Cable to use it as a mic in other apps)."
                })
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.select_output_device(Some(id.clone()), Some(name.clone()));
                    cx.notify();
                }))
                .child(
                    div()
                        .text_xs()
                        .text_color(if active {
                            theme::accent_cyan()
                        } else {
                            theme::text_primary()
                        })
                        .child(dev.name.clone()),
                )
                .when(is_vc, |d| {
                    d.child(badge("Virtual Cable", theme::green(), theme::green_soft()))
                }),
        );
    }
    list
}

fn render_ai_info_popover(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    let active_ai = app.engine_status.active_ai_backend;
    let (active_text, active_fg, active_bg) = match active_ai {
        AiBackendId::NvidiaMaxine => ("NVIDIA Maxine RTX", theme::green(), theme::green_soft()),
        AiBackendId::DeepFilterNet => {
            ("DeepFilterNet CPU", theme::purple_ai(), theme::purple_ai_soft())
        }
        AiBackendId::Bypass => ("Bypassed / Off", theme::text_muted(), theme::elevated_bg()),
    };
    let pref_idx = match app.profile.chain.advanced.ai.preference {
        AiBackendPreference::Auto => 0,
        AiBackendPreference::NvidiaMaxine => 1,
        AiBackendPreference::DeepFilterNet => 2,
    };
    let (sdk_status_text, sdk_fg) = match &app.engine_status.maxine_status {
        MaxineStatus::Available { dll_path } => (
            format!("Maxine SDK found & ready:\n{dll_path}"),
            theme::green(),
        ),
        MaxineStatus::LoadFailed { dll_path, error } => (
            format!(
                "Maxine DLL was found at {dll_path}, but failed to initialize (falling back to DeepFilterNet CPU):\n{error}"
            ),
            theme::amber(),
        ),
        MaxineStatus::RedistributableMissingOnRtx => (
            "NVIDIA RTX GPU detected, but the Audio Effects Redistributable is not installed. MagicMic is running DeepFilterNet on CPU."
                .to_string(),
            theme::amber(),
        ),
        MaxineStatus::UnsupportedOrNotFound { reason } => (
            format!("Maxine RTX not detected ({reason}). Using built-in DeepFilterNet3 CPU."),
            theme::text_muted(),
        ),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child("AI Noise & Echo Engine"),
                )
                .child(badge(active_text, active_fg, active_bg)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("Switch Engine:"),
                )
                .child(segmented_control(
                    "ai-popover-pref",
                    &["Auto", "Maxine RTX", "DeepFilter CPU"],
                    pref_idx,
                    &AI_PREFERENCE_TOOLTIPS,
                    cx.listener(|app, idx: &usize, _, cx| {
                        let p = match *idx {
                            0 => AiBackendPreference::Auto,
                            1 => AiBackendPreference::NvidiaMaxine,
                            _ => AiBackendPreference::DeepFilterNet,
                        };
                        app.set_ai_preference(p);
                        cx.notify();
                    }),
                )),
        )
        .child(div().text_xs().text_color(sdk_fg).child(sdk_status_text))
        .child(
            div()
                .id("nv-sdk-link")
                .px(px(9.0))
                .py(px(5.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::elevated_bg())
                .border_1()
                .border_color(theme::border_color())
                .text_xs()
                .text_color(theme::accent_cyan())
                .cursor_pointer()
                .text_tooltip("Opens NVIDIA's website where RTX GPU owners can download the optional Audio Effects Redistributable.")
                .on_click(|_, _, _| {
                    MagicMicApp::open_url(
                        "https://www.nvidia.com/en-us/geforce/broadcasting/broadcast-sdk/resources/",
                    );
                })
                .child("Open NVIDIA Audio Effects SDK page →"),
        )
}

fn render_settings_popover(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> impl IntoElement {
    let pref_idx = match app.profile.chain.advanced.ai.preference {
        AiBackendPreference::Auto => 0,
        AiBackendPreference::NvidiaMaxine => 1,
        AiBackendPreference::DeepFilterNet => 2,
    };

    let mut monitor_list = div().flex().flex_col().gap(px(3.0));
    let mon_none = app.profile.monitor_device_id.is_none();
    monitor_list = monitor_list.child(
        div()
            .id("pick-mon-default")
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(if mon_none {
                theme::accent_cyan_soft()
            } else {
                theme::elevated_bg()
            })
            .text_xs()
            .text_color(theme::text_primary())
            .cursor_pointer()
            .text_tooltip("Plays live monitor and wizard audition audio through your default Windows playback device.")
            .on_click(cx.listener(|app, _, _, cx| {
                app.select_monitor_device(None, None);
                cx.notify();
            }))
            .child("System Default Output"),
    );
    for (i, dev) in app.devices.outputs.iter().filter(|d| !d.is_virtual_cable).enumerate() {
        let active = app.profile.monitor_device_id.as_deref() == Some(dev.id.as_str());
        let id = dev.id.clone();
        let name = dev.name.clone();
        monitor_list = monitor_list.child(
            div()
                .id(SharedString::from(format!("pick-mon-{i}")))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(4.0))
                .bg(if active {
                    theme::accent_cyan_soft()
                } else {
                    theme::elevated_bg()
                })
                .text_xs()
                .text_color(if active {
                    theme::accent_cyan()
                } else {
                    theme::text_primary()
                })
                .cursor_pointer()
                .text_tooltip("Plays live monitor and wizard audition audio through this headphone or speaker output.")
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.select_monitor_device(Some(id.clone()), Some(name.clone()));
                    cx.notify();
                }))
                .child(dev.name.clone()),
        );
    }

    div()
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
                        .child("Settings"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(crate::APP_VERSION),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("Headphone Monitor Output"),
                )
                .child(monitor_list),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_primary())
                        .child("Start minimized with Windows"),
                )
                .child(
                    studio_toggle(
                        "autostart-toggle",
                        app.autostart_active,
                        theme::accent_cyan(),
                        cx.listener(|app, _, _, cx| {
                            app.toggle_start_with_windows();
                            cx.notify();
                        }),
                    )
                    .text_tooltip("Automatically launch MagicMic minimized to the system tray when you sign in to Windows."),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("AI Backend Preference"),
                )
                .child(segmented_control(
                    "settings-ai-pref",
                    &["Auto", "Maxine", "CPU"],
                    pref_idx,
                    &AI_PREFERENCE_TOOLTIPS,
                    cx.listener(|app, idx: &usize, _, cx| {
                        let p = match *idx {
                            0 => AiBackendPreference::Auto,
                            1 => AiBackendPreference::NvidiaMaxine,
                            _ => AiBackendPreference::DeepFilterNet,
                        };
                        app.set_ai_preference(p);
                        cx.notify();
                    }),
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_primary())
                        .child("Desktop notifications on mic disconnect"),
                )
                .child(
                    studio_toggle(
                        "notify-disconnect-toggle",
                        app.profile.notify_on_disconnect,
                        theme::accent_cyan(),
                        cx.listener(|app, _, _, cx| {
                            app.toggle_notify_on_disconnect();
                            cx.notify();
                        }),
                    )
                    .text_tooltip("Shows a native Windows notification when an active microphone disconnects or reconnects (respects Focus Assist)."),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_primary())
                        .child("Check for updates automatically"),
                )
                .child(
                    studio_toggle(
                        "autoupdate-toggle",
                        app.profile.auto_check_updates,
                        theme::accent_cyan(),
                        cx.listener(|app, _, _, cx| {
                            app.toggle_auto_check_updates();
                            cx.notify();
                        }),
                    )
                    .text_tooltip("Checks GitHub for newer stable releases shortly after startup and once a day (skipped on -dev builds)."),
                ),
        )
        .child(render_settings_update_row(app, cx))
        .child(
            div()
                .id("settings-rescan-btn")
                .px(px(10.0))
                .py(px(6.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::elevated_bg())
                .border_1()
                .border_color(theme::border_color())
                .text_xs()
                .text_color(theme::text_primary())
                .cursor_pointer()
                .flex()
                .justify_center()
                .hover(|s| s.bg(theme::elevated_hover()))
                .text_tooltip("Refreshes the list of microphones, outputs, and virtual cables connected to your PC.")
                .on_click(cx.listener(|app, _, _, cx| {
                    app.rescan_devices();
                    cx.notify();
                }))
                .child("Re-scan Audio Devices"),
        )
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(
                    div()
                        .id("settings-reconnect-audio-btn")
                        .flex_1()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(theme::elevated_bg())
                        .border_1()
                        .border_color(theme::border_color())
                        .text_xs()
                        .text_color(theme::text_primary())
                        .cursor_pointer()
                        .flex()
                        .justify_center()
                        .hover(|s| s.bg(theme::elevated_hover()))
                        .text_tooltip("Restarts MagicMic's audio capture and output streams without admin privileges.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.reconnect_audio();
                            cx.notify();
                        }))
                        .child("Reconnect Audio"),
                )
                .child(
                    div()
                        .id("settings-reset-usb-btn")
                        .flex_1()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(theme::elevated_bg())
                        .border_1()
                        .border_color(theme::with_alpha(theme::AMBER_HEX, 100))
                        .text_xs()
                        .text_color(theme::amber())
                        .cursor_pointer()
                        .flex()
                        .justify_center()
                        .hover(|s| s.bg(theme::elevated_hover()))
                        .text_tooltip("Restarts your microphone's Windows USB device via pnputil (prompts for admin approval), like unplugging and replugging it.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.reset_mic_usb_device();
                            cx.notify();
                        }))
                        .child("Reset Mic USB (Admin)"),
                ),
        )
}

fn render_settings_update_row(app: &MagicMicApp, cx: &mut Context<MagicMicApp>) -> AnyElement {
    use crate::updater::UpdateState;

    match &app.update_state {
        UpdateState::Available(info) => {
            let tag = info.tag.clone();
            let notes_url = info.html_url.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .id("settings-update-install-btn")
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(theme::CONTROL_RADIUS)
                        .bg(theme::accent_cyan())
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::base_bg())
                        .cursor_pointer()
                        .flex()
                        .justify_center()
                        .text_tooltip("Downloads the release, verifies its SHA-256 checksum, replaces the executable, and restarts MagicMic.")
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.open_popover = None;
                            app.request_update_and_restart();
                            cx.notify();
                        }))
                        .child(format!("Update & Restart ({tag})")),
                )
                .child(
                    div()
                        .id("settings-update-notes-btn")
                        .text_xs()
                        .text_color(theme::accent_cyan())
                        .cursor_pointer()
                        .flex()
                        .justify_center()
                        .text_tooltip("Opens the GitHub release page to review release notes.")
                        .on_click(move |_, _, _| {
                            MagicMicApp::open_url(&notes_url);
                        })
                        .child("View Release Notes →"),
                )
                .into_any_element()
        }
        UpdateState::Downloading {
            info,
            downloaded,
            total,
        } => {
            let text = match total {
                Some(t) if *t > 0 => {
                    let pct = ((*downloaded as f64 / *t as f64) * 100.0).clamp(0.0, 100.0);
                    format!("Downloading {}... {:.0}%", info.tag, pct)
                }
                _ => format!(
                    "Downloading {}... {:.1} MB",
                    info.tag,
                    *downloaded as f64 / 1_048_576.0
                ),
            };
            div()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(theme::CONTROL_RADIUS)
                .bg(theme::accent_cyan_soft())
                .text_xs()
                .text_color(theme::accent_cyan())
                .flex()
                .justify_center()
                .child(text)
                .into_any_element()
        }
        UpdateState::Checking => div()
            .id("settings-check-updates-btn")
            .px(px(10.0))
            .py(px(6.0))
            .rounded(theme::CONTROL_RADIUS)
            .bg(theme::elevated_bg())
            .border_1()
            .border_color(theme::border_color())
            .text_xs()
            .text_color(theme::text_muted())
            .flex()
            .justify_center()
            .child("Checking for Updates...")
            .into_any_element(),
        UpdateState::UpToDate => div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .id("settings-check-updates-btn")
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(theme::CONTROL_RADIUS)
                    .bg(theme::elevated_bg())
                    .border_1()
                    .border_color(theme::border_color())
                    .text_xs()
                    .text_color(theme::text_primary())
                    .cursor_pointer()
                    .flex()
                    .justify_center()
                    .hover(|s| s.bg(theme::elevated_hover()))
                    .text_tooltip("Checks GitHub Releases for a newer stable version of MagicMic.")
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.check_for_updates(true);
                        cx.notify();
                    }))
                    .child("Check for Updates"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme::green())
                    .flex()
                    .justify_center()
                    .child("Up to date"),
            )
            .into_any_element(),
        UpdateState::Error { message, .. } => div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .id("settings-check-updates-btn")
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(theme::CONTROL_RADIUS)
                    .bg(theme::elevated_bg())
                    .border_1()
                    .border_color(theme::border_color())
                    .text_xs()
                    .text_color(theme::text_primary())
                    .cursor_pointer()
                    .flex()
                    .justify_center()
                    .hover(|s| s.bg(theme::elevated_hover()))
                    .text_tooltip("Retries checking GitHub Releases for a newer stable version of MagicMic.")
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.check_for_updates(true);
                        cx.notify();
                    }))
                    .child("Check for Updates"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme::amber())
                    .child(message.clone()),
            )
            .into_any_element(),
        UpdateState::Idle => div()
            .id("settings-check-updates-btn")
            .px(px(10.0))
            .py(px(6.0))
            .rounded(theme::CONTROL_RADIUS)
            .bg(theme::elevated_bg())
            .border_1()
            .border_color(theme::border_color())
            .text_xs()
            .text_color(theme::text_primary())
            .cursor_pointer()
            .flex()
            .justify_center()
            .hover(|s| s.bg(theme::elevated_hover()))
            .text_tooltip("Checks GitHub Releases for a newer stable version of MagicMic.")
            .on_click(cx.listener(|app, _, _, cx| {
                app.check_for_updates(true);
                cx.notify();
            }))
            .child("Check for Updates")
            .into_any_element(),
    }
}

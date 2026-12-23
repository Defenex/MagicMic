#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod components;
mod icon;
mod state;
mod theme;
mod tray;
mod updater;
mod usb_reset;
mod views;

use gpui::{
    App, AppContext, Bounds, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseMoveEvent, ParentElement, QuitMode, Render, Styled, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use gpui_component::Root;
use magicmic_audio::{AudioEngine, AudioEngineHandle, EngineCommand, discover_devices};
use magicmic_core::UserProfile;
use state::{AppScreen, AuditionChoice, MagicMicApp, PendingCloseAction, WizardStep};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::{Duration, Instant};
use tray::{TrayCommand, TrayHandle};

pub const APP_VERSION: &str = env!("MAGICMIC_DISPLAY_VERSION");
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

pub struct SingleInstanceGuard {
    #[cfg(target_os = "windows")]
    handle: AtomicPtr<core::ffi::c_void>,
}

impl SingleInstanceGuard {
    #[cfg(target_os = "windows")]
    fn acquire() -> Option<Self> {
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateMutexW(
                lp_mutex_attributes: *mut core::ffi::c_void,
                b_initial_owner: i32,
                lp_name: *const u16,
            ) -> *mut core::ffi::c_void;
            fn GetLastError() -> u32;
        }
        const ERROR_ALREADY_EXISTS: u32 = 183;
        let name: Vec<u16> = "Local\\MagicMic_SingleInstance_Mutex\0"
            .encode_utf16()
            .collect();
        let handle = unsafe { CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr()) };
        if handle.is_null() {
            // Fail open rather than blocking launch on an unexpected OS error.
            return Some(Self {
                handle: AtomicPtr::new(std::ptr::null_mut()),
            });
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            #[link(name = "kernel32")]
            extern "system" {
                fn CloseHandle(h: *mut core::ffi::c_void) -> i32;
            }
            unsafe {
                CloseHandle(handle);
            }
            return None;
        }
        Some(Self {
            handle: AtomicPtr::new(handle),
        })
    }

    #[cfg(not(target_os = "windows"))]
    fn acquire() -> Option<Self> {
        Some(Self {})
    }

    pub fn release(&self) {
        #[cfg(target_os = "windows")]
        {
            let h = self.handle.swap(std::ptr::null_mut(), Ordering::AcqRel);
            if !h.is_null() {
                #[link(name = "kernel32")]
                extern "system" {
                    fn CloseHandle(h: *mut core::ffi::c_void) -> i32;
                }
                unsafe {
                    CloseHandle(h);
                }
            }
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.release();
    }
}

impl Render for MagicMicApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = window;
        let content = match self.screen {
            AppScreen::Dashboard => views::dashboard::render_dashboard(self, cx),
            AppScreen::Wizard => views::wizard::render_wizard(self, cx),
        };

        div()
            .size_full()
            .track_focus(&self.window_focus_handle)
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, _, cx| {
                handle_key_down(app, event, cx);
            }))
            .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _, cx| {
                if let Some(drag) = app.active_drag.clone() {
                    let w = f32::from(drag.bounds.size.width).max(1.0);
                    let frac = ((f32::from(event.position.x) - f32::from(drag.bounds.origin.x))
                        / w)
                        .clamp(0.0, 1.0);
                    app.apply_slider_norm(drag.key, frac);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|app, _, _, cx| {
                    if app.active_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|app, _, _, cx| {
                    if app.active_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(content)
    }
}

fn handle_key_down(app: &mut MagicMicApp, event: &KeyDownEvent, cx: &mut Context<MagicMicApp>) {
    let key = event.keystroke.key.as_str();

    // Mic search typing in Wizard Step 1
    if app.screen == AppScreen::Wizard
        && app.wizard_step == WizardStep::Hardware
        && app.mic_search_focused
    {
        match key {
            "backspace" => {
                app.mic_search_query.pop();
                cx.notify();
                return;
            }
            "escape" => {
                app.mic_search_query.clear();
                app.mic_search_focused = false;
                cx.notify();
                return;
            }
            "enter" => {
                app.mic_search_focused = false;
                cx.notify();
                return;
            }
            "space" => {
                app.mic_search_query.push(' ');
                cx.notify();
                return;
            }
            _ => {
                if let Some(ch) = &event.keystroke.key_char {
                    if !event.keystroke.modifiers.control && !event.keystroke.modifiers.alt {
                        app.mic_search_query.push_str(ch);
                        cx.notify();
                        return;
                    }
                } else if key.len() == 1
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                {
                    app.mic_search_query.push_str(key);
                    cx.notify();
                    return;
                }
            }
        }
    }

    // Mini type-racer keyboard noise calibration in Wizard Step 2c
    if app.screen == AppScreen::Wizard && app.wizard_step == WizardStep::CaptureTyping {
        match key {
            "backspace" => {
                app.handle_typing_backspace();
                cx.notify();
                return;
            }
            "space" => {
                app.handle_typing_char(' ');
                cx.notify();
                return;
            }
            "escape" | "enter" | "tab" => {
                return;
            }
            _ => {
                if !event.keystroke.modifiers.control && !event.keystroke.modifiers.alt {
                    if let Some(ch) = event
                        .keystroke
                        .key_char
                        .as_deref()
                        .and_then(|s| s.chars().next())
                    {
                        app.handle_typing_char(ch);
                        cx.notify();
                        return;
                    } else if key.chars().count() == 1 {
                        if let Some(ch) = key.chars().next() {
                            app.handle_typing_char(ch);
                            cx.notify();
                            return;
                        }
                    }
                }
            }
        }
    }

    // Audition A/B/C hotkeys: 1 / 2 / 3 (on Finish, 1 = Raw, 2 or 3 = Processed)
    if app.screen == AppScreen::Wizard && app.wizard_step.has_audition_bar() {
        let on_finish = app.wizard_step == WizardStep::Finish;
        match key {
            "1" => {
                app.set_audition_choice(AuditionChoice::Unfiltered);
                cx.notify();
            }
            "2" => {
                app.set_audition_choice(if on_finish {
                    AuditionChoice::AfterStep
                } else {
                    AuditionChoice::BeforeStep
                });
                cx.notify();
            }
            "3" => {
                app.set_audition_choice(AuditionChoice::AfterStep);
                cx.notify();
            }
            "space" => {
                app.toggle_audition_playing();
                cx.notify();
            }
            _ => {}
        }
    }
}

fn open_main_window(app_entity: Entity<MagicMicApp>, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(960.0), px(680.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("MagicMic — Studio Voice Processor".into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(860.0), px(580.0))),
        ..Default::default()
    };

    let entity_for_close = app_entity.clone();
    let task = cx.open_window(options, move |window, cx| {
        // Start 30 Hz meter polling while the window is open.
        entity_for_close.update(cx, |app, cx| {
            app.start_meter_polling(cx);
            window.focus(&app.window_focus_handle, cx);
        });

        let stop_entity = entity_for_close.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            let mut should_close = true;
            stop_entity.update(cx, |app, cx| {
                if app.allow_close_without_prompt {
                    app.allow_close_without_prompt = false;
                    app.stop_meter_polling();
                    return;
                }
                if app.screen == AppScreen::Dashboard && app.has_unsaved_changes() {
                    app.pending_close_action = Some(PendingCloseAction::HideToTray);
                    should_close = false;
                    cx.notify();
                } else {
                    // Stop UI polling so closing to tray uses 0% GPU UI draw!
                    app.stop_meter_polling();
                }
            });
            should_close
        });

        let view = entity_for_close.clone();
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |_cx| {
        if let Err(err) = task.await {
            tracing::error!("Failed to open MagicMic window: {err}");
        }
    })
    .detach();
}

struct TeeWriter {
    file: std::fs::File,
}

impl std::io::Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = self.file.write_all(buf);
        let _ = self.file.flush();
        let _ = std::io::stdout().write_all(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let _ = self.file.flush();
        let _ = std::io::stdout().flush();
        Ok(())
    }
}

fn init_logging() -> Option<std::path::PathBuf> {
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));

    if updater::is_dev_version(APP_VERSION) || std::env::var_os("MAGICMIC_LOG_FILE").is_some() {
        let dir = UserProfile::default_path()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
            .unwrap_or_else(std::env::temp_dir);
        let _ = std::fs::create_dir_all(&dir);
        let log_path = dir.join("magicmic-dev.log");
        let prev_path = dir.join("magicmic-dev.prev.log");
        if log_path.exists() {
            let _ = std::fs::rename(&log_path, &prev_path);
        }
        if let Ok(file) = std::fs::File::create(&log_path) {
            tracing_subscriber::fmt()
                .with_env_filter(env_filter)
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(TeeWriter { file }))
                .init();
            return Some(log_path);
        }
    }

    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .init();
    None
}

fn main() {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        #[cfg(target_os = "windows")]
        {
            #[link(name = "kernel32")]
            extern "system" {
                fn AttachConsole(dw_process_id: u32) -> i32;
            }
            const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
            unsafe {
                let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
        println!("MagicMic {APP_VERSION}");
        return;
    }

    let start_minimized = std::env::args().any(|a| a == "--minimized");

    let Some(guard) = SingleInstanceGuard::acquire() else {
        return;
    };
    let log_path = init_logging();
    tracing::info!("Starting MagicMic {APP_VERSION}");
    if let Some(p) = &log_path {
        tracing::info!("Dev log file: {}", p.display());
    }
    updater::cleanup_old_binary();
    let single_instance = Arc::new(guard);

    let profile = UserProfile::load().unwrap_or_else(|err| {
        tracing::warn!("Could not load profile.toml, using defaults: {err}");
        UserProfile::default()
    });
    let devices = discover_devices();
    let engine: Arc<AudioEngineHandle> = Arc::new(AudioEngine::start(
        profile.chain.clone(),
        profile.input_device_id.clone(),
        profile.input_device_name.clone(),
        profile.output_device_id.clone(),
        profile.monitor_device_id.clone(),
    ));
    let tray = Rc::new(TrayHandle::new(profile.chain.master_bypass));
    let tray_rx = tray.receiver.clone();

    let app_engine = engine.clone();
    let app_tray = tray.clone();

    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            theme::apply_studio_theme(cx);

            let app_entity = cx.new(|cx| {
                MagicMicApp::new(
                    profile,
                    devices,
                    app_engine.clone(),
                    app_tray.clone(),
                    single_instance.clone(),
                    cx,
                )
            });

            if !start_minimized || !app_tray.is_active() {
                open_main_window(app_entity.clone(), cx);
            }

            // Poll tray commands & background update checks cleanly on the GPUI async executor.
            let tray_entity = app_entity.clone();
            let engine_for_quit = app_engine.clone();
            let engine_for_status = app_engine.clone();
            let tray_for_status = app_tray.clone();
            let update_rx_check = app_entity.read(cx).update_event_rx.clone();
            let usb_reset_rx_check = app_entity.read(cx).usb_reset_rx.clone();
            cx.spawn(async move |cx| {
                const DISCONNECT_NOTIFY_COOLDOWN: Duration = Duration::from_secs(10);
                let mut last_tray_disconnected = false;
                let mut was_input_active = engine_for_status.status().input_active;
                let mut notified_disconnect = false;
                let mut last_disconnect_notify: Option<Instant> = None;
                let startup_check_due = Instant::now() + Duration::from_secs(5);
                let mut did_startup_check = false;
                let mut last_periodic_check = Instant::now();
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                    let status = engine_for_status.status();
                    if status.input_reconnecting != last_tray_disconnected {
                        let prev_reconnecting = last_tray_disconnected;
                        last_tray_disconnected = status.input_reconnecting;
                        let now = Instant::now();
                        let should_notify_disconnect = last_tray_disconnected
                            && !prev_reconnecting
                            && was_input_active
                            && last_disconnect_notify
                                .is_none_or(|t| now.saturating_duration_since(t) >= DISCONNECT_NOTIFY_COOLDOWN);
                        if should_notify_disconnect {
                            last_disconnect_notify = Some(now);
                        }
                        cx.update(|cx| {
                            tray_for_status.set_mic_disconnected(last_tray_disconnected);
                            if should_notify_disconnect {
                                let (enabled, mic_name) = {
                                    let app = tray_entity.read(cx);
                                    (
                                        app.profile.notify_on_disconnect,
                                        app.profile
                                            .input_device_name
                                            .clone()
                                            .unwrap_or_else(|| "Microphone".to_string()),
                                    )
                                };
                                if enabled {
                                    notified_disconnect = true;
                                    tray_for_status.show_notification(
                                        "Microphone Disconnected",
                                        &format!(
                                            "{mic_name} disconnected — waiting to reconnect automatically."
                                        ),
                                        tray::NotifyKind::Warning,
                                        false,
                                    );
                                }
                            }
                        });
                    }
                    if status.input_active {
                        was_input_active = true;
                        if notified_disconnect {
                            notified_disconnect = false;
                            cx.update(|cx| {
                                let (enabled, mic_name) = {
                                    let app = tray_entity.read(cx);
                                    let name = status
                                        .active_input_name
                                        .as_deref()
                                        .or(app.profile.input_device_name.as_deref())
                                        .unwrap_or("microphone")
                                        .to_string();
                                    (app.profile.notify_on_disconnect, name)
                                };
                                if enabled {
                                    tray_for_status.show_notification(
                                        "Microphone Reconnected",
                                        &format!("Reconnected to {mic_name}."),
                                        tray::NotifyKind::Info,
                                        false,
                                    );
                                }
                            });
                        }
                    }
                    let now = Instant::now();
                    if !did_startup_check && now >= startup_check_due {
                        did_startup_check = true;
                        last_periodic_check = now;
                        cx.update(|cx| {
                            tray_entity.update(cx, |app, cx| {
                                app.maybe_auto_check_for_updates();
                                cx.notify();
                            });
                        });
                    } else if did_startup_check
                        && now.saturating_duration_since(last_periodic_check)
                            >= UPDATE_CHECK_INTERVAL
                    {
                        last_periodic_check = now;
                        cx.update(|cx| {
                            tray_entity.update(cx, |app, cx| {
                                app.maybe_auto_check_for_updates();
                                cx.notify();
                            });
                        });
                    }
                    if !update_rx_check.is_empty() {
                        cx.update(|cx| {
                            tray_entity.update(cx, |app, cx| {
                                app.poll_update_events(cx);
                                cx.notify();
                            });
                        });
                    }
                    if !usb_reset_rx_check.is_empty() {
                        cx.update(|cx| {
                            tray_entity.update(cx, |app, cx| {
                                app.poll_usb_reset_events();
                                cx.notify();
                            });
                        });
                    }
                    while let Ok(cmd) = tray_rx.try_recv() {
                        match cmd {
                            TrayCommand::OpenWindow => {
                                let status = engine_for_status.status();
                                cx.update(|cx| {
                                    tray_entity.update(cx, |app, _cx| {
                                        app.sync_reconnected_input_device(&status);
                                    });
                                    if cx.windows().is_empty() {
                                        open_main_window(tray_entity.clone(), cx);
                                    } else {
                                        cx.activate(true);
                                    }
                                });
                            }
                            TrayCommand::OpenForUpdate => {
                                let status = engine_for_status.status();
                                cx.update(|cx| {
                                    tray_entity.update(cx, |app, cx| {
                                        app.sync_reconnected_input_device(&status);
                                        if matches!(
                                            app.update_state,
                                            updater::UpdateState::Available(_)
                                        ) {
                                            app.profile.dismissed_update_version = None;
                                            app.save_profile_metadata_only();
                                        }
                                        app.screen = AppScreen::Dashboard;
                                        cx.notify();
                                    });
                                    if cx.windows().is_empty() {
                                        open_main_window(tray_entity.clone(), cx);
                                    } else {
                                        cx.activate(true);
                                    }
                                });
                            }
                            TrayCommand::ToggleBypass => {
                                cx.update(|cx| {
                                    tray_entity.update(cx, |app, cx| {
                                        app.toggle_master_bypass();
                                        cx.notify();
                                    });
                                });
                            }
                            TrayCommand::ReconnectAudio => {
                                cx.update(|cx| {
                                    tray_entity.update(cx, |app, cx| {
                                        app.reconnect_audio();
                                        cx.notify();
                                    });
                                });
                            }
                            TrayCommand::ResetMicUsb => {
                                cx.update(|cx| {
                                    tray_entity.update(cx, |app, cx| {
                                        app.reset_mic_usb_device();
                                        cx.notify();
                                    });
                                });
                            }
                            TrayCommand::Quit => {
                                let status = engine_for_status.status();
                                cx.update(|cx| {
                                    tray_entity.update(cx, |app, _cx| {
                                        app.sync_reconnected_input_device(&status);
                                    });
                                    let needs_prompt = tray_entity.read(cx).has_unsaved_changes();
                                    if needs_prompt {
                                        tray_entity.update(cx, |app, cx| {
                                            app.screen = AppScreen::Dashboard;
                                            app.pending_close_action =
                                                Some(PendingCloseAction::QuitApp);
                                            cx.notify();
                                        });
                                        if cx.windows().is_empty() {
                                            open_main_window(tray_entity.clone(), cx);
                                        } else {
                                            cx.activate(true);
                                        }
                                        return;
                                    }
                                    tray_entity.update(cx, |app, _cx| {
                                        app.stop_meter_polling();
                                        app.save_profile();
                                    });
                                    let _ = engine_for_quit
                                        .commands
                                        .try_send(EngineCommand::Shutdown);
                                    cx.quit();
                                });
                                let still_open = cx.update(|cx| {
                                    tray_entity.read(cx).pending_close_action.is_some()
                                });
                                if !still_open {
                                    return;
                                }
                            }
                        }
                    }
                }
            })
            .detach();
        });
}

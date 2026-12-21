use crossbeam_channel::{Receiver, Sender, unbounded};
use std::cell::Cell;
use std::sync::Arc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    OpenWindow,
    ToggleBypass,
    Quit,
}

/// Keeps the OS tray icon and menu alive for the full lifetime of the app.
pub struct TrayHandle {
    tray: Option<TrayIcon>,
    bypass_item: Option<CheckMenuItem>,
    normal_icon_rgba: Vec<u8>,
    disconnected_icon_rgba: Vec<u8>,
    mic_disconnected: Cell<bool>,
    pub receiver: Receiver<TrayCommand>,
}

fn tray_tooltip(disconnected: bool) -> String {
    if disconnected {
        format!(
            "MagicMic {} — Mic disconnected (waiting to reconnect)",
            crate::APP_VERSION
        )
    } else {
        format!("MagicMic {} — Studio Voice Processor", crate::APP_VERSION)
    }
}

impl TrayHandle {
    /// Creates the system tray icon with a programmatically drawn 32x32 RGBA mic icon.
    /// Returns a handle even if the tray subsystem fails (e.g., headless session),
    /// logging a warning instead of panicking.
    pub fn new(initial_bypassed: bool) -> Self {
        let (tx, rx) = unbounded();
        let normal_icon_rgba = crate::icon::generate_mic_icon_rgba(32);
        let disconnected_icon_rgba = crate::icon::generate_mic_icon_disconnected_rgba(32);
        match Self::try_build(initial_bypassed, &normal_icon_rgba, tx) {
            Ok((tray, bypass_item)) => Self {
                tray: Some(tray),
                bypass_item: Some(bypass_item),
                normal_icon_rgba,
                disconnected_icon_rgba,
                mic_disconnected: Cell::new(false),
                receiver: rx,
            },
            Err(err) => {
                tracing::warn!("System tray unavailable: {err}");
                Self {
                    tray: None,
                    bypass_item: None,
                    normal_icon_rgba,
                    disconnected_icon_rgba,
                    mic_disconnected: Cell::new(false),
                    receiver: rx,
                }
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self.tray.is_some()
    }

    pub fn set_bypass_checked(&self, bypassed: bool) {
        if let Some(item) = &self.bypass_item {
            item.set_checked(bypassed);
        }
    }

    pub fn set_mic_disconnected(&self, disconnected: bool) {
        if self.mic_disconnected.get() == disconnected {
            return;
        }
        self.mic_disconnected.set(disconnected);
        if let Some(tray) = &self.tray {
            let rgba = if disconnected {
                &self.disconnected_icon_rgba
            } else {
                &self.normal_icon_rgba
            };
            if let Ok(icon) = Icon::from_rgba(rgba.clone(), 32, 32) {
                let _ = tray.set_icon(Some(icon));
            }
            let _ = tray.set_tooltip(Some(tray_tooltip(disconnected)));
        }
    }

    fn try_build(
        initial_bypassed: bool,
        normal_icon_rgba: &[u8],
        tx: Sender<TrayCommand>,
    ) -> Result<(TrayIcon, CheckMenuItem), String> {
        let icon = Icon::from_rgba(normal_icon_rgba.to_vec(), 32, 32)
            .map_err(|e| format!("failed to construct tray icon RGBA: {e}"))?;

        let open_item = MenuItem::new("Open MagicMic", true, None);
        let bypass_item = CheckMenuItem::new("Bypass Processing", true, initial_bypassed, None);
        let quit_item = MenuItem::new("Quit", true, None);

        let open_id: MenuId = open_item.id().clone();
        let bypass_id: MenuId = bypass_item.id().clone();
        let quit_id: MenuId = quit_item.id().clone();

        let menu = Menu::new();
        menu.append(&open_item)
            .map_err(|e| format!("failed to append Open menu item: {e}"))?;
        menu.append(&bypass_item)
            .map_err(|e| format!("failed to append Bypass menu item: {e}"))?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("failed to append menu separator: {e}"))?;
        menu.append(&quit_item)
            .map_err(|e| format!("failed to append Quit menu item: {e}"))?;

        let tx_menu = tx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let cmd = if event.id == open_id {
                Some(TrayCommand::OpenWindow)
            } else if event.id == bypass_id {
                Some(TrayCommand::ToggleBypass)
            } else if event.id == quit_id {
                Some(TrayCommand::Quit)
            } else {
                None
            };
            if let Some(cmd) = cmd {
                let _ = tx_menu.send(cmd);
            }
        })));

        let tx_click = tx;
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    let _ = tx_click.send(TrayCommand::OpenWindow);
                }
                _ => {}
            }
        }));

        let tray = TrayIconBuilder::new()
            .with_tooltip(tray_tooltip(false))
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| format!("failed to create tray icon: {e}"))?;

        Ok((tray, bypass_item))
    }
}

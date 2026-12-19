use crossbeam_channel::{Receiver, Sender, unbounded};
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
    _tray: Option<TrayIcon>,
    bypass_item: Option<CheckMenuItem>,
    pub receiver: Receiver<TrayCommand>,
}

impl TrayHandle {
    /// Creates the system tray icon with a programmatically drawn 32x32 RGBA mic icon.
    /// Returns a handle even if the tray subsystem fails (e.g., headless session),
    /// logging a warning instead of panicking.
    pub fn new(initial_bypassed: bool) -> Self {
        let (tx, rx) = unbounded();
        match Self::try_build(initial_bypassed, tx) {
            Ok((tray, bypass_item)) => Self {
                _tray: Some(tray),
                bypass_item: Some(bypass_item),
                receiver: rx,
            },
            Err(err) => {
                tracing::warn!("System tray unavailable: {err}");
                Self {
                    _tray: None,
                    bypass_item: None,
                    receiver: rx,
                }
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self._tray.is_some()
    }

    pub fn set_bypass_checked(&self, bypassed: bool) {
        if let Some(item) = &self.bypass_item {
            item.set_checked(bypassed);
        }
    }

    fn try_build(
        initial_bypassed: bool,
        tx: Sender<TrayCommand>,
    ) -> Result<(TrayIcon, CheckMenuItem), String> {
        let rgba = crate::icon::generate_mic_icon_rgba(32);
        let icon = Icon::from_rgba(rgba, 32, 32)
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
            .with_tooltip(format!(
                "MagicMic {} — Studio Voice Processor",
                crate::APP_VERSION
            ))
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| format!("failed to create tray icon: {e}"))?;

        Ok((tray, bypass_item))
    }
}

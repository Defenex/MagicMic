use crossbeam_channel::{Receiver, Sender, unbounded};
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    OpenWindow,
    OpenForUpdate,
    ToggleBypass,
    ReconnectAudio,
    ResetMicUsb,
    Quit,
}

/// Keeps the OS tray icon and menu alive for the full lifetime of the app.
pub struct TrayHandle {
    tray: Option<TrayIcon>,
    menu: Option<Menu>,
    bypass_item: Option<CheckMenuItem>,
    update_item: Option<MenuItem>,
    update_menu_version: RefCell<Option<String>>,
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
            Ok((tray, menu, bypass_item, update_item)) => Self {
                tray: Some(tray),
                menu: Some(menu),
                bypass_item: Some(bypass_item),
                update_item: Some(update_item),
                update_menu_version: RefCell::new(None),
                normal_icon_rgba,
                disconnected_icon_rgba,
                mic_disconnected: Cell::new(false),
                receiver: rx,
            },
            Err(err) => {
                tracing::warn!("System tray unavailable: {err}");
                Self {
                    tray: None,
                    menu: None,
                    bypass_item: None,
                    update_item: None,
                    update_menu_version: RefCell::new(None),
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

    pub fn set_update_available(&self, version: Option<&str>) {
        if self.update_menu_version.borrow().as_deref() == version {
            return;
        }
        let had_item = self.update_menu_version.borrow().is_some();
        if let (Some(menu), Some(item)) = (&self.menu, &self.update_item) {
            match version {
                Some(ver) => {
                    item.set_text(format!("Update Available ({ver})..."));
                    if !had_item {
                        let _ = menu.insert(item, 1);
                    }
                }
                None => {
                    if had_item {
                        let _ = menu.remove(item);
                    }
                }
            }
        }
        *self.update_menu_version.borrow_mut() = version.map(str::to_string);
    }

    fn try_build(
        initial_bypassed: bool,
        normal_icon_rgba: &[u8],
        tx: Sender<TrayCommand>,
    ) -> Result<(TrayIcon, Menu, CheckMenuItem, MenuItem), String> {
        let icon = Icon::from_rgba(normal_icon_rgba.to_vec(), 32, 32)
            .map_err(|e| format!("failed to construct tray icon RGBA: {e}"))?;

        let open_item = MenuItem::new("Open MagicMic", true, None);
        let update_item = MenuItem::new("Update Available...", true, None);
        let bypass_item = CheckMenuItem::new("Bypass Processing", true, initial_bypassed, None);
        let reconnect_item = MenuItem::new("Reconnect Audio", true, None);
        let reset_usb_item = MenuItem::new("Reset Mic USB Device (Admin)...", true, None);
        let quit_item = MenuItem::new("Quit", true, None);

        let open_id: MenuId = open_item.id().clone();
        let update_id: MenuId = update_item.id().clone();
        let bypass_id: MenuId = bypass_item.id().clone();
        let reconnect_id: MenuId = reconnect_item.id().clone();
        let reset_usb_id: MenuId = reset_usb_item.id().clone();
        let quit_id: MenuId = quit_item.id().clone();

        let menu = Menu::new();
        menu.append(&open_item)
            .map_err(|e| format!("failed to append Open menu item: {e}"))?;
        menu.append(&bypass_item)
            .map_err(|e| format!("failed to append Bypass menu item: {e}"))?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("failed to append menu separator: {e}"))?;
        menu.append(&reconnect_item)
            .map_err(|e| format!("failed to append Reconnect Audio menu item: {e}"))?;
        menu.append(&reset_usb_item)
            .map_err(|e| format!("failed to append Reset Mic USB menu item: {e}"))?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("failed to append menu separator: {e}"))?;
        menu.append(&quit_item)
            .map_err(|e| format!("failed to append Quit menu item: {e}"))?;

        let tx_menu = tx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let cmd = if event.id == open_id {
                Some(TrayCommand::OpenWindow)
            } else if event.id == update_id {
                Some(TrayCommand::OpenForUpdate)
            } else if event.id == bypass_id {
                Some(TrayCommand::ToggleBypass)
            } else if event.id == reconnect_id {
                Some(TrayCommand::ReconnectAudio)
            } else if event.id == reset_usb_id {
                Some(TrayCommand::ResetMicUsb)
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
            .with_menu(Box::new(menu.clone()))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| format!("failed to create tray icon: {e}"))?;

        Ok((tray, menu, bypass_item, update_item))
    }
}

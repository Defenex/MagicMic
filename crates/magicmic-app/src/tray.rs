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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyKind {
    Warning,
    Info,
}

/// Encodes `text` as UTF-16 into a fixed-size null-terminated buffer without splitting
/// surrogate pairs.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn encode_wide_fixed<const N: usize>(text: &str) -> [u16; N] {
    let mut buf = [0u16; N];
    if N == 0 {
        return buf;
    }
    let max_units = N - 1;
    let mut pos = 0usize;
    let mut tmp = [0u16; 2];
    for ch in text.chars() {
        let encoded = ch.encode_utf16(&mut tmp);
        if pos + encoded.len() > max_units {
            break;
        }
        buf[pos..pos + encoded.len()].copy_from_slice(encoded);
        pos += encoded.len();
    }
    buf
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
    #[cfg(target_os = "windows")]
    tray_hwnd: Cell<usize>,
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
                #[cfg(target_os = "windows")]
                tray_hwnd: Cell::new(0),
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
                    #[cfg(target_os = "windows")]
                    tray_hwnd: Cell::new(0),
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

    pub fn show_notification(&self, title: &str, body: &str, kind: NotifyKind, silent: bool) {
        if self.tray.is_none() {
            return;
        }
        #[cfg(target_os = "windows")]
        {
            let hwnd = self.resolve_tray_hwnd();
            if hwnd.is_null() {
                tracing::warn!("Could not locate tray_icon_app HWND for notification");
                return;
            }
            win_notify::send_balloon(hwnd, title, body, kind, silent);
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (title, body, kind, silent);
        }
    }

    #[cfg(target_os = "windows")]
    fn resolve_tray_hwnd(&self) -> *mut core::ffi::c_void {
        let cached = self.tray_hwnd.get();
        if cached != 0 {
            return cached as *mut core::ffi::c_void;
        }
        let found = win_notify::find_tray_icon_hwnd();
        if !found.is_null() {
            self.tray_hwnd.set(found as usize);
        }
        found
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

#[cfg(target_os = "windows")]
mod win_notify {
    use super::{NotifyKind, encode_wide_fixed};
    use core::ffi::c_void;

    const NIM_MODIFY: u32 = 0x0000_0001;
    const NIF_INFO: u32 = 0x0000_0010;
    const NIIF_INFO: u32 = 0x0000_0001;
    const NIIF_WARNING: u32 = 0x0000_0002;
    const NIIF_NOSOUND: u32 = 0x0000_0010;
    const NIIF_RESPECT_QUIET_TIME: u32 = 0x0000_0080;
    /// `tray-icon`'s `COUNTER` starts at 1: `TrayIconBuilder::new()` consumes 1 for
    /// `TrayIconId::new_unique()`, so `TrayIcon::new()` registers the Win32 icon with uID = 2.
    const TRAY_ICON_UID: u32 = 2;

    #[repr(C)]
    pub(super) struct NotifyIconDataW {
        cb_size: u32,
        hwnd: *mut c_void,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: *mut c_void,
        sz_tip: [u16; 128],
        dw_state: u32,
        dw_state_mask: u32,
        sz_info: [u16; 256],
        u_timeout_or_version: u32,
        sz_info_title: [u16; 64],
        dw_info_flags: u32,
        guid_item: [u8; 16],
        h_balloon_icon: *mut c_void,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(dw_message: u32, lp_data: *const NotifyIconDataW) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(
            lp_enum_func: extern "system" fn(*mut c_void, isize) -> i32,
            l_param: isize,
        ) -> i32;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn GetClassNameW(hwnd: *mut c_void, lp_class_name: *mut u16, n_max_count: i32) -> i32;
    }

    struct EnumState {
        pid: u32,
        found: *mut c_void,
    }

    extern "system" fn enum_proc(hwnd: *mut c_void, lparam: isize) -> i32 {
        let state = unsafe { &mut *(lparam as *mut EnumState) };
        let mut win_pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut win_pid);
        }
        if win_pid != state.pid {
            return 1;
        }
        let mut class_buf = [0u16; 64];
        let len = unsafe { GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32) };
        if len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..len as usize]);
            if class_name == "tray_icon_app" {
                state.found = hwnd;
                return 0;
            }
        }
        1
    }

    pub(super) fn find_tray_icon_hwnd() -> *mut c_void {
        let mut state = EnumState {
            pid: std::process::id(),
            found: std::ptr::null_mut(),
        };
        unsafe {
            EnumWindows(enum_proc, (&mut state as *mut EnumState) as isize);
        }
        state.found
    }

    pub(super) fn send_balloon(
        hwnd: *mut c_void,
        title: &str,
        body: &str,
        kind: NotifyKind,
        silent: bool,
    ) {
        let mut flags = match kind {
            NotifyKind::Warning => NIIF_WARNING,
            NotifyKind::Info => NIIF_INFO,
        } | NIIF_RESPECT_QUIET_TIME;
        if silent {
            flags |= NIIF_NOSOUND;
        }

        let nid = NotifyIconDataW {
            cb_size: std::mem::size_of::<NotifyIconDataW>() as u32,
            hwnd,
            u_id: TRAY_ICON_UID,
            u_flags: NIF_INFO,
            u_callback_message: 0,
            h_icon: std::ptr::null_mut(),
            sz_tip: [0u16; 128],
            dw_state: 0,
            dw_state_mask: 0,
            sz_info: encode_wide_fixed::<256>(body),
            u_timeout_or_version: 0,
            sz_info_title: encode_wide_fixed::<64>(title),
            dw_info_flags: flags,
            guid_item: [0u8; 16],
            h_balloon_icon: std::ptr::null_mut(),
        };

        let ok = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
        if ok == 0 {
            tracing::warn!(
                "Shell_NotifyIconW(NIF_INFO, uID={TRAY_ICON_UID}) returned FALSE: {}",
                std::io::Error::last_os_error()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_wide_fixed_truncates_safely_and_null_terminates() {
        let short = encode_wide_fixed::<8>("Hi");
        assert_eq!(short[0], b'H' as u16);
        assert_eq!(short[1], b'i' as u16);
        assert_eq!(short[2], 0);
        assert_eq!(short[7], 0);

        // Surrogate pair (4-byte UTF-8 emoji = 2 UTF-16 code units) must never split.
        let emoji = encode_wide_fixed::<4>("A🦀B");
        assert_eq!(emoji[0], b'A' as u16);
        assert_eq!(emoji[1], 0xD83E); // high surrogate of 🦀
        assert_eq!(emoji[2], 0xDD80); // low surrogate of 🦀
        assert_eq!(emoji[3], 0);

        let tight = encode_wide_fixed::<3>("A🦀");
        assert_eq!(tight[0], b'A' as u16);
        assert_eq!(tight[1], 0); // emoji did not fit without splitting
        assert_eq!(tight[2], 0);

        let long_unicode = encode_wide_fixed::<64>(&"Microphone — ".repeat(10));
        assert_eq!(long_unicode[63], 0);
    }

    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    #[test]
    fn notify_icon_data_w_matches_win64_size() {
        assert_eq!(std::mem::size_of::<win_notify::NotifyIconDataW>(), 976);
    }
}

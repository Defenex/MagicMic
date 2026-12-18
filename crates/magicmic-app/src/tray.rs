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
        let rgba = generate_mic_icon_rgba(32);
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
            .with_tooltip("MagicMic — Studio Voice Processor")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| format!("failed to create tray icon: {e}"))?;

        Ok((tray, bypass_item))
    }
}

/// Generates a crisp anti-aliased RGBA microphone badge icon (no external .ico required).
pub fn generate_mic_icon_rgba(size: u32) -> Vec<u8> {
    let s = size.max(1);
    let mut pixels = vec![0u8; (s as usize) * (s as usize) * 4];
    let inv = 1.0 / s as f32;

    for y in 0..s {
        for x in 0..s {
            // 2x2 supersampling for crisp edges
            let mut acc_r = 0.0_f32;
            let mut acc_g = 0.0_f32;
            let mut acc_b = 0.0_f32;
            let mut acc_a = 0.0_f32;

            for sy in 0..2 {
                for sx in 0..2 {
                    let u = (x as f32 + 0.25 + 0.5 * sx as f32) * inv;
                    let v = (y as f32 + 0.25 + 0.5 * sy as f32) * inv;
                    let (r, g, b, a) = sample_mic_icon(u, v);
                    acc_r += r * a;
                    acc_g += g * a;
                    acc_b += b * a;
                    acc_a += a;
                }
            }

            let idx = ((y * s + x) as usize) * 4;
            if acc_a > 0.001 {
                let r = (acc_r / acc_a).clamp(0.0, 1.0);
                let g = (acc_g / acc_a).clamp(0.0, 1.0);
                let b = (acc_b / acc_a).clamp(0.0, 1.0);
                let a = (acc_a * 0.25).clamp(0.0, 1.0);
                pixels[idx] = (r * 255.0).round() as u8;
                pixels[idx + 1] = (g * 255.0).round() as u8;
                pixels[idx + 2] = (b * 255.0).round() as u8;
                pixels[idx + 3] = (a * 255.0).round() as u8;
            }
        }
    }

    pixels
}

fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    let mx = qx.max(0.0);
    let my = qy.max(0.0);
    (mx * mx + my * my).sqrt() + qx.max(qy).min(0.0) - r
}

fn sample_mic_icon(u: f32, v: f32) -> (f32, f32, f32, f32) {
    let cx = u - 0.5;
    let cy = v - 0.5;

    // Rounded dark studio badge background
    let badge_d = sd_rounded_box(cx, cy, 0.46, 0.46, 0.14);
    if badge_d > 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }

    // Subtle dark gradient background (#181B22 -> #111318) with cyan ring
    let t = v.clamp(0.0, 1.0);
    let mut r = 0.11 - 0.03 * t;
    let mut g = 0.13 - 0.03 * t;
    let mut b = 0.17 - 0.03 * t;

    if badge_d > -0.045 {
        // Studio cyan border highlight
        r = 0x38 as f32 / 255.0;
        g = 0xBD as f32 / 255.0;
        b = 0xF8 as f32 / 255.0;
    }

    // Mic capsule (centered slightly high)
    let capsule_d = sd_rounded_box(cx, v - 0.37, 0.13, 0.21, 0.125);
    let in_capsule = capsule_d <= 0.0;

    // U-shaped cradle arc
    let arc_cy = v - 0.44;
    let arc_dist = (cx * cx + arc_cy * arc_cy).sqrt();
    let in_cradle = v >= 0.42 && v <= 0.69 && (arc_dist - 0.22).abs() <= 0.035;

    // Stem + base
    let in_stem = cx.abs() <= 0.034 && v >= 0.64 && v <= 0.80;
    let in_base = sd_rounded_box(cx, v - 0.81, 0.16, 0.034, 0.028) <= 0.0;

    if in_capsule {
        // Crisp cyan capsule with subtle top sheen
        let sheen = (1.0 - ((v - 0.18) / 0.35).clamp(0.0, 1.0)) * 0.16;
        r = (0x38 as f32 / 255.0 + sheen).min(1.0);
        g = (0xBD as f32 / 255.0 + sheen).min(1.0);
        b = (0xF8 as f32 / 255.0 + sheen * 0.5).min(1.0);
    } else if in_cradle || in_stem || in_base {
        // Crisp light studio silver (#E6EAF2)
        r = 0xE6 as f32 / 255.0;
        g = 0xEA as f32 / 255.0;
        b = 0xF2 as f32 / 255.0;
    }

    (r, g, b, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_icon_rgba_has_expected_dimensions_and_transparency() {
        let rgba = generate_mic_icon_rgba(32);
        assert_eq!(rgba.len(), 32 * 32 * 4);

        // Corner pixel should be transparent outside rounded badge.
        assert_eq!(rgba[3], 0);

        // Center pixel (inside mic capsule) should be opaque and strongly cyan/blue.
        let center_idx = ((12 * 32 + 16) * 4) as usize;
        assert_eq!(rgba[center_idx + 3], 255);
        assert!(rgba[center_idx + 2] > rgba[center_idx]);
    }

    #[test]
    fn mic_icon_rgba_handles_small_and_large_sizes() {
        assert_eq!(generate_mic_icon_rgba(16).len(), 16 * 16 * 4);
        assert_eq!(generate_mic_icon_rgba(64).len(), 64 * 64 * 4);
        assert_eq!(generate_mic_icon_rgba(0).len(), 4);
    }
}

use crate::components::TooltipExt;
use crate::theme;
use gpui::{
    App, Bounds, Div, ElementId, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    PathBuilder, Pixels, SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
    canvas, div, fill, point, px, size,
};
use magicmic_core::{EqBandKind, EqBandParams, EqParams};
use std::f32::consts::PI;
use std::sync::Arc;

pub const DEFAULT_SAMPLE_RATE: f32 = 48_000.0;
pub const METER_MIN_DB: f32 = -60.0;
pub const METER_MAX_DB: f32 = 0.0;

/// Maps a dBFS level linearly into `0.0..=1.0` for meter rendering.
pub fn db_to_meter_norm(db: f32, min_db: f32, max_db: f32) -> f32 {
    if !db.is_finite() || max_db <= min_db {
        return 0.0;
    }
    ((db - min_db) / (max_db - min_db)).clamp(0.0, 1.0)
}

/// Formats a dBFS readout cleanly for compact UI labels.
pub fn format_db(db: f32) -> String {
    if !db.is_finite() || db <= -80.0 {
        "-∞ dB".to_string()
    } else if db > 0.0 {
        format!("+{db:.1} dB")
    } else {
        format!("{db:.1} dB")
    }
}

/// Downsamples a mono PCM buffer into `num_bins` absolute peak envelopes (`0.0..=1.0`).
pub fn downsample_waveform(samples: &[f32], num_bins: usize) -> Vec<f32> {
    if num_bins == 0 {
        return Vec::new();
    }
    if samples.is_empty() {
        return vec![0.0; num_bins];
    }

    let mut out = Vec::with_capacity(num_bins);
    let len = samples.len();
    for i in 0..num_bins {
        let start = (i * len) / num_bins;
        let end = (((i + 1) * len) / num_bins).max(start + 1).min(len);
        let mut peak = 0.0_f32;
        for &s in &samples[start..end] {
            if s.is_finite() {
                let a = s.abs();
                if a > peak {
                    peak = a;
                }
            }
        }
        out.push(peak.clamp(0.0, 1.0));
    }
    out
}

/// Analytical RBJ biquad magnitude response (in dB) mirroring `magicmic-core`'s `EqBandParams`.
pub fn eq_band_magnitude_db(band: &EqBandParams, freq_hz: f32, sample_rate: f32) -> f32 {
    if band.gain_db.abs() < 1e-4 || !freq_hz.is_finite() || freq_hz <= 0.0 || sample_rate <= 0.0 {
        return 0.0;
    }
    let f0 = band.freq_hz.clamp(20.0, sample_rate * 0.45);
    let q = band.q.clamp(0.1, 18.0);
    let a = 10.0_f32.powf(band.gain_db / 40.0);
    let w0 = 2.0 * PI * f0 / sample_rate;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / (2.0 * q);

    let (b0, b1, b2, a0, a1, a2) = match band.kind {
        EqBandKind::Peaking => (
            1.0 + alpha * a,
            -2.0 * cos_w0,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos_w0,
            1.0 - alpha / a,
        ),
        EqBandKind::LowShelf => {
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
            )
        }
        EqBandKind::HighShelf => {
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
            )
        }
    };

    let w = 2.0 * PI * freq_hz / sample_rate;
    let cw = w.cos();
    let sw = w.sin();
    let c2w = (2.0 * w).cos();
    let s2w = (2.0 * w).sin();

    // H(e^jw) = (b0 + b1*z^-1 + b2*z^-2) / (a0 + a1*z^-1 + a2*z^-2)
    let num_re = b0 + b1 * cw + b2 * c2w;
    let num_im = -(b1 * sw + b2 * s2w);
    let den_re = a0 + a1 * cw + a2 * c2w;
    let den_im = -(a1 * sw + a2 * s2w);

    let num_sq = num_re * num_re + num_im * num_im;
    let den_sq = (den_re * den_re + den_im * den_im).max(1e-18);
    let mag_sq = (num_sq / den_sq).max(1e-12);
    10.0 * mag_sq.log10()
}

/// Samples the composite 5-band EQ frequency response logarithmically between `min_hz` and `max_hz`.
pub fn sample_eq_curve(
    eq: &EqParams,
    num_points: usize,
    min_hz: f32,
    max_hz: f32,
    sample_rate: f32,
) -> Vec<(f32, f32)> {
    if num_points == 0 {
        return Vec::new();
    }
    let log_min = min_hz.max(1.0).ln();
    let log_max = max_hz.max(min_hz + 1.0).ln();
    let mut points = Vec::with_capacity(num_points);

    for i in 0..num_points {
        let t = if num_points == 1 {
            0.0
        } else {
            i as f32 / (num_points - 1) as f32
        };
        let freq = (log_min + t * (log_max - log_min)).exp();
        let mut total_db = 0.0_f32;
        if eq.enabled {
            for band in &eq.bands {
                total_db += eq_band_magnitude_db(band, freq, sample_rate);
            }
        }
        points.push((freq, total_db));
    }
    points
}

/// Live horizontal dBFS meter with smooth RMS bar, peak indicator, peak hold tick,
/// emerald→amber→coral gradient segments, and optional noise-gate threshold marker.
pub fn level_meter(
    label: &'static str,
    rms_db: f32,
    peak_db: f32,
    peak_hold_db: f32,
    gate_threshold_db: Option<f32>,
) -> Div {
    let rms_norm = db_to_meter_norm(rms_db, METER_MIN_DB, METER_MAX_DB);
    let peak_norm = db_to_meter_norm(peak_db, METER_MIN_DB, METER_MAX_DB);
    let hold_norm = db_to_meter_norm(peak_hold_db, METER_MIN_DB, METER_MAX_DB);
    let gate_norm = gate_threshold_db.map(|db| db_to_meter_norm(db, METER_MIN_DB, METER_MAX_DB));
    let readout = format_db(peak_db.max(rms_db));
    let readout_color = if peak_db >= -1.0 {
        theme::red()
    } else if peak_db >= -8.0 {
        theme::amber()
    } else {
        theme::text_primary()
    };

    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .flex_1()
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child(label),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(readout_color)
                        .child(readout),
                ),
        )
        .child(
            canvas(
                move |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    paint_level_bar(window, bounds, rms_norm, peak_norm, hold_norm, gate_norm);
                },
            )
            .w_full()
            .h(px(12.0)),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .text_color(theme::text_dim())
                .text_size(px(9.5))
                .child("-60")
                .child("-40")
                .child("-24")
                .child("-12")
                .child("0 dB"),
        )
}

fn paint_level_bar(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    rms_norm: f32,
    peak_norm: f32,
    hold_norm: f32,
    gate_norm: Option<f32>,
) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let x0 = f32::from(bounds.origin.x);
    let y0 = f32::from(bounds.origin.y);

    // Track background
    window.paint_quad(fill(bounds, theme::base_bg()));

    // Gradient segments: emerald (0..0.72), amber (0.72..0.90), coral (0.90..1.0)
    let segments = [
        (0.0_f32, 0.72_f32, theme::green()),
        (0.72_f32, 0.90_f32, theme::amber()),
        (0.90_f32, 1.0_f32, theme::red()),
    ];

    // Dimmed peak envelope behind bright RMS bar
    for (start, end, col) in segments {
        let seg_end = peak_norm.min(end);
        if seg_end > start {
            let sx = x0 + start * w;
            let sw = (seg_end - start) * w;
            let dim_col = Hsla { a: 0.35, ..col };
            window.paint_quad(fill(Bounds::new(point(px(sx), px(y0 + 1.0)), size(px(sw), px(h - 2.0))), dim_col));
        }
    }

    // Bright RMS fill
    for (start, end, col) in segments {
        let seg_end = rms_norm.min(end);
        if seg_end > start {
            let sx = x0 + start * w;
            let sw = (seg_end - start) * w;
            window.paint_quad(fill(Bounds::new(point(px(sx), px(y0 + 1.0)), size(px(sw), px(h - 2.0))), col));
        }
    }

    // Subtle dB grid ticks
    for norm in [0.333_f32, 0.6_f32, 0.8_f32] {
        let tx = x0 + norm * w;
        window.paint_quad(fill(
            Bounds::new(point(px(tx), px(y0)), size(px(1.0), px(h))),
            theme::with_alpha(0x111318, 160),
        ));
    }

    // Peak hold tick
    if hold_norm > 0.02 {
        let hx = (x0 + hold_norm * w - 1.5).clamp(x0, x0 + w - 2.0);
        let col = if hold_norm >= 0.98 {
            theme::red()
        } else if hold_norm >= 0.86 {
            theme::amber()
        } else {
            theme::text_primary()
        };
        window.paint_quad(fill(
            Bounds::new(point(px(hx), px(y0)), size(px(2.0), px(h))),
            col,
        ));
    }

    // Optional noise-gate threshold tick marker
    if let Some(gn) = gate_norm {
        let gx = (x0 + gn * w - 1.0).clamp(x0, x0 + w - 2.0);
        window.paint_quad(fill(
            Bounds::new(point(px(gx), px(y0 - 1.0)), size(px(2.0), px(h + 2.0))),
            theme::accent_cyan(),
        ));
    }
}

/// Right-to-left gain reduction bar for compressor / de-esser metering.
pub fn gr_meter(label: &'static str, gr_db: f32, max_gr_db: f32, color: Hsla) -> Div {
    let reduction = (-gr_db).max(0.0);
    let norm = if max_gr_db > 0.0 {
        (reduction / max_gr_db).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let text = if reduction < 0.05 {
        "0.0 dB".to_string()
    } else {
        format!("-{reduction:.1} dB")
    };

    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .w(px(110.0))
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(div().text_size(px(10.5)).text_color(theme::text_muted()).child(label))
                .child(div().text_size(px(10.5)).text_color(color).child(text)),
        )
        .child(
            canvas(
                move |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    let x0 = f32::from(bounds.origin.x);
                    let y0 = f32::from(bounds.origin.y);
                    window.paint_quad(fill(bounds, theme::base_bg()));
                    let bw = norm * w;
                    if bw > 0.5 {
                        window.paint_quad(fill(
                            Bounds::new(point(px(x0 + w - bw), px(y0 + 1.0)), size(px(bw), px(h - 2.0))),
                            color,
                        ));
                    }
                },
            )
            .w_full()
            .h(px(10.0)),
        )
}

/// Live 20 Hz–20 kHz logarithmic EQ frequency response curve.
pub fn eq_curve_canvas(eq: EqParams, height_px: f32) -> impl IntoElement {
    canvas(
        move |bounds, _, _| bounds,
        move |bounds, _, window, _| {
            paint_eq_curve(window, bounds, &eq);
        },
    )
    .w_full()
    .h(px(height_px))
    .rounded(theme::CONTROL_RADIUS)
    .border_1()
    .border_color(theme::border_subtle())
}

fn freq_to_norm_x(freq_hz: f32, min_hz: f32, max_hz: f32) -> f32 {
    let lo = min_hz.ln();
    let hi = max_hz.ln();
    ((freq_hz.max(min_hz).min(max_hz).ln() - lo) / (hi - lo)).clamp(0.0, 1.0)
}

fn paint_eq_curve(window: &mut Window, bounds: Bounds<Pixels>, eq: &EqParams) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let x0 = f32::from(bounds.origin.x);
    let y0 = f32::from(bounds.origin.y);
    let min_hz = 20.0_f32;
    let max_hz = 20_000.0_f32;
    let db_range = 12.0_f32; // -12 .. +12 dB

    // Background
    window.paint_quad(fill(bounds, theme::base_bg()));

    // Vertical frequency grid lines
    for f in [50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0, 10_000.0] {
        let gx = x0 + freq_to_norm_x(f, min_hz, max_hz) * w;
        window.paint_quad(fill(
            Bounds::new(point(px(gx), px(y0)), size(px(1.0), px(h))),
            theme::border_subtle(),
        ));
    }

    // Horizontal dB grid lines (+6, 0, -6 dB)
    for db in [-6.0_f32, 0.0_f32, 6.0_f32] {
        let ny = 0.5 - db / (2.0 * db_range);
        let gy = y0 + ny * h;
        let col = if db == 0.0 {
            theme::border_color()
        } else {
            theme::border_subtle()
        };
        window.paint_quad(fill(
            Bounds::new(point(px(x0), px(gy)), size(px(w), px(1.0))),
            col,
        ));
    }

    let zero_y = y0 + h * 0.5;
    let samples = sample_eq_curve(eq, 96, min_hz, max_hz, DEFAULT_SAMPLE_RATE);

    if samples.len() >= 2 {
        // Translucent fill relative to 0 dB line
        let mut fill_builder = PathBuilder::fill();
        let first_x = x0 + freq_to_norm_x(samples[0].0, min_hz, max_hz) * w;
        fill_builder.move_to(point(px(first_x), px(zero_y)));
        for &(freq, db) in &samples {
            let sx = x0 + freq_to_norm_x(freq, min_hz, max_hz) * w;
            let sy = y0 + (0.5 - (db / (2.0 * db_range))).clamp(0.03, 0.97) * h;
            fill_builder.line_to(point(px(sx), px(sy)));
        }
        let last_x = x0 + freq_to_norm_x(samples[samples.len() - 1].0, min_hz, max_hz) * w;
        fill_builder.line_to(point(px(last_x), px(zero_y)));
        fill_builder.close();
        if let Ok(path) = fill_builder.build() {
            let col = if eq.enabled {
                theme::with_alpha(theme::ACCENT_CYAN_HEX, 42)
            } else {
                theme::with_alpha(theme::TEXT_MUTED_HEX, 24)
            };
            window.paint_path(path, col);
        }

        // Crisp curve stroke
        let mut stroke_builder = PathBuilder::stroke(px(2.0));
        for (i, &(freq, db)) in samples.iter().enumerate() {
            let sx = x0 + freq_to_norm_x(freq, min_hz, max_hz) * w;
            let sy = y0 + (0.5 - (db / (2.0 * db_range))).clamp(0.03, 0.97) * h;
            let pt = point(px(sx), px(sy));
            if i == 0 {
                stroke_builder.move_to(pt);
            } else {
                stroke_builder.line_to(pt);
            }
        }
        if let Ok(path) = stroke_builder.build() {
            let col = if eq.enabled {
                theme::accent_cyan()
            } else {
                theme::text_dim()
            };
            window.paint_path(path, col);
        }
    }

    // 5-band marker dots
    let band_col = if eq.enabled {
        theme::accent_cyan()
    } else {
        theme::text_dim()
    };
    for band in &eq.bands {
        let bx = x0 + freq_to_norm_x(band.freq_hz, min_hz, max_hz) * w;
        let by = y0 + (0.5 - (band.gain_db / (2.0 * db_range))).clamp(0.06, 0.94) * h;
        window.paint_quad(fill(
            Bounds::new(point(px(bx - 3.5), px(by - 3.5)), size(px(7.0), px(7.0))),
            band_col,
        ));
    }
}

/// Downsampled waveform preview bar with animated loop playhead.
pub fn waveform_bar(peaks: Arc<Vec<f32>>, progress: f32, height_px: f32) -> impl IntoElement {
    let progress = progress.clamp(0.0, 1.0);
    canvas(
        move |bounds, _, _| bounds,
        move |bounds, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let mid_y = y0 + h * 0.5;

            window.paint_quad(fill(bounds, theme::base_bg()));

            // Center baseline
            window.paint_quad(fill(
                Bounds::new(point(px(x0), px(mid_y)), size(px(w), px(1.0))),
                theme::border_subtle(),
            ));

            if peaks.is_empty() {
                return;
            }

            let count = peaks.len();
            let step = w / count as f32;
            let bar_w = (step * 0.65).max(1.5);
            let max_amp = h * 0.44;

            for (i, &p) in peaks.iter().enumerate() {
                let frac = i as f32 / count as f32;
                let bh = (p.clamp(0.0, 1.0) * max_amp * 2.0).max(2.0);
                let bx = x0 + i as f32 * step;
                let by = mid_y - bh * 0.5;
                let col = if frac <= progress {
                    theme::accent_cyan()
                } else {
                    theme::with_alpha(theme::TEXT_MUTED_HEX, 95)
                };
                window.paint_quad(fill(
                    Bounds::new(point(px(bx), px(by)), size(px(bar_w), px(bh))),
                    col,
                ));
            }

            // Playhead line
            if progress > 0.0 {
                let px_pos = (x0 + progress * w - 1.0).clamp(x0, x0 + w - 2.0);
                window.paint_quad(fill(
                    Bounds::new(point(px(px_pos), px(y0)), size(px(2.0), px(h))),
                    theme::text_primary(),
                ));
            }
        },
    )
    .w_full()
    .h(px(height_px))
    .rounded(theme::CONTROL_RADIUS)
    .border_1()
    .border_color(theme::border_subtle())
}

/// Interactive slider track helper that stores its last painted bounds in `bounds_cell`
/// so click-and-drag mapping is always pixel-exact.
pub fn slider_with_bounds(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    value_text: impl Into<SharedString>,
    norm: f32,
    accent: Hsla,
    bounds_cell: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    on_press: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let norm = norm.clamp(0.0, 1.0);
    let label = label.into();
    let value_text = value_text.into();
    let paint_cell = bounds_cell.clone();

    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(px(4.0))
        .w_full()
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(div().text_xs().text_color(theme::text_muted()).child(label))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_primary())
                        .child(value_text),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(16.0))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    let b = bounds_cell.get();
                    let w = f32::from(b.size.width).max(1.0);
                    let frac = ((f32::from(event.position.x) - f32::from(b.origin.x)) / w)
                        .clamp(0.0, 1.0);
                    on_press(frac, window, cx);
                })
                .child(
                    canvas(
                        move |bounds, _, _| {
                            paint_cell.set(bounds);
                            bounds
                        },
                        move |bounds, _, window, _| {
                            let w = f32::from(bounds.size.width);
                            let h = f32::from(bounds.size.height);
                            let x0 = f32::from(bounds.origin.x);
                            let y0 = f32::from(bounds.origin.y);
                            let track_h = 5.0_f32;
                            let track_y = y0 + (h - track_h) * 0.5;

                            window.paint_quad(fill(
                                Bounds::new(point(px(x0), px(track_y)), size(px(w), px(track_h))),
                                theme::elevated_bg(),
                            ));

                            let fill_w = (norm * w).max(0.0);
                            if fill_w > 0.5 {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(px(x0), px(track_y)),
                                        size(px(fill_w), px(track_h)),
                                    ),
                                    accent,
                                ));
                            }

                            let thumb_size = 12.0_f32;
                            let tx =
                                (x0 + fill_w - thumb_size * 0.5).clamp(x0, x0 + w - thumb_size);
                            let ty = y0 + (h - thumb_size) * 0.5;
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(tx), px(ty)),
                                    size(px(thumb_size), px(thumb_size)),
                                ),
                                theme::text_primary(),
                            ));
                        },
                    )
                    .w_full()
                    .h_full(),
                ),
        )
}

/// Compact pill toggle switch styled for the warm dark studio UI.
pub fn studio_toggle(
    id: impl Into<ElementId>,
    on: bool,
    active_color: Hsla,
    on_toggle: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let track_bg = if on {
        active_color
    } else {
        theme::elevated_bg()
    };
    let border = if on {
        active_color
    } else {
        theme::border_color()
    };
    div()
        .id(id)
        .w(px(34.0))
        .h(px(18.0))
        .rounded(px(9.0))
        .bg(track_bg)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .flex()
        .items_center()
        .px(px(2.0))
        .when(on, |d| d.justify_end())
        .on_click(on_toggle)
        .child(
            div()
                .w(px(12.0))
                .h(px(12.0))
                .rounded(px(6.0))
                .bg(if on {
                    theme::base_bg()
                } else {
                    theme::text_muted()
                }),
        )
}

/// Segmented control styled with dark studio track and active highlight pill.
pub fn segmented_control(
    id_prefix: &'static str,
    options: &[&str],
    selected_idx: usize,
    tooltips: &[&str],
    on_select: impl Fn(&usize, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    debug_assert!(
        tooltips.is_empty() || tooltips.len() == options.len(),
        "segmented_control tooltips length must be empty or match options length"
    );
    let on_select = Arc::new(on_select);
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(theme::CONTROL_RADIUS)
        .bg(theme::base_bg())
        .border_1()
        .border_color(theme::border_subtle());

    for (idx, &opt) in options.iter().enumerate() {
        let active = idx == selected_idx;
        let cb = on_select.clone();
        row = row.child(
            div()
                .id(SharedString::from(format!("{id_prefix}-{idx}")))
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(4.0))
                .text_xs()
                .cursor_pointer()
                .bg(if active {
                    theme::elevated_bg()
                } else {
                    gpui::transparent_black()
                })
                .text_color(if active {
                    theme::accent_cyan()
                } else {
                    theme::text_muted()
                })
                .font_weight(if active {
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::NORMAL
                })
                .hover(|s| s.text_color(theme::text_primary()))
                .when_some(
                    tooltips.get(idx).copied().filter(|t| !t.is_empty()),
                    |d, tip| d.text_tooltip(tip),
                )
                .on_click(move |_, window, cx| cb(&idx, window, cx))
                .child(opt.to_string()),
        );
    }

    row
}

/// Small crisp status badge pill.
pub fn badge(text: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(99.0))
        .bg(bg)
        .text_size(px(10.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(text.into())
}

// Re-export FluentBuilder helper locally for `studio_toggle`.
use gpui::prelude::FluentBuilder;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_to_meter_norm_clamps_and_maps_linearly() {
        assert!((db_to_meter_norm(-60.0, -60.0, 0.0) - 0.0).abs() < 1e-6);
        assert!((db_to_meter_norm(-30.0, -60.0, 0.0) - 0.5).abs() < 1e-6);
        assert!((db_to_meter_norm(0.0, -60.0, 0.0) - 1.0).abs() < 1e-6);
        assert!((db_to_meter_norm(-120.0, -60.0, 0.0) - 0.0).abs() < 1e-6);
        assert!((db_to_meter_norm(6.0, -60.0, 0.0) - 1.0).abs() < 1e-6);
        assert!((db_to_meter_norm(f32::NAN, -60.0, 0.0) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn downsample_waveform_computes_bin_peaks_safely() {
        assert!(downsample_waveform(&[], 0).is_empty());
        assert_eq!(downsample_waveform(&[], 4), vec![0.0; 4]);

        let samples = vec![0.0, 0.2, -0.5, 0.1, 0.0, 0.8, -0.3, 0.0];
        let peaks = downsample_waveform(&samples, 2);
        assert_eq!(peaks.len(), 2);
        assert!((peaks[0] - 0.5).abs() < 1e-6);
        assert!((peaks[1] - 0.8).abs() < 1e-6);
    }

    #[test]
    fn eq_curve_sampling_matches_band_gains_logarithmically() {
        let mut eq = EqParams::default();
        for b in &mut eq.bands {
            b.gain_db = 0.0;
        }
        eq.bands[2].freq_hz = 1000.0;
        eq.bands[2].gain_db = 6.0;
        eq.bands[2].q = 2.0;

        let curve = sample_eq_curve(&eq, 65, 20.0, 20_000.0, DEFAULT_SAMPLE_RATE);
        assert_eq!(curve.len(), 65);
        assert!((curve.first().unwrap().0 - 20.0).abs() < 0.01);
        assert!((curve.last().unwrap().0 - 20_000.0).abs() < 0.5);

        let near_1k = curve
            .iter()
            .min_by(|a, b| (a.0 - 1000.0).abs().partial_cmp(&(b.0 - 1000.0).abs()).unwrap())
            .unwrap();
        assert!((near_1k.1 - 6.0).abs() < 0.4, "expected ~+6 dB at 1 kHz, got {}", near_1k.1);

        let at_low = eq_band_magnitude_db(&eq.bands[2], 30.0, DEFAULT_SAMPLE_RATE);
        assert!(at_low.abs() < 0.2, "peaking band at 1kHz should not affect 30Hz much: {at_low}");

        eq.enabled = false;
        let bypassed = sample_eq_curve(&eq, 16, 20.0, 20_000.0, DEFAULT_SAMPLE_RATE);
        assert!(bypassed.iter().all(|&(_, db)| db.abs() < 1e-6));
    }

    #[test]
    fn eq_shelf_bands_boost_respective_ends() {
        let low = EqBandParams {
            kind: EqBandKind::LowShelf,
            freq_hz: 120.0,
            gain_db: 4.0,
            q: 0.707,
        };
        assert!(eq_band_magnitude_db(&low, 30.0, DEFAULT_SAMPLE_RATE) > 3.2);
        assert!(eq_band_magnitude_db(&low, 10_000.0, DEFAULT_SAMPLE_RATE).abs() < 0.2);

        let high = EqBandParams {
            kind: EqBandKind::HighShelf,
            freq_hz: 10_000.0,
            gain_db: -4.0,
            q: 0.707,
        };
        assert!(eq_band_magnitude_db(&high, 18_000.0, DEFAULT_SAMPLE_RATE) < -3.0);
        assert!(eq_band_magnitude_db(&high, 200.0, DEFAULT_SAMPLE_RATE).abs() < 0.2);
    }
}

/// Generates a crisp anti-aliased RGBA microphone badge icon (no external .ico required).
pub fn generate_mic_icon_rgba(size: u32) -> Vec<u8> {
    generate_mic_icon_rgba_styled(size, false)
}

/// Generates an amber-tinted disconnected variant of the microphone badge icon
/// with a warning dot in the bottom-right corner for clear tray visibility at 16x16.
pub fn generate_mic_icon_disconnected_rgba(size: u32) -> Vec<u8> {
    generate_mic_icon_rgba_styled(size, true)
}

fn generate_mic_icon_rgba_styled(size: u32, disconnected: bool) -> Vec<u8> {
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
                    let (r, g, b, a) = sample_mic_icon_styled(u, v, disconnected);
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

/// Encodes the procedural microphone icon into a multi-resolution Windows `.ico` file
/// containing uncompressed 32-bit BGRA DIB images (with 1-bpp AND masks).
#[allow(dead_code)]
pub fn encode_ico(sizes: &[u32]) -> Vec<u8> {
    let count = sizes.len();
    let header_len = 6 + count * 16;

    let mut entries = Vec::with_capacity(count);
    let mut payloads: Vec<Vec<u8>> = Vec::with_capacity(count);
    let mut offset = header_len;

    for &size in sizes {
        let rgba = generate_mic_icon_rgba(size);
        let xor_len = (size as usize) * (size as usize) * 4;
        let and_row_bytes = (size as usize).div_ceil(32) * 4;
        let and_len = and_row_bytes * (size as usize);

        let mut dib = Vec::with_capacity(40 + xor_len + and_len);
        // BITMAPINFOHEADER (40 bytes)
        dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
        dib.extend_from_slice(&(size as i32).to_le_bytes()); // biWidth
        dib.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
        dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
        dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
        dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression (BI_RGB)
        dib.extend_from_slice(&((xor_len + and_len) as u32).to_le_bytes()); // biSizeImage
        dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
        dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
        dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
        dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

        // Bottom-up BGRA XOR mask
        for y in (0..size as usize).rev() {
            for x in 0..size as usize {
                let i = (y * (size as usize) + x) * 4;
                let r = rgba[i];
                let g = rgba[i + 1];
                let b = rgba[i + 2];
                let a = rgba[i + 3];
                dib.push(b);
                dib.push(g);
                dib.push(r);
                dib.push(a);
            }
        }

        // Bottom-up 1-bpp AND mask (1 = transparent, 0 = opaque)
        let mut and_mask = vec![0u8; and_len];
        for (dst_row, y) in (0..size as usize).rev().enumerate() {
            let row_start = dst_row * and_row_bytes;
            for x in 0..size as usize {
                let a = rgba[(y * (size as usize) + x) * 4 + 3];
                if a < 128 {
                    and_mask[row_start + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        dib.extend_from_slice(&and_mask);

        let dim_byte = if size >= 256 { 0u8 } else { size as u8 };
        entries.push((dim_byte, dib.len() as u32, offset as u32));
        offset += dib.len();
        payloads.push(dib);
    }

    let mut ico = Vec::with_capacity(offset);
    // ICONDIR (6 bytes)
    ico.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    ico.extend_from_slice(&1u16.to_le_bytes()); // idType (1 = icon)
    ico.extend_from_slice(&(count as u16).to_le_bytes()); // idCount

    // ICONDIRENTRY table
    for (dim_byte, bytes_in_res, image_offset) in entries {
        ico.push(dim_byte); // bWidth
        ico.push(dim_byte); // bHeight
        ico.push(0); // bColorCount
        ico.push(0); // bReserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        ico.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        ico.extend_from_slice(&bytes_in_res.to_le_bytes()); // dwBytesInRes
        ico.extend_from_slice(&image_offset.to_le_bytes()); // dwImageOffset
    }

    for payload in payloads {
        ico.extend_from_slice(&payload);
    }

    ico
}

fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    let mx = qx.max(0.0);
    let my = qy.max(0.0);
    (mx * mx + my * my).sqrt() + qx.max(qy).min(0.0) - r
}

fn sample_mic_icon_styled(u: f32, v: f32, disconnected: bool) -> (f32, f32, f32, f32) {
    let (accent_r, accent_g, accent_b) = if disconnected {
        (0xF5 as f32 / 255.0, 0x9E as f32 / 255.0, 0x0B as f32 / 255.0)
    } else {
        (0x38 as f32 / 255.0, 0xBD as f32 / 255.0, 0xF8 as f32 / 255.0)
    };

    if disconnected {
        let dx = u - 0.76;
        let dy = v - 0.76;
        let badge_dot_dist = (dx * dx + dy * dy).sqrt();
        if badge_dot_dist <= 0.20 {
            return if badge_dot_dist <= 0.15 {
                (accent_r, accent_g, accent_b, 1.0)
            } else {
                // Dark ring matching background (~#14171E)
                (0x14 as f32 / 255.0, 0x17 as f32 / 255.0, 0x1E as f32 / 255.0, 1.0)
            };
        }
    }

    let cx = u - 0.5;
    let cy = v - 0.5;

    // Rounded dark studio badge background
    let badge_d = sd_rounded_box(cx, cy, 0.46, 0.46, 0.14);
    if badge_d > 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }

    // Subtle dark gradient background (#181B22 -> #111318) with accent ring
    let t = v.clamp(0.0, 1.0);
    let mut r = 0.11 - 0.03 * t;
    let mut g = 0.13 - 0.03 * t;
    let mut b = 0.17 - 0.03 * t;

    if badge_d > -0.045 {
        // Studio cyan (or amber when disconnected) border highlight
        r = accent_r;
        g = accent_g;
        b = accent_b;
    }

    // Mic capsule (centered slightly high)
    let capsule_d = sd_rounded_box(cx, v - 0.37, 0.13, 0.21, 0.125);
    let in_capsule = capsule_d <= 0.0;

    // U-shaped cradle arc
    let arc_cy = v - 0.44;
    let arc_dist = (cx * cx + arc_cy * arc_cy).sqrt();
    let in_cradle = (0.42..=0.69).contains(&v) && (arc_dist - 0.22).abs() <= 0.035;

    // Stem + base
    let in_stem = cx.abs() <= 0.034 && (0.64..=0.80).contains(&v);
    let in_base = sd_rounded_box(cx, v - 0.81, 0.16, 0.034, 0.028) <= 0.0;

    if in_capsule {
        // Crisp accent capsule with subtle top sheen
        let sheen = (1.0 - ((v - 0.18) / 0.35).clamp(0.0, 1.0)) * 0.16;
        r = (accent_r + sheen).min(1.0);
        g = (accent_g + sheen).min(1.0);
        b = (accent_b + sheen * 0.5).min(1.0);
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
    fn disconnected_mic_icon_rgba_is_amber_tinted() {
        let rgba = generate_mic_icon_disconnected_rgba(32);
        assert_eq!(rgba.len(), 32 * 32 * 4);

        // Top-left corner pixel should remain transparent outside rounded badge.
        assert_eq!(rgba[3], 0);

        // Capsule center pixel (row 12, col 16) should be opaque and strongly amber (r > b).
        let center_idx = ((12 * 32 + 16) * 4) as usize;
        assert_eq!(rgba[center_idx + 3], 255);
        assert!(rgba[center_idx] > rgba[center_idx + 2]);
    }

    #[test]
    fn mic_icon_rgba_handles_small_and_large_sizes() {
        assert_eq!(generate_mic_icon_rgba(16).len(), 16 * 16 * 4);
        assert_eq!(generate_mic_icon_rgba(64).len(), 64 * 64 * 4);
        assert_eq!(generate_mic_icon_rgba(0).len(), 4);
    }

    #[test]
    fn ico_encoder_produces_valid_multi_size_header() {
        let ico = encode_ico(&[16, 32, 256]);
        assert!(ico.len() > 6 + 3 * 16);
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 3, 0]);

        // 3rd entry represents 256x256, encoded as 0, 0 in ICONDIRENTRY.
        let third_entry = 6 + 2 * 16;
        assert_eq!(ico[third_entry], 0);
        assert_eq!(ico[third_entry + 1], 0);

        for i in 0..3 {
            let e = 6 + i * 16;
            let bytes_in_res =
                u32::from_le_bytes([ico[e + 8], ico[e + 9], ico[e + 10], ico[e + 11]]) as usize;
            let offset =
                u32::from_le_bytes([ico[e + 12], ico[e + 13], ico[e + 14], ico[e + 15]]) as usize;
            assert!(offset + bytes_in_res <= ico.len());

            // BITMAPINFOHEADER size == 40, biBitCount == 32.
            let bi_size = u32::from_le_bytes([
                ico[offset],
                ico[offset + 1],
                ico[offset + 2],
                ico[offset + 3],
            ]);
            let bi_bit_count = u16::from_le_bytes([ico[offset + 14], ico[offset + 15]]);
            assert_eq!(bi_size, 40);
            assert_eq!(bi_bit_count, 32);
        }
    }
}

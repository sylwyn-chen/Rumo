use std::fs;
use std::path::Path;

use anyhow::Result;
use egui::IconData;

pub const APP_ICON_SIZE: u32 = 256;

pub fn build_rumo_app_icon() -> IconData {
    build_rumo_app_icon_sized(APP_ICON_SIZE)
}

pub fn build_rumo_app_icon_sized(size: u32) -> IconData {
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let inv_size = 1.0_f32 / size as f32;

    const SS: usize = 4;
    const OFFSETS: [f32; SS] = [0.125, 0.375, 0.625, 0.875];
    let inv_samples = 1.0_f32 / (SS * SS) as f32;

    for y in 0..size {
        for x in 0..size {
            let mut acc_r = 0.0_f32;
            let mut acc_g = 0.0_f32;
            let mut acc_b = 0.0_f32;
            let mut acc_a = 0.0_f32;

            for &oy in &OFFSETS {
                let ny = ((y as f32 + oy) * inv_size) * 2.0 - 1.0;
                for &ox in &OFFSETS {
                    let nx = ((x as f32 + ox) * inv_size) * 2.0 - 1.0;
                    let (r, g, b, a) = sample_logo_pixel(nx, ny);
                    acc_r += r * a;
                    acc_g += g * a;
                    acc_b += b * a;
                    acc_a += a;
                }
            }

            let a = (acc_a * inv_samples).clamp(0.0, 1.0);
            let idx = ((y * size + x) * 4) as usize;
            if a > 1e-5 {
                let inv_a = 1.0 / (acc_a.max(1e-5));
                rgba[idx] = ((acc_r * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                rgba[idx + 1] = ((acc_g * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                rgba[idx + 2] = ((acc_b * inv_a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                rgba[idx + 3] = (a * 255.0 + 0.5) as u8;
            }
        }
    }

    IconData {
        rgba,
        width: size,
        height: size,
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn blend_over(dst: (f32, f32, f32, f32), src: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    let out_a = src.3 + dst.3 * (1.0 - src.3);
    if out_a <= 1e-6 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let r = (src.0 * src.3 + dst.0 * dst.3 * (1.0 - src.3)) / out_a;
    let g = (src.1 * src.3 + dst.1 * dst.3 * (1.0 - src.3)) / out_a;
    let b = (src.2 * src.3 + dst.2 * dst.3 * (1.0 - src.3)) / out_a;
    (r, g, b, out_a)
}

#[inline]
fn squircle_sdf(x: f32, y: f32, half: f32) -> f32 {
    let p = 4.6_f32;
    let ax = (x.abs() / half).powf(p);
    let ay = (y.abs() / half).powf(p);
    ((ax + ay).powf(1.0 / p) - 1.0) * half
}

#[inline]
fn leaf_half_width(y: f32) -> f32 {
    let y_top = -0.52_f32;
    let y_bot = 0.34_f32;
    if y <= y_top || y >= y_bot {
        return 0.0;
    }
    let t = (y - y_top) / (y_bot - y_top);
    let s = (std::f32::consts::PI * t).sin();
    0.345 * s.powf(0.84) * (0.86 + 0.24 * t)
}

fn sample_logo_pixel(x: f32, y: f32) -> (f32, f32, f32, f32) {
    let mut color = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);

    let shadow_d = squircle_sdf(x, y - 0.045, 0.815);
    if shadow_d < 0.14 {
        let shadow_a = (1.0 - smoothstep(-0.02, 0.13, shadow_d)) * 0.28;
        color = blend_over(color, (0.01, 0.05, 0.04, shadow_a));
    }

    let body_d = squircle_sdf(x, y, 0.81);
    let body_mask = 1.0 - smoothstep(-0.008, 0.008, body_d);
    if body_mask <= 0.0 {
        return color;
    }

    let diag = ((x + y) * 0.5 + 0.85) / 1.7;
    let diag = diag.clamp(0.0, 1.0);
    let mut bg_r = lerp(0.075, 0.024, diag);
    let mut bg_g = lerp(0.245, 0.105, diag);
    let mut bg_b = lerp(0.205, 0.086, diag);

    let glow_dist = (x * x + (y + 0.06) * (y + 0.06)).sqrt();
    let glow = (1.0 - smoothstep(0.0, 0.78, glow_dist)) * 0.36;
    bg_r = lerp(bg_r, 0.04, glow);
    bg_g = lerp(bg_g, 0.52, glow);
    bg_b = lerp(bg_b, 0.28, glow);

    let top_sheen = (1.0 - smoothstep(-0.82, -0.18, y)) * 0.10;
    bg_r += top_sheen;
    bg_g += top_sheen * 1.15;
    bg_b += top_sheen * 1.05;

    let rim = (1.0 - smoothstep(0.0, 0.026, (-body_d).abs())) * 0.22;
    let rim_top = 1.0 - smoothstep(-0.6, 0.4, y);
    let rim_v = rim * (0.45 + 0.55 * rim_top);
    bg_r = (bg_r + rim_v * 0.65).min(1.0);
    bg_g = (bg_g + rim_v * 0.95).min(1.0);
    bg_b = (bg_b + rim_v * 0.82).min(1.0);

    color = blend_over(color, (bg_r, bg_g, bg_b, body_mask));

    for &(cy, rx, ry, alpha) in &[(0.34_f32, 0.47_f32, 0.135_f32, 0.34_f32), (0.45, 0.43, 0.12, 0.22)]
    {
        if y > cy - 0.02 {
            let ex = x / rx;
            let ey = (y - cy) / ry;
            let radial = (ex * ex + ey * ey).sqrt();
            let ring_d = (radial - 1.0).abs() * ry;
            let ring_mask = (1.0 - smoothstep(0.015, 0.032, ring_d)) * body_mask;
            if ring_mask > 0.0 {
                let side_fade = 1.0 - smoothstep(0.75, 1.02, ex.abs());
                color = blend_over(
                    color,
                    (0.55, 0.96, 0.78, ring_mask * alpha * (0.35 + 0.65 * side_fade)),
                );
            }
        }
    }

    if (0.28..=0.51).contains(&y) {
        let stem_w = lerp(0.030, 0.020, (y - 0.28) / 0.23);
        let stem_d = x.abs() - stem_w;
        let stem_mask = (1.0 - smoothstep(-0.008, 0.008, stem_d))
            * (1.0 - smoothstep(0.495, 0.515, y))
            * body_mask;
        if stem_mask > 0.0 {
            color = blend_over(color, (0.76, 0.96, 0.86, stem_mask * 0.92));
        }
    }

    let sh_hw = leaf_half_width(y - 0.035);
    if sh_hw > 0.0 {
        let sh_d = x.abs() - sh_hw;
        let sh_m = (1.0 - smoothstep(-0.015, 0.045, sh_d)) * 0.30 * body_mask;
        if sh_m > 0.0 {
            color = blend_over(color, (0.01, 0.07, 0.04, sh_m));
        }
    }

    let hw = leaf_half_width(y);
    if hw > 0.0 {
        let leaf_d = x.abs() - hw;
        let leaf_mask = (1.0 - smoothstep(-0.008, 0.008, leaf_d)) * body_mask;
        if leaf_mask > 0.0 {
            let ty = ((y + 0.52) / 0.86).clamp(0.0, 1.0);
            let side = smoothstep(-0.012, 0.012, x);
            let lr = lerp(0.11, 0.00, ty);
            let lg = lerp(0.95, 0.78, ty);
            let lb = lerp(0.48, 0.35, ty);

            let rr = lerp(0.00, 0.00, ty);
            let rg = lerp(0.75, 0.54, ty);
            let rb = lerp(0.34, 0.24, ty);

            let mut fr = lerp(lr, rr, side);
            let mut fg = lerp(lg, rg, side);
            let mut fb = lerp(lb, rb, side);

            let vein_t = smoothstep(0.08, 0.88, ty);
            let vein_w = lerp(0.007, 0.017, vein_t);
            let vein = (1.0 - smoothstep(0.0, vein_w, x.abs())) * (0.28 + 0.58 * vein_t);
            fr = lerp(fr, 0.90, vein);
            fg = lerp(fg, 1.00, vein);
            fb = lerp(fb, 0.95, vein);

            color = blend_over(color, (fr, fg, fb, leaf_mask));
        }
    }

    color
}

pub fn export_logo_png(path: &Path, size: u32) -> Result<()> {
    let icon = build_rumo_app_icon_sized(size);
    let bytes = encode_rgba_png(icon.width, icon.height, &icon.rgba);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(path, bytes)?;
    Ok(())
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let row_bytes = (width as usize) * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * (height as usize));
    for y in 0..(height as usize) {
        raw.push(0);
        let start = y * row_bytes;
        raw.extend_from_slice(&rgba[start..start + row_bytes]);
    }

    let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65535 + 1) * 5 + 6);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let chunks: Vec<&[u8]> = if raw.is_empty() {
        vec![&[]]
    } else {
        raw.chunks(65535).collect()
    };
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_final = u8::from(idx + 1 == chunks.len());
        let len = chunk.len() as u16;
        zlib.push(is_final);
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6;
    ihdr[10] = 0;
    ihdr[11] = 0;
    ihdr[12] = 0;
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_ieee(chunk_type, data);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + u32::from(b)) % MOD;
        s2 = (s2 + s1) % MOD;
    }
    (s2 << 16) | s1
}

fn crc32_ieee(prefix: &[u8], data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in prefix.iter().chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_256px_rumo_app_icon() {
        let icon = build_rumo_app_icon();
        assert_eq!(icon.width, APP_ICON_SIZE);
        assert_eq!(icon.height, APP_ICON_SIZE);
        assert_eq!(icon.rgba.len(), (APP_ICON_SIZE * APP_ICON_SIZE * 4) as usize);
        assert_eq!(icon.rgba[3], 0);
        let mid = ((APP_ICON_SIZE / 2) * APP_ICON_SIZE + (APP_ICON_SIZE / 2)) as usize * 4;
        assert!(icon.rgba[mid + 3] > 240);
        assert!(icon.rgba[mid + 1] > icon.rgba[mid]);
    }

    #[test]
    fn encodes_valid_png_structure() {
        let icon = build_rumo_app_icon_sized(32);
        let bytes = encode_rgba_png(icon.width, icon.height, &icon.rgba);
        assert_eq!(&bytes[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&bytes[12..16], b"IHDR");
        assert_eq!(&bytes[bytes.len() - 8..bytes.len() - 4], b"IEND");
    }
}

use egui::ColorImage;

use crate::minecraft::presets::WorldResolutionMode;
use crate::ui::theme::BadgeTone;

const PREVIEW_3D_WORLD_JPG: &[u8] = include_bytes!("../../assets/preview_3d_world.jpg");

#[derive(Debug, Clone)]
pub struct PreviewSource {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

/// Decodes the embedded Cartier RP 3D world preview JPEG into RGB24 bytes.
pub fn decode_preview_source() -> Result<PreviewSource, String> {
    let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(PREVIEW_3D_WORLD_JPG));
    let pixels = decoder
        .decode()
        .map_err(|e| format!("JPEG preview decode failed: {}", e))?;
    let info = decoder
        .info()
        .ok_or_else(|| "JPEG preview missing header info".to_string())?;
    let width = info.width as usize;
    let height = info.height as usize;

    let rgb = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => pixels,
        jpeg_decoder::PixelFormat::L8 => {
            let mut out = Vec::with_capacity(width * height * 3);
            for &g in &pixels {
                out.extend_from_slice(&[g, g, g]);
            }
            out
        }
        jpeg_decoder::PixelFormat::CMYK32 => {
            let mut out = Vec::with_capacity(width * height * 3);
            for chunk in pixels.chunks_exact(4) {
                let c = chunk[0] as f32 / 255.0;
                let m = chunk[1] as f32 / 255.0;
                let y = chunk[2] as f32 / 255.0;
                let k = chunk[3] as f32 / 255.0;
                let r = ((1.0 - c) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8;
                let g = ((1.0 - m) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8;
                let b = ((1.0 - y) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8;
                out.extend_from_slice(&[r, g, b]);
            }
            out
        }
        other => return Err(format!("Unsupported JPEG pixel format: {:?}", other)),
    };

    if rgb.len() != width * height * 3 {
        return Err(format!(
            "Unexpected RGB buffer size: got {}, expected {}",
            rgb.len(),
            width * height * 3
        ));
    }

    Ok(PreviewSource { width, height, rgb })
}

#[inline]
fn bilinear_sample_rgb(rgb: &[u8], w: usize, h: usize, x: f32, y: f32) -> [u8; 3] {
    let cx = x.clamp(0.0, (w - 1) as f32);
    let cy = y.clamp(0.0, (h - 1) as f32);

    let x0 = cx.floor() as usize;
    let y0 = cy.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);

    let fx = cx - x0 as f32;
    let fy = cy - y0 as f32;

    let i00 = (y0 * w + x0) * 3;
    let i10 = (y0 * w + x1) * 3;
    let i01 = (y1 * w + x0) * 3;
    let i11 = (y1 * w + x1) * 3;

    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;

    let mut out = [0u8; 3];
    for c in 0..3 {
        let v = rgb[i00 + c] as f32 * w00
            + rgb[i10 + c] as f32 * w10
            + rgb[i01 + c] as f32 * w01
            + rgb[i11 + c] as f32 * w11;
        out[c] = v.round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// Resizes an RGB24 buffer using centered bilinear sampling (matching GPU `GL_LINEAR`).
pub fn resize_rgb_bilinear(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> Vec<u8> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Vec::new();
    }
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }

    let mut out = vec![0u8; dst_w * dst_h * 3];
    let scale_x = src_w as f32 / dst_w as f32;
    let scale_y = src_h as f32 / dst_h as f32;

    for dy in 0..dst_h {
        let sy = (dy as f32 + 0.5) * scale_y - 0.5;
        let row_offset = dy * dst_w * 3;
        for dx in 0..dst_w {
            let sx = (dx as f32 + 0.5) * scale_x - 0.5;
            let px = bilinear_sample_rgb(src, src_w, src_h, sx, sy);
            let idx = row_offset + dx * 3;
            out[idx] = px[0];
            out[idx + 1] = px[1];
            out[idx + 2] = px[2];
        }
    }
    out
}

/// Generates a simulated `GL_LINEAR` scaled 3D preview at the exact dimensions of `src`:
/// downscales `src` to `(width * scale, height * scale)` and upscales back with bilinear filtering.
pub fn generate_scaled_preview_rgb(src: &PreviewSource, scale_pct: u8) -> Vec<u8> {
    let clamped = scale_pct.clamp(50, 100);
    if clamped >= 100 {
        return src.rgb.clone();
    }

    let scale = clamped as f32 / 100.0;
    let mut low_w = ((src.width as f32 * scale).round() as usize).clamp(16, src.width);
    let mut low_h = ((src.height as f32 * scale).round() as usize).clamp(9, src.height);
    if low_w < src.width && (low_w & 1) != 0 {
        low_w = (low_w + 1).min(src.width);
    }
    if low_h < src.height && (low_h & 1) != 0 {
        low_h = (low_h + 1).min(src.height);
    }

    let downscaled = resize_rgb_bilinear(&src.rgb, src.width, src.height, low_w, low_h);
    resize_rgb_bilinear(&downscaled, low_w, low_h, src.width, src.height)
}

/// Generates an `egui::ColorImage` matching `crppackoptimizer` `GL_LINEAR` blit scaling.
pub fn generate_scaled_preview_color_image(src: &PreviewSource, scale_pct: u8) -> ColorImage {
    let rgb = generate_scaled_preview_rgb(src, scale_pct);
    ColorImage::from_rgb([src.width, src.height], &rgb)
}

/// Returns a clear Romanian GPU fillrate savings estimate and badge tone for the given mode.
pub fn fillrate_savings_info_ro(mode: WorldResolutionMode, target_fps: u32) -> (String, BadgeTone) {
    match mode {
        WorldResolutionMode::Auto => (
            format!(
                "Dinamic 50%-100% (țintă {} FPS): economisește până la 4x pixeli 3D când scade FPS-ul",
                target_fps
            ),
            BadgeTone::Cyan,
        ),
        WorldResolutionMode::Manual(pct) => {
            let clamped = pct.clamp(50, 100);
            if clamped >= 100 {
                (
                    "Calitate nativă 100% (fără scalare internă 3D)".to_string(),
                    BadgeTone::Muted,
                )
            } else {
                let factor = (100.0_f32 / clamped as f32).powi(2);
                let fps_hint = match clamped {
                    50..=55 => "+70% - +160% FPS pe GPU slab",
                    56..=65 => "+45% - +105% FPS pe GPU slab",
                    66..=75 => "+30% - +60% FPS",
                    76..=85 => "+15% - +30% FPS",
                    _ => "+5% - +15% FPS",
                };
                let tone = if clamped <= 75 {
                    BadgeTone::Success
                } else {
                    BadgeTone::Violet
                };
                (
                    format!("{:.1}x mai puțini pixeli 3D ({})", factor, fps_hint),
                    tone,
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_preview_decodes_to_640x360_rgb() {
        let src = decode_preview_source().expect("embedded Cartier RP preview should decode");
        assert_eq!(src.width, 640);
        assert_eq!(src.height, 360);
        assert_eq!(src.rgb.len(), 640 * 360 * 3);
    }

    #[test]
    fn scaled_preview_keeps_fixed_dimensions_and_changes_pixels_at_50_vs_100() {
        let src = decode_preview_source().expect("embedded preview decode");

        let img_100 = generate_scaled_preview_color_image(&src, 100);
        let img_75 = generate_scaled_preview_color_image(&src, 75);
        let img_50 = generate_scaled_preview_color_image(&src, 50);

        assert_eq!(img_100.size, [640, 360]);
        assert_eq!(img_75.size, [640, 360]);
        assert_eq!(img_50.size, [640, 360]);

        let rgb_100 = generate_scaled_preview_rgb(&src, 100);
        let rgb_75 = generate_scaled_preview_rgb(&src, 75);
        let rgb_50 = generate_scaled_preview_rgb(&src, 50);

        assert_eq!(rgb_100, src.rgb);

        let diff_50_vs_100: u64 = rgb_50
            .iter()
            .zip(rgb_100.iter())
            .map(|(&a, &b)| a.abs_diff(b) as u64)
            .sum();
        let diff_75_vs_100: u64 = rgb_75
            .iter()
            .zip(rgb_100.iter())
            .map(|(&a, &b)| a.abs_diff(b) as u64)
            .sum();

        assert!(
            diff_50_vs_100 > 100_000,
            "50% scaled preview should visibly differ from 100% native (diff={})",
            diff_50_vs_100
        );
        assert!(
            diff_75_vs_100 > 20_000,
            "75% scaled preview should visibly differ from 100% native (diff={})",
            diff_75_vs_100
        );
        assert!(
            diff_50_vs_100 > diff_75_vs_100,
            "50% downscale should deviate more from native than 75% (50%={}, 75%={})",
            diff_50_vs_100,
            diff_75_vs_100
        );
    }

    #[test]
    fn fillrate_savings_labels_cover_modes() {
        let (msg50, _) = fillrate_savings_info_ro(WorldResolutionMode::Manual(50), 30);
        assert!(msg50.contains("4.0x"));
        assert!(msg50.contains("+70% - +160%"));

        let (msg75, _) = fillrate_savings_info_ro(WorldResolutionMode::Manual(75), 30);
        assert!(msg75.contains("1.8x"));

        let (msg100, _) = fillrate_savings_info_ro(WorldResolutionMode::Manual(100), 30);
        assert!(msg100.contains("100%"));

        let (msg_auto, _) = fillrate_savings_info_ro(WorldResolutionMode::Auto, 45);
        assert!(msg_auto.contains("45 FPS"));
    }
}

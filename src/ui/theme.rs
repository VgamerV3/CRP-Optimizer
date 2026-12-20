use std::fs;
use std::path::Path;

use egui::{
    Color32, ColorImage, FontData, FontDefinitions, FontFamily, FontId, IconData, Margin, Pos2,
    Rect, Response, RichText, Rounding, Sense, Shape, Stroke, Style, TextureHandle, TextureOptions,
    Ui, Vec2, Visuals,
};

// Exact Cartier RP Midnight Violet palette matching web.cartier-rp.com
pub const VOID: Color32 = Color32::from_rgb(4, 2, 10);
pub const GROUND: Color32 = Color32::from_rgb(7, 5, 13);
pub const GROUND_2: Color32 = Color32::from_rgb(11, 7, 22);
pub const PANEL: Color32 = Color32::from_rgb(17, 10, 31);
pub const PANEL_2: Color32 = Color32::from_rgb(24, 15, 44);
pub const PANEL_3: Color32 = Color32::from_rgb(33, 21, 58);
pub const LINE: Color32 = Color32::from_rgb(43, 31, 75);
pub const LINE_STRONG: Color32 = Color32::from_rgb(61, 43, 104);
pub const EDGE_TOP: Color32 = Color32::from_rgb(106, 61, 255);
pub const EDGE_BOTTOM: Color32 = Color32::from_rgb(42, 15, 107);
pub const VIOLET: Color32 = Color32::from_rgb(139, 92, 255);
pub const VIOLET_2: Color32 = Color32::from_rgb(169, 139, 255);
pub const VIOLET_DEEP: Color32 = Color32::from_rgb(75, 33, 184);
pub const VIOLET_HOVER: Color32 = Color32::from_rgb(93, 47, 224);
pub const CYAN: Color32 = Color32::from_rgb(51, 220, 242);
pub const CYAN_DEEP: Color32 = Color32::from_rgb(14, 127, 149);
pub const INK: Color32 = Color32::from_rgb(241, 238, 251);
pub const INK_2: Color32 = Color32::from_rgb(195, 188, 216);
pub const INK_3: Color32 = Color32::from_rgb(151, 144, 177);
pub const SUCCESS: Color32 = Color32::from_rgb(85, 230, 124);
pub const WARNING: Color32 = Color32::from_rgb(255, 192, 77);
pub const DANGER: Color32 = Color32::from_rgb(255, 95, 115);
pub const DANGER_FILL: Color32 = Color32::from_rgb(138, 29, 51);
pub const DANGER_HOVER: Color32 = Color32::from_rgb(168, 36, 66);
pub const STONE_FILL: Color32 = Color32::from_rgb(42, 36, 64);
pub const STONE_HOVER: Color32 = Color32::from_rgb(54, 46, 82);

const FONT_TEKTURE_BOLD: &[u8] = include_bytes!("../../assets/fonts/Tektur-Bold.ttf");
const FONT_ONEST_MEDIUM: &[u8] = include_bytes!("../../assets/fonts/Onest-Medium.ttf");
const BRAND_ICON_64_PNG: &[u8] = include_bytes!("../../assets/brand-icon-64.png");

pub fn display_family() -> FontFamily {
    FontFamily::Name("display".into())
}

pub fn display_text(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, display_family()))
}

/// Decodes the embedded 64x64 Cartier RP emblem PNG into raw RGBA8 bytes.
pub fn decode_brand_icon_rgba() -> Result<(Vec<u8>, u32, u32), String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(BRAND_ICON_64_PNG));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("PNG header decode failed: {}", e))?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("PNG frame decode failed: {}", e))?;
    let bytes = &buf[..info.buffer_size()];

    let rgba = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for chunk in bytes.chunks_exact(3) {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            out
        }
        other => return Err(format!("Unsupported PNG color type: {:?}", other)),
    };

    Ok((rgba, info.width, info.height))
}

pub fn load_brand_viewport_icon() -> Option<IconData> {
    let (rgba, width, height) = decode_brand_icon_rgba().ok()?;
    Some(IconData {
        rgba,
        width,
        height,
    })
}

pub fn load_brand_texture(ctx: &egui::Context) -> Option<TextureHandle> {
    let (rgba, width, height) = decode_brand_icon_rgba().ok()?;
    let image = ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &rgba);
    Some(ctx.load_texture("cartier_brand_icon_64", image, TextureOptions::LINEAR))
}

/// Applies the Cartier RP midnight-violet theme and installs embedded OFL website fonts
/// (`Tektur-Bold` for display headings and `Onest-Medium` with full Romanian diacritics).
pub fn apply_cartier_theme(ctx: &egui::Context) {
    install_cartier_fonts(ctx);

    let mut style: Style = (*ctx.style()).clone();
    let mut visuals = Visuals::dark();

    visuals.window_fill = GROUND;
    visuals.panel_fill = GROUND;
    visuals.faint_bg_color = GROUND_2;
    visuals.extreme_bg_color = VOID;
    visuals.override_text_color = Some(INK);
    visuals.hyperlink_color = CYAN;
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = DANGER;
    visuals.window_rounding = Rounding::ZERO;
    visuals.menu_rounding = Rounding::ZERO;
    visuals.window_stroke = Stroke::new(1.0_f32, LINE_STRONG);

    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = GROUND_2;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.noninteractive.rounding = Rounding::ZERO;

    visuals.widgets.inactive.bg_fill = STONE_FILL;
    visuals.widgets.inactive.weak_bg_fill = PANEL_2;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE_STRONG);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.inactive.rounding = Rounding::ZERO;

    visuals.widgets.hovered.bg_fill = STONE_HOVER;
    visuals.widgets.hovered.weak_bg_fill = PANEL_3;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, VIOLET);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.hovered.rounding = Rounding::ZERO;

    visuals.widgets.active.bg_fill = VIOLET_DEEP;
    visuals.widgets.active.weak_bg_fill = VIOLET_DEEP;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, VIOLET_2);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.rounding = Rounding::ZERO;

    visuals.widgets.open.bg_fill = PANEL_3;
    visuals.widgets.open.weak_bg_fill = PANEL_3;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, VIOLET);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.open.rounding = Rounding::ZERO;

    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(139, 92, 255, 95);
    visuals.selection.stroke = Stroke::new(1.0_f32, VIOLET_2);

    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 7.0);
    style.spacing.scroll.bar_width = 8.0;
    ctx.set_style(style);
}

fn install_cartier_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    fonts.font_data.insert(
        "onest_medium".to_owned(),
        FontData::from_static(FONT_ONEST_MEDIUM),
    );
    fonts.font_data.insert(
        "tektur_bold".to_owned(),
        FontData::from_static(FONT_TEKTURE_BOLD),
    );

    let fallback_key = load_system_fallback_font().map(|bytes| {
        fonts
            .font_data
            .insert("system_fallback".to_owned(), FontData::from_owned(bytes));
        "system_fallback".to_owned()
    });

    if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
        prop.insert(0, "onest_medium".to_owned());
        if let Some(ref fb) = fallback_key {
            prop.insert(1, fb.clone());
        }
    }

    let mut display_chain = vec!["tektur_bold".to_owned(), "onest_medium".to_owned()];
    if let Some(ref fb) = fallback_key {
        display_chain.push(fb.clone());
    }
    fonts.families.insert(display_family(), display_chain);

    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
        mono.push("onest_medium".to_owned());
        if let Some(fb) = fallback_key {
            mono.push(fb);
        }
    }

    ctx.set_fonts(fonts);
}

fn load_system_fallback_font() -> Option<Vec<u8>> {
    let candidates: &[&str] = if cfg!(windows) {
        &[
            "C:\\Windows\\Fonts\\segoeui.ttf",
            "C:\\Windows\\Fonts\\arial.ttf",
        ]
    } else {
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        ]
    };

    for path_str in candidates {
        if let Ok(bytes) = fs::read(Path::new(path_str)) {
            return Some(bytes);
        }
    }
    None
}

/// Paints the subtle midnight-violet ambient radial field behind the main canvas.
pub fn paint_night_field(ui: &Ui) {
    let rect = ui.max_rect();
    let painter = ui.painter();

    painter.rect_filled(rect, Rounding::ZERO, GROUND);

    // Top-right violet aura
    let tr_center = Pos2::new(rect.left() + rect.width() * 0.80, rect.top() - 20.0);
    for (radius_factor, alpha) in [(0.42_f32, 10u8), (0.30, 14), (0.18, 18)] {
        painter.circle_filled(
            tr_center,
            rect.width().max(640.0) * radius_factor,
            Color32::from_rgba_unmultiplied(106, 61, 255, alpha),
        );
    }

    // Left-mid cyan-violet atmospheric wash
    let lm_center = Pos2::new(
        rect.left() - rect.width() * 0.05,
        rect.top() + rect.height() * 0.25,
    );
    for (radius_factor, alpha) in [(0.34_f32, 7u8), (0.20, 10)] {
        painter.circle_filled(
            lm_center,
            rect.width().max(640.0) * radius_factor,
            Color32::from_rgba_unmultiplied(51, 220, 242, alpha),
        );
    }
}

/// Sharp 0px Minecraft tooltip panel matching `.tip` (featured) and `.tip-quiet` on web.cartier-rp.com.
pub fn tip_card<R>(
    ui: &mut Ui,
    featured: bool,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let fill = if featured { PANEL } else { GROUND_2 };
    let top_col = if featured { EDGE_TOP } else { LINE_STRONG };
    let bot_col = if featured { EDGE_BOTTOM } else { LINE };

    let frame = egui::Frame::none()
        .fill(fill)
        .inner_margin(Margin::same(14.0));
    let mut prepared = frame.begin(ui);
    let ret = add_contents(&mut prepared.content_ui);
    let response = prepared.end(ui);

    paint_tip_border(ui, response.rect, top_col, bot_col);
    egui::InnerResponse::new(ret, response)
}

/// Sharp 0px warning tooltip card with warm amber border accent.
pub fn warning_tip_card<R>(
    ui: &mut Ui,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let frame = egui::Frame::none()
        .fill(Color32::from_rgb(31, 21, 18))
        .inner_margin(Margin::same(12.0));
    let mut prepared = frame.begin(ui);
    let ret = add_contents(&mut prepared.content_ui);
    let response = prepared.end(ui);

    paint_tip_border(
        ui,
        response.rect,
        WARNING,
        Color32::from_rgb(122, 78, 22),
    );
    egui::InnerResponse::new(ret, response)
}

fn paint_tip_border(ui: &Ui, rect: Rect, top_col: Color32, bot_col: Color32) {
    let painter = ui.painter();

    // Outer 1px void hairline
    painter.rect_stroke(rect, Rounding::ZERO, Stroke::new(1.0_f32, VOID));

    // Inner 2px Minecraft tooltip gradient border
    let inner = rect.shrink(1.5);
    painter.line_segment([inner.left_top(), inner.right_top()], Stroke::new(2.0_f32, top_col));
    painter.line_segment(
        [inner.left_bottom(), inner.right_bottom()],
        Stroke::new(2.0_f32, bot_col),
    );

    // Vertical sides interpolated in 8 segments for crisp top->bottom gradient
    let steps = 8;
    for i in 0..steps {
        let t0 = i as f32 / steps as f32;
        let t1 = (i + 1) as f32 / steps as f32;
        let tm = (t0 + t1) * 0.5;
        let col = lerp_color(top_col, bot_col, tm);
        let y0 = inner.top() + inner.height() * t0;
        let y1 = inner.top() + inner.height() * t1;
        painter.line_segment(
            [Pos2::new(inner.left(), y0), Pos2::new(inner.left(), y1)],
            Stroke::new(2.0_f32, col),
        );
        painter.line_segment(
            [Pos2::new(inner.right(), y0), Pos2::new(inner.right(), y1)],
            Stroke::new(2.0_f32, col),
        );
    }
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |c0: u8, c1: u8| -> u8 {
        (c0 as f32 + (c1 as f32 - c0 as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelBtnKind {
    Primary,
    Stone,
    Danger,
}

/// Sharp 0px Minecraft beveled button matching `.btn-px` on web.cartier-rp.com.
pub fn pixel_button(ui: &mut Ui, label: &str, kind: PixelBtnKind) -> Response {
    pixel_button_sized(ui, label, kind, Vec2::new(0.0, 34.0), 13.5)
}

pub fn pixel_button_sized(
    ui: &mut Ui,
    label: &str,
    kind: PixelBtnKind,
    min_size: Vec2,
    font_size: f32,
) -> Response {
    let enabled = ui.is_enabled();
    let font_id = FontId::new(font_size, display_family());
    let text_color = if enabled { Color32::WHITE } else { INK_3 };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font_id, text_color);

    let pad_x = 16.0;
    let pad_y = 8.0;
    let desired = Vec2::new(
        (galley.size().x + pad_x * 2.0).max(min_size.x),
        (galley.size().y + pad_y * 2.0).max(min_size.y),
    );

    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    if response.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() && enabled;
        let pressed = response.is_pointer_button_down_on() && enabled;

        let fill = if !enabled {
            Color32::from_rgb(42, 36, 56)
        } else {
            match (kind, hovered) {
                (PixelBtnKind::Primary, false) => VIOLET_DEEP,
                (PixelBtnKind::Primary, true) => VIOLET_HOVER,
                (PixelBtnKind::Stone, false) => STONE_FILL,
                (PixelBtnKind::Stone, true) => STONE_HOVER,
                (PixelBtnKind::Danger, false) => DANGER_FILL,
                (PixelBtnKind::Danger, true) => DANGER_HOVER,
            }
        };

        let painter = ui.painter();
        let draw_rect = if pressed {
            rect.translate(Vec2::new(0.0, 1.0))
        } else {
            rect
        };

        // Subtle violet outer hover glow for Primary buttons
        if hovered && kind == PixelBtnKind::Primary {
            painter.rect_stroke(
                draw_rect.expand(1.5),
                Rounding::ZERO,
                Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(139, 92, 255, 110)),
            );
        }

        // Fill
        painter.rect_filled(draw_rect, Rounding::ZERO, fill);

        // Minecraft 2px bevel highlight & shadow
        let hi = Color32::from_rgba_unmultiplied(255, 255, 255, if enabled { 72 } else { 22 });
        let lo = Color32::from_rgba_unmultiplied(0, 0, 0, if enabled { 118 } else { 80 });
        let (top_left_col, bot_right_col) = if pressed { (lo, hi) } else { (hi, lo) };

        let bevel = draw_rect.shrink(1.0);
        painter.line_segment(
            [bevel.left_top(), bevel.right_top()],
            Stroke::new(2.0_f32, top_left_col),
        );
        painter.line_segment(
            [bevel.left_top(), bevel.left_bottom()],
            Stroke::new(2.0_f32, top_left_col),
        );
        painter.line_segment(
            [bevel.left_bottom(), bevel.right_bottom()],
            Stroke::new(2.0_f32, bot_right_col),
        );
        painter.line_segment(
            [bevel.right_top(), bevel.right_bottom()],
            Stroke::new(2.0_f32, bot_right_col),
        );

        // Outer 1px crisp dark border (#0a0614)
        painter.rect_stroke(
            draw_rect,
            Rounding::ZERO,
            Stroke::new(1.0_f32, Color32::from_rgb(10, 6, 20)),
        );

        let text_pos = draw_rect.center() - galley.size() * 0.5;
        painter.add(Shape::galley(text_pos, galley, text_color));
    }

    response
}

/// Inset Minecraft inventory-style stat tile matching `.slot`.
pub fn slot_tile(ui: &mut Ui, title: &str, value: &str, accent: Color32) {
    let frame = egui::Frame::none()
        .fill(Color32::from_rgb(9, 6, 18))
        .inner_margin(Margin::symmetric(12.0, 9.0));
    let mut prepared = frame.begin(ui);
    prepared.content_ui.vertical(|ui| {
        ui.label(RichText::new(title).size(11.0).color(INK_3));
        ui.add_space(2.0);
        ui.label(display_text(value, 14.0).color(accent));
    });
    let response = prepared.end(ui);
    let r = response.rect;
    let painter = ui.painter();

    // Inset shadow top/left, faint highlight bottom/right
    painter.line_segment(
        [r.left_top(), r.right_top()],
        Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 150)),
    );
    painter.line_segment(
        [r.left_top(), r.left_bottom()],
        Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 150)),
    );
    painter.line_segment(
        [r.left_bottom(), r.right_bottom()],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
    );
    painter.line_segment(
        [r.right_top(), r.right_bottom()],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
    );
    painter.rect_stroke(r, Rounding::ZERO, Stroke::new(1.0_f32, LINE));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Cyan,
    Violet,
    Success,
    Warning,
    Danger,
    Muted,
}

/// Sharp 0px status badge pill.
pub fn badge_pill(ui: &mut Ui, text: &str, tone: BadgeTone) {
    let (bg, border, fg) = match tone {
        BadgeTone::Cyan => (Color32::from_rgb(10, 39, 49), CYAN_DEEP, CYAN),
        BadgeTone::Violet => (Color32::from_rgb(35, 20, 74), EDGE_TOP, VIOLET_2),
        BadgeTone::Success => (Color32::from_rgb(14, 42, 24), Color32::from_rgb(38, 128, 66), SUCCESS),
        BadgeTone::Warning => (Color32::from_rgb(46, 33, 14), Color32::from_rgb(153, 106, 26), WARNING),
        BadgeTone::Danger => (Color32::from_rgb(52, 16, 26), DANGER_FILL, DANGER),
        BadgeTone::Muted => (PANEL_2, LINE_STRONG, INK_2),
    };

    egui::Frame::none()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .rounding(Rounding::ZERO)
        .inner_margin(Margin::symmetric(7.0, 2.5))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(fg));
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_brand_icon_decodes_to_64x64_rgba() {
        let (rgba, width, height) = decode_brand_icon_rgba().expect("brand icon must decode");
        assert_eq!(width, 64);
        assert_eq!(height, 64);
        assert_eq!(rgba.len(), 64 * 64 * 4);
    }

    #[test]
    fn embedded_fonts_are_non_empty_ttf() {
        assert!(FONT_TEKTURE_BOLD.len() > 10_000);
        assert!(FONT_ONEST_MEDIUM.len() > 10_000);
        // TrueType sfnt header (0x00010000)
        assert_eq!(&FONT_TEKTURE_BOLD[..4], &[0x00, 0x01, 0x00, 0x00]);
        assert_eq!(&FONT_ONEST_MEDIUM[..4], &[0x00, 0x01, 0x00, 0x00]);
    }
}

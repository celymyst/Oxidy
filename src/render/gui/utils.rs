use wgpu_glyph::ab_glyph::{FontArc, Font, ScaleFont};

pub fn calculate_gutter_width(font: &FontArc, font_scale: &f32, max_line: usize) -> f32 {
    let max_line_str = max_line.to_string();
    let scaled_font = font.as_scaled(*font_scale);
    let mut width = 0.0;
    for ch in max_line_str.chars() {
        width += scaled_font.h_advance(scaled_font.glyph_id(ch));
    }
    width + 20.0
}

pub const FONT_SCALE: f32 = 26.0;

/// Distance between the tops of two text rows.
pub fn line_height() -> f32 {
    FONT_SCALE + 2.0
}

/// Height of the strip at the bottom that holds the command line and messages.
pub fn bottom_bar_height() -> f32 {
    line_height() + 14.0
}

/// X position where text starts, after the line numbers.
pub fn text_origin_x(font: &FontArc, line_count: usize) -> f32 {
    20.0 + calculate_gutter_width(font, &FONT_SCALE, line_count.max(1))
}

/// Width of one character cell. The font is monospaced.
pub fn glyph_advance(font: &FontArc) -> f32 {
    let scaled = font.as_scaled(FONT_SCALE);
    scaled.h_advance(scaled.glyph_id('0'))
}

pub fn status_bar_height() -> f32 {
    let padding = 8.0;
    return 30.0 + 26.0 + (padding * 2.0)
}

pub fn rgb_to_hex(rgb: (u8, u8, u8)) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2)
}

pub fn hex_to_wgpu_color(hex: &str) -> wgpu::Color {
    let (r8, g8, b8) = parse_hex(hex);

    let r = srgb_to_linear(r8 as f32 / 255.0);
    let g = srgb_to_linear(g8 as f32 / 255.0);
    let b = srgb_to_linear(b8 as f32 / 255.0);

    wgpu::Color {
        r: r as f64,
        g: g as f64,
        b: b as f64,
        a: 1.0,
    }
}

fn parse_hex(hex: &str) -> (u8, u8, u8) {
    let hex = hex.trim_start_matches('#');
    let r = u8::from_str_radix(&hex[0..2], 16).unwrap();
    let g = u8::from_str_radix(&hex[2..4], 16).unwrap();
    let b = u8::from_str_radix(&hex[4..6], 16).unwrap();
    (r, g, b)
}

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

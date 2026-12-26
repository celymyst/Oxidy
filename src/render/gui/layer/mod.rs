pub mod shell;

use wgpu_glyph::ab_glyph::FontArc;

pub fn get_font() -> FontArc {
    FontArc::try_from_slice(include_bytes!(
        "../../../../assets/fonts/JetBrainsMono-Regular.ttf"
    ))
    .expect("Could not prepare font glyph_brush.")
}

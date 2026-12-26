pub mod shell;

use wgpu_glyph::ab_glyph::FontArc;

pub fn get_font() -> FontArc {
    FontArc::try_from_slice(include_bytes!(
        "../../../../assets/fonts/JetBrainsMono-Regular.ttf"
    ))
    .expect("Could not prepare font glyph_brush.")
}

/// The bold face of the same family. Every glyph has the same advance as in the regular face, so
/// bold and regular text share the cell grid.
pub fn get_bold_font() -> FontArc {
    FontArc::try_from_slice(include_bytes!(
        "../../../../assets/fonts/JetBrainsMono-Bold.ttf"
    ))
    .expect("Could not prepare the bold font.")
}

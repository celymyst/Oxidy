//! The colors around the text: bars, panels, dividers, dim labels and the accents in the
//! status line. They come from the theme, so a light or a warm theme gets bars and borders
//! that belong to it instead of the dark blue-gray of the default.
//!
//! Each color keeps the place it has between the default theme's background and foreground.
//! With the default theme the result is exactly the palette of the design boards. With another
//! theme the same place between its own background and foreground is used, so a bar is always a
//! little lifted from the window and a faint label is always a little dimmer than the text.

use crossterm::style::Color;

use crate::plugins::theme::Theme;

const DEFAULT_BG: (u8, u8, u8) = (0x0B, 0x0E, 0x12);
const DEFAULT_FG: (u8, u8, u8) = (0xD2, 0xD9, 0xE3);

/// Where a color of the default palette sits along each channel from the default background
/// (0.0) to the default foreground (1.0). It can be outside that range: the brightest text is
/// brighter than the foreground.
fn place(c: (u8, u8, u8)) -> [f32; 3] {
    let f = |c: u8, bg: u8, fg: u8| (c as f32 - bg as f32) / (fg as f32 - bg as f32);
    [f(c.0, DEFAULT_BG.0, DEFAULT_FG.0), f(c.1, DEFAULT_BG.1, DEFAULT_FG.1), f(c.2, DEFAULT_BG.2, DEFAULT_FG.2)]
}

/// The color at `at` between `bg` and `fg`.
fn along(at: [f32; 3], bg: (u8, u8, u8), fg: (u8, u8, u8)) -> Color {
    let f = |t: f32, bg: u8, fg: u8| (bg as f32 + (fg as f32 - bg as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color::Rgb { r: f(at[0], bg.0, fg.0), g: f(at[1], bg.1, fg.1), b: f(at[2], bg.2, fg.2) }
}

fn parts(c: Color, fallback: (u8, u8, u8)) -> (u8, u8, u8) {
    match c {
        Color::Rgb { r, g, b } => (r, g, b),
        _ => fallback,
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb { r, g, b }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chrome {
    /// Tab bar, status rows and the echo line's neighbors.
    pub bar: Color,
    /// The active tab and the chips on a bar.
    pub bar_on: Color,
    /// Text that stands out: the active tab, the command line.
    pub text_on: Color,
    pub text_bar: Color,
    pub text_dim: Color,
    pub text_faint: Color,
    /// Dividers and the border of floating boxes.
    pub rule: Color,
    pub line_nr: Color,
    pub line_nr_on: Color,
    pub cursor_line: Color,
    /// The `~` after the last line.
    pub tilde: Color,
    pub tree_guide: Color,
    pub tree_dir: Color,
    /// Prompts and warnings.
    pub amber: Color,
    pub orange: Color,
    pub red: Color,
    /// Keywords and groups.
    pub group: Color,
    pub blue: Color,
    pub pink: Color,
    /// Text on a bright chip, such as the mode name. Dark in every theme.
    pub ink: Color,
    pub echo_text: Color,
    /// Floating boxes: hover, which-key.
    pub popup_bg: Color,
    /// The completion menu and its selected row.
    pub menu_bg: Color,
    pub menu_on: Color,
}

impl Chrome {
    pub fn of(theme: &Theme) -> Chrome {
        let bg = parts(theme.background(), DEFAULT_BG);
        let fg = parts(theme.foreground(), DEFAULT_FG);
        let at = |c: (u8, u8, u8)| along(place(c), bg, fg);
        Chrome {
            bar: at((0x0F, 0x13, 0x18)),
            bar_on: at((0x1C, 0x23, 0x30)),
            text_on: at((0xE8, 0xED, 0xF4)),
            text_bar: at((0xA9, 0xB3, 0xC0)),
            text_dim: at((0x7A, 0x87, 0x98)),
            text_faint: at((0x55, 0x61, 0x70)),
            rule: at((0x2C, 0x36, 0x44)),
            line_nr: at((0x5B, 0x68, 0x78)),
            line_nr_on: at((0xD2, 0xD9, 0xE3)),
            cursor_line: at((0x12, 0x17, 0x20)),
            tilde: at((0x34, 0x3F, 0x4E)),
            tree_guide: at((0x3F, 0x4A, 0x58)),
            tree_dir: theme.function(),
            amber: theme.search_current(),
            orange: theme.number(),
            red: rgb(0xE8, 0x78, 0x6F),
            group: theme.keyword(),
            blue: rgb(0x6A, 0x9F, 0xE8),
            pink: rgb(0xD8, 0x84, 0xC8),
            // the chips behind it are bright in every theme, so the text on them is always dark
            ink: rgb(0x0B, 0x0E, 0x12),
            echo_text: at((0x85, 0x92, 0xA3)),
            popup_bg: at((0x10, 0x14, 0x1A)),
            menu_bg: at((0x16, 0x1C, 0x25)),
            menu_on: at((0x1B, 0x2A, 0x3D)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(bg: &str, fg: &str) -> Theme {
        Theme { Background: Some(bg.into()), Foreground: Some(fg.into()), ..Theme::default() }
    }

    fn lum(c: Color) -> f32 {
        let (r, g, b) = parts(c, (0, 0, 0));
        0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32
    }

    #[test]
    fn the_default_theme_gives_the_palette_of_the_boards() {
        let c = Chrome::of(&Theme::default());
        assert_eq!(c.bar, rgb(0x0F, 0x13, 0x18));
        assert_eq!(c.bar_on, rgb(0x1C, 0x23, 0x30));
        assert_eq!(c.text_on, rgb(0xE8, 0xED, 0xF4));
        assert_eq!(c.text_bar, rgb(0xA9, 0xB3, 0xC0));
        assert_eq!(c.text_dim, rgb(0x7A, 0x87, 0x98));
        assert_eq!(c.text_faint, rgb(0x55, 0x61, 0x70));
        assert_eq!(c.rule, rgb(0x2C, 0x36, 0x44));
        assert_eq!(c.line_nr, rgb(0x5B, 0x68, 0x78));
        assert_eq!(c.line_nr_on, rgb(0xD2, 0xD9, 0xE3));
        assert_eq!(c.cursor_line, rgb(0x12, 0x17, 0x20));
        assert_eq!(c.tilde, rgb(0x34, 0x3F, 0x4E));
        assert_eq!(c.tree_guide, rgb(0x3F, 0x4A, 0x58));
        assert_eq!(c.tree_dir, rgb(0x8A, 0xB0, 0xF2));
        assert_eq!(c.amber, rgb(0xE3, 0xB0, 0x62));
        assert_eq!(c.orange, rgb(0xE6, 0xA2, 0x6A));
        assert_eq!(c.group, rgb(0xA4, 0x8C, 0xF0));
        assert_eq!(c.ink, rgb(0x0B, 0x0E, 0x12));
        assert_eq!(c.echo_text, rgb(0x85, 0x92, 0xA3));
        assert_eq!(c.popup_bg, rgb(0x10, 0x14, 0x1A));
        assert_eq!(c.menu_bg, rgb(0x16, 0x1C, 0x25));
        assert_eq!(c.menu_on, rgb(0x1B, 0x2A, 0x3D));
    }

    #[test]
    fn a_light_theme_gets_bars_that_are_darker_than_the_window_and_text_that_is_darker_still() {
        let t = theme("#fafafa", "#202530");
        let c = Chrome::of(&t);
        let bg = lum(t.background());
        assert!(lum(c.bar) < bg, "the bar is a little off the window color");
        assert!(lum(c.bar_on) < lum(c.bar));
        assert!(lum(c.text_dim) < bg && lum(c.text_dim) > lum(c.text_bar) - 1.0);
        assert!(lum(c.text_on) <= lum(t.foreground()));
        assert!(lum(c.rule) < lum(c.bar));
        // the status text is readable on its bar
        assert!(lum(c.bar) - lum(c.text_bar) > 80.0);
    }

    #[test]
    fn text_on_a_chip_stays_dark_in_a_light_theme() {
        assert!(lum(Chrome::of(&theme("#fafafa", "#202530")).ink) < 40.0);
    }

    #[test]
    fn a_warm_dark_theme_keeps_its_tint() {
        let c = Chrome::of(&theme("#1e1a14", "#e8dcc4"));
        let (r, g, b) = parts(c.bar, (0, 0, 0));
        assert!(r > b, "a warm background gives a warm bar: {r} {g} {b}");
    }

    #[test]
    fn a_theme_with_a_broken_color_still_gives_a_palette() {
        let t = Theme { Background: Some("red".into()), Foreground: Some("#12".into()), ..Theme::default() };
        let c = Chrome::of(&t);
        assert_eq!(c.bar, Chrome::of(&Theme { Background: Some("#0b0e12".into()), Foreground: Some("#d2d9e3".into()), ..Theme::default() }).bar);
    }

    #[test]
    fn the_same_color_for_background_and_foreground_does_not_divide_by_zero() {
        let c = Chrome::of(&theme("#101010", "#101010"));
        assert_eq!(c.bar, rgb(0x10, 0x10, 0x10));
    }
}

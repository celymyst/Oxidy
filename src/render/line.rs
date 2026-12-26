//! Turns a line of text into screen cells. Tabs and wide characters follow
//! the same rules as `oxidy_core::Text::display_col`, so the cursor column
//! the core reports lands on the cell drawn here.

use unicode_width::UnicodeWidthChar;

/// Marks the right half of a wide character. Renderers draw nothing for it.
pub const WIDE_TAIL: char = '\0';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineCell {
    pub ch: char,
    /// Index of the source char in the line.
    pub idx: usize,
}

/// Lays `text` out in screen cells. A tab becomes blanks up to the next tab
/// stop, a wide character takes two cells, and zero-width characters take none.
pub fn layout_line(text: &str, tab: usize) -> Vec<LineCell> {
    let tab = tab.max(1);
    let mut cells = Vec::with_capacity(text.len());
    let mut col = 0;
    for (idx, ch) in text.chars().enumerate() {
        if ch == '\t' {
            let n = tab - col % tab;
            for _ in 0..n {
                cells.push(LineCell { ch: ' ', idx });
            }
            col += n;
            continue;
        }
        if let Some((shown, n)) = oxidy_core::text::control_repr(ch) {
            for c in &shown[..n] {
                cells.push(LineCell { ch: *c, idx });
            }
            col += n;
            continue;
        }
        match ch.width().unwrap_or(0) {
            0 => {}
            1 => {
                cells.push(LineCell { ch, idx });
                col += 1;
            }
            w => {
                cells.push(LineCell { ch, idx });
                for _ in 1..w {
                    cells.push(LineCell { ch: WIDE_TAIL, idx });
                }
                col += w;
            }
        }
    }
    cells
}

/// `text` with tabs replaced by spaces, for renderers that draw whole strings.
pub fn expand_tabs(text: &str, tab: usize) -> String {
    let tab = tab.max(1);
    let mut out = String::with_capacity(text.len());
    let mut col = 0;
    for ch in text.chars() {
        if ch == '\t' {
            let n = tab - col % tab;
            out.extend(std::iter::repeat(' ').take(n));
            col += n;
        } else if let Some((shown, n)) = oxidy_core::text::control_repr(ch) {
            out.extend(&shown[..n]);
            col += n;
        } else {
            let w = ch.width().unwrap_or(0);
            if w > 0 {
                out.push(ch);
            }
            col += w;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_stop_at_multiples() {
        let cells = layout_line("a\tb", 4);
        let s: String = cells.iter().map(|c| c.ch).collect();
        assert_eq!(s, "a   b");
        assert_eq!(cells[4].idx, 2);
    }

    #[test]
    fn control_characters_are_drawn_not_hidden() {
        let s: String = layout_line("a\rb\u{7f}\u{85}", 4).iter().map(|c| c.ch).collect();
        assert_eq!(s, "a^Mb^?<85>");
        assert_eq!(expand_tabs("x\u{1b}y", 4), "x^[y");
        // the cursor on the carriage return sits on its first cell
        assert_eq!(layout_line("a\rb", 4)[1].idx, 1);
        assert_eq!(layout_line("a\rb", 4)[2].idx, 1);
    }

    #[test]
    fn wide_chars_take_two_cells() {
        let cells = layout_line("漢a", 4);
        assert_eq!(cells.len(), 3);
        assert_eq!(cells[1].ch, WIDE_TAIL);
        assert_eq!(cells[2], LineCell { ch: 'a', idx: 1 });
    }

    #[test]
    fn expand_matches_layout() {
        for s in ["", "a\tb\tc", "\t\tx", "漢\tz"] {
            let a = expand_tabs(s, 4);
            let b: String = layout_line(s, 4).iter().filter(|c| c.ch != WIDE_TAIL).map(|c| c.ch).collect();
            assert_eq!(a, b);
        }
    }
}

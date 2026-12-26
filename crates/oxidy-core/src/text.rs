//! Rope-backed text with line and position helpers.
//!
//! The text never ends in an implicit trailing newline: a file that ends with
//! `\n` is loaded without it and the document remembers to write it back.

use ropey::Rope;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

#[derive(Clone, Default)]
pub struct Text {
    rope: Rope,
}

impl Text {
    pub fn new(s: &str) -> Self {
        Self { rope: Rope::from_str(s) }
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_char(line.min(self.line_count() - 1))
    }

    /// Length of the line in chars, without the newline.
    pub fn line_len(&self, line: usize) -> usize {
        let line = line.min(self.line_count() - 1);
        let s = self.rope.line(line);
        let n = s.len_chars();
        if n > 0 && s.char(n - 1) == '\n' { n - 1 } else { n }
    }

    /// Index of the newline that ends the line, or the end of the text.
    pub fn line_end(&self, line: usize) -> usize {
        self.line_start(line) + self.line_len(line)
    }

    pub fn line_string(&self, line: usize) -> String {
        let start = self.line_start(line);
        self.rope.slice(start..start + self.line_len(line)).to_string()
    }

    pub fn line_of(&self, idx: usize) -> usize {
        self.rope.char_to_line(idx.min(self.len_chars()))
    }

    pub fn pos_of(&self, idx: usize) -> Pos {
        let idx = idx.min(self.len_chars());
        let line = self.rope.char_to_line(idx);
        Pos { line, col: idx - self.rope.line_to_char(line) }
    }

    pub fn idx_of(&self, p: Pos) -> usize {
        let line = p.line.min(self.line_count() - 1);
        self.line_start(line) + p.col.min(self.line_len(line))
    }

    pub fn char_at(&self, idx: usize) -> Option<char> {
        if idx < self.len_chars() { Some(self.rope.char(idx)) } else { None }
    }

    pub fn slice(&self, a: usize, b: usize) -> String {
        let b = b.min(self.len_chars());
        let a = a.min(b);
        self.rope.slice(a..b).to_string()
    }

    pub fn insert(&mut self, idx: usize, s: &str) {
        self.rope.insert(idx.min(self.len_chars()), s);
    }

    pub fn remove(&mut self, a: usize, b: usize) {
        let b = b.min(self.len_chars());
        let a = a.min(b);
        if a < b {
            self.rope.remove(a..b);
        }
    }

    pub fn chars_at(&self, idx: usize) -> impl Iterator<Item = char> + '_ {
        self.rope.chars_at(idx.min(self.len_chars()))
    }

    /// Index of the first char on the line that is not a space or tab.
    pub fn first_non_blank(&self, line: usize) -> usize {
        let start = self.line_start(line);
        let len = self.line_len(line);
        let mut i = 0;
        for c in self.chars_at(start).take(len) {
            if c != ' ' && c != '\t' {
                break;
            }
            i += 1;
        }
        // an all-blank line puts the cursor on its last char
        start + if i == len { len.saturating_sub(1) } else { i }
    }

    /// Leading whitespace of the line.
    pub fn indent_of(&self, line: usize) -> String {
        self.chars_at(self.line_start(line))
            .take(self.line_len(line))
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect()
    }
}

impl std::fmt::Display for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for chunk in self.rope.chunks() {
            f.write_str(chunk)?;
        }
        Ok(())
    }
}

/// How a control character is drawn, so it is never invisible: `^M` for a carriage return,
/// `^?` for DEL, `<85>` for the C1 range. Tab is not handled here. Other characters return None.
pub fn control_repr(c: char) -> Option<([char; 4], usize)> {
    let n = c as u32;
    match n {
        9 => None,
        0..=0x1f => Some((['^', char::from_u32(n + 0x40).unwrap_or('?'), ' ', ' '], 2)),
        0x7f => Some((['^', '?', ' ', ' '], 2)),
        0x80..=0x9f => {
            let hex = |d: u32| char::from_digit(d, 16).unwrap_or('?');
            Some((['<', hex(n >> 4), hex(n & 15), '>'], 4))
        }
        _ => None,
    }
}

impl Text {
    /// Screen column of char column `col` on `line`, with tabs and wide chars.
    pub fn display_col(&self, line: usize, col: usize, tab: usize) -> usize {
        use unicode_width::UnicodeWidthChar;
        let tab = tab.max(1);
        let mut w = 0;
        for c in self.chars_at(self.line_start(line)).take(col.min(self.line_len(line))) {
            if c == '\t' {
                w += tab - w % tab;
            } else if let Some((_, n)) = control_repr(c) {
                w += n;
            } else {
                w += c.width().unwrap_or(0);
            }
        }
        w
    }
}

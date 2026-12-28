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
        let last = self.line_count() - 1;
        let line = line.min(last);
        let start = self.rope.line_to_char(line);
        if line == last {
            // the text has no newline after its last line
            self.rope.len_chars() - start
        } else {
            self.rope.line_to_char(line + 1) - start - 1
        }
    }

    /// Index of the newline that ends the line, or the end of the text.
    pub fn line_end(&self, line: usize) -> usize {
        self.line_start(line) + self.line_len(line)
    }

    pub fn line_string(&self, line: usize) -> String {
        let start = self.line_start(line);
        self.rope.slice(start..start + self.line_len(line)).to_string()
    }

    /// Append lines `lo..hi` to `out`, each with the newline that ends it. The last line of
    /// the text has none.
    pub fn append_lines(&self, lo: usize, hi: usize, out: &mut String) {
        let a = self.line_start(lo);
        let b = if hi >= self.line_count() { self.len_chars() } else { self.line_start(hi) };
        for chunk in self.rope.slice(a..b.max(a)).chunks() {
            out.push_str(chunk);
        }
    }

    /// The end (exclusive) of a run of whole lines that starts at line `lo` and holds about
    /// `budget` chars. It always holds at least one line.
    pub fn lines_ahead(&self, lo: usize, budget: usize) -> usize {
        let at = (self.line_start(lo) + budget).min(self.len_chars());
        (self.line_of(at) + 1).min(self.line_count()).max(lo + 1)
    }

    /// The start of a run of whole lines that ends before line `hi` and holds about `budget`
    /// chars. It always holds at least one line.
    pub fn lines_behind(&self, hi: usize, budget: usize) -> usize {
        let end = if hi >= self.line_count() { self.len_chars() } else { self.line_start(hi) };
        self.line_of(end.saturating_sub(budget)).min(hi.saturating_sub(1))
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
        let tab = tab.max(1);
        let start = self.line_start(line);
        let n = col.min(self.line_len(line));
        let mut w = 0;
        for chunk in self.rope.slice(start..start + n).chunks() {
            w = advance_cols(chunk, w, tab);
        }
        w
    }
}

/// Screen column after `s` is drawn from column `w`.
fn advance_cols(s: &str, mut w: usize, tab: usize) -> usize {
    use unicode_width::UnicodeWidthChar;
    let mut rest = s;
    while !rest.is_empty() {
        // printable ASCII takes one column per byte: skip such a run in one go
        let run = plain_ascii_run(rest.as_bytes());
        w += run;
        rest = &rest[run..];
        let Some(c) = rest.chars().next() else { break };
        rest = &rest[c.len_utf8()..];
        w += if c == '\t' {
            tab - w % tab
        } else if let Some((_, n)) = control_repr(c) {
            n
        } else {
            c.width().unwrap_or(0)
        };
    }
    w
}

/// Length of the run of bytes from 0x20 to 0x7e at the start.
fn plain_ascii_run(b: &[u8]) -> usize {
    let plain = |x: u8| x.wrapping_sub(0x20) < 0x5f;
    let mut i = 0;
    while i + 32 <= b.len() && b[i..i + 32].iter().fold(true, |ok, &x| ok & plain(x)) {
        i += 32;
    }
    while i < b.len() && plain(b[i]) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod width_tests {
    use super::*;
    use unicode_width::UnicodeWidthChar;

    /// What the screen column was before runs of plain ASCII were skipped.
    fn by_char(t: &Text, line: usize, col: usize, tab: usize) -> usize {
        let tab = tab.max(1);
        let mut w = 0;
        for c in t.chars_at(t.line_start(line)).take(col.min(t.line_len(line))) {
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

    #[test]
    fn screen_columns_match_the_char_by_char_answer() {
        let pieces = ["a", "bc", "xyz", " ", "\t", "é", "漢", "字", "\u{7f}", "\u{85}", "\r", "\u{1}", "\u{301}", "😀", "~", "0123456789abcdef0123456789abcdef0123456789"];
        let mut x = 0x9E3779B97F4A7C15u64;
        let mut next = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % n as u64) as usize
        };
        for _ in 0..3000 {
            let mut src = String::new();
            for _ in 0..next(40) {
                src.push_str(pieces[next(pieces.len())]);
            }
            if next(3) == 0 {
                src.push('\n');
                src.push_str("second line");
            }
            let t = Text::new(&src);
            for line in 0..t.line_count() {
                for col in 0..=t.line_len(line) + 2 {
                    for tab in [1, 4, 8] {
                        assert_eq!(t.display_col(line, col, tab), by_char(&t, line, col, tab), "{src:?} line {line} col {col} tab {tab}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_long_plain_line_counts_one_column_per_char() {
        let t = Text::new(&"x".repeat(100_000));
        assert_eq!(t.display_col(0, 99_999, 4), 99_999);
        assert_eq!(t.display_col(0, 200_000, 4), 100_000);
    }
}

#[cfg(test)]
mod line_len_tests {
    use super::*;

    #[test]
    fn a_line_is_as_long_as_the_text_between_its_breaks() {
        for src in ["", "a", "\n", "abc\n", "\n\n", "a\nbb\nccc", "a\r\nb\r\n", "é\n漢字\n\n", "x\n"] {
            let t = Text::new(src);
            let lines: Vec<&str> = src.split('\n').collect();
            assert_eq!(t.line_count(), lines.len(), "{src:?}");
            for (i, l) in lines.iter().enumerate() {
                assert_eq!(t.line_len(i), l.chars().count(), "{src:?} line {i}");
                assert_eq!(t.line_string(i), *l, "{src:?} line {i}");
            }
            assert_eq!(t.line_len(lines.len() + 5), lines.last().unwrap().chars().count());
        }
    }
}

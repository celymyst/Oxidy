//! Regex search over lines. Patterns do not match across newlines.

use crate::text::Text;
use regex::{Regex, RegexBuilder};

#[derive(Default)]
pub struct Search {
    pub pattern: String,
    pub forward: bool,
    pub highlight: bool,
    regex: Option<Regex>,
    /// The same pattern with `^` and `$` at every line, for searching several lines at once.
    /// None when the pattern cannot be searched that way.
    block: Option<Regex>,
    /// Size of the first run of lines searched at once. 0 means the default.
    block_bytes: usize,
}

const FIRST_BLOCK: usize = 4 * 1024;
const MAX_BLOCK: usize = 256 * 1024;

/// Turn the common vim escapes into regex crate syntax.
pub fn translate(pat: &str) -> String {
    let mut out = String::new();
    let mut it = pat.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.peek() {
                Some('<') | Some('>') => {
                    it.next();
                    out.push_str("\\b");
                }
                Some('(') | Some(')') | Some('|') | Some('{') | Some('}') | Some('+') | Some('?') => {
                    out.push(it.next().unwrap());
                }
                Some('/') => {
                    it.next();
                    out.push('/');
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn is_case_insensitive(pattern: &str, ignorecase: bool, smartcase: bool) -> bool {
    ignorecase && !(smartcase && pattern.chars().any(|c| c.is_uppercase()))
}

/// A pattern that works the same on a run of lines as on each line alone, once `^` and `$`
/// follow lines. Anything that names the start or end of the whole haystack, or changes flags
/// partway, does not.
fn fits_a_block(src: &str) -> bool {
    if src.contains("\\A") || src.contains("\\z") {
        return false;
    }
    let mut rest = src;
    while let Some(i) = rest.find("(?") {
        if !rest[i + 2..].starts_with(':') {
            return false;
        }
        rest = &rest[i + 2..];
    }
    true
}

fn build_block(src: &str, ci: bool) -> Option<Regex> {
    if !fits_a_block(src) {
        return None;
    }
    RegexBuilder::new(src).case_insensitive(ci).multi_line(true).build().ok()
}

pub fn build(pattern: &str, ignorecase: bool, smartcase: bool) -> Result<Regex, String> {
    let ci = is_case_insensitive(pattern, ignorecase, smartcase);
    RegexBuilder::new(&translate(pattern))
        .case_insensitive(ci)
        .build()
        .map_err(|e| format!("E486: Pattern not found or invalid: {pattern} ({})", e.to_string().lines().last().unwrap_or("")))
}

fn char_cols(line: &str, m: regex::Match) -> (usize, usize) {
    let s = line[..m.start()].chars().count();
    (s, s + line[m.start()..m.end()].chars().count())
}

/// A run of whole lines copied into one string.
struct Block {
    buf: String,
    /// Byte offset of each line start, plus the start of the line after the run when it ends
    /// with a newline.
    starts: Vec<usize>,
    lines: usize,
}

impl Block {
    fn fill(&mut self, text: &Text, lo: usize, hi: usize) {
        self.buf.clear();
        text.append_lines(lo, hi, &mut self.buf);
        self.starts.clear();
        self.starts.push(0);
        let bytes = self.buf.as_bytes();
        let mut at = 0;
        while let Some(i) = bytes[at..].iter().position(|&b| b == b'\n') {
            at += i + 1;
            self.starts.push(at);
        }
        self.lines = hi - lo;
    }

    /// Where a match may start: past this is the line after the run.
    fn limit(&self) -> usize {
        self.starts.get(self.lines).copied().unwrap_or(usize::MAX)
    }

    fn line_end(&self, i: usize) -> usize {
        match self.starts.get(i + 1) {
            Some(&next) => next - 1,
            None => self.buf.len(),
        }
    }

    /// The line that holds byte `at`, looking from line `from` on.
    fn line_at(&self, at: usize, from: usize) -> usize {
        let n = self.starts[from..self.lines].partition_point(|&s| s <= at);
        from + n.saturating_sub(1)
    }
}

fn chars_in(s: &str) -> usize {
    if s.is_ascii() { s.len() } else { s.chars().count() }
}

impl Search {
    pub fn set(&mut self, pattern: &str, forward: bool, ignorecase: bool, smartcase: bool) -> Result<(), String> {
        let re = build(pattern, ignorecase, smartcase)?;
        let ci = is_case_insensitive(pattern, ignorecase, smartcase);
        self.block = build_block(&translate(pattern), ci);
        self.pattern = pattern.to_string();
        self.forward = forward;
        self.regex = Some(re);
        self.highlight = true;
        Ok(())
    }

    /// Set a pattern that is already regex crate syntax (used by `*`).
    pub fn set_raw(&mut self, shown: &str, raw: &str, forward: bool, ignorecase: bool) -> Result<(), String> {
        let re = RegexBuilder::new(raw).case_insensitive(ignorecase).build().map_err(|e| e.to_string())?;
        self.block = build_block(raw, ignorecase);
        self.pattern = shown.to_string();
        self.forward = forward;
        self.regex = Some(re);
        self.highlight = true;
        Ok(())
    }

    pub fn regex(&self) -> Option<&Regex> {
        self.regex.as_ref()
    }

    pub fn matches_in_line(&self, text: &Text, line: usize) -> Vec<(usize, usize)> {
        let Some(re) = &self.regex else { return vec![] };
        let s = text.line_string(line);
        re.find_iter(&s).map(|m| char_cols(&s, m)).collect()
    }

    /// Matches of lines `lo..hi` in order, as (line, start col, end col). Stops when `visit`
    /// returns true, and then returns true.
    fn scan_forward(&self, text: &Text, lo: usize, hi: usize, visit: &mut dyn FnMut(usize, usize, usize) -> bool) -> bool {
        let Some(block_re) = &self.block else {
            for line in lo..hi {
                for (s, e) in self.matches_in_line(text, line) {
                    if visit(line, s, e) {
                        return true;
                    }
                }
            }
            return false;
        };
        let mut block = Block { buf: String::new(), starts: Vec::new(), lines: 0 };
        let mut budget = if self.block_bytes == 0 { FIRST_BLOCK } else { self.block_bytes };
        let mut a = lo;
        while a < hi {
            let b = text.lines_ahead(a, budget).min(hi);
            block.fill(text, a, b);
            if self.scan_block(block_re, &block, &mut |l, s, e| visit(a + l, s, e)) {
                return true;
            }
            a = b;
            budget = (budget * 4).min(MAX_BLOCK);
        }
        false
    }

    /// Matches of lines `lo..hi` from the last one back to the first. Stops when `visit`
    /// returns true, and then returns true.
    fn scan_backward(&self, text: &Text, lo: usize, hi: usize, visit: &mut dyn FnMut(usize, usize, usize) -> bool) -> bool {
        let Some(block_re) = &self.block else {
            for line in (lo..hi).rev() {
                for (s, e) in self.matches_in_line(text, line).into_iter().rev() {
                    if visit(line, s, e) {
                        return true;
                    }
                }
            }
            return false;
        };
        let mut block = Block { buf: String::new(), starts: Vec::new(), lines: 0 };
        let mut budget = if self.block_bytes == 0 { FIRST_BLOCK } else { self.block_bytes };
        let mut b = hi;
        let mut found: Vec<(usize, usize, usize)> = Vec::new();
        while b > lo {
            let a = text.lines_behind(b, budget).max(lo);
            block.fill(text, a, b);
            found.clear();
            self.scan_block(block_re, &block, &mut |l, s, e| {
                found.push((a + l, s, e));
                false
            });
            for &(l, s, e) in found.iter().rev() {
                if visit(l, s, e) {
                    return true;
                }
            }
            b = a;
            budget = (budget * 4).min(MAX_BLOCK);
        }
        false
    }

    /// The matches of every line in the block, in order, as (line in the block, start col, end
    /// col). A match that would run over a newline is not one: such a line is searched alone.
    fn scan_block(&self, block_re: &Regex, b: &Block, visit: &mut dyn FnMut(usize, usize, usize) -> bool) -> bool {
        let Some(line_re) = &self.regex else { return false };
        let limit = b.limit();
        let mut pos = 0;
        let mut line = 0;
        let mut held: Vec<(usize, usize)> = Vec::new();
        loop {
            let mut crossed = None;
            for m in block_re.find_iter(&b.buf[pos..]) {
                let (ms, me) = (pos + m.start(), pos + m.end());
                if ms >= limit {
                    break;
                }
                let l = b.line_at(ms, line);
                if b.buf.as_bytes()[ms..me].contains(&b'\n') {
                    crossed = Some(l);
                    break;
                }
                if l != line {
                    for (s, e) in held.drain(..) {
                        if visit(line, s, e) {
                            return true;
                        }
                    }
                    line = l;
                }
                let s = chars_in(&b.buf[b.starts[l]..ms]);
                held.push((s, s + chars_in(&b.buf[ms..me])));
            }
            let Some(x) = crossed else {
                for (s, e) in held.drain(..) {
                    if visit(line, s, e) {
                        return true;
                    }
                }
                return false;
            };
            if x == line {
                held.clear();
            } else {
                for (s, e) in held.drain(..) {
                    if visit(line, s, e) {
                        return true;
                    }
                }
            }
            let text = &b.buf[b.starts[x]..b.line_end(x)];
            for m in line_re.find_iter(text) {
                let (s, e) = char_cols(text, m);
                if visit(x, s, e) {
                    return true;
                }
            }
            if x + 1 >= b.lines {
                return false;
            }
            line = x + 1;
            pos = b.starts[line];
        }
    }

    /// Next match after (or before) the cursor. The bool is true if the
    /// search wrapped around the end of the text.
    pub fn find(&self, text: &Text, from: usize, forward: bool, wrap: bool) -> Option<(usize, usize, bool)> {
        self.regex.as_ref()?;
        let pos = text.pos_of(from);
        let lines = text.line_count();
        let mut hit = None;
        let mut take = |l: usize, s: usize, e: usize| {
            hit = Some((l, s, e));
            true
        };
        let wrapped;
        if forward {
            let mut after = |l: usize, s: usize, e: usize| (l > pos.line || s > pos.col) && take(l, s, e);
            if self.scan_forward(text, pos.line, lines, &mut after) {
                wrapped = false;
            } else if wrap && self.scan_forward(text, 0, pos.line + 1, &mut |l, s, e| take(l, s, e)) {
                wrapped = true;
            } else {
                return None;
            }
        } else {
            let mut before = |l: usize, s: usize, e: usize| (l < pos.line || s < pos.col) && take(l, s, e);
            if self.scan_backward(text, 0, pos.line + 1, &mut before) {
                wrapped = false;
            } else if wrap && self.scan_backward(text, pos.line, lines, &mut |l, s, e| take(l, s, e)) {
                wrapped = true;
            } else {
                return None;
            }
        }
        let (line, s, e) = hit?;
        let ls = text.line_start(line);
        Some((ls + s, ls + e, wrapped))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The search as it was before lines were grouped: one line at a time.
    fn by_line(s: &Search, text: &Text, from: usize, forward: bool, wrap: bool) -> Option<(usize, usize, bool)> {
        let pos = text.pos_of(from);
        let lines = text.line_count();
        let at = |line: usize, s: usize, e: usize| {
            let ls = text.line_start(line);
            (ls + s, ls + e)
        };
        if forward {
            for line in pos.line..lines {
                let ms = s.matches_in_line(text, line);
                let hit = if line == pos.line { ms.into_iter().find(|m| m.0 > pos.col) } else { ms.into_iter().next() };
                if let Some((a, b)) = hit {
                    let (a, b) = at(line, a, b);
                    return Some((a, b, false));
                }
            }
            if wrap {
                for line in 0..=pos.line {
                    if let Some((a, b)) = s.matches_in_line(text, line).into_iter().next() {
                        let (a, b) = at(line, a, b);
                        return Some((a, b, true));
                    }
                }
            }
        } else {
            for line in (0..=pos.line).rev() {
                let ms = s.matches_in_line(text, line);
                let hit = if line == pos.line { ms.into_iter().rev().find(|m| m.0 < pos.col) } else { ms.into_iter().next_back() };
                if let Some((a, b)) = hit {
                    let (a, b) = at(line, a, b);
                    return Some((a, b, false));
                }
            }
            if wrap {
                for line in (pos.line..lines).rev() {
                    if let Some((a, b)) = s.matches_in_line(text, line).into_iter().next_back() {
                        let (a, b) = at(line, a, b);
                        return Some((a, b, true));
                    }
                }
            }
        }
        None
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    const PIECES: &[&str] = &["a", "b", "ab", "aab", "x", " ", "\t", "\n", "\n", "\n", "é", "漢", "A", "foo", "bar", "\r\n", "_", "1"];
    const PATTERNS: &[&str] = &[
        "a", "a+", "ab", "^a", "a$", "^$", "^", "$", "\\<a", "a\\>", "a|b", "x*", "[^a]", "\\s", "\\s+", "a\\s+b", "(?:ab)+",
        "(?i)A", ".*", "a.b", "\\n", "é", "\\bé", "漢+", "^\\s*$", "b$|^a", "\\w+", "[a-b]+x?", "\\S+\\s", "a\\nb", "\\Aa", "a\\z",
        "(?s)a.b", "\\(a\\)", "foo\\|bar",
    ];

    fn check(text: &Text, pattern: &str, ic: bool, budget: usize, rng: &mut Rng) {
        let mut s = Search::default();
        if s.set(pattern, true, ic, false).is_err() {
            return;
        }
        s.block_bytes = budget;
        let n = text.len_chars();
        let mut spots: Vec<usize> = vec![0, n, n / 2];
        for _ in 0..12 {
            spots.push(rng.next(n + 1));
        }
        for from in spots {
            for forward in [true, false] {
                for wrap in [true, false] {
                    let got = s.find(text, from, forward, wrap);
                    let want = by_line(&s, text, from, forward, wrap);
                    assert_eq!(got, want, "pattern {pattern:?} ic {ic} budget {budget} from {from} forward {forward} wrap {wrap} text {:?}", text.slice(0, n));
                }
            }
        }
    }

    #[test]
    fn searching_runs_of_lines_gives_what_searching_each_line_gives() {
        let mut rng = Rng(0x9e3779b97f4a7c15);
        for round in 0..300 {
            let mut src = String::new();
            for _ in 0..rng.next(60) {
                src.push_str(PIECES[rng.next(PIECES.len())]);
            }
            let text = Text::new(&src);
            let pattern = PATTERNS[round % PATTERNS.len()];
            for budget in [1, 7, 40, 0] {
                check(&text, pattern, round % 3 == 0, budget, &mut rng);
            }
        }
    }

    #[test]
    fn patterns_that_name_the_whole_haystack_search_line_by_line() {
        let mut s = Search::default();
        s.set("\\Aa", true, false, false).unwrap();
        assert!(s.block.is_none());
        s.set("a\\z", true, false, false).unwrap();
        assert!(s.block.is_none());
        s.set("(?m)^a", true, false, false).unwrap();
        assert!(s.block.is_none());
        s.set("(?:ab)+", true, false, false).unwrap();
        assert!(s.block.is_some());
        s.set("a$", true, false, false).unwrap();
        assert!(s.block.is_some());
    }

    #[test]
    fn a_match_cannot_run_over_a_newline() {
        let text = Text::new("a\nb\na b\nab");
        let mut s = Search::default();
        s.set("a\\s+b", true, false, false).unwrap();
        // Only "a b" on line 2 qualifies; "a\nb" does not.
        assert_eq!(s.find(&text, 0, true, false), Some((4, 7, false)));
        assert_eq!(s.find(&text, 7, true, false), None);
    }

    #[test]
    fn a_long_text_is_searched_in_several_runs() {
        let mut src = String::new();
        for i in 0..5000 {
            src.push_str(&format!("line {i} with some filler text\n"));
        }
        src.push_str("the needle is here");
        let text = Text::new(&src);
        let mut s = Search::default();
        s.set("needle", true, false, false).unwrap();
        let hit = s.find(&text, 0, true, false).unwrap();
        assert_eq!(text.slice(hit.0, hit.1), "needle");
        let back = s.find(&text, text.len_chars(), false, false).unwrap();
        assert_eq!(back.0, hit.0);
        s.set("filler text\nnot there", true, false, false).unwrap();
        assert_eq!(s.find(&text, 0, true, true), None);
    }
}

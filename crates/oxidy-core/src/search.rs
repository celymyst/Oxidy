//! Regex search over lines. Patterns do not match across newlines.

use crate::text::Text;
use regex::{Regex, RegexBuilder};

#[derive(Default)]
pub struct Search {
    pub pattern: String,
    pub forward: bool,
    pub highlight: bool,
    regex: Option<Regex>,
}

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

pub fn build(pattern: &str, ignorecase: bool, smartcase: bool) -> Result<Regex, String> {
    let ci = ignorecase && !(smartcase && pattern.chars().any(|c| c.is_uppercase()));
    RegexBuilder::new(&translate(pattern))
        .case_insensitive(ci)
        .build()
        .map_err(|e| format!("E486: Pattern not found or invalid: {pattern} ({})", e.to_string().lines().last().unwrap_or("")))
}

fn char_cols(line: &str, m: regex::Match) -> (usize, usize) {
    let s = line[..m.start()].chars().count();
    (s, s + line[m.start()..m.end()].chars().count())
}

impl Search {
    pub fn set(&mut self, pattern: &str, forward: bool, ignorecase: bool, smartcase: bool) -> Result<(), String> {
        let re = build(pattern, ignorecase, smartcase)?;
        self.pattern = pattern.to_string();
        self.forward = forward;
        self.regex = Some(re);
        self.highlight = true;
        Ok(())
    }

    /// Set a pattern that is already regex crate syntax (used by `*`).
    pub fn set_raw(&mut self, shown: &str, raw: &str, forward: bool, ignorecase: bool) -> Result<(), String> {
        let re = RegexBuilder::new(raw).case_insensitive(ignorecase).build().map_err(|e| e.to_string())?;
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

    /// Next match after (or before) the cursor. The bool is true if the
    /// search wrapped around the end of the text.
    pub fn find(&self, text: &Text, from: usize, forward: bool, wrap: bool) -> Option<(usize, usize, bool)> {
        self.regex.as_ref()?;
        let pos = text.pos_of(from);
        let lines = text.line_count();
        let at = |line: usize, s: usize, e: usize| {
            let ls = text.line_start(line);
            (ls + s, ls + e)
        };
        if forward {
            for line in pos.line..lines {
                let ms = self.matches_in_line(text, line);
                let hit = if line == pos.line { ms.into_iter().find(|m| m.0 > pos.col) } else { ms.into_iter().next() };
                if let Some((s, e)) = hit {
                    let (a, b) = at(line, s, e);
                    return Some((a, b, false));
                }
            }
            if wrap {
                for line in 0..=pos.line {
                    if let Some((s, e)) = self.matches_in_line(text, line).into_iter().next() {
                        let (a, b) = at(line, s, e);
                        return Some((a, b, true));
                    }
                }
            }
        } else {
            for line in (0..=pos.line).rev() {
                let ms = self.matches_in_line(text, line);
                let hit = if line == pos.line { ms.into_iter().rev().find(|m| m.0 < pos.col) } else { ms.into_iter().next_back() };
                if let Some((s, e)) = hit {
                    let (a, b) = at(line, s, e);
                    return Some((a, b, false));
                }
            }
            if wrap {
                for line in (pos.line..lines).rev() {
                    if let Some((s, e)) = self.matches_in_line(text, line).into_iter().next_back() {
                        let (a, b) = at(line, s, e);
                        return Some((a, b, true));
                    }
                }
            }
        }
        None
    }
}

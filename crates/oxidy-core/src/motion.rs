//! Cursor motions over plain text. Search, marks and screen-relative
//! motions need editor state and live in the editor.

use crate::cmd::Motion;
use crate::text::Text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MKind {
    Exclusive,
    Inclusive,
    Linewise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    Keep,
    Col,
    End,
}

#[derive(Clone, Copy, Debug)]
pub struct MotionOut {
    pub idx: usize,
    pub kind: MKind,
    pub want: Want,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindState {
    pub ch: char,
    pub fwd: bool,
    pub till: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Blank,
    Word,
    Punct,
}

pub fn class(c: char, big: bool) -> Class {
    if c == ' ' || c == '\t' || c == '\n' || c == '\r' {
        Class::Blank
    } else if big || c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

fn cls(t: &Text, i: usize, big: bool) -> Class {
    t.char_at(i).map(|c| class(c, big)).unwrap_or(Class::Blank)
}

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

fn is_empty_line_at(t: &Text, i: usize) -> bool {
    t.char_at(i) == Some('\n') && (i == 0 || t.char_at(i - 1) == Some('\n'))
}

pub fn next_word_start(t: &Text, start: usize, big: bool) -> usize {
    let n = t.len_chars();
    if start >= n {
        return n;
    }
    let mut i = start;
    let first = cls(t, i, big);
    if first != Class::Blank {
        while i < n && cls(t, i, big) == first {
            i += 1;
        }
    }
    let mut crossed = false;
    while i < n {
        let c = t.char_at(i).unwrap();
        if c == '\n' {
            if crossed && is_empty_line_at(t, i) {
                return i;
            }
            crossed = true;
            i += 1;
            continue;
        }
        if is_blank(c) {
            i += 1;
            continue;
        }
        return i;
    }
    n
}

pub fn prev_word_start(t: &Text, start: usize, big: bool) -> usize {
    if start == 0 {
        return 0;
    }
    let mut i = start - 1;
    loop {
        let c = t.char_at(i).unwrap_or(' ');
        if c == '\n' {
            if i == 0 || is_empty_line_at(t, i) {
                return i;
            }
            i -= 1;
        } else if is_blank(c) {
            if i == 0 {
                return 0;
            }
            i -= 1;
        } else {
            break;
        }
    }
    let c = cls(t, i, big);
    while i > 0 && cls(t, i - 1, big) == c {
        i -= 1;
    }
    i
}

pub fn word_end(t: &Text, start: usize, big: bool) -> usize {
    let n = t.len_chars();
    if n == 0 {
        return 0;
    }
    let mut i = start + 1;
    if i >= n {
        return n - 1;
    }
    while i < n && cls(t, i, big) == Class::Blank {
        i += 1;
    }
    if i >= n {
        return n - 1;
    }
    let c = cls(t, i, big);
    while i + 1 < n && cls(t, i + 1, big) == c {
        i += 1;
    }
    i
}

pub fn word_end_back(t: &Text, start: usize, big: bool) -> usize {
    let mut i = start;
    let c = cls(t, i, big);
    if c != Class::Blank {
        while i > 0 && cls(t, i, big) == c {
            i -= 1;
        }
        if i == 0 && cls(t, 0, big) == c {
            return 0;
        }
    }
    loop {
        if is_empty_line_at(t, i) {
            return i;
        }
        if cls(t, i, big) == Class::Blank {
            if i == 0 {
                return 0;
            }
            i -= 1;
        } else {
            return i;
        }
    }
}

fn clamp_col(t: &Text, line: usize, col: usize, op: bool) -> usize {
    let len = t.line_len(line);
    let max = if op { len } else { len.saturating_sub(1) };
    t.line_start(line) + col.min(max)
}

fn find_in_line(t: &Text, cur: usize, f: FindState, count: usize, repeat: bool) -> Option<usize> {
    let line = t.line_of(cur);
    let ls = t.line_start(line);
    let le = t.line_end(line);
    let mut seen = 0;
    if f.fwd {
        let mut i = cur + 1;
        if f.till && repeat {
            i += 1;
        }
        while i < le {
            if t.char_at(i) == Some(f.ch) {
                seen += 1;
                if seen == count {
                    return Some(if f.till { i - 1 } else { i });
                }
            }
            i += 1;
        }
    } else {
        if cur == ls {
            return None;
        }
        let mut i = cur;
        if f.till && repeat {
            if i == 0 {
                return None;
            }
            i -= 1;
        }
        while i > ls {
            i -= 1;
            if t.char_at(i) == Some(f.ch) {
                seen += 1;
                if seen == count {
                    return Some(if f.till { i + 1 } else { i });
                }
            }
        }
    }
    None
}

pub fn matching_pair(t: &Text, cur: usize) -> Option<usize> {
    let line = t.line_of(cur);
    let le = t.line_end(line);
    let mut i = cur;
    let (open, close, fwd) = loop {
        if i >= le {
            return None;
        }
        match t.char_at(i)? {
            '(' => break ('(', ')', true),
            '[' => break ('[', ']', true),
            '{' => break ('{', '}', true),
            ')' => break (')', '(', false),
            ']' => break (']', '[', false),
            '}' => break ('}', '{', false),
            _ => i += 1,
        }
    };
    let mut depth = 0usize;
    if fwd {
        let n = t.len_chars();
        let mut j = i + 1;
        while j < n {
            let c = t.char_at(j)?;
            if c == open {
                depth += 1;
            } else if c == close {
                if depth == 0 {
                    return Some(j);
                }
                depth -= 1;
            }
            j += 1;
        }
    } else {
        let mut j = i;
        while j > 0 {
            j -= 1;
            let c = t.char_at(j)?;
            if c == open {
                depth += 1;
            } else if c == close {
                if depth == 0 {
                    return Some(j);
                }
                depth -= 1;
            }
        }
    }
    None
}

/// Evaluate a text-only motion. `want` is the remembered column for
/// vertical moves. `op` is true when an operator is waiting for the target.
pub fn eval(
    t: &Text,
    cur: usize,
    m: Motion,
    count: Option<usize>,
    want: usize,
    op: bool,
    last_find: &mut Option<FindState>,
) -> Option<MotionOut> {
    let n = count.unwrap_or(1).max(1);
    let pos = t.pos_of(cur);
    let lines = t.line_count();
    let out = |idx, kind, want| Some(MotionOut { idx, kind, want });
    use MKind::*;
    use Want::*;
    match m {
        Motion::Left => {
            if pos.col == 0 {
                return None;
            }
            out(cur - n.min(pos.col), Exclusive, Col)
        }
        Motion::Right => {
            let len = t.line_len(pos.line);
            let max = if op { len } else { len.saturating_sub(1) };
            if pos.col >= max {
                return None;
            }
            out(cur + n.min(max - pos.col), Exclusive, Col)
        }
        Motion::Up | Motion::Down => {
            let target = if m == Motion::Up {
                if pos.line == 0 {
                    return None;
                }
                pos.line - n.min(pos.line)
            } else {
                if pos.line + 1 >= lines {
                    return None;
                }
                (pos.line + n).min(lines - 1)
            };
            let col = if want == usize::MAX { usize::MAX } else { want };
            out(clamp_col(t, target, col, false), Linewise, Keep)
        }
        Motion::LinesDown | Motion::LinesUp | Motion::Underscore => {
            let target = match m {
                Motion::LinesDown => {
                    if pos.line + 1 >= lines {
                        return None;
                    }
                    (pos.line + n).min(lines - 1)
                }
                Motion::LinesUp => {
                    if pos.line == 0 {
                        return None;
                    }
                    pos.line - n.min(pos.line)
                }
                _ => (pos.line + n - 1).min(lines - 1),
            };
            out(t.first_non_blank(target), Linewise, Col)
        }
        Motion::LineStart => out(t.line_start(pos.line), Exclusive, Col),
        Motion::FirstNonBlank => out(t.first_non_blank(pos.line), Exclusive, Col),
        Motion::LineEnd => {
            let line = (pos.line + n - 1).min(lines - 1);
            let len = t.line_len(line);
            let idx = t.line_start(line) + len.saturating_sub(1);
            out(idx, Inclusive, End)
        }
        Motion::LastNonBlank => {
            let line = (pos.line + n - 1).min(lines - 1);
            let ls = t.line_start(line);
            let mut idx = t.line_end(line);
            while idx > ls && t.char_at(idx - 1).is_some_and(is_blank) {
                idx -= 1;
            }
            out(idx.saturating_sub(1).max(ls), Inclusive, Col)
        }
        Motion::Column => out(clamp_col(t, pos.line, n - 1, op), Exclusive, Col),
        Motion::WordFwd(big) => {
            let mut i = cur;
            for k in 0..n {
                let next = next_word_start(t, i, big);
                if op && k + 1 == n && t.line_of(next) > t.line_of(i) && next < t.len_chars() + 1 {
                    // the last word on a line stops at the end of that line
                    i = t.line_end(t.line_of(i));
                    break;
                }
                i = next;
            }
            out(i, Exclusive, Col)
        }
        Motion::WordBack(big) => {
            let mut i = cur;
            for _ in 0..n {
                i = prev_word_start(t, i, big);
            }
            out(i, Exclusive, Col)
        }
        Motion::WordEnd(big) => {
            let mut i = cur;
            for _ in 0..n {
                i = word_end(t, i, big);
            }
            out(i, Inclusive, Col)
        }
        Motion::WordEndBack(big) => {
            let mut i = cur;
            for _ in 0..n {
                i = word_end_back(t, i, big);
            }
            out(i, Inclusive, Col)
        }
        Motion::Find { ch, fwd, till } => {
            let f = FindState { ch, fwd, till };
            *last_find = Some(f);
            let idx = find_in_line(t, cur, f, n, false)?;
            out(idx, if fwd { Inclusive } else { Exclusive }, Col)
        }
        Motion::RepeatFind { reverse } => {
            let mut f = (*last_find)?;
            if reverse {
                f.fwd = !f.fwd;
            }
            let idx = find_in_line(t, cur, f, n, true)?;
            out(idx, if f.fwd { Inclusive } else { Exclusive }, Col)
        }
        Motion::FileStart | Motion::FileEnd => {
            let line = match (count, m) {
                (Some(c), _) => (c.max(1) - 1).min(lines - 1),
                (None, Motion::FileStart) => 0,
                _ => lines - 1,
            };
            out(t.first_non_blank(line), Linewise, Col)
        }
        Motion::ParaFwd => {
            let mut line = pos.line;
            for _ in 0..n {
                while line < lines && t.line_len(line) == 0 {
                    line += 1;
                }
                while line < lines && t.line_len(line) > 0 {
                    line += 1;
                }
            }
            if line >= lines {
                let end = t.len_chars();
                let idx = if op { end } else { end.saturating_sub(1).max(t.line_start(lines - 1)) };
                out(idx, Exclusive, Col)
            } else {
                out(t.line_start(line), Exclusive, Col)
            }
        }
        Motion::ParaBack => {
            let mut line = pos.line;
            for _ in 0..n {
                while line > 0 && t.line_len(line) == 0 {
                    line -= 1;
                }
                while line > 0 && t.line_len(line) > 0 {
                    line -= 1;
                }
            }
            out(t.line_start(line), Exclusive, Col)
        }
        Motion::MatchPair => out(matching_pair(t, cur)?, Inclusive, Col),
        _ => None,
    }
}

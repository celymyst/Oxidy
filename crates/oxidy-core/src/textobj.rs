//! Text object selection: iw, aw, ip, i", i(, and friends.

use crate::cmd::TextObj;
use crate::motion::{Class, class};
use crate::text::Text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    Chars { start: usize, end: usize },
    Lines { first: usize, last: usize },
    Block { first: usize, last: usize, left: usize, right: usize, eol: bool },
}

fn blank(c: Option<char>) -> bool {
    matches!(c, Some(' ') | Some('\t'))
}

pub fn select(t: &Text, cur: usize, obj: TextObj, inner: bool, count: usize) -> Option<Region> {
    let count = count.max(1);
    match obj {
        TextObj::Word(big) => word(t, cur, big, inner, count),
        TextObj::Paragraph => paragraph(t, cur, inner, count),
        TextObj::Quote(q) => quote(t, cur, q, inner),
        TextObj::Pair(o, c) => pair(t, cur, o, c, inner, count),
    }
}

fn word(t: &Text, cur: usize, big: bool, inner: bool, count: usize) -> Option<Region> {
    let line = t.line_of(cur);
    let ls = t.line_start(line);
    let le = t.line_end(line);
    if ls == le {
        return Some(Region::Chars { start: cur, end: cur });
    }
    let cur = cur.min(le - 1);
    let cl = |i: usize| t.char_at(i).map(|c| class(c, big)).unwrap_or(Class::Blank);
    let c0 = cl(cur);
    let mut s = cur;
    while s > ls && cl(s - 1) == c0 {
        s -= 1;
    }
    let mut e = cur + 1;
    while e < le && cl(e) == c0 {
        e += 1;
    }
    if inner {
        for _ in 1..count {
            if e >= le {
                break;
            }
            let c = cl(e);
            while e < le && cl(e) == c {
                e += 1;
            }
        }
        return Some(Region::Chars { start: s, end: e });
    }
    let mut had_trailing = false;
    if c0 == Class::Blank {
        // whitespace plus the word that follows
        if e < le {
            let c = cl(e);
            while e < le && cl(e) == c {
                e += 1;
            }
        }
        had_trailing = true;
    } else {
        let before = e;
        while e < le && blank(t.char_at(e)) {
            e += 1;
        }
        had_trailing = e > before;
    }
    for _ in 1..count {
        if e >= le {
            break;
        }
        let c = cl(e);
        while e < le && cl(e) == c {
            e += 1;
        }
        while e < le && blank(t.char_at(e)) {
            e += 1;
        }
    }
    if !had_trailing {
        while s > ls && blank(t.char_at(s - 1)) {
            s -= 1;
        }
    }
    Some(Region::Chars { start: s, end: e })
}

fn paragraph(t: &Text, cur: usize, inner: bool, count: usize) -> Option<Region> {
    let lines = t.line_count();
    let line = t.line_of(cur);
    let is_blank_line = |l: usize| t.line_len(l) == 0;
    let kind = is_blank_line(line);
    let mut first = line;
    while first > 0 && is_blank_line(first - 1) == kind {
        first -= 1;
    }
    let mut last = line;
    let mut grow = |last: &mut usize, kind: bool| {
        while *last + 1 < lines && is_blank_line(*last + 1) == kind {
            *last += 1;
        }
    };
    grow(&mut last, kind);
    let mut cur_kind = kind;
    for _ in 1..count {
        if last + 1 >= lines {
            break;
        }
        last += 1;
        cur_kind = !cur_kind;
        grow(&mut last, cur_kind);
    }
    if !inner {
        if last + 1 < lines {
            last += 1;
            let k = is_blank_line(last);
            grow(&mut last, k);
        } else if !kind {
            // no trailing blank lines: take the ones before instead
            while first > 0 && is_blank_line(first - 1) {
                first -= 1;
            }
        }
    }
    Some(Region::Lines { first, last })
}

fn quote(t: &Text, cur: usize, q: char, inner: bool) -> Option<Region> {
    let line = t.line_of(cur);
    let ls = t.line_start(line);
    let le = t.line_end(line);
    let mut qs = Vec::new();
    let mut i = ls;
    while i < le {
        let c = t.char_at(i)?;
        if c == '\\' {
            i += 2;
            continue;
        }
        if c == q {
            qs.push(i);
        }
        i += 1;
    }
    let pair = qs
        .chunks(2)
        .filter(|p| p.len() == 2)
        .find(|p| p[0] <= cur && cur <= p[1])
        .or_else(|| qs.chunks(2).filter(|p| p.len() == 2).find(|p| p[0] > cur))?;
    let (s, e) = (pair[0], pair[1]);
    if inner {
        return Some(Region::Chars { start: s + 1, end: e });
    }
    let mut end = e + 1;
    let mut start = s;
    let had = blank(t.char_at(end));
    while end < le && blank(t.char_at(end)) {
        end += 1;
    }
    if !had {
        while start > ls && blank(t.char_at(start - 1)) {
            start -= 1;
        }
    }
    Some(Region::Chars { start, end })
}

fn enclosing(t: &Text, cur: usize, open: char, close: char) -> Option<(usize, usize)> {
    let c = t.char_at(cur);
    let start = if c == Some(open) {
        cur
    } else {
        let mut depth = 0usize;
        let mut i = cur;
        if c == Some(close) {
            if i == 0 {
                return None;
            }
            i -= 1;
        }
        loop {
            match t.char_at(i) {
                Some(ch) if ch == close => depth += 1,
                Some(ch) if ch == open => {
                    if depth == 0 {
                        break i;
                    }
                    depth -= 1;
                }
                _ => {}
            }
            if i == 0 {
                return None;
            }
            i -= 1;
        }
    };
    let n = t.len_chars();
    let mut depth = 0usize;
    let mut i = start + 1;
    while i < n {
        match t.char_at(i) {
            Some(ch) if ch == open => depth += 1,
            Some(ch) if ch == close => {
                if depth == 0 {
                    return Some((start, i));
                }
                depth -= 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn pair(t: &Text, cur: usize, open: char, close: char, inner: bool, count: usize) -> Option<Region> {
    let (mut s, mut e) = enclosing(t, cur, open, close)?;
    for _ in 1..count {
        if s == 0 {
            return None;
        }
        let (s2, e2) = enclosing(t, s - 1, open, close)?;
        s = s2;
        e = e2;
    }
    if !inner {
        return Some(Region::Chars { start: s, end: e + 1 });
    }
    let mut start = s + 1;
    let mut moved = false;
    if t.char_at(start) == Some('\n') {
        start += 1;
        moved = true;
    }
    let close_line = t.line_of(e);
    let before_close = t.slice(t.line_start(close_line), e);
    if moved && before_close.chars().all(|c| c == ' ' || c == '\t') {
        let first = t.line_of(start);
        if close_line > first {
            return Some(Region::Lines { first, last: close_line - 1 });
        }
        return Some(Region::Chars { start: e, end: e });
    }
    Some(Region::Chars { start: start.min(e), end: e })
}

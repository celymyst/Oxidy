//! Text object selection: iw, aw, ip, is, it, i", i(, and friends.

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
        TextObj::Tag => tag(t, cur, inner, count),
        TextObj::Sentence => sentence(t, cur, inner, count),
    }
}

/// An element with both tags, as char indexes. Close tags are exclusive at the end.
struct Element {
    open_start: usize,
    open_end: usize,
    close_start: usize,
    close_end: usize,
}

const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

fn at_str(chars: &[char], i: usize, s: &str) -> bool {
    s.chars().enumerate().all(|(k, c)| chars.get(i + k) == Some(&c))
}

/// Every element in the text that has an open and a close tag. Comments, doctypes, processing
/// instructions, self-closing tags and void elements such as `<br>` are not elements; a close tag
/// with no open tag is ignored, and an open tag that is never closed is dropped.
fn elements(t: &Text) -> Vec<Element> {
    let chars: Vec<char> = t.chars_at(0).collect();
    let n = chars.len();
    let mut stack: Vec<(String, usize, usize)> = Vec::new();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        if chars[i] != '<' {
            i += 1;
            continue;
        }
        if at_str(&chars, i, "<!--") {
            i += 4;
            while i < n && !at_str(&chars, i, "-->") {
                i += 1;
            }
            i += 3;
            continue;
        }
        if matches!(chars.get(i + 1), Some('!') | Some('?')) {
            while i < n && chars[i] != '>' {
                i += 1;
            }
            i += 1;
            continue;
        }
        let closing = chars.get(i + 1) == Some(&'/');
        let name_start = i + 1 + closing as usize;
        let mut j = name_start;
        while j < n && (chars[j].is_alphanumeric() || matches!(chars[j], '-' | '_' | ':' | '.')) {
            j += 1;
        }
        if j == name_start {
            i += 1;
            continue;
        }
        let name: String = chars[name_start..j].iter().collect::<String>().to_lowercase();
        let mut k = j;
        let mut quote: Option<char> = None;
        while k < n {
            match (quote, chars[k]) {
                (Some(q), c) if c == q => quote = None,
                (None, c @ ('"' | '\'')) => quote = Some(c),
                (None, '>') => break,
                _ => {}
            }
            k += 1;
        }
        if k >= n {
            break;
        }
        let end = k + 1;
        if closing {
            if let Some(pos) = stack.iter().rposition(|(nm, _, _)| *nm == name) {
                let (_, os, oe) = stack[pos].clone();
                stack.truncate(pos);
                out.push(Element { open_start: os, open_end: oe, close_start: i, close_end: end });
            }
        } else if chars[k - 1] != '/' && !VOID.contains(&name.as_str()) {
            stack.push((name, i, end));
        }
        i = end;
    }
    out
}

fn tag(t: &Text, cur: usize, inner: bool, count: usize) -> Option<Region> {
    let mut around: Vec<Element> = elements(t).into_iter().filter(|e| e.open_start <= cur && cur < e.close_end).collect();
    // nested elements: the smaller one is the inner one
    around.sort_by_key(|e| e.close_end - e.open_start);
    let e = around.get(count - 1)?;
    Some(if inner {
        Region::Chars { start: e.open_end, end: e.close_start }
    } else {
        Region::Chars { start: e.open_start, end: e.close_end }
    })
}

/// Sentences and the white space between them, within the paragraph around `cur`. A sentence ends
/// at `.`, `!` or `?`, any closing `)]"'` after it, and then white space or the end of the paragraph.
fn sentence(t: &Text, cur: usize, inner: bool, count: usize) -> Option<Region> {
    let blank = |l: usize| t.line_string(l).trim().is_empty();
    let line = t.line_of(cur);
    if blank(line) {
        let (mut a, mut b) = (line, line);
        while a > 0 && blank(a - 1) {
            a -= 1;
        }
        while b + 1 < t.line_count() && blank(b + 1) {
            b += 1;
        }
        return Some(Region::Lines { first: a, last: b });
    }
    let (mut first, mut last) = (line, line);
    while first > 0 && !blank(first - 1) {
        first -= 1;
    }
    while last + 1 < t.line_count() && !blank(last + 1) {
        last += 1;
    }
    let base = t.line_start(first);
    let chars: Vec<char> = t.slice(base, t.line_end(last)).chars().collect();
    let n = chars.len();
    // (start, end, is white space)
    let mut segs: Vec<(usize, usize, bool)> = Vec::new();
    let mut i = 0;
    while i < n {
        let s = i;
        if chars[i].is_whitespace() {
            while i < n && chars[i].is_whitespace() {
                i += 1;
            }
            segs.push((s, i, true));
            continue;
        }
        while i < n {
            let c = chars[i];
            i += 1;
            if matches!(c, '.' | '!' | '?') {
                while i < n && matches!(chars[i], ')' | ']' | '"' | '\'') {
                    i += 1;
                }
                if i >= n || chars[i].is_whitespace() {
                    break;
                }
            }
        }
        segs.push((s, i, false));
    }
    let rel = cur.checked_sub(base)?.min(n.saturating_sub(1));
    let k = segs.iter().position(|(s, e, _)| *s <= rel && rel < *e)?;
    let (start, end) = if inner {
        (segs[k].0, segs[(k + count - 1).min(segs.len() - 1)].1)
    } else if segs[k].2 {
        // white space: it and the sentences after it
        let mut last = k;
        let mut left = count;
        let mut j = k + 1;
        while j < segs.len() && left > 0 {
            if !segs[j].2 {
                left -= 1;
                last = j;
            }
            j += 1;
        }
        (segs[k].0, segs[last].1)
    } else {
        // sentences with the white space after each; before the first one if the last has none
        let mut last = k;
        let mut left = count;
        let mut j = k;
        while j < segs.len() && left > 0 {
            if !segs[j].2 {
                left -= 1;
                last = j;
                if segs.get(j + 1).is_some_and(|s| s.2) {
                    last = j + 1;
                }
            }
            j += 1;
        }
        let trailing = segs[last].2;
        let start = if !trailing && k > 0 && segs[k - 1].2 { segs[k - 1].0 } else { segs[k].0 };
        (start, segs[last].1)
    };
    Some(Region::Chars { start: base + start, end: base + end })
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
    let had_trailing;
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
    let grow = |last: &mut usize, kind: bool| {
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

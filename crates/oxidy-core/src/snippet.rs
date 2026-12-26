//! The snippet syntax language servers use in completion items.
//!
//! `parse` turns the source into the text to insert plus the places the
//! cursor visits: `$1`, `${2:default}`, `${3|one,two|}`, the final `$0`, and
//! variables such as `$TM_FILENAME`. A stop that appears more than once is a
//! mirror: every copy holds the same text. Variable transforms
//! (`${1/regex/format/}`) are read and dropped, so the stop behaves like a
//! plain mirror. Broken syntax stays as text instead of failing.

use std::collections::HashMap;

/// How deep placeholders may nest before the rest is taken as text.
const MAX_DEPTH: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    /// 0 is the final position.
    pub index: u32,
    /// Character ranges in `Snippet::text`, in text order. The first is the one
    /// that is typed into; the others mirror it.
    pub ranges: Vec<(usize, usize)>,
    /// The options of a `${1|a,b|}` stop. Empty for the others.
    pub choices: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Snippet {
    pub text: String,
    /// In the order they are visited: 1, 2, 3 and so on, then the final stop. The last
    /// one is always the final stop; it is added at the end of the text when the
    /// source has no `$0`.
    pub stops: Vec<Stop>,
}

/// One place in the source where a stop appeared.
struct Occ {
    index: u32,
    start: usize,
    end: usize,
    choices: Vec<String>,
    /// Counts every stop in the source in reading order, also those that are dropped,
    /// so that both passes agree on which one is which.
    ordinal: usize,
}

/// What the first pass found out: for each stop that appears more than once, which
/// copy holds the text, and the text.
type Held = HashMap<u32, (usize, Vec<char>)>;

struct Parser<'a> {
    src: Vec<char>,
    i: usize,
    out: Vec<char>,
    indent: Vec<char>,
    var: &'a dyn Fn(&str) -> Option<String>,
    occ: Vec<Occ>,
    ordinal: usize,
    held: &'a Held,
    depth: usize,
    /// The stops whose default text is being read.
    open: Vec<u32>,
}

/// Reads `src`. `indent` is added after every line break in the result, so that a
/// snippet inserted on an indented line keeps its shape. `var` answers the variables.
pub fn parse(src: &str, indent: &str, var: &dyn Fn(&str) -> Option<String>) -> Snippet {
    let none = Held::new();
    let first = run(src, indent, var, &none);
    // The copies of one stop all show the text of the first copy that has any.
    let mut held = Held::new();
    let mut repeated = false;
    for o in &first.occ {
        if first.occ.iter().filter(|p| p.index == o.index).count() > 1 {
            repeated = true;
            if o.end > o.start && !held.contains_key(&o.index) {
                held.insert(o.index, (o.ordinal, first.out[o.start..o.end].to_vec()));
            }
        }
    }
    let done = if repeated { run(src, indent, var, &held) } else { first };
    build(done)
}

struct Run {
    out: Vec<char>,
    occ: Vec<Occ>,
}

fn run(src: &str, indent: &str, var: &dyn Fn(&str) -> Option<String>, held: &Held) -> Run {
    let mut p = Parser {
        src: src.chars().collect(),
        i: 0,
        out: Vec::new(),
        indent: indent.chars().collect(),
        var,
        occ: Vec::new(),
        ordinal: 0,
        held,
        depth: 0,
        open: Vec::new(),
    };
    p.seq(false);
    Run { out: p.out, occ: p.occ }
}

fn build(r: Run) -> Snippet {
    let n = r.out.len();
    let mut by_index: Vec<(u32, Vec<(usize, usize)>, Vec<String>)> = Vec::new();
    for o in &r.occ {
        match by_index.iter_mut().find(|(i, _, _)| *i == o.index) {
            Some((_, ranges, choices)) => {
                ranges.push((o.start, o.end));
                if choices.is_empty() {
                    *choices = o.choices.clone();
                }
            }
            None => by_index.push((o.index, vec![(o.start, o.end)], o.choices.clone())),
        }
    }
    // 1, 2, 3, ... and then the final stop
    by_index.sort_by_key(|(i, _, _)| if *i == 0 { u64::MAX } else { *i as u64 });
    let mut stops: Vec<Stop> = by_index
        .into_iter()
        .map(|(index, mut ranges, choices)| {
            ranges.sort();
            Stop { index, ranges, choices }
        })
        .collect();
    if stops.last().map_or(true, |s| s.index != 0) {
        stops.push(Stop { index: 0, ranges: vec![(n, n)], choices: Vec::new() });
    }
    Snippet { text: r.out.into_iter().collect(), stops }
}

fn is_name_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic()
}

impl Parser<'_> {
    fn peek(&self, at: usize) -> Option<char> {
        self.src.get(self.i + at).copied()
    }

    fn emit(&mut self, c: char) {
        self.out.push(c);
        if c == '\n' {
            self.out.extend(self.indent.iter().copied());
        }
    }

    /// Reads text and stops until the end, or until the `}` that closes a placeholder.
    fn seq(&mut self, nested: bool) {
        while let Some(c) = self.peek(0) {
            match c {
                '\\' => match self.peek(1) {
                    Some(n @ ('$' | '}' | '\\')) => {
                        self.emit(n);
                        self.i += 2;
                    }
                    _ => {
                        self.emit('\\');
                        self.i += 1;
                    }
                },
                '$' => {
                    let (at, out, occ, ord) = (self.i, self.out.len(), self.occ.len(), self.ordinal);
                    if !self.dollar() {
                        // not a stop: the dollar sign is text and the rest is read again
                        self.i = at;
                        self.out.truncate(out);
                        self.occ.truncate(occ);
                        self.ordinal = ord;
                        self.emit('$');
                        self.i += 1;
                    }
                }
                '}' if nested => return,
                c => {
                    self.emit(c);
                    self.i += 1;
                }
            }
        }
    }

    fn number(&mut self) -> Option<u32> {
        let from = self.i;
        let mut n: u32 = 0;
        while let Some(d) = self.peek(0).and_then(|c| c.to_digit(10)) {
            n = (n * 10 + d).min(1_000_000);
            self.i += 1;
        }
        (self.i > from).then_some(n)
    }

    fn name(&mut self) -> Option<String> {
        if !self.peek(0).is_some_and(is_name_start) {
            return None;
        }
        let mut s = String::new();
        while let Some(c) = self.peek(0).filter(|c| c.is_ascii_alphanumeric() || *c == '_') {
            s.push(c);
            self.i += 1;
        }
        Some(s)
    }

    /// Reads what follows a `$`, which is at the cursor. False when it is not a stop or a variable.
    fn dollar(&mut self) -> bool {
        self.i += 1;
        match self.peek(0) {
            Some(c) if c.is_ascii_digit() => match self.number() {
                Some(n) => self.stop(n, Vec::new(), false),
                None => false,
            },
            Some(c) if is_name_start(c) => match self.name() {
                Some(name) => self.variable(&name, false),
                None => false,
            },
            Some('{') if self.depth < MAX_DEPTH => {
                self.i += 1;
                if self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
                    let Some(n) = self.number() else { return false };
                    match self.peek(0) {
                        Some('}') => {
                            self.i += 1;
                            self.stop(n, Vec::new(), false)
                        }
                        Some(':') => {
                            self.i += 1;
                            self.stop(n, Vec::new(), true)
                        }
                        Some('|') => {
                            self.i += 1;
                            match self.choices() {
                                Some(choices) => self.stop(n, choices, false),
                                None => false,
                            }
                        }
                        Some('/') => self.skip_transform() && self.stop(n, Vec::new(), false),
                        _ => false,
                    }
                } else {
                    let Some(name) = self.name() else { return false };
                    match self.peek(0) {
                        Some('}') => {
                            self.i += 1;
                            self.variable(&name, false)
                        }
                        Some(':') => {
                            self.i += 1;
                            self.variable(&name, true)
                        }
                        Some('/') => self.skip_transform() && self.variable(&name, false),
                        _ => false,
                    }
                }
            }
            _ => false,
        }
    }

    /// Reads the text up to the `}` that closes a default. False when there is none.
    fn body(&mut self) -> bool {
        self.depth += 1;
        self.seq(true);
        self.depth -= 1;
        if self.peek(0) == Some('}') {
            self.i += 1;
            true
        } else {
            false
        }
    }

    /// A stop. With `body`, the text up to the closing brace is its default.
    fn stop(&mut self, index: u32, choices: Vec<String>, body: bool) -> bool {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        if self.open.contains(&index) {
            // the stop inside its own default is just text
            if body {
                return self.body();
            }
            for c in choices.first().into_iter().flat_map(|c| c.chars()) {
                self.emit(c);
            }
            return true;
        }
        let start = self.out.len();
        let held = self.held.get(&index).filter(|(ord, _)| *ord != ordinal).map(|(_, text)| text.clone());
        let slot = self.occ.len();
        self.occ.push(Occ { index, start, end: start, choices: choices.clone(), ordinal });

        if body {
            self.open.push(index);
            let ok = self.body();
            self.open.pop();
            if !ok {
                return false;
            }
            if held.is_some() {
                // a copy of a stop shows the text of the first one, whatever it says itself
                self.out.truncate(start);
                self.occ.truncate(slot + 1);
            }
        } else if held.is_none() {
            if let Some(first) = choices.first() {
                for c in first.chars() {
                    self.emit(c);
                }
            }
        }
        if let Some(text) = held {
            self.out.extend(text);
        }
        self.occ[slot].end = self.out.len();
        true
    }

    /// A variable: its value when known, else the default, else the text as written.
    fn variable(&mut self, name: &str, body: bool) -> bool {
        let value = (self.var)(name);
        if body {
            let (keep_out, keep_occ, keep_ord) = (self.out.len(), self.occ.len(), self.ordinal);
            if !self.body() {
                return false;
            }
            if let Some(v) = value {
                self.out.truncate(keep_out);
                self.occ.truncate(keep_occ);
                self.ordinal = keep_ord;
                for c in v.chars() {
                    self.emit(c);
                }
            }
            return true;
        }
        match value {
            Some(v) => {
                for c in v.chars() {
                    self.emit(c);
                }
            }
            None => {
                // unknown: it was not meant as a variable
                self.emit('$');
                for c in name.chars() {
                    self.emit(c);
                }
            }
        }
        true
    }

    /// The options of a choice, after `${1|`. None when the list is not closed by `|}`.
    fn choices(&mut self) -> Option<Vec<String>> {
        let mut all = Vec::new();
        let mut cur = String::new();
        loop {
            match self.peek(0)? {
                '\\' => match self.peek(1) {
                    Some(n @ (',' | '|' | '\\' | '$' | '}')) => {
                        cur.push(n);
                        self.i += 2;
                    }
                    _ => {
                        cur.push('\\');
                        self.i += 1;
                    }
                },
                ',' => {
                    all.push(std::mem::take(&mut cur));
                    self.i += 1;
                }
                '|' if self.peek(1) == Some('}') => {
                    all.push(cur);
                    self.i += 2;
                    return Some(all);
                }
                c => {
                    cur.push(c);
                    self.i += 1;
                }
            }
        }
    }

    /// Skips `/regex/format/options}`, from the first slash. False when it is not closed.
    fn skip_transform(&mut self) -> bool {
        self.i += 1;
        let mut slashes = 1;
        let mut nest = 0usize;
        while let Some(c) = self.peek(0) {
            match c {
                '\\' => self.i += 2,
                '$' if self.peek(1) == Some('{') => {
                    nest += 1;
                    self.i += 2;
                }
                '}' if nest > 0 => {
                    nest -= 1;
                    self.i += 1;
                }
                '}' if slashes >= 3 => {
                    self.i += 1;
                    return true;
                }
                '}' => return false,
                '/' if nest == 0 => {
                    slashes += 1;
                    self.i += 1;
                }
                _ => self.i += 1,
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_vars(_: &str) -> Option<String> {
        None
    }

    fn p(src: &str) -> Snippet {
        parse(src, "", &no_vars)
    }

    /// The text of range `r` of stop number `n` (in visiting order).
    fn at(s: &Snippet, n: usize, r: usize) -> String {
        let (a, b) = s.stops[n].ranges[r];
        s.text.chars().skip(a).take(b - a).collect()
    }

    #[test]
    fn plain_text_has_only_the_final_stop() {
        let s = p("hello world");
        assert_eq!(s.text, "hello world");
        assert_eq!(s.stops, vec![Stop { index: 0, ranges: vec![(11, 11)], choices: vec![] }]);
    }

    #[test]
    fn numbered_stops_come_in_order_and_the_final_one_last() {
        let s = p("fn $1($2) { $0 }");
        assert_eq!(s.text, "fn () {  }");
        let order: Vec<u32> = s.stops.iter().map(|s| s.index).collect();
        assert_eq!(order, vec![1, 2, 0]);
        assert_eq!(s.stops[0].ranges, vec![(3, 3)]);
        assert_eq!(s.stops[1].ranges, vec![(4, 4)]);
        assert_eq!(s.stops[2].ranges, vec![(8, 8)]);
    }

    #[test]
    fn stops_out_of_text_order_still_visit_by_number() {
        let s = p("$2 and $1");
        let order: Vec<u32> = s.stops.iter().map(|s| s.index).collect();
        assert_eq!(order, vec![1, 2, 0]);
        assert_eq!(s.stops[0].ranges, vec![(5, 5)]);
    }

    #[test]
    fn placeholders_keep_their_default_text() {
        let s = p("let ${1:name} = ${2:value};");
        assert_eq!(s.text, "let name = value;");
        assert_eq!(at(&s, 0, 0), "name");
        assert_eq!(at(&s, 1, 0), "value");
    }

    #[test]
    fn braces_without_a_default_are_a_plain_stop() {
        let s = p("a${1}b");
        assert_eq!(s.text, "ab");
        assert_eq!(s.stops[0].ranges, vec![(1, 1)]);
    }

    #[test]
    fn a_mirror_shows_the_text_of_the_first_copy() {
        let s = p("${1:x} = $1;");
        assert_eq!(s.text, "x = x;");
        assert_eq!(s.stops[0].ranges, vec![(0, 1), (4, 5)]);
    }

    #[test]
    fn a_mirror_can_come_before_the_placeholder() {
        let s = p("$1 and ${1:x}");
        assert_eq!(s.text, "x and x");
        assert_eq!(s.stops[0].ranges, vec![(0, 1), (6, 7)]);
    }

    #[test]
    fn two_copies_with_text_use_the_first() {
        let s = p("${1:a} ${1:b}");
        assert_eq!(s.text, "a a");
        assert_eq!(s.stops[0].ranges, vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn a_choice_shows_its_first_option() {
        let s = p("${1|pub,pub(crate),private|} fn");
        assert_eq!(s.text, "pub fn");
        assert_eq!(s.stops[0].choices, vec!["pub", "pub(crate)", "private"]);
        assert_eq!(s.stops[0].ranges, vec![(0, 3)]);
    }

    #[test]
    fn choice_escapes() {
        let s = p(r"${1|a\,b,c\|d|}");
        assert_eq!(s.stops[0].choices, vec!["a,b", "c|d"]);
        assert_eq!(s.text, "a,b");
    }

    #[test]
    fn placeholders_can_hold_stops() {
        let s = p("${1:foo ${2:bar}} $0");
        assert_eq!(s.text, "foo bar ");
        assert_eq!(s.stops[0].ranges, vec![(0, 7)]);
        assert_eq!(s.stops[1].ranges, vec![(4, 7)]);
        assert_eq!(s.stops[2].ranges, vec![(8, 8)]);
    }

    #[test]
    fn escapes_give_the_plain_character() {
        let s = p(r"cost: \$5 \\ {\}");
        assert_eq!(s.text, r"cost: $5 \ {}");
        assert_eq!(s.stops.len(), 1);
    }

    #[test]
    fn a_backslash_before_anything_else_stays() {
        assert_eq!(p(r"a\nb").text, r"a\nb");
    }

    #[test]
    fn the_indent_follows_every_line_break() {
        let s = parse("if $1 {\n\t$0\n}", "    ", &no_vars);
        assert_eq!(s.text, "if  {\n    \t\n    }");
        assert_eq!(s.stops[0].ranges, vec![(3, 3)]);
        assert_eq!(s.stops[1].ranges, vec![(11, 11)]);
    }

    #[test]
    fn the_indent_also_reaches_text_inside_placeholders() {
        let s = parse("${1:a\nb}", "  ", &no_vars);
        assert_eq!(s.text, "a\n  b");
        assert_eq!(s.stops[0].ranges, vec![(0, 5)]);
    }

    #[test]
    fn variables_are_replaced() {
        let vars = |n: &str| (n == "TM_FILENAME").then(|| "main.rs".to_string());
        assert_eq!(parse("// $TM_FILENAME ${TM_FILENAME}", "", &vars).text, "// main.rs main.rs");
    }

    #[test]
    fn an_unknown_variable_stays_as_written() {
        assert_eq!(p("echo $HOME and ${USER}").text, "echo $HOME and $USER");
    }

    #[test]
    fn an_unknown_variable_with_a_default_uses_it() {
        assert_eq!(p("${NOPE:fallback}!").text, "fallback!");
    }

    #[test]
    fn a_known_variable_ignores_its_default() {
        let vars = |n: &str| (n == "X").then(|| "known".to_string());
        assert_eq!(parse("${X:other}", "", &vars).text, "known");
    }

    #[test]
    fn a_transform_is_dropped_and_the_stop_stays() {
        let s = p("${1:abc} ${1/(.*)/${1:/upcase}/g}");
        assert_eq!(s.text, "abc abc");
        assert_eq!(s.stops[0].ranges, vec![(0, 3), (4, 7)]);
    }

    #[test]
    fn broken_syntax_stays_as_text() {
        for src in ["$", "${", "${1", "${1:abc", "${1|a,b}", "${foo", "$ 1", "${1:a${2:b}", "${/x/}", "${1/a/b}", "a}b"] {
            let s = p(src);
            assert_eq!(s.stops.last().unwrap().index, 0, "{src}");
        }
        assert_eq!(p("a}b").text, "a}b");
        assert_eq!(p("cost $ 5").text, "cost $ 5");
        assert_eq!(p("${1:abc").text, "${1:abc");
        assert_eq!(p("${1|a,b}").text, "${1|a,b}");
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        let src = "${1:".repeat(500) + "x" + &"}".repeat(500);
        let s = p(&src);
        assert!(s.text.contains('x'));
    }

    #[test]
    fn counting_is_in_characters_not_bytes() {
        let s = p("é${1:ü}ß$0");
        assert_eq!(s.text, "éüß");
        assert_eq!(s.stops[0].ranges, vec![(1, 2)]);
        assert_eq!(s.stops[1].ranges, vec![(3, 3)]);
    }

    #[test]
    fn a_large_number_is_clamped() {
        let s = p("$99999999999999999999");
        assert_eq!(s.stops.len(), 2);
    }

    /// Random input from the characters that matter must never panic or give a range outside the text.
    #[test]
    fn random_sources_keep_their_invariants() {
        let alphabet: Vec<char> = "$${}}:|,\\/1230aZ_ \n".chars().collect();
        let mut x: u64 = 0x9E3779B97F4A7C15;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..4000 {
            let n = (next() % 24) as usize;
            let src: String = (0..n).map(|_| alphabet[(next() % alphabet.len() as u64) as usize]).collect();
            let s = parse(&src, "  ", &|v| (v == "Z").then(|| "zed".to_string()));
            let len = s.text.chars().count();
            assert_eq!(s.stops.last().unwrap().index, 0, "{src:?}");
            let mut seen = std::collections::HashSet::new();
            for stop in &s.stops {
                assert!(seen.insert(stop.index), "{src:?}: index {} twice", stop.index);
                assert!(!stop.ranges.is_empty(), "{src:?}");
                for &(a, b) in &stop.ranges {
                    assert!(a <= b && b <= len, "{src:?}: {a}..{b} of {len}");
                }
            }
            // the copies of one stop read the same
            for stop in &s.stops {
                let first = at_range(&s.text, stop.ranges[0]);
                for &r in &stop.ranges[1..] {
                    assert_eq!(at_range(&s.text, r), first, "{src:?}");
                }
            }
        }
    }

    fn at_range(text: &str, (a, b): (usize, usize)) -> String {
        text.chars().skip(a).take(b - a).collect()
    }
}

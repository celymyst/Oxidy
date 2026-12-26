//! Colors for the text of each open file.
//!
//! Two sources feed one answer. The language server sends semantic tokens
//! when it can; they are stored as spans per row and shifted when the text
//! changes. Everything they do not cover comes from a small lexer that knows
//! comments, strings, numbers, keywords and the shapes of names. The lexer
//! needs no server, so a file has colors from the first frame.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use crossterm::style::Color;
use oxidy_core::TextChange;

use crate::plugins::theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Keyword,
    String,
    Comment,
    Number,
    Type,
    Namespace,
    Function,
    Macro,
    Operator,
    Property,
    Variable,
    Parameter,
    EnumMember,
    Regexp,
}

impl Kind {
    /// The key of this kind in `Theme::to_map`.
    fn key(self) -> &'static str {
        match self {
            Kind::Keyword => "keyword",
            Kind::String => "string",
            Kind::Comment => "comment",
            Kind::Number => "number",
            Kind::Type => "type",
            Kind::Namespace => "namespace",
            Kind::Function => "function",
            Kind::Macro => "macro",
            Kind::Operator => "operator",
            Kind::Property => "property",
            Kind::Variable => "variable",
            Kind::Parameter => "parameter",
            Kind::EnumMember => "enumMember",
            Kind::Regexp => "regexp",
        }
    }

    /// Kind for a token type name from a language server, if it has one.
    pub fn from_lsp(name: &str) -> Option<Kind> {
        Some(match name {
            "keyword" | "modifier" | "selfKeyword" | "label" | "controlKeyword" | "storage" => Kind::Keyword,
            "string" | "char" => Kind::String,
            "comment" => Kind::Comment,
            "number" | "boolean" | "formatSpecifier" | "escapeSequence" | "constParameter" => Kind::Number,
            "type" | "class" | "struct" | "enum" | "interface" | "typeParameter" | "typeAlias" | "union" | "builtinType"
            | "selfTypeKeyword" | "lifetime" | "generic" => Kind::Type,
            "namespace" | "module" => Kind::Namespace,
            "function" | "method" => Kind::Function,
            "macro" | "decorator" | "attribute" | "derive" | "deriveHelper" | "attributeBracket" => Kind::Macro,
            "operator" => Kind::Operator,
            "property" => Kind::Property,
            "variable" => Kind::Variable,
            "parameter" => Kind::Parameter,
            "enumMember" => Kind::EnumMember,
            "regexp" => Kind::Regexp,
            _ => return None,
        })
    }
}

/// Colors for each kind, taken from the theme.
pub struct Palette {
    map: HashMap<String, Color>,
    pub fg: Color,
}

impl Palette {
    pub fn new(theme: &Theme) -> Self {
        Self { map: theme.to_map(), fg: theme.foreground() }
    }

    pub fn color(&self, kind: Kind) -> Color {
        self.map.get(kind.key()).copied().unwrap_or(self.fg)
    }
}

/// A run of characters of one kind, `start..end` in characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

// ----- languages -----

struct Lang {
    line_comments: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static [char],
    /// Quote characters whose strings can run over several lines.
    multiline: &'static [char],
    triple: bool,
    keywords: &'static [&'static str],
    types: &'static [&'static str],
    consts: &'static [&'static str],
    macro_bang: bool,
    rust: bool,
}

const RUST: Lang = Lang {
    line_comments: &["//"],
    block: Some(("/*", "*/")),
    quotes: &['"', '\''],
    multiline: &['"'],
    triple: false,
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "fn", "for",
        "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self",
        "static", "struct", "super", "trait", "type", "unsafe", "use", "where", "while", "union",
    ],
    types: &[
        "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
        "f32", "f64",
    ],
    consts: &["true", "false"],
    macro_bang: true,
    rust: true,
};

const PYTHON: Lang = Lang {
    line_comments: &["#"],
    block: None,
    quotes: &['"', '\''],
    multiline: &[],
    triple: true,
    keywords: &[
        "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except",
        "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass",
        "raise", "return", "try", "while", "with", "yield", "self", "match", "case",
    ],
    types: &["int", "str", "float", "bool", "list", "dict", "set", "tuple", "bytes", "object"],
    consts: &["True", "False", "None"],
    macro_bang: false,
    rust: false,
};

const JS: Lang = Lang {
    line_comments: &["//"],
    block: Some(("/*", "*/")),
    quotes: &['"', '\'', '`'],
    multiline: &['`'],
    triple: false,
    keywords: &[
        "async", "await", "break", "case", "catch", "class", "const", "continue", "default", "delete", "do", "else",
        "export", "extends", "finally", "for", "from", "function", "if", "implements", "import", "in", "instanceof",
        "interface", "let", "new", "of", "private", "protected", "public", "readonly", "return", "static", "super",
        "switch", "this", "throw", "try", "type", "typeof", "var", "void", "while", "with", "yield", "enum",
    ],
    types: &["string", "number", "boolean", "any", "unknown", "never", "object", "symbol", "bigint"],
    consts: &["true", "false", "null", "undefined", "NaN"],
    macro_bang: false,
    rust: false,
};

const GO: Lang = Lang {
    line_comments: &["//"],
    block: Some(("/*", "*/")),
    quotes: &['"', '\'', '`'],
    multiline: &['`'],
    triple: false,
    keywords: &[
        "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough", "for", "func", "go",
        "goto", "if", "import", "interface", "map", "package", "range", "return", "select", "struct", "switch", "type",
        "var",
    ],
    types: &[
        "bool", "byte", "rune", "string", "error", "int", "int8", "int16", "int32", "int64", "uint", "uint8", "uint16",
        "uint32", "uint64", "float32", "float64", "any",
    ],
    consts: &["true", "false", "nil", "iota"],
    macro_bang: false,
    rust: false,
};

const C: Lang = Lang {
    line_comments: &["//"],
    block: Some(("/*", "*/")),
    quotes: &['"', '\''],
    multiline: &[],
    triple: false,
    keywords: &[
        "auto", "break", "case", "catch", "class", "const", "constexpr", "continue", "default", "delete", "do", "else",
        "enum", "explicit", "extern", "for", "friend", "goto", "if", "inline", "namespace", "new", "operator",
        "private", "protected", "public", "register", "return", "sizeof", "static", "struct", "switch", "template",
        "this", "throw", "try", "typedef", "typename", "union", "using", "virtual", "volatile", "while",
    ],
    types: &[
        "void", "int", "char", "short", "long", "float", "double", "unsigned", "signed", "bool", "size_t", "uint8_t",
        "uint16_t", "uint32_t", "uint64_t", "int8_t", "int16_t", "int32_t", "int64_t",
    ],
    consts: &["true", "false", "NULL", "nullptr"],
    macro_bang: false,
    rust: false,
};

const JAVA: Lang = Lang {
    line_comments: &["//"],
    block: Some(("/*", "*/")),
    quotes: &['"', '\''],
    multiline: &[],
    triple: true,
    keywords: &[
        "abstract", "as", "break", "case", "catch", "class", "continue", "default", "do", "else", "enum", "extends",
        "final", "finally", "for", "fun", "func", "guard", "if", "implements", "import", "in", "interface", "is", "let",
        "new", "override", "package", "private", "protected", "public", "return", "static", "struct", "super",
        "switch", "this", "throw", "throws", "try", "val", "var", "when", "while", "where", "extension", "protocol",
    ],
    types: &[
        "void", "int", "long", "short", "byte", "float", "double", "boolean", "char", "String", "Int", "Double",
        "Bool", "Float", "Any",
    ],
    consts: &["true", "false", "null", "nil"],
    macro_bang: false,
    rust: false,
};

const SHELL: Lang = Lang {
    line_comments: &["#"],
    block: None,
    quotes: &['"', '\''],
    multiline: &['"', '\''],
    triple: false,
    keywords: &[
        "if", "then", "else", "elif", "fi", "for", "while", "do", "done", "case", "esac", "in", "function", "return",
        "local", "export", "set", "unset", "source", "exit",
    ],
    types: &[],
    consts: &["true", "false"],
    macro_bang: false,
    rust: false,
};

const DATA: Lang = Lang {
    line_comments: &["#"],
    block: None,
    quotes: &['"', '\''],
    multiline: &[],
    triple: false,
    keywords: &[],
    types: &[],
    consts: &["true", "false", "null", "yes", "no"],
    macro_bang: false,
    rust: false,
};

const JSON: Lang = Lang {
    line_comments: &[],
    block: None,
    quotes: &['"'],
    multiline: &[],
    triple: false,
    keywords: &[],
    types: &[],
    consts: &["true", "false", "null"],
    macro_bang: false,
    rust: false,
};

fn lang_of(path: &str) -> Option<&'static Lang> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => &RUST,
        "py" | "pyi" => &PYTHON,
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" => &JS,
        "go" => &GO,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "m" | "mm" => &C,
        "java" | "kt" | "kts" | "swift" | "scala" | "cs" => &JAVA,
        "sh" | "bash" | "zsh" | "fish" => &SHELL,
        "toml" | "yaml" | "yml" | "ini" | "conf" => &DATA,
        "json" | "jsonc" => &JSON,
        _ => return None,
    })
}

// ----- the lexer -----

/// What a line leaves open for the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum State {
    #[default]
    Normal,
    Block,
    /// Inside a string that started on an earlier line: the quote, and whether it is a triple quote.
    Str(char, bool),
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn starts_with_at(chars: &[char], at: usize, pat: &str) -> bool {
    let mut i = at;
    for p in pat.chars() {
        if chars.get(i) != Some(&p) {
            return false;
        }
        i += 1;
    }
    true
}

/// Spans of one line, and the state the next line starts in.
fn lex_line(lang: &Lang, chars: &[char], mut state: State) -> (Vec<Span>, State) {
    let mut spans = Vec::new();
    let n = chars.len();
    let mut i = 0;
    let push = |spans: &mut Vec<Span>, start: usize, end: usize, kind: Kind| {
        if end > start {
            spans.push(Span { start, end, kind });
        }
    };

    // closes a string or comment that began on an earlier line
    match state {
        State::Block => {
            let end = lang.block.map(|b| b.1).unwrap_or("*/");
            let mut j = 0;
            while j < n && !starts_with_at(chars, j, end) {
                j += 1;
            }
            if j < n {
                j += end.chars().count();
                state = State::Normal;
            }
            push(&mut spans, 0, j.min(n), Kind::Comment);
            i = j.min(n);
        }
        State::Str(q, triple) => {
            let mut j = 0;
            let mut closed = false;
            while j < n {
                if chars[j] == '\\' {
                    j += 2;
                    continue;
                }
                if chars[j] == q && (!triple || (chars.get(j + 1) == Some(&q) && chars.get(j + 2) == Some(&q))) {
                    j += if triple { 3 } else { 1 };
                    closed = true;
                    break;
                }
                j += 1;
            }
            let j = j.min(n);
            push(&mut spans, 0, j, Kind::String);
            if closed {
                state = State::Normal;
            }
            i = j;
        }
        State::Normal => {}
    }
    if state != State::Normal {
        return (spans, state);
    }

    while i < n {
        let c = chars[i];

        if lang.line_comments.iter().any(|m| starts_with_at(chars, i, m)) {
            push(&mut spans, i, n, Kind::Comment);
            return (spans, State::Normal);
        }
        if let Some((open, close)) = lang.block {
            if starts_with_at(chars, i, open) {
                let mut j = i + open.chars().count();
                while j < n && !starts_with_at(chars, j, close) {
                    j += 1;
                }
                if j < n {
                    j += close.chars().count();
                    push(&mut spans, i, j, Kind::Comment);
                    i = j;
                    continue;
                }
                push(&mut spans, i, n, Kind::Comment);
                return (spans, State::Block);
            }
        }

        if lang.rust && c == '#' && (chars.get(i + 1) == Some(&'[') || (chars.get(i + 1) == Some(&'!') && chars.get(i + 2) == Some(&'['))) {
            let mut j = i;
            while j < n && chars[j] != ']' {
                j += 1;
            }
            let j = (j + 1).min(n);
            push(&mut spans, i, j, Kind::Macro);
            i = j;
            continue;
        }

        if lang.quotes.contains(&c) {
            // Rust: 'a is a lifetime, 'a' and '\n' are characters
            if lang.rust && c == '\'' {
                let is_char = chars.get(i + 1) == Some(&'\\') || chars.get(i + 2) == Some(&'\'');
                if !is_char {
                    let mut j = i + 1;
                    while j < n && is_ident(chars[j]) {
                        j += 1;
                    }
                    push(&mut spans, i, j, Kind::Type);
                    i = j.max(i + 1);
                    continue;
                }
            }
            if lang.triple && starts_with_at(chars, i, &format!("{c}{c}{c}")) {
                let mut j = i + 3;
                let mut closed = false;
                while j < n {
                    if chars[j] == '\\' {
                        j += 2;
                        continue;
                    }
                    if chars[j] == c && chars.get(j + 1) == Some(&c) && chars.get(j + 2) == Some(&c) {
                        j += 3;
                        closed = true;
                        break;
                    }
                    j += 1;
                }
                let j = j.min(n);
                push(&mut spans, i, j, Kind::String);
                if !closed {
                    return (spans, State::Str(c, true));
                }
                i = j;
                continue;
            }
            let mut j = i + 1;
            let mut closed = false;
            while j < n {
                if chars[j] == '\\' {
                    j += 2;
                    continue;
                }
                if chars[j] == c {
                    j += 1;
                    closed = true;
                    break;
                }
                j += 1;
            }
            let j = j.min(n);
            push(&mut spans, i, j, Kind::String);
            if !closed && lang.multiline.contains(&c) {
                return (spans, State::Str(c, false));
            }
            i = j;
            continue;
        }

        if c.is_ascii_digit() && (i == 0 || !is_ident(chars[i - 1])) {
            let mut j = i + 1;
            while j < n {
                let d = chars[j];
                if d.is_alphanumeric() || d == '_' {
                    j += 1;
                } else if d == '.' && chars.get(j + 1).map_or(false, |x| x.is_ascii_digit()) {
                    j += 1;
                } else {
                    break;
                }
            }
            push(&mut spans, i, j, Kind::Number);
            i = j;
            continue;
        }

        if is_ident_start(c) {
            let mut j = i + 1;
            while j < n && is_ident(chars[j]) {
                j += 1;
            }
            let word: String = chars[i..j].iter().collect();
            let mut k = j;
            while k < n && chars[k] == ' ' {
                k += 1;
            }
            let kind = if lang.keywords.contains(&word.as_str()) {
                Some(Kind::Keyword)
            } else if lang.types.contains(&word.as_str()) {
                Some(Kind::Type)
            } else if lang.consts.contains(&word.as_str()) {
                Some(Kind::Number)
            } else if lang.macro_bang && chars.get(j) == Some(&'!') && chars.get(j + 1) != Some(&'=') {
                j += 1;
                Some(Kind::Macro)
            } else if chars.get(k) == Some(&'(') {
                Some(Kind::Function)
            } else if word.chars().next().map_or(false, |f| f.is_uppercase()) && word.chars().any(|x| x.is_lowercase()) {
                Some(Kind::Type)
            } else {
                None
            };
            if let Some(kind) = kind {
                push(&mut spans, i, j, kind);
            }
            i = j;
            continue;
        }

        i += 1;
    }
    (spans, State::Normal)
}

// ----- per-file store -----

#[derive(Default)]
struct Lexed {
    /// `starts[row]` is the state the lexer is in at the start of the row.
    starts: Vec<State>,
}

#[derive(Default)]
struct DocSyntax {
    lang: Option<&'static Lang>,
    /// Semantic spans from the server, one list per row.
    semantic: Vec<Vec<Span>>,
    lexed: RefCell<Lexed>,
}

#[derive(Default)]
pub struct Syntax {
    docs: HashMap<String, DocSyntax>,
}

impl Syntax {
    fn doc(&mut self, path: &str) -> &mut DocSyntax {
        self.docs.entry(path.to_string()).or_insert_with(|| DocSyntax {
            lang: lang_of(path),
            ..Default::default()
        })
    }

    /// Replaces the semantic spans of `path` with a fresh answer from the server.
    pub fn set_semantic(&mut self, path: &str, rows: Vec<Vec<Span>>) {
        self.doc(path).semantic = rows;
    }

    /// Keeps spans in place after an edit until the server answers again.
    pub fn apply_change(&mut self, path: &str, change: &TextChange) {
        let d = self.doc(path);
        let row = change.start.line;
        d.lexed.borrow_mut().starts.truncate(row + 1);

        let removed_lines = change.removed.matches('\n').count();
        let inserted_lines = change.inserted.matches('\n').count();
        if d.semantic.is_empty() {
            return;
        }
        while d.semantic.len() <= row {
            d.semantic.push(Vec::new());
        }

        if removed_lines == 0 && inserted_lines == 0 {
            let at = change.start.col;
            let removed = change.removed.chars().count();
            let inserted = change.inserted.chars().count();
            let old_end = at + removed;
            let delta = inserted as isize - removed as isize;
            let shift = |x: usize| (x as isize + delta).max(0) as usize;
            let spans = std::mem::take(&mut d.semantic[row]);
            d.semantic[row] = spans
                .into_iter()
                .filter_map(|s| {
                    if s.end <= at {
                        Some(s)
                    } else if s.start >= old_end {
                        Some(Span { start: shift(s.start), end: shift(s.end), kind: s.kind })
                    } else {
                        // the edit lands inside the span: it grows or shrinks with it
                        let end = shift(s.end);
                        if end > s.start { Some(Span { start: s.start, end, kind: s.kind }) } else { None }
                    }
                })
                .collect();
        } else {
            // rows that held the removed text go away, new empty rows take their place
            let from = row + 1;
            let to = (row + 1 + removed_lines).min(d.semantic.len());
            d.semantic.splice(from.min(d.semantic.len())..to, std::iter::repeat_with(Vec::new).take(inserted_lines));
            let at = change.start.col;
            if let Some(spans) = d.semantic.get_mut(row) {
                spans.retain(|s| s.end <= at);
            }
        }
    }

    /// One color per character of `row`. `line_at` gives the text of any row.
    pub fn colors(&self, path: &str, row: usize, line_at: &dyn Fn(usize) -> String, palette: &Palette) -> Vec<Color> {
        let line: Vec<char> = line_at(row).chars().collect();
        let mut out = vec![palette.fg; line.len()];
        let Some(d) = self.docs.get(path) else {
            return self.fresh_colors(path, row, line_at, palette);
        };

        if let Some(lang) = d.lang {
            let mut lexed = d.lexed.borrow_mut();
            while lexed.starts.len() <= row {
                let r = lexed.starts.len();
                let state = if r == 0 { State::Normal } else {
                    let prev: Vec<char> = line_at(r - 1).chars().collect();
                    lex_line(lang, &prev, lexed.starts[r - 1]).1
                };
                lexed.starts.push(state);
            }
            let (spans, _) = lex_line(lang, &line, lexed.starts[row]);
            for s in spans {
                for slot in out.iter_mut().take(s.end.min(line.len())).skip(s.start) {
                    *slot = palette.color(s.kind);
                }
            }
        }
        if let Some(spans) = d.semantic.get(row) {
            for s in spans {
                for slot in out.iter_mut().take(s.end.min(line.len())).skip(s.start) {
                    *slot = palette.color(s.kind);
                }
            }
        }
        out
    }

    /// For a file the store has not seen yet: this row alone, as if no comment or string is open.
    fn fresh_colors(&self, path: &str, row: usize, line_at: &dyn Fn(usize) -> String, palette: &Palette) -> Vec<Color> {
        let line: Vec<char> = line_at(row).chars().collect();
        let mut out = vec![palette.fg; line.len()];
        if let Some(lang) = lang_of(path) {
            for s in lex_line(lang, &line, State::Normal).0 {
                for slot in out.iter_mut().take(s.end.min(line.len())).skip(s.start) {
                    *slot = palette.color(s.kind);
                }
            }
        }
        out
    }

    /// Forgets a file that was closed.
    pub fn forget(&mut self, path: &str) {
        self.docs.remove(path);
    }

    /// Makes the store know `path`, so the lexer cache is used on later frames.
    pub fn track(&mut self, path: &str) {
        self.doc(path);
    }
}

/// Spans from the server's semantic token data.
///
/// `data` is the packed list of five numbers per token. Columns and lengths
/// count UTF-16 units; the spans count characters. `line_at` gives the text
/// of a row.
pub fn decode_semantic(data: &[i32], types: &[String], line_at: &dyn Fn(usize) -> String) -> Vec<Vec<Span>> {
    let mut rows: Vec<Vec<Span>> = Vec::new();
    let (mut line, mut start16) = (0usize, 0usize);
    let mut cached: Option<(usize, Vec<char>)> = None;

    for t in data.chunks_exact(5) {
        let (dl, ds, len, ty) = (t[0] as usize, t[1] as usize, t[2] as usize, t[3] as usize);
        if dl > 0 {
            line += dl;
            start16 = ds;
        } else {
            start16 += ds;
        }
        let Some(name) = types.get(ty) else { continue };
        let Some(kind) = Kind::from_lsp(name) else { continue };

        if cached.as_ref().map(|c| c.0) != Some(line) {
            cached = Some((line, line_at(line).chars().collect()));
        }
        let chars = &cached.as_ref().unwrap().1;
        let (start, end) = (col_from_utf16(chars, start16), col_from_utf16(chars, start16 + len));
        if end > start {
            while rows.len() <= line {
                rows.push(Vec::new());
            }
            rows[line].push(Span { start, end, kind });
        }
    }
    rows
}

/// Character index of a UTF-16 column in a line.
pub fn col_from_utf16(chars: &[char], col16: usize) -> usize {
    let mut units = 0;
    for (i, c) in chars.iter().enumerate() {
        if units >= col16 {
            return i;
        }
        units += c.len_utf16();
    }
    chars.len()
}

/// UTF-16 column of a character index.
pub fn col_to_utf16(chars: &[char], col: usize) -> usize {
    chars.iter().take(col).map(|c| c.len_utf16()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    fn kinds(line: &str, state: State, lang: &Lang) -> (Vec<(String, Kind)>, State) {
        let c = chars(line);
        let (spans, st) = lex_line(lang, &c, state);
        (spans.into_iter().map(|s| (c[s.start..s.end].iter().collect(), s.kind)).collect(), st)
    }

    #[test]
    fn rust_line_has_keywords_strings_and_calls() {
        let (k, _) = kinds("let x = foo(\"hi\", 42); // done", State::Normal, &RUST);
        assert_eq!(
            k,
            vec![
                ("let".to_string(), Kind::Keyword),
                ("foo".to_string(), Kind::Function),
                ("\"hi\"".to_string(), Kind::String),
                ("42".to_string(), Kind::Number),
                ("// done".to_string(), Kind::Comment),
            ]
        );
    }

    #[test]
    fn rust_lifetimes_chars_and_macros() {
        let (k, _) = kinds("fn f<'a>(c: char) { println!(\"{}\", 'x'); }", State::Normal, &RUST);
        let has = |t: &str, kind: Kind| k.iter().any(|(s, kk)| s == t && *kk == kind);
        assert!(has("'a", Kind::Type));
        assert!(has("println!", Kind::Macro) || has("println", Kind::Macro));
        assert!(has("'x'", Kind::String));
        assert!(has("char", Kind::Type));
    }

    #[test]
    fn block_comment_carries_over_lines() {
        let (_, st) = kinds("a /* start", State::Normal, &RUST);
        assert_eq!(st, State::Block);
        let (k, st) = kinds("still comment */ let", State::Block, &RUST);
        assert_eq!(st, State::Normal);
        assert_eq!(k[0], ("still comment */".to_string(), Kind::Comment));
        assert_eq!(k[1], ("let".to_string(), Kind::Keyword));
    }

    #[test]
    fn python_triple_quotes_carry_over() {
        let (_, st) = kinds("x = \"\"\"doc", State::Normal, &PYTHON);
        assert_eq!(st, State::Str('"', true));
        let (k, st) = kinds("more\"\"\" + 1", State::Str('"', true), &PYTHON);
        assert_eq!(st, State::Normal);
        assert_eq!(k[0].1, Kind::String);
        assert_eq!(k[1], ("1".to_string(), Kind::Number));
    }

    #[test]
    fn numbers_do_not_swallow_ranges_or_names() {
        let (k, _) = kinds("for i in 0..10 { x1 }", State::Normal, &RUST);
        assert!(k.contains(&("0".to_string(), Kind::Number)));
        assert!(k.contains(&("10".to_string(), Kind::Number)));
        assert!(!k.iter().any(|(s, _)| s == "x1"));
    }

    #[test]
    fn semantic_decode_uses_char_columns() {
        // "é = foo": é is one UTF-16 unit; foo starts at char 4
        let line = "é = foo".to_string();
        let types = vec!["function".to_string(), "variable".to_string()];
        let data = [0, 4, 3, 0, 0];
        let rows = decode_semantic(&data, &types, &|_| line.clone());
        assert_eq!(rows[0], vec![Span { start: 4, end: 7, kind: Kind::Function }]);
        // an astral character counts as two UTF-16 units
        let line2 = "😀 foo".to_string();
        let rows = decode_semantic(&[0, 3, 3, 0, 0], &types, &|_| line2.clone());
        assert_eq!(rows[0], vec![Span { start: 2, end: 5, kind: Kind::Function }]);
    }

    #[test]
    fn edits_move_spans() {
        use oxidy_core::Pos;
        let mut s = Syntax::default();
        s.set_semantic("a.rs", vec![vec![Span { start: 4, end: 7, kind: Kind::Function }]]);
        // insert two characters before the span
        s.apply_change(
            "a.rs",
            &TextChange { start: Pos { line: 0, col: 1 }, old_end: Pos { line: 0, col: 1 }, removed: String::new(), inserted: "xy".into() },
        );
        assert_eq!(s.docs["a.rs"].semantic[0], vec![Span { start: 6, end: 9, kind: Kind::Function }]);
        // a new line pushes later rows down
        s.set_semantic("a.rs", vec![vec![], vec![Span { start: 0, end: 2, kind: Kind::Keyword }]]);
        s.apply_change(
            "a.rs",
            &TextChange { start: Pos { line: 0, col: 0 }, old_end: Pos { line: 0, col: 0 }, removed: String::new(), inserted: "\n".into() },
        );
        assert_eq!(s.docs["a.rs"].semantic.len(), 3);
        assert_eq!(s.docs["a.rs"].semantic[2], vec![Span { start: 0, end: 2, kind: Kind::Keyword }]);
    }

    #[test]
    fn utf16_columns_round_trip() {
        let c = chars("a😀b");
        assert_eq!(col_to_utf16(&c, 2), 3);
        assert_eq!(col_from_utf16(&c, 3), 2);
        assert_eq!(col_from_utf16(&c, 99), 3);
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;

    #[test]
    fn default_theme_gives_each_kind_its_own_color() {
        let p = Palette::new(&Theme::default());
        let rgb = |k| match p.color(k) {
            Color::Rgb { r, g, b } => format!("{r:02x}{g:02x}{b:02x}"),
            _ => "other".into(),
        };
        assert_eq!(rgb(Kind::Type), "5fc8d8");
        assert_eq!(rgb(Kind::Keyword), "a48cf0");
        assert_eq!(rgb(Kind::Function), "8ab0f2");
        assert_eq!(rgb(Kind::Namespace), "a9b3c0");
        assert_eq!(rgb(Kind::Operator), "8592a3");
    }
}

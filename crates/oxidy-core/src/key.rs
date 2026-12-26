//! Key events shared by every front end and the vim input parser.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Esc,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Insert,
    F(u8),
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyEvent {
    pub key: Key,
    pub mods: Modifiers,
}

impl KeyEvent {
    pub fn new(key: Key) -> Self {
        Self { key, mods: Modifiers::default() }
    }

    pub fn ch(c: char) -> Self {
        Self::new(Key::Char(c))
    }

    pub fn ctrl(c: char) -> Self {
        let mut e = Self::ch(c);
        e.mods.ctrl = true;
        e
    }

    pub fn is_ctrl(&self, c: char) -> bool {
        self.mods.ctrl && self.key == Key::Char(c)
    }
}

/// Parses vim-style key notation: `dw`, `<Esc>`, `<C-r>`, `<CR>`, `<lt>`.
/// Anything that is not a recognised `<name>` is taken literally.
pub fn parse_keys(s: &str) -> Vec<KeyEvent> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '<' {
            if let Some(end) = chars[i..].iter().take(16).position(|c| *c == '>') {
                let name: String = chars[i + 1..i + end].iter().collect();
                if let Some(ev) = parse_named(&name) {
                    out.push(ev);
                    i += end + 1;
                    continue;
                }
            }
        }
        out.push(KeyEvent::ch(chars[i]));
        i += 1;
    }
    out
}

fn single(s: &str) -> Option<KeyEvent> {
    let mut it = s.chars();
    let c = it.next()?;
    if it.next().is_none() { Some(KeyEvent::ch(c)) } else { None }
}

fn parse_named(name: &str) -> Option<KeyEvent> {
    for (prefix, which) in [("C-", 0), ("c-", 0), ("A-", 1), ("a-", 1), ("S-", 2), ("s-", 2)] {
        if let Some(rest) = name.strip_prefix(prefix) {
            let mut e = parse_named(rest).or_else(|| single(rest))?;
            match which {
                0 => e.mods.ctrl = true,
                1 => e.mods.alt = true,
                _ => e.mods.shift = true,
            }
            return Some(e);
        }
    }
    let lower = name.to_ascii_lowercase();
    let key = match lower.as_str() {
        "esc" => Key::Esc,
        "cr" | "enter" | "return" => Key::Enter,
        "bs" | "backspace" => Key::Backspace,
        "tab" => Key::Tab,
        "del" | "delete" => Key::Delete,
        "ins" | "insert" => Key::Insert,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "space" => Key::Char(' '),
        "lt" => Key::Char('<'),
        "bar" => Key::Char('|'),
        f if f.starts_with('f') && f.len() > 1 => Key::F(f[1..].parse().ok()?),
        _ => return None,
    };
    Some(KeyEvent::new(key))
}

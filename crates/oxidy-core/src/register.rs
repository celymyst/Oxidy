//! Registers: unnamed, named, numbered and small-delete.

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegKind {
    Char,
    Line,
    Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reg {
    /// Lines joined with `\n`, no trailing newline for linewise text.
    pub text: String,
    pub kind: RegKind,
}

impl Reg {
    pub fn new(text: impl Into<String>, kind: RegKind) -> Self {
        Self { text: text.into(), kind }
    }
}

/// The system clipboard. The host provides one; the core only reads and writes text.
pub trait Clipboard {
    /// The current text, or `None` when it cannot be read.
    fn get(&self) -> Option<String>;
    fn set(&self, text: &str);
}

/// What the clipboard holds after a yank of `r`: linewise text ends with a newline.
pub fn clip_text(r: &Reg) -> String {
    match r.kind {
        RegKind::Line => format!("{}\n", r.text),
        _ => r.text.clone(),
    }
}

/// A register for text that came from outside the editor. Text ending in a newline pastes as lines.
pub fn reg_from_text(s: &str) -> Reg {
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    match s.strip_suffix('\n') {
        Some(body) => Reg::new(body, RegKind::Line),
        None => Reg::new(s, RegKind::Char),
    }
}

#[derive(Default)]
pub struct Registers {
    regs: HashMap<char, Reg>,
}

impl Registers {
    pub fn get(&self, name: Option<char>) -> Option<&Reg> {
        self.regs.get(&name.unwrap_or('"').to_ascii_lowercase())
    }

    fn put(&mut self, name: char, reg: Reg) {
        if name.is_ascii_uppercase() {
            let lower = name.to_ascii_lowercase();
            match self.regs.get_mut(&lower) {
                Some(old) => {
                    if reg.kind == RegKind::Line || old.kind == RegKind::Line {
                        old.text.push('\n');
                        old.kind = RegKind::Line;
                    }
                    old.text.push_str(&reg.text);
                    let merged = old.clone();
                    self.regs.insert('"', merged);
                }
                None => {
                    self.regs.insert(lower, reg.clone());
                    self.regs.insert('"', reg);
                }
            }
        } else {
            self.regs.insert(name, reg.clone());
            self.regs.insert('"', reg);
        }
    }

    pub fn yank(&mut self, name: Option<char>, reg: Reg) {
        match name {
            Some('_') => {}
            Some(n) => self.put(n, reg),
            None => {
                self.regs.insert('0', reg.clone());
                self.regs.insert('"', reg);
            }
        }
    }

    pub fn delete(&mut self, name: Option<char>, reg: Reg) {
        match name {
            Some('_') => {}
            Some(n) => self.put(n, reg),
            None => {
                if reg.kind == RegKind::Line || reg.text.contains('\n') {
                    for i in (1..9).rev() {
                        let from = char::from_digit(i, 10).unwrap();
                        let to = char::from_digit(i + 1, 10).unwrap();
                        if let Some(r) = self.regs.get(&from).cloned() {
                            self.regs.insert(to, r);
                        }
                    }
                    self.regs.insert('1', reg.clone());
                } else {
                    self.regs.insert('-', reg.clone());
                }
                self.regs.insert('"', reg);
            }
        }
    }

    pub fn set(&mut self, name: char, reg: Reg) {
        self.regs.insert(name, reg);
    }
}

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::cell::RefCell;

use crate::core::types::Token;
use crossterm::style::Color;
use regex::Regex;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone)]
pub struct Highlighter {
    pub current_filetype: String,
    pub rules: HashMap<String, HashMap<String, String>>,
    pub colors: HashMap<String, Color>,
    pub tokens: RefCell<Vec<Vec<Token>>>,
    pub cache: RefCell<HashMap<u64, Vec<Token>>>
}

impl Highlighter {
    pub fn new(rules: HashMap<String, HashMap<String, String>>) -> Self {
        let mut colors: HashMap<String, Color> = HashMap::new();

        colors.insert("bg".into(), Color::Reset);
        colors.insert("fg".into(), Color::White);

        colors.insert("namespace".into(), Color::Blue);
        colors.insert("type".into(), Color::Magenta);
        colors.insert("class".into(), Color::Magenta);
        colors.insert("enum".into(), Color::Magenta);
        colors.insert("interface".into(), Color::Magenta);
        colors.insert("struct".into(), Color::Magenta);
        colors.insert("typeParameter".into(), Color::Cyan);

        colors.insert("parameter".into(), Color::White);
        colors.insert("variable".into(), Color::White);
        colors.insert("property".into(), Color::Yellow);
        colors.insert("enumMember".into(), Color::Yellow);

        colors.insert("event".into(), Color::Green);
        colors.insert("function".into(), Color::Green);
        colors.insert("method".into(), Color::Green);
        colors.insert("macro".into(), Color::Cyan);

        colors.insert("keyword".into(), Color::Blue);
        colors.insert("modifier".into(), Color::Blue);
        colors.insert("operator".into(), Color::White);

        colors.insert("comment".into(), Color::DarkGrey);
        colors.insert("string".into(), Color::Red);
        colors.insert("number".into(), Color::Cyan);
        colors.insert("regexp".into(), Color::Cyan);

        Self {
            current_filetype: "".to_string(),
            rules,
            colors,
            cache: RefCell::new(HashMap::new()),
            tokens: RefCell::new(Vec::new()),
        }
    }

    pub fn init(&mut self, current_filetype: String) {
        self.current_filetype = current_filetype;
    }

    pub fn hash_bytes_default_hasher(&self, data: &[u8]) -> u64 {
        let mut hasher = DefaultHasher::new();
        data.hash(&mut hasher);
        hasher.finish()
    }

    pub fn highlight(&self, line: &str, index: usize) -> Vec<Token> {
        let mut tokens: Vec<Token> = Vec::new();

        if let Some(val) = self.tokens.borrow().get(index) {
            tokens.extend(val.clone());
        }

        let checksum = self.hash_bytes_default_hasher(line.as_bytes());

        if let Some(cached) = self.cache.borrow().get(&checksum) && cached.len() > 0 {
            tokens.extend(cached.clone());
            return tokens;
        }

        if line.is_empty() {
            return tokens;
        }

        if tokens.is_empty() {
            if let Some(rules) = self.rules.get(&self.current_filetype) {
                for (key, regex_source) in rules {
                    let re = Regex::new(regex_source).unwrap();

                    for cap in re.captures_iter(line) {
                        if let Some(cap) = cap.get(1) {
                            tokens.push(Token {
                                row: index,
                                text: cap.as_str().to_string(),
                                offset: cap.start(),
                                style: Some(self.colors[key].clone()),
                            });
                        }
                    }
                }
            } else {
                tokens.push(Token {
                    row: index,
                    text: line.to_string(),
                    offset: 0,
                    style: Some(self.colors["fg"].clone()),
                });
            }
        }

        let mut found_tokens = Vec::new();
        let mut buffer = String::new();

        let mut i = 0;
        while i < line.len() {
            let is_token_start = tokens.iter().any(|t| t.offset == i);

            if is_token_start {
                if !buffer.is_empty() {
                    let start = i - buffer.len();
                    found_tokens.push(Token {
                        row: index,
                        text: buffer.clone(),
                        offset: start,
                        style: Some(Color::White),
                    });
                    buffer.clear();
                }

                if let Some(existing) = tokens.iter().find(|t| t.offset == i) {
                    i += existing.text.len();
                    continue;
                }
            }

            if let Some(ch) = line.chars().nth(i) {
                buffer.push(ch);
            }

            if i == line.len() - 1 && !buffer.is_empty() {
                let start = i + 1 - buffer.len();
                found_tokens.push(Token {
                    row: index,
                    text: buffer.clone(),
                    offset: start,
                    style: Some(Color::White),
                });
            }

            i += 1;
        }

        tokens.extend(found_tokens);
        tokens.sort_by_key(|t| t.offset);

        self.cache.borrow_mut().insert(checksum, tokens.clone());

        tokens
    }

    pub fn shift_line_tokens(&self, row: usize, col: usize, width: isize) {
        if let Some(tokens) = self.tokens.borrow_mut().get_mut(row) {
            for token in tokens {
                if token.offset >= col {
                    let new_offset = (token.offset as isize) + width;
                    token.offset = new_offset.max(0) as usize;
                }
            }
        }
        self.cache.borrow_mut().clear();
    }

    pub fn apply_edit(&self, start_row: usize, start_col: usize, 
                  deleted_lines: usize, deleted_cols: usize,
                  inserted_lines: usize, inserted_cols: usize) 
    {
        let mut tokens = self.tokens.borrow_mut();

        if tokens.is_empty() { return }

        for i in 0..inserted_lines {
            tokens.insert(start_row + i, vec![]);

            if !tokens[start_row].is_empty() {
                let mut line = tokens[start_row].clone();
                let (left, right) = line.split_at_mut(start_col);
                
                if let Some(last) = left.last() {
                    for token in right.iter_mut() {
                        token.offset -= last.offset + last.text.len() + 1;
                    }
                }

                tokens[start_row] = left.to_vec();
                tokens[start_row + i] = right.to_vec();
            }
            
        }

        for i in 0..deleted_lines {
            let mut line = tokens.remove(start_row);
            // update offsets
            if let Some(last) = tokens[start_row - 1].last() {
                for token in line.iter_mut() {
                    token.offset += last.offset + last.text.len() + 1;
                }
            }

            tokens[start_row - 1].extend(line);
            
        }

        if deleted_cols > 0 || inserted_cols > 0 {
            let del_end = start_col + deleted_cols;
            let delta = inserted_cols as isize - deleted_cols as isize;
            if let Some(line_tokens) = tokens.get_mut(start_row) {
                // tokens that began inside the removed text are gone; the next
                // LSP response restores the ones that were cut in half
                line_tokens.retain(|t| !(t.offset >= start_col && t.offset < del_end));
                for token in line_tokens.iter_mut() {
                    if token.offset >= del_end {
                        token.offset = (token.offset as isize + delta).max(0) as usize;
                    }
                }
            }
        }

        self.cache.borrow_mut().clear();
    }

    /// A line break and `indent` blank columns were typed at `col` of `row`.
    /// Tokens from `col` on move to the new row below.
    pub fn split_row(&self, row: usize, col: usize, indent: usize) {
        let mut tokens = self.tokens.borrow_mut();
        if row >= tokens.len() {
            return;
        }
        let line = std::mem::take(&mut tokens[row]);
        let (mut left, mut right): (Vec<Token>, Vec<Token>) = (Vec::new(), Vec::new());
        for mut t in line {
            let len = t.text.chars().count();
            if t.offset + len <= col {
                left.push(t);
            } else if t.offset >= col {
                t.offset = t.offset - col + indent;
                right.push(t);
            } else {
                let keep = col - t.offset;
                let tail: String = t.text.chars().skip(keep).collect();
                right.push(Token { row: row + 1, text: tail, offset: indent, style: t.style });
                t.text = t.text.chars().take(keep).collect();
                left.push(t);
            }
        }
        tokens[row] = left;
        tokens.insert(row + 1, right);
        Self::renumber(&mut tokens, row);
        self.cache.borrow_mut().clear();
    }

    /// `old_rows` rows starting at `start_row` were replaced by `new_rows`
    /// rows. The new rows have no tokens until the next LSP response.
    pub fn reshape_rows(&self, start_row: usize, old_rows: usize, new_rows: usize) {
        let mut tokens = self.tokens.borrow_mut();
        if tokens.is_empty() {
            return;
        }
        let start = start_row.min(tokens.len());
        let end = (start + old_rows).min(tokens.len());
        tokens.splice(start..end, std::iter::repeat_with(Vec::new).take(new_rows));
        Self::renumber(&mut tokens, start);
        self.cache.borrow_mut().clear();
    }

    fn renumber(tokens: &mut Vec<Vec<Token>>, from: usize) {
        for (row, line) in tokens.iter_mut().enumerate().skip(from) {
            for t in line.iter_mut() {
                t.row = row;
            }
        }
    }

    pub fn get_tokens(&self, row: usize) -> Option<Vec<Token>> {
        let value = self.tokens.borrow();

        return value.clone().get(row).cloned()
    }
    
    pub fn update_tokens(&self, tokens: Vec<Vec<Token>>) {
        *self.tokens.borrow_mut() = tokens;
        self.cache.borrow_mut().clear();
    }
}

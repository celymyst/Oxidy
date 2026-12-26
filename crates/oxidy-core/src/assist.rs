//! What a language server adds on top of the text: a completion menu in
//! insert mode, a popup with hover text, and edits that arrive from outside.
//!
//! The core never talks to a server. It asks the host with an Ex line
//! (`complete`, `hover`, `definition`) and takes the answer through the
//! methods here.

use std::io;
use std::path::Path;

use crate::doc::Document;
use crate::editor::{Editor, Effect, Mode};
use crate::key::{Key, KeyEvent};
use crate::text::Pos;

/// Rows the menu shows at once.
pub const MENU_ROWS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub label: String,
    pub detail: String,
    /// One letter that says what the item is: f function, v variable, s struct, and so on.
    pub kind: char,
    /// What replaces the word before the cursor.
    pub insert: String,
    /// What typing is matched against.
    pub filter: String,
    /// `insert` is snippet source: placeholders to walk through with Tab.
    pub snippet: bool,
    /// Column on the cursor's line where the replaced text starts, when the server wants
    /// more replaced than the word before the cursor: `v.len().if` becomes a whole `if`.
    pub start: Option<usize>,
    /// Edits elsewhere in the file that come with the item: the receiver a postfix completion
    /// swallows, or the `use` line an auto-import adds. Positions are from when the menu opened.
    pub extra: Vec<EditAt>,
}

#[derive(Clone, Debug)]
pub struct Menu {
    pub items: Vec<MenuItem>,
    /// Indexes into `items` that match what was typed, best first.
    pub shown: Vec<usize>,
    /// Position in `shown`, or None until the user moves into the list.
    pub sel: Option<usize>,
    /// First row of `shown` that is visible.
    pub top: usize,
    /// Character index where the word being completed starts.
    pub anchor: usize,
    pub doc: usize,
    pub line: usize,
}

/// One edit from the server: replace `start..end` with `text`. Columns count characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditAt {
    pub start: Pos,
    pub end: Pos,
    pub text: String,
}

/// Turns a server edit into character offsets in `d` and the text to put there. `None` for an
/// edit that has nothing to do. Servers see the final newline as part of the text, so an edit can
/// end on the line after the last one; the buffer keeps that newline as a flag, not as text.
fn resolve_edit(d: &Document, e: EditAt) -> Option<(usize, usize, String)> {
    let lines = d.text.line_count();
    let past_end = e.end.line >= lines && d.final_newline;
    let start_past = e.start.line >= lines && d.final_newline;
    let mut text = e.text;
    if start_past && text.is_empty() {
        return None;
    }
    if past_end && text.ends_with('\n') {
        text.pop();
    }
    // an insert after the final newline goes on a new line in our text
    if start_past {
        text.insert(0, '\n');
    }
    let at = |p: Pos| {
        let line = p.line.min(lines.saturating_sub(1));
        let (start, end) = (d.text.line_start(line), d.text.line_end(line));
        if p.line >= lines { end } else { (start + p.col).min(end) }
    };
    let (s, t) = (at(e.start), at(e.end));
    Some((s.min(t), t.max(s), text))
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Matches `query` against `text` ignoring case. Prefix matches rank first,
/// then substrings, then letters in order.
fn rank(query: &str, text: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(3);
    }
    let (q, t) = (query.to_lowercase(), text.to_lowercase());
    if t.starts_with(&q) {
        return Some(0);
    }
    if t.contains(&q) {
        return Some(1);
    }
    let mut it = t.chars();
    if q.chars().all(|c| it.any(|x| x == c)) {
        return Some(2);
    }
    None
}

impl Editor {
    /// The menu to draw, if there is one.
    pub fn menu(&self) -> Option<&Menu> {
        self.menu.as_ref()
    }

    /// What the language servers are busy with, for the status line. Empty when idle.
    pub fn activity(&self) -> &str {
        &self.activity
    }

    pub fn set_activity(&mut self, text: String) {
        self.activity = text;
    }

    /// Lines of the hover popup, if one is open.
    pub fn popup(&self) -> Option<&[String]> {
        self.popup.as_deref()
    }

    /// Tells the core whether a language server serves the file in the active window.
    /// With one, typing a trigger character asks for completions by itself.
    pub fn set_assist(&mut self, on: bool) {
        self.assist = on;
    }

    pub fn show_popup(&mut self, text: &str) {
        let lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
        self.popup = if lines.is_empty() { None } else { Some(lines) };
    }

    /// Takes the answer to a `complete` request.
    pub fn set_completion(&mut self, doc: usize, line: usize, items: Vec<MenuItem>) {
        self.complete_pending = false;
        if self.mode != Mode::Insert || self.wins[self.active].doc != doc || self.text().line_of(self.cursor()) != line {
            return;
        }
        let cur = self.cursor();
        let ls = self.text().line_start(line);
        let mut anchor = cur;
        while anchor > ls && self.text().char_at(anchor - 1).is_some_and(is_word) {
            anchor -= 1;
        }
        self.menu = Some(Menu { items, shown: Vec::new(), sel: None, top: 0, anchor, doc, line });
        self.refilter_menu();
    }

    fn typed_prefix(&self, anchor: usize) -> String {
        self.text().slice(anchor, self.cursor())
    }

    fn refilter_menu(&mut self) {
        let Some(m) = &self.menu else { return };
        if self.cursor() < m.anchor {
            self.menu = None;
            return;
        }
        let prefix = self.typed_prefix(m.anchor);
        let mut scored: Vec<(u32, usize)> = m
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| rank(&prefix, &it.filter).map(|r| (r, i)))
            // a single exact match of what is already typed has nothing left to offer
            .collect();
        scored.sort_by_key(|(r, i)| (*r, *i));
        let only_exact = scored.len() == 1 && m.items[scored[0].1].insert == prefix;
        if scored.is_empty() || only_exact {
            self.menu = None;
            return;
        }
        let m = self.menu.as_mut().unwrap();
        m.shown = scored.into_iter().map(|(_, i)| i).collect();
        m.sel = m.sel.filter(|s| *s < m.shown.len());
        m.top = 0;
    }

    fn menu_move(&mut self, back: bool) {
        let Some(m) = &mut self.menu else { return };
        let n = m.shown.len();
        if n == 0 {
            return;
        }
        let next = match (m.sel, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(s), false) => (s + 1) % n,
            (Some(s), true) => (s + n - 1) % n,
        };
        m.sel = Some(next);
        if next < m.top {
            m.top = next;
        } else if next >= m.top + MENU_ROWS {
            m.top = next + 1 - MENU_ROWS;
        }
    }

    fn menu_accept(&mut self) {
        let Some(m) = self.menu.take() else { return };
        let pick = m.sel.unwrap_or(0);
        let Some(item) = m.shown.get(pick).map(|i| m.items[*i].clone()) else { return };
        let mut cur = self.cursor();
        // where the replaced text starts: the server decides, and it may be before the word
        let mut from = {
            let t = self.text();
            let ls = t.line_start(t.line_of(cur));
            item.start.map(|c| ls + c).filter(|&p| p <= cur).unwrap_or(m.anchor)
        };
        let mut anchor = m.anchor;
        let typed = cur - from;
        let moved = self.menu_extras(item.extra, &mut from, &mut cur, &mut anchor);
        let inserted = if item.snippet {
            self.start_snippet(from, cur, &item.insert)
        } else {
            self.edit(from, cur, &item.insert);
            self.set_cur(from + item.insert.chars().count());
            item.insert.clone()
        };
        if let Some(i) = &mut self.insert {
            i.start = self.wins[self.active].cursor.min(i.start);
        }
        // a repeat with `.` types the finished word, not the key that picked it. For a snippet
        // that is the text with its placeholders filled in. Edits made elsewhere are not typing,
        // so with those the repeat keeps the keys as they were.
        if !self.replaying && !moved && from >= anchor && self.cur_typed.len() >= typed {
            let keep = self.cur_typed.len() - typed;
            self.cur_typed.truncate(keep);
            self.cur_typed.extend(inserted.chars().map(KeyEvent::ch));
        }
        self.snippet_typed_mark();
    }

    /// Applies the edits that come with a menu item, apart from the replacement itself. Edits that
    /// end before `from` go first and move `from`, `cur` and `anchor` by what they add or remove.
    /// Edits that start at or after `cur` go before them. An edit that overlaps the word is
    /// dropped. True when anything was applied.
    fn menu_extras(&mut self, extra: Vec<EditAt>, from: &mut usize, cur: &mut usize, anchor: &mut usize) -> bool {
        if extra.is_empty() || self.doc().readonly {
            return false;
        }
        let mut found: Vec<(usize, usize, String)> = extra.into_iter().filter_map(|e| resolve_edit(self.doc(), e)).collect();
        found.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));
        let (f, c) = (*from, *cur);
        let before = found.iter().filter(|e| e.1 <= f);
        let after = found.iter().filter(|e| e.1 > f && e.0 >= c);
        let (mut applied, mut delta) = (false, 0isize);
        let plan: Vec<&(usize, usize, String)> = after.chain(before).collect();
        for (s, t, text) in plan {
            self.edit(*s, *t, text);
            applied = true;
            if *t <= f {
                delta += text.chars().count() as isize - (*t - *s) as isize;
            }
        }
        let shift = |p: usize| (p as isize + delta).max(0) as usize;
        *from = shift(*from);
        *cur = shift(*cur);
        *anchor = shift(*anchor);
        applied
    }

    /// Keys that mean something while the menu is open. True when the key was used.
    pub(crate) fn menu_key(&mut self, ev: KeyEvent) -> bool {
        match ev.key {
            Key::Esc => {
                self.menu = None;
                true
            }
            Key::Down => {
                self.menu_move(false);
                true
            }
            Key::Up => {
                self.menu_move(true);
                true
            }
            Key::Char('n') if ev.mods.ctrl => {
                self.menu_move(false);
                true
            }
            Key::Char('p') if ev.mods.ctrl => {
                self.menu_move(true);
                true
            }
            Key::Tab | Key::Char('y') if ev.key == Key::Tab || ev.mods.ctrl => {
                self.menu_accept();
                true
            }
            Key::Enter => {
                if self.menu.as_ref().is_some_and(|m| m.sel.is_some()) {
                    self.menu_accept();
                    true
                } else {
                    self.menu = None;
                    false
                }
            }
            _ => false,
        }
    }

    /// Runs after an insert-mode key: keeps the menu in step with the text, and
    /// asks for completions when the key calls for them.
    pub(crate) fn after_insert_key(&mut self, ev: KeyEvent) {
        if self.mode != Mode::Insert {
            self.menu = None;
            self.complete_pending = false;
            return;
        }
        let typed = matches!(ev.key, Key::Char(_)) && !ev.mods.ctrl && !ev.mods.alt;
        if self.menu.is_some() {
            if typed || ev.key == Key::Backspace {
                self.refilter_menu();
            } else {
                self.menu = None;
            }
            return;
        }
        if !self.assist || self.replaying || self.complete_pending {
            return;
        }
        let cur = self.cursor();
        let t = self.text();
        let before = |n: usize| if cur >= n { t.char_at(cur - n) } else { None };
        let ask = match ev.key {
            Key::Char(' ') if ev.mods.ctrl => true,
            Key::Char('n') if ev.mods.ctrl => true,
            Key::Char('.') if typed => true,
            Key::Char(':') if typed => before(2) == Some(':'),
            Key::Char('>') if typed => before(2) == Some('-'),
            Key::Char(c) if typed && is_word(c) => {
                before(3).map_or(true, |p| !is_word(p)) && before(2).is_some_and(is_word)
            }
            _ => false,
        };
        if ask {
            self.complete_pending = true;
            self.effects.push_back(Effect::Ex("complete".to_string()));
        }
    }

    /// Index of the open document with this path.
    pub fn doc_of_path(&self, path: &Path) -> Option<usize> {
        self.docs.iter().position(|d| d.path.as_deref() == Some(path))
    }

    /// The document for `path`, read from disk when it is not open yet. It
    /// stays out of every window.
    pub fn load_doc(&mut self, path: &Path) -> io::Result<usize> {
        if let Some(i) = self.doc_of_path(path) {
            return Ok(i);
        }
        let doc = Document::open(path)?;
        self.docs.push(doc);
        Ok(self.docs.len() - 1)
    }

    /// Applies edits from a server as one undo step. Returns how many were applied.
    pub fn apply_edits(&mut self, doc: usize, mut edits: Vec<EditAt>) -> usize {
        if doc >= self.docs.len() || edits.is_empty() || self.docs[doc].readonly {
            return 0;
        }
        // later edits first, so the earlier positions stay valid
        edits.sort_by(|a, b| (b.start.line, b.start.col).cmp(&(a.start.line, a.start.col)));
        let keep: Vec<(usize, Pos)> =
            self.wins.iter().enumerate().filter(|(_, w)| w.doc == doc).map(|(i, w)| (i, self.docs[doc].text.pos_of(w.cursor))).collect();

        let before = self.docs[doc].text.len_chars();
        let active_cursor = self.wins[self.active].cursor;
        let d = &mut self.docs[doc];
        d.begin_tx(active_cursor.min(before));
        let n = edits.len();
        for e in edits {
            if let Some((s, t, text)) = resolve_edit(d, e) {
                d.replace(s, t, &text);
            }
        }
        let after = d.text.len_chars();
        d.commit_tx(active_cursor.min(after));

        // cursors stay on the same line and column where that still exists
        for (w, pos) in keep {
            let d = &self.docs[doc];
            let line = pos.line.min(d.text.line_count().saturating_sub(1));
            let idx = (d.text.line_start(line) + pos.col).min(d.text.line_end(line));
            self.wins[w].cursor = idx;
        }
        self.cur_changed = true;
        n
    }

    /// Opens the Ex line with some text already in it.
    pub fn prompt_ex(&mut self, initial: &str) {
        self.start_cmdline(crate::editor::CmdlineKind::Ex, initial);
    }
}

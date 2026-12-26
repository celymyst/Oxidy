//! Walking through an inserted snippet.
//!
//! Accepting a snippet item from the completion menu inserts its text and
//! selects the first stop. Typing replaces the selected text, Tab goes to the
//! next stop and Shift-Tab to the one before. A stop that appears more than
//! once is typed into everywhere at once, with the extra cursors of the
//! multi-cursor code. The session ends on Esc, when the final stop is
//! reached, or when the buffer or mode changes.
//!
//! Stops are character ranges. After each key they are moved along with the
//! edits the document recorded, so a line break typed in one placeholder
//! pushes the later ones down.

use crate::doc::Document;
use crate::editor::{Editor, Mode};
use crate::key::{Key, KeyEvent};
use crate::snippet;

#[derive(Clone, Debug)]
pub(crate) struct SnipStop {
    pub index: u32,
    /// The first range is the one the primary cursor works in; the others mirror it.
    pub ranges: Vec<(usize, usize)>,
    pub choices: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct SnipSession {
    pub doc: usize,
    /// The document version the ranges are valid for.
    pub version: u64,
    pub stops: Vec<SnipStop>,
    pub cur: usize,
    /// The text of the active stop is selected, so the next typed character replaces it.
    pub sel: bool,
    /// The extra cursors belong to the session, one in each copy of the active stop.
    pub mirror: bool,
    /// `cur_typed` stops here: keys typed in placeholders are not part of a `.` repeat.
    pub typed_len: usize,
}

fn text_key(ev: KeyEvent) -> bool {
    !ev.mods.ctrl && !ev.mods.alt && !ev.mods.super_key && matches!(ev.key, Key::Char(_))
}

impl Editor {
    /// Ranges of the active stop that are selected, to draw them.
    pub fn snippet_spans(&self, line: usize) -> Vec<(usize, usize)> {
        let Some(s) = &self.snip else { return Vec::new() };
        if !s.sel || self.mode != Mode::Insert || self.w().doc != s.doc {
            return Vec::new();
        }
        let t = self.text();
        if line >= t.line_count() {
            return Vec::new();
        }
        let (ls, le) = (t.line_start(line), t.line_end(line));
        s.stops[s.cur]
            .ranges
            .iter()
            .filter(|&&(a, b)| b > a && a <= le && b > ls)
            .map(|&(a, b)| (a.max(ls) - ls, b.min(le + 1) - ls))
            .collect()
    }

    /// True while a snippet has stops left to visit.
    pub fn snippet_active(&self) -> bool {
        self.snip.is_some()
    }

    fn snippet_var(&self, name: &str) -> Option<String> {
        let d = self.doc();
        let path = d.path.as_deref();
        let t = self.text();
        let line = t.line_of(self.cursor());
        match name {
            "TM_FILENAME" => Some(path.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
            "TM_FILENAME_BASE" => Some(path.and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
            "TM_DIRECTORY" => Some(path.and_then(|p| p.parent()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
            "TM_FILEPATH" => Some(path.map(|p| p.to_string_lossy().to_string()).unwrap_or_default()),
            "TM_LINE_INDEX" => Some(line.to_string()),
            "TM_LINE_NUMBER" => Some((line + 1).to_string()),
            "TM_CURRENT_LINE" => Some(t.line_string(line)),
            "TM_CURRENT_WORD" => {
                let cur = self.cursor();
                let word = |c: char| c.is_alphanumeric() || c == '_';
                let (mut a, mut b) = (cur, cur);
                while a > 0 && t.char_at(a - 1).is_some_and(word) {
                    a -= 1;
                }
                while t.char_at(b).is_some_and(word) {
                    b += 1;
                }
                Some(t.slice(a, b))
            }
            "TM_SELECTED_TEXT" => Some(String::new()),
            "CLIPBOARD" => Some(self.clipboard_text().unwrap_or_default()),
            _ => None,
        }
    }

    /// Replaces `anchor..cur` with the snippet and starts walking through its stops.
    /// Returns the text that went in, without the markers.
    pub(crate) fn start_snippet(&mut self, anchor: usize, cur: usize, src: &str) -> String {
        let t = self.text();
        let line = t.line_of(anchor);
        let ls = t.line_start(line);
        let indent: String = t.slice(ls, anchor).chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let parsed = snippet::parse(src, &indent, &|n| self.snippet_var(n));

        self.snip = None;
        self.edit(anchor, cur, &parsed.text);
        let doc = self.w().doc;
        let stops: Vec<SnipStop> = parsed
            .stops
            .iter()
            .map(|s| SnipStop {
                index: s.index,
                ranges: s.ranges.iter().map(|&(a, b)| (a + anchor, b + anchor)).collect(),
                choices: s.choices.clone(),
            })
            .collect();
        let end = anchor + parsed.text.chars().count();
        if stops.len() == 1 {
            // nothing to walk through: the cursor goes to the final stop
            self.set_cur(stops[0].ranges[0].0);
            return parsed.text;
        }
        self.snip = Some(SnipSession {
            doc,
            version: self.docs[doc].version,
            stops,
            cur: 0,
            sel: false,
            mirror: false,
            typed_len: 0,
        });
        self.set_cur(end);
        self.snip_goto(0);
        parsed.text
    }

    /// Notes how long the typed keys are, once the snippet text is part of them.
    pub(crate) fn snippet_typed_mark(&mut self) {
        let n = self.cur_typed.len();
        if let Some(s) = &mut self.snip {
            s.typed_len = n;
        }
    }

    pub(crate) fn snip_end(&mut self) {
        if let Some(s) = self.snip.take() {
            if s.mirror {
                self.w_mut().extra.clear();
                self.stamp();
            }
        }
    }

    /// Moves every range along with the edits since the last call. False, and the session
    /// ends, when the document replaced its text or forgot the edits.
    fn snip_sync(&mut self) -> bool {
        let Some(s) = &mut self.snip else { return false };
        let Some(d) = self.docs.get(s.doc) else {
            self.snip = None;
            return false;
        };
        if d.version == s.version {
            return true;
        }
        if !shift_stops(s, d) {
            self.snip = None;
            return false;
        }
        true
    }

    /// Makes stop `k` the active one: the cursor goes there with its text selected.
    fn snip_goto(&mut self, k: usize) {
        if !self.snip_sync() {
            return;
        }
        let Some(s) = &mut self.snip else { return };
        s.cur = k;
        let stop = s.stops[k].clone();
        let (a, b) = stop.ranges[0];
        let last = k + 1 == s.stops.len();
        let doc = s.doc;
        let others: Vec<usize> = stop.ranges[1..].iter().map(|r| r.1).collect();
        s.sel = b > a;
        s.mirror = !others.is_empty() && !last;

        self.w_mut().extra.clear();
        self.set_cur(b);
        if last {
            self.snip = None;
            self.stamp();
            return;
        }
        if let Some(s) = &self.snip {
            if s.mirror {
                self.w_mut().extra = others;
            }
        }
        self.stamp();
        self.update_want();
        if let Some(i) = &mut self.insert {
            i.start = i.start.min(a);
        }
        if stop.choices.len() > 1 {
            let items: Vec<crate::assist::MenuItem> = stop
                .choices
                .iter()
                .map(|c| crate::assist::MenuItem {
                    label: c.clone(),
                    detail: String::new(),
                    kind: '.',
                    insert: c.clone(),
                    filter: c.clone(),
                    snippet: false,
                    start: None,
                    extra: Vec::new(),
                })
                .collect();
            let line = self.text().line_of(b);
            let shown = (0..items.len()).collect();
            self.menu = Some(crate::assist::Menu { items, shown, sel: None, top: 0, anchor: a, doc, line });
        }
    }

    /// Deletes the selected text of the active stop, in every copy.
    fn snip_delete_selection(&mut self) {
        if !self.snip_sync() {
            return;
        }
        let Some(s) = &mut self.snip else { return };
        let cur = s.cur;
        let ranges = s.stops[cur].ranges.clone();
        let active_index = s.stops[cur].index;
        // stops that lived inside the deleted text go with it
        s.stops.retain(|stop| {
            stop.index == active_index
                || stop.index == 0
                || !stop.ranges.iter().all(|&(a, b)| ranges.iter().any(|&(x, y)| x <= a && b <= y))
        });
        let active = s.stops.iter().position(|st| st.index == active_index).unwrap_or(0);
        s.cur = active;
        s.sel = false;

        let mut order: Vec<(usize, usize)> = ranges.clone();
        order.sort_by(|x, y| y.0.cmp(&x.0));
        for (a, b) in order {
            if b > a {
                self.edit(a, b, "");
            }
        }
        if !self.snip_sync() {
            return;
        }
        let Some(s) = &self.snip else { return };
        let starts: Vec<usize> = s.stops[active].ranges.iter().map(|r| r.0).collect();
        let mirror = s.mirror;
        self.set_cur(starts[0]);
        if mirror {
            self.w_mut().extra = starts[1..].to_vec();
        }
        self.stamp();
        self.update_want();
        if let Some(i) = &mut self.insert {
            i.start = self.wins[self.active].cursor.min(i.start);
        }
    }

    /// Insert-mode keys while a snippet is being walked through. True when the key was used.
    pub(crate) fn snip_key(&mut self, ev: KeyEvent) -> bool {
        if self.snip.is_none() || self.replaying {
            return false;
        }
        if self.mode != Mode::Insert || self.snip.as_ref().is_some_and(|s| s.doc != self.w().doc) {
            self.snip_end();
            return false;
        }
        let (sel, mirror) = self.snip.as_ref().map(|s| (s.sel, s.mirror)).unwrap_or((false, false));
        let plain = !ev.mods.ctrl && !ev.mods.alt && !ev.mods.super_key;
        match ev.key {
            Key::Tab if plain && self.menu.is_none() => {
                let (cur, n) = self.snip.as_ref().map(|s| (s.cur, s.stops.len())).unwrap_or((0, 0));
                if ev.mods.shift {
                    if cur > 0 {
                        self.snip_goto(cur - 1);
                    }
                } else if cur + 1 < n {
                    self.snip_goto(cur + 1);
                }
                true
            }
            Key::Backspace | Key::Delete if sel => {
                self.snip_delete_selection();
                self.menu = None;
                true
            }
            Key::Enter if sel => {
                self.snip_delete_selection();
                self.menu = None;
                false
            }
            _ if sel && text_key(ev) => {
                self.snip_delete_selection();
                false
            }
            // typing and stepping sideways go on at every copy of the stop
            Key::Left | Key::Right if mirror => false,
            // leaving Insert ends the session in `snip_after_key`; Tab with the menu open picks from it
            Key::Esc | Key::Tab => false,
            _ if text_key(ev) || matches!(ev.key, Key::Backspace | Key::Delete) => false,
            // moving elsewhere or running a command: the text stays as it is
            _ => {
                if sel {
                    if let Some(s) = &mut self.snip {
                        s.sel = false;
                    }
                }
                if mirror {
                    self.w_mut().extra.clear();
                    self.stamp();
                    if let Some(s) = &mut self.snip {
                        s.mirror = false;
                    }
                }
                false
            }
        }
    }

    /// Runs at the end of every key: keeps the ranges where the text moved them.
    pub(crate) fn snip_after_key(&mut self) {
        let Some(s) = &self.snip else { return };
        if self.mode != Mode::Insert || self.w().doc != s.doc || self.docs.get(s.doc).is_none() {
            self.snip_end();
            return;
        }
        if !self.snip_sync() {
            return;
        }
        // typing inside a placeholder is not part of a `.` repeat
        if let Some(s) = &self.snip {
            let n = s.typed_len.min(self.cur_typed.len());
            if !self.replaying && s.typed_len > 0 {
                self.cur_typed.truncate(n);
            }
        }
        // an edit that is not typing at the active stop leaves nothing selected
        if let Some(s) = &mut self.snip {
            if s.sel {
                let (a, b) = s.stops[s.cur].ranges[0];
                let c = self.wins[self.active].cursor;
                if c != b || b <= a {
                    s.sel = false;
                }
            }
        }
    }
}

/// Moves the ranges of the stops along with the edits since `s.version`. The range of the
/// active stop grows when text is typed at its end; the other stops get pushed ahead of
/// text typed in front of them and stay put otherwise.
fn shift_stops(s: &mut SnipSession, d: &Document) -> bool {
    let v = s.version;
    let active_end = s.stops[s.cur].ranges[0].1;
    for (k, stop) in s.stops.iter_mut().enumerate() {
        for r in stop.ranges.iter_mut() {
            let (a, b) = *r;
            let (na, nb) = if k == s.cur {
                (d.map_since_with(v, a, false), d.map_since_with(v, b, true))
            } else {
                (d.map_since_with(v, a, a >= active_end), d.map_since_with(v, b, b >= active_end))
            };
            let (Some(na), Some(nb)) = (na, nb) else { return false };
            *r = (na, nb.max(na));
        }
    }
    s.version = d.version;
    true
}

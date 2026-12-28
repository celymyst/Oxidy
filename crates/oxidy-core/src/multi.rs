//! Several cursors. The window's own cursor is the primary one; the others sit in
//! `Window::extra`. A command runs once per cursor, from the last position to the first,
//! so an edit never moves a cursor that has not been handled yet. The whole command is
//! one undo step.

use std::collections::HashSet;

use crate::cmd::*;
use crate::editor::*;
use crate::key::{Key, KeyEvent};
use crate::register::{Reg, RegKind};

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Editor {
    /// The extra cursors of a window, as character indexes in ascending order.
    pub fn window_extras(&self, win: usize) -> &[usize] {
        &self.wins[win].extra
    }

    /// How many cursors the current window has.
    pub fn cursor_count(&self) -> usize {
        1 + self.w().extra.len()
    }

    /// Back to one cursor.
    pub fn clear_cursors(&mut self) {
        for w in &mut self.wins {
            w.extra.clear();
        }
        self.extra_stamp = None;
    }

    pub(crate) fn stamp(&mut self) {
        self.extra_stamp = if self.w().extra.is_empty() {
            None
        } else {
            Some((self.active, self.w().doc, self.doc().version))
        };
    }

    /// The extra cursors belong to one window and one version of its text. Anything else
    /// that changed the text, or moved to another window, leaves them in the wrong place.
    pub(crate) fn check_extras(&mut self) {
        if self.wins.iter().all(|w| w.extra.is_empty()) {
            return;
        }
        let now = (self.active, self.w().doc, self.doc().version);
        let Some((win, doc, version)) = self.extra_stamp else {
            self.clear_cursors();
            return;
        };
        if self.extra_stamp == Some(now) {
            return;
        }
        if (win, doc) != (now.0, now.1) {
            self.clear_cursors();
            return;
        }
        // the text changed under them (undo, an Ex command, a reload): move them along with it
        let d = self.doc();
        let moved: Option<Vec<usize>> = self.w().extra.iter().map(|&p| d.map_since(version, p)).collect();
        match moved {
            Some(mut v) => {
                v.sort_unstable();
                v.dedup();
                let primary = self.cursor();
                v.retain(|&p| p != primary);
                self.w_mut().extra = v;
                self.stamp();
            }
            None => self.clear_cursors(),
        }
    }

    /// Keeps the extra cursors on real characters, apart from each other and from the primary.
    pub(crate) fn clamp_extras(&mut self) {
        if self.w().extra.is_empty() {
            return;
        }
        let insertish = matches!(self.mode, Mode::Insert | Mode::Replace);
        let primary = self.cursor();
        let t = self.text();
        let len = t.len_chars();
        let mut v: Vec<usize> = self
            .w()
            .extra
            .iter()
            .map(|&p| {
                let p = p.min(len);
                let line = t.line_of(p);
                let ls = t.line_start(line);
                let n = t.line_len(line);
                let max = if insertish { ls + n } else { ls + n.saturating_sub(1) };
                p.min(max)
            })
            .collect();
        v.sort_unstable();
        v.dedup();
        v.retain(|&p| p != primary);
        self.w_mut().extra = v;
    }

    /// Runs `f` with each cursor in turn as the window's cursor.
    pub(crate) fn at_each(&mut self, mut f: impl FnMut(&mut Editor)) {
        let extras = std::mem::take(&mut self.w_mut().extra);
        let mut all: Vec<(usize, bool)> = extras.into_iter().map(|p| (p, false)).collect();
        all.push((self.cursor(), true));
        all.sort_by(|a, b| b.0.cmp(&a.0));

        let primary_want = self.w().want;
        let was_multi = std::mem::replace(&mut self.in_multi, true);
        self.begin_tx();
        // inside a script group `hold` is already set, and must stay set afterwards
        let was_held = std::mem::replace(&mut self.doc_mut().hold, true);

        let mut done: Vec<(usize, bool)> = Vec::with_capacity(all.len());
        let mut want_after = primary_want;
        for (p, is_primary) in all {
            let before = self.text().len_chars();
            self.set_cur(p);
            if is_primary {
                self.w_mut().want = primary_want;
            } else {
                self.update_want();
            }
            f(self);
            let now = self.cursor();
            if is_primary {
                want_after = self.w().want;
            }
            let after = self.text().len_chars();
            if after != before {
                // cursors handled before this one sit after the edit
                let d = after as isize - before as isize;
                for o in done.iter_mut() {
                    let moved = o.0 as isize + d;
                    o.0 = if d < 0 { moved.max(now as isize) } else { moved }.max(0) as usize;
                }
            }
            done.push((now, is_primary));
        }

        self.doc_mut().hold = was_held;
        self.in_multi = was_multi;

        let mut primary = self.cursor();
        let mut extras = Vec::new();
        for (p, is_primary) in done {
            if is_primary {
                primary = p;
            } else {
                extras.push(p);
            }
        }
        self.set_cur(primary);
        self.w_mut().want = want_after;
        self.w_mut().extra = extras;
        if !matches!(self.mode, Mode::Insert | Mode::Replace) {
            let c = self.cursor();
            self.doc_mut().commit_tx(c);
        }
        if let Some(i) = &mut self.insert {
            i.start = primary;
        }
        self.clamp_extras();
        self.stamp();
    }

    /// Drops the cursors that share a line with another one, for commands that act on lines.
    fn one_per_line(&mut self) {
        let t = self.text();
        let mut seen = HashSet::new();
        seen.insert(t.line_of(self.cursor()));
        let keep: Vec<usize> = self.w().extra.iter().copied().filter(|&p| seen.insert(t.line_of(p))).collect();
        self.w_mut().extra = keep;
    }

    /// Runs a Normal-mode command at every cursor.
    pub(crate) fn exec_multi(&mut self, cmd: Cmd) {
        if self.in_multi || self.w().extra.is_empty() || self.mode != Mode::Normal {
            self.exec(cmd);
            return;
        }
        match cmd.kind {
            CmdKind::Move(_) => self.at_each(|e| e.exec(cmd)),
            CmdKind::Op { op: Op::Yank, .. } => self.multi_yank(cmd),
            CmdKind::Op { target, .. } => {
                if matches!(target, Target::Lines | Target::SelectionLines) {
                    self.one_per_line();
                }
                self.at_each(|e| e.exec(cmd));
                self.after_multi_edit();
            }
            CmdKind::Act(a) => match a {
                Action::Insert(at) => {
                    if matches!(at, InsertAt::Below | InsertAt::Above) {
                        self.one_per_line();
                    }
                    self.at_each(|e| e.exec(cmd));
                    self.after_multi_edit();
                }
                Action::Join { .. } => {
                    self.one_per_line();
                    self.at_each(|e| e.exec(cmd));
                }
                Action::Paste { before, cursor_after } => {
                    let n = cmd.count.unwrap_or(1).max(1);
                    match self.multi_pieces(cmd.register) {
                        // one piece per cursor, as yanked
                        Some(pieces) => {
                            let mut i = pieces.len();
                            self.at_each(|e| {
                                i -= 1;
                                e.paste_value(pieces[i].clone(), before, cursor_after, n);
                            });
                        }
                        None => self.at_each(|e| e.exec(cmd)),
                    }
                    self.after_multi_edit();
                }
                Action::Replace(_) | Action::ToggleCase | Action::Increment(_) | Action::Dot | Action::PlayMacro(_) => {
                    self.at_each(|e| e.exec(cmd));
                    self.after_multi_edit();
                }
                Action::Undo
                | Action::Redo
                | Action::UndoTime(_)
                | Action::Scroll(_)
                | Action::SetMark(_)
                | Action::StartSearch { .. }
                | Action::StartEx
                | Action::RecordMacro(_)
                | Action::StopMacro => self.exec(cmd),
                _ => {
                    self.clear_cursors();
                    self.exec(cmd);
                }
            },
        }
    }

    /// Yank at every cursor. Each cursor's text is kept; the register holds them joined by
    /// newlines, and `p` with as many cursors puts each piece back at its own cursor.
    fn multi_yank(&mut self, cmd: Cmd) {
        self.yank_log = Some(Vec::new());
        self.at_each(|e| e.exec(cmd));
        let mut pieces = self.yank_log.take().unwrap_or_default();
        if pieces.is_empty() {
            return;
        }
        // cursors are handled from the last to the first
        pieces.reverse();
        let lines = pieces.iter().all(|p| p.kind == RegKind::Line);
        let text = pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n");
        let joined = Reg::new(text.clone(), if lines { RegKind::Line } else { RegKind::Char });
        self.regs.yank(cmd.register, joined.clone());
        self.clip_push(cmd.register, &joined);
        self.multi_reg = Some(MultiReg { joined: text, pieces });
        let n = self.cursor_count();
        self.set_message(format!("yanked at {n} cursors"));
    }

    /// The pieces of the last multi-cursor yank, when `reg` still holds them and there are as
    /// many cursors as pieces.
    fn multi_pieces(&self, reg: Option<char>) -> Option<Vec<Reg>> {
        let m = self.multi_reg.as_ref()?;
        let r = self.get_register(reg)?;
        (r.text == m.joined && m.pieces.len() == self.cursor_count()).then(|| m.pieces.clone())
    }

    /// A command that opened Insert mode gets no completion menu while there are several cursors.
    fn after_multi_edit(&mut self) {
        if matches!(self.mode, Mode::Insert | Mode::Replace) {
            self.menu = None;
            self.complete_pending = false;
        }
    }

    /// Keys that make or end several cursors. True when the key was used.
    pub(crate) fn multi_key(&mut self, ev: KeyEvent) -> bool {
        match ev.key {
            Key::Esc if !self.w().extra.is_empty() => {
                self.clear_cursors();
                true
            }
            Key::Char('n') if ev.mods.ctrl => {
                self.add_next_match();
                true
            }
            Key::Char('n') if ev.mods.alt => {
                self.select_all_matches();
                true
            }
            Key::Down | Key::Up if ev.mods.ctrl || ev.mods.alt => {
                self.add_cursor_on_line(ev.key == Key::Down);
                true
            }
            _ => false,
        }
    }

    fn add_cursor(&mut self, at: usize) {
        let old = self.cursor();
        let mut v = std::mem::take(&mut self.w_mut().extra);
        v.push(old);
        v.sort_unstable();
        v.dedup();
        v.retain(|&p| p != at);
        self.w_mut().extra = v;
        self.set_cur(at);
        self.update_want();
        self.stamp();
        let n = self.cursor_count();
        self.set_message(format!("{n} cursors"));
    }

    /// Ctrl-n: the next whole-word match of the word under the cursor gets a cursor, at the
    /// same place inside the word. The new cursor becomes the primary one.
    fn add_next_match(&mut self) {
        let t = self.text();
        let n = t.len_chars();
        let chars: Vec<char> = t.slice(0, n).chars().collect();
        let p = self.cursor();
        if p >= n || !is_word(chars[p]) {
            self.error("No word under the cursor");
            return;
        }
        let mut s = p;
        while s > 0 && is_word(chars[s - 1]) {
            s -= 1;
        }
        let mut e = p;
        while e < n && is_word(chars[e]) {
            e += 1;
        }
        let word = &chars[s..e];
        let off = p - s;
        let taken: HashSet<usize> = self.w().extra.iter().copied().chain(std::iter::once(p)).collect();

        let mut i = e % n;
        for _ in 0..n {
            let end = i + word.len();
            if end <= n
                && chars[i..end] == *word
                && (i == 0 || !is_word(chars[i - 1]))
                && (end == n || !is_word(chars[end]))
                && !taken.contains(&(i + off))
            {
                self.add_cursor(i + off);
                return;
            }
            i = (i + 1) % n;
        }
        self.error("No more matches");
    }

    /// Alt-n: every whole-word match of the word under the cursor gets a cursor, at the same
    /// place inside the word. The cursor stays where it is.
    pub(crate) fn select_all_matches(&mut self) {
        let t = self.text();
        let n = t.len_chars();
        let chars: Vec<char> = t.slice(0, n).chars().collect();
        let p = self.cursor();
        if p >= n || !is_word(chars[p]) {
            self.error("No word under the cursor");
            return;
        }
        let mut s = p;
        while s > 0 && is_word(chars[s - 1]) {
            s -= 1;
        }
        let mut e = p;
        while e < n && is_word(chars[e]) {
            e += 1;
        }
        let (word, off) = (&chars[s..e], p - s);
        let mut at = Vec::new();
        let mut i = 0;
        while i + word.len() <= n {
            let end = i + word.len();
            if chars[i..end] == *word && (i == 0 || !is_word(chars[i - 1])) && (end == n || !is_word(chars[end])) {
                at.push(i + off);
                i = end;
            } else {
                i += 1;
            }
        }
        self.set_cursors(at, p);
    }

    /// `:cursors pattern`: a cursor at the start of every match. The one nearest after the
    /// cursor (or the last one) is the main cursor.
    pub(crate) fn ex_cursors(&mut self, pat: &str) {
        if pat.trim().is_empty() {
            return self.select_all_matches();
        }
        if let Err(e) = self.search.set(pat, true, self.opts.ignorecase, self.opts.smartcase) {
            return self.error(e);
        }
        let t = self.text();
        let mut at = Vec::new();
        for line in 0..t.line_count() {
            let ls = t.line_start(line);
            for (s, e) in self.search.matches_in_line(t, line) {
                if e > s {
                    at.push(ls + s);
                }
            }
        }
        let here = self.cursor();
        self.set_cursors(at, here);
    }

    /// Puts a cursor on each of `at`. The main cursor is `keep` when it is one of them,
    /// otherwise the first after it.
    fn set_cursors(&mut self, mut at: Vec<usize>, keep: usize) {
        at.sort_unstable();
        at.dedup();
        if at.is_empty() {
            return self.error("No match");
        }
        if at.len() == 1 {
            self.set_cur(at[0]);
            self.update_want();
            return self.set_message("only one match");
        }
        let main = if at.contains(&keep) { keep } else { at.iter().copied().find(|&p| p >= keep).unwrap_or(at[at.len() - 1]) };
        at.retain(|&p| p != main);
        self.set_cur(main);
        self.update_want();
        self.w_mut().extra = at;
        self.stamp();
        let n = self.cursor_count();
        self.set_message(format!("{n} cursors"));
    }

    /// Ctrl-Down and Ctrl-Up: a cursor on the next or previous line, in the same column.
    fn add_cursor_on_line(&mut self, down: bool) {
        let t = self.text();
        let line = t.line_of(self.cursor());
        let target = if down { line + 1 } else { line.wrapping_sub(1) };
        if target >= t.line_count() {
            return;
        }
        let want = self.w().want.min(t.line_len(target).saturating_sub(1));
        let at = t.line_start(target) + want;
        self.add_cursor(at);
    }

    /// Insert mode with several cursors: what is typed goes in at every one.
    /// True when the key was handled here.
    pub(crate) fn multi_insert_key(&mut self, ev: KeyEvent) -> bool {
        if self.in_multi || self.w().extra.is_empty() {
            return false;
        }
        self.menu = None;
        match ev.key {
            Key::Esc => return self.multi_leave_insert(),
            Key::Char('c' | '[') if ev.mods.ctrl => return self.multi_leave_insert(),
            // one command from Insert mode is for the primary cursor only
            Key::Char('o') if ev.mods.ctrl => {
                self.clear_cursors();
                return false;
            }
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End => {
                let m = match ev.key {
                    Key::Left => Motion::Left,
                    Key::Right => Motion::Right,
                    Key::Up => Motion::Up,
                    Key::Down => Motion::Down,
                    Key::Home => Motion::LineStart,
                    _ => Motion::LineEnd,
                };
                self.break_undo();
                self.at_each(|e| e.insert_move(m));
                return true;
            }
            _ => {}
        }
        let typed = self.cur_typed.len();
        let pending = self.insert_reg_pending;
        self.at_each(|e| {
            e.insert_reg_pending = pending;
            e.insert_key_inner(ev);
        });
        // the dot register keeps one copy of the key, not one per cursor
        if !self.replaying {
            self.cur_typed.truncate(typed + 1);
        }
        true
    }

    /// Esc in Insert mode: the primary cursor leaves as usual and the others step left with it.
    fn multi_leave_insert(&mut self) -> bool {
        let extras = std::mem::take(&mut self.w_mut().extra);
        self.finish_insert();
        let t = self.text();
        let n = t.len_chars();
        let stepped: Vec<usize> = extras
            .into_iter()
            .map(|p| {
                let p = p.min(n);
                if p > t.line_start(t.line_of(p)) { p - 1 } else { p }
            })
            .collect();
        self.w_mut().extra = stepped;
        self.clamp_extras();
        self.stamp();
        true
    }
}

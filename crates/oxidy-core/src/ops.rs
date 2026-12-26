//! Command execution: motions, operators and actions.

use crate::cmd::*;
use crate::editor::*;
use crate::motion::{self, Class, MKind, MotionOut, Want, class};
use crate::register::{Reg, RegKind};
use crate::text::{Pos, Text};
use crate::textobj::{self, Region};

fn block_cols(t: &Text, line: usize, left: usize, right: usize, eol: bool) -> (usize, usize) {
    let len = t.line_len(line);
    let a = left.min(len);
    let b = if eol { len } else { (right + 1).min(len) };
    (a, b.max(a))
}

fn toggle_case(c: char) -> String {
    if c.is_uppercase() {
        c.to_lowercase().collect()
    } else if c.is_lowercase() {
        c.to_uppercase().collect()
    } else {
        c.to_string()
    }
}

/// An operator that waits for the pattern typed after `d/`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SearchOp {
    pub op: Op,
    pub count: Option<usize>,
    pub reg: Option<char>,
    pub fwd: bool,
}

impl Editor {
    pub fn exec(&mut self, cmd: Cmd) {
        let repeatable = match cmd.kind {
            CmdKind::Move(_) => false,
            CmdKind::Op { op, .. } => op != Op::Yank,
            CmdKind::Act(a) => matches!(
                a,
                Action::Insert(_)
                    | Action::BlockInsert { .. }
                    | Action::Replace(_)
                    | Action::ReplaceMode
                    | Action::Paste { .. }
                    | Action::Join { .. }
                    | Action::ToggleCase
                    | Action::Increment(_)
            ),
        };
        if repeatable && !self.replaying {
            self.cur_cmd = Some(cmd);
        }
        match cmd.kind {
            CmdKind::Move(m) => self.do_move(m, cmd.count),
            CmdKind::Op { op, target } => {
                self.begin_tx();
                self.do_op(op, target, cmd.count, cmd.register);
                self.finish_tx();
            }
            CmdKind::Act(a) => {
                let tx = !matches!(a, Action::Undo | Action::Redo | Action::UndoTime(_) | Action::Dot);
                if tx {
                    self.begin_tx();
                }
                self.do_act(a, cmd.count, cmd.register);
                if tx {
                    self.finish_tx();
                }
            }
        }
    }

    /// Scrolls the view by `delta` lines, the way a mouse wheel does. A
    /// positive delta moves the text up. The cursor stays inside the
    /// scrolloff margin.
    pub fn scroll_lines(&mut self, delta: isize) {
        let n = delta.unsigned_abs();
        if n == 0 {
            return;
        }
        let s = if delta > 0 { Scroll::LineDown } else { Scroll::LineUp };
        self.act_scroll(s, Some(n));
        self.clamp_cursor();
    }

    fn do_move(&mut self, m: Motion, count: Option<usize>) {
        let from = self.cursor();
        let Some(out) = self.eval_motion(m, count, false) else {
            self.failed = true;
            return;
        };
        if matches!(
            m,
            Motion::FileStart
                | Motion::FileEnd
                | Motion::SearchNext { .. }
                | Motion::Star { .. }
                | Motion::MatchPair
                | Motion::ParaFwd
                | Motion::ParaBack
                | Motion::ScreenTop
                | Motion::ScreenMiddle
                | Motion::ScreenBottom
        ) {
            self.set_mark('\'', from);
        }
        self.set_cur(out.idx);
        match out.want {
            Want::Col => {
                self.update_want();
                self.visual_eol = false;
            }
            Want::End => {
                self.w_mut().want = usize::MAX;
                self.visual_eol = self.visual_kind().is_some();
            }
            Want::Keep => {}
        }
    }

    // ----- regions -----

    pub(crate) fn visual_region(&self, lines_only: bool) -> Option<Region> {
        let kind = self.visual_kind()?;
        let t = self.text();
        let a = self.visual_anchor;
        let h = self.cursor();
        let (lo, hi) = (a.min(h), a.max(h));
        Some(match (kind, lines_only) {
            (VKind::Line, _) | (_, true) => Region::Lines { first: t.line_of(lo), last: t.line_of(hi) },
            (VKind::Char, false) => {
                let mut end = (hi + 1).min(t.len_chars());
                if self.visual_eol && h >= a {
                    end = (t.line_end(t.line_of(hi)) + 1).min(t.len_chars());
                }
                Region::Chars { start: lo, end }
            }
            (VKind::Block, false) => {
                let pa = t.pos_of(a);
                let ph = t.pos_of(h);
                Region::Block {
                    first: pa.line.min(ph.line),
                    last: pa.line.max(ph.line),
                    left: pa.col.min(ph.col),
                    right: pa.col.max(ph.col),
                    eol: self.visual_eol,
                }
            }
        })
    }

    pub(crate) fn end_visual(&mut self) {
        if let Mode::Visual(k) = self.mode {
            let (a, h) = (self.visual_anchor, self.cursor());
            self.last_visual = Some((a, h, k, self.visual_eol));
            self.set_mark('<', a.min(h));
            self.set_mark('>', a.max(h));
            self.mode = Mode::Normal;
            self.visual_eol = false;
        }
    }

    fn shape_of(&self, r: &Region, kind: VKind) -> Shape {
        let t = self.text();
        match *r {
            Region::Chars { start, end } => {
                let a = t.pos_of(start);
                let b = t.pos_of(end.saturating_sub(1).max(start));
                let cols = if a.line == b.line { (b.col + 1).saturating_sub(a.col).max(1) } else { b.col + 1 };
                Shape { kind, lines: b.line - a.line, cols }
            }
            Region::Lines { first, last } => Shape { kind, lines: last - first, cols: 0 },
            Region::Block { first, last, left, right, .. } => Shape { kind, lines: last - first, cols: right - left + 1 },
        }
    }

    fn restore_shape(&mut self, s: Shape) {
        let p = self.cursor_pos();
        let t = self.text();
        let head = match s.kind {
            VKind::Line => t.idx_of(Pos::new(p.line + s.lines, p.col)),
            VKind::Char => {
                if s.lines == 0 {
                    self.cursor() + s.cols.saturating_sub(1)
                } else {
                    t.idx_of(Pos::new(p.line + s.lines, s.cols.saturating_sub(1)))
                }
            }
            VKind::Block => t.idx_of(Pos::new(p.line + s.lines, p.col + s.cols.saturating_sub(1))),
        };
        self.visual_anchor = self.cursor();
        self.set_cur(head);
        self.mode = Mode::Visual(s.kind);
        self.visual_eol = false;
    }

    /// Waits for the pattern of `d/pattern`.
    fn start_search_op(&mut self, op: Op, count: Option<usize>, reg: Option<char>, fwd: bool) {
        if self.replaying {
            // `.` uses the pattern the first run typed
            if let Some(pat) = self.dot_search.clone() {
                let p = SearchOp { op, count, reg, fwd };
                self.finish_search_op(p, &pat);
                return;
            }
        }
        self.search_op = Some(SearchOp { op, count, reg, fwd });
        let kind = if fwd { CmdlineKind::SearchFwd } else { CmdlineKind::SearchBack };
        self.start_cmdline(kind, "");
    }

    /// Runs the operator from the cursor to where `pat` is found.
    pub(crate) fn finish_search_op(&mut self, p: SearchOp, pat: &str) {
        let pat = if pat.is_empty() { self.search.pattern.clone() } else { pat.to_string() };
        if pat.is_empty() {
            self.error("E35: No previous regular expression");
            self.failed = true;
            return;
        }
        if let Err(e) = self.search.set(&pat, p.fwd, self.opts.ignorecase, self.opts.smartcase) {
            self.error(e);
            self.failed = true;
            return;
        }
        let from = self.cursor();
        let Some(idx) = self.search_step(from, p.fwd, p.count.unwrap_or(1).max(1)) else {
            self.error(format!("E486: Pattern not found: {pat}"));
            self.failed = true;
            return;
        };
        self.dot_search = Some(pat);
        self.set_mark('\'', from);
        let out = MotionOut { idx, kind: MKind::Exclusive, want: Want::Col };
        let Some(region) = self.region_from_out(from, out) else { return };
        self.apply_op(p.op, region, p.reg, 1);
    }

    fn motion_region(&mut self, op: Op, m: Motion, count: Option<usize>) -> Option<Region> {
        let start = self.cursor();
        let mut out = match self.eval_motion(m, count, true) {
            Some(o) => o,
            None => {
                // `s` and `C` still work on an empty line
                if op == Op::Change && matches!(m, Motion::Right | Motion::LineEnd) {
                    return Some(Region::Chars { start, end: start });
                }
                return None;
            }
        };
        if op == Op::Change {
            if let Motion::WordFwd(big) = m {
                let t = self.text();
                if t.char_at(start).is_some_and(|c| class(c, big) != Class::Blank) {
                    let n = count.unwrap_or(1).max(1);
                    let mut i = start;
                    for k in 0..n {
                        if k == 0 {
                            let c = class(t.char_at(i).unwrap(), big);
                            while t.char_at(i + 1).is_some_and(|ch| class(ch, big) == c) {
                                i += 1;
                            }
                        } else {
                            i = motion::word_end(t, i, big);
                        }
                    }
                    out = MotionOut { idx: i, kind: MKind::Inclusive, want: Want::Col };
                }
            }
        }
        self.region_from_out(start, out)
    }

    /// The text between `start` and where a motion landed.
    fn region_from_out(&self, start: usize, out: MotionOut) -> Option<Region> {
        let t = self.text();
        let (a, b) = if out.idx >= start { (start, out.idx) } else { (out.idx, start) };
        Some(match out.kind {
            MKind::Linewise => Region::Lines { first: t.line_of(a), last: t.line_of(b) },
            MKind::Inclusive => {
                let end = match t.char_at(b) {
                    Some(c) if c != '\n' => b + 1,
                    _ => b,
                };
                Region::Chars { start: a, end }
            }
            MKind::Exclusive => {
                let mut end = b;
                if a != b && t.pos_of(b).col == 0 && t.line_of(b) > t.line_of(a) {
                    end = b - 1;
                    let sl = t.line_of(a);
                    if t.pos_of(a).col <= t.indent_of(sl).chars().count() {
                        return Some(Region::Lines { first: sl, last: t.line_of(end) });
                    }
                }
                Region::Chars { start: a, end }
            }
        })
    }

    fn region_reg(&self, r: &Region) -> Reg {
        let t = self.text();
        match *r {
            Region::Chars { start, end } => Reg::new(t.slice(start, end), RegKind::Char),
            Region::Lines { first, last } => Reg::new(t.slice(t.line_start(first), t.line_end(last)), RegKind::Line),
            Region::Block { first, last, left, right, eol } => {
                let rows: Vec<String> = (first..=last)
                    .map(|l| {
                        let (a, b) = block_cols(t, l, left, right, eol);
                        let ls = t.line_start(l);
                        t.slice(ls + a, ls + b)
                    })
                    .collect();
                Reg::new(rows.join("\n"), RegKind::Block)
            }
        }
    }

    // ----- operators -----

    fn do_op(&mut self, op: Op, target: Target, count: Option<usize>, reg: Option<char>) {
        let n = count.unwrap_or(1).max(1);
        let mut amount = 1;
        let region = match target {
            Target::Selection | Target::SelectionLines => {
                let lines_only = target == Target::SelectionLines;
                let Some(r) = self.visual_region(lines_only) else { return };
                let kind = if lines_only { VKind::Line } else { self.visual_kind().unwrap_or(VKind::Char) };
                self.cur_shape = Some(self.shape_of(&r, kind));
                self.end_visual();
                amount = n;
                r
            }
            Target::Lines => {
                let t = self.text();
                let l = t.line_of(self.cursor());
                Region::Lines { first: l, last: (l + n - 1).min(t.line_count() - 1) }
            }
            Target::Object { obj, inner } => match textobj::select(self.text(), self.cursor(), obj, inner, n) {
                Some(r) => r,
                None => {
                    self.failed = true;
                    return;
                }
            },
            Target::Search { fwd } => {
                self.start_search_op(op, count, reg, fwd);
                return;
            }
            Target::Motion(m) => match self.motion_region(op, m, count) {
                Some(r) => r,
                None => {
                    self.failed = true;
                    return;
                }
            },
        };
        self.apply_op(op, region, reg, amount);
    }

    pub(crate) fn apply_op(&mut self, op: Op, region: Region, reg: Option<char>, amount: usize) {
        match op {
            Op::Yank => self.op_yank(region, reg),
            Op::Delete => self.op_delete(region, reg),
            Op::Change => self.op_change(region, reg),
            Op::Indent | Op::Dedent => self.op_shift(region, op == Op::Indent, amount),
            Op::Lower | Op::Upper | Op::Toggle => {
                self.map_region(region, &|s: &str| match op {
                    Op::Lower => s.to_lowercase(),
                    Op::Upper => s.to_uppercase(),
                    _ => s.chars().map(toggle_case).collect(),
                });
                self.place_after_map(region);
            }
        }
    }

    fn place_after_map(&mut self, region: Region) {
        let t = self.text();
        let idx = match region {
            Region::Chars { start, .. } => start,
            Region::Lines { first, .. } => {
                let col = t.pos_of(self.cursor()).col;
                t.idx_of(Pos::new(first, col))
            }
            Region::Block { first, left, .. } => t.idx_of(Pos::new(first, left)),
        };
        self.set_cur(idx);
    }

    fn map_region(&mut self, region: Region, f: &dyn Fn(&str) -> String) {
        match region {
            Region::Chars { start, end } => {
                let s = self.text().slice(start, end);
                let n = f(&s);
                if n != s {
                    self.edit(start, end, &n);
                }
            }
            Region::Lines { first, last } => {
                for l in (first..=last).rev() {
                    let t = self.text();
                    let (ls, len) = (t.line_start(l), t.line_len(l));
                    let s = t.line_string(l);
                    let n = f(&s);
                    if n != s {
                        self.edit(ls, ls + len, &n);
                    }
                }
            }
            Region::Block { first, last, left, right, eol } => {
                for l in (first..=last).rev() {
                    let t = self.text();
                    let (a, b) = block_cols(t, l, left, right, eol);
                    if a < b {
                        let ls = t.line_start(l);
                        let s = t.slice(ls + a, ls + b);
                        let n = f(&s);
                        if n != s {
                            self.edit(ls + a, ls + b, &n);
                        }
                    }
                }
            }
        }
    }

    fn op_yank(&mut self, region: Region, reg: Option<char>) {
        let r = self.region_reg(&region);
        if let Some(log) = &mut self.yank_log {
            // a yank at several cursors: the caller joins the pieces and sets the register once
            log.push(r);
        } else {
            self.regs.yank(reg, r.clone());
            self.clip_push(reg, &r);
        }
        let t = self.text();
        match region {
            Region::Chars { start, .. } => self.set_cur(start),
            Region::Lines { first, last } => {
                let p = t.pos_of(self.cursor());
                if first < p.line {
                    let idx = t.idx_of(Pos::new(first, p.col));
                    self.set_cur(idx);
                }
                if last - first + 1 > 2 {
                    self.set_message(format!("{} lines yanked", last - first + 1));
                }
            }
            Region::Block { first, left, .. } => {
                let idx = t.idx_of(Pos::new(first, left));
                self.set_cur(idx);
            }
        }
    }

    fn op_delete(&mut self, region: Region, reg: Option<char>) {
        let r = self.region_reg(&region);
        self.regs.delete(reg, r.clone());
        self.clip_push(reg, &r);
        match region {
            Region::Chars { start, end } => {
                self.edit(start, end, "");
                self.set_cur(start);
            }
            Region::Lines { first, last } => {
                let t = self.text();
                let count = t.line_count();
                let (a, b, target) = if last + 1 < count {
                    (t.line_start(first), t.line_start(last + 1), first)
                } else if first > 0 {
                    (t.line_end(first - 1), t.line_end(last), first - 1)
                } else {
                    (0, t.len_chars(), 0)
                };
                self.edit(a, b, "");
                let t = self.text();
                let ln = target.min(t.line_count() - 1);
                let idx = t.first_non_blank(ln);
                self.set_cur(idx);
                if last - first + 1 > 2 {
                    self.set_message(format!("{} fewer lines", last - first + 1));
                }
            }
            Region::Block { first, last, left, right, eol } => {
                for l in (first..=last).rev() {
                    let t = self.text();
                    let (a, b) = block_cols(t, l, left, right, eol);
                    if a < b {
                        let ls = t.line_start(l);
                        self.edit(ls + a, ls + b, "");
                    }
                }
                let idx = self.text().idx_of(Pos::new(first, left));
                self.set_cur(idx);
            }
        }
    }

    fn op_change(&mut self, region: Region, reg: Option<char>) {
        match region {
            Region::Chars { start, end } => {
                let r = self.region_reg(&region);
                self.regs.delete(reg, r.clone());
                self.clip_push(reg, &r);
                self.edit(start, end, "");
                self.set_cur(start);
                self.enter_insert(1, false);
            }
            Region::Lines { first, last } => {
                let r = self.region_reg(&region);
                self.regs.delete(reg, r.clone());
                self.clip_push(reg, &r);
                let t = self.text();
                let indent = if self.opts.autoindent { t.indent_of(first) } else { String::new() };
                let (a, b) = (t.line_start(first), t.line_end(last));
                self.edit(a, b, &indent);
                self.set_cur(a + indent.chars().count());
                self.enter_insert(1, false);
            }
            Region::Block { first, last, left, .. } => {
                self.op_delete(region, reg);
                let t = self.text();
                let col = left.min(t.line_len(first));
                let idx = t.line_start(first) + col;
                self.set_cur(idx);
                self.enter_insert(1, false);
                if let Some(i) = &mut self.insert {
                    i.block = Some(BlockIns { first, last, col, append: false, eol: false });
                }
            }
        }
    }

    pub(crate) fn shift_line(&mut self, line: usize, indent: bool, amount: usize) {
        let t = self.text();
        let ls = t.line_start(line);
        let len = t.line_len(line);
        if indent {
            if len == 0 {
                return;
            }
            let unit = self.indent_unit();
            self.edit(ls, ls, &unit.repeat(amount));
        } else {
            let target = self.opts.shift_width * amount;
            let tw = self.opts.tab_width;
            let (mut width, mut n) = (0, 0);
            for c in t.chars_at(ls).take(len) {
                if width >= target {
                    break;
                }
                match c {
                    ' ' => {
                        width += 1;
                        n += 1;
                    }
                    '\t' => {
                        width += tw - width % tw;
                        n += 1;
                    }
                    _ => break,
                }
            }
            if n > 0 {
                self.edit(ls, ls + n, "");
            }
        }
    }

    fn op_shift(&mut self, region: Region, indent: bool, amount: usize) {
        let (first, last) = match region {
            Region::Lines { first, last } | Region::Block { first, last, .. } => (first, last),
            Region::Chars { start, end } => {
                let t = self.text();
                (t.line_of(start), t.line_of(end.saturating_sub(1).max(start)))
            }
        };
        for l in first..=last {
            self.shift_line(l, indent, amount);
        }
        let idx = self.text().first_non_blank(first);
        self.set_cur(idx);
        if last - first + 1 > 2 {
            let ch = if indent { '>' } else { '<' };
            self.set_message(format!("{} lines {}ed {} time{}", last - first + 1, ch, amount, if amount == 1 { "" } else { "s" }));
        }
    }

    // ----- actions -----

    fn do_act(&mut self, a: Action, count: Option<usize>, reg: Option<char>) {
        let n = count.unwrap_or(1).max(1);
        match a {
            Action::Insert(at) => self.act_insert(at, n),
            Action::BlockInsert { append } => self.act_block_insert(append),
            Action::Replace(c) => self.act_replace(c, n),
            Action::ReplaceMode => self.enter_insert(n, true),
            Action::Undo => {
                for _ in 0..n {
                    match self.doc_mut().undo() {
                        Some(c) => self.set_cur(c),
                        None => {
                            self.set_message("Already at oldest change");
                            break;
                        }
                    }
                }
                self.update_want();
            }
            Action::Redo => {
                for _ in 0..n {
                    match self.doc_mut().redo() {
                        Some(c) => self.set_cur(c),
                        None => {
                            self.set_message("Already at newest change");
                            break;
                        }
                    }
                }
                self.update_want();
            }
            Action::UndoTime(d) => {
                let d = d * n as isize;
                let seq = (self.doc().undo_seq() as isize + d).clamp(0, self.doc().undo_seq_max() as isize);
                if let Some(c) = self.doc_mut().goto_seq(seq as usize) {
                    self.set_cur(c);
                }
            }
            Action::HostEx(line) => self.effects.push_back(crate::editor::Effect::Ex(line.to_string())),
            Action::Dot => self.act_dot(count),
            Action::Paste { before, cursor_after } => self.act_paste(before, cursor_after, n, reg),
            Action::Join { spaces } => self.act_join(n, spaces),
            Action::ToggleCase => {
                let t = self.text();
                let p = t.pos_of(self.cursor());
                let len = t.line_len(p.line);
                if len == 0 {
                    return;
                }
                let end = (p.col + n).min(len);
                let ls = t.line_start(p.line);
                self.map_region(Region::Chars { start: ls + p.col, end: ls + end }, &|s: &str| {
                    s.chars().map(toggle_case).collect()
                });
                self.set_cur(ls + end);
                self.update_want();
            }
            Action::Increment(d) => self.act_increment(d),
            Action::Visual(kind) => match self.mode {
                Mode::Visual(k) if k == kind => self.end_visual(),
                Mode::Visual(_) => self.mode = Mode::Visual(kind),
                _ => {
                    self.visual_anchor = self.cursor();
                    self.visual_eol = false;
                    self.mode = Mode::Visual(kind);
                }
            },
            Action::VisualSwap => {
                let (a, h) = (self.visual_anchor, self.cursor());
                self.visual_anchor = h;
                self.set_cur(a);
                self.update_want();
            }
            Action::VisualSwapCorner => {
                if matches!(self.mode, Mode::Visual(VKind::Block)) {
                    let t = self.text();
                    let pa = t.pos_of(self.visual_anchor);
                    let ph = t.pos_of(self.cursor());
                    let new_anchor = t.idx_of(Pos::new(pa.line, ph.col));
                    let new_head = t.idx_of(Pos::new(ph.line, pa.col));
                    self.visual_anchor = new_anchor;
                    self.set_cur(new_head);
                } else {
                    let (a, h) = (self.visual_anchor, self.cursor());
                    self.visual_anchor = h;
                    self.set_cur(a);
                }
                self.update_want();
            }
            Action::ExitVisual => self.end_visual(),
            Action::Reselect => {
                if let Some((a, h, k, eol)) = self.last_visual {
                    self.visual_anchor = a;
                    self.set_cur(h);
                    self.mode = Mode::Visual(k);
                    self.visual_eol = eol;
                }
            }
            Action::SelectObject { obj, inner } => match textobj::select(self.text(), self.cursor(), obj, inner, n) {
                Some(Region::Chars { start, end }) if end > start => {
                    self.visual_anchor = start;
                    self.set_cur(end - 1);
                    if matches!(self.mode, Mode::Visual(VKind::Line)) {
                        self.mode = Mode::Visual(VKind::Char);
                    }
                }
                Some(Region::Lines { first, last }) => {
                    let t = self.text();
                    let (a, h) = (t.line_start(first), t.line_start(last));
                    self.visual_anchor = a;
                    self.set_cur(h);
                    self.mode = Mode::Visual(VKind::Line);
                }
                _ => self.failed = true,
            },
            Action::SetMark(c) => {
                let cur = self.cursor();
                self.set_mark(c, cur);
            }
            Action::RecordMacro(c) => self.macro_rec = Some((c, Vec::new())),
            Action::StopMacro => {
                if let Some((c, mut buf)) = self.macro_rec.take() {
                    buf.pop();
                    self.macros.insert(c, buf);
                }
            }
            Action::PlayMacro(c) => {
                let name = if c == '@' { self.last_macro } else { Some(c) };
                let Some(name) = name else { return };
                let Some(keys) = self.macros.get(&name).cloned() else { return };
                self.last_macro = Some(name);
                if self.playing > 50 {
                    return;
                }
                self.playing += 1;
                self.failed = false;
                'outer: for _ in 0..n {
                    for k in &keys {
                        self.feed_key(*k);
                        if self.failed {
                            break 'outer;
                        }
                    }
                }
                self.playing -= 1;
            }
            Action::StartSearch { fwd } => {
                let kind = if fwd { CmdlineKind::SearchFwd } else { CmdlineKind::SearchBack };
                self.start_cmdline(kind, "");
            }
            Action::StartEx => {
                let init = if self.visual_kind().is_some() {
                    self.end_visual();
                    "'<,'>".to_string()
                } else if let Some(c) = count {
                    if c > 1 { format!(".,.+{}", c - 1) } else { ".".to_string() }
                } else {
                    String::new()
                };
                self.start_cmdline(CmdlineKind::Ex, &init);
            }
            Action::Scroll(s) => self.act_scroll(s, count),
            Action::WriteQuit => self.run_ex("wq"),
            Action::QuitForce => self.run_ex("q!"),
        }
    }

    fn act_insert(&mut self, at: InsertAt, n: usize) {
        let t = self.text();
        let cur = self.cursor();
        let line = t.line_of(cur);
        let ls = t.line_start(line);
        let le = t.line_end(line);
        let mut opened = None;
        match at {
            InsertAt::Cursor => {}
            InsertAt::After => {
                if le > ls {
                    self.set_cur(cur + 1);
                }
            }
            InsertAt::LineStart => {
                let k = t.indent_of(line).chars().count();
                self.set_cur(ls + k);
            }
            InsertAt::LineEnd => self.set_cur(le),
            InsertAt::FirstCol => self.set_cur(ls),
            InsertAt::LastInsert => {
                if let Some(idx) = self.get_mark('^') {
                    self.set_cur(idx);
                }
            }
            InsertAt::Below | InsertAt::Above => {
                let mut indent = if self.opts.autoindent { t.indent_of(line) } else { String::new() };
                if at == InsertAt::Below && self.opts.smart_indent {
                    let text = t.line_string(line);
                    if text.trim_end().ends_with(['{', '(', '[']) {
                        indent.push_str(&self.indent_unit());
                    }
                }
                let k = indent.chars().count();
                if at == InsertAt::Below {
                    self.edit(le, le, &format!("\n{indent}"));
                    self.set_cur(le + 1 + k);
                } else {
                    self.edit(ls, ls, &format!("{indent}\n"));
                    self.set_cur(ls + k);
                }
                opened = Some(indent);
            }
        }
        // Vim records the undo cursor at the first change, after `A`, `a` or `I` moved it.
        if opened.is_none() {
            self.retarget_tx();
        }
        self.enter_insert(n, false);
        if let Some(i) = &mut self.insert {
            i.opened = opened;
        }
    }

    fn act_block_insert(&mut self, append: bool) {
        let Some(Region::Block { first, last, left, right, eol }) = self.visual_region(false) else { return };
        self.end_visual();
        let t = self.text();
        let col = if append {
            if eol { t.line_len(first) } else { right + 1 }
        } else {
            left
        };
        let len = t.line_len(first);
        let ls = t.line_start(first);
        if len < col {
            self.edit(ls + len, ls + len, &" ".repeat(col - len));
        }
        self.set_cur(ls + col);
        self.enter_insert(1, false);
        if let Some(i) = &mut self.insert {
            i.block = Some(BlockIns { first, last, col, append, eol });
        }
    }

    fn act_replace(&mut self, c: char, n: usize) {
        if self.visual_kind().is_some() {
            let Some(region) = self.visual_region(false) else { return };
            self.end_visual();
            self.map_region(region, &|s: &str| s.chars().map(|x| if x == '\n' { x } else { c }).collect());
            self.place_after_map(region);
            return;
        }
        let t = self.text();
        let p = t.pos_of(self.cursor());
        let cur = self.cursor();
        if p.col + n > t.line_len(p.line) {
            self.failed = true;
            return;
        }
        if c == '\n' {
            let indent = if self.opts.autoindent { t.indent_of(p.line) } else { String::new() };
            self.edit(cur, cur + n, &format!("\n{indent}"));
            self.set_cur(cur + 1 + indent.chars().count());
        } else {
            self.edit(cur, cur + n, &c.to_string().repeat(n));
            self.set_cur(cur + n - 1);
        }
        self.update_want();
    }

    fn act_dot(&mut self, count: Option<usize>) {
        let Some(d) = self.dot.clone() else { return };
        let mut cmd = d.cmd;
        if let (Some(c), None) = (count, d.shape) {
            cmd.count = Some(c);
        }
        self.replaying = true;
        if let Some(s) = d.shape {
            self.restore_shape(s);
        }
        self.exec(cmd);
        for k in d.typed {
            if matches!(self.mode, Mode::Insert | Mode::Replace) {
                self.insert_key(k);
            }
        }
        self.replaying = false;
    }

    fn paste_reg(&mut self, r: &Reg, before: bool, cursor_after: bool, n: usize) {
        let t = self.text();
        let cur = self.cursor();
        let p = t.pos_of(cur);
        match r.kind {
            RegKind::Line => {
                let rows = r.text.split('\n').count();
                let block = vec![r.text.as_str(); n].join("\n");
                let first_line;
                if before {
                    let at = t.line_start(p.line);
                    self.edit(at, at, &format!("{block}\n"));
                    first_line = p.line;
                } else if p.line + 1 < t.line_count() {
                    let at = t.line_start(p.line + 1);
                    self.edit(at, at, &format!("{block}\n"));
                    first_line = p.line + 1;
                } else {
                    let at = t.len_chars();
                    self.edit(at, at, &format!("\n{block}"));
                    first_line = p.line + 1;
                }
                let t = self.text();
                let idx = if cursor_after {
                    let l = first_line + rows * n;
                    if l < t.line_count() { t.line_start(l) } else { t.first_non_blank(t.line_count() - 1) }
                } else {
                    t.first_non_blank(first_line)
                };
                self.set_cur(idx);
            }
            RegKind::Char => {
                let s = r.text.repeat(n);
                let at = if before || t.line_len(p.line) == 0 { cur } else { cur + 1 };
                self.edit(at, at, &s);
                let len = s.chars().count();
                let end = if cursor_after {
                    at + len
                } else if s.contains('\n') || len == 0 {
                    at
                } else {
                    at + len - 1
                };
                self.set_cur(end);
            }
            RegKind::Block => {
                let rows: Vec<&str> = r.text.split('\n').collect();
                let width = rows.iter().map(|s| s.chars().count()).max().unwrap_or(0);
                let col = if before || t.line_len(p.line) == 0 { p.col } else { p.col + 1 };
                for (i, row) in rows.iter().enumerate() {
                    let line = p.line + i;
                    if line >= self.text().line_count() {
                        let end = self.text().len_chars();
                        self.edit(end, end, "\n");
                    }
                    let t = self.text();
                    let len = t.line_len(line);
                    let ls = t.line_start(line);
                    if len < col {
                        self.edit(ls + len, ls + len, &" ".repeat(col - len));
                    }
                    let t = self.text();
                    let len = t.line_len(line);
                    let pad = width - row.chars().count();
                    let mut piece = String::new();
                    for k in 0..n {
                        piece.push_str(row);
                        if col < len || k + 1 < n {
                            piece.push_str(&" ".repeat(pad));
                        }
                    }
                    let at = t.line_start(line) + col;
                    self.edit(at, at, &piece);
                }
                let t = self.text();
                let idx = if cursor_after {
                    t.idx_of(Pos::new(p.line + rows.len() - 1, col + width * n))
                } else {
                    t.idx_of(Pos::new(p.line, col))
                };
                self.set_cur(idx);
            }
        }
        self.update_want();
    }

    fn act_paste(&mut self, before: bool, cursor_after: bool, n: usize, reg: Option<char>) {
        let Some(r) = self.get_register(reg) else {
            self.error("E353: Nothing in register");
            return;
        };
        self.paste_value(r, before, cursor_after, n);
    }

    /// Pastes `r` after the cursor, or over the selection in Visual mode.
    pub(crate) fn paste_value(&mut self, r: Reg, before: bool, cursor_after: bool, n: usize) {
        if self.visual_kind().is_none() {
            self.paste_reg(&r, before, cursor_after, n);
            return;
        }
        // replace the selection; `P` keeps the unnamed register as it was
        let Some(region) = self.visual_region(false) else { return };
        self.end_visual();
        let keep = if before { self.regs.get(None).cloned() } else { None };
        let clip_on = self.opts.clipboard;
        self.opts.clipboard = clip_on && !before;
        let was_last = matches!(region, Region::Lines { last, .. } if last + 1 >= self.text().line_count());
        self.op_delete(region, None);
        self.opts.clipboard = clip_on;
        if let Some(k) = keep {
            self.regs.set('"', k);
        }
        match region {
            Region::Lines { first, .. } => {
                let rr = Reg::new(r.text.clone(), RegKind::Line);
                if self.text().len_chars() == 0 && first == 0 {
                    self.edit(0, 0, &r.text);
                    self.set_cur(0);
                } else if was_last && first > 0 {
                    self.paste_reg(&rr, false, cursor_after, n);
                } else {
                    self.paste_reg(&rr, true, cursor_after, n);
                }
            }
            _ => {
                let t = self.text();
                let start = match region {
                    Region::Chars { start, .. } => start,
                    Region::Block { first, left, .. } => t.idx_of(Pos::new(first, left)),
                    Region::Lines { .. } => self.cursor(),
                };
                let line = t.line_of(start.min(t.len_chars()));
                let le = t.line_end(line);
                let past_end = t.line_len(line) > 0 && start >= le;
                if past_end {
                    self.set_cur(le - 1);
                    self.paste_reg(&r, false, cursor_after, n);
                } else {
                    self.set_cur(start);
                    self.paste_reg(&r, true, cursor_after, n);
                }
            }
        }
    }

    fn join_once(&mut self, line: usize, spaces: bool) -> Option<usize> {
        let t = self.text();
        if line + 1 >= t.line_count() {
            return None;
        }
        let le = t.line_end(line);
        let nstart = t.line_start(line + 1);
        let next = t.line_string(line + 1);
        let trimmed = if spaces { next.trim_start_matches([' ', '\t']) } else { next.as_str() };
        let skipped = next.chars().count() - trimmed.chars().count();
        let cur_line = t.line_string(line);
        let sep = if spaces
            && !trimmed.is_empty()
            && !cur_line.is_empty()
            && !cur_line.ends_with([' ', '\t'])
            && !trimmed.starts_with(')')
        {
            " "
        } else {
            ""
        };
        self.edit(le, nstart + skipped, sep);
        Some(le)
    }

    fn act_join(&mut self, n: usize, spaces: bool) {
        let (first, count) = if let Some(Region::Lines { first, last }) = self.visual_region(true) {
            self.end_visual();
            (first, (last - first + 1).max(2))
        } else {
            (self.text().line_of(self.cursor()), n.max(2))
        };
        let mut at = None;
        for _ in 0..count - 1 {
            match self.join_once(first, spaces) {
                Some(i) => at = Some(i),
                None => {
                    if at.is_none() {
                        self.failed = true;
                    }
                    break;
                }
            }
        }
        if let Some(i) = at {
            self.set_cur(i);
            self.update_want();
        }
    }

    fn act_increment(&mut self, delta: i64) {
        let t = self.text();
        let p = t.pos_of(self.cursor());
        let s = t.line_string(p.line);
        let re = regex::Regex::new(r"0[xX][0-9a-fA-F]+|-?\d+").unwrap();
        let chars: Vec<char> = s.chars().collect();
        let to_col = |b: usize| s[..b].chars().count();
        let mut found = None;
        for m in re.find_iter(&s) {
            let (mut a, b) = (to_col(m.start()), to_col(m.end()));
            // a minus sign only counts as a sign when it is not part of a word
            if chars[a] == '-' && a > 0 && (chars[a - 1].is_alphanumeric() || chars[a - 1] == '_') {
                a += 1;
            }
            if b > p.col {
                found = Some((a, b));
                break;
            }
        }
        let Some((a, b)) = found else {
            self.failed = true;
            return;
        };
        let word: String = chars[a..b].iter().collect();
        let new = if let Some(hex) = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")) {
            let v = u64::from_str_radix(hex, 16).unwrap_or(0).wrapping_add(delta as u64);
            let upper = hex.chars().any(|c| c.is_ascii_uppercase());
            let body = if upper { format!("{:0w$X}", v, w = hex.len()) } else { format!("{:0w$x}", v, w = hex.len()) };
            format!("{}{}", &word[..2], body)
        } else {
            let digits = word.trim_start_matches('-');
            let v: i64 = word.parse::<i64>().unwrap_or(0).saturating_add(delta);
            if digits.len() > 1 && digits.starts_with('0') {
                let w = digits.len();
                if v < 0 { format!("-{:0w$}", -v, w = w) } else { format!("{:0w$}", v, w = w) }
            } else {
                v.to_string()
            }
        };
        let ls = t.line_start(p.line);
        self.edit(ls + a, ls + b, &new);
        self.set_cur(ls + a + new.chars().count() - 1);
        self.update_want();
    }

    fn act_scroll(&mut self, s: Scroll, count: Option<usize>) {
        let t = self.text();
        let last = t.line_count() - 1;
        let h = self.w().height.max(1);
        let so = self.opts.scrolloff.min((h - 1) / 2);
        let pos = t.pos_of(self.cursor());
        let want = self.w().want;
        let top = self.w().top;
        let place = |ed: &mut Editor, line: usize| {
            let t = ed.text();
            let line = line.min(last);
            let len = t.line_len(line);
            let idx = t.line_start(line) + want.min(len.saturating_sub(1));
            ed.set_cur(idx);
        };
        match s {
            Scroll::HalfDown | Scroll::PageDown => {
                let n = if s == Scroll::HalfDown { (h / 2).max(1) } else { h.saturating_sub(2).max(1) };
                if pos.line >= last {
                    self.failed = true;
                    return;
                }
                self.w_mut().top = (top + n).min(last);
                place(self, pos.line + n);
            }
            Scroll::HalfUp | Scroll::PageUp => {
                let n = if s == Scroll::HalfUp { (h / 2).max(1) } else { h.saturating_sub(2).max(1) };
                if pos.line == 0 {
                    self.failed = true;
                    return;
                }
                self.w_mut().top = top.saturating_sub(n);
                place(self, pos.line.saturating_sub(n));
            }
            Scroll::LineDown => {
                let n = count.unwrap_or(1);
                let nt = (top + n).min(last);
                self.w_mut().top = nt;
                if pos.line < nt + so {
                    place(self, nt + so);
                }
            }
            Scroll::LineUp => {
                let n = count.unwrap_or(1);
                let nt = top.saturating_sub(n);
                self.w_mut().top = nt;
                let bottom = nt + h - 1;
                if pos.line + so > bottom {
                    place(self, bottom.saturating_sub(so));
                }
            }
            Scroll::Center => self.w_mut().top = pos.line.saturating_sub(h / 2),
            Scroll::Top => self.w_mut().top = pos.line.saturating_sub(so),
            Scroll::Bottom => self.w_mut().top = (pos.line + 1 + so).saturating_sub(h),
        }
    }
}

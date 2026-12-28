//! What a host or a script can ask of the editor without typing keys: read lines, change a
//! range of text, make several changes one undo step, and show a view that has keys of its own.
//!
//! Lines and columns here start at 0, as everywhere in the core. A column counts characters.

use crate::doc::{DocKind, Document, OutKind};
use crate::editor::{Editor, Mode, Options};
use crate::key::parse_keys;
use crate::text::{Pos, Text};

/// What a script on another thread gets to see: the text of the current buffer as it was when
/// the script started, and a few facts about it. Taking one costs a clone of the rope, which
/// shares its memory, so the editor does not wait for it.
#[derive(Clone)]
pub struct ScriptSnapshot {
    /// The buffer, and the version of its text. They tell whether the buffer is still the same
    /// when the script's changes come back.
    pub doc_id: u64,
    pub version: u64,
    pub text: Text,
    pub cursor: Pos,
    pub mode: String,
    pub selection: String,
    pub path: String,
    pub name: String,
    pub root: String,
    pub kind: String,
    pub label: String,
    pub modified: bool,
    pub readonly: bool,
    pub opts: Options,
    pub local: crate::bindings::LocalOpts,
}

/// One thing a script did that the editor has to do for real. A script works on a copy of the
/// buffer; this is the list of what it did, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptOp {
    Insert(String),
    SetLine(usize, String),
    InsertLine(usize, String),
    DeleteLines(usize, usize),
    Replace(Pos, Pos, String),
    MoveTo(Pos),
    Keys(String),
    Ex(String),
    Message(String),
    Error(String),
    Open(String),
    View(String, String),
    ViewKey(String, String, String),
}

impl ScriptOp {
    /// True when the result depends on what the buffer holds. Those are dropped when the buffer
    /// changed while the script ran; messages and views do not depend on it.
    fn depends_on_text(&self) -> bool {
        !matches!(self, ScriptOp::Message(_) | ScriptOp::Error(_) | ScriptOp::Open(_) | ScriptOp::View(..) | ScriptOp::ViewKey(..))
    }

    /// True when the result depends on where the cursor is.
    fn depends_on_cursor(&self) -> bool {
        matches!(self, ScriptOp::Insert(_) | ScriptOp::Keys(_) | ScriptOp::Ex(_))
    }
}

impl Editor {
    // ----- reading -----

    /// The mode as a word: `normal`, `insert`, `replace`, `visual`, `visual-line`,
    /// `visual-block` or `command`.
    pub fn mode_name(&self) -> &'static str {
        use crate::cmd::VKind;
        match self.mode {
            Mode::Normal => "normal",
            Mode::Insert => "insert",
            Mode::Replace => "replace",
            Mode::Visual(VKind::Char) => "visual",
            Mode::Visual(VKind::Line) => "visual-line",
            Mode::Visual(VKind::Block) => "visual-block",
            Mode::Cmdline(_) => "command",
        }
    }

    /// What kind of buffer this is: `file`, or the name of the view (`locations`, `git_status`,
    /// `branches`, `actions`, `recover`, `commands`, `plain`, `undotree`, `oil`).
    pub fn buffer_kind(&self) -> &'static str {
        match &self.doc().kind {
            DocKind::File => "file",
            DocKind::Output(OutKind::Locations) => "locations",
            DocKind::Output(OutKind::GitStatus) => "git_status",
            DocKind::Output(OutKind::Branches) => "branches",
            DocKind::Output(OutKind::Actions) => "actions",
            DocKind::Output(OutKind::Recover) => "recover",
            DocKind::Output(OutKind::Commands) => "commands",
            DocKind::Output(OutKind::Plain) => "plain",
            DocKind::UndoTree { .. } => "undotree",
            DocKind::Oil { .. } => "oil",
        }
    }

    /// The name a view shows, like `*grep*`, and an empty string for a file.
    pub fn buffer_label(&self) -> String {
        self.doc().label.clone().unwrap_or_default()
    }

    /// The text of line `line`, or `None` past the end.
    pub fn line_text(&self, line: usize) -> Option<String> {
        (line < self.text().line_count()).then(|| self.text().line_string(line))
    }

    /// The word under the cursor, or the empty string when the cursor is not on one.
    pub fn word_at_cursor(&self) -> String {
        let pos = self.cursor_pos();
        let line: Vec<char> = self.text().line_string(pos.line).chars().collect();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        if pos.col >= line.len() || !word(line[pos.col]) {
            return String::new();
        }
        let mut a = pos.col;
        while a > 0 && word(line[a - 1]) {
            a -= 1;
        }
        let mut b = pos.col;
        while b + 1 < line.len() && word(line[b + 1]) {
            b += 1;
        }
        line[a..=b].iter().collect()
    }

    /// The text the visual selection covers, or the empty string outside Visual mode. A block
    /// gives its rows joined by line breaks.
    pub fn selected_text(&self) -> String {
        let Mode::Visual(_) = self.mode else { return String::new() };
        let first = self.visual_anchor_pos().line.min(self.cursor_pos().line);
        let last = self.visual_anchor_pos().line.max(self.cursor_pos().line);
        let mut rows = Vec::new();
        for line in first..=last.min(self.text().line_count() - 1) {
            if let Some((a, b)) = self.visual_span(line) {
                let s = self.text().line_start(line);
                let len = self.text().line_len(line);
                // `b` may reach past the last character, onto the line break
                let end = (s + b).min(s + len);
                let start = (s + a).min(end);
                rows.push(self.text().slice(start, end));
            }
        }
        rows.join("\n")
    }

    // ----- scripts on another thread -----

    /// A copy of what a script needs to see of the current buffer.
    pub fn script_snapshot(&self) -> ScriptSnapshot {
        let d = self.doc();
        ScriptSnapshot {
            doc_id: d.id,
            version: d.version,
            text: d.text.clone(),
            cursor: self.cursor_pos(),
            mode: self.mode_name().to_string(),
            selection: self.selected_text(),
            path: d.path.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
            name: d.name(),
            root: self.tree.root.to_string_lossy().to_string(),
            kind: self.buffer_kind().to_string(),
            label: self.buffer_label(),
            modified: d.is_modified(),
            readonly: d.readonly,
            opts: self.opts.clone(),
            local: self.local_opts_of(self.w().doc),
        }
    }

    /// An editor that holds only the text of `snap`. A script works on it as if it were the real
    /// one. It has no file, so nothing it does can write to disk.
    pub fn from_script_snapshot(snap: &ScriptSnapshot) -> Editor {
        let mut d = Document::new();
        d.text = snap.text.clone();
        d.readonly = snap.readonly;
        d.local = snap.local;
        let mut e = Editor::with_doc(d);
        e.opts = snap.opts.clone();
        e.set_cursor_pos(snap.cursor);
        match snap.mode.as_str() {
            "insert" => e.feed_keys("i"),
            "replace" => e.feed_keys("R"),
            _ => {}
        }
        e
    }

    /// Does what a script did, in order, as one undo step. The script saw the buffer as it was
    /// when it started: when the text is not the same any more, what the script did to the text
    /// is dropped, and the error says so. Messages and views still go through. Returns the
    /// first error.
    pub fn apply_script_ops(&mut self, snap: &ScriptSnapshot, ops: &[ScriptOp]) -> Result<(), String> {
        if ops.is_empty() {
            return Ok(());
        }
        let same = self.doc().id == snap.doc_id && self.doc().version == snap.version;
        let mut dropped = false;
        let mut first_error: Option<String> = None;
        // the cursor goes back where the script saw it, when the script works from there
        if same && ops.iter().any(|o| o.depends_on_cursor()) && self.cursor_pos() != snap.cursor {
            let _ = self.move_to(snap.cursor);
        }
        self.begin_group();
        for op in ops {
            if !same && op.depends_on_text() {
                dropped = true;
                continue;
            }
            let r = match op {
                ScriptOp::Insert(t) => self.insert_text(t),
                ScriptOp::SetLine(n, t) => self.set_line(*n, t),
                ScriptOp::InsertLine(n, t) => self.insert_lines(*n, &[t.clone()]),
                ScriptOp::DeleteLines(a, b) => self.delete_lines(*a, *b),
                ScriptOp::Replace(a, b, t) => self.replace_range(*a, *b, t),
                ScriptOp::MoveTo(p) => self.move_to(*p),
                ScriptOp::Keys(k) => {
                    self.feed_keys(k);
                    Ok(())
                }
                ScriptOp::Ex(l) => {
                    self.ex(l);
                    Ok(())
                }
                ScriptOp::Message(t) => {
                    self.set_message(t.clone());
                    Ok(())
                }
                ScriptOp::Error(t) => {
                    self.report_error(t.clone());
                    Ok(())
                }
                ScriptOp::Open(p) => {
                    self.host_open(p);
                    Ok(())
                }
                ScriptOp::View(l, t) => self.show_text_view(l, t),
                ScriptOp::ViewKey(l, k, line) => self.bind_view_key(l, k, line),
            };
            if let Err(e) = r {
                first_error = Some(e);
                break;
            }
        }
        self.end_all_groups();
        match (first_error, dropped) {
            (Some(e), _) => Err(e),
            (None, true) => Err("the buffer changed while the script ran, so its changes to the text were dropped".to_string()),
            (None, false) => Ok(()),
        }
    }

    // ----- changing text -----

    /// Starts a group: every change until the matching `end_group`, from any buffer, is one undo
    /// step per buffer. Groups nest; only the outermost one counts.
    pub fn begin_group(&mut self) {
        self.group_depth += 1;
        if self.group_depth == 1 {
            let c = self.cursor();
            for d in &mut self.docs {
                d.hold = true;
            }
            self.doc_mut().begin_tx(c);
        }
    }

    /// Ends a group and closes the undo step of each buffer that changed.
    pub fn end_group(&mut self) {
        if self.group_depth == 0 {
            return;
        }
        self.group_depth -= 1;
        if self.group_depth > 0 {
            return;
        }
        let active = self.w().doc;
        let cursor = self.cursor();
        for (i, d) in self.docs.iter_mut().enumerate() {
            d.hold = false;
            let at = if i == active { cursor } else { d.last_cursor };
            d.commit_tx(at);
        }
    }

    /// Ends every open group, for a host that has to recover from a failed script.
    pub fn end_all_groups(&mut self) {
        while self.group_depth > 0 {
            self.end_group();
        }
    }

    fn check_pos(&self, p: Pos) -> Result<usize, String> {
        let t = self.text();
        if p.line >= t.line_count() {
            return Err(format!("line {} is past the end, the buffer has {} lines", p.line + 1, t.line_count()));
        }
        let len = t.line_len(p.line);
        if p.col > len {
            return Err(format!("column {} is past the end of line {}, which has {} characters", p.col + 1, p.line + 1, len));
        }
        Ok(t.idx_of(p))
    }

    fn writable(&self) -> Result<(), String> {
        if self.doc().readonly {
            Err("this buffer is read-only".to_string())
        } else {
            Ok(())
        }
    }

    /// Replaces the text from `from` up to `to` with `with`. Marks and cursors move along.
    pub fn replace_range(&mut self, from: Pos, to: Pos, with: &str) -> Result<(), String> {
        self.writable()?;
        let (a, b) = (self.check_pos(from)?, self.check_pos(to)?);
        if a > b {
            return Err("the range ends before it starts".to_string());
        }
        self.edit_range(a, b, with);
        Ok(())
    }

    fn edit_range(&mut self, a: usize, b: usize, with: &str) {
        let own_tx = self.group_depth == 0 && !self.doc().in_tx();
        if own_tx {
            self.begin_tx();
        }
        let di = self.w().doc;
        self.docs[di].replace(a, b, with);
        if own_tx {
            let c = self.cursor();
            self.doc_mut().commit_tx(c);
        }
        let new_len = with.chars().count();
        let shift = |p: usize| {
            if p >= b {
                p - (b - a) + new_len
            } else if p > a {
                a
            } else {
                p
            }
        };
        for w in &mut self.wins {
            if w.doc == di {
                w.cursor = shift(w.cursor);
                for e in &mut w.extra {
                    *e = shift(*e);
                }
            }
        }
        if self.active < self.wins.len() && self.visual_anchor > a {
            self.visual_anchor = shift(self.visual_anchor);
        }
        self.settle_after_edit();
    }

    /// What `after_key` does once an edit is done: keep the cursors on the text and the view on
    /// the cursor.
    fn settle_after_edit(&mut self) {
        self.clamp_cursor();
        self.clamp_extras();
        self.update_want();
        self.ensure_visible();
        if self.area.0 > 0 {
            self.relayout();
        }
    }

    /// Types `text` the way `a` does in Normal mode: after the character under the cursor, or at
    /// the cursor in Insert mode and on an empty line. The cursor ends on the last character
    /// typed in Normal mode and after it in Insert mode, so two calls in a row read in order.
    pub fn insert_text(&mut self, text: &str) -> Result<(), String> {
        self.writable()?;
        let normal = !matches!(self.mode, Mode::Insert | Mode::Replace);
        let mut at = self.cursor();
        let on_char = self.text().char_at(at).is_some_and(|ch| ch != '\n');
        if normal && on_char {
            at += 1;
        }
        self.edit_range(at, at, text);
        let typed = text.chars().count();
        if typed > 0 {
            let end = at + typed;
            self.set_cursor(if normal { end - 1 } else { end });
        }
        Ok(())
    }

    /// Makes line `line` read `text`. A cursor on that line keeps its column where it can.
    pub fn set_line(&mut self, line: usize, text: &str) -> Result<(), String> {
        self.writable()?;
        let start = self.check_pos(Pos::new(line, 0))?;
        let end = self.text().line_end(line);
        let di = self.w().doc;
        let keep: Vec<(usize, usize)> = self
            .wins
            .iter()
            .enumerate()
            .filter(|(_, w)| w.doc == di && self.docs[di].text.line_of(w.cursor.min(self.docs[di].text.len_chars())) == line)
            .map(|(i, w)| (i, w.cursor - self.docs[di].text.line_start(line)))
            .collect();
        self.edit_range(start, end, text);
        for (i, col) in keep {
            let len = self.text().line_len(line.min(self.text().line_count() - 1));
            let at = self.docs[di].text.line_start(line.min(self.docs[di].text.line_count() - 1));
            self.wins[i].cursor = at + col.min(len);
        }
        self.settle_after_edit();
        Ok(())
    }

    /// Adds `lines` before line `line`. `line` may be the line count, which adds at the end.
    pub fn insert_lines(&mut self, line: usize, lines: &[String]) -> Result<(), String> {
        self.writable()?;
        if lines.is_empty() {
            return Ok(());
        }
        let count = self.text().line_count();
        if line > count {
            return Err(format!("line {} is past the end, the buffer has {} lines", line + 1, count));
        }
        let joined = lines.join("\n");
        if line < count {
            let at = self.text().line_start(line);
            self.edit_range(at, at, &format!("{joined}\n"));
        } else {
            let at = self.text().len_chars();
            self.edit_range(at, at, &format!("\n{joined}"));
        }
        Ok(())
    }

    /// Removes lines `first` to `last`, both included. The last line of a buffer is never removed
    /// completely: it ends up empty.
    pub fn delete_lines(&mut self, first: usize, last: usize) -> Result<(), String> {
        self.writable()?;
        let count = self.text().line_count();
        if first > last {
            return Err("the range ends before it starts".to_string());
        }
        if last >= count {
            return Err(format!("line {} is past the end, the buffer has {} lines", last + 1, count));
        }
        let (a, b) = if last + 1 < count {
            (self.text().line_start(first), self.text().line_start(last + 1))
        } else if first > 0 {
            (self.text().line_end(first - 1), self.text().len_chars())
        } else {
            (0, self.text().len_chars())
        };
        self.edit_range(a, b, "");
        Ok(())
    }

    /// Runs an Ex line as if typed after `:`.
    pub fn ex(&mut self, line: &str) {
        self.exec_ex(line);
    }

    /// Puts the cursor on a place in the text.
    pub fn move_to(&mut self, p: Pos) -> Result<(), String> {
        let i = self.check_pos(p)?;
        self.set_cursor(i);
        Ok(())
    }

    /// Asks the host to open a file, as `:e` does for a file it has to look at first.
    pub fn host_open(&mut self, path: &str) {
        self.effects.push_back(crate::editor::Effect::Open(path.to_string()));
    }

    /// The file of buffer `i`, if it has one.
    pub fn buffer_path(&self, i: usize) -> Option<String> {
        self.docs.get(i).and_then(|d| d.path.as_ref()).map(|p| p.to_string_lossy().to_string())
    }

    // ----- views -----

    /// Shows `text` in the read-only view called `label`, made when it is not there yet. A
    /// label has to look like `*name*`; the built-in views keep their own.
    pub fn show_text_view(&mut self, label: &str, text: &str) -> Result<(), String> {
        let ok = label.len() > 2
            && label.starts_with('*')
            && label.ends_with('*')
            && label[1..label.len() - 1].chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'));
        if !ok {
            return Err(format!("`{label}` is not a view name; write it like *todo*"));
        }
        if label == "*scratch*" {
            return Err(format!("{label} is a built-in view"));
        }
        if let Some(d) = self.docs.iter().find(|d| d.label.as_deref() == Some(label)) {
            if d.kind != DocKind::Output(OutKind::Plain) {
                return Err(format!("{label} is a built-in view"));
            }
        }
        self.show_output(label, OutKind::Plain, None, text);
        Ok(())
    }

    /// Makes the key `key` run the Ex line `line` while the view `label` is the current buffer.
    pub fn bind_view_key(&mut self, label: &str, key: &str, line: &str) -> Result<(), String> {
        let keys = parse_keys(key);
        let [ev] = keys[..] else {
            return Err(format!("`{key}` is not one key; a view key is a single key like x, <CR> or <C-r>"));
        };
        let Some(d) = self.docs.iter_mut().find(|d| d.label.as_deref() == Some(label)) else {
            return Err(format!("there is no view called {label}; show it first"));
        };
        if d.kind != DocKind::Output(OutKind::Plain) {
            return Err(format!("{label} is a built-in view"));
        }
        d.keymap.retain(|(k, _)| *k != ev);
        d.keymap.push((ev, line.to_string()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(text: &str) -> Editor {
        Editor::from_text(text)
    }

    fn all(e: &Editor) -> String {
        e.text().slice(0, e.text().len_chars())
    }

    #[test]
    fn a_range_is_replaced_and_the_cursor_follows() {
        let mut e = ed("hello world\nsecond");
        e.set_cursor_pos(Pos::new(0, 8));
        e.replace_range(Pos::new(0, 0), Pos::new(0, 5), "goodbye all").unwrap();
        assert_eq!(e.text().line_string(0), "goodbye all world");
        // the cursor was on `r` of world and still is
        assert_eq!(e.cursor_pos(), Pos::new(0, 14));
    }

    #[test]
    fn the_buffer_kind_and_label_tell_files_from_views() {
        let mut e = ed("a");
        assert_eq!((e.buffer_kind(), e.buffer_label().as_str()), ("file", ""));
        e.show_text_view("*todo*", "x").unwrap();
        assert_eq!((e.buffer_kind(), e.buffer_label().as_str()), ("plain", "*todo*"));
        e.feed_keys(":undotree<CR>");
        assert_eq!(e.buffer_kind(), "undotree");
        e.feed_keys(":commands<CR>");
        assert_eq!(e.buffer_kind(), "commands");
        e.feed_keys(":oil<CR>");
        assert_eq!(e.buffer_kind(), "oil");
    }

    #[test]
    fn two_inserts_in_a_row_read_in_order() {
        let mut e = ed("");
        e.insert_text("1").unwrap();
        e.insert_text("b").unwrap();
        assert_eq!(e.text().line_string(0), "1b");
        let mut e = ed("xy");
        e.insert_text("ab").unwrap();
        assert_eq!(e.text().line_string(0), "xaby", "after the character under the cursor");
        assert_eq!(e.cursor_pos().col, 2, "on the last typed character");
        e.feed_keys("i");
        e.insert_text("Q").unwrap();
        assert_eq!(e.text().line_string(0), "xaQby", "Insert mode types at the cursor");
        assert_eq!(e.cursor_pos().col, 3);
    }

    #[test]
    fn positions_past_the_end_are_errors_that_name_the_line() {
        let mut e = ed("a\nb");
        let err = e.replace_range(Pos::new(5, 0), Pos::new(5, 0), "x").unwrap_err();
        assert!(err.contains("line 6") && err.contains("2 lines"), "{err}");
        let err = e.replace_range(Pos::new(0, 4), Pos::new(0, 4), "x").unwrap_err();
        assert!(err.contains("column 5"), "{err}");
        assert_eq!(e.text().line_string(0), "a");
    }

    #[test]
    fn lines_are_inserted_set_and_deleted() {
        let mut e = ed("one\ntwo\nthree");
        e.insert_lines(1, &["a".into(), "b".into()]).unwrap();
        assert_eq!(e.text().line_string(1), "a");
        assert_eq!(e.text().line_count(), 5);
        e.insert_lines(5, &["end".into()]).unwrap();
        assert_eq!(e.text().line_string(5), "end");
        e.set_line(0, "ONE").unwrap();
        assert_eq!(e.text().line_string(0), "ONE");
        e.delete_lines(1, 2).unwrap();
        assert_eq!(e.text().line_string(1), "two");
        // the last lines go too, and the line before them keeps its text
        e.delete_lines(2, 3).unwrap();
        assert_eq!(all(&e), "ONE\ntwo");
    }

    #[test]
    fn deleting_every_line_leaves_one_empty_line() {
        let mut e = ed("a\nb");
        e.delete_lines(0, 1).unwrap();
        assert_eq!(e.text().line_count(), 1);
        assert_eq!(e.text().line_string(0), "");
    }

    #[test]
    fn a_cursor_keeps_its_column_when_its_line_is_set() {
        let mut e = ed("abcdef\nxyz");
        e.set_cursor_pos(Pos::new(0, 3));
        e.set_line(0, "ABCDEFGH").unwrap();
        assert_eq!(e.cursor_pos(), Pos::new(0, 3));
        e.set_line(0, "A").unwrap();
        assert_eq!(e.cursor_pos(), Pos::new(0, 0));
    }

    #[test]
    fn a_group_is_one_undo_step() {
        let mut e = ed("one\ntwo\nthree");
        e.begin_group();
        e.set_line(0, "1").unwrap();
        e.set_line(1, "2").unwrap();
        e.insert_lines(3, &["four".into()]).unwrap();
        e.end_group();
        assert_eq!(all(&e), "1\n2\nthree\nfour");
        e.feed_keys("u");
        assert_eq!(all(&e), "one\ntwo\nthree");
        e.feed_keys("<C-r>");
        assert_eq!(all(&e), "1\n2\nthree\nfour");
    }

    #[test]
    fn without_a_group_each_call_is_its_own_step() {
        let mut e = ed("one\ntwo");
        e.set_line(0, "1").unwrap();
        e.set_line(1, "2").unwrap();
        e.feed_keys("u");
        assert_eq!(all(&e), "1\ntwo");
    }

    #[test]
    fn keys_typed_inside_a_group_join_the_same_step() {
        let mut e = ed("a\nb\nc");
        e.begin_group();
        e.feed_keys("ddjdd");
        e.set_line(0, "z").unwrap();
        e.end_group();
        assert_eq!(all(&e), "z");
        e.feed_keys("u");
        assert_eq!(all(&e), "a\nb\nc");
    }

    #[test]
    fn groups_nest() {
        let mut e = ed("a\nb");
        e.begin_group();
        e.begin_group();
        e.set_line(0, "x").unwrap();
        e.end_group();
        e.set_line(1, "y").unwrap();
        e.end_group();
        e.feed_keys("u");
        assert_eq!(all(&e), "a\nb");
    }

    #[test]
    fn a_read_only_buffer_refuses_every_change() {
        let mut e = ed("a");
        e.doc_mut().readonly = true;
        assert!(e.set_line(0, "b").is_err());
        assert!(e.insert_text("b").is_err());
        assert!(e.delete_lines(0, 0).is_err());
        assert_eq!(e.text().line_string(0), "a");
    }

    #[test]
    fn the_word_under_the_cursor_and_the_mode_name() {
        let mut e = ed("let foo_bar = 1;");
        e.set_cursor_pos(Pos::new(0, 6));
        assert_eq!(e.word_at_cursor(), "foo_bar");
        e.set_cursor_pos(Pos::new(0, 3));
        assert_eq!(e.word_at_cursor(), "");
        assert_eq!(e.mode_name(), "normal");
        e.feed_keys("i");
        assert_eq!(e.mode_name(), "insert");
    }

    #[test]
    fn the_selection_is_returned_as_text() {
        let mut e = ed("hello world");
        e.feed_keys("vee");
        assert_eq!(e.selected_text(), "hello world");
        e.feed_keys("<Esc>");
        assert_eq!(e.selected_text(), "");
    }

    #[test]
    fn a_view_gets_keys_of_its_own() {
        let mut e = ed("file text");
        e.show_text_view("*todo*", "a\nb").unwrap();
        assert_eq!(e.doc().label.as_deref(), Some("*todo*"));
        assert!(e.doc().readonly);
        e.bind_view_key("*todo*", "x", "set number").unwrap();
        assert!(e.bind_view_key("*todo*", "xy", "q").is_err());
        assert!(e.bind_view_key("*nothing*", "x", "q").is_err());
        assert!(e.show_text_view("todo", "").is_err());
        assert!(e.show_text_view("*scratch*", "").is_err());
    }

    // ----- replaying what a script did on a copy -----

    fn ops_of(e: &Editor, run: impl FnOnce(&mut Editor)) -> (ScriptSnapshot, Vec<ScriptOp>) {
        let snap = e.script_snapshot();
        let mut mirror = Editor::from_script_snapshot(&snap);
        run(&mut mirror);
        (snap, Vec::new())
    }

    #[test]
    fn the_copy_has_the_text_the_cursor_and_the_mode() {
        let mut e = ed("one\ntwo\nthree");
        e.feed_keys("jllli");
        let snap = e.script_snapshot();
        let m = Editor::from_script_snapshot(&snap);
        assert_eq!(all(&m), "one\ntwo\nthree");
        assert_eq!(m.cursor_pos(), e.cursor_pos());
        assert_eq!(m.mode_name(), "insert");
        assert!(m.doc().path.is_none(), "the copy has no file to write to");
    }

    #[test]
    fn the_copy_does_not_touch_the_real_buffer() {
        let e = ed("keep");
        let (snap, _) = ops_of(&e, |m| {
            m.set_line(0, "changed").unwrap();
        });
        assert_eq!(all(&e), "keep");
        assert_eq!(snap.version, e.doc().version);
    }

    #[test]
    fn ops_apply_in_order_as_one_undo_step() {
        let mut e = ed("x\ny\nz");
        let snap = e.script_snapshot();
        let ops = vec![
            ScriptOp::SetLine(0, "a".into()),
            ScriptOp::InsertLine(1, "b".into()),
            ScriptOp::Replace(Pos::new(0, 0), Pos::new(0, 1), "z".into()),
            ScriptOp::DeleteLines(2, 2),
        ];
        e.apply_script_ops(&snap, &ops).unwrap();
        assert_eq!(all(&e), "z\nb\nz");
        e.feed_keys("u");
        assert_eq!(all(&e), "x\ny\nz", "one u undoes all of it");
    }

    #[test]
    fn a_changed_buffer_drops_the_text_changes_and_keeps_the_messages() {
        let mut e = ed("start");
        let snap = e.script_snapshot();
        e.feed_keys("Aextra<Esc>");
        let ops = vec![ScriptOp::SetLine(0, "from the script".into()), ScriptOp::Message("done".into())];
        let err = e.apply_script_ops(&snap, &ops).unwrap_err();
        assert!(err.contains("buffer changed while the script ran"), "{err}");
        assert_eq!(all(&e), "startextra", "the typed text is not overwritten");
        assert_eq!(e.message().map(|m| m.text.as_str()), Some("done"));
    }

    #[test]
    fn keys_run_from_the_cursor_the_script_saw() {
        let mut e = ed("abc\ndef");
        e.feed_keys("l");
        let snap = e.script_snapshot();
        // the cursor moved, the text did not
        e.feed_keys("j");
        e.apply_script_ops(&snap, &[ScriptOp::Insert("X".into())]).unwrap();
        assert_eq!(all(&e), "abXc\ndef", "inserted after the character the script saw the cursor on");
    }

    #[test]
    fn an_empty_list_does_nothing_even_when_the_buffer_changed() {
        let mut e = ed("a");
        let snap = e.script_snapshot();
        e.feed_keys("ix<Esc>");
        assert!(e.apply_script_ops(&snap, &[]).is_ok());
        assert_eq!(all(&e), "xa");
    }

    #[test]
    fn replaying_ten_thousand_changes_stays_quick() {
        let text: String = (0..10_000).map(|i| format!("line {i}\n")).collect();
        let mut e = ed(&text);
        let snap = e.script_snapshot();
        let ops: Vec<ScriptOp> = (0..10_000).map(|i| ScriptOp::SetLine(i, format!("changed {i}"))).collect();
        let began = std::time::Instant::now();
        e.apply_script_ops(&snap, &ops).unwrap();
        let took = began.elapsed();
        eprintln!("replay of 10000 SetLine ops: {took:?}");
        assert!(took < std::time::Duration::from_secs(5), "{took:?}");
        assert!(all(&e).starts_with("changed 0\nchanged 1\n"));
    }
}

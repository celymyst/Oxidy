//! Buffers that show something other than a file: command output, the undo
//! tree and directory listings. Also the diagnostics list and jumping to a
//! `path:line:col` location.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::doc::{DocKind, Document, OutKind};
use crate::editor::{Editor, Mode};
use crate::key::{Key, KeyEvent};
use crate::layout::{Dir, SplitDir};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
            Severity::Hint => "hint",
        }
    }
}

/// One problem a language server reported. Line and column count from 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub col: usize,
    pub severity: Severity,
    pub message: String,
}

pub type Diagnostics = HashMap<PathBuf, Vec<Diagnostic>>;

/// The `path`, 1-based line and 1-based column in a line of compiler or grep output.
/// The column is 1 when the line has none.
pub fn parse_location(line: &str) -> Option<(String, usize, usize)> {
    let line = line.trim_start();
    let line = line.strip_prefix("-->").unwrap_or(line).trim_start();
    let line = line.strip_prefix("at ").unwrap_or(line);
    let token = line.split_whitespace().next()?;
    let mut parts = token.split(':');
    let path = parts.next()?;
    let row: usize = parts.next()?.parse().ok()?;
    if path.is_empty() || row == 0 {
        return None;
    }
    let col = parts.next().and_then(|c| c.parse::<usize>().ok()).unwrap_or(1).max(1);
    Some((path.to_string(), row, col))
}

/// The path in a `git status --short` line.
pub fn parse_status_path(line: &str) -> Option<String> {
    if line.starts_with("##") || line.len() < 4 {
        return None;
    }
    let rest = line.get(3..)?.trim();
    let path = rest.rsplit(" -> ").next()?.trim_matches('"');
    if path.is_empty() { None } else { Some(path.to_string()) }
}

/// The branch name in a `git branch` line.
pub fn parse_branch(line: &str) -> Option<String> {
    let t = line.trim().trim_start_matches('*').trim();
    if t.is_empty() || t.starts_with('(') {
        return None;
    }
    let name = t.split_whitespace().next()?;
    Some(name.strip_prefix("remotes/").unwrap_or(name).to_string())
}

fn preview(s: &str) -> String {
    let one: String = s.chars().map(|c| if c == '\n' { '⏎' } else { c }).take(28).collect();
    one
}

impl Editor {
    // ----- output buffers -----

    fn view_doc(&mut self, label: &str, kind: DocKind) -> usize {
        let found = self.docs.iter().position(|d| d.label.as_deref() == Some(label));
        let i = match found {
            Some(i) => i,
            None => {
                let mut d = Document::new();
                d.label = Some(label.to_string());
                self.docs.push(d);
                self.docs.len() - 1
            }
        };
        self.docs[i].kind = kind;
        i
    }

    fn is_panel_doc(&self, doc: usize) -> bool {
        matches!(self.docs[doc].kind, DocKind::Output(_) | DocKind::UndoTree { .. })
    }

    /// Shows `i` in a window: the one that has it, the window that already
    /// holds another panel, or a new one below the current window.
    fn show_view(&mut self, i: usize) {
        if let Some(w) = self.wins.iter().position(|w| w.doc == i) {
            self.focus_window(w);
            return;
        }
        if let Some(w) = (0..self.wins.len()).find(|w| self.is_panel_doc(self.wins[*w].doc)) {
            self.focus_window(w);
            self.switch_buffer(i);
            return;
        }
        if !self.is_panel_doc(self.wins[self.active].doc) && matches!(self.doc().kind, DocKind::File) {
            self.split_window(SplitDir::Stack);
            self.focus_dir(Dir::Down);
        }
        self.switch_buffer(i);
    }

    /// Fills the output buffer `label` with `text` and shows it.
    pub fn show_output(&mut self, label: &str, kind: OutKind, rerun: Option<&str>, text: &str) {
        let i = self.view_doc(label, DocKind::Output(kind));
        if kind == OutKind::Locations {
            self.qf_doc = Some(i);
            self.qf_line = None;
        }
        let d = &mut self.docs[i];
        d.readonly = true;
        d.rerun = rerun.map(str::to_string);
        d.fill(text);
        self.show_view(i);
        self.set_cursor_line(0);
    }

    /// Adds `text` to the end of an output buffer. The view follows the end
    /// when the cursor is on the last line.
    pub fn append_output(&mut self, label: &str, text: &str) {
        let Some(i) = self.docs.iter().position(|d| d.label.as_deref() == Some(label)) else { return };
        let text = text.strip_suffix('\n').unwrap_or(text);
        let empty = self.docs[i].text.len_chars() == 0;
        let last_before = self.docs[i].text.line_count().saturating_sub(1);
        let piece = if empty { text.to_string() } else { format!("\n{text}") };
        self.docs[i].append_raw(&piece);
        let last_after = self.docs[i].text.line_count().saturating_sub(1);
        for k in 0..self.wins.len() {
            if self.wins[k].doc != i {
                continue;
            }
            let at = self.docs[i].text.line_of(self.wins[k].cursor.min(self.docs[i].text.len_chars()));
            if at >= last_before {
                self.wins[k].cursor = self.docs[i].text.line_start(last_after);
            }
        }
        self.relayout();
    }

    /// Puts the cursor of every window that shows `label` on its first line with a location.
    pub fn cursor_to_first_location(&mut self, label: &str) {
        let Some(i) = self.docs.iter().position(|d| d.label.as_deref() == Some(label)) else { return };
        let first = (0..self.docs[i].text.line_count()).find(|l| parse_location(&self.docs[i].text.line_string(*l)).is_some());
        if let Some(line) = first {
            let idx = self.docs[i].text.line_start(line);
            for w in &mut self.wins {
                if w.doc == i {
                    w.cursor = idx;
                }
            }
            self.relayout();
        }
    }

    pub fn output_text(&self, label: &str) -> Option<String> {
        self.docs.iter().find(|d| d.label.as_deref() == Some(label)).map(|d| d.to_file_string())
    }

    pub(crate) fn set_cursor_line(&mut self, line: usize) {
        let t = self.text();
        let line = line.min(t.line_count().saturating_sub(1));
        let idx = t.line_start(line);
        let a = self.active;
        self.wins[a].cursor = idx;
        self.clamp_cursor();
        self.update_want();
        self.ensure_visible();
    }

    /// Opens `path` in a window that does not show a view and moves to `line`, `col` (both from 1).
    pub fn jump_to(&mut self, path: &str, line: usize, col: usize) {
        let p = if Path::new(path).is_absolute() { PathBuf::from(path) } else { self.tree.root.join(path) };
        if !p.exists() {
            self.error(format!("E447: Can't find file \"{path}\""));
            return;
        }
        let mut order = Vec::new();
        self.layout.leaves(&mut order);
        let target = order
            .iter()
            .copied()
            .find(|w| *w != self.active && matches!(self.docs[self.wins[*w].doc].kind, DocKind::File))
            .or_else(|| matches!(self.doc().kind, DocKind::File).then_some(self.active));
        match target {
            Some(w) => self.focus_window(w),
            None => {
                self.split_window(SplitDir::Stack);
            }
        }
        if let Err(e) = self.open_or_new(&p) {
            self.error(format!("E484: Can't open file {path}: {e}"));
            return;
        }
        self.goto_line_col(line.saturating_sub(1), col.saturating_sub(1));
    }

    pub(crate) fn goto_line_col(&mut self, line: usize, col: usize) {
        let t = self.text();
        let line = line.min(t.line_count().saturating_sub(1));
        let idx = t.line_start(line) + col.min(t.line_len(line).saturating_sub(1));
        let a = self.active;
        self.wins[a].cursor = idx;
        self.mode = Mode::Normal;
        self.clamp_cursor();
        self.update_want();
        self.ensure_visible();
        self.center_cursor();
    }

    fn center_cursor(&mut self) {
        let line = self.text().line_of(self.cursor());
        let h = self.wins[self.active].height;
        let a = self.active;
        self.wins[a].top = line.saturating_sub(h / 2);
        self.ensure_visible();
    }

    fn cursor_line_text(&self) -> String {
        let t = self.text();
        t.line_string(t.line_of(self.cursor()))
    }

    /// Enter, q and r in a buffer that is a view. Returns false for other keys.
    pub(crate) fn view_key(&mut self, ev: KeyEvent) -> bool {
        // keys that a script bound to this view come first
        if let Some(line) = self.doc().keymap.iter().find(|(k, _)| *k == ev).map(|(_, l)| l.clone()) {
            self.exec_ex(&line);
            return true;
        }
        if !self.view_maps.is_empty() {
            let kind = self.buffer_kind();
            if let Some(line) = self.view_maps.iter().find(|m| m.kind == kind && m.key == ev).map(|m| m.line.clone()) {
                self.exec_ex(&line);
                return true;
            }
        }
        if ev.mods.ctrl || ev.mods.alt {
            return false;
        }
        let kind = self.doc().kind.clone();
        match (&kind, ev.key) {
            (DocKind::File, _) => false,
            (DocKind::Output(k), Key::Enter) => {
                self.output_enter(*k);
                true
            }
            (DocKind::Output(_), Key::Char('r')) => {
                match self.doc().rerun.clone() {
                    Some(line) => self.exec_ex(&line),
                    None => self.error("Nothing to run again"),
                }
                true
            }
            (DocKind::UndoTree { doc, seqs }, Key::Enter) => {
                let at = self.text().line_of(self.cursor());
                if let Some(seq) = seqs.get(at).copied() {
                    self.undo_goto(*doc, seq);
                }
                true
            }
            (DocKind::Oil { dir, .. }, Key::Enter) => {
                let name = self.cursor_line_text().trim().to_string();
                if name.is_empty() {
                    return true;
                }
                let target = dir.join(&name);
                if name.ends_with('/') {
                    self.open_oil(&target);
                } else {
                    // files open where the listing is, like in a file manager
                    match self.open_or_new(&target) {
                        Ok(()) => self.goto_line_col(0, 0),
                        Err(e) => self.error(format!("E484: Can't open file {name}: {e}")),
                    }
                }
                true
            }
            (DocKind::Oil { dir, .. }, Key::Char('-')) => {
                if let Some(parent) = dir.parent() {
                    let from = dir.file_name().map(|n| format!("{}/", n.to_string_lossy()));
                    let parent = parent.to_path_buf();
                    self.open_oil(&parent);
                    if let Some(name) = from {
                        self.cursor_to_entry(&name);
                    }
                }
                true
            }
            (DocKind::Output(_) | DocKind::UndoTree { .. }, Key::Char('q')) => {
                self.close_view();
                true
            }
            _ => false,
        }
    }

    fn output_enter(&mut self, kind: OutKind) {
        let line = self.cursor_line_text();
        match kind {
            OutKind::Locations => match parse_location(&line) {
                Some((path, row, col)) => self.jump_to(&path, row, col),
                None => self.error("No file and line on this line"),
            },
            OutKind::GitStatus => match parse_status_path(&line) {
                Some(path) => self.jump_to(&path, 1, 1),
                None => self.error("No file on this line"),
            },
            OutKind::Branches => match parse_branch(&line) {
                Some(name) => self.exec_ex(&format!("gbranch {name}")),
                None => self.error("No branch on this line"),
            },
            OutKind::Actions => {
                let n: String = line.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
                if n.is_empty() {
                    self.error("No action on this line");
                } else {
                    self.close_view();
                    self.exec_ex(&format!("actionrun {n}"));
                }
            }
            OutKind::Recover => {
                let n: String = line.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
                if n.is_empty() {
                    self.error("No entry on this line");
                } else {
                    self.close_view();
                    self.exec_ex(&format!("recover {n}"));
                }
            }
            OutKind::Commands => self.commands_enter(&line),
            OutKind::Plain => {}
        }
    }

    /// Closes the view in the current window.
    pub fn close_view(&mut self) {
        if self.wins.len() > 1 {
            self.close_window();
        } else {
            self.next_buffer(true);
        }
    }

    // ----- next / previous location -----

    /// Jumps to the next (or previous) line with a location in the latest
    /// compile, grep or diagnostics buffer.
    pub fn next_location(&mut self, back: bool) {
        let Some(i) = self.qf_doc.filter(|i| *i < self.docs.len()) else {
            self.error("E42: No Errors");
            return;
        };
        let lines: Vec<(usize, (String, usize, usize))> = (0..self.docs[i].text.line_count())
            .filter_map(|l| parse_location(&self.docs[i].text.line_string(l)).map(|p| (l, p)))
            .collect();
        if lines.is_empty() {
            self.error("E42: No Errors");
            return;
        }
        let at = match self.qf_line {
            None => if back { lines.len() - 1 } else { 0 },
            Some(cur) => {
                let k = lines.iter().position(|(l, _)| *l == cur).unwrap_or(0);
                if back { (k + lines.len() - 1) % lines.len() } else { (k + 1) % lines.len() }
            }
        };
        let (line, (path, row, col)) = lines[at].clone();
        self.qf_line = Some(line);
        // keep the cursor of the list on the line that was used
        for w in &mut self.wins {
            if w.doc == i {
                w.cursor = self.docs[i].text.line_start(line);
            }
        }
        let n = lines.len();
        self.jump_to(&path, row, col);
        self.set_message(format!("({}/{}) {}:{}", at + 1, n, path, row));
    }

    /// Reloads every buffer without unsaved changes from disk, for after the files changed under us.
    pub fn reload_clean_buffers(&mut self) -> usize {
        let mut n = 0;
        for i in 0..self.docs.len() {
            let d = &self.docs[i];
            if !matches!(d.kind, DocKind::File) || d.is_modified() {
                continue;
            }
            let Some(path) = d.path.clone() else { continue };
            if let Ok(Some((bytes, stamp))) = crate::fileio::read_with_stamp(&path) {
                if self.docs[i].reload_from(&bytes, stamp) {
                    n += 1;
                }
            }
        }
        self.fix_windows();
        n
    }

    /// Puts every window's cursor and view back inside its buffer, after the text changed.
    pub(crate) fn fix_windows(&mut self) {
        for k in 0..self.wins.len() {
            let prev = self.active;
            self.active = k;
            self.clamp_cursor();
            self.ensure_visible();
            self.active = prev;
        }
    }

    // ----- undo tree -----

    /// Shows the undo tree of the current buffer.
    pub fn show_undo_tree(&mut self) {
        let src = self.wins[self.active].doc;
        if matches!(self.docs[src].kind, DocKind::UndoTree { .. }) {
            return;
        }
        let (text, seqs) = self.undo_tree_text(src);
        let i = self.view_doc("*undotree*", DocKind::UndoTree { doc: src, seqs });
        self.docs[i].readonly = true;
        self.docs[i].fill(&text);
        self.show_view(i);
        let cur = self.docs[src].undo_seq();
        if let DocKind::UndoTree { seqs, .. } = &self.docs[i].kind {
            if let Some(line) = seqs.iter().position(|s| *s == cur) {
                self.set_cursor_line(line);
            }
        }
    }

    fn undo_tree_text(&self, doc: usize) -> (String, Vec<usize>) {
        let d = &self.docs[doc];
        let tree = d.undo_tree();
        let mut lines = Vec::new();
        let mut seqs = Vec::new();
        // newest branch last, drawn at the same indent as its parent; older branches are indented
        let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
        while let Some((id, depth)) = stack.pop() {
            let node = &tree.nodes[id];
            let mark = if id == tree.cur { "●" } else { "○" };
            let what = match node.edits.first() {
                None => "original text".to_string(),
                Some(e) => {
                    let more = if node.edits.len() > 1 { format!(" (+{} more)", node.edits.len() - 1) } else { String::new() };
                    match (e.removed.is_empty(), e.inserted.is_empty()) {
                        (true, _) => format!("+{:?}{more}", preview(&e.inserted)),
                        (_, true) => format!("-{:?}{more}", preview(&e.removed)),
                        _ => format!("{:?} → {:?}{more}", preview(&e.removed), preview(&e.inserted)),
                    }
                }
            };
            lines.push(format!("{}{} {:>3}  {}", "  ".repeat(depth), mark, node.seq, what));
            seqs.push(node.seq);
            let kids = &node.children;
            // the last child continues this line of history, so it is visited first and not indented
            for (n, k) in kids.iter().enumerate() {
                let is_main = n + 1 == kids.len();
                stack.push((*k, if is_main { depth } else { depth + 1 }));
            }
            // visit the main child before the side branches
            let m = stack.len();
            let take = kids.len();
            if take > 1 {
                let main = stack.remove(m - 1);
                stack.insert(m - take, main);
            }
        }
        (lines.join("\n"), seqs)
    }

    fn undo_goto(&mut self, doc: usize, seq: usize) {
        if let Some(cursor) = self.docs[doc].goto_seq(seq) {
            for w in &mut self.wins {
                if w.doc == doc {
                    w.cursor = cursor;
                }
            }
            self.cur_changed = true;
        }
        let (text, seqs) = self.undo_tree_text(doc);
        let at = self.active;
        let i = self.wins[at].doc;
        self.docs[i].kind = DocKind::UndoTree { doc, seqs: seqs.clone() };
        self.docs[i].fill(&text);
        if let Some(line) = seqs.iter().position(|s| *s == self.docs[doc].undo_seq()) {
            self.set_cursor_line(line);
        }
        for w in 0..self.wins.len() {
            if self.wins[w].doc == doc {
                let prev = self.active;
                self.active = w;
                self.clamp_cursor();
                self.ensure_visible();
                self.active = prev;
            }
        }
        self.set_message(format!("undo state {seq}"));
    }

    // ----- directory buffer -----

    /// Lists `dir` as text, one entry per line, directories first with a trailing slash.
    pub fn open_oil(&mut self, dir: &Path) {
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        match std::fs::read_dir(&dir) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name == ".git" {
                        continue;
                    }
                    if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        dirs.push(format!("{name}/"));
                    } else {
                        files.push(name);
                    }
                }
            }
            Err(e) => {
                self.error(format!("E484: Can't read {}: {e}", dir.display()));
                return;
            }
        }
        dirs.sort_by_key(|s| s.to_lowercase());
        files.sort_by_key(|s| s.to_lowercase());
        let entries: Vec<String> = dirs.into_iter().chain(files).collect();
        let shown = dir.strip_prefix(&self.tree.root).map(|p| p.to_path_buf()).unwrap_or_else(|_| dir.clone());
        let label = format!("oil:{}/", if shown.as_os_str().is_empty() { ".".to_string() } else { shown.to_string_lossy().to_string() });

        // one directory buffer is reused as the user walks through folders
        let existing = self.docs.iter().position(|d| matches!(d.kind, DocKind::Oil { .. }));
        let i = match existing {
            Some(i) => i,
            None => {
                self.docs.push(Document::new());
                self.docs.len() - 1
            }
        };
        let d = &mut self.docs[i];
        d.label = Some(label);
        d.kind = DocKind::Oil { dir: dir.clone(), entries: entries.clone() };
        d.fill(&entries.join("\n"));
        if self.wins[self.active].doc != i {
            self.switch_buffer(i);
        } else {
            self.set_cursor_line(0);
        }
        self.set_message("edit the names, then :w to apply");
    }

    fn cursor_to_entry(&mut self, name: &str) {
        let at = self.text().to_string().lines().position(|l| l == name);
        if let Some(line) = at {
            self.set_cursor_line(line);
        }
    }

    /// Renames, creates and deletes to make the directory match the buffer.
    /// Deleting needs `force`.
    pub(crate) fn apply_oil(&mut self, force: bool) {
        let doc = self.wins[self.active].doc;
        let DocKind::Oil { dir, entries } = self.docs[doc].kind.clone() else { return };
        let now: Vec<String> = self
            .text()
            .to_string()
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        let removed: Vec<&String> = entries.iter().filter(|e| !now.contains(e)).collect();
        let added: Vec<&String> = now.iter().filter(|n| !entries.contains(n)).collect();
        let renames = removed.len() == added.len();
        if !renames && !removed.is_empty() && !force {
            self.error(format!("{} to delete: add ! to apply (:w!)", removed.len()));
            return;
        }
        let (mut renamed, mut deleted, mut created) = (0, 0, 0);
        let mut problems = Vec::new();
        if renames {
            for (from, to) in removed.iter().zip(added.iter()) {
                let dest = dir.join(to.trim_end_matches('/'));
                // a rename would silently replace whatever is there
                if std::fs::symlink_metadata(&dest).is_ok() {
                    problems.push(format!("{from}: {to} exists already"));
                    continue;
                }
                match std::fs::rename(dir.join(from.trim_end_matches('/')), &dest) {
                    Ok(()) => renamed += 1,
                    Err(e) => problems.push(format!("{from}: {e}")),
                }
            }
        } else {
            for gone in &removed {
                let p = dir.join(gone.trim_end_matches('/'));
                // a directory goes only when it is empty; a file goes to the trash directory when there is one
                let r = if gone.ends_with('/') { std::fs::remove_dir(&p) } else { crate::fileio::remove_file_safely(&p).map(|_| ()) };
                match r {
                    Ok(()) => deleted += 1,
                    Err(e) => problems.push(format!("{gone}: {e}")),
                }
            }
            for new in &added {
                let p = dir.join(new.trim_end_matches('/'));
                let r = if new.ends_with('/') {
                    std::fs::create_dir_all(&p)
                } else {
                    p.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::File::create_new(&p).map(|_| ()))
                };
                match r {
                    Ok(()) => created += 1,
                    Err(e) => problems.push(format!("{new}: {e}")),
                }
            }
        }
        self.open_oil(&dir);
        let summary = format!("{renamed} renamed, {created} created, {deleted} deleted");
        match problems.first() {
            Some(first) => self.error(format!("{summary}; {first}")),
            None => self.set_message(summary),
        }
    }

    // ----- diagnostics -----

    /// Replaces the diagnostics of one file.
    pub fn set_diagnostics(&mut self, path: PathBuf, list: Vec<Diagnostic>) {
        if list.is_empty() {
            self.diags.remove(&path);
        } else {
            self.diags.insert(path, list);
        }
    }

    pub fn diagnostics_of(&self, doc: usize) -> &[Diagnostic] {
        self.docs[doc].path.as_ref().and_then(|p| self.diags.get(p)).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// (errors, warnings) of the current buffer.
    pub fn diagnostic_counts(&self) -> (usize, usize) {
        let list = self.diagnostics_of(self.wins[self.active].doc);
        let e = list.iter().filter(|d| d.severity == Severity::Error).count();
        let w = list.iter().filter(|d| d.severity == Severity::Warning).count();
        (e, w)
    }

    /// The worst problem on a line of a buffer.
    pub fn line_severity(&self, doc: usize, line: usize) -> Option<Severity> {
        self.diagnostics_of(doc).iter().filter(|d| d.line == line).map(|d| d.severity).min()
    }

    pub(crate) fn diag_message_at_cursor(&self) -> Option<(String, Severity)> {
        let line = self.text().line_of(self.cursor());
        let col = self.text().pos_of(self.cursor()).col;
        let list = self.diagnostics_of(self.wins[self.active].doc);
        let on_line: Vec<&Diagnostic> = list.iter().filter(|d| d.line == line).collect();
        let best = on_line.iter().find(|d| d.col <= col).or(on_line.first())?;
        let first = best.message.lines().next().unwrap_or("");
        Some((first.to_string(), best.severity))
    }

    /// Moves to the next (or previous) problem in this buffer, wrapping around.
    pub fn goto_diagnostic(&mut self, back: bool) {
        let doc = self.wins[self.active].doc;
        let mut list: Vec<Diagnostic> = self.diagnostics_of(doc).to_vec();
        if list.is_empty() {
            self.set_message("No diagnostics");
            return;
        }
        list.sort_by_key(|d| (d.line, d.col));
        let here = self.text().pos_of(self.cursor());
        let pos = (here.line, here.col);
        let pick = if back {
            list.iter().rev().find(|d| (d.line, d.col) < pos).or(list.last())
        } else {
            list.iter().find(|d| (d.line, d.col) > pos).or(list.first())
        };
        if let Some(d) = pick.cloned() {
            self.goto_line_col(d.line, d.col);
            let first = d.message.lines().next().unwrap_or("").to_string();
            let text = format!("{}: {}", d.severity.label(), first);
            if d.severity == Severity::Error {
                self.report_error(text);
            } else {
                self.set_message(text);
            }
        }
    }

    /// Lists the problems of every file as an output buffer.
    pub fn show_diagnostics(&mut self) {
        let mut files: Vec<(&PathBuf, &Vec<Diagnostic>)> = self.diags.iter().collect();
        files.sort_by(|a, b| a.0.cmp(b.0));
        let mut out = Vec::new();
        for (path, list) in files {
            let rel = path.strip_prefix(&self.tree.root).unwrap_or(path);
            let mut list = list.clone();
            list.sort_by_key(|d| (d.line, d.col));
            for d in list {
                let msg = d.message.lines().next().unwrap_or("");
                out.push(format!("{}:{}:{}: {}: {}", rel.display(), d.line + 1, d.col + 1, d.severity.label(), msg));
            }
        }
        if out.is_empty() {
            self.set_message("No diagnostics");
            return;
        }
        let text = out.join("\n");
        self.show_output("*diagnostics*", OutKind::Locations, Some("diag"), &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rustc_location() {
        assert_eq!(parse_location("  --> src/main.rs:12:5"), Some(("src/main.rs".into(), 12, 5)));
    }

    #[test]
    fn grep_location_with_text() {
        assert_eq!(parse_location("src/a.rs:7:3:fn main() {}"), Some(("src/a.rs".into(), 7, 3)));
        assert_eq!(parse_location("src/a.rs:7:fn main"), Some(("src/a.rs".into(), 7, 1)));
    }

    #[test]
    fn lines_without_a_location() {
        assert_eq!(parse_location("   Compiling oxidy v0.1.0"), None);
        assert_eq!(parse_location("error[E0382]: borrow of moved value"), None);
    }

    #[test]
    fn status_and_branch_lines() {
        assert_eq!(parse_status_path(" M src/main.rs"), Some("src/main.rs".into()));
        assert_eq!(parse_status_path("?? new.txt"), Some("new.txt".into()));
        assert_eq!(parse_status_path("R  old.rs -> new.rs"), Some("new.rs".into()));
        assert_eq!(parse_status_path("## main...origin/main"), None);
        assert_eq!(parse_branch("* main"), Some("main".into()));
        assert_eq!(parse_branch("  feature/x"), Some("feature/x".into()));
        assert_eq!(parse_branch("* (HEAD detached at abc)"), None);
    }
}

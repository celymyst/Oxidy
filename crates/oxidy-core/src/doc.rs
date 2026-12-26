//! A document: text, undo history, file association and change log.

use crate::text::{Pos, Text};
use crate::undo::{Edit, UndoTree};
use std::io;
use std::path::{Path, PathBuf};

/// A change in terms of positions, for syntax highlighting and language servers.
#[derive(Clone, Debug)]
pub struct TextChange {
    pub start: Pos,
    /// End of the removed range, measured in the text before the change.
    pub old_end: Pos,
    pub removed: String,
    pub inserted: String,
}

struct Tx {
    edits: Vec<Edit>,
    before: usize,
}

/// What a buffer holds besides a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocKind {
    File,
    /// Output of a command. The kind says what Enter does on a line.
    Output(OutKind),
    /// The undo tree of buffer `doc`. `seqs[line]` is the state a line stands for.
    UndoTree { doc: usize, seqs: Vec<usize> },
    /// A directory as editable text. `entries` is what was listed.
    Oil { dir: PathBuf, entries: Vec<String> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutKind {
    /// Lines like `path:line:col: text`.
    Locations,
    /// `git status --short` lines.
    GitStatus,
    /// `git branch` lines.
    Branches,
    /// Numbered code actions; Enter applies the one under the cursor.
    Actions,
    Plain,
}

pub struct Document {
    pub text: Text,
    pub kind: DocKind,
    /// Edits are refused and `blocked` is set instead.
    pub readonly: bool,
    pub blocked: bool,
    /// The Ex line that `r` runs again in an output buffer.
    pub rerun: Option<String>,
    pub path: Option<PathBuf>,
    pub version: u64,
    pub final_newline: bool,
    pub crlf: bool,
    /// Shown instead of the file name, for buffers like `*scratch*`.
    pub label: Option<String>,
    /// Where the cursor and top line were when a window last left this buffer.
    pub last_cursor: usize,
    pub last_top: usize,
    tree: UndoTree,
    tx: Option<Tx>,
    /// While set, `commit_tx` leaves the transaction open so several commands make one undo step.
    pub(crate) hold: bool,
    saved: usize,
    changes: Vec<TextChange>,
}

impl Document {
    pub fn new() -> Self {
        Self::from_str("")
    }

    pub fn from_str(s: &str) -> Self {
        let crlf = s.contains("\r\n");
        let mut s = if crlf { s.replace("\r\n", "\n") } else { s.to_string() };
        let final_newline = s.ends_with('\n') || s.is_empty();
        if s.ends_with('\n') {
            s.pop();
        }
        Self {
            text: Text::new(&s),
            kind: DocKind::File,
            readonly: false,
            blocked: false,
            rerun: None,
            path: None,
            version: 0,
            final_newline,
            crlf,
            label: None,
            last_cursor: 0,
            last_top: 0,
            tree: UndoTree::new(),
            tx: None,
            hold: false,
            saved: 0,
            changes: Vec::new(),
        }
    }

    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let mut doc = match std::fs::read(path) {
            Ok(bytes) => Self::from_str(&String::from_utf8_lossy(&bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::new(),
            Err(e) => return Err(e),
        };
        doc.path = Some(path.to_path_buf());
        Ok(doc)
    }

    /// The whole text as it would be written to disk.
    pub fn to_file_string(&self) -> String {
        let mut s = self.text.to_string();
        if self.final_newline {
            s.push('\n');
        }
        if self.crlf {
            s = s.replace('\n', "\r\n");
        }
        s
    }

    pub fn save(&mut self) -> io::Result<()> {
        let path = self.path.clone().ok_or_else(|| io::Error::other("No file name"))?;
        self.save_as(path)
    }

    pub fn save_as(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        std::fs::write(path.as_ref(), self.to_file_string())?;
        self.path = Some(path.as_ref().to_path_buf());
        self.saved = self.tree.cur;
        Ok(())
    }

    pub fn name(&self) -> String {
        if let Some(l) = &self.label {
            return l.clone();
        }
        match &self.path {
            Some(p) => p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            None => "[No Name]".to_string(),
        }
    }

    pub fn is_modified(&self) -> bool {
        self.tree.cur != self.saved || self.tx.as_ref().is_some_and(|t| !t.edits.is_empty())
    }

    /// Replaces the whole text without an undo step. For buffers the editor fills itself.
    pub fn fill(&mut self, s: &str) {
        let s = s.strip_suffix('\n').unwrap_or(s);
        self.text = Text::new(s);
        self.final_newline = true;
        self.tree = UndoTree::new();
        self.tx = None;
        self.saved = 0;
        self.changes.clear();
        self.version += 1;
    }

    /// Adds text at the end without an undo step. For buffers the editor fills itself.
    pub fn append_raw(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let end = self.text.len_chars();
        self.text.insert(end, s);
        self.version += 1;
    }

    /// Apply a replacement and record it in the open transaction.
    pub fn replace(&mut self, start: usize, end: usize, with: &str) {
        if self.readonly {
            self.blocked = true;
            return;
        }
        let end = end.min(self.text.len_chars());
        let start = start.min(end);
        if start == end && with.is_empty() {
            return;
        }
        let removed = self.raw_apply(start, end, with);
        let edit = Edit { at: start, removed, inserted: with.to_string() };
        match &mut self.tx {
            Some(tx) => push_merged(&mut tx.edits, edit),
            None => {
                let after = start + with.chars().count();
                self.tree.push(vec![edit], start, after);
            }
        }
    }

    pub fn insert(&mut self, at: usize, s: &str) {
        self.replace(at, at, s);
    }

    pub fn delete(&mut self, start: usize, end: usize) -> String {
        let end = end.min(self.text.len_chars());
        let removed = self.text.slice(start, end);
        self.replace(start, end, "");
        removed
    }

    pub fn begin_tx(&mut self, cursor: usize) {
        if self.tx.is_none() {
            self.tx = Some(Tx { edits: Vec::new(), before: cursor });
        }
    }

    /// Moves the cursor that undo returns to, while the transaction has no
    /// edits yet. Vim records it at the first change, not at the keystroke.
    pub fn retarget_tx(&mut self, cursor: usize) {
        if let Some(tx) = &mut self.tx {
            if tx.edits.is_empty() {
                tx.before = cursor;
            }
        }
    }

    pub fn in_tx(&self) -> bool {
        self.tx.is_some()
    }

    /// Close the open transaction. Returns true if it held any edits.
    pub fn commit_tx(&mut self, cursor: usize) -> bool {
        if self.hold {
            return false;
        }
        match self.tx.take() {
            Some(tx) if !tx.edits.is_empty() => {
                self.tree.push(tx.edits, tx.before, cursor);
                true
            }
            _ => false,
        }
    }

    fn raw_apply(&mut self, start: usize, end: usize, with: &str) -> String {
        let start_pos = self.text.pos_of(start);
        let old_end = self.text.pos_of(end);
        let removed = self.text.slice(start, end);
        self.text.remove(start, end);
        self.text.insert(start, with);
        self.version += 1;
        self.changes.push(TextChange {
            start: start_pos,
            old_end,
            removed: removed.clone(),
            inserted: with.to_string(),
        });
        removed
    }

    fn revert(&mut self, id: usize) -> usize {
        let edits = std::mem::take(&mut self.tree.nodes[id].edits);
        for e in edits.iter().rev() {
            let len = e.inserted.chars().count();
            self.raw_apply(e.at, e.at + len, &e.removed);
        }
        self.tree.nodes[id].edits = edits;
        self.tree.nodes[id].before
    }

    fn reapply(&mut self, id: usize) -> usize {
        let edits = std::mem::take(&mut self.tree.nodes[id].edits);
        for e in edits.iter() {
            let len = e.removed.chars().count();
            self.raw_apply(e.at, e.at + len, &e.inserted);
        }
        self.tree.nodes[id].edits = edits;
        self.tree.nodes[id].after
    }

    /// Undo one step. Returns the cursor index to restore.
    pub fn undo(&mut self) -> Option<usize> {
        self.commit_tx(0);
        let id = self.tree.cur;
        if id == 0 {
            return None;
        }
        let cursor = self.revert(id);
        let parent = self.tree.nodes[id].parent;
        self.tree.hint[parent] = Some(id);
        self.tree.cur = parent;
        Some(cursor)
    }

    pub fn redo(&mut self) -> Option<usize> {
        self.commit_tx(0);
        let id = self.tree.redo_target()?;
        let cursor = self.reapply(id);
        self.tree.cur = id;
        Some(cursor)
    }

    /// Move to the state after change number `seq` (0 is the original text).
    pub fn goto_seq(&mut self, seq: usize) -> Option<usize> {
        self.commit_tx(0);
        if seq >= self.tree.nodes.len() {
            return None;
        }
        let (undo, redo) = self.tree.path_to(seq);
        let mut cursor = None;
        for id in undo {
            cursor = Some(self.revert(id));
            self.tree.cur = self.tree.nodes[id].parent;
        }
        for id in redo {
            cursor = Some(self.reapply(id));
            self.tree.cur = id;
        }
        cursor
    }

    pub fn undo_seq(&self) -> usize {
        self.tree.cur
    }

    pub fn undo_seq_max(&self) -> usize {
        self.tree.nodes.len() - 1
    }

    pub fn undo_tree(&self) -> &UndoTree {
        &self.tree
    }

    pub fn drain_changes(&mut self) -> Vec<TextChange> {
        std::mem::take(&mut self.changes)
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

fn push_merged(edits: &mut Vec<Edit>, edit: Edit) {
    if let Some(last) = edits.last_mut() {
        if last.removed.is_empty()
            && edit.removed.is_empty()
            && edit.at == last.at + last.inserted.chars().count()
        {
            last.inserted.push_str(&edit.inserted);
            return;
        }
    }
    edits.push(edit);
}

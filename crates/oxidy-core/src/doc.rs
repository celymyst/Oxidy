//! A document: text, undo history, file association and change log.

use crate::fileio::{self, Disk, DiskStamp, Encoding};
use crate::text::{Pos, Text};
use crate::undo::{Edit, UndoTree};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Why a buffer could not be written.
#[derive(Debug)]
pub enum SaveError {
    NoName,
    /// The file cannot be written back without changing bytes the user did not touch.
    Protected(String),
    /// The text has a character the file's encoding cannot hold.
    Encoding(String),
    /// The file on disk is not what this buffer was read from.
    Changed,
    /// `:w other` where `other` already exists.
    Exists,
    Io(io::Error),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::NoName => write!(f, "E32: No file name"),
            SaveError::Protected(r) => write!(f, "E45: not written, this is a {r}"),
            SaveError::Encoding(m) => write!(f, "{m}"),
            SaveError::Changed => write!(f, "E13: the file changed on disk after it was read (:w! overwrites it, :e! reads it again)"),
            SaveError::Exists => write!(f, "E13: File exists (add ! to override)"),
            SaveError::Io(e) => write!(f, "E212: Can't write: {e}"),
        }
    }
}

impl std::error::Error for SaveError {}

impl From<io::Error> for SaveError {
    fn from(e: io::Error) -> Self {
        SaveError::Io(e)
    }
}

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
    /// Entries of `:recover`; Enter opens the one under the cursor.
    Recover,
    /// The command list; Enter runs the command on the line.
    Commands,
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
    /// Keys that mean something in this buffer only, each with the Ex line it runs. Views use
    /// it; a script adds to it.
    pub keymap: Vec<(crate::key::KeyEvent, String)>,
    pub path: Option<PathBuf>,
    pub version: u64,
    pub final_newline: bool,
    /// Every line break in the file was CRLF. A file that mixes both keeps its `\r` in the
    /// text instead, so nothing changes on write.
    pub crlf: bool,
    /// The file was one empty line, as opposed to no bytes at all.
    pub blank_line: bool,
    pub enc: Encoding,
    /// Set when the file cannot be written back unchanged. Saving is refused and the
    /// buffer is read-only.
    pub protect: Option<String>,
    /// What the file on disk was the last time this buffer read or wrote it.
    pub disk: Disk,
    /// Set when the file changed on disk while the buffer has edits of its own.
    pub conflict: bool,
    /// A number that stays with the buffer when others are closed.
    pub id: u64,
    /// Shown instead of the file name, for buffers like `*scratch*`.
    pub label: Option<String>,
    /// Where the cursor and top line were when a window last left this buffer.
    pub last_cursor: usize,
    pub last_top: usize,
    /// Lowercase and special marks as char indexes. Every change to the text moves them, so a
    /// mark stays on the text it was set on.
    pub marks: std::collections::HashMap<char, usize>,
    /// Options set on this buffer with `:set`. They win over the language and the global ones.
    pub local: crate::bindings::LocalOpts,
    /// Recent replacements as (version after, start, end, new length), so that positions held
    /// elsewhere (extra cursors) can be moved along with later edits.
    shifts: std::collections::VecDeque<(u64, usize, usize, usize)>,
    /// Positions from versions older than this cannot be moved any more.
    shift_floor: u64,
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
        let (text, crlf, final_newline, blank_line) = split_text(s);
        Self {
            text: Text::new(&text),
            kind: DocKind::File,
            readonly: false,
            blocked: false,
            rerun: None,
            keymap: Vec::new(),
            path: None,
            version: 0,
            final_newline,
            crlf,
            blank_line,
            enc: Encoding::Utf8,
            protect: None,
            disk: Disk::None,
            conflict: false,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            label: None,
            last_cursor: 0,
            last_top: 0,
            tree: UndoTree::new(),
            tx: None,
            hold: false,
            saved: 0,
            marks: std::collections::HashMap::new(),
            local: Default::default(),
            shifts: std::collections::VecDeque::new(),
            shift_floor: 0,
            changes: Vec::new(),
        }
    }

    /// A document with the contents of a file, however its bytes are encoded.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let dec = fileio::decode(bytes);
        let mut doc = Self::from_str(&dec.text);
        doc.enc = dec.enc;
        doc.readonly = dec.protect.is_some();
        doc.protect = dec.protect;
        doc
    }

    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let mut doc = match fileio::read_with_stamp(path)? {
            Some((bytes, stamp)) => {
                let mut d = Self::from_bytes(&bytes);
                d.disk = Disk::Present(stamp);
                d
            }
            None => {
                let mut d = Self::new();
                d.disk = Disk::Missing;
                d
            }
        };
        doc.path = Some(path.to_path_buf());
        Ok(doc)
    }

    /// The whole text as it would be written to disk, before encoding.
    pub fn to_file_string(&self) -> String {
        let mut s = self.text.to_string();
        if s.is_empty() && !self.blank_line {
            return s;
        }
        if self.final_newline {
            s.push('\n');
        }
        if self.crlf {
            s = s.replace('\n', "\r\n");
        }
        s
    }

    /// The bytes that would be written. Fails when the encoding cannot hold the text.
    pub fn to_file_bytes(&self) -> Result<Vec<u8>, String> {
        fileio::encode(&self.to_file_string(), self.enc)
    }

    pub fn save(&mut self) -> Result<(), SaveError> {
        let path = self.path.clone().ok_or(SaveError::NoName)?;
        self.write_to(path, false)
    }

    /// Writes even when the file changed on disk or is marked read-only.
    pub fn save_force(&mut self) -> Result<(), SaveError> {
        let path = self.path.clone().ok_or(SaveError::NoName)?;
        self.write_to(path, true)
    }

    pub fn save_as(&mut self, path: impl AsRef<Path>, force: bool) -> Result<(), SaveError> {
        self.write_to(path.as_ref().to_path_buf(), force)
    }

    fn write_to(&mut self, path: PathBuf, force: bool) -> Result<(), SaveError> {
        if let Some(reason) = &self.protect {
            return Err(SaveError::Protected(reason.clone()));
        }
        let bytes = self.to_file_bytes().map_err(SaveError::Encoding)?;
        if !force {
            let same = self.path.as_deref() == Some(path.as_path());
            let now = fileio::read_with_stamp(&path)?.map(|(_, stamp)| stamp);
            match (same, self.disk, now) {
                (true, Disk::Present(was), Some(now)) if now.hash != was.hash || now.len != was.len => return Err(SaveError::Changed),
                (true, Disk::Missing, Some(_)) => return Err(SaveError::Changed),
                (false, _, Some(_)) => return Err(SaveError::Exists),
                _ => {}
            }
        }
        fileio::write_file(&path, &bytes, force)?;
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        self.disk = Disk::Present(DiskStamp::of(&bytes, mtime));
        self.path = Some(path);
        self.saved = self.tree.cur;
        self.conflict = false;
        Ok(())
    }

    /// Takes the contents of the file as they are on disk. The change is one undo step,
    /// so a reload that threw away edits can be undone. Returns true when the text changed.
    pub fn reload_from(&mut self, bytes: &[u8], stamp: DiskStamp) -> bool {
        let changed = self.replace_with(bytes);
        self.disk = Disk::Present(stamp);
        self.saved = self.tree.cur;
        self.conflict = false;
        changed
    }

    /// Replaces the text with the contents of `bytes` as one undo step, keeping what is
    /// common at both ends so the cursor and the language server see a small change.
    /// The buffer's idea of the file on disk does not change. Returns true when the text changed.
    pub fn replace_with(&mut self, bytes: &[u8]) -> bool {
        self.commit_tx(0);
        let dec = fileio::decode(bytes);
        let (text, crlf, final_newline, blank_line) = split_text(&dec.text);
        let old = self.text.to_string();
        let changed = old != text;
        if changed {
            let a: Vec<char> = old.chars().collect();
            let b: Vec<char> = text.chars().collect();
            let mut pre = 0;
            while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
                pre += 1;
            }
            let mut suf = 0;
            while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
                suf += 1;
            }
            let inserted: String = b[pre..b.len() - suf].iter().collect();
            let removed = self.raw_apply(pre, a.len() - suf, &inserted);
            let after = pre + inserted.chars().count();
            self.tree.push(vec![Edit { at: pre, removed, inserted }], pre, after);
        }
        self.crlf = crlf;
        self.final_newline = final_newline;
        self.blank_line = blank_line;
        self.enc = dec.enc;
        self.readonly = dec.protect.is_some();
        self.protect = dec.protect;
        changed
    }

    /// True when this buffer has work that the recovery journal should keep.
    pub fn needs_journal(&self) -> bool {
        matches!(self.kind, DocKind::File)
            && self.protect.is_none()
            && self.is_modified()
            && (self.path.is_some() || self.text.len_chars() > 0)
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

    /// Counts the buffer as changed without a text edit, for a new encoding or line break.
    pub fn mark_modified(&mut self) {
        self.saved = usize::MAX;
        self.version += 1;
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
        self.marks.clear();
        self.version += 1;
        self.shifts.clear();
        self.shift_floor = self.version;
    }

    /// Where a position held at `version` is now. `None` when the text was replaced as a whole
    /// or the edits since are no longer remembered.
    pub fn map_since(&self, version: u64, idx: usize) -> Option<usize> {
        self.map_since_with(version, idx, false)
    }

    /// Like `map_since`. A position that text is added at stays in front of it, or with
    /// `after` moves behind it: the end of a range that grows when typing at its end.
    pub fn map_since_with(&self, version: u64, mut idx: usize, after: bool) -> Option<usize> {
        if version < self.shift_floor {
            return None;
        }
        for &(v, start, end, new_len) in &self.shifts {
            if v <= version {
                continue;
            }
            if start == end {
                // text added at the cursor goes after it, so a cursor keeps its place
                if idx > start || (after && idx == start) {
                    idx += new_len;
                }
            } else if idx >= end {
                idx = idx - (end - start) + new_len;
            } else if idx > start {
                idx = start;
            }
        }
        Some(idx)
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

    /// Moves marks for the replacement of `start..end` by `new_len` chars. A mark after the
    /// change moves with the text; one inside the replaced part goes to its start.
    fn shift_marks(&mut self, start: usize, end: usize, new_len: usize) {
        for idx in self.marks.values_mut() {
            if *idx >= end {
                *idx = *idx - (end - start) + new_len;
            } else if *idx > start {
                *idx = start;
            }
        }
    }

    fn raw_apply(&mut self, start: usize, end: usize, with: &str) -> String {
        let start_pos = self.text.pos_of(start);
        let removed = self.text.slice(start, end);
        // where the removed text ends follows from the text itself: no second look-up in the rope
        let old_end = end_of(start_pos, &removed);
        debug_assert_eq!(old_end, self.text.pos_of(end), "end of the removed text");
        self.text.remove(start, end);
        self.text.insert(start, with);
        // only the part that really differs moves marks and cursors: a line rewritten with one
        // word changed leaves everything else where it was
        let new_len = with.chars().count();
        let (prefix, suffix) = common_ends(&removed, with);
        let (s0, e0, n0) = (start + prefix, end - suffix, new_len - prefix - suffix);
        self.shift_marks(s0, e0, n0);
        self.version += 1;
        self.shifts.push_back((self.version, s0, e0, n0));
        if self.shifts.len() > 1024 {
            if let Some((v, ..)) = self.shifts.pop_front() {
                self.shift_floor = v;
            }
        }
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

/// Splits file text into what the buffer holds and the facts needed to write it back:
/// whether every line break was CRLF, whether the text ended with one, and whether the
/// whole file was a single empty line.
fn split_text(s: &str) -> (String, bool, bool, bool) {
    let newlines = s.matches('\n').count();
    let crlf = newlines > 0 && s.matches("\r\n").count() == newlines;
    let mut text = if crlf { s.replace("\r\n", "\n") } else { s.to_string() };
    let final_newline = text.ends_with('\n') || text.is_empty();
    let blank_line = text == "\n";
    if text.ends_with('\n') {
        text.pop();
    }
    (text, crlf, final_newline, blank_line)
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

/// Where text that starts at `start` ends.
fn end_of(start: Pos, s: &str) -> Pos {
    let chars = |t: &str| if t.is_ascii() { t.len() } else { t.chars().count() };
    match s.rfind('\n') {
        None => Pos { line: start.line, col: start.col + chars(s) },
        Some(i) => Pos { line: start.line + s.matches('\n').count(), col: chars(&s[i + 1..]) },
    }
}

/// How many chars two strings share at the start, and then at the end of what is left.
fn common_ends(a: &str, b: &str) -> (usize, usize) {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let mut p = ab.iter().zip(bb).take_while(|(x, y)| x == y).count();
    while p > 0 && !(a.is_char_boundary(p) && b.is_char_boundary(p)) {
        p -= 1;
    }
    let mut s = ab[p..].iter().rev().zip(bb[p..].iter().rev()).take_while(|(x, y)| x == y).count();
    while s > 0 && !(a.is_char_boundary(a.len() - s) && b.is_char_boundary(b.len() - s)) {
        s -= 1;
    }
    (a[..p].chars().count(), a[a.len() - s..].chars().count())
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

#[cfg(test)]
mod apply_tests {
    use super::*;

    /// What the edit code did before: char vectors for both strings.
    fn common_ends_by_chars(a: &str, b: &str) -> (usize, usize) {
        let (old, new): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        let prefix = old.iter().zip(&new).take_while(|(x, y)| x == y).count();
        let suffix = old[prefix..].iter().rev().zip(new[prefix..].iter().rev()).take_while(|(x, y)| x == y).count();
        (prefix, suffix)
    }

    #[test]
    fn the_shared_ends_of_two_strings_match_the_char_by_char_answer() {
        let pieces = ["a", "b", "é", "è", "漢", "字", "\n", " ", "ab", "ée", "😀", "ß"];
        let mut x = 0x2545F4914F6CDD1Du64;
        let mut next = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % n as u64) as usize
        };
        for _ in 0..20000 {
            let mut a = String::new();
            let mut b = String::new();
            for _ in 0..next(7) {
                a.push_str(pieces[next(pieces.len())]);
            }
            for _ in 0..next(7) {
                b.push_str(pieces[next(pieces.len())]);
            }
            if next(2) == 0 {
                // make them share a lot at both ends
                let ac: Vec<char> = a.chars().collect();
                let pre: String = ac[..next(ac.len() + 1)].iter().collect();
                let suf: String = ac[next(ac.len() + 1)..].iter().collect();
                b = format!("{pre}{b}{suf}");
            }
            assert_eq!(common_ends(&a, &b), common_ends_by_chars(&a, &b), "{a:?} vs {b:?}");
        }
    }

    #[test]
    fn the_end_of_inserted_text_is_found_without_the_rope() {
        let p = Pos { line: 3, col: 4 };
        assert_eq!(end_of(p, ""), p);
        assert_eq!(end_of(p, "abc"), Pos { line: 3, col: 7 });
        assert_eq!(end_of(p, "é漢"), Pos { line: 3, col: 6 });
        assert_eq!(end_of(p, "a\nbc"), Pos { line: 4, col: 2 });
        assert_eq!(end_of(p, "a\n\n"), Pos { line: 5, col: 0 });
    }
}

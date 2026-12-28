//! The editor: documents, a window, modal state and key handling.

use crate::cmd::*;
use crate::complete::CompCycle;
use crate::doc::Document;
use crate::layout::Layout;
use crate::shell::Geometry;
use crate::tree::FileTree;
use crate::key::{Key, KeyEvent};
use crate::motion::{self, FindState, MKind, MotionOut, Want};
use crate::register::{Reg, Registers};
use crate::search::Search;
use crate::text::{Pos, Text};
use crate::textobj::Region;
use crate::vim::Parser;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmdlineKind {
    Ex,
    SearchFwd,
    SearchBack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Replace,
    Visual(VKind),
    Cmdline(CmdlineKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorStyle {
    Block,
    Bar,
    Underline,
}

/// What each cursor yanked at once, and the text that the register holds for it.
#[derive(Clone, Debug)]
pub(crate) struct MultiReg {
    pub joined: String,
    pub pieces: Vec<Reg>,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub tab_width: usize,
    pub shift_width: usize,
    pub expand_tab: bool,
    pub autoindent: bool,
    pub smart_indent: bool,
    pub ignorecase: bool,
    pub smartcase: bool,
    pub wrapscan: bool,
    pub scrolloff: usize,
    /// Line numbers in the gutter.
    pub number: bool,
    /// Distance from the cursor line instead of the line number.
    pub relative_number: bool,
    /// Yank, delete and paste with the system clipboard when no register is named
    /// (`:set clipboard=unnamedplus`).
    pub clipboard: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            tab_width: 4,
            shift_width: 4,
            expand_tab: true,
            autoindent: true,
            smart_indent: true,
            ignorecase: true,
            smartcase: true,
            wrapscan: true,
            scrolloff: 4,
            number: true,
            relative_number: true,
            clipboard: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Window {
    pub doc: usize,
    pub cursor: usize,
    pub want: usize,
    pub top: usize,
    pub left: usize,
    pub height: usize,
    pub width: usize,
    /// More cursors besides `cursor`, as character indexes in ascending order.
    pub extra: Vec<usize>,
}

impl Window {
    pub fn new(doc: usize) -> Self {
        Self { doc, cursor: 0, want: 0, top: 0, left: 0, height: 24, width: 80, extra: Vec::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    pub error: bool,
}

/// Things the editor asks its host to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Quit { force: bool },
    Saved(usize),
    Open(String),
    /// An Ex command the core does not know; the host may handle it.
    Ex(String),
    /// A file was read into a new buffer, with the index of that buffer. Opening a file that
    /// is already loaded does not send it.
    Opened(usize),
}

#[derive(Clone, Debug)]
pub(crate) struct BlockIns {
    pub first: usize,
    pub last: usize,
    pub col: usize,
    pub append: bool,
    pub eol: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct InsertState {
    pub start: usize,
    pub count: usize,
    pub opened: Option<String>,
    pub block: Option<BlockIns>,
    pub replaced: Vec<(usize, Option<char>)>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape {
    pub kind: VKind,
    pub lines: usize,
    pub cols: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct DotRec {
    pub cmd: Cmd,
    pub typed: Vec<KeyEvent>,
    pub shape: Option<Shape>,
}

pub struct Editor {
    pub docs: Vec<Document>,
    pub wins: Vec<Window>,
    pub active: usize,
    pub mode: Mode,
    pub opts: Options,
    pub regs: Registers,
    pub search: Search,
    pub msg: Option<Message>,
    pub cmdline: String,
    pub cmdline_cursor: usize,
    pub(crate) effects: VecDeque<Effect>,
    pub(crate) parser: Parser,
    pub(crate) visual_anchor: usize,
    pub(crate) visual_eol: bool,
    pub(crate) last_visual: Option<(usize, usize, VKind, bool)>,
    pub(crate) insert: Option<InsertState>,
    pub(crate) insert_reg_pending: bool,
    pub(crate) last_find: Option<FindState>,
    pub(crate) marks: HashMap<char, Pos>,
    pub(crate) dot: Option<DotRec>,
    pub(crate) replaying: bool,
    /// While a multi-cursor yank runs, what each cursor yanked.
    pub(crate) yank_log: Option<Vec<Reg>>,
    pub(crate) multi_reg: Option<MultiReg>,
    clipboard: Option<Box<dyn crate::register::Clipboard>>,
    /// What this editor last put on the clipboard, with the register it came from.
    clip_pushed: Option<(String, Reg)>,
    /// An operator waiting for the pattern of `d/pattern`.
    pub(crate) search_op: Option<crate::ops::SearchOp>,
    /// The pattern the last operator search used, for `.`.
    pub(crate) dot_search: Option<String>,
    /// True while a command runs once per cursor.
    pub(crate) in_multi: bool,
    /// Window, buffer and version the extra cursors were placed for.
    pub(crate) extra_stamp: Option<(usize, usize, u64)>,
    pub(crate) cur_cmd: Option<Cmd>,
    pub(crate) cur_typed: Vec<KeyEvent>,
    pub(crate) cur_changed: bool,
    pub(crate) cur_shape: Option<Shape>,
    pub(crate) macro_rec: Option<(char, Vec<KeyEvent>)>,
    pub(crate) macros: HashMap<char, Vec<KeyEvent>>,
    pub(crate) last_macro: Option<char>,
    pub(crate) playing: usize,
    pub(crate) failed: bool,
    pub(crate) last_insert: String,
    pub(crate) cmdline_return: Mode,
    pub(crate) ex_history: Vec<String>,
    pub(crate) hist_pos: Option<usize>,
    pub(crate) last_ex: String,
    pub(crate) layout: Layout,
    pub(crate) geo: Geometry,
    pub(crate) area: (usize, usize),
    pub tree: FileTree,
    pub(crate) tree_g: bool,
    pub(crate) diags: crate::ide::Diagnostics,
    /// The buffer `:cnext` walks and the line it last used.
    pub(crate) qf_doc: Option<usize>,
    pub(crate) qf_line: Option<usize>,
    /// Keys typed after the leader so far; `Some` while the leader is open.
    pub(crate) leader: Option<Vec<char>>,
    /// The leader bindings: the standard ones and what the config changed.
    pub(crate) leader_tree: crate::leader::Tree,
    /// Key maps from the config.
    pub(crate) maps: Vec<crate::bindings::KeyMap>,
    /// Keys of one kind of view from the config.
    pub(crate) view_maps: Vec<crate::bindings::ViewMap>,
    /// Keys typed in Normal or Visual mode that start a map and wait for the rest.
    pub(crate) map_held: Vec<KeyEvent>,
    /// Characters typed in Insert mode that start a map. They are in the text already and are
    /// taken out again when the map completes.
    pub(crate) map_typed: Vec<KeyEvent>,
    /// Above zero while the keys of a map run, so that they are not mapped again.
    pub(crate) mapping: usize,
    /// Options per language, from the config.
    pub(crate) lang_opts: crate::bindings::LangOpts,
    /// A write that waits for the host to format the buffer: buffer, quit afterwards, force.
    pub(crate) fmt_wait: Option<(usize, bool, bool, Option<std::path::PathBuf>)>,
    pub(crate) ctrl_w: bool,
    pub(crate) bracket: Option<char>,
    pub(crate) comp: Option<CompCycle>,
    /// Project file list for `:find`, read once per command-line session.
    pub(crate) files_cache: std::cell::RefCell<Option<Vec<String>>>,
    /// After Ctrl-o in insert mode: go back to insert once one command ran.
    pub(crate) insert_once: Option<OnceState>,
    pub(crate) menu: Option<crate::assist::Menu>,
    pub(crate) snip: Option<crate::snipsession::SnipSession>,
    pub(crate) activity: String,
    pub(crate) popup: Option<Vec<String>>,
    /// A language server serves the active file.
    pub(crate) assist: bool,
    /// A `complete` request is out and has not been answered.
    pub(crate) complete_pending: bool,
    /// Copies of unsaved buffers, when the host gave the editor a place for them.
    pub(crate) journal: Option<crate::recovery::Journal>,
    /// When the open files were last compared with the disk.
    pub(crate) disk_check: Option<std::time::Instant>,
    /// How many `begin_group` calls are open.
    pub(crate) group_depth: usize,
    /// Keys typed since `:describe-key`, while it waits for the key to describe.
    pub(crate) describing: Option<Vec<KeyEvent>>,
    /// The mode `:describe-key` looks the keys up in: n, v or i.
    pub(crate) describe_mode: &'static str,
    /// Commands the host and its scripts add to the built-in ones, for `:commands` and `:help`.
    pub(crate) host_cmds: Vec<crate::registry::CmdInfo>,
    /// The names among them that run in a script and are sent to the host whole.
    pub(crate) script_names: std::collections::HashSet<String>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct OnceState {
    /// The cursor was past the last character when Ctrl-o was pressed.
    pub at_eol: bool,
    pub armed: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Self {
        Self::with_doc(Document::new())
    }

    pub fn from_text(s: &str) -> Self {
        Self::with_doc(Document::from_str(s))
    }

    pub fn with_doc(doc: Document) -> Self {
        Self {
            docs: vec![doc],
            wins: vec![Window::new(0)],
            active: 0,
            mode: Mode::Normal,
            opts: Options::default(),
            regs: Registers::default(),
            search: Search::default(),
            msg: None,
            cmdline: String::new(),
            cmdline_cursor: 0,
            effects: VecDeque::new(),
            parser: Parser::default(),
            visual_anchor: 0,
            visual_eol: false,
            last_visual: None,
            insert: None,
            insert_reg_pending: false,
            last_find: None,
            marks: HashMap::new(),
            dot: None,
            replaying: false,
            yank_log: None,
            multi_reg: None,
            clipboard: None,
            clip_pushed: None,
            search_op: None,
            dot_search: None,
            in_multi: false,
            extra_stamp: None,
            cur_cmd: None,
            cur_typed: Vec::new(),
            cur_changed: false,
            cur_shape: None,
            macro_rec: None,
            macros: HashMap::new(),
            last_macro: None,
            playing: 0,
            failed: false,
            last_insert: String::new(),
            cmdline_return: Mode::Normal,
            ex_history: Vec::new(),
            hist_pos: None,
            last_ex: String::new(),
            layout: Layout::Leaf(0),
            geo: Geometry::default(),
            area: (0, 0),
            tree: FileTree::new(std::env::current_dir().unwrap_or_else(|_| ".".into())),
            tree_g: false,
            diags: Default::default(),
            qf_doc: None,
            qf_line: None,
            leader: None,
            leader_tree: crate::leader::Tree::standard(),
            maps: Vec::new(),
            view_maps: Vec::new(),
            map_held: Vec::new(),
            map_typed: Vec::new(),
            mapping: 0,
            lang_opts: Default::default(),
            fmt_wait: None,
            ctrl_w: false,
            bracket: None,
            comp: None,
            files_cache: std::cell::RefCell::new(None),
            insert_once: None,
            menu: None,
            snip: None,
            activity: String::new(),
            popup: None,
            assist: false,
            complete_pending: false,
            journal: None,
            disk_check: None,
            group_depth: 0,
            describing: None,
            describe_mode: "n",
            host_cmds: Vec::new(),
            script_names: std::collections::HashSet::new(),
        }
    }

    /// Open a file into the active window.
    pub fn open(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        let doc = Document::open(path)?;
        self.show(doc);
        Ok(())
    }

    /// Like `open`, but a missing file becomes an empty document that is
    /// created on the first write.
    pub fn open_or_new(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        let is_new = matches!(std::fs::metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound);
        let doc = Document::open(path)?;
        self.show(doc);
        if is_new {
            self.set_message(format!("\"{}\" [New]", path.display()));
        }
        Ok(())
    }

    fn show(&mut self, doc: Document) {
        self.show_or_reuse(doc);
    }

    // ----- accessors -----

    pub fn w(&self) -> &Window {
        &self.wins[self.active]
    }

    pub(crate) fn w_mut(&mut self) -> &mut Window {
        let a = self.active;
        &mut self.wins[a]
    }

    pub fn doc(&self) -> &Document {
        &self.docs[self.wins[self.active].doc]
    }

    pub fn doc_mut(&mut self) -> &mut Document {
        let d = self.wins[self.active].doc;
        &mut self.docs[d]
    }

    pub fn text(&self) -> &Text {
        &self.doc().text
    }

    pub fn cursor(&self) -> usize {
        self.w().cursor
    }

    pub fn cursor_pos(&self) -> Pos {
        self.text().pos_of(self.cursor())
    }

    pub fn set_cursor(&mut self, idx: usize) {
        let idx = idx.min(self.text().len_chars());
        self.w_mut().cursor = idx;
        self.update_want();
        self.clamp_cursor();
        self.ensure_visible();
    }

    pub fn set_cursor_pos(&mut self, p: Pos) {
        let idx = self.text().idx_of(p);
        self.set_cursor(idx);
    }

    pub(crate) fn set_cur(&mut self, idx: usize) {
        let idx = idx.min(self.text().len_chars());
        self.w_mut().cursor = idx;
    }

    pub(crate) fn update_want(&mut self) {
        let c = self.cursor_pos().col;
        self.w_mut().want = c;
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn message(&self) -> Option<&Message> {
        self.msg.as_ref()
    }

    pub fn pending_keys(&self) -> &str {
        self.parser.pending_text()
    }

    pub fn pending_op(&self) -> Option<Op> {
        self.parser.pending_op()
    }

    pub fn in_g_prefix(&self) -> bool {
        self.parser.in_g_prefix()
    }

    pub fn recording(&self) -> Option<char> {
        self.macro_rec.as_ref().map(|m| m.0)
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        self.effects.drain(..).collect()
    }

    pub fn set_viewport(&mut self, height: usize, width: usize) {
        let w = self.w_mut();
        w.height = height.max(1);
        w.width = width.max(1);
        self.ensure_visible();
    }

    pub fn cursor_style(&self) -> CursorStyle {
        match self.mode {
            Mode::Insert => CursorStyle::Bar,
            Mode::Replace => CursorStyle::Underline,
            Mode::Cmdline(_) => CursorStyle::Bar,
            _ => CursorStyle::Block,
        }
    }

    pub fn visual_kind(&self) -> Option<VKind> {
        match self.mode {
            Mode::Visual(k) => Some(k),
            _ => None,
        }
    }

    pub fn visual_anchor_pos(&self) -> Pos {
        self.text().pos_of(self.visual_anchor)
    }

    /// Selected char columns `[start, end)` on a line while in visual mode.
    /// A line selected as a whole includes its newline cell.
    pub fn visual_span(&self, line: usize) -> Option<(usize, usize)> {
        let kind = match self.mode {
            Mode::Visual(k) => k,
            Mode::Cmdline(_) => self.cmdline_return.visual_kind()?,
            _ => return None,
        };
        let t = self.text();
        let a = t.pos_of(self.visual_anchor);
        let h = t.pos_of(self.cursor());
        let (lo, hi) = if a <= h { (a, h) } else { (h, a) };
        if line < lo.line || line > hi.line {
            return None;
        }
        let len = t.line_len(line);
        match kind {
            VKind::Line => Some((0, len + 1)),
            VKind::Char => {
                let s = if line == lo.line { lo.col } else { 0 };
                let e = if line == hi.line {
                    if self.visual_eol && h >= a { len + 1 } else { (hi.col + 1).min(len.max(1)) }
                } else {
                    len + 1
                };
                Some((s, e.max(s + 1)))
            }
            VKind::Block => {
                let left = a.col.min(h.col);
                let right = a.col.max(h.col);
                let e = if self.visual_eol { len.max(left + 1) } else { right + 1 };
                Some((left, e))
            }
        }
    }

    pub fn search_matches(&self, line: usize) -> Vec<(usize, usize)> {
        if !self.search.highlight {
            return vec![];
        }
        self.search.matches_in_line(self.text(), line)
    }

    pub fn set_message(&mut self, text: impl Into<String>) {
        self.msg = Some(Message { text: text.into(), error: false });
    }

    /// Shows an error message on the message line.
    pub fn report_error(&mut self, text: impl Into<String>) {
        self.msg = Some(Message { text: text.into(), error: true });
    }

    pub(crate) fn error(&mut self, text: impl Into<String>) {
        self.msg = Some(Message { text: text.into(), error: true });
        self.failed = true;
    }

    // ----- cursor and viewport -----

    pub(crate) fn clamp_cursor(&mut self) {
        let idx = self.cursor();
        let t = self.text();
        let line = t.line_of(idx);
        let ls = t.line_start(line);
        let len = t.line_len(line);
        let max = match self.mode {
            Mode::Insert | Mode::Replace => ls + len,
            _ => ls + len.saturating_sub(1),
        };
        if idx > max {
            self.w_mut().cursor = max;
        }
    }

    pub(crate) fn ensure_visible(&mut self) {
        let tab = self.tab_width();
        let so = self.opts.scrolloff;
        let t = self.text();
        let count = t.line_count();
        let pos = t.pos_of(self.cursor());
        let dcol = t.display_col(pos.line, pos.col, tab);
        let w = &self.wins[self.active];
        let (h, width) = (w.height.max(1), w.width.max(1));
        let so = so.min((h - 1) / 2);
        let mut top = w.top;
        let top_limit = pos.line.saturating_sub(so);
        let bottom_want = (pos.line + so).min(count - 1);
        if top > top_limit {
            top = top_limit;
        } else if bottom_want >= top + h {
            top = bottom_want + 1 - h;
        }
        top = top.min(count - 1);
        let mut left = w.left;
        if dcol < left {
            left = dcol;
        } else if dcol >= left + width {
            left = dcol + 1 - width;
        }
        let w = self.w_mut();
        w.top = top;
        w.left = left;
    }

    // ----- key entry point -----

    pub fn feed_key(&mut self, ev: KeyEvent) {
        self.check_extras();
        if self.describing.is_some() {
            self.describe_step(ev);
            return;
        }
        // M-x opens the command line, whose names complete as you type
        if ev.mods.alt && !ev.mods.ctrl && ev.key == Key::Char('x') && matches!(self.mode, Mode::Normal) && self.parser.is_idle() {
            self.start_cmdline(CmdlineKind::Ex, "");
            self.after_key();
            return;
        }
        if self.popup.take().is_some() && ev.key == Key::Esc && self.mode == Mode::Normal {
            return;
        }
        if self.playing == 0 && self.mapping == 0 {
            if let Some((_, buf)) = &mut self.macro_rec {
                buf.push(ev);
            }
        }
        if self.try_map(ev) {
            self.after_key();
            return;
        }
        if self.shell_key(ev) {
            self.after_key();
            return;
        }
        match self.mode {
            Mode::Insert | Mode::Replace => self.insert_key(ev),
            Mode::Cmdline(_) => self.cmdline_key(ev),
            Mode::Normal | Mode::Visual(_) => self.normal_key(ev),
        }
        self.after_key();
    }

    pub fn feed_keys(&mut self, keys: &str) {
        for k in crate::key::parse_keys(keys) {
            self.feed_key(k);
        }
    }

    fn after_key(&mut self) {
        self.check_extras();
        let doc = self.w().doc;
        if std::mem::take(&mut self.docs[doc].blocked) {
            self.error("E21: Cannot make changes, this buffer is read-only");
        }
        self.clamp_cursor();
        self.clamp_extras();
        self.snip_after_key();
        self.ensure_visible();
        self.finish_insert_once();
        if self.area.0 > 0 {
            self.relayout();
        }
        if self.mode == Mode::Normal && self.parser.is_idle() {
            if self.cur_changed && !self.replaying {
                if let Some(cmd) = self.cur_cmd {
                    self.dot = Some(DotRec { cmd, typed: std::mem::take(&mut self.cur_typed), shape: self.cur_shape });
                }
            }
            self.cur_changed = false;
            self.cur_cmd = None;
            self.cur_typed.clear();
            self.cur_shape = None;
        }
    }

    // ----- registers and marks -----

    pub(crate) fn get_register(&self, name: Option<char>) -> Option<Reg> {
        match name {
            Some('.') => Some(Reg::new(self.last_insert.clone(), crate::register::RegKind::Char)),
            Some('/') => Some(Reg::new(self.search.pattern.clone(), crate::register::RegKind::Char)),
            Some(':') => Some(Reg::new(self.last_ex.clone(), crate::register::RegKind::Char)),
            Some('%') => Some(Reg::new(self.doc().name(), crate::register::RegKind::Char)),
            Some('+' | '*') => self.clip_pull().or_else(|| self.regs.get(Some('+')).cloned()),
            None | Some('"') if self.opts.clipboard => self.clip_pull().or_else(|| self.regs.get(None).cloned()),
            _ => self.regs.get(name).cloned(),
        }
    }

    /// Text that arrived as one paste from the terminal or the window. Nothing in it is run as a
    /// command, and Insert mode adds it without autoindent.
    pub fn paste_text(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if text.is_empty() {
            return;
        }
        match self.mode {
            Mode::Insert | Mode::Replace => {
                if !self.replaying {
                    for c in text.chars() {
                        self.cur_typed.push(KeyEvent::new(if c == '\n' { Key::Enter } else { Key::Char(c) }));
                    }
                }
                if self.w().extra.is_empty() {
                    self.insert_str(&text);
                } else {
                    self.at_each(|e| e.insert_str(&text));
                }
            }
            Mode::Cmdline(_) => {
                let line = text.lines().next().unwrap_or("");
                let b = self.cmdline_byte(self.cmdline_cursor);
                self.cmdline.insert_str(b, line);
                self.cmdline_cursor += line.chars().count();
            }
            Mode::Normal | Mode::Visual(_) => {
                let r = crate::register::reg_from_text(&text);
                self.begin_tx();
                if self.w().extra.is_empty() {
                    self.paste_value(r, false, true, 1);
                } else {
                    self.at_each(|e| e.paste_value(r.clone(), false, true, 1));
                }
                self.finish_tx();
            }
        }
        self.after_key();
    }

    /// The system clipboard's text, when there is a clipboard and it holds some.
    pub fn clipboard_text(&self) -> Option<String> {
        self.clipboard.as_ref()?.get().filter(|s| !s.is_empty())
    }

    pub fn set_clipboard(&mut self, c: Box<dyn crate::register::Clipboard>) {
        self.clipboard = Some(c);
    }

    /// The clipboard as a register. Text this editor put there keeps the kind it had, so a block
    /// yank still pastes as a block.
    fn clip_pull(&self) -> Option<Reg> {
        let s = self.clipboard.as_ref()?.get().filter(|s| !s.is_empty())?;
        match &self.clip_pushed {
            Some((pushed, reg)) if *pushed == s => Some(reg.clone()),
            _ => Some(crate::register::reg_from_text(&s)),
        }
    }

    /// Copies a yank or delete to the clipboard when it was aimed there.
    pub(crate) fn clip_push(&mut self, name: Option<char>, r: &Reg) {
        let aimed = matches!(name, Some('+' | '*')) || (name.is_none() && self.opts.clipboard);
        if !aimed {
            return;
        }
        let Some(c) = &self.clipboard else { return };
        let s = crate::register::clip_text(r);
        c.set(&s);
        self.clip_pushed = Some((s, r.clone()));
    }

    /// Where mark `c` is now, in the current buffer. Uppercase marks are kept as a position.
    pub(crate) fn get_mark(&self, c: char) -> Option<usize> {
        let t = self.text();
        if c.is_ascii_uppercase() {
            return self.marks.get(&c).map(|p| t.idx_of(*p));
        }
        self.doc().marks.get(&c).map(|i| (*i).min(t.len_chars()))
    }

    pub(crate) fn set_mark(&mut self, c: char, idx: usize) {
        if !c.is_ascii_uppercase() {
            let idx = idx.min(self.text().len_chars());
            self.doc_mut().marks.insert(c, idx);
            return;
        }
        let p = self.text().pos_of(idx);
        self.marks.insert(c, p);
    }

    // ----- edits -----

    pub(crate) fn edit(&mut self, start: usize, end: usize, with: &str) {
        self.doc_mut().replace(start, end, with);
        self.cur_changed = true;
    }

    pub(crate) fn begin_tx(&mut self) {
        let c = self.cursor();
        self.doc_mut().begin_tx(c);
    }

    pub(crate) fn retarget_tx(&mut self) {
        let c = self.cursor();
        self.doc_mut().retarget_tx(c);
    }

    pub(crate) fn finish_tx(&mut self) {
        if !matches!(self.mode, Mode::Insert | Mode::Replace) {
            let c = self.cursor();
            self.doc_mut().commit_tx(c);
        }
    }

    // ----- insert mode -----

    pub(crate) fn enter_insert(&mut self, count: usize, replace: bool) {
        if self.doc().readonly {
            self.error("E21: Cannot make changes, this buffer is read-only");
            return;
        }
        self.mode = if replace { Mode::Replace } else { Mode::Insert };
        self.insert = Some(InsertState {
            start: self.cursor(),
            count: count.max(1),
            opened: None,
            block: None,
            replaced: Vec::new(),
        });
    }

    pub(crate) fn indent_unit(&self) -> String {
        if self.expand_tab() { " ".repeat(self.shift_width()) } else { "\t".to_string() }
    }

    fn insert_str(&mut self, s: &str) {
        let c = self.cursor();
        self.edit(c, c, s);
        self.set_cur(c + s.chars().count());
    }

    pub(crate) fn break_undo(&mut self) {
        let c = self.cursor();
        self.doc_mut().commit_tx(c);
        self.doc_mut().begin_tx(c);
        if let Some(i) = &mut self.insert {
            i.start = c;
            i.replaced.clear();
        }
    }

    fn insert_char(&mut self, c: char) {
        let cur = self.cursor();
        if self.mode == Mode::Replace {
            let orig = self.text().char_at(cur).filter(|c| *c != '\n');
            match orig {
                Some(o) => {
                    self.edit(cur, cur + 1, &c.to_string());
                    if let Some(i) = &mut self.insert {
                        i.replaced.push((cur, Some(o)));
                    }
                }
                None => {
                    self.edit(cur, cur, &c.to_string());
                    if let Some(i) = &mut self.insert {
                        i.replaced.push((cur, None));
                    }
                }
            }
            self.set_cur(cur + 1);
            return;
        }
        if self.smart_indent() && matches!(c, '}' | ')' | ']') {
            let t = self.text();
            let line = t.line_of(cur);
            let ls = t.line_start(line);
            let before = t.slice(ls, cur);
            if !before.is_empty() && before.chars().all(|c| c == ' ' || c == '\t') {
                let remove = if before.ends_with('\t') { 1 } else { self.shift_width().min(before.len()) };
                self.edit(cur - remove, cur, "");
                let c0 = cur - remove;
                self.edit(c0, c0, &c.to_string());
                self.set_cur(c0 + 1);
                return;
            }
        }
        self.edit(cur, cur, &c.to_string());
        self.set_cur(cur + 1);
    }

    fn insert_newline(&mut self) {
        let cur = self.cursor();
        let t = self.text();
        let line = t.line_of(cur);
        let ls = t.line_start(line);
        let before_text = t.slice(ls, cur);
        // leaving a line that holds only auto-indent clears it
        let mut cur = cur;
        if self.autoindent() && !before_text.is_empty() && before_text.chars().all(|c| c == ' ' || c == '\t') && cur == t.line_end(line) {
            self.edit(ls, cur, "");
            cur = ls;
            self.set_cur(cur);
        }
        let t = self.text();
        let indent = if self.autoindent() { t.indent_of(line) } else { String::new() };
        let indent: String = indent.chars().take(cur - ls).collect();
        let prev = if cur > 0 { t.char_at(cur - 1) } else { None };
        let next = t.char_at(cur);
        let unit = self.indent_unit();
        let (ins, off) = if self.smart_indent() && matches!(prev, Some('{') | Some('(') | Some('[')) {
            let closer = matches!((prev, next), (Some('{'), Some('}')) | (Some('('), Some(')')) | (Some('['), Some(']')));
            let first = format!("\n{indent}{unit}");
            if closer {
                let off = first.chars().count();
                (format!("{first}\n{indent}"), off)
            } else {
                let off = first.chars().count();
                (first, off)
            }
        } else {
            let s = format!("\n{indent}");
            let n = s.chars().count();
            (s, n)
        };
        self.edit(cur, cur, &ins);
        self.set_cur(cur + off);
    }

    fn insert_backspace(&mut self) {
        let cur = self.cursor();
        if cur == 0 {
            return;
        }
        if self.mode == Mode::Replace {
            let last = self.insert.as_mut().and_then(|i| i.replaced.pop());
            if let Some((idx, orig)) = last {
                if idx + 1 == cur {
                    match orig {
                        Some(o) => self.edit(idx, idx + 1, &o.to_string()),
                        None => self.edit(idx, idx + 1, ""),
                    }
                }
            }
            self.set_cur(cur - 1);
            return;
        }
        self.edit(cur - 1, cur, "");
        self.set_cur(cur - 1);
    }

    fn insert_delete_word_back(&mut self) {
        let cur = self.cursor();
        if cur == 0 {
            return;
        }
        let t = self.text();
        let ls = t.line_start(t.line_of(cur));
        if cur == ls {
            self.edit(cur - 1, cur, "");
            self.set_cur(cur - 1);
            return;
        }
        let mut i = cur;
        while i > ls && matches!(t.char_at(i - 1), Some(' ') | Some('\t')) {
            i -= 1;
        }
        if i > ls {
            let c = motion::class(t.char_at(i - 1).unwrap(), false);
            while i > ls && motion::class(t.char_at(i - 1).unwrap(), false) == c {
                i -= 1;
            }
        }
        self.edit(i, cur, "");
        self.set_cur(i);
    }

    fn insert_tab(&mut self) {
        if self.expand_tab() {
            let p = self.cursor_pos();
            let w = self.text().display_col(p.line, p.col, self.tab_width());
            let n = self.tab_width() - w % self.tab_width();
            self.insert_str(&" ".repeat(n));
        } else {
            self.insert_str("\t");
        }
    }

    fn insert_shift_line(&mut self, indent: bool) {
        let cur = self.cursor();
        let line = self.text().line_of(cur);
        let ls = self.text().line_start(line);
        let before_len = self.text().line_len(line);
        self.shift_line(line, indent, 1);
        let after_len = self.text().line_len(line);
        let delta = after_len as isize - before_len as isize;
        let _ = ls;
        self.set_cur((cur as isize + delta).max(ls as isize) as usize);
    }

    /// Ctrl-o: leave insert mode for one command.
    fn insert_once_start(&mut self) {
        let at = self.cursor();
        let t = self.text();
        let line = t.line_of(at);
        let at_eol = t.line_len(line) > 0 && at >= t.line_end(line);
        self.finish_insert();
        // finish_insert stepped left like Esc does; Ctrl-o stays where it was
        self.set_cur(at);
        self.insert_once = Some(OnceState { at_eol, armed: false });
    }

    fn finish_insert_once(&mut self) {
        let Some(mut o) = self.insert_once else { return };
        if !o.armed {
            o.armed = true;
            self.insert_once = Some(o);
            return;
        }
        match self.mode {
            Mode::Normal if self.parser.is_idle() && self.leader.is_none() && !self.ctrl_w && self.bracket.is_none() => {
                self.insert_once = None;
                if o.at_eol {
                    let line = self.text().line_of(self.cursor());
                    let end = self.text().line_end(line);
                    // the command left the cursor where it clamped; put it back after the last character
                    if self.cursor() + 1 == end {
                        self.set_cur(end);
                    }
                }
                self.enter_insert(1, false);
                self.begin_tx();
            }
            Mode::Normal | Mode::Visual(_) | Mode::Cmdline(_) => self.insert_once = Some(o),
            _ => self.insert_once = None,
        }
    }

    pub(crate) fn insert_key(&mut self, ev: KeyEvent) {
        if self.snip_key(ev) {
            return;
        }
        if self.multi_insert_key(ev) {
            return;
        }
        if self.menu.is_some() && self.menu_key(ev) {
            return;
        }
        self.insert_key_inner(ev);
        self.after_insert_key(ev);
    }

    pub(crate) fn insert_key_inner(&mut self, ev: KeyEvent) {
        if !self.replaying {
            self.cur_typed.push(ev);
        }
        if self.insert_reg_pending {
            self.insert_reg_pending = false;
            if let Key::Char(c) = ev.key {
                if let Some(r) = self.get_register(Some(c)) {
                    self.insert_str(&r.text);
                }
            }
            return;
        }
        match ev.key {
            Key::Esc => self.finish_insert(),
            Key::Enter => self.insert_newline(),
            Key::Backspace => self.insert_backspace(),
            Key::Delete => {
                let c = self.cursor();
                if c < self.text().len_chars() {
                    self.edit(c, c + 1, "");
                }
            }
            Key::Tab => self.insert_tab(),
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End => {
                self.break_undo();
                let m = match ev.key {
                    Key::Left => Motion::Left,
                    Key::Right => Motion::Right,
                    Key::Up => Motion::Up,
                    Key::Down => Motion::Down,
                    Key::Home => Motion::LineStart,
                    _ => Motion::LineEnd,
                };
                self.insert_move(m);
            }
            Key::Char(c) if ev.mods.ctrl => match c {
                'w' => self.insert_delete_word_back(),
                'u' => {
                    let cur = self.cursor();
                    let t = self.text();
                    let ls = t.line_start(t.line_of(cur));
                    let start = if cur > ls { ls } else { cur.saturating_sub(1) };
                    self.edit(start, cur, "");
                    self.set_cur(start);
                }
                'h' => self.insert_backspace(),
                'j' | 'm' => self.insert_newline(),
                'c' | '[' => self.finish_insert(),
                'r' => self.insert_reg_pending = true,
                'o' => self.insert_once_start(),
                't' => self.insert_shift_line(true),
                'd' => self.insert_shift_line(false),
                _ => {}
            },
            Key::Char(c) => self.insert_char(c),
            _ => {}
        }
    }

    pub(crate) fn insert_move(&mut self, m: Motion) {
        let cur = self.cursor();
        let want = self.w().want;
        let t = &self.docs[self.wins[self.active].doc].text;
        let target = match m {
            Motion::Right => {
                let line = t.line_of(cur);
                if cur < t.line_end(line) { Some(cur + 1) } else { None }
            }
            Motion::LineEnd => Some(t.line_end(t.line_of(cur))),
            _ => motion::eval(t, cur, m, None, want, true, &mut self.last_find).map(|o| o.idx),
        };
        if let Some(i) = target {
            self.set_cur(i);
            if !matches!(m, Motion::Up | Motion::Down) {
                self.update_want();
            }
        }
        if let Some(i) = &mut self.insert {
            i.start = self.wins[self.active].cursor;
        }
    }

    pub(crate) fn finish_insert(&mut self) {
        let Some(ins) = self.insert.take() else {
            self.mode = Mode::Normal;
            return;
        };
        let cur = self.cursor();
        let typed = if cur >= ins.start { self.text().slice(ins.start, cur) } else { String::new() };
        if ins.count > 1 && !typed.is_empty() {
            let mut rep = String::new();
            for _ in 1..ins.count {
                if let Some(indent) = &ins.opened {
                    rep.push('\n');
                    rep.push_str(indent);
                }
                rep.push_str(&typed);
            }
            self.insert_str(&rep);
        }
        if let Some(b) = &ins.block {
            if !typed.is_empty() && !typed.contains('\n') {
                for line in b.first + 1..=b.last {
                    let t = self.text();
                    if line >= t.line_count() {
                        break;
                    }
                    let len = t.line_len(line);
                    let ls = t.line_start(line);
                    if b.append && b.eol {
                        let at = ls + len;
                        self.edit(at, at, &typed);
                    } else if len < b.col {
                        if b.append {
                            let pad = " ".repeat(b.col - len);
                            self.edit(ls + len, ls + len, &format!("{pad}{typed}"));
                        }
                    } else {
                        self.edit(ls + b.col, ls + b.col, &typed);
                    }
                }
            }
            let ls = self.text().line_start(b.first);
            self.set_cur(ls + b.col);
            // the cursor ends where the insert began
            let c = self.cursor() + typed.chars().count();
            self.set_cur(c);
        }
        if !typed.is_empty() || ins.count == 1 {
            self.last_insert = typed;
        }
        let end = self.cursor();
        self.set_mark('^', end);
        self.mode = Mode::Normal;
        let t = self.text();
        let ls = t.line_start(t.line_of(end));
        if end > ls {
            self.set_cur(end - 1);
        }
        self.update_want();
        let c = self.cursor();
        self.doc_mut().commit_tx(c);
    }

    // ----- command line -----

    pub(crate) fn start_cmdline(&mut self, kind: CmdlineKind, initial: &str) {
        self.cmdline_return = self.mode;
        self.mode = Mode::Cmdline(kind);
        self.cmdline = initial.to_string();
        self.cmdline_cursor = initial.chars().count();
        self.hist_pos = None;
        self.comp = None;
        self.files_cache.replace(None);
    }

    fn cmdline_byte(&self, chars: usize) -> usize {
        self.cmdline.char_indices().nth(chars).map(|(i, _)| i).unwrap_or(self.cmdline.len())
    }

    fn cancel_cmdline(&mut self) {
        self.search_op = None;
        self.mode = self.cmdline_return;
        self.cmdline.clear();
        self.cmdline_cursor = 0;
    }

    pub(crate) fn cmdline_key(&mut self, ev: KeyEvent) {
        if self.complete_key(ev) {
            return;
        }
        match ev.key {
            Key::Esc => self.cancel_cmdline(),
            Key::Char('c') if ev.mods.ctrl => self.cancel_cmdline(),
            Key::Enter => {
                let line = std::mem::take(&mut self.cmdline);
                let Mode::Cmdline(kind) = self.mode else { return };
                self.mode = self.cmdline_return;
                self.cmdline_cursor = 0;
                if !line.is_empty() && kind == CmdlineKind::Ex {
                    self.ex_history.push(line.clone());
                }
                match kind {
                    CmdlineKind::Ex => {
                        self.begin_tx();
                        self.run_ex(&line);
                        self.finish_tx();
                    }
                    CmdlineKind::SearchFwd | CmdlineKind::SearchBack => {
                        let fwd = kind == CmdlineKind::SearchFwd;
                        if let Some(p) = self.search_op.take() {
                            self.begin_tx();
                            self.finish_search_op(p, &line);
                            self.finish_tx();
                        } else {
                            self.run_search(&line, fwd);
                        }
                    }
                }
            }
            Key::Backspace => {
                if self.cmdline.is_empty() {
                    self.cancel_cmdline();
                } else if self.cmdline_cursor > 0 {
                    let b = self.cmdline_byte(self.cmdline_cursor - 1);
                    self.cmdline.remove(b);
                    self.cmdline_cursor -= 1;
                }
            }
            Key::Left => self.cmdline_cursor = self.cmdline_cursor.saturating_sub(1),
            Key::Right => self.cmdline_cursor = (self.cmdline_cursor + 1).min(self.cmdline.chars().count()),
            Key::Home => self.cmdline_cursor = 0,
            Key::End => self.cmdline_cursor = self.cmdline.chars().count(),
            Key::Up | Key::Down => {
                if self.ex_history.is_empty() {
                    return;
                }
                let n = self.ex_history.len();
                let p = match (self.hist_pos, ev.key) {
                    (None, Key::Up) => Some(n - 1),
                    (Some(p), Key::Up) => Some(p.saturating_sub(1)),
                    (Some(p), Key::Down) if p + 1 < n => Some(p + 1),
                    _ => None,
                };
                self.hist_pos = p;
                self.cmdline = p.map(|p| self.ex_history[p].clone()).unwrap_or_default();
                self.cmdline_cursor = self.cmdline.chars().count();
            }
            Key::Char('u') if ev.mods.ctrl => {
                let b = self.cmdline_byte(self.cmdline_cursor);
                self.cmdline.drain(..b);
                self.cmdline_cursor = 0;
            }
            Key::Char('w') if ev.mods.ctrl => {
                let b = self.cmdline_byte(self.cmdline_cursor);
                let head = self.cmdline[..b].trim_end().to_string();
                let cut = head.rfind(|c: char| c.is_whitespace()).map(|i| i + 1).unwrap_or(0);
                self.cmdline.replace_range(cut..b, "");
                self.cmdline_cursor = self.cmdline[..cut].chars().count();
            }
            Key::Char(c) if !ev.mods.ctrl && !ev.mods.alt => {
                let b = self.cmdline_byte(self.cmdline_cursor);
                self.cmdline.insert(b, c);
                self.cmdline_cursor += 1;
            }
            _ => {}
        }
    }

    // ----- search -----

    pub(crate) fn search_step(&mut self, from: usize, fwd: bool, count: usize) -> Option<usize> {
        if self.search.regex().is_none() {
            self.error("E35: No previous regular expression");
            return None;
        }
        let mut at = from;
        let mut wrapped = false;
        for _ in 0..count.max(1) {
            match self.search.find(self.text(), at, fwd, self.opts.wrapscan) {
                Some((s, _, w)) => {
                    at = s;
                    wrapped |= w;
                }
                None => {
                    let p = self.search.pattern.clone();
                    self.error(format!("E486: Pattern not found: {p}"));
                    return None;
                }
            }
        }
        if wrapped {
            let msg = if fwd { "search hit BOTTOM, continuing at TOP" } else { "search hit TOP, continuing at BOTTOM" };
            self.msg = Some(Message { text: msg.into(), error: false });
        }
        Some(at)
    }

    fn run_search(&mut self, pat: &str, fwd: bool) {
        let pat = if pat.is_empty() { self.search.pattern.clone() } else { pat.to_string() };
        if pat.is_empty() {
            self.error("E35: No previous regular expression");
            return;
        }
        if let Err(e) = self.search.set(&pat, fwd, self.opts.ignorecase, self.opts.smartcase) {
            self.error(e);
            return;
        }
        let from = self.cursor();
        if let Some(i) = self.search_step(from, fwd, 1) {
            self.set_mark('\'', from);
            self.set_cur(i);
            self.update_want();
        }
    }

    pub(crate) fn word_under_cursor(&self) -> Option<String> {
        let t = self.text();
        let cur = self.cursor();
        let line = t.line_of(cur);
        let ls = t.line_start(line);
        let le = t.line_end(line);
        let is_w = |i: usize| t.char_at(i).is_some_and(|c| c.is_alphanumeric() || c == '_');
        let mut i = cur;
        while i < le && !is_w(i) {
            i += 1;
        }
        if i >= le {
            return None;
        }
        let mut s = i;
        while s > ls && is_w(s - 1) {
            s -= 1;
        }
        let mut e = i;
        while e < le && is_w(e) {
            e += 1;
        }
        Some(t.slice(s, e))
    }

    pub(crate) fn eval_motion(&mut self, m: Motion, count: Option<usize>, op: bool) -> Option<MotionOut> {
        let cur = self.cursor();
        match m {
            Motion::ScreenTop | Motion::ScreenMiddle | Motion::ScreenBottom => {
                let w = self.w();
                let t = self.text();
                let last = t.line_count() - 1;
                let (top, h) = (w.top, w.height);
                let bottom = (top + h - 1).min(last);
                let so = self.opts.scrolloff.min((h - 1) / 2);
                let n = count.unwrap_or(1).max(1) - 1;
                let line = match m {
                    Motion::ScreenTop => (top + n.max(if top > 0 { so } else { 0 })).min(bottom),
                    Motion::ScreenMiddle => top + (bottom - top) / 2,
                    _ => bottom.saturating_sub(n.max(if bottom < last { so } else { 0 })).max(top),
                };
                Some(MotionOut { idx: t.first_non_blank(line), kind: MKind::Linewise, want: Want::Col })
            }
            Motion::SearchNext { reverse } => {
                let fwd = self.search.forward != reverse;
                let i = self.search_step(cur, fwd, count.unwrap_or(1))?;
                Some(MotionOut { idx: i, kind: MKind::Exclusive, want: Want::Col })
            }
            Motion::Star { fwd, whole } => {
                let word = self.word_under_cursor()?;
                let esc = regex::escape(&word);
                let raw = if whole { format!("\\b{esc}\\b") } else { esc };
                let shown = if whole { format!("\\<{word}\\>") } else { word };
                let ic = self.opts.ignorecase;
                if let Err(e) = self.search.set_raw(&shown, &raw, fwd, ic) {
                    self.error(e);
                    return None;
                }
                // start from the beginning of the word so the first hit is the next one
                let t = self.text();
                let line = t.line_of(cur);
                let ls = t.line_start(line);
                let mut s = cur;
                let is_w = |i: usize| t.char_at(i).is_some_and(|c| c.is_alphanumeric() || c == '_');
                while s > ls && is_w(s - 1) {
                    s -= 1;
                }
                let from = if is_w(cur) { s } else { cur };
                let i = self.search_step(from, fwd, count.unwrap_or(1))?;
                Some(MotionOut { idx: i, kind: MKind::Exclusive, want: Want::Col })
            }
            Motion::Mark { ch, exact } => {
                let idx = self.get_mark(ch)?;
                let t = self.text();
                if exact {
                    Some(MotionOut { idx, kind: MKind::Exclusive, want: Want::Col })
                } else {
                    Some(MotionOut { idx: t.first_non_blank(t.line_of(idx)), kind: MKind::Linewise, want: Want::Col })
                }
            }
            _ => {
                let want = self.w().want;
                let t = &self.docs[self.wins[self.active].doc].text;
                motion::eval(t, cur, m, count, want, op, &mut self.last_find)
            }
        }
    }
}

impl Mode {
    pub fn visual_kind(&self) -> Option<VKind> {
        match self {
            Mode::Visual(k) => Some(*k),
            _ => None,
        }
    }
}

#[allow(dead_code)]
pub(crate) fn region_lines(r: &Region) -> usize {
    match r {
        Region::Lines { first, last } | Region::Block { first, last, .. } => last - first + 1,
        Region::Chars { .. } => 1,
    }
}

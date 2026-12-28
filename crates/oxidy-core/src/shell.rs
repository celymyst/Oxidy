//! Everything around the text: screen layout, windows, buffers, the leader
//! key, the file tree, the status line and the echo line.
//!
//! Positions are in character cells, so the terminal and the window frontend
//! lay out the same way. A frontend asks for `geometry()` after `set_area()`
//! and paints what it finds.

use crate::doc::Document;
use crate::editor::{CmdlineKind, Editor, Effect, Mode, Window};
use crate::key::{Key, KeyEvent};
use crate::layout::{self, Dir, Layout, Pane, Rect, Sep, SplitDir};
use crate::leader::{self, Kind, WhichKey};
use std::path::{Path, PathBuf};

/// Where everything sits, in cells.
#[derive(Clone, Debug, Default)]
pub struct Geometry {
    pub rows: usize,
    pub cols: usize,
    /// Row of the buffer tabs (always 0).
    pub tabs_y: usize,
    pub tree: Option<Rect>,
    /// Column of the divider right of the tree.
    pub tree_sep: Option<usize>,
    pub panes: Vec<Pane>,
    pub seps: Vec<Sep>,
    /// Row of the echo line (always the last).
    pub echo_y: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufInfo {
    pub index: usize,
    pub name: String,
    pub path: Option<PathBuf>,
    pub modified: bool,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneStatus {
    pub name: String,
    pub modified: bool,
    pub language: &'static str,
    pub encoding: &'static str,
    pub eol: &'static str,
    /// 1-based.
    pub line: usize,
    pub col: usize,
    pub percent: usize,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EchoKind {
    Empty,
    Message,
    /// `-- INSERT --` and friends.
    Mode,
    /// Keys typed so far in a command that is not finished.
    Pending,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Echo {
    pub text: String,
    pub error: bool,
    pub kind: EchoKind,
}

pub(crate) const TREE_MIN: usize = 18;
pub(crate) const TREE_MAX: usize = 32;

pub fn language_of(path: Option<&Path>) -> &'static str {
    let ext = path.and_then(|p| p.extension()).and_then(|e| e.to_str()).unwrap_or("");
    match ext {
        "rs" => "rust",
        "py" => "python",
        "js" | "mjs" | "cjs" => "javascript",
        "ts" => "typescript",
        "tsx" => "tsx",
        "jsx" => "jsx",
        "json" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "md" => "markdown",
        "html" => "html",
        "css" => "css",
        "go" => "go",
        "c" | "h" => "c",
        "cpp" | "cc" | "hpp" => "cpp",
        "swift" => "swift",
        "kt" => "kotlin",
        "java" => "java",
        "sh" | "bash" | "zsh" => "shell",
        "lua" => "lua",
        "rb" => "ruby",
        "wgsl" => "wgsl",
        _ => "text",
    }
}

fn digits(mut n: usize) -> usize {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

impl Editor {
    // ----- geometry -----

    /// Tells the editor how many cells the screen has and lays everything out.
    pub fn set_area(&mut self, rows: usize, cols: usize) {
        self.area = (rows, cols);
        self.relayout();
    }

    pub fn geometry(&self) -> &Geometry {
        &self.geo
    }

    /// Width of the line-number column of a window, in cells.
    pub fn gutter_width(&self, win: usize) -> usize {
        if !self.opts.number && !self.opts.relative_number {
            return 0;
        }
        let lines = self.docs[self.wins[win].doc].text.line_count();
        digits(lines).max(3) + 1
    }

    /// Works out where everything goes again, after an option such as `number` changed from outside.
    pub fn refresh_layout(&mut self) {
        self.relayout();
    }

    pub(crate) fn relayout(&mut self) {
        let (rows, cols) = self.area;
        if rows == 0 || cols == 0 {
            return;
        }
        if self.tree.visible {
            self.tree.ensure_built();
        }
        let tree_w = if self.tree.visible { (cols / 4).clamp(TREE_MIN, TREE_MAX).min(cols.saturating_sub(10)) } else { 0 };
        let body_y = 1;
        let body_h = rows.saturating_sub(2);
        let body_x = if tree_w > 0 { tree_w + 1 } else { 0 };
        let mut geo = Geometry { rows, cols, tabs_y: 0, echo_y: rows - 1, ..Default::default() };
        if tree_w > 0 {
            geo.tree = Some(Rect { x: 0, y: body_y, w: tree_w, h: body_h });
            geo.tree_sep = Some(tree_w);
        }
        let body = Rect { x: body_x, y: body_y, w: cols.saturating_sub(body_x), h: body_h };
        let (mut placed, mut seps) = (Vec::new(), Vec::new());
        self.layout.place(body, &mut placed, &mut seps);
        geo.seps = seps;
        for (win, rect) in &placed {
            let gutter = self.gutter_width(*win);
            let w = &mut self.wins[*win];
            w.height = rect.h.saturating_sub(1).max(1);
            w.width = rect.w.saturating_sub(gutter).max(1);
        }
        for (win, _) in &placed {
            let prev = self.active;
            self.active = *win;
            self.ensure_visible();
            self.active = prev;
        }
        geo.panes = placed.into_iter().map(|(win, rect)| Pane { win, rect, active: win == self.active }).collect();
        if let Some(t) = geo.tree {
            // the last row of the tree column shows the project name and branch
            self.tree.fit(t.h.saturating_sub(1));
        }
        self.geo = geo;
    }

    // ----- windows -----

    pub fn window(&self, win: usize) -> &Window {
        &self.wins[win]
    }

    pub fn window_doc(&self, win: usize) -> &Document {
        &self.docs[self.wins[win].doc]
    }

    pub fn active_window(&self) -> usize {
        self.active
    }

    /// Cursor of any window, kept inside its text.
    pub fn window_cursor(&self, win: usize) -> crate::text::Pos {
        let t = &self.window_doc(win).text;
        t.pos_of(self.wins[win].cursor.min(t.len_chars()))
    }

    pub fn split_window(&mut self, dir: SplitDir) {
        let mut w = self.wins[self.active].clone();
        w.height = w.height.max(1);
        self.wins.push(w);
        let new = self.wins.len() - 1;
        self.layout.split(self.active, dir, new);
        self.active = new;
        self.relayout();
    }

    pub fn close_window(&mut self) {
        if self.wins.len() == 1 {
            self.error("E444: Cannot close last window");
            return;
        }
        let gone = self.active;
        let mut order = Vec::new();
        self.layout.leaves(&mut order);
        let at = order.iter().position(|w| *w == gone).unwrap_or(0);
        let next = if at > 0 { order[at - 1] } else { order[1] };
        self.layout.remove(gone);
        self.layout.shift_after(gone);
        self.wins.remove(gone);
        self.active = if next > gone { next - 1 } else { next };
        self.mode = Mode::Normal;
        self.relayout();
    }

    pub fn only_window(&mut self) {
        let keep = self.wins[self.active].clone();
        self.wins = vec![keep];
        self.active = 0;
        self.layout = Layout::Leaf(0);
        self.relayout();
    }

    pub fn focus_window(&mut self, win: usize) {
        if win < self.wins.len() {
            self.active = win;
            self.tree.focused = false;
            self.relayout();
        }
    }

    pub fn focus_dir(&mut self, dir: Dir) {
        if self.tree.focused {
            if dir == Dir::Right {
                self.tree.focused = false;
                self.relayout();
            }
            return;
        }
        let panes = self.geo.panes.clone();
        match layout::neighbor(&panes, self.active, dir) {
            Some(w) => self.focus_window(w),
            None if dir == Dir::Left && self.tree.visible => {
                self.tree.ensure_built();
                self.tree.focused = true;
            }
            None => {}
        }
    }

    pub fn focus_cycle(&mut self, back: bool) {
        let mut order = Vec::new();
        self.layout.leaves(&mut order);
        let at = order.iter().position(|w| *w == self.active).unwrap_or(0);
        let n = order.len();
        let to = if back { (at + n - 1) % n } else { (at + 1) % n };
        self.focus_window(order[to]);
    }

    pub(crate) fn wincmd(&mut self, c: char) {
        match c {
            's' | 'S' => self.split_window(SplitDir::Stack),
            'v' => self.split_window(SplitDir::Side),
            'c' | 'q' => self.close_window(),
            'o' => self.only_window(),
            'w' => self.focus_cycle(false),
            'W' | 'p' => self.focus_cycle(true),
            'h' => self.focus_dir(Dir::Left),
            'j' => self.focus_dir(Dir::Down),
            'k' => self.focus_dir(Dir::Up),
            'l' => self.focus_dir(Dir::Right),
            '=' => self.relayout(),
            _ => {}
        }
    }

    // ----- buffers -----

    pub fn buffers(&self) -> Vec<BufInfo> {
        let shown = self.wins[self.active].doc;
        self.docs
            .iter()
            .enumerate()
            .map(|(i, d)| BufInfo {
                index: i,
                name: d.name(),
                path: d.path.clone(),
                modified: d.is_modified(),
                active: i == shown,
            })
            .collect()
    }

    pub fn switch_buffer(&mut self, to: usize) {
        if to >= self.docs.len() {
            return;
        }
        let from = self.wins[self.active].doc;
        if from == to {
            return;
        }
        let (cursor, top) = (self.wins[self.active].cursor, self.wins[self.active].top);
        self.docs[from].last_cursor = cursor;
        self.docs[from].last_top = top;
        let (c, t) = (self.docs[to].last_cursor, self.docs[to].last_top);
        let w = &mut self.wins[self.active];
        w.doc = to;
        w.cursor = c;
        w.top = t;
        w.left = 0;
        self.mode = Mode::Normal;
        self.insert = None;
        self.clamp_cursor();
        self.update_want();
        self.ensure_visible();
        self.reveal_current();
    }

    pub fn next_buffer(&mut self, back: bool) {
        let n = self.docs.len();
        let cur = self.wins[self.active].doc;
        let to = if back { (cur + n - 1) % n } else { (cur + 1) % n };
        self.switch_buffer(to);
    }

    /// Closes buffer `i`. Windows that showed it move to a neighbor.
    pub fn delete_buffer(&mut self, i: usize, force: bool) {
        if i >= self.docs.len() {
            return;
        }
        if !force && self.docs[i].is_modified() {
            let msg = format!("E89: No write since last change for buffer {} (add ! to override)", i + 1);
            self.error(msg);
            return;
        }
        // closed with !, so the text goes to the bin of discarded work first
        self.journal_discard(i);
        if self.docs.len() == 1 {
            self.docs[0] = Document::new();
            for w in &mut self.wins {
                *w = Window { height: w.height, width: w.width, ..Window::new(0) };
            }
            self.mode = Mode::Normal;
            return;
        }
        let fallback = if i > 0 { i - 1 } else { 1 };
        for w in &mut self.wins {
            if w.doc == i {
                let d = &self.docs[fallback];
                w.doc = fallback;
                w.cursor = d.last_cursor;
                w.top = d.last_top;
                w.left = 0;
            }
        }
        self.docs.remove(i);
        for w in &mut self.wins {
            if w.doc > i {
                w.doc -= 1;
            }
        }
        // buffers that refer to others by number
        self.qf_doc = match self.qf_doc {
            Some(q) if q == i => None,
            Some(q) if q > i => Some(q - 1),
            other => other,
        };
        for d in &mut self.docs {
            if let crate::doc::DocKind::UndoTree { doc, .. } = &mut d.kind {
                if *doc > i {
                    *doc -= 1;
                }
            }
        }
        self.mode = Mode::Normal;
        self.insert = None;
        self.clamp_cursor();
        self.relayout();
    }

    pub fn find_buffer(&self, query: &str) -> Result<usize, String> {
        if let Ok(n) = query.trim().parse::<usize>() {
            return if n >= 1 && n <= self.docs.len() { Ok(n - 1) } else { Err(format!("E86: Buffer {n} does not exist")) };
        }
        let q = query.trim();
        let hits: Vec<usize> = self
            .docs
            .iter()
            .enumerate()
            .filter(|(_, d)| {
                d.name().contains(q) || d.path.as_ref().is_some_and(|p| p.to_string_lossy().contains(q))
            })
            .map(|(i, _)| i)
            .collect();
        let exact: Vec<usize> = hits.iter().copied().filter(|i| self.docs[*i].name() == q).collect();
        match (exact.len(), hits.len()) {
            (1, _) => Ok(exact[0]),
            (_, 1) => Ok(hits[0]),
            (_, 0) => Err(format!("E94: No matching buffer for {q}")),
            _ => Err(format!("E93: More than one match for {q}")),
        }
    }

    /// `:e` with no name: read the current file again from disk. The buffer keeps its undo
    /// history and the reload is one step in it, so `u` brings back what `:e!` threw away.
    pub(crate) fn reload_buffer(&mut self) {
        let cur = self.w().doc;
        let Some(path) = self.docs[cur].path.clone() else {
            self.error("E32: No file name");
            return;
        };
        let had_edits = self.docs[cur].is_modified();
        let read = crate::fileio::read_with_stamp(&path);
        match read {
            Ok(found) => {
                let d = &mut self.docs[cur];
                match found {
                    Some((bytes, stamp)) => {
                        d.reload_from(&bytes, stamp);
                    }
                    None => {
                        d.reload_from(b"", crate::fileio::DiskStamp::of(b"", None));
                        d.disk = crate::fileio::Disk::Missing;
                    }
                }
                self.clamp_cursor();
                self.update_want();
                self.ensure_visible();
                let name = self.docs[cur].name();
                let lines = self.docs[cur].text.line_count();
                let note = if had_edits { " (u undoes the reload)" } else { "" };
                self.set_message(format!("\"{name}\" {lines}L{note}"));
            }
            Err(e) => self.error(format!("E484: Can't open file {}: {e}", path.display())),
        }
    }

    pub fn new_buffer(&mut self) {
        self.docs.push(Document::new());
        let i = self.docs.len() - 1;
        self.switch_buffer(i);
    }

    pub fn scratch_buffer(&mut self) {
        let found = self.docs.iter().position(|d| d.label.as_deref() == Some("*scratch*"));
        let i = match found {
            Some(i) => i,
            None => {
                let mut d = Document::new();
                d.label = Some("*scratch*".to_string());
                self.docs.push(d);
                self.docs.len() - 1
            }
        };
        self.switch_buffer(i);
    }

    /// One line for `:ls`: the shown buffer in brackets, modified ones marked with a plus.
    pub fn buffer_list_text(&self) -> String {
        self.buffers()
            .iter()
            .map(|b| {
                let plus = if b.modified { " +" } else { "" };
                if b.active {
                    format!("[{} {}{}]", b.index + 1, b.name, plus)
                } else {
                    format!("{} {}{}", b.index + 1, b.name, plus)
                }
            })
            .collect::<Vec<_>>()
            .join("   ")
    }

    // ----- file tree -----

    pub fn set_project_root(&mut self, root: PathBuf) {
        self.tree.set_root(root);
        self.relayout();
    }

    /// `SPC e`: show the tree, move focus to it, or hide it when already there.
    pub fn toggle_tree(&mut self) {
        if !self.tree.visible {
            self.tree.visible = true;
            self.tree.ensure_built();
            self.tree.focused = true;
            self.reveal_current();
        } else if self.tree.focused {
            self.tree.visible = false;
            self.tree.focused = false;
        } else {
            self.tree.focused = true;
        }
        self.relayout();
    }

    pub(crate) fn reveal_current(&mut self) {
        if !self.tree.visible {
            return;
        }
        if let Some(p) = self.doc().path.clone() {
            let abs = if p.is_absolute() { p } else { self.tree.root.join(p) };
            self.tree.reveal(&abs);
        }
    }

    fn tree_key(&mut self, ev: KeyEvent) {
        let prefix = std::mem::take(&mut self.tree_g);
        let mut open: Option<PathBuf> = None;
        match ev.key {
            Key::Char('j') | Key::Down => self.tree.move_sel(1),
            Key::Char('k') | Key::Up => self.tree.move_sel(-1),
            Key::Char('G') | Key::End => self.tree.select_last(),
            Key::Home => self.tree.select_first(),
            Key::Char('g') if prefix => self.tree.select_first(),
            Key::Char('g') => self.tree_g = true,
            Key::Char('d') if ev.mods.ctrl => self.tree.move_sel(10),
            Key::Char('u') if ev.mods.ctrl => self.tree.move_sel(-10),
            Key::Char('h') | Key::Left => self.tree.collapse(),
            Key::Char('l') | Key::Right => open = self.tree.expand(),
            Key::Enter | Key::Char('o') => open = self.tree.activate(),
            Key::Char('r') => self.tree.refresh(),
            Key::Esc | Key::Char('q') | Key::Tab => self.tree.focused = false,
            _ => {}
        }
        if let Some(p) = open {
            self.tree.focused = false;
            self.effects.push_back(Effect::Open(p.to_string_lossy().to_string()));
        }
        self.relayout();
    }

    // ----- status and echo -----

    pub fn pane_status(&self, win: usize) -> PaneStatus {
        let d = self.window_doc(win);
        let pos = self.window_cursor(win);
        let lines = d.text.line_count();
        let name = match (&d.label, &d.path) {
            (Some(l), _) => l.clone(),
            (None, Some(p)) => p.strip_prefix(&self.tree.root).unwrap_or(p).to_string_lossy().to_string(),
            (None, None) => "[No Name]".to_string(),
        };
        PaneStatus {
            name,
            modified: d.is_modified(),
            language: language_of(d.path.as_deref()),
            encoding: if d.protect.is_some() { "read-only" } else { d.enc.name() },
            eol: if d.crlf { "CRLF" } else { "LF" },
            line: pos.line + 1,
            col: pos.col + 1,
            percent: ((pos.line + 1) * 100 + lines / 2) / lines.max(1),
            active: win == self.active,
        }
    }

    /// Lines in the visual selection, for the hint on the echo line.
    pub fn visual_line_count(&self) -> usize {
        match self.mode {
            Mode::Visual(_) => {
                let a = self.text().pos_of(self.visual_anchor).line;
                let b = self.cursor_pos().line;
                a.abs_diff(b) + 1
            }
            _ => 0,
        }
    }

    pub fn echo(&self) -> Echo {
        let mode_text = match self.mode {
            Mode::Insert => "-- INSERT --",
            Mode::Replace => "-- REPLACE --",
            Mode::Visual(crate::cmd::VKind::Char) => "-- VISUAL --",
            Mode::Visual(crate::cmd::VKind::Line) => "-- VISUAL LINE --",
            Mode::Visual(crate::cmd::VKind::Block) => "-- VISUAL BLOCK --",
            _ => "",
        };
        let rec = self.recording().map(|r| format!("recording @{r}")).unwrap_or_default();
        let join = |a: &str, b: &str| match (a.is_empty(), b.is_empty()) {
            (true, _) => b.to_string(),
            (_, true) => a.to_string(),
            _ => format!("{a} {b}"),
        };

        if let Some(path) = &self.leader {
            let mut t = String::from("SPC");
            for c in path {
                t.push(' ');
                t.push_str(&leader::key_label(*c));
            }
            return Echo { text: t, error: false, kind: EchoKind::Pending };
        }
        let pending = self.pending_keys();
        if !pending.is_empty() {
            return Echo { text: join(pending, &rec), error: false, kind: EchoKind::Pending };
        }
        if let Some(m) = &self.msg {
            if m.error || mode_text.is_empty() {
                return Echo { text: join(&m.text, ""), error: m.error, kind: EchoKind::Message };
            }
        }
        let text = join(mode_text, &rec);
        if text.is_empty() && self.mode == Mode::Normal {
            if let Some((m, sev)) = self.diag_message_at_cursor() {
                return Echo { text: format!("{}: {}", sev.label(), m), error: sev == crate::ide::Severity::Error, kind: EchoKind::Message };
            }
        }
        let kind = if text.is_empty() { EchoKind::Empty } else { EchoKind::Mode };
        Echo { text, error: false, kind }
    }

    pub fn which_key(&self) -> Option<WhichKey> {
        if let Some(p) = &self.leader {
            return self.leader_tree.view(p);
        }
        if matches!(self.mode, Mode::Normal | Mode::Visual(_)) {
            if let Some(op) = self.pending_op() {
                return Some(leader::operator_view(op));
            }
        }
        None
    }

    // ----- key interception -----

    /// Handles the keys that belong to the shell. Returns true when consumed.
    pub(crate) fn shell_key(&mut self, ev: KeyEvent) -> bool {
        if self.mode != Mode::Normal {
            return false;
        }
        if self.leader.is_some() {
            self.leader_key(ev);
            return true;
        }
        if self.ctrl_w {
            self.ctrl_w = false;
            if let Key::Char(c) = ev.key {
                self.wincmd(c);
            } else {
                match ev.key {
                    Key::Left => self.wincmd('h'),
                    Key::Down => self.wincmd('j'),
                    Key::Up => self.wincmd('k'),
                    Key::Right => self.wincmd('l'),
                    _ => {}
                }
            }
            return true;
        }
        if let Some(b) = self.bracket.take() {
            match (b, ev.key) {
                (']', Key::Char('b')) => self.next_buffer(false),
                ('[', Key::Char('b')) => self.next_buffer(true),
                (']', Key::Char('q')) => self.next_location(false),
                ('[', Key::Char('q')) => self.next_location(true),
                (']', Key::Char('d')) => self.exec_ex("dnext"),
                ('[', Key::Char('d')) => self.exec_ex("dprev"),
                _ => {
                    self.normal_key(KeyEvent::ch(b));
                    self.normal_key(ev);
                }
            }
            return true;
        }
        if !self.parser.is_idle() {
            return false;
        }
        if self.tree.focused {
            return match ev.key {
                Key::Char(' ') if !ev.mods.ctrl => {
                    self.leader = Some(Vec::new());
                    true
                }
                Key::Char(':') | Key::Char('/') => false,
                Key::Char('w') if ev.mods.ctrl => {
                    self.ctrl_w = true;
                    true
                }
                _ => {
                    self.tree_key(ev);
                    true
                }
            };
        }
        if self.view_key(ev) {
            return true;
        }
        match ev.key {
            Key::Char(' ') if !ev.mods.ctrl && !ev.mods.alt => {
                self.msg = None;
                self.leader = Some(Vec::new());
                true
            }
            Key::Char('w') if ev.mods.ctrl => {
                self.ctrl_w = true;
                true
            }
            Key::Char(c @ ('[' | ']')) if !ev.mods.ctrl && !ev.mods.alt => {
                self.bracket = Some(c);
                true
            }
            Key::Char('x') if ev.mods.alt => {
                self.start_cmdline(CmdlineKind::Ex, "");
                true
            }
            _ => false,
        }
    }

    fn leader_key(&mut self, ev: KeyEvent) {
        let Some(mut path) = self.leader.take() else { return };
        match ev.key {
            Key::Esc => {}
            Key::Backspace => {
                if path.pop().is_some() {
                    self.leader = Some(path);
                }
            }
            Key::Char(c) if !ev.mods.ctrl && !ev.mods.alt => {
                let found = self
                    .leader_tree
                    .walk(&path)
                    .unwrap_or(&self.leader_tree.root)
                    .iter()
                    .find(|n| n.key == c)
                    .map(|n| n.kind.clone());
                match found {
                    Some(kind) => match kind {
                        Kind::Group(_) => {
                            path.push(c);
                            self.leader = Some(path);
                        }
                        Kind::Run(line) => self.exec_ex(&line),
                        Kind::Prefill(text) => self.start_cmdline(CmdlineKind::Ex, &text),
                        Kind::Keys(keys) => self.feed_keys(&keys),
                    },
                    None => {
                        let mut shown = String::from("SPC");
                        for p in path.iter().chain(std::iter::once(&c)) {
                            shown.push(' ');
                            shown.push_str(&leader::key_label(*p));
                        }
                        self.error(format!("{shown} is not bound"));
                    }
                }
            }
            _ => {}
        }
    }

    /// Runs an Ex line as if typed, as one undo step.
    pub(crate) fn exec_ex(&mut self, line: &str) {
        self.begin_tx();
        self.run_ex(line);
        self.finish_tx();
    }

    /// The Normal-mode path without the shell's interception.
    pub(crate) fn normal_key(&mut self, ev: KeyEvent) {
        if self.mode == Mode::Normal && self.parser.is_idle() && self.multi_key(ev) {
            return;
        }
        let ctx = crate::vim::ParseCtx { visual: self.visual_kind(), recording: self.macro_rec.is_some() };
        if self.parser.is_idle() {
            self.msg = None;
        }
        if let crate::vim::Parse::Done(cmd) = self.parser.feed(ev, &ctx) {
            self.exec_multi(cmd);
        }
    }

    // ----- opening files -----

    /// Shows `doc`: reuses a buffer that already has this path, and replaces
    /// the empty buffer a fresh editor starts with.
    pub(crate) fn show_or_reuse(&mut self, doc: Document) {
        if let Some(p) = &doc.path {
            if let Some(i) = self.docs.iter().position(|d| d.path.as_ref() == Some(p)) {
                self.switch_buffer(i);
                return;
            }
        }
        let cur = self.wins[self.active].doc;
        let used_elsewhere = self.wins.iter().enumerate().any(|(i, w)| i != self.active && w.doc == cur);
        let d = &self.docs[cur];
        let has_path = doc.path.is_some();
        if d.path.is_none() && d.label.is_none() && !d.is_modified() && d.text.len_chars() == 0 && !used_elsewhere {
            self.docs[cur] = doc;
            if has_path {
                self.effects.push_back(crate::editor::Effect::Opened(cur));
            }
            let w = &mut self.wins[self.active];
            w.cursor = 0;
            w.top = 0;
            w.left = 0;
            w.want = 0;
            self.mode = Mode::Normal;
            self.insert = None;
        } else {
            self.docs.push(doc);
            let i = self.docs.len() - 1;
            if has_path {
                self.effects.push_back(crate::editor::Effect::Opened(i));
            }
            let old = self.wins[self.active].doc;
            self.docs[old].last_cursor = self.wins[self.active].cursor;
            self.docs[old].last_top = self.wins[self.active].top;
            let w = &mut self.wins[self.active];
            w.doc = i;
            w.cursor = 0;
            w.top = 0;
            w.left = 0;
            w.want = 0;
            self.mode = Mode::Normal;
            self.insert = None;
        }
        self.relayout();
        self.reveal_current();
    }
}

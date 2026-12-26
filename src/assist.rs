//! Connects the editor to language servers: sends the text of open files,
//! turns answers into diagnostics, colors, completions and edits, and runs
//! the Ex commands that ask for them (`hover`, `definition`, `complete`,
//! `format`, `rename`, `action`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use oxidy_core::{Diagnostic, DocKind, EditAt, MenuItem, OutKind, Pos, Severity};

use crate::core::editor::Editor;
use crate::lsp::hub::{self, Action, Event, FileEdit, Hub, Item, Place, TextEdit};
use crate::plugins::config::Config;
use crate::syntax::{col_from_utf16, col_to_utf16, decode_semantic};

/// Changes are sent this long after the last keystroke.
const DEBOUNCE: Duration = Duration::from_millis(80);

#[derive(Default)]
pub struct Assist {
    hub: Hub,
    /// The absolute path of each document, by the path the document has.
    abs_of: HashMap<PathBuf, PathBuf>,
    /// Version of each file's text that the server has.
    sent: HashMap<PathBuf, u64>,
    /// Files whose text changed since the server last saw it.
    dirty: HashSet<PathBuf>,
    /// The version of each file at the last frame, to notice a new keystroke.
    observed: HashMap<PathBuf, u64>,
    /// When the text last changed; the pause is counted from here.
    changed_at: Option<Instant>,
    /// Files with a semantic token request in flight, and files that need another one.
    inflight: HashSet<PathBuf>,
    again: HashSet<PathBuf>,
    have_tokens: HashSet<PathBuf>,
    /// Where the last completion request came from: document, line.
    completing: Option<(usize, usize)>,
    actions: Vec<Action>,
    /// The file the actions in the list were asked for; a command goes to the server of that file.
    actions_for: Option<PathBuf>,
    /// A write that waits for the server to format the file first.
    saving: Option<SaveWait>,
    /// How long a write waits for the formatter before it goes ahead unformatted.
    format_wait: Duration,
}

/// A write held back until the server answers its format request.
struct SaveWait {
    path: PathBuf,
    /// The text version the server was asked to format. Edits for another version do not fit.
    version: u64,
    since: Instant,
}

/// How long a write waits for the formatter by default.
const FORMAT_WAIT: Duration = Duration::from_secs(3);

fn kind_letter(kind: u8) -> char {
    match kind {
        2 | 3 | 4 => 'f',
        5 | 10 => 'p',
        6 => 'v',
        7 | 8 | 13 | 22 | 25 => 't',
        9 => 'M',
        14 => 'k',
        15 => 's',
        17 | 19 => 'F',
        12 | 20 | 21 => 'c',
        _ => '.',
    }
}

fn chars_of(line: &str) -> Vec<char> {
    line.chars().collect()
}

/// The text a server should see: what is on disk, so it counts the final newline too.
/// Without it a formatter wants to add the newline and each format adds a blank line.
fn server_text(d: &oxidy_core::Document) -> String {
    let mut text = d.text.to_string();
    if d.final_newline && !text.is_empty() {
        text.push('\n');
    }
    text
}

impl Assist {
    pub fn new() -> Self {
        Self { format_wait: FORMAT_WAIT, ..Self::default() }
    }

    /// A write waits for the server to format the file, and goes ahead when the server has
    /// answered, failed, or taken too long.
    fn begin_format_save(&mut self, ed: &mut Editor) {
        let Some(doc) = ed.core.format_waiting_doc() else { return };
        let root = ed.core.tree.root.clone();
        let abs = ed.core.docs.get(doc).and_then(|d| d.path.clone()).map(|p| self.absolute(&root, &p));
        let Some(abs) = abs.filter(|a| self.hub.is_open(a) && self.hub.can_format(a)) else {
            ed.core.finish_format_save();
            return;
        };
        // the server formats the text it has: send what was typed in the last moments first
        if self.sent.get(&abs).is_some_and(|v| *v != ed.core.docs[doc].version) {
            self.dirty.insert(abs.clone());
        }
        self.flush(ed);
        self.saving = Some(SaveWait { path: abs.clone(), version: ed.core.docs[doc].version, since: Instant::now() });
        self.hub.format(&abs, ed.core.tab_width_of(doc), ed.core.expand_tab_of(doc));
    }

    /// The write that waited goes ahead, and the message says why the file is not formatted.
    fn finish_unformatted(&mut self, ed: &mut Editor, why: &str) {
        self.saving = None;
        ed.core.finish_format_save();
        let note = ed.core.message().map(|m| m.text.clone()).unwrap_or_default();
        ed.core.report_error(if note.is_empty() { format!("not formatted: {why}") } else { format!("{note}; not formatted: {why}") });
    }

    /// The absolute form of a document path, remembered after the first lookup.
    fn absolute(&mut self, root: &Path, path: &Path) -> PathBuf {
        if let Some(a) = self.abs_of.get(path) {
            return a.clone();
        }
        let joined = if path.is_absolute() { path.to_path_buf() } else { root.join(path) };
        let abs = std::fs::canonicalize(&joined).unwrap_or(joined);
        self.abs_of.insert(path.to_path_buf(), abs.clone());
        abs
    }

    /// The document that holds `abs`, and the path it is stored under.
    fn doc_for(&self, ed: &Editor, abs: &Path) -> Option<usize> {
        ed.core.docs.iter().position(|d| {
            d.path.as_ref().is_some_and(|p| p == abs || self.abs_of.get(p).is_some_and(|a| a == abs))
        })
    }

    fn line_text(&self, ed: &Editor, abs: &Path, line: usize) -> String {
        if let Some(i) = self.doc_for(ed, abs) {
            let t = &ed.core.docs[i].text;
            return if line < t.line_count() { t.line_string(line) } else { String::new() };
        }
        std::fs::read_to_string(abs).ok().and_then(|s| s.lines().nth(line).map(|l| l.to_string())).unwrap_or_default()
    }

    fn to_core(&self, ed: &Editor, abs: &Path, p: hub::Pos) -> Pos {
        let chars = chars_of(&self.line_text(ed, abs, p.line));
        Pos { line: p.line, col: col_from_utf16(&chars, p.col) }
    }

    fn to_lsp(&self, ed: &Editor, abs: &Path, p: Pos) -> hub::Pos {
        let chars = chars_of(&self.line_text(ed, abs, p.line));
        hub::Pos { line: p.line, col: col_to_utf16(&chars, p.col) }
    }

    fn active_abs(&mut self, ed: &Editor) -> Option<(usize, PathBuf)> {
        let i = ed.core.w().doc;
        let d = &ed.core.docs[i];
        if !matches!(d.kind, DocKind::File) {
            return None;
        }
        let root = ed.core.tree.root.clone();
        let abs = self.absolute(&root, d.path.as_ref()?);
        Some((i, abs))
    }

    /// Runs once per frame: opens new files, sends changes after a pause,
    /// and takes in what the servers have answered. True when the screen may need a redraw.
    pub fn sync(&mut self, ed: &mut Editor, config: &Config) -> bool {
        let root = ed.core.tree.root.clone();
        let mut changed = false;

        for i in 0..ed.core.docs.len() {
            let d = &ed.core.docs[i];
            if !matches!(d.kind, DocKind::File) {
                continue;
            }
            let Some(path) = d.path.clone() else { continue };
            let version = d.version;
            let abs = self.absolute(&root, &path);
            match self.sent.get(&abs) {
                Some(v) if *v == version => {}
                Some(_) => {
                    // every new version restarts the pause
                    if self.observed.insert(abs.clone(), version) != Some(version) {
                        self.changed_at = Some(Instant::now());
                    }
                    self.dirty.insert(abs);
                }
                None => {
                    changed = true;
                    ed.syntax.track(&path.to_string_lossy());
                    let text = server_text(&ed.core.docs[i]);
                    if self.hub.open(&abs, &text, &root, &config.lsps) {
                        self.have_tokens.remove(&abs);
                        self.request_tokens(&abs);
                    }
                    self.sent.insert(abs, version);
                }
            }
        }

        changed |= self.close_gone(ed);

        if self.changed_at.is_some_and(|t| t.elapsed() >= DEBOUNCE) {
            self.flush(ed);
            changed = true;
        }

        let serving = self.active_abs(ed).is_some_and(|(_, abs)| self.hub.is_open(&abs));
        ed.core.set_assist(serving);

        for event in self.hub.poll() {
            changed = true;
            self.on_event(ed, event);
        }
        if self.saving.as_ref().is_some_and(|w| w.since.elapsed() >= self.format_wait) {
            self.finish_unformatted(ed, "the language server did not answer");
            changed = true;
        }
        changed
    }

    /// Tells the servers about files whose buffer is gone, and drops what is kept for them.
    fn close_gone(&mut self, ed: &mut Editor) -> bool {
        let gone: Vec<PathBuf> = self.sent.keys().filter(|abs| self.doc_for(ed, abs).is_none()).cloned().collect();
        for abs in &gone {
            self.hub.close(abs);
            self.sent.remove(abs);
            self.observed.remove(abs);
            self.dirty.remove(abs);
            self.inflight.remove(abs);
            self.again.remove(abs);
            self.have_tokens.remove(abs);
            let paths: Vec<PathBuf> = self.abs_of.iter().filter(|(_, a)| *a == abs).map(|(p, _)| p.clone()).collect();
            for p in paths {
                ed.syntax.forget(&p.to_string_lossy());
                self.abs_of.remove(&p);
            }
        }
        !gone.is_empty()
    }

    /// Sends every pending change to the servers now.
    fn flush(&mut self, ed: &mut Editor) {
        self.changed_at = None;
        for abs in std::mem::take(&mut self.dirty) {
            let Some(i) = self.doc_for(ed, &abs) else { continue };
            let d = &ed.core.docs[i];
            let text = server_text(d);
            self.sent.insert(abs.clone(), d.version);
            self.hub.change(&abs, &text);
            self.request_tokens(&abs);
        }
    }

    fn request_tokens(&mut self, abs: &Path) {
        if !self.hub.is_open(abs) {
            return;
        }
        if self.inflight.contains(abs) {
            self.again.insert(abs.to_path_buf());
        } else {
            self.inflight.insert(abs.to_path_buf());
            self.hub.semantic_tokens(abs);
        }
    }

    fn token_done(&mut self, abs: &Path) {
        self.inflight.remove(abs);
        if self.again.remove(abs) {
            self.request_tokens(abs);
        }
    }

    fn on_event(&mut self, ed: &mut Editor, event: Event) {
        match event {
            Event::Ready(name) => {
                let open: Vec<PathBuf> = self.sent.keys().cloned().collect();
                for abs in open {
                    self.request_tokens(&abs);
                }
                ed.core.set_message(format!("lsp: {name} started"));
            }
            Event::Error(text) => ed.core.report_error(format!("lsp: {text}")),
            Event::Diagnostics { path, items } => {
                let list: Vec<Diagnostic> = items
                    .into_iter()
                    .map(|d| {
                        let p = self.to_core(ed, &path, d.range.start);
                        Diagnostic {
                            line: p.line,
                            col: p.col,
                            severity: match d.severity {
                                1 => Severity::Error,
                                2 => Severity::Warning,
                                3 => Severity::Info,
                                _ => Severity::Hint,
                            },
                            message: d.message.lines().next().unwrap_or("").to_string(),
                        }
                    })
                    .collect();
                // the core finds a file's problems by the path its document has
                let key = self.doc_for(ed, &path).and_then(|i| ed.core.docs[i].path.clone()).unwrap_or(path.clone());
                ed.core.set_diagnostics(key, list);
                // the first problems arrive once the server has read the project; colors can follow
                if !self.have_tokens.contains(&path) {
                    self.request_tokens(&path);
                }
            }
            Event::Semantic { path, data, types } => {
                self.token_done(&path);
                self.have_tokens.insert(path.clone());
                let Some(i) = self.doc_for(ed, &path) else { return };
                let Some(key) = ed.core.docs[i].path.clone() else { return };
                let doc = &ed.core.docs[i];
                let rows = decode_semantic(&data, &types, &|r| {
                    if r < doc.text.line_count() { doc.text.line_string(r) } else { String::new() }
                });
                ed.syntax.set_semantic(&key.to_string_lossy(), rows);
            }
            Event::SemanticFailed(path) => self.token_done(&path),
            Event::Hover(text) => match text {
                Some(t) => ed.core.show_popup(&t),
                None => ed.core.set_message("No information here"),
            },
            Event::Definition(places) => self.show_places(ed, places),
            Event::Completion { path, items } => {
                let Some((doc, line)) = self.completing.take() else { return };
                if self.doc_for(ed, &path) != Some(doc) {
                    return;
                }
                let items: Vec<MenuItem> = items.into_iter().take(400).map(|i| self.menu_item(ed, &path, doc, line, i)).collect();
                ed.core.set_completion(doc, line, items);
            }
            Event::Format { path, edits } if self.saving.as_ref().is_some_and(|w| w.path == path) => {
                let wait = self.saving.take().expect("checked above");
                let fresh = self.doc_for(ed, &path).is_some_and(|i| ed.core.docs[i].version == wait.version);
                if fresh && !edits.is_empty() {
                    self.apply(ed, vec![FileEdit { path, edits }]);
                }
                ed.core.finish_format_save();
                if !fresh {
                    // the edits are for the text the server saw, not for what is in the buffer now
                    let note = ed.core.message().map(|m| m.text.clone()).unwrap_or_default();
                    ed.core.report_error(format!("{note}; not formatted: the buffer changed meanwhile"));
                }
            }
            Event::FormatFailed { path, reason } => {
                if self.saving.as_ref().is_some_and(|w| w.path == path) {
                    self.finish_unformatted(ed, &reason);
                }
            }
            Event::Format { path, edits } => {
                if edits.is_empty() {
                    ed.core.set_message("format: nothing to change");
                } else {
                    let n = self.apply(ed, vec![FileEdit { path, edits }]);
                    ed.core.set_message(format!("format: {n} change{}", if n == 1 { "" } else { "s" }));
                }
            }
            Event::Rename(files) => {
                if files.is_empty() {
                    ed.core.set_message("rename: nothing to change");
                    return;
                }
                let names = files.len();
                let n = self.apply(ed, files);
                ed.core.set_message(format!(
                    "rename: {n} change{} in {names} file{}, not saved yet",
                    if n == 1 { "" } else { "s" },
                    if names == 1 { "" } else { "s" }
                ));
            }
            Event::ApplyEdit { label, files } => {
                let names = files.len();
                let n = self.apply(ed, files);
                let what = if label.is_empty() { "language server".to_string() } else { label };
                ed.core.set_message(format!(
                    "{what}: {n} change{} in {names} file{}, not saved yet",
                    if n == 1 { "" } else { "s" },
                    if names == 1 { "" } else { "s" }
                ));
            }
            Event::CommandDone(title) => ed.core.set_message(format!("{title}: done")),
            Event::Progress(text) => ed.core.set_activity(text),
            Event::Actions(list) => {
                if list.is_empty() {
                    ed.core.set_message("No code actions here");
                    return;
                }
                let text: String = list.iter().enumerate().map(|(i, a)| format!("{:>2}  {}\n", i + 1, a.title)).collect();
                self.actions = list;
                ed.core.show_output("*actions*", OutKind::Actions, None, &text);
            }
        }
    }

    /// A menu item for a server's completion. Its edit starts at a column, when it is on the line
    /// the menu was asked for.
    fn menu_item(&self, ed: &Editor, path: &Path, _doc: usize, line: usize, i: Item) -> MenuItem {
        let start = i
            .edit
            .as_ref()
            .map(|e| self.to_core(ed, path, e.range.start))
            .filter(|p| p.line == line)
            .map(|p| p.col);
        let extra = i
            .extra
            .iter()
            .map(|e| EditAt { start: self.to_core(ed, path, e.range.start), end: self.to_core(ed, path, e.range.end), text: e.new_text.clone() })
            .collect();
        MenuItem { label: i.label, detail: i.detail, kind: kind_letter(i.kind), insert: i.insert, filter: i.filter, snippet: i.snippet, start, extra }
    }

    fn show_places(&mut self, ed: &mut Editor, places: Vec<Place>) {
        match places.len() {
            0 => ed.core.set_message("No definition found"),
            1 => {
                let p = &places[0];
                let c = self.to_core(ed, &p.path, p.pos);
                ed.core.jump_to(&p.path.to_string_lossy(), c.line + 1, c.col + 1);
            }
            _ => {
                let text: String = places
                    .iter()
                    .map(|p| {
                        let c = self.to_core(ed, &p.path, p.pos);
                        let shown = p.path.strip_prefix(&ed.core.tree.root).unwrap_or(&p.path);
                        format!("{}:{}:{}: {}\n", shown.display(), c.line + 1, c.col + 1, self.line_text(ed, &p.path, c.line).trim())
                    })
                    .collect();
                ed.core.show_output("*definitions*", OutKind::Locations, None, &text);
                ed.core.cursor_to_first_location("*definitions*");
            }
        }
    }

    /// Applies edits to documents, opening files that are not open yet. Returns the number of edits.
    fn apply(&mut self, ed: &mut Editor, files: Vec<FileEdit>) -> usize {
        let mut total = 0;
        for f in files {
            let Ok(doc) = ed.core.load_doc(&f.path) else {
                ed.core.report_error(format!("lsp: cannot open {}", f.path.display()));
                continue;
            };
            let edits: Vec<EditAt> = f
                .edits
                .iter()
                .map(|e: &TextEdit| EditAt {
                    start: self.to_core(ed, &f.path, e.range.start),
                    end: self.to_core(ed, &f.path, e.range.end),
                    text: e.new_text.clone(),
                })
                .collect();
            total += ed.core.apply_edits(doc, edits);
        }
        total
    }

    /// Runs one of the language Ex commands. False when `name` is not one.
    pub fn handle(&mut self, name: &str, rest: &str, ed: &mut Editor) -> bool {
        match name {
            "hover" | "definition" | "complete" | "format" | "formatsave" | "rename" | "action" | "actionrun" | "lsp" => {}
            _ => return false,
        }
        let arg = rest.trim();

        if name == "formatsave" {
            self.begin_format_save(ed);
            return true;
        }

        if name == "actionrun" {
            let n: usize = arg.parse().unwrap_or(0);
            match n.checked_sub(1).and_then(|i| self.actions.get(i)).cloned() {
                Some(a) => {
                    let edits = self.apply(ed, a.edits);
                    let mut note = format!("{}: {edits} change{}", a.title, if edits == 1 { "" } else { "s" });
                    if let Some(c) = &a.command {
                        match self.actions_for.clone() {
                            Some(abs) if self.hub.is_open(&abs) => {
                                self.hub.execute_command(&abs, &a.title, c);
                                note = format!("{}: running", a.title);
                            }
                            _ => note.push_str(", but the command could not be sent"),
                        }
                    }
                    ed.core.set_message(note);
                }
                None => ed.core.report_error("No such action"),
            }
            return true;
        }
        if name == "lsp" {
            // a write that waits for a server that is being replaced would wait for nothing
            if matches!(arg, "stop" | "restart") && self.saving.take().is_some() {
                ed.core.finish_format_save();
            }
            let msg = match arg {
                "stop" => {
                    self.hub.shutdown();
                    self.sent.clear();
                    "lsp: stopped".to_string()
                }
                "restart" => {
                    self.hub = Hub::new();
                    self.sent.clear();
                    self.inflight.clear();
                    self.again.clear();
                    self.have_tokens.clear();
                    "lsp: restarting".to_string()
                }
                _ => {
                    let open = self.sent.keys().filter(|p| self.hub.is_open(p)).count();
                    format!("lsp: {open} file{} served; commands are stop and restart", if open == 1 { "" } else { "s" })
                }
            };
            ed.core.set_message(msg);
            return true;
        }

        let Some((doc, abs)) = self.active_abs(ed) else {
            ed.core.report_error("lsp: this buffer is not a file");
            return true;
        };
        // The server answers for the text it has. Send what was typed in the last moments
        // first, or a completion after "." is asked of the text from before the dot.
        if self.sent.get(&abs).is_some_and(|v| *v != ed.core.docs[doc].version) {
            self.dirty.insert(abs.clone());
        }
        if !self.dirty.is_empty() {
            self.flush(ed);
        }
        if !self.hub.is_open(&abs) {
            ed.core.report_error("lsp: no language server for this file");
            return true;
        }
        // the server has to see what the cursor sees
        self.flush(ed);
        let cursor = ed.core.cursor_pos();
        let at = self.to_lsp(ed, &abs, cursor);

        match name {
            "hover" => self.hub.hover(&abs, at),
            "definition" => self.hub.definition(&abs, at),
            "complete" => {
                self.completing = Some((doc, cursor.line));
                self.hub.completion(&abs, at);
            }
            "format" => self.hub.format(&abs, ed.core.tab_width_of(doc), ed.core.expand_tab_of(doc)),
            "rename" => {
                if arg.is_empty() {
                    ed.core.prompt_ex("rename ");
                } else {
                    self.hub.rename(&abs, at, arg);
                }
            }
            "action" => {
                self.actions_for = Some(abs.clone());
                self.hub.code_actions(&abs, hub::Range { start: at, end: at });
            }
            _ => {}
        }
        true
    }

    pub fn shutdown(&mut self) {
        self.hub.shutdown();
    }

    /// Tells the servers a file was written.
    pub fn saved(&mut self, ed: &Editor, doc: usize) {
        let Some(path) = ed.core.docs.get(doc).and_then(|d| d.path.clone()) else { return };
        if let Some(abs) = self.abs_of.get(&path).cloned() {
            self.hub.saved(&abs);
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::lsp::LspConfig;
    use crate::syntax::{Kind, Palette};
    use std::sync::mpsc::channel;

    #[test]
    fn the_server_sees_the_final_newline() {
        let mut d = oxidy_core::Document::from_str("a\nb\n");
        assert_eq!(server_text(&d), "a\nb\n");
        d = oxidy_core::Document::from_str("a\nb");
        assert_eq!(server_text(&d), "a\nb");
        d = oxidy_core::Document::from_str("");
        assert_eq!(server_text(&d), "");
    }

    #[test]
    fn completion_kinds_have_letters() {
        assert_eq!(kind_letter(3), 'f');
        assert_eq!(kind_letter(6), 'v');
        assert_eq!(kind_letter(22), 't');
        assert_eq!(kind_letter(99), '.');
    }

    const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/fake_lsp.py");

    struct Rig {
        ed: Editor,
        assist: Assist,
        config: Config,
        file: PathBuf,
    }

    fn rig(name: &str) -> Option<Rig> {
        rig_file(name, "a.zz")
    }

    fn rig_file(name: &str, file_name: &str) -> Option<Rig> {
        std::process::Command::new("python3").arg("--version").output().ok()?;
        let dir = std::env::temp_dir().join(format!("oxidy-assist-{}-{}", name, std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let dir = std::fs::canonicalize(&dir).ok()?;
        let file = dir.join(file_name);
        std::fs::write(&file, "fn x() {}\n").ok()?;
        let (tx, _rx) = channel();
        let mut ed = Editor::new(tx);
        ed.core.set_project_root(dir);
        ed.open_path(&file.to_string_lossy()).ok()?;
        let mut config = Config::default();
        config.lsps.insert("zz".into(), LspConfig { extensions: vec![], command: "python3".into(), args: vec![FAKE.into()] });
        Some(Rig { ed, assist: Assist::new(), config, file })
    }

    impl Rig {
        /// Runs sync until `done` is true, for up to five seconds.
        fn until(&mut self, what: &str, done: impl Fn(&Editor) -> bool) {
            let end = Instant::now() + Duration::from_secs(5);
            while Instant::now() < end {
                self.assist.sync(&mut self.ed, &self.config);
                if done(&self.ed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("timed out waiting for: {what}");
        }

        fn command(&mut self, name: &str, rest: &str) {
            assert!(self.assist.handle(name, rest, &mut self.ed));
        }

        /// Types an Ex line and passes what the engine hands to the host on, as the app does.
        fn ex(&mut self, line: &str) {
            self.ed.core.feed_keys(&format!(":{line}<CR>"));
            for effect in self.ed.core.take_effects() {
                if let oxidy_core::Effect::Ex(l) = effect {
                    let (name, rest) = l.split_once(' ').unwrap_or((l.as_str(), ""));
                    assert!(self.assist.handle(name, rest, &mut self.ed), "{l}");
                }
            }
        }

        fn on_disk(&self) -> String {
            std::fs::read_to_string(&self.file).unwrap()
        }

        fn format_on_save(&mut self) {
            let mut langs = oxidy_core::LangOpts::new();
            langs.insert("zz".into(), oxidy_core::LocalOpts { format_on_save: Some(true), ..Default::default() });
            self.ed.core.set_lang_opts(langs);
        }
    }

    #[test]
    fn a_write_formats_first_when_the_language_asks_for_it() {
        let Some(mut r) = rig("fos") else { return };
        r.format_on_save();
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.ex("w");
        assert!(r.ed.core.format_waiting(), "the write waits for the server");
        assert_eq!(r.on_disk(), "fn x() {}\n", "nothing is written before the answer");
        r.until("written", |e| !e.core.format_waiting());
        assert_eq!(r.on_disk(), "FORMATTED x() {}\n");
        assert_eq!(r.ed.core.text().to_string(), "FORMATTED x() {}");
        assert!(!r.ed.core.docs[0].is_modified(), "the buffer matches the file");
        r.ed.core.feed_keys("u");
        assert_eq!(r.ed.core.text().to_string(), "fn x() {}", "formatting is one undo step");
    }

    #[test]
    fn a_write_without_the_setting_is_not_held_back() {
        let Some(mut r) = rig("nofos") else { return };
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.ex("w");
        assert!(!r.ed.core.format_waiting());
        assert_eq!(r.on_disk(), "fn x() {}\n");
    }

    #[test]
    fn wq_quits_after_the_formatted_write() {
        let Some(mut r) = rig("fos-wq") else { return };
        r.format_on_save();
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.ex("wq");
        assert!(!r.ed.core.docs.is_empty());
        r.until("written", |e| !e.core.format_waiting());
        assert_eq!(r.on_disk(), "FORMATTED x() {}\n");
    }

    #[test]
    fn a_formatter_that_fails_does_not_stop_the_write() {
        let Some(mut r) = rig_file("fos-fail", "fails.zz") else { return };
        r.format_on_save();
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.ex("w");
        r.until("written", |e| !e.core.format_waiting());
        assert_eq!(r.on_disk(), "fn x() {}\n");
        let m = r.ed.core.message().unwrap().text.clone();
        assert!(m.contains("written") && m.contains("not formatted: formatter crashed"), "{m}");
    }

    #[test]
    fn a_formatter_that_never_answers_is_waited_for_only_a_while() {
        let Some(mut r) = rig_file("fos-silent", "silent.zz") else { return };
        r.format_on_save();
        r.assist.format_wait = Duration::from_millis(300);
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.ex("w");
        assert!(r.ed.core.format_waiting());
        r.until("written", |e| !e.core.format_waiting());
        assert_eq!(r.on_disk(), "fn x() {}\n");
        assert!(r.ed.core.message().unwrap().text.contains("did not answer"));
    }

    #[test]
    fn text_typed_while_the_server_formats_is_written_as_typed() {
        let Some(mut r) = rig("fos-typed") else { return };
        r.format_on_save();
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.ex("w");
        r.ed.core.feed_keys("A!<Esc>");
        r.until("written", |e| !e.core.format_waiting());
        assert_eq!(r.on_disk(), "fn x() {}!\n", "edits for the old text are not applied to the new");
        assert!(r.ed.core.message().unwrap().text.contains("buffer changed"));
    }

    #[test]
    fn the_formatter_is_told_the_language_s_indent_settings() {
        let Some(mut r) = rig_file("fmt-opts", "opts.zz") else { return };
        let mut langs = oxidy_core::LangOpts::new();
        langs.insert("zz".into(), oxidy_core::LocalOpts { tab_width: Some(3), expand_tab: Some(false), ..Default::default() });
        r.ed.core.set_lang_opts(langs);
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.ex("format");
        r.until("formatted", |e| e.core.text().to_string().starts_with("opts:"));
        assert!(r.ed.core.text().to_string().starts_with("opts:3:tabs"), "{}", r.ed.core.text());
    }

    #[test]
    fn stopping_the_server_lets_a_waiting_write_go() {
        let Some(mut r) = rig_file("fos-stop", "silent.zz") else { return };
        r.format_on_save();
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.ex("w");
        assert!(r.ed.core.format_waiting());
        r.command("lsp", "stop");
        assert!(!r.ed.core.format_waiting());
        assert_eq!(r.on_disk(), "fn x() {}\n");
    }

    #[test]
    fn problems_and_colors_arrive_for_an_open_file() {
        let Some(mut r) = rig("diag") else { return };
        r.until("diagnostics", |e| e.core.diagnostic_counts().0 == 1);
        // the message keeps its first line only
        assert_eq!(r.ed.core.diagnostics_of(0)[0].message, "boom");
        r.until("semantic tokens", |e| {
            let theme = crate::plugins::theme::Theme::default();
            let p = Palette::new(&theme);
            let c = e.syntax.colors(&e.core.docs[0].path.as_ref().unwrap().to_string_lossy(), 0, &|_| "fn x() {}".to_string(), &p);
            c[0] == p.color(Kind::Keyword) && c[1] == p.color(Kind::Keyword) && c[3] == p.fg
        });
    }

    #[test]
    fn hover_opens_a_popup() {
        let Some(mut r) = rig("hover") else { return };
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.command("hover", "");
        r.until("popup", |e| e.core.popup().is_some());
        assert_eq!(r.ed.core.popup().unwrap(), &["fn thing()".to_string(), "Does a thing.".to_string()]);
    }

    #[test]
    fn format_and_rename_edit_the_buffer_in_one_undo_step() {
        let Some(mut r) = rig("edit") else { return };
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.command("format", "");
        r.until("formatted", |e| e.core.text().to_string().starts_with("FORMATTED"));
        assert_eq!(r.ed.core.text().to_string(), "FORMATTED x() {}");
        r.command("rename", "zz");
        r.until("renamed", |e| e.core.text().to_string().starts_with("zzORMATTED"));
        r.ed.core.feed_keys("u");
        assert_eq!(r.ed.core.text().to_string(), "FORMATTED x() {}");
        r.ed.core.feed_keys("u");
        assert_eq!(r.ed.core.text().to_string(), "fn x() {}");
    }

    #[test]
    fn a_code_action_is_listed_and_applied_from_the_list() {
        let Some(mut r) = rig("action") else { return };
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.command("action", "");
        r.until("action list", |e| e.core.docs.iter().any(|d| d.label.as_deref() == Some("*actions*")));
        // Enter on the first line applies it and closes the list
        r.ed.feed_key(oxidy_core::KeyEvent::new(oxidy_core::Key::Enter));
        for line in std::mem::take(&mut r.ed.pending_ex) {
            let (name, rest) = line.split_once(' ').unwrap();
            r.command(name, rest);
        }
        assert!(r.ed.core.docs[0].text.to_string().starts_with("// fixed\nfn x()"));
    }

    #[test]
    fn a_snippet_from_the_server_walks_through_its_stops() {
        let Some(mut r) = rig("snippet") else { return };
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.ed.core.feed_keys("Asn");
        r.command("complete", "");
        r.until("menu", |e| e.core.menu().is_some());
        r.ed.core.feed_keys("<Tab>");
        assert_eq!(r.ed.core.text().to_string(), "fn x() {}snip(a, b)");
        assert!(r.ed.core.snippet_active());
        r.ed.core.feed_keys("X<Tab>Y<Tab>Z");
        assert_eq!(r.ed.core.text().to_string(), "fn x() {}snip(X, Y)Z");
    }

    #[test]
    fn a_completion_that_deletes_text_elsewhere_does_both() {
        let Some(mut r) = rig("snippet") else { return };
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.ed.core.feed_keys("Apf");
        r.command("complete", "");
        r.until("menu", |e| e.core.menu().is_some());
        r.ed.core.feed_keys("<Tab>");
        assert_eq!(r.ed.core.text().to_string(), "wrap()");
        assert_eq!(r.ed.core.cursor(), 5);
        r.ed.core.feed_keys("<Esc>u");
        assert_eq!(r.ed.core.text().to_string(), "fn x() {}");
    }

    #[test]
    fn a_code_action_that_is_a_server_command_runs_there_and_its_edit_is_applied() {
        let Some(mut r) = rig("command") else { return };
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        r.command("action", "");
        r.until("action list", |e| e.core.docs.iter().any(|d| d.label.as_deref() == Some("*actions*")));
        // the second line runs a command; the edit comes back as a request from the server
        r.command("actionrun", "2");
        r.until("the edit of the command", |e| e.core.docs[0].text.to_string().starts_with("// by command\nfn x()"));
    }

    #[test]
    fn a_request_sends_pending_typing_first() {
        let Some(mut r) = rig("flushfirst") else { return };
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        let abs = std::fs::canonicalize(&r.file).unwrap();
        r.ed.feed_key(oxidy_core::KeyEvent::ch('A'));
        r.ed.feed_key(oxidy_core::KeyEvent::ch('x'));
        // no sync ran since the keystroke, as when the key and the request come in one frame
        r.command("hover", "");
        assert!(r.assist.dirty.is_empty());
        assert_eq!(r.assist.sent[&abs], r.ed.core.docs[0].version);
    }

    #[test]
    fn a_deleted_buffer_is_closed_on_the_server() {
        let Some(mut r) = rig("close") else { return };
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        let abs = std::fs::canonicalize(&r.file).unwrap();
        assert!(r.assist.hub.is_open(&abs));

        for c in ":bdelete".chars() {
            r.ed.feed_key(oxidy_core::KeyEvent::ch(c));
        }
        r.ed.feed_key(oxidy_core::KeyEvent::new(oxidy_core::Key::Enter));
        assert!(r.ed.core.docs.iter().all(|d| d.path.is_none()), "the buffer should be gone");
        r.assist.sync(&mut r.ed, &r.config);

        assert!(!r.assist.hub.is_open(&abs));
        assert!(!r.assist.sent.contains_key(&abs));
        assert!(!r.assist.observed.contains_key(&abs));
        assert!(r.assist.abs_of.is_empty());
    }

    #[test]
    fn a_change_is_sent_after_a_short_pause() {
        let Some(mut r) = rig("change") else { return };
        r.until("server ready", |e| e.core.diagnostic_counts().0 == 1);
        let abs = std::fs::canonicalize(&r.file).unwrap();
        let before = r.assist.sent[&abs];

        r.ed.feed_key(oxidy_core::KeyEvent::ch('A'));
        r.ed.feed_key(oxidy_core::KeyEvent::ch('x'));
        r.ed.feed_key(oxidy_core::KeyEvent::new(oxidy_core::Key::Esc));
        r.assist.sync(&mut r.ed, &r.config);
        // noticed, but not sent while the typing may still go on
        assert!(r.assist.dirty.contains(&abs));
        assert_eq!(r.assist.sent[&abs], before);

        std::thread::sleep(Duration::from_millis(120));
        r.assist.sync(&mut r.ed, &r.config);
        assert!(r.assist.dirty.is_empty());
        assert_eq!(r.assist.sent[&abs], r.ed.core.docs[0].version);
    }
}

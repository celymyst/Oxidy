use std::io;
use std::sync::mpsc::Sender;

use oxidy_core::{Effect, KeyEvent};

use crate::core::types::{BufferId, EditorEvent};
use crate::syntax::Syntax;

#[macro_export]
macro_rules! elog {
    ($editor:expr, $($arg:tt)*) => {{
        $editor.logs.push_persistent(format!($($arg)*));
    }};
}

#[macro_export]
macro_rules! notify {
    ($editor:expr, $duration:expr, $($arg:tt)*) => {{
        $editor.logs.push_notification(format!($($arg)*), $duration);
    }};
}

/// The editor as the app and the renderers see it.
///
/// Text, cursor, modes and every vim command live in `oxidy_core::Editor`.
/// This type adds what the core does not know about: syntax colors, the
/// event channel to the app, and the effects the core hands back.
pub struct Editor {
    pub core: oxidy_core::Editor,
    pub syntax: Syntax,
    pub event_sender: Sender<EditorEvent>,
    /// Ex commands the core did not recognise, waiting for the command manager.
    pub pending_ex: Vec<String>,
    /// Paths from `:e`, waiting for the app to open them.
    pub pending_open: Vec<String>,
    /// Current git branch of the project, empty outside a repository.
    pub branch: String,
}

impl Editor {
    pub fn new(event_sender: Sender<EditorEvent>) -> Self {
        Self {
            core: oxidy_core::Editor::new(),
            syntax: Syntax::default(),
            event_sender,
            pending_ex: Vec::new(),
            pending_open: Vec::new(),
            branch: String::new(),
        }
    }

    /// Reads the branch name from git. Leaves it empty when there is none.
    pub fn refresh_branch(&mut self) {
        let root = self.core.tree.root.clone();
        let run = |args: &[&str]| -> Option<String> {
            let out = std::process::Command::new("git").arg("-C").arg(&root).args(args).output().ok()?;
            if !out.status.success() {
                return None;
            }
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if s.is_empty() { None } else { Some(s) }
        };
        self.branch = match run(&["rev-parse", "--abbrev-ref", "HEAD"]) {
            Some(b) if b == "HEAD" => run(&["rev-parse", "--short", "HEAD"]).unwrap_or(b),
            Some(b) => b,
            None => String::new(),
        };
    }

    /// Opens `path`. A path that does not exist yet becomes an empty document
    /// that is created on the first `:w`.
    pub fn open_path(&mut self, path: &str) -> io::Result<()> {
        self.core.open_or_new(path)?;
        Ok(())
    }

    /// Feeds one key to the vim engine, then passes on what it changed.
    pub fn feed_key(&mut self, key: KeyEvent) {
        self.core.feed_key(key);
        self.sync();
    }

    /// Scrolls the view, for the mouse wheel.
    pub fn scroll_lines(&mut self, delta: isize) {
        self.core.scroll_lines(delta);
    }

    fn sync(&mut self) {
        let changes = self.core.doc_mut().drain_changes();
        if !changes.is_empty() {
            if let Some(path) = self.core.doc().path.as_ref().map(|p| p.to_string_lossy().to_string()) {
                for change in &changes {
                    self.syntax.apply_change(&path, change);
                }
            }
        }

        for effect in self.core.take_effects() {
            match effect {
                Effect::Quit { .. } => {
                    let _ = self.event_sender.send(EditorEvent::QuitRequested);
                }
                Effect::Saved(doc) => {
                    let _ = self.event_sender.send(EditorEvent::SaveRequested(BufferId(doc as u64)));
                    self.refresh_branch();
                }
                Effect::Open(path) => self.pending_open.push(path),
                Effect::Ex(line) => self.pending_ex.push(line),
            }
        }
    }

    /// Text of one line without its line break.
    pub fn line(&self, row: usize) -> String {
        self.core.text().line_string(row)
    }

    pub fn line_count(&self) -> usize {
        self.core.text().line_count()
    }

    /// Path of the open document as the language server and plugins see it.
    pub fn path(&self) -> String {
        self.core
            .doc()
            .path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
    }
}

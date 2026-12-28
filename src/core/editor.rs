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
    /// Paths of files read into new buffers, waiting for the `open` hooks.
    pub pending_opened: Vec<String>,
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
            pending_opened: Vec::new(),
            branch: String::new(),
        }
    }

    /// Reads the branch name of the project. Leaves it empty when there is none.
    ///
    /// The name comes from the repository's `HEAD` file, which costs a few microseconds. Git
    /// itself is asked only when that file cannot say (a different ref format, `GIT_DIR` set).
    pub fn refresh_branch(&mut self) {
        let root = self.core.tree.root.clone();
        let from_files = if std::env::var_os("GIT_DIR").is_some() { None } else { branch_from_files(&root) };
        self.branch = match from_files {
            Some(b) => b,
            None => branch_from_git(&root),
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

    /// Passes on what the core reported since the last key. A script that ran on the core calls
    /// this afterwards, so what it did reaches the syntax colors and the app.
    pub fn sync(&mut self) {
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
                Effect::Opened(doc) => {
                    if let Some(path) = self.core.buffer_path(doc) {
                        self.pending_opened.push(path);
                    }
                }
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

/// The branch named by the `HEAD` file of the repository that holds `start`. A detached head
/// gives the first seven digits of the commit. `Some("")` means there is no repository, and
/// `None` means the files did not give an answer.
fn branch_from_files(start: &std::path::Path) -> Option<String> {
    use std::fs;
    for dir in start.ancestors() {
        let dot = dir.join(".git");
        let Ok(meta) = fs::metadata(&dot) else { continue };
        let git_dir = if meta.is_dir() {
            dot
        } else {
            // a worktree or a submodule: the file says where the repository really is
            let text = fs::read_to_string(&dot).ok()?;
            let target = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
            dir.join(target)
        };
        let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
        let head = head.trim();
        if let Some(r) = head.strip_prefix("ref:") {
            let r = r.trim();
            if r == "refs/heads/.invalid" {
                return None;
            }
            return Some(r.strip_prefix("refs/heads/").or_else(|| r.strip_prefix("refs/")).unwrap_or(r).to_string());
        }
        if head.len() >= 7 && head.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(head[..7].to_string());
        }
        return None;
    }
    Some(String::new())
}

fn branch_from_git(root: &std::path::Path) -> String {
    let run = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git").arg("-C").arg(root).args(args).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    };
    match run(&["rev-parse", "--abbrev-ref", "HEAD"]) {
        Some(b) if b == "HEAD" => run(&["rev-parse", "--short", "HEAD"]).unwrap_or(b),
        Some(b) => b,
        None => String::new(),
    }
}

#[cfg(test)]
mod branch_tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oxidy-branch-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn repo(dir: &Path, head: &str) {
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".git/HEAD"), head).unwrap();
    }

    #[test]
    fn the_branch_comes_from_the_head_file() {
        let dir = scratch("plain");
        repo(&dir, "ref: refs/heads/feature/login\n");
        assert_eq!(branch_from_files(&dir).as_deref(), Some("feature/login"));
        // from a folder inside the repository
        fs::create_dir_all(dir.join("a/b")).unwrap();
        assert_eq!(branch_from_files(&dir.join("a/b")).as_deref(), Some("feature/login"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_detached_head_shows_seven_digits() {
        let dir = scratch("detached");
        repo(&dir, "0123456789abcdef0123456789abcdef01234567\n");
        assert_eq!(branch_from_files(&dir).as_deref(), Some("0123456"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_worktree_points_at_its_own_head() {
        let dir = scratch("worktree");
        let real = dir.join("main/.git/worktrees/wt");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("HEAD"), "ref: refs/heads/topic\n").unwrap();
        let wt = dir.join("wt");
        fs::create_dir_all(&wt).unwrap();
        fs::write(wt.join(".git"), "gitdir: ../main/.git/worktrees/wt\n").unwrap();
        assert_eq!(branch_from_files(&wt).as_deref(), Some("topic"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn files_that_do_not_say_leave_it_to_git() {
        let odd = scratch("odd");
        repo(&odd, "ref: refs/heads/.invalid\n");
        assert_eq!(branch_from_files(&odd), None);
        repo(&odd, "garbage");
        assert_eq!(branch_from_files(&odd), None);
        fs::remove_dir_all(&odd).ok();
    }
}

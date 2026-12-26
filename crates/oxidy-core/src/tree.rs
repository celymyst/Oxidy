//! The project file tree shown in the sidebar.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
}

pub struct FileTree {
    pub root: PathBuf,
    pub visible: bool,
    pub focused: bool,
    /// Index into `rows`.
    pub sel: usize,
    pub scroll: usize,
    rows: Vec<TreeRow>,
    expanded: HashSet<PathBuf>,
    built: bool,
}

/// Names that never show up in the tree.
fn hidden(name: &str) -> bool {
    matches!(name, ".git" | ".DS_Store" | ".hg" | ".svn")
}

impl FileTree {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            visible: false,
            focused: false,
            sel: 0,
            scroll: 0,
            rows: Vec::new(),
            expanded: HashSet::new(),
            built: false,
        }
    }

    pub fn rows(&self) -> &[TreeRow] {
        &self.rows
    }

    pub fn set_root(&mut self, root: PathBuf) {
        if root != self.root {
            self.root = root;
            self.expanded.clear();
            self.built = false;
            self.sel = 0;
            self.scroll = 0;
        }
    }

    /// Rebuilds the visible rows from disk. Keeps the selection on the same
    /// path when it still exists.
    pub fn refresh(&mut self) {
        let keep = self.rows.get(self.sel).map(|r| r.path.clone());
        let mut rows = Vec::new();
        self.walk(&self.root.clone(), 0, &mut rows);
        self.rows = rows;
        self.built = true;
        self.sel = keep
            .and_then(|p| self.rows.iter().position(|r| r.path == p))
            .unwrap_or(self.sel.min(self.rows.len().saturating_sub(1)));
    }

    pub fn ensure_built(&mut self) {
        if !self.built {
            // the first level is open so the tree is not just a closed folder
            self.refresh();
        }
    }

    fn walk(&self, dir: &Path, depth: usize, out: &mut Vec<TreeRow>) {
        let Ok(read) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<(String, PathBuf, bool)> = read
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                if hidden(&name) {
                    return None;
                }
                let path = e.path();
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false)
                    || (e.file_type().map(|t| t.is_symlink()).unwrap_or(false) && path.is_dir());
                Some((name, path, is_dir))
            })
            .collect();
        entries.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        for (name, path, is_dir) in entries {
            let expanded = is_dir && self.expanded.contains(&path);
            out.push(TreeRow { path: path.clone(), name, depth, is_dir, expanded });
            if expanded {
                self.walk(&path, depth + 1, out);
            }
        }
    }

    pub fn move_sel(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        self.sel = (self.sel as isize + delta).clamp(0, last as isize) as usize;
    }

    pub fn select_first(&mut self) {
        self.sel = 0;
    }

    pub fn select_last(&mut self) {
        self.sel = self.rows.len().saturating_sub(1);
    }

    /// Opens or closes the directory under the selection. Returns the path of
    /// a file when the selection is one.
    pub fn activate(&mut self) -> Option<PathBuf> {
        let row = self.rows.get(self.sel)?.clone();
        if row.is_dir {
            if !self.expanded.remove(&row.path) {
                self.expanded.insert(row.path);
            }
            self.refresh();
            None
        } else {
            Some(row.path)
        }
    }

    /// `h`: close the directory, or jump to the parent when already closed or on a file.
    pub fn collapse(&mut self) {
        let Some(row) = self.rows.get(self.sel).cloned() else { return };
        if row.is_dir && row.expanded {
            self.expanded.remove(&row.path);
            self.refresh();
        } else if row.depth > 0 {
            if let Some(i) = self.rows[..self.sel].iter().rposition(|r| r.depth < row.depth) {
                self.sel = i;
            }
        }
    }

    /// `l`: open a closed directory, or step into an open one.
    pub fn expand(&mut self) -> Option<PathBuf> {
        let row = self.rows.get(self.sel)?.clone();
        if !row.is_dir {
            return Some(row.path);
        }
        if !row.expanded {
            self.expanded.insert(row.path);
            self.refresh();
        } else if self.rows.get(self.sel + 1).is_some_and(|r| r.depth > row.depth) {
            self.sel += 1;
        }
        None
    }

    /// Opens the folders above `path` and selects it.
    pub fn reveal(&mut self, path: &Path) {
        if !path.starts_with(&self.root) {
            return;
        }
        let mut p = path.parent();
        while let Some(dir) = p {
            if dir == self.root || !dir.starts_with(&self.root) {
                break;
            }
            self.expanded.insert(dir.to_path_buf());
            p = dir.parent();
        }
        self.refresh();
        if let Some(i) = self.rows.iter().position(|r| r.path == path) {
            self.sel = i;
        }
    }

    /// Keeps the selection inside a window of `height` rows.
    pub fn fit(&mut self, height: usize) {
        let height = height.max(1);
        if self.sel < self.scroll {
            self.scroll = self.sel;
        } else if self.sel >= self.scroll + height {
            self.scroll = self.sel + 1 - height;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oxidy-tree-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/editor")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("src/editor/mode.rs"), "").unwrap();
        std::fs::write(dir.join("src/main.rs"), "").unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        std::fs::write(dir.join("README.md"), "").unwrap();
        dir
    }

    fn names(t: &FileTree) -> Vec<String> {
        t.rows().iter().map(|r| format!("{}{}", " ".repeat(r.depth), r.name)).collect()
    }

    #[test]
    fn directories_come_first_and_git_is_hidden() {
        let dir = sandbox("order");
        let mut t = FileTree::new(dir.clone());
        t.refresh();
        assert_eq!(names(&t), vec!["src", "Cargo.toml", "README.md"]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn activate_opens_a_directory_and_returns_files() {
        let dir = sandbox("open");
        let mut t = FileTree::new(dir.clone());
        t.refresh();
        assert_eq!(t.activate(), None);
        assert_eq!(names(&t), vec!["src", " editor", " main.rs", "Cargo.toml", "README.md"]);
        t.move_sel(2);
        assert_eq!(t.activate(), Some(dir.join("src/main.rs")));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn collapse_on_a_file_jumps_to_the_parent() {
        let dir = sandbox("collapse");
        let mut t = FileTree::new(dir.clone());
        t.refresh();
        t.activate();
        t.move_sel(2);
        t.collapse();
        assert_eq!(t.rows()[t.sel].name, "src");
        t.collapse();
        assert_eq!(names(&t), vec!["src", "Cargo.toml", "README.md"]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn reveal_opens_the_folders_above_a_file() {
        let dir = sandbox("reveal");
        let mut t = FileTree::new(dir.clone());
        t.reveal(&dir.join("src/editor/mode.rs"));
        assert_eq!(t.rows()[t.sel].name, "mode.rs");
        assert_eq!(t.rows()[t.sel].depth, 2);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn fit_scrolls_to_keep_the_selection_in_view() {
        let dir = sandbox("fit");
        let mut t = FileTree::new(dir.clone());
        t.refresh();
        t.select_last();
        t.fit(2);
        assert_eq!(t.scroll, 1);
        std::fs::remove_dir_all(dir).ok();
    }
}

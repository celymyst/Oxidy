//! Completion for the Ex command line: command names, paths, buffers and
//! the fuzzy `:find`.

use crate::editor::{CmdlineKind, Editor, Mode};
use crate::key::{Key, KeyEvent};
use crate::leader;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandKind {
    Command,
    File,
    Dir,
    Buffer,
}

impl CandKind {
    pub fn label(self) -> &'static str {
        match self {
            CandKind::Command => "command",
            CandKind::File => "file",
            CandKind::Dir => "dir",
            CandKind::Buffer => "buffer",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cand {
    /// What replaces the word being completed.
    pub text: String,
    /// What the popup shows.
    pub label: String,
    pub kind: CandKind,
    /// The keys that reach the same command, for named commands.
    pub keys: String,
    pub doc: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completions {
    pub items: Vec<Cand>,
    pub selected: Option<usize>,
}

/// A Tab cycle in progress: the line is rewritten as the selection moves.
#[derive(Clone, Debug)]
pub(crate) struct CompCycle {
    base: String,
    items: Vec<Cand>,
    sel: usize,
}

const MAX_ITEMS: usize = 50;
const MAX_FILES: usize = 20_000;

const PATH_COMMANDS: &[&str] = &["e", "edit", "w", "write", "sp", "split", "vs", "vsp", "vsplit", "r", "read", "sav", "saveas"];
const BUFFER_COMMANDS: &[&str] = &["b", "buffer", "bd", "bdelete", "bw", "bwipeout"];
const FIND_COMMANDS: &[&str] = &["find", "fin"];

/// Subsequence match with a score; higher is better.
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let q: Vec<char> = query.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    if q.is_empty() {
        return Some(0);
    }
    let base_start = text.rfind('/').map(|i| text[..i].chars().count() + 1).unwrap_or(0);
    let (mut qi, mut score) = (0usize, 0i32);
    let mut prev: Option<usize> = None;
    for (i, c) in t.iter().enumerate() {
        if qi < q.len() && *c == q[qi] {
            score += 10;
            if prev == Some(i.wrapping_sub(1)) && i > 0 {
                score += 15;
            }
            let boundary = i == 0 || matches!(t[i - 1], '/' | '_' | '-' | '.' | ' ');
            if boundary {
                score += 12;
            }
            if i >= base_start {
                score += 4;
            }
            prev = Some(i);
            qi += 1;
        }
    }
    if qi < q.len() {
        return None;
    }
    Some(score - t.len() as i32 / 4)
}

fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "target" | "node_modules" | "build" | "dist")
}

impl Editor {
    fn walk_files(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![(self.tree.root.clone(), 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(read) = std::fs::read_dir(&dir) else { continue };
            for e in read.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                let path = e.path();
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                if is_dir {
                    if depth < 12 && !skip_dir(&name) {
                        stack.push((path, depth + 1));
                    }
                } else if !name.starts_with('.') {
                    if let Ok(rel) = path.strip_prefix(&self.tree.root) {
                        out.push(rel.to_string_lossy().to_string());
                    }
                }
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
        out
    }

    /// Runs `f` on the project's files, as paths relative to the root. The
    /// list is read once per command-line session.
    fn with_files<R>(&self, f: impl FnOnce(&[String]) -> R) -> R {
        let mut cache = self.files_cache.borrow_mut();
        if cache.is_none() {
            *cache = Some(self.walk_files());
        }
        f(cache.as_deref().unwrap_or(&[]))
    }

    pub fn project_files(&self) -> Vec<String> {
        self.with_files(|f| f.to_vec())
    }

    /// Project files matching `query`, best first.
    pub fn find_files(&self, query: &str) -> Vec<String> {
        self.with_files(|files| {
            let mut v: Vec<(i32, &String)> = files.iter().filter_map(|f| fuzzy_score(query, f).map(|s| (s, f))).collect();
            v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())).then_with(|| a.1.cmp(b.1)));
            v.into_iter().take(200).map(|(_, f)| f.clone()).collect()
        })
    }

    fn complete_path(&self, arg: &str) -> Vec<Cand> {
        let (dir_part, prefix) = match arg.rfind('/') {
            Some(i) => (&arg[..=i], &arg[i + 1..]),
            None => ("", arg),
        };
        let dir: PathBuf = if dir_part.starts_with('/') { PathBuf::from(dir_part) } else { self.tree.root.join(dir_part) };
        let Ok(read) = std::fs::read_dir(&dir) else { return Vec::new() };
        let want_hidden = prefix.starts_with('.');
        let lower = prefix.to_lowercase();
        let mut found: Vec<(bool, String)> = read
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                if (!want_hidden && name.starts_with('.')) || name == ".git" {
                    return None;
                }
                if !name.to_lowercase().starts_with(&lower) {
                    return None;
                }
                let is_dir = e.path().is_dir();
                Some((is_dir, name))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
        found
            .into_iter()
            .take(MAX_ITEMS)
            .map(|(is_dir, name)| {
                let slash = if is_dir { "/" } else { "" };
                Cand {
                    text: format!("{dir_part}{name}{slash}"),
                    label: format!("{name}{slash}"),
                    kind: if is_dir { CandKind::Dir } else { CandKind::File },
                    keys: String::new(),
                    doc: String::new(),
                }
            })
            .collect()
    }

    /// The text before the word being completed, and the candidates for it.
    fn compute_candidates(&self) -> (String, Vec<Cand>) {
        let line = self.cmdline.as_str();
        let lead = line.len() - line.trim_start().len();
        let rest = &line[lead..];
        let Some(space) = rest.find(char::is_whitespace) else {
            // still typing the command name
            let q = rest;
            if q.is_empty() || !q.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                return (String::new(), Vec::new());
            }
            let mut hits: Vec<(bool, &leader::Named)> = leader::NAMED
                .iter()
                .filter(|n| n.name.contains(q))
                .map(|n| (n.name.starts_with(q), n))
                .collect();
            hits.sort_by_key(|(prefix, _)| !*prefix);
            let items = hits
                .into_iter()
                .take(MAX_ITEMS)
                .map(|(_, n)| Cand {
                    text: n.name.to_string(),
                    label: n.name.to_string(),
                    kind: CandKind::Command,
                    keys: n.keys.to_string(),
                    doc: n.doc.to_string(),
                })
                .collect();
            return (line[..lead].to_string(), items);
        };
        let cmd = rest[..space].trim_end_matches('!');
        let arg_start = lead + space + rest[space..].len() - rest[space..].trim_start().len();
        let arg = &line[arg_start..];
        let base = line[..arg_start].to_string();
        let items = if PATH_COMMANDS.contains(&cmd) {
            self.complete_path(arg)
        } else if BUFFER_COMMANDS.contains(&cmd) {
            self.buffers()
                .into_iter()
                .filter(|b| arg.is_empty() || b.name.contains(arg))
                .map(|b| Cand {
                    text: b.name.clone(),
                    label: b.name,
                    kind: CandKind::Buffer,
                    keys: (b.index + 1).to_string(),
                    doc: if b.modified { "modified".to_string() } else { String::new() },
                })
                .collect()
        } else if FIND_COMMANDS.contains(&cmd) && !arg.is_empty() {
            self.find_files(arg)
                .into_iter()
                .take(MAX_ITEMS)
                .map(|f| Cand { text: f.clone(), label: f, kind: CandKind::File, keys: String::new(), doc: String::new() })
                .collect()
        } else {
            Vec::new()
        };
        (base, items)
    }

    /// What the popup above the command line shows right now.
    pub fn completions(&self) -> Option<Completions> {
        if self.mode != Mode::Cmdline(CmdlineKind::Ex) {
            return None;
        }
        if let Some(c) = &self.comp {
            return Some(Completions { items: c.items.clone(), selected: Some(c.sel) });
        }
        let (_, items) = self.compute_candidates();
        if items.is_empty() {
            None
        } else {
            Some(Completions { items, selected: None })
        }
    }

    fn apply_cycle(&mut self) {
        if let Some(c) = &self.comp {
            self.cmdline = format!("{}{}", c.base, c.items[c.sel].text);
            self.cmdline_cursor = self.cmdline.chars().count();
        }
    }

    /// Tab, Shift-Tab, Ctrl-n and Ctrl-p on the Ex line. Returns true when
    /// the key was one of those.
    pub(crate) fn complete_key(&mut self, ev: KeyEvent) -> bool {
        if self.mode != Mode::Cmdline(CmdlineKind::Ex) {
            self.comp = None;
            return false;
        }
        let back = match ev.key {
            Key::Tab if ev.mods.shift => true,
            Key::Tab => false,
            Key::Char('n') if ev.mods.ctrl => false,
            Key::Char('p') if ev.mods.ctrl => true,
            _ => {
                self.comp = None;
                return false;
            }
        };
        match &mut self.comp {
            Some(c) => {
                let n = c.items.len();
                c.sel = if back { (c.sel + n - 1) % n } else { (c.sel + 1) % n };
            }
            None => {
                let (base, items) = self.compute_candidates();
                if items.is_empty() {
                    return true;
                }
                let sel = if back { items.len() - 1 } else { 0 };
                self.comp = Some(CompCycle { base, items, sel });
            }
        }
        self.apply_cycle();
        true
    }

    /// `:find`: open the best match for `query`.
    pub(crate) fn ex_find(&mut self, query: &str) {
        if query.is_empty() {
            self.start_cmdline(CmdlineKind::Ex, "find ");
            return;
        }
        let direct: &Path = Path::new(query);
        let hits = self.find_files(query);
        let pick = hits
            .iter()
            .find(|f| f.as_str() == query || Path::new(f.as_str()) == direct)
            .or_else(|| hits.first());
        match pick {
            Some(f) => {
                let full = self.tree.root.join(f);
                self.effects.push_back(crate::editor::Effect::Open(full.to_string_lossy().to_string()));
            }
            None => self.error(format!("E345: Can't find file \"{query}\" in path")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_prefers_basename_and_boundaries() {
        let a = fuzzy_score("mode", "src/editor/mode.rs").unwrap();
        let b = fuzzy_score("mode", "src/render/model_view.rs").unwrap();
        let c = fuzzy_score("mode", "src/some/odd/elements.rs").unwrap();
        assert!(a > b && b > c, "{a} {b} {c}");
        assert!(fuzzy_score("xyz", "src/main.rs").is_none());
    }

    #[test]
    fn empty_query_matches_everything() {
        assert_eq!(fuzzy_score("", "anything"), Some(0));
    }
}

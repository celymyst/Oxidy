//! Leader bindings (`SPC ...`), the which-key view of them, and the table of
//! named commands that the command line completes.

use crate::cmd::Op;

enum DefKind {
    Group(&'static [Def]),
    /// Runs an Ex line.
    Run(&'static str),
    /// Opens the command line with this text already typed.
    Prefill(&'static str),
    /// Feeds these keys as if typed.
    Keys(&'static str),
}

struct Def {
    key: char,
    desc: &'static str,
    pub kind: DefKind,
}

const fn run(key: char, desc: &'static str, line: &'static str) -> Def {
    Def { key, desc, kind: DefKind::Run(line) }
}

const fn group(key: char, desc: &'static str, kids: &'static [Def]) -> Def {
    Def { key, desc, kind: DefKind::Group(kids) }
}

static FILE: &[Def] = &[
    run('f', "find file", "find"),
    run('s', "save", "w"),
    run('a', "save all", "wa"),
    run('n', "new file", "enew"),
    run('e', "reload from disk", "e!"),
    run('t', "file tree", "tree"),
    run('d', "directory buffer", "oil"),
];

static BUFFER: &[Def] = &[
    Def { key: 'b', desc: "switch buffer", kind: DefKind::Prefill("buffer ") },
    run('d', "close buffer", "bdelete"),
    run('n', "next buffer", "bnext"),
    run('p', "previous buffer", "bprevious"),
    run('l', "list buffers", "ls"),
    run('s', "scratch buffer", "scratch"),
    run('a', "save all", "wa"),
    run('r', "reload from disk", "e!"),
];

static WINDOW: &[Def] = &[
    run('s', "split below", "split"),
    run('v', "split right", "vsplit"),
    run('c', "close window", "close"),
    run('o', "only this window", "only"),
    run('w', "next window", "wincmd w"),
    run('h', "focus left", "wincmd h"),
    run('j', "focus down", "wincmd j"),
    run('k', "focus up", "wincmd k"),
    run('l', "focus right", "wincmd l"),
];

static PROJECT: &[Def] = &[
    run('f', "find file", "find"),
    run('t', "file tree", "tree"),
    Def { key: 'g', desc: "grep project", kind: DefKind::Prefill("grep ") },
    run('c', "compile", "compile"),
];

static GIT: &[Def] = &[
    run('s', "status", "gstatus"),
    run('d', "diff of this file", "gdiff"),
    run('b', "branch", "gbranch"),
];

static SEARCH: &[Def] = &[
    Def { key: 's', desc: "search in buffer", kind: DefKind::Keys("/") },
    Def { key: 'p', desc: "grep project", kind: DefKind::Prefill("grep ") },
    run('h', "clear highlight", "noh"),
];

static CODE: &[Def] = &[
    run('d', "diagnostics", "diag"),
    run('n', "next diagnostic", "dnext"),
    run('p', "previous diagnostic", "dprev"),
    run('a', "code action", "action"),
    Def { key: 'r', desc: "rename symbol", kind: DefKind::Prefill("rename ") },
    run('f', "format buffer", "format"),
    run('c', "compile", "compile"),
    run('h', "hover", "hover"),
];

static TOGGLE: &[Def] = &[
    run('t', "file tree", "tree"),
    run('u', "undo tree", "undotree"),
    run('n', "line numbers", "set number!"),
    run('r', "relative numbers", "set relativenumber!"),
    run('h', "search highlight", "noh"),
];

static HELP: &[Def] = &[
    run('h', "help", "help"),
    run('c', "list commands", "commands"),
    run('k', "list keys", "keys"),
    run('d', "describe a key", "describe-key"),
    Def { key: 'f', desc: "describe a command", kind: DefKind::Prefill("describe-command ") },
];

static QUIT: &[Def] = &[
    run('q', "quit", "q"),
    run('w', "save and quit", "wq"),
    run('a', "quit all", "qa"),
    run('!', "quit without saving", "qa!"),
];

static STANDARD: &[Def] = &[
    run(' ', "find file", "find"),
    group('f', "+file", FILE),
    group('b', "+buffer", BUFFER),
    group('w', "+window", WINDOW),
    group('p', "+project", PROJECT),
    group('g', "+git", GIT),
    group('s', "+search", SEARCH),
    group('c', "+code", CODE),
    group('t', "+toggle", TOGGLE),
    group('h', "+help", HELP),
    run('e', "file tree", "tree"),
    Def { key: ':', desc: "run command", kind: DefKind::Keys(":") },
    Def { key: '/', desc: "grep project", kind: DefKind::Prefill("grep ") },
    group('q', "+quit", QUIT),
];


/// What a leader entry does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Group(Vec<Node>),
    /// Runs an Ex line.
    Run(String),
    /// Opens the command line with this text already typed.
    Prefill(String),
    /// Feeds these keys as if typed.
    Keys(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub key: char,
    pub desc: String,
    pub kind: Kind,
}

fn own(defs: &[Def]) -> Vec<Node> {
    defs.iter()
        .map(|d| Node {
            key: d.key,
            desc: d.desc.to_string(),
            kind: match &d.kind {
                DefKind::Group(kids) => Kind::Group(own(kids)),
                DefKind::Run(l) => Kind::Run(l.to_string()),
                DefKind::Prefill(t) => Kind::Prefill(t.to_string()),
                DefKind::Keys(k) => Kind::Keys(k.to_string()),
            },
        })
        .collect()
}

/// What a leader target stands for. `:cmd` runs the command, `:cmd ` with a trailing space opens
/// the command line with that text, and anything else is keys, as in `<C-w>v`.
pub fn kind_of(target: &str) -> Result<Kind, String> {
    if target.is_empty() {
        return Err("the target is empty".to_string());
    }
    if target == ":" {
        return Ok(Kind::Keys(":".to_string()));
    }
    if let Some(line) = target.strip_prefix(':') {
        return Ok(if line.ends_with(' ') { Kind::Prefill(line.to_string()) } else { Kind::Run(line.trim().to_string()) });
    }
    if crate::key::parse_keys(target).is_empty() {
        return Err("the target has no keys".to_string());
    }
    Ok(Kind::Keys(target.to_string()))
}

/// The leader bindings: the standard ones, plus what the config added or replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tree {
    pub root: Vec<Node>,
}

impl Default for Tree {
    fn default() -> Self {
        Tree::standard()
    }
}

fn labels(keys: &[char]) -> String {
    keys.iter().map(|c| key_label(*c)).collect::<Vec<_>>().join(" ")
}

impl Tree {
    pub fn standard() -> Tree {
        Tree { root: own(STANDARD) }
    }

    /// The entries reached by following `path` from the root, if every key is a group.
    pub fn walk(&self, path: &[char]) -> Option<&[Node]> {
        let mut level: &[Node] = &self.root;
        for c in path {
            match level.iter().find(|n| n.key == *c) {
                Some(Node { kind: Kind::Group(kids), .. }) => level = kids,
                _ => return None,
            }
        }
        Some(level)
    }

    fn level_mut(&mut self, path: &[char]) -> Result<&mut Vec<Node>, String> {
        let mut level = &mut self.root;
        for (i, c) in path.iter().enumerate() {
            let at = level.iter().position(|n| n.key == *c);
            match at.map(|p| &mut level[p]) {
                Some(Node { kind: Kind::Group(kids), .. }) => level = kids,
                Some(_) => return Err(format!("`{}` is not a group", labels(&path[..=i]))),
                None => {
                    return Err(format!(
                        "there is no group `{}`; add it first with group \"{}\" \"name\"",
                        labels(&path[..=i]),
                        labels(&path[..=i])
                    ))
                }
            }
        }
        Ok(level)
    }

    /// Adds a group, or renames one that exists. A single entry on that key becomes the group.
    pub fn group(&mut self, keys: &[char], desc: &str) -> Result<(), String> {
        let (last, parent) = keys.split_last().ok_or("a group needs a key")?;
        let level = self.level_mut(parent)?;
        let desc = format!("+{}", desc.trim_start_matches('+'));
        match level.iter_mut().find(|n| n.key == *last) {
            Some(Node { kind: Kind::Group(_), desc: d, .. }) => *d = desc,
            Some(n) => *n = Node { key: *last, desc, kind: Kind::Group(Vec::new()) },
            None => level.push(Node { key: *last, desc, kind: Kind::Group(Vec::new()) }),
        }
        Ok(())
    }

    /// Adds an entry, or replaces the one on that key. A group is not replaced.
    pub fn bind(&mut self, keys: &[char], desc: &str, target: &str) -> Result<(), String> {
        let (last, parent) = keys.split_last().ok_or("an entry needs a key")?;
        let kind = kind_of(target)?;
        let level = self.level_mut(parent)?;
        match level.iter_mut().find(|n| n.key == *last) {
            Some(Node { kind: Kind::Group(kids), .. }) => {
                return Err(format!("`{}` is a group of {} entries; pick another key", labels(keys), kids.len()))
            }
            Some(n) => *n = Node { key: *last, desc: desc.to_string(), kind },
            None => level.push(Node { key: *last, desc: desc.to_string(), kind }),
        }
        Ok(())
    }

    pub fn view(&self, path: &[char]) -> Option<WhichKey> {
        let level = self.walk(path)?;
        let mut title = String::from("SPC");
        for c in path {
            title.push(' ');
            title.push_str(&key_label(*c));
        }
        let subtitle = if path.is_empty() {
            "leader".to_string()
        } else {
            // the group's own description, without the plus
            let parent = self.walk(&path[..path.len() - 1])?;
            let last = *path.last()?;
            parent.iter().find(|n| n.key == last).map(|n| n.desc.trim_start_matches('+').to_string())?
        };
        let items = level
            .iter()
            .map(|n| WkItem { key: key_label(n.key), desc: n.desc.clone(), group: matches!(n.kind, Kind::Group(_)) })
            .collect();
        Some(WhichKey { title, subtitle, items })
    }
}

/// The which-key view of the standard bindings.
pub fn leader_view(path: &[char]) -> Option<WhichKey> {
    Tree::standard().view(path)
}

pub fn key_label(c: char) -> String {
    match c {
        ' ' => "SPC".to_string(),
        c => c.to_string(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WkItem {
    pub key: String,
    pub desc: String,
    pub group: bool,
}

/// What the which-key popup shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhichKey {
    pub title: String,
    pub subtitle: String,
    pub items: Vec<WkItem>,
}

/// The popup shown while an operator waits for its motion.
pub fn operator_view(op: Op) -> WhichKey {
    let (key, verb) = match op {
        Op::Delete => ("d", "delete"),
        Op::Change => ("c", "change"),
        Op::Yank => ("y", "yank"),
        Op::Indent => (">", "indent"),
        Op::Dedent => ("<", "dedent"),
        Op::Lower => ("gu", "lowercase"),
        Op::Upper => ("gU", "uppercase"),
        Op::Toggle => ("g~", "toggle case"),
    };
    let doubled = key.chars().last().unwrap_or('d').to_string();
    let rows: [(&str, &str); 9] = [
        (&doubled, "whole line"),
        ("w", "to next word"),
        ("e", "to word end"),
        ("$", "to line end"),
        ("j", "line + next"),
        ("k", "line + previous"),
        ("iw", "inner word"),
        ("i(", "inside parens"),
        ("ip", "paragraph"),
    ];
    WhichKey {
        title: key.to_string(),
        subtitle: format!("{verb}: pick a motion or text object"),
        items: rows
            .iter()
            .map(|(k, d)| WkItem { key: k.to_string(), desc: d.to_string(), group: false })
            .collect(),
    }
}

/// A command that can be typed by name, with the keys that reach it.
pub struct Named {
    pub name: &'static str,
    pub keys: &'static str,
    pub doc: &'static str,
    /// The Ex line it stands for.
    pub line: &'static str,
}

pub static NAMED: &[Named] = &[
    Named { name: "buffer-switch", keys: "SPC b b", doc: "Switch to an open buffer", line: "buffer" },
    Named { name: "buffer-close", keys: "SPC b d", doc: "Close the current buffer", line: "bdelete" },
    Named { name: "buffer-next", keys: "] b", doc: "Go to the next buffer", line: "bnext" },
    Named { name: "buffer-previous", keys: "[ b", doc: "Go to the previous buffer", line: "bprevious" },
    Named { name: "buffer-list", keys: "SPC b l", doc: "List all buffers", line: "ls" },
    Named { name: "buffer-save-all", keys: ":wa", doc: "Write every modified buffer", line: "wa" },
    Named { name: "buffer-reload", keys: ":e!", doc: "Reload from disk and drop unsaved changes", line: "e!" },
    Named { name: "scratch-buffer", keys: "SPC b s", doc: "Open the *scratch* buffer", line: "scratch" },
    Named { name: "file-find", keys: "SPC SPC", doc: "Find a file by name", line: "find" },
    Named { name: "file-save", keys: "SPC f s", doc: "Write the current buffer", line: "w" },
    Named { name: "file-new", keys: "SPC f n", doc: "Start an empty buffer", line: "enew" },
    Named { name: "tree-toggle", keys: "SPC e", doc: "Show, focus or hide the file tree", line: "tree" },
    Named { name: "window-split", keys: "SPC w s", doc: "Split the window below", line: "split" },
    Named { name: "window-vsplit", keys: "SPC w v", doc: "Split the window to the right", line: "vsplit" },
    Named { name: "window-close", keys: "SPC w c", doc: "Close the current window", line: "close" },
    Named { name: "window-only", keys: "SPC w o", doc: "Close every other window", line: "only" },
    Named { name: "window-next", keys: "C-w w", doc: "Go to the next window", line: "wincmd w" },
    Named { name: "undo-tree", keys: "SPC t u", doc: "Show the undo tree", line: "undotree" },
    Named { name: "search-clear", keys: "SPC s h", doc: "Clear the search highlight", line: "noh" },
    Named { name: "project-grep", keys: "SPC /", doc: "Search the project with grep", line: "grep" },
    Named { name: "compile", keys: "SPC c c", doc: "Run the build and show its output", line: "compile" },
    Named { name: "diagnostics", keys: "SPC c d", doc: "List the diagnostics of this buffer", line: "diag" },
    Named { name: "diagnostic-next", keys: "SPC c n", doc: "Jump to the next diagnostic", line: "dnext" },
    Named { name: "diagnostic-previous", keys: "SPC c p", doc: "Jump to the previous diagnostic", line: "dprev" },
    Named { name: "git-status", keys: "SPC g s", doc: "Show changed files", line: "gstatus" },
    Named { name: "help", keys: "SPC h h", doc: "Open the help view", line: "help" },
    Named { name: "commands", keys: "SPC h c", doc: "List every command with its description", line: "commands" },
    Named { name: "keys", keys: "SPC h k", doc: "List the keys with a description", line: "keys" },
    Named { name: "describe-key", keys: "SPC h d", doc: "Press a key and see what it does", line: "describe-key" },
    Named { name: "quit", keys: "SPC q q", doc: "Close this window or leave the editor", line: "q" },
];

pub fn named(name: &str) -> Option<&'static Named> {
    NAMED.iter().find(|n| n.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_view_lists_the_groups() {
        let v = leader_view(&[]).unwrap();
        assert_eq!(v.title, "SPC");
        assert_eq!(v.subtitle, "leader");
        assert!(v.items.iter().any(|i| i.key == "b" && i.desc == "+buffer" && i.group));
        assert!(v.items.iter().any(|i| i.key == "SPC" && i.desc == "find file" && !i.group));
    }

    #[test]
    fn group_view_names_the_group() {
        let v = leader_view(&['b']).unwrap();
        assert_eq!(v.title, "SPC b");
        assert_eq!(v.subtitle, "buffer");
        assert!(v.items.iter().any(|i| i.key == "n" && i.desc == "next buffer"));
    }

    #[test]
    fn unknown_path_has_no_view() {
        assert!(leader_view(&['z']).is_none());
        assert!(leader_view(&['f', 'f']).is_none());
    }

    #[test]
    fn keys_inside_a_group_are_unique() {
        fn check(level: &[Node]) {
            let mut seen = std::collections::HashSet::new();
            for n in level {
                assert!(seen.insert(n.key), "duplicate key {:?}", n.key);
                if let Kind::Group(k) = &n.kind {
                    check(k);
                }
            }
        }
        check(&Tree::standard().root);
    }

    #[test]
    fn operator_view_uses_the_operator_key_for_whole_lines() {
        let v = operator_view(Op::Yank);
        assert_eq!(v.title, "y");
        assert_eq!(v.items[0].key, "y");
        assert_eq!(v.subtitle, "yank: pick a motion or text object");
    }

    #[test]
    fn named_commands_have_unique_names() {
        let mut seen = std::collections::HashSet::new();
        for n in NAMED {
            assert!(seen.insert(n.name), "duplicate {}", n.name);
        }
    }
}

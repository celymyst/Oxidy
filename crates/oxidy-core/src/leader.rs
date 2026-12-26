//! Leader bindings (`SPC ...`), the which-key view of them, and the table of
//! named commands that the command line completes.

use crate::cmd::Op;

pub enum Kind {
    Group(&'static [Node]),
    /// Runs an Ex line.
    Run(&'static str),
    /// Opens the command line with this text already typed.
    Prefill(&'static str),
    /// Feeds these keys as if typed.
    Keys(&'static str),
}

pub struct Node {
    pub key: char,
    pub desc: &'static str,
    pub kind: Kind,
}

const fn run(key: char, desc: &'static str, line: &'static str) -> Node {
    Node { key, desc, kind: Kind::Run(line) }
}

const fn group(key: char, desc: &'static str, kids: &'static [Node]) -> Node {
    Node { key, desc, kind: Kind::Group(kids) }
}

static FILE: &[Node] = &[
    run('f', "find file", "find"),
    run('s', "save", "w"),
    run('a', "save all", "wa"),
    run('n', "new file", "enew"),
    run('e', "reload from disk", "e!"),
    run('t', "file tree", "tree"),
    run('d', "directory buffer", "oil"),
];

static BUFFER: &[Node] = &[
    Node { key: 'b', desc: "switch buffer", kind: Kind::Prefill("buffer ") },
    run('d', "close buffer", "bdelete"),
    run('n', "next buffer", "bnext"),
    run('p', "previous buffer", "bprevious"),
    run('l', "list buffers", "ls"),
    run('s', "scratch buffer", "scratch"),
    run('a', "save all", "wa"),
    run('r', "reload from disk", "e!"),
];

static WINDOW: &[Node] = &[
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

static PROJECT: &[Node] = &[
    run('f', "find file", "find"),
    run('t', "file tree", "tree"),
    Node { key: 'g', desc: "grep project", kind: Kind::Prefill("grep ") },
    run('c', "compile", "compile"),
];

static GIT: &[Node] = &[
    run('s', "status", "gstatus"),
    run('d', "diff of this file", "gdiff"),
    run('b', "branch", "gbranch"),
];

static SEARCH: &[Node] = &[
    Node { key: 's', desc: "search in buffer", kind: Kind::Keys("/") },
    Node { key: 'p', desc: "grep project", kind: Kind::Prefill("grep ") },
    run('h', "clear highlight", "noh"),
];

static CODE: &[Node] = &[
    run('d', "diagnostics", "diag"),
    run('n', "next diagnostic", "dnext"),
    run('p', "previous diagnostic", "dprev"),
    run('a', "code action", "action"),
    Node { key: 'r', desc: "rename symbol", kind: Kind::Prefill("rename ") },
    run('f', "format buffer", "format"),
    run('c', "compile", "compile"),
    run('h', "hover", "hover"),
];

static TOGGLE: &[Node] = &[
    run('t', "file tree", "tree"),
    run('u', "undo tree", "undotree"),
    run('n', "line numbers", "set number!"),
    run('r', "relative numbers", "set relativenumber!"),
    run('h', "search highlight", "noh"),
];

static QUIT: &[Node] = &[
    run('q', "quit", "q"),
    run('w', "save and quit", "wq"),
    run('a', "quit all", "qa"),
    run('!', "quit without saving", "qa!"),
];

pub static ROOT: &[Node] = &[
    run(' ', "find file", "find"),
    group('f', "+file", FILE),
    group('b', "+buffer", BUFFER),
    group('w', "+window", WINDOW),
    group('p', "+project", PROJECT),
    group('g', "+git", GIT),
    group('s', "+search", SEARCH),
    group('c', "+code", CODE),
    group('t', "+toggle", TOGGLE),
    run('e', "file tree", "tree"),
    Node { key: ':', desc: "run command", kind: Kind::Keys(":") },
    Node { key: '/', desc: "grep project", kind: Kind::Prefill("grep ") },
    group('q', "+quit", QUIT),
];

/// The node reached by following `path` from the root, if every key exists.
pub fn walk(path: &[char]) -> Option<&'static [Node]> {
    let mut level = ROOT;
    for c in path {
        match level.iter().find(|n| n.key == *c) {
            Some(Node { kind: Kind::Group(kids), .. }) => level = kids,
            _ => return None,
        }
    }
    Some(level)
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

pub fn leader_view(path: &[char]) -> Option<WhichKey> {
    let level = walk(path)?;
    let mut title = String::from("SPC");
    for c in path {
        title.push(' ');
        title.push_str(&key_label(*c));
    }
    let subtitle = if path.is_empty() {
        "leader".to_string()
    } else {
        // the group's own description, without the plus
        let parent = walk(&path[..path.len() - 1])?;
        let last = *path.last()?;
        parent.iter().find(|n| n.key == last).map(|n| n.desc.trim_start_matches('+').to_string())?
    };
    let items = level
        .iter()
        .map(|n| WkItem {
            key: key_label(n.key),
            desc: n.desc.to_string(),
            group: matches!(n.kind, Kind::Group(_)),
        })
        .collect();
    Some(WhichKey { title, subtitle, items })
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
        check(ROOT);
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

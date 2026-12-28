//! What the config hands to the editor besides plain options: settings that belong to one
//! language, key maps, and entries for the leader menu.

use std::collections::HashMap;

use crate::key::{parse_keys, Key, KeyEvent};
use crate::leader::Tree;

/// Settings that can differ per buffer. `None` means "whatever the level below says": a `:set`
/// on the buffer, then the language, then the global options.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalOpts {
    pub tab_width: Option<usize>,
    pub shift_width: Option<usize>,
    pub expand_tab: Option<bool>,
    pub autoindent: Option<bool>,
    pub smart_indent: Option<bool>,
    /// `:w` asks the language server to format the buffer first.
    pub format_on_save: Option<bool>,
}

impl LocalOpts {
    /// What is set here, and for the rest what `lower` sets.
    pub fn or(self, lower: LocalOpts) -> LocalOpts {
        LocalOpts {
            tab_width: self.tab_width.or(lower.tab_width),
            shift_width: self.shift_width.or(lower.shift_width),
            expand_tab: self.expand_tab.or(lower.expand_tab),
            autoindent: self.autoindent.or(lower.autoindent),
            smart_indent: self.smart_indent.or(lower.smart_indent),
            format_on_save: self.format_on_save.or(lower.format_on_save),
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == LocalOpts::default()
    }
}

/// Settings per language, keyed by lowercase file extension or by lowercase file name
/// (`makefile`). The name is tried first.
pub type LangOpts = HashMap<String, LocalOpts>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MapMode {
    Normal,
    Insert,
    Visual,
}

impl MapMode {
    pub fn parse(s: &str) -> Option<MapMode> {
        match s {
            "n" => Some(MapMode::Normal),
            "i" => Some(MapMode::Insert),
            "v" => Some(MapMode::Visual),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            MapMode::Normal => "normal",
            MapMode::Insert => "insert",
            MapMode::Visual => "visual",
        }
    }
}

/// One key map, as compiled: what is typed and what runs instead. Maps never trigger each other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyMap {
    pub mode: MapMode,
    pub lhs: Vec<KeyEvent>,
    pub rhs: Vec<KeyEvent>,
}

/// One key of a kind of view, like `x` in the directory listing, and the Ex line it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewMap {
    pub kind: String,
    pub key: KeyEvent,
    pub line: String,
}

/// The kinds of view a key can be bound to. They are the names `ed.kind()` returns, without
/// `file`: a file has the normal, insert and visual maps already.
pub const VIEW_KINDS: &[&str] =
    &["oil", "undotree", "locations", "git_status", "branches", "actions", "recover", "commands", "plain"];

/// Key maps and leader entries, checked as they are added.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bindings {
    pub maps: Vec<KeyMap>,
    pub view_maps: Vec<ViewMap>,
    pub tree: Tree,
}

fn plain_char(ev: &KeyEvent) -> bool {
    matches!(ev.key, Key::Char(_)) && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.super_key
}

fn shown(keys: &[KeyEvent]) -> String {
    keys.iter()
        .map(|k| match k.key {
            Key::Char(c) if k.mods.ctrl => format!("<C-{c}>"),
            Key::Char(c) => c.to_string(),
            other => format!("<{other:?}>"),
        })
        .collect()
}

impl Bindings {
    /// Binds one key in every view of a kind to an Ex line (`set number`, or `:set number`).
    /// Views have no insert mode, so the key is a single key.
    pub fn add_view_map(&mut self, kind: &str, key: &str, line: &str) -> Result<(), String> {
        if !VIEW_KINDS.contains(&kind) {
            return Err(format!("`{kind}` is not a kind of view; the kinds are {}", VIEW_KINDS.join(", ")));
        }
        let keys = parse_keys(key);
        let [ev] = keys[..] else {
            return Err(format!("`{key}` is not one key; a view key is a single key like x, <CR> or <C-r>"));
        };
        let line = line.trim().trim_start_matches(':').trim();
        if line.is_empty() {
            return Err(format!("`{key}` runs nothing"));
        }
        if self.view_maps.iter().any(|m| m.kind == kind && m.key == ev) {
            return Err(format!("`{key}` is already mapped in {kind} views"));
        }
        self.view_maps.push(ViewMap { kind: kind.to_string(), key: ev, line: line.to_string() });
        Ok(())
    }

    /// Adds a map from the keys `lhs` to the keys `rhs`, both in vim notation (`jk`, `<Esc>`).
    pub fn add_map(&mut self, mode: MapMode, lhs: &str, rhs: &str) -> Result<(), String> {
        let (l, r) = (parse_keys(lhs), parse_keys(rhs));
        if l.is_empty() {
            return Err("there are no keys to map".to_string());
        }
        if r.is_empty() {
            return Err(format!("`{lhs}` maps to nothing"));
        }
        if mode == MapMode::Insert && l.len() > 1 && !l.iter().all(plain_char) {
            return Err(format!(
                "`{lhs}` has more than one key, so in insert mode every key has to be a plain character"
            ));
        }
        for m in self.maps.iter().filter(|m| m.mode == mode) {
            if m.lhs == l {
                return Err(format!("`{lhs}` is already mapped in {} mode", mode.name()));
            }
            if m.lhs.starts_with(&l) || l.starts_with(&m.lhs) {
                return Err(format!(
                    "`{lhs}` and `{}` start the same way, and a map cannot tell them apart without waiting",
                    shown(&m.lhs)
                ));
            }
        }
        self.maps.push(KeyMap { mode, lhs: l, rhs: r });
        Ok(())
    }

    pub fn add_group(&mut self, keys: &[char], desc: &str) -> Result<(), String> {
        self.tree.group(keys, desc)
    }

    pub fn add_leader(&mut self, keys: &[char], desc: &str, target: &str) -> Result<(), String> {
        self.tree.bind(keys, desc, target)
    }
}

/// How far into a key map the keys typed so far have got.
pub(crate) enum MapStep {
    /// The keys typed so far are the start of a map.
    Prefix,
    /// The keys typed are a whole map; this is what runs.
    Whole(Vec<KeyEvent>),
    /// No map starts this way.
    None,
}

pub(crate) fn step(maps: &[KeyMap], mode: MapMode, typed: &[KeyEvent]) -> MapStep {
    let mut prefix = false;
    for m in maps.iter().filter(|m| m.mode == mode) {
        if m.lhs == typed {
            return MapStep::Whole(m.rhs.clone());
        }
        if m.lhs.starts_with(typed) {
            prefix = true;
        }
    }
    if prefix {
        MapStep::Prefix
    } else {
        MapStep::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_needs_keys_and_a_target() {
        let mut b = Bindings::default();
        assert!(b.add_map(MapMode::Insert, "", "<Esc>").is_err());
        assert!(b.add_map(MapMode::Insert, "jk", "").is_err());
        assert!(b.add_map(MapMode::Insert, "jk", "<Esc>").is_ok());
    }

    #[test]
    fn the_same_keys_cannot_be_mapped_twice_in_one_mode() {
        let mut b = Bindings::default();
        b.add_map(MapMode::Normal, "gj", ":w<CR>").unwrap();
        let e = b.add_map(MapMode::Normal, "gj", ":q<CR>").unwrap_err();
        assert!(e.contains("already mapped in normal mode"), "{e}");
        assert!(b.add_map(MapMode::Visual, "gj", ":w<CR>").is_ok(), "another mode is another table");
    }

    #[test]
    fn a_map_that_starts_another_one_is_refused() {
        let mut b = Bindings::default();
        b.add_map(MapMode::Normal, "gj", "x").unwrap();
        assert!(b.add_map(MapMode::Normal, "g", "x").unwrap_err().contains("start the same way"));
        assert!(b.add_map(MapMode::Normal, "gjk", "x").unwrap_err().contains("start the same way"));
        assert!(b.add_map(MapMode::Normal, "gk", "x").is_ok());
    }

    #[test]
    fn long_insert_maps_are_plain_characters() {
        let mut b = Bindings::default();
        assert!(b.add_map(MapMode::Insert, "<C-j><C-k>", "<Esc>").is_err());
        assert!(b.add_map(MapMode::Insert, "<C-j>", "<Esc>").is_ok());
    }

    #[test]
    fn step_tells_a_prefix_from_a_whole_map() {
        let mut b = Bindings::default();
        b.add_map(MapMode::Insert, "jk", "<Esc>").unwrap();
        let j = parse_keys("j");
        let jk = parse_keys("jk");
        let x = parse_keys("x");
        assert!(matches!(step(&b.maps, MapMode::Insert, &j), MapStep::Prefix));
        assert!(matches!(step(&b.maps, MapMode::Insert, &jk), MapStep::Whole(r) if r == parse_keys("<Esc>")));
        assert!(matches!(step(&b.maps, MapMode::Insert, &x), MapStep::None));
        assert!(matches!(step(&b.maps, MapMode::Normal, &j), MapStep::None));
    }

    #[test]
    fn local_options_fall_back_level_by_level() {
        let buffer = LocalOpts { tab_width: Some(2), ..Default::default() };
        let lang = LocalOpts { tab_width: Some(8), expand_tab: Some(false), ..Default::default() };
        let eff = buffer.or(lang);
        assert_eq!((eff.tab_width, eff.expand_tab, eff.autoindent), (Some(2), Some(false), None));
    }

    #[test]
    fn leader_entries_check_their_parent() {
        let mut b = Bindings::default();
        let e = b.add_leader(&['x', 'y'], "thing", ":w").unwrap_err();
        assert!(e.contains("no group `x`"), "{e}");
        b.add_group(&['x'], "extra").unwrap();
        b.add_leader(&['x', 'y'], "thing", ":w").unwrap();
        assert!(b.add_leader(&['f'], "oops", ":w").unwrap_err().contains("is a group"));
        b.add_leader(&['f', 's'], "save quietly", ":silent w").unwrap();
        let level = b.tree.walk(&['f']).unwrap();
        assert!(level.iter().any(|n| n.key == 's' && n.desc == "save quietly"));
    }
}

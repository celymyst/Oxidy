//! Options that depend on the buffer, and key maps. Both come from the config: the host hands
//! them over with `set_lang_opts` and `set_bindings`.

use std::path::Path;

use crate::bindings::{step, Bindings, LangOpts, LocalOpts, MapMode, MapStep};
use crate::editor::{Editor, Mode};
use crate::key::{Key, KeyEvent};

/// The settings for a file: its name first (`makefile`), then its extension.
pub(crate) fn lang_lookup<'a>(langs: &'a LangOpts, path: &Path) -> Option<&'a LocalOpts> {
    let name = path.file_name()?.to_str()?.to_lowercase();
    if let Some(o) = langs.get(&name) {
        return Some(o);
    }
    let ext = path.extension()?.to_str()?.to_lowercase();
    langs.get(&ext)
}

impl Editor {
    /// Replaces the options per language.
    pub fn set_lang_opts(&mut self, langs: LangOpts) {
        self.lang_opts = langs;
    }

    /// Replaces the key maps and the leader entries. Keys that were held back for a map are
    /// let go.
    pub fn set_bindings(&mut self, b: &Bindings) {
        self.maps = b.maps.clone();
        self.view_maps = b.view_maps.clone();
        self.leader_tree = b.tree.clone();
        self.map_held.clear();
        self.map_typed.clear();
        self.leader = None;
    }

    /// Forgets what `:set` put on buffers, for the fields `f` clears. The host calls this when
    /// the config changes an option, so the new value is not hidden behind an old `:set`.
    pub fn forget_local(&mut self, f: impl Fn(&mut LocalOpts)) {
        for d in &mut self.docs {
            f(&mut d.local);
        }
    }

    /// What `:set` on the buffer and the language say about it. Fields that stay `None` take
    /// the global value.
    pub fn local_opts_of(&self, doc: usize) -> LocalOpts {
        let Some(d) = self.docs.get(doc) else { return LocalOpts::default() };
        let lang = d.path.as_deref().and_then(|p| lang_lookup(&self.lang_opts, p)).copied().unwrap_or_default();
        d.local.or(lang)
    }

    pub fn tab_width_of(&self, doc: usize) -> usize {
        self.local_opts_of(doc).tab_width.unwrap_or(self.opts.tab_width).max(1)
    }

    pub fn shift_width_of(&self, doc: usize) -> usize {
        self.local_opts_of(doc).shift_width.unwrap_or(self.opts.shift_width).max(1)
    }

    pub fn expand_tab_of(&self, doc: usize) -> bool {
        self.local_opts_of(doc).expand_tab.unwrap_or(self.opts.expand_tab)
    }

    pub fn format_on_save_of(&self, doc: usize) -> bool {
        self.local_opts_of(doc).format_on_save.unwrap_or(false)
    }

    pub fn tab_width(&self) -> usize {
        self.tab_width_of(self.w().doc)
    }

    pub fn shift_width(&self) -> usize {
        self.shift_width_of(self.w().doc)
    }

    pub fn expand_tab(&self) -> bool {
        self.expand_tab_of(self.w().doc)
    }

    pub fn autoindent(&self) -> bool {
        self.local_opts_of(self.w().doc).autoindent.unwrap_or(self.opts.autoindent)
    }

    pub fn smart_indent(&self) -> bool {
        self.local_opts_of(self.w().doc).smart_indent.unwrap_or(self.opts.smart_indent)
    }

    // ----- key maps -----

    /// Gives a map the chance to take `ev`. True when the key was used up: it started a map and
    /// waits for the rest, or it finished one and the map's keys ran.
    pub(crate) fn try_map(&mut self, ev: KeyEvent) -> bool {
        if self.maps.is_empty() || self.mapping > 0 {
            return false;
        }
        match self.mode {
            Mode::Normal | Mode::Visual(_) => {
                self.map_typed.clear();
                self.map_held_key(ev)
            }
            Mode::Insert => {
                self.map_held.clear();
                self.map_insert_key(ev)
            }
            _ => {
                self.map_held.clear();
                self.map_typed.clear();
                false
            }
        }
    }

    fn run_map(&mut self, keys: &[KeyEvent]) {
        self.mapping += 1;
        for k in keys {
            self.feed_key(*k);
        }
        self.mapping -= 1;
    }

    /// Normal and Visual mode: keys that start a map are held back until the map is complete or
    /// is ruled out. Nothing of them has run, so a key that rules the map out simply goes on.
    fn map_held_key(&mut self, ev: KeyEvent) -> bool {
        let mode = if self.mode == Mode::Normal { MapMode::Normal } else { MapMode::Visual };
        let free = self.parser.is_idle() && self.leader.is_none() && !self.ctrl_w && self.bracket.is_none() && !self.tree.focused;
        if !free && self.map_held.is_empty() {
            return false;
        }
        let mut typed = std::mem::take(&mut self.map_held);
        typed.push(ev);
        match step(&self.maps, mode, &typed) {
            MapStep::Whole(rhs) => {
                self.run_map(&rhs);
                true
            }
            MapStep::Prefix => {
                self.map_held = typed;
                true
            }
            MapStep::None => {
                typed.pop();
                if typed.is_empty() {
                    return false;
                }
                // the held keys were not a map after all: they go through as typed, and `ev`
                // gets another look as the start of a map
                self.mapping += 1;
                for k in typed {
                    self.feed_key(k);
                }
                self.mapping -= 1;
                self.map_held_key(ev)
            }
        }
    }

    /// Insert mode: the characters of a map are typed as usual and counted. When the last one
    /// arrives, the ones before it are taken out of the text again and the map's keys run.
    fn map_insert_key(&mut self, ev: KeyEvent) -> bool {
        let mut typed = std::mem::take(&mut self.map_typed);
        if !typed.is_empty() && !self.typed_before_cursor(&typed) {
            typed.clear();
        }
        typed.push(ev);
        match step(&self.maps, MapMode::Insert, &typed) {
            MapStep::Whole(rhs) => {
                let n = typed.len() - 1;
                if n > 0 {
                    let c = self.cursor();
                    self.edit(c - n, c, "");
                    self.set_cur(c - n);
                    if !self.replaying {
                        let keep = self.cur_typed.len().saturating_sub(n);
                        self.cur_typed.truncate(keep);
                    }
                }
                self.run_map(&rhs);
                true
            }
            MapStep::Prefix => {
                self.map_typed = typed;
                false
            }
            MapStep::None => false,
        }
    }

    fn typed_before_cursor(&self, typed: &[KeyEvent]) -> bool {
        let c = self.cursor();
        if c < typed.len() {
            return false;
        }
        let before: Vec<char> = self.text().slice(c - typed.len(), c).chars().collect();
        before.len() == typed.len() && before.iter().zip(typed).all(|(b, k)| k.key == Key::Char(*b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_language_is_found_by_file_name_before_extension() {
        let mut l = LangOpts::new();
        l.insert("makefile".into(), LocalOpts { tab_width: Some(8), ..Default::default() });
        l.insert("rs".into(), LocalOpts { tab_width: Some(4), ..Default::default() });
        assert_eq!(lang_lookup(&l, &PathBuf::from("/p/Makefile")).unwrap().tab_width, Some(8));
        assert_eq!(lang_lookup(&l, &PathBuf::from("/p/src/Main.RS")).unwrap().tab_width, Some(4));
        assert!(lang_lookup(&l, &PathBuf::from("/p/readme.md")).is_none());
        assert!(lang_lookup(&l, &PathBuf::from("/p/noext")).is_none());
    }
}

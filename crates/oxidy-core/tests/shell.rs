use oxidy_core::*;
use std::path::PathBuf;

/// A project directory with a few files, removed on drop.
struct Project {
    root: PathBuf,
}

impl Project {
    fn new(name: &str) -> Project {
        let root = std::env::temp_dir().join(format!("oxidy-shell-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/editor")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(root.join("src/editor/mode.rs"), "// mode\n").unwrap();
        std::fs::write(root.join("src/editor/keymap.rs"), "// keymap\n").unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();
        Project { root }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn editor(&self) -> Editor {
        let mut e = Editor::new();
        e.set_project_root(self.root.clone());
        e.set_area(24, 100);
        e
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn names(e: &Editor) -> Vec<String> {
    e.buffers().into_iter().map(|b| b.name).collect()
}

fn open(e: &mut Editor, p: &Project, rel: &str) {
    e.open(p.path(rel)).unwrap();
}

// ----- windows -----

#[test]
fn vsplit_makes_two_panes_side_by_side() {
    let p = Project::new("vsplit");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    e.feed_keys(":vsplit<CR>");
    let g = e.geometry();
    assert_eq!(g.panes.len(), 2);
    assert_eq!(g.seps.len(), 1);
    let (a, b) = (&g.panes[0].rect, &g.panes[1].rect);
    assert_eq!(a.y, b.y);
    assert!(a.x < b.x);
    assert_eq!(a.w + 1 + b.w, 100);
    assert!(g.panes[0].active, "the new window opens on the left and gets focus");
}

#[test]
fn split_stacks_panes_and_keeps_a_status_row_each() {
    let p = Project::new("split");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    e.feed_keys(":split<CR>");
    let g = e.geometry();
    assert_eq!(g.panes.len(), 2);
    let (a, b) = (g.panes[0].rect, g.panes[1].rect);
    assert_eq!(a.x, b.x);
    assert_eq!(a.y + a.h, b.y);
    // 24 rows: tab row, echo row, 22 for the body
    assert_eq!(a.h + b.h, 22);
    assert_eq!(e.window(g.panes[0].win).height, a.h - 1);
    assert!(g.panes[0].active, "the new window opens above and gets focus");
}

#[test]
fn ctrl_w_moves_focus_between_panes() {
    let p = Project::new("ctrlw");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    e.feed_keys("<C-w>v");
    // the new window is window 1 and sits on the left
    assert_eq!(e.active_window(), 1);
    e.feed_keys("<C-w>l");
    assert_eq!(e.active_window(), 0);
    e.feed_keys("<C-w>h");
    assert_eq!(e.active_window(), 1);
    e.feed_keys("<C-w>w");
    assert_eq!(e.active_window(), 0);
}

#[test]
fn quit_closes_a_window_before_it_quits() {
    let p = Project::new("quit");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    e.take_effects();
    e.feed_keys(":vsplit<CR>:q<CR>");
    assert_eq!(e.geometry().panes.len(), 1);
    assert!(e.take_effects().is_empty());
    e.feed_keys(":q<CR>");
    assert_eq!(e.take_effects(), vec![Effect::Quit { force: false }]);
}

#[test]
fn close_refuses_the_last_window() {
    let p = Project::new("closelast");
    let mut e = p.editor();
    e.feed_keys(":close<CR>");
    assert!(e.echo().error);
    assert!(e.echo().text.starts_with("E444"));
}

#[test]
fn only_keeps_the_active_window() {
    let p = Project::new("only");
    let mut e = p.editor();
    e.feed_keys("<C-w>v<C-w>s:only<CR>");
    assert_eq!(e.geometry().panes.len(), 1);
}

#[test]
fn nested_splits_cover_the_body_without_gaps() {
    let p = Project::new("nested");
    let mut e = p.editor();
    e.feed_keys(":vsplit<CR>:split<CR>");
    let g = e.geometry();
    assert_eq!(g.panes.len(), 3);
    let area: usize = g.panes.iter().map(|p| p.rect.w * p.rect.h).sum();
    assert_eq!(area + g.seps.iter().map(|s| s.len).sum::<usize>(), 100 * 22);
}

#[test]
fn window_text_width_leaves_room_for_the_gutter() {
    let p = Project::new("gutter");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    let g = e.geometry().panes[0].rect;
    assert_eq!(e.window(0).width, g.w - e.gutter_width(0));
}

// ----- buffers -----

#[test]
fn opening_files_adds_buffers_and_reuses_the_empty_one() {
    let p = Project::new("bufs");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    assert_eq!(names(&e), vec!["main.rs"]);
    open(&mut e, &p, "src/editor/mode.rs");
    assert_eq!(names(&e), vec!["main.rs", "mode.rs"]);
    // opening a file that is already open switches to it
    open(&mut e, &p, "src/main.rs");
    assert_eq!(e.buffers().len(), 2);
    assert!(e.buffers()[0].active);
}

#[test]
fn bnext_and_bprevious_wrap_around() {
    let p = Project::new("bnext");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    open(&mut e, &p, "src/editor/mode.rs");
    open(&mut e, &p, "src/editor/keymap.rs");
    e.feed_keys(":bnext<CR>");
    assert_eq!(e.doc().name(), "main.rs");
    e.feed_keys(":bprevious<CR>");
    assert_eq!(e.doc().name(), "keymap.rs");
    e.feed_keys("[b");
    assert_eq!(e.doc().name(), "mode.rs");
    e.feed_keys("]b");
    assert_eq!(e.doc().name(), "keymap.rs");
}

#[test]
fn bracket_keys_still_reach_the_parser() {
    let mut e = Editor::from_text("fn a() {\n    x\n}\n");
    e.set_viewport(10, 40);
    e.feed_keys("jdi{");
    assert_eq!(e.text().to_string(), "fn a() {\n}");
}

#[test]
fn switching_buffers_keeps_each_cursor() {
    let p = Project::new("cursors");
    std::fs::write(p.path("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(p.path("b.txt"), "x\ny\n").unwrap();
    let mut e = p.editor();
    open(&mut e, &p, "a.txt");
    open(&mut e, &p, "b.txt");
    e.feed_keys(":b a.txt<CR>jj");
    assert_eq!(e.cursor_pos().line, 2);
    e.feed_keys(":b b.txt<CR>:b a.txt<CR>");
    assert_eq!(e.cursor_pos().line, 2);
}

#[test]
fn buffer_command_matches_name_number_and_reports_misses() {
    let p = Project::new("bmatch");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    open(&mut e, &p, "src/editor/mode.rs");
    e.feed_keys(":b 1<CR>");
    assert_eq!(e.doc().name(), "main.rs");
    e.feed_keys(":b mode<CR>");
    assert_eq!(e.doc().name(), "mode.rs");
    e.feed_keys(":b nothing<CR>");
    assert!(e.echo().text.starts_with("E94"));
    e.feed_keys(":b 9<CR>");
    assert!(e.echo().text.starts_with("E86"));
}

#[test]
fn bdelete_refuses_a_modified_buffer_unless_banged() {
    let p = Project::new("bdel");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    open(&mut e, &p, "src/editor/mode.rs");
    e.feed_keys("x:bdelete<CR>");
    assert!(e.echo().text.starts_with("E89"));
    assert_eq!(e.buffers().len(), 2);
    e.feed_keys(":bdelete!<CR>");
    assert_eq!(names(&e), vec!["main.rs"]);
    assert_eq!(e.doc().name(), "main.rs");
}

#[test]
fn deleting_the_last_buffer_leaves_an_empty_one() {
    let p = Project::new("bdellast");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    e.feed_keys(":bd<CR>");
    assert_eq!(e.buffers().len(), 1);
    assert_eq!(e.doc().name(), "[No Name]");
}

#[test]
fn deleting_a_buffer_moves_other_windows_off_it() {
    let p = Project::new("bdelwin");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    open(&mut e, &p, "src/editor/mode.rs");
    e.feed_keys(":vsplit<CR>:b main.rs<CR><C-w>l");
    assert_eq!(e.window_doc(0).name(), "mode.rs");
    e.feed_keys(":bdelete<CR>");
    assert_eq!(e.buffers().len(), 1);
    assert_eq!(e.window_doc(0).name(), "main.rs");
    assert_eq!(e.window_doc(1).name(), "main.rs");
}

#[test]
fn scratch_buffer_has_a_label_and_is_reused() {
    let mut e = Editor::new();
    e.set_area(24, 80);
    e.feed_keys(":scratch<CR>");
    assert_eq!(e.doc().name(), "*scratch*");
    e.feed_keys(":enew<CR>:scratch<CR>");
    assert_eq!(e.buffers().iter().filter(|b| b.name == "*scratch*").count(), 1);
}

#[test]
fn long_command_names_run_their_ex_line() {
    let p = Project::new("longname");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    open(&mut e, &p, "src/editor/mode.rs");
    e.feed_keys(":buffer-next<CR>");
    assert_eq!(e.doc().name(), "main.rs");
    e.feed_keys(":window-split<CR>");
    assert_eq!(e.geometry().panes.len(), 2);
}

#[test]
fn reload_discards_changes_with_a_bang() {
    let p = Project::new("reload");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    e.feed_keys("dd:e<CR>");
    assert!(e.echo().text.starts_with("E37"));
    e.feed_keys(":e!<CR>");
    assert_eq!(e.text().to_string(), "fn main() {}");
    assert!(!e.doc().is_modified());
}

// ----- leader and which-key -----

#[test]
fn space_opens_the_leader_menu_and_escape_closes_it() {
    let mut e = Editor::new();
    e.set_area(24, 80);
    assert!(e.which_key().is_none());
    e.feed_keys(" ");
    let wk = e.which_key().expect("leader menu");
    assert!(wk.items.iter().any(|i| i.key == "f" && i.desc.contains("file")));
    assert_eq!(e.echo().text, "SPC");
    e.feed_keys("<Esc>");
    assert!(e.which_key().is_none());
}

#[test]
fn leader_groups_open_a_second_level_and_backspace_goes_back() {
    let mut e = Editor::new();
    e.set_area(24, 80);
    e.feed_keys(" b");
    let wk = e.which_key().unwrap();
    assert!(wk.items.iter().any(|i| i.desc.contains("next buffer")));
    assert_eq!(e.echo().text, "SPC b");
    e.feed_keys("<BS>");
    assert_eq!(e.echo().text, "SPC");
}

#[test]
fn leader_leaf_runs_its_command() {
    let p = Project::new("leaf");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    open(&mut e, &p, "src/editor/mode.rs");
    e.feed_keys(" bn");
    assert_eq!(e.doc().name(), "main.rs");
    assert!(e.which_key().is_none());
    e.feed_keys(" wv");
    assert_eq!(e.geometry().panes.len(), 2);
}

#[test]
fn leader_prefill_opens_the_command_line_with_text() {
    let mut e = Editor::new();
    e.set_area(24, 80);
    e.feed_keys(" bb");
    assert_eq!(e.mode(), Mode::Cmdline(CmdlineKind::Ex));
    assert_eq!(e.cmdline, "buffer ");
}

#[test]
fn unbound_leader_key_reports_and_closes() {
    let mut e = Editor::new();
    e.set_area(24, 80);
    e.feed_keys(" Z");
    assert!(e.echo().error);
    assert!(e.which_key().is_none());
}

#[test]
fn space_in_insert_mode_inserts_a_space() {
    let mut e = Editor::from_text("");
    e.set_viewport(10, 40);
    e.feed_keys("ia b<Esc>");
    assert_eq!(e.text().to_string(), "a b");
}

#[test]
fn operator_pending_shows_the_motion_menu() {
    let mut e = Editor::from_text("hello world\n");
    e.set_viewport(10, 40);
    assert!(e.which_key().is_none());
    e.feed_keys("d");
    let wk = e.which_key().expect("operator menu");
    assert!(wk.subtitle.contains("delete"));
    assert!(wk.items.iter().any(|i| i.key == "w"));
    e.feed_keys("w");
    assert!(e.which_key().is_none());
    assert_eq!(e.text().to_string(), "world");
}

// ----- tree -----

#[test]
fn space_e_shows_the_tree_and_focuses_it() {
    let p = Project::new("treeshow");
    let mut e = p.editor();
    e.feed_keys(" e");
    assert!(e.tree.visible && e.tree.focused);
    let g = e.geometry();
    let t = g.tree.expect("tree rect");
    assert!(t.w >= 18 && t.w <= 32);
    assert_eq!(g.tree_sep, Some(t.w));
    // panes start after the separator
    assert_eq!(g.panes[0].rect.x, t.w + 1);
    assert_eq!(g.panes[0].rect.w, 100 - t.w - 1);
    // second press while focused hides it
    e.feed_keys(" e");
    assert!(!e.tree.visible);
    assert_eq!(e.geometry().panes[0].rect.x, 0);
}

#[test]
fn tree_rows_list_directories_first_and_enter_opens_a_file() {
    let p = Project::new("treeopen");
    let mut e = p.editor();
    e.feed_keys(" e");
    let rows: Vec<String> = e.tree.rows().iter().map(|r| r.name.clone()).collect();
    assert_eq!(rows[0], "src");
    assert!(rows.contains(&"Cargo.toml".to_string()));
    // src is first; expand it, step into main.rs
    e.feed_keys("<CR>");
    let rows: Vec<String> = e.tree.rows().iter().map(|r| r.name.clone()).collect();
    assert_eq!(&rows[..3], &["src", "editor", "main.rs"]);
    e.feed_keys("jj<CR>");
    let fx = e.take_effects();
    assert_eq!(fx.len(), 1);
    match &fx[0] {
        Effect::Open(path) => assert!(path.ends_with("src/main.rs"), "{path}"),
        other => panic!("expected Open, got {other:?}"),
    }
    assert!(!e.tree.focused, "focus returns to the window after opening");
}

#[test]
fn tree_keys_move_collapse_and_jump() {
    let p = Project::new("treekeys");
    let mut e = p.editor();
    // open src, then editor inside it
    e.feed_keys(" e<CR>j<CR>");
    let n = e.tree.rows().len();
    assert_eq!(n, 6, "{:?}", e.tree.rows().iter().map(|r| r.name.clone()).collect::<Vec<_>>());
    e.feed_keys("G");
    assert_eq!(e.tree.sel, n - 1);
    e.feed_keys("gg");
    assert_eq!(e.tree.sel, 0);
    e.feed_keys("h");
    let rows = e.tree.rows();
    assert!(!rows[0].expanded);
    assert!(rows.len() < n);
}

#[test]
fn tree_focus_moves_with_ctrl_w_and_escape() {
    let p = Project::new("treefocus");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    e.feed_keys(" e");
    assert!(e.tree.focused);
    e.feed_keys("<Esc>");
    assert!(!e.tree.focused && e.tree.visible);
    // Ctrl-w h from the leftmost window goes to the tree
    e.feed_keys("<C-w>h");
    assert!(e.tree.focused);
    e.feed_keys("<C-w>l");
    assert!(!e.tree.focused);
}

#[test]
fn opening_a_file_reveals_it_in_the_tree() {
    let p = Project::new("reveal");
    let mut e = p.editor();
    e.feed_keys(" e<Esc>");
    open(&mut e, &p, "src/editor/mode.rs");
    let rows = e.tree.rows();
    let sel = &rows[e.tree.sel];
    assert_eq!(sel.name, "mode.rs");
}

#[test]
fn keys_do_not_reach_the_buffer_while_the_tree_has_focus() {
    let p = Project::new("treegrab");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    e.feed_keys(" e");
    e.feed_keys("dd");
    assert_eq!(e.text().to_string(), "fn main() {}");
}

// ----- status, echo, completion -----

#[test]
fn pane_status_reports_position_language_and_state() {
    let p = Project::new("status");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    let s = e.pane_status(0);
    assert_eq!(s.name, "src/main.rs");
    assert_eq!(s.language, "rust");
    assert_eq!((s.line, s.col), (1, 1));
    assert_eq!(s.eol, "LF");
    assert!(!s.modified && s.active);
    e.feed_keys("A;<Esc>");
    let s = e.pane_status(0);
    assert!(s.modified);
    assert_eq!(s.col, 13);
}

#[test]
fn inactive_pane_status_is_not_active() {
    let p = Project::new("status2");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    e.feed_keys(":vsplit<CR>");
    assert!(!e.pane_status(0).active);
    assert!(e.pane_status(1).active);
}

#[test]
fn echo_follows_the_mode() {
    let mut e = Editor::from_text("abc\n");
    e.set_viewport(10, 40);
    assert_eq!(e.echo().kind, EchoKind::Empty);
    e.feed_keys("i");
    assert_eq!(e.echo().text, "-- INSERT --");
    e.feed_keys("<Esc>v");
    assert_eq!(e.echo().text, "-- VISUAL --");
    e.feed_keys("<Esc>V");
    assert_eq!(e.echo().text, "-- VISUAL LINE --");
    e.feed_keys("<Esc>R");
    assert_eq!(e.echo().text, "-- REPLACE --");
    e.feed_keys("<Esc>qa");
    assert_eq!(e.echo().text, "recording @a");
}

#[test]
fn echo_shows_pending_keys() {
    let mut e = Editor::from_text("abc\n");
    e.set_viewport(10, 40);
    e.feed_keys("2d");
    assert_eq!(e.echo().kind, EchoKind::Pending);
    assert!(e.echo().text.contains('d'));
}

#[test]
fn visual_line_count_counts_lines() {
    let mut e = Editor::from_text("a\nb\nc\nd\n");
    e.set_viewport(10, 40);
    e.feed_keys("Vjj");
    assert_eq!(e.visual_line_count(), 3);
}

#[test]
fn completion_lists_named_commands_with_keys_and_docs() {
    let mut e = Editor::new();
    e.set_area(24, 80);
    assert!(e.completions().is_none());
    e.feed_keys(":buf");
    let c = e.completions().expect("candidates");
    assert!(c.selected.is_none());
    let first = &c.items[0];
    assert_eq!(first.kind, CandKind::Command);
    assert!(first.label.starts_with("buffer"));
    let switch = c.items.iter().find(|i| i.label == "buffer-switch").unwrap();
    assert_eq!(switch.keys, "SPC b b");
    assert!(!switch.doc.is_empty());
}

#[test]
fn tab_cycles_candidates_and_rewrites_the_line() {
    let mut e = Editor::new();
    e.set_area(24, 80);
    e.feed_keys(":buffer-");
    e.feed_keys("<Tab>");
    let first = e.cmdline.clone();
    assert!(first.starts_with("buffer-"));
    assert_eq!(e.completions().unwrap().selected, Some(0));
    e.feed_keys("<Tab>");
    assert_ne!(e.cmdline, first);
    e.feed_keys("<S-Tab>");
    assert_eq!(e.cmdline, first);
}

#[test]
fn typing_after_tab_starts_a_new_completion() {
    let mut e = Editor::new();
    e.set_area(24, 80);
    e.feed_keys(":buffer-<Tab>x");
    assert!(e.completions().is_none() || e.completions().unwrap().selected.is_none());
}

#[test]
fn file_completion_lists_directories_first() {
    let p = Project::new("filecomp");
    let mut e = p.editor();
    e.feed_keys(":e src/editor/");
    let c = e.completions().unwrap();
    let labels: Vec<&str> = c.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, vec!["keymap.rs", "mode.rs"]);
    assert!(c.items.iter().all(|i| i.kind == CandKind::File));
    e.feed_keys("<Tab><Tab>");
    assert_eq!(e.cmdline, "e src/editor/mode.rs");
    e.feed_keys("<CR>");
    assert!(matches!(e.take_effects().as_slice(), [Effect::Open(p)] if p == "src/editor/mode.rs"));
}

#[test]
fn file_completion_marks_directories() {
    let p = Project::new("dircomp");
    let mut e = p.editor();
    e.feed_keys(":e s");
    let c = e.completions().unwrap();
    assert_eq!(c.items[0].label, "src/");
    assert_eq!(c.items[0].kind, CandKind::Dir);
}

#[test]
fn buffer_completion_lists_open_buffers() {
    let p = Project::new("bufcomp");
    let mut e = p.editor();
    open(&mut e, &p, "src/main.rs");
    open(&mut e, &p, "src/editor/mode.rs");
    e.feed_keys(":b ");
    let c = e.completions().unwrap();
    let labels: Vec<&str> = c.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, vec!["main.rs", "mode.rs"]);
}

#[test]
fn find_opens_the_best_fuzzy_match() {
    let p = Project::new("find");
    let mut e = p.editor();
    e.feed_keys(":find kmap<CR>");
    match e.take_effects().as_slice() {
        [Effect::Open(path)] => assert!(path.ends_with("src/editor/keymap.rs"), "{path}"),
        other => panic!("{other:?}"),
    }
    e.feed_keys(":find zzzz<CR>");
    assert!(e.echo().text.starts_with("E345"));
}

#[test]
fn find_without_a_name_opens_the_command_line() {
    let p = Project::new("findempty");
    let mut e = p.editor();
    e.feed_keys(":find<CR>");
    assert_eq!(e.cmdline, "find ");
}

// ----- insert mode Ctrl-o -----

#[test]
fn ctrl_o_runs_one_command_then_returns_to_insert() {
    let mut e = Editor::from_text("world\n");
    e.set_viewport(10, 40);
    e.feed_keys("ihello <C-o>0X<Esc>");
    assert_eq!(e.text().to_string(), "Xhello world");
}

#[test]
fn ctrl_o_at_the_end_of_a_line_returns_after_the_last_character_when_the_cursor_stays() {
    let mut e = Editor::from_text("ab\n");
    e.set_viewport(10, 40);
    // `l` cannot move off the last character, so insert resumes after it
    e.feed_keys("A<C-o>lX<Esc>");
    assert_eq!(e.text().to_string(), "abX");
}

#[test]
fn ctrl_o_command_that_moves_the_cursor_resumes_there() {
    let mut e = Editor::from_text("ab\n");
    e.set_viewport(10, 40);
    e.feed_keys("A<C-o>hX<Esc>");
    assert_eq!(e.text().to_string(), "Xab");
}

#[test]
fn ctrl_o_with_a_pending_operator_waits_for_the_whole_command() {
    let mut e = Editor::from_text("one two three\n");
    e.set_viewport(10, 40);
    e.feed_keys("A<C-o>dbX<Esc>");
    assert_eq!(e.text().to_string(), "one two eX");
}

use oxidy_core::{EditAt, Editor, Pos};

fn text(e: &Editor) -> String {
    e.doc().to_file_string()
}

fn cursors(e: &Editor) -> Vec<usize> {
    let mut v = e.window_extras(0).to_vec();
    v.push(e.cursor());
    v.sort_unstable();
    v
}

#[test]
fn ctrl_n_adds_the_next_whole_word() {
    let mut e = Editor::from_text("foo foobar foo baz foo\n");
    e.feed_keys("<C-n>");
    assert_eq!(e.cursor_count(), 2);
    assert_eq!(cursors(&e), vec![0, 11], "foobar is not a match");
    e.feed_keys("<C-n>");
    assert_eq!(cursors(&e), vec![0, 11, 19]);
    // the primary cursor is the newest one
    assert_eq!(e.cursor(), 19);
    e.feed_keys("<C-n>");
    assert_eq!(e.cursor_count(), 3, "all matches have a cursor already");
}

#[test]
fn ctrl_n_keeps_the_place_inside_the_word() {
    let mut e = Editor::from_text("abc abc\n");
    e.feed_keys("l<C-n>");
    assert_eq!(cursors(&e), vec![1, 5]);
}

#[test]
fn ctrl_n_needs_a_word() {
    let mut e = Editor::from_text("  x\n");
    e.feed_keys("<C-n>");
    assert_eq!(e.cursor_count(), 1);
}

#[test]
fn change_word_at_every_cursor() {
    let mut e = Editor::from_text("foo bar foo baz foo\n");
    e.feed_keys("<C-n><C-n>cwX<Esc>");
    assert_eq!(text(&e), "X bar X baz X\n");
    assert_eq!(e.cursor_count(), 3);
    // the cursors stand on the last typed character, as after Esc
    assert_eq!(cursors(&e), vec![0, 6, 12]);
}

#[test]
fn typing_shows_at_every_cursor_before_escape() {
    let mut e = Editor::from_text("a\nb\nc\n");
    e.feed_keys("<C-Down><C-Down>A;");
    assert_eq!(text(&e), "a;\nb;\nc;\n");
    e.feed_keys("x<BS><BS>");
    assert_eq!(text(&e), "a\nb\nc\n");
}

#[test]
fn append_on_several_lines_and_leave() {
    let mut e = Editor::from_text("a\nb\nc\n");
    e.feed_keys("<C-Down><C-Down>A;<Esc>");
    assert_eq!(text(&e), "a;\nb;\nc;\n");
    assert_eq!(cursors(&e), vec![1, 4, 7]);
    e.feed_keys("<Esc>");
    assert_eq!(e.cursor_count(), 1);
}

#[test]
fn delete_a_character_at_each_cursor() {
    let mut e = Editor::from_text("ab ab ab\n");
    e.feed_keys("<C-n><C-n>x");
    assert_eq!(text(&e), "b b b\n");
}

#[test]
fn motions_move_every_cursor() {
    let mut e = Editor::from_text("ab\ncd\nef\n");
    e.feed_keys("<C-Down><C-Down>l");
    assert_eq!(cursors(&e), vec![1, 4, 7]);
    e.feed_keys("0");
    assert_eq!(cursors(&e), vec![0, 3, 6]);
}

#[test]
fn cursors_that_meet_become_one() {
    let mut e = Editor::from_text("ab\ncd\n");
    e.feed_keys("<C-Down>");
    assert_eq!(e.cursor_count(), 2);
    // the one on the last line cannot move down; the other joins it there
    e.feed_keys("j");
    assert_eq!(e.cursor_count(), 1);
}

#[test]
fn one_undo_step_for_all_cursors() {
    let mut e = Editor::from_text("foo bar foo\n");
    e.feed_keys("<C-n>cwX<Esc>");
    assert_eq!(text(&e), "X bar X\n");
    e.feed_keys("u");
    assert_eq!(text(&e), "foo bar foo\n");
    assert_eq!(e.cursor_count(), 2, "undo moves the cursors with the text and keeps them");
    e.feed_keys("<C-r>");
    assert_eq!(text(&e), "X bar X\n");
}

#[test]
fn line_commands_act_once_per_line() {
    let mut e = Editor::from_text("a a\nb\n");
    e.feed_keys("<C-n>");
    assert_eq!(e.cursor_count(), 2);
    e.feed_keys("dd");
    assert_eq!(text(&e), "b\n");
}

#[test]
fn open_a_line_under_each_cursor() {
    let mut e = Editor::from_text("a\nb\n");
    e.feed_keys("<C-Down>ox<Esc>");
    assert_eq!(text(&e), "a\nx\nb\nx\n");
}

#[test]
fn enter_and_backspace_apply_everywhere() {
    let mut e = Editor::from_text("ab ab\n");
    e.feed_keys("<C-n>i<CR>");
    assert_eq!(text(&e), "\nab \nab\n");
    e.feed_keys("<BS>");
    assert_eq!(text(&e), "ab ab\n");
}

#[test]
fn dot_repeats_at_every_cursor() {
    let mut e = Editor::from_text("foo foo foo foo\n");
    e.feed_keys("cwX<Esc>w<C-n>.");
    assert_eq!(text(&e), "X X X foo\n");
}

#[test]
fn escape_in_normal_mode_drops_the_extra_cursors() {
    let mut e = Editor::from_text("a a a\n");
    e.feed_keys("<C-n><C-n>");
    assert_eq!(e.cursor_count(), 3);
    e.feed_keys("<Esc>");
    assert_eq!(e.cursor_count(), 1);
    assert_eq!(e.cursor(), 4, "the primary cursor stays where it was");
}

#[test]
fn changes_from_elsewhere_move_them_along() {
    let mut e = Editor::from_text("foo foo\nbar\n");
    e.feed_keys("<C-n>");
    assert_eq!(cursors(&e), vec![0, 4]);
    // an edit that did not come from the cursors, as a server's format does
    e.apply_edits(0, vec![EditAt { start: Pos { line: 1, col: 0 }, end: Pos { line: 1, col: 3 }, text: "baz".into() }]);
    e.feed_keys("l");
    assert_eq!(e.cursor_count(), 2);
    let e2 = e.window_extras(0).to_vec();
    assert_eq!(e2, vec![1], "both moved right by the l");
    // an edit before them shifts them
    let mut e = Editor::from_text("foo foo\nbar\n");
    e.feed_keys("<C-n>");
    e.apply_edits(0, vec![EditAt { start: Pos { line: 0, col: 0 }, end: Pos { line: 0, col: 0 }, text: "xx".into() }]);
    e.feed_keys("<Esc>");
    assert_eq!(e.cursor_count(), 1);
}

#[test]
fn commands_that_make_no_sense_with_several_cursors_drop_them() {
    let mut e = Editor::from_text("a a\n");
    e.feed_keys("<C-n>v");
    assert_eq!(e.cursor_count(), 1);
}

#[test]
fn yank_takes_a_piece_from_every_cursor() {
    let mut e = Editor::from_text("ab cd\nxy cd\n");
    // the primary cursor is on the second line
    e.feed_keys("<C-Down>yw");
    assert_eq!(e.cursor_count(), 2);
    e.feed_keys("$p");
    assert_eq!(text(&e), "ab cdab \nxy cdxy \n");
}

#[test]
fn a_word_typed_with_the_menu_open_does_not_break_the_cursors() {
    let mut e = Editor::from_text("a\nb\n");
    e.set_assist(true);
    e.feed_keys("<C-Down>Afoo.bar<Esc>");
    assert_eq!(text(&e), "afoo.bar\nbfoo.bar\n");
    assert!(e.menu().is_none());
}

// ----- yank, paste, select all, and cursors that outlive other commands -----

fn ed(text: &str) -> Editor {
    let mut e = Editor::from_text(text);
    e.set_viewport(20, 80);
    e
}

#[test]
fn yank_at_every_cursor_and_paste_one_piece_back_to_each() {
    let mut e = ed("a1 b2 c3\nxxxxxxxx\n");
    e.feed_keys(":cursors \\d<CR>");
    assert_eq!(e.cursor_count(), 3);
    e.feed_keys("yl");
    assert_eq!(e.cursor_count(), 3, "yank keeps the cursors");
    e.feed_keys("jp");
    assert_eq!(text(&e), "a1 b2 c3\nxx1xxx2xxx3\n");
}

#[test]
fn the_register_holds_the_pieces_joined_by_newlines() {
    let mut e = ed("a1 b2 c3\n");
    e.feed_keys(":cursors \\d<CR>yl<Esc>$p");
    assert_eq!(e.cursor_count(), 1);
    assert_eq!(text(&e), "a1 b2 c31\n2\n3\n");
}

#[test]
fn yanked_lines_paste_as_lines_when_the_cursors_are_gone() {
    let mut e = ed("a\nb\nc\n");
    e.feed_keys(":cursors ^\\w<CR>yy");
    assert_eq!(e.cursor_count(), 3);
    e.feed_keys("<Esc>Gp");
    assert_eq!(text(&e), "a\nb\nc\na\nb\nc\n");
}

#[test]
fn pieces_do_not_distribute_when_the_cursor_count_differs() {
    let mut e = ed("a1 b2 c3\nxxxx\nyyyy\n");
    e.feed_keys(":cursors \\d<CR>yl<Esc>j<C-Down>");
    assert_eq!(e.cursor_count(), 2);
    e.feed_keys("p");
    // the same joined text goes after each cursor
    assert_eq!(text(&e), "a1 b2 c3\nxx1\n2\n3xx\nyy1\n2\n3yy\n");
}

#[test]
fn a_changed_register_is_not_taken_for_the_pieces() {
    let mut e = ed("a1 b2\nxxxx\n");
    e.feed_keys(":cursors \\d<CR>yl");
    e.feed_keys("<Esc>jyl");
    e.feed_keys(":cursors x<CR>p");
    assert_eq!(text(&e), "a1 b2\nxxxxxxxx\n");
}

#[test]
fn alt_n_puts_a_cursor_on_every_whole_word_match() {
    let mut e = ed("foo foobar foo baz foo\n");
    e.feed_keys("<A-n>");
    assert_eq!(e.cursor_count(), 3);
    assert_eq!(cursors(&e), vec![0, 11, 19]);
    assert_eq!(e.cursor(), 0, "the cursor stays where it was");
    e.feed_keys("cwX<Esc>");
    assert_eq!(text(&e), "X foobar X baz X\n");
}

#[test]
fn alt_n_keeps_the_place_inside_the_word() {
    let mut e = ed("abc abc abc\n");
    e.feed_keys("l<A-n>");
    assert_eq!(cursors(&e), vec![1, 5, 9]);
}

#[test]
fn alt_n_on_a_lone_word_says_so() {
    let mut e = ed("alone here\n");
    e.feed_keys("<A-n>");
    assert_eq!(e.cursor_count(), 1);
    assert!(e.message().is_some_and(|m| m.text.contains("only one")));
}

#[test]
fn cursors_command_takes_a_pattern() {
    let mut e = ed("one 12 two 345 three 6\n");
    e.feed_keys(":cursors \\d\\+<CR>");
    assert_eq!(cursors(&e), vec![4, 11, 21]);
    e.feed_keys("dw");
    assert_eq!(text(&e), "one two three \n");
}

#[test]
fn cursors_command_with_no_match_says_so() {
    let mut e = ed("abc\n");
    e.feed_keys(":cursors zzz<CR>");
    assert_eq!(e.cursor_count(), 1);
    assert!(e.message().is_some_and(|m| m.error));
}

#[test]
fn undo_keeps_the_cursors_and_moves_them_back() {
    let mut e = ed("foo bar foo\n");
    e.feed_keys("<C-n>");
    assert_eq!(e.cursor_count(), 2);
    e.feed_keys("x");
    assert_eq!(text(&e), "oo bar oo\n");
    e.feed_keys("u");
    assert_eq!(text(&e), "foo bar foo\n");
    assert_eq!(e.cursor_count(), 2, "undo does not drop the extra cursors");
    e.feed_keys("x");
    assert_eq!(text(&e), "oo bar oo\n");
}

#[test]
fn redo_keeps_the_cursors_too() {
    let mut e = ed("foo bar foo\n");
    e.feed_keys("<C-n>x");
    e.feed_keys("u<C-r>");
    assert_eq!(text(&e), "oo bar oo\n");
    assert_eq!(e.cursor_count(), 2);
}

#[test]
fn ex_commands_that_do_not_edit_keep_the_cursors() {
    let mut e = ed("foo bar foo\n");
    e.feed_keys("<C-n>:set nonumber<CR>");
    assert_eq!(e.cursor_count(), 2);
}

#[test]
fn an_ex_edit_elsewhere_moves_the_cursors_along() {
    let mut e = ed("a foo\nb foo\n");
    e.feed_keys("w<C-n>");
    assert_eq!(cursors(&e), vec![2, 8]);
    e.feed_keys(":1s/a/AAA/<CR>");
    assert_eq!(text(&e), "AAA foo\nb foo\n");
    assert_eq!(e.window_extras(0), &[4]);
}

#[test]
fn replacing_the_whole_text_drops_the_cursors() {
    let mut d = oxidy_core::Document::default();
    d.fill("abc");
    let v = d.version;
    assert_eq!(d.map_since(v, 2), Some(2));
    d.fill("xyz");
    assert_eq!(d.map_since(v, 2), None);
}

#[test]
fn a_macro_runs_at_every_cursor() {
    let mut e = ed("foo bar foo\n");
    e.feed_keys("<C-n>qaxq");
    assert_eq!(text(&e), "oo bar oo\n");
    e.feed_keys("@a");
    assert_eq!(text(&e), "o bar o\n");
    assert_eq!(e.cursor_count(), 2);
}

#[test]
fn a_macro_with_a_whole_edit_runs_once_per_cursor() {
    let mut e = ed("foo bar foo\n");
    // record on a single cursor, play on two
    e.feed_keys("qaA!<Esc>q");
    assert_eq!(text(&e), "foo bar foo!\n");
    let mut e = ed("a x\nb x\n");
    e.feed_keys("qaA!<Esc>q");
    e.feed_keys("j<C-Up>");
    assert_eq!(e.cursor_count(), 2);
    e.feed_keys("@a");
    assert_eq!(text(&e), "a x!!\nb x!\n", "the recording went on line 0 only");
}

#[test]
fn visual_mode_still_drops_the_extra_cursors() {
    let mut e = ed("foo bar foo\n");
    e.feed_keys("<C-n>v");
    assert_eq!(e.cursor_count(), 1);
}

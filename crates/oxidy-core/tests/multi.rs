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
    assert_eq!(e.cursor_count(), 1, "the old positions mean nothing after an undo");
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
fn changes_from_elsewhere_drop_them() {
    let mut e = Editor::from_text("foo foo\nbar\n");
    e.feed_keys("<C-n>");
    assert_eq!(e.cursor_count(), 2);
    // an edit that did not come from the cursors, as a server's format does
    e.apply_edits(0, vec![EditAt { start: Pos { line: 1, col: 0 }, end: Pos { line: 1, col: 3 }, text: "baz".into() }]);
    e.feed_keys("l");
    assert_eq!(e.cursor_count(), 1);
}

#[test]
fn commands_that_make_no_sense_with_several_cursors_drop_them() {
    let mut e = Editor::from_text("a a\n");
    e.feed_keys("<C-n>v");
    assert_eq!(e.cursor_count(), 1);
}

#[test]
fn yank_uses_only_the_primary_cursor() {
    let mut e = Editor::from_text("ab cd\nxy cd\n");
    // the primary cursor is on the second line
    e.feed_keys("<C-Down>yw");
    assert_eq!(e.cursor_count(), 2);
    e.feed_keys("$p");
    assert_eq!(text(&e), "ab cdxy \nxy cdxy \n");
}

#[test]
fn a_word_typed_with_the_menu_open_does_not_break_the_cursors() {
    let mut e = Editor::from_text("a\nb\n");
    e.set_assist(true);
    e.feed_keys("<C-Down>Afoo.bar<Esc>");
    assert_eq!(text(&e), "afoo.bar\nbfoo.bar\n");
    assert!(e.menu().is_none());
}

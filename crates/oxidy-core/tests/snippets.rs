use oxidy_core::{Editor, MenuItem};

fn text(e: &Editor) -> String {
    e.doc().to_file_string()
}

fn snippet_item(label: &str, src: &str) -> MenuItem {
    MenuItem { label: label.into(), detail: String::new(), kind: 's', insert: src.into(), filter: label.into(), snippet: true, start: None, extra: Vec::new() }
}

fn plain_item(label: &str) -> MenuItem {
    MenuItem { label: label.into(), detail: String::new(), kind: 'f', insert: label.into(), filter: label.into(), snippet: false, start: None, extra: Vec::new() }
}

/// An editor in Insert mode with `typed` before the cursor, with a snippet accepted from the menu.
fn accepted(before: &str, typed: &str, src: &str) -> Editor {
    let mut e = Editor::from_text(before);
    e.feed_keys(&format!("A{typed}"));
    let line = e.doc().text.line_of(e.cursor());
    e.set_completion(0, line, vec![snippet_item(typed, src)]);
    assert!(e.menu().is_some(), "the menu is open");
    e.feed_keys("<Tab>");
    e
}

/// Selected text on line 0, as the renderer sees it.
fn selected(e: &Editor, line: usize) -> Vec<(usize, usize)> {
    e.snippet_spans(line)
}

#[test]
fn accepting_a_snippet_inserts_the_text_and_selects_the_first_stop() {
    let e = accepted("", "fn", "fn ${1:name}(${2:args}) {\n\t$0\n}");
    assert_eq!(text(&e), "fn name(args) {\n\t\n}\n");
    assert_eq!(selected(&e, 0), vec![(3, 7)]);
    assert!(e.snippet_active());
    assert_eq!(e.cursor(), 7);
}

#[test]
fn typing_replaces_the_placeholder_and_tab_goes_on() {
    let mut e = accepted("", "fn", "fn ${1:name}(${2:args}) {\n\t$0\n}");
    e.feed_keys("foo");
    assert_eq!(text(&e).lines().next().unwrap(), "fn foo(args) {");
    assert!(selected(&e, 0).is_empty());
    e.feed_keys("<Tab>");
    assert_eq!(selected(&e, 0), vec![(7, 11)], "args moved right with the longer name");
    e.feed_keys("a: u8");
    assert_eq!(text(&e).lines().next().unwrap(), "fn foo(a: u8) {");
    e.feed_keys("<Tab>");
    // the final stop: the session is over and the cursor is on the body line
    assert!(!e.snippet_active());
    e.feed_keys("x");
    assert_eq!(text(&e), "fn foo(a: u8) {\n\tx\n}\n");
}

#[test]
fn shift_tab_goes_back() {
    let mut e = accepted("", "fn", "fn ${1:name}(${2:args})");
    e.feed_keys("<Tab>");
    assert_eq!(selected(&e, 0), vec![(8, 12)]);
    e.feed_keys("<S-Tab>");
    assert_eq!(selected(&e, 0), vec![(3, 7)]);
    // nothing before the first stop
    e.feed_keys("<S-Tab>");
    assert_eq!(selected(&e, 0), vec![(3, 7)]);
}

#[test]
fn a_stop_without_text_has_nothing_selected() {
    let mut e = accepted("", "x", "f($1, $2)");
    assert!(selected(&e, 0).is_empty());
    e.feed_keys("a<Tab>b");
    assert_eq!(text(&e), "f(a, b)\n");
}

#[test]
fn a_mirror_is_typed_everywhere_at_once() {
    let mut e = accepted("", "let", "let ${1:x} = $1;");
    assert_eq!(text(&e), "let x = x;\n");
    assert_eq!(selected(&e, 0), vec![(4, 5), (8, 9)]);
    e.feed_keys("abc");
    assert_eq!(text(&e), "let abc = abc;\n");
    e.feed_keys("<BS>");
    assert_eq!(text(&e), "let ab = ab;\n");
    e.feed_keys("<Tab>");
    assert!(!e.snippet_active());
    assert_eq!(e.cursor_count(), 1, "the mirror cursor is gone");
}

#[test]
fn backspace_on_the_selection_clears_every_copy() {
    let mut e = accepted("", "let", "let ${1:x} = $1;");
    e.feed_keys("<BS>");
    assert_eq!(text(&e), "let  = ;\n");
    e.feed_keys("q");
    assert_eq!(text(&e), "let q = q;\n");
}

#[test]
fn a_mirror_that_comes_first_still_follows() {
    let mut e = accepted("", "m", "$1 -> ${1:t}");
    assert_eq!(text(&e), "t -> t\n");
    e.feed_keys("Ab");
    assert_eq!(text(&e), "Ab -> Ab\n");
}

#[test]
fn new_lines_keep_the_indent_of_the_line() {
    let mut e = Editor::from_text("");
    e.feed_keys("A    fo");
    e.set_completion(0, 0, vec![snippet_item("fo", "for ${1:i} {\n\t$0\n}")]);
    e.feed_keys("<Tab>");
    assert_eq!(text(&e), "    for i {\n    \t\n    }\n");
}

#[test]
fn a_choice_opens_a_menu_of_its_options() {
    let mut e = accepted("", "v", "${1|pub,pub(crate),priv|} fn");
    assert_eq!(text(&e), "pub fn\n");
    let m = e.menu().expect("the options");
    assert_eq!(m.shown.len(), 3);
    e.feed_keys("<C-n><C-n><Tab>");
    assert_eq!(text(&e), "pub(crate) fn\n");
    assert!(e.menu().is_none());
}

#[test]
fn typing_over_a_choice_filters_the_options() {
    let mut e = accepted("", "v", "${1|alpha,beta,gamma|}");
    e.feed_keys("g");
    let m = e.menu().expect("filtered");
    let shown: Vec<&str> = m.shown.iter().map(|i| m.items[*i].label.as_str()).collect();
    assert_eq!(shown, vec!["gamma"]);
    e.feed_keys("<Tab>");
    assert_eq!(text(&e), "gamma\n");
}

#[test]
fn replacing_a_placeholder_drops_the_stops_inside_it() {
    let mut e = accepted("", "p", "${1:foo ${2:bar}} end$0");
    assert_eq!(text(&e), "foo bar end\n");
    e.feed_keys("X<Tab>");
    // stop 2 lived inside what was replaced, so Tab goes to the final stop
    assert!(!e.snippet_active());
    assert_eq!(e.cursor(), 5);
    assert_eq!(text(&e), "X end\n");
}

#[test]
fn a_placeholder_can_be_left_as_it_is() {
    let mut e = accepted("", "fn", "fn ${1:name}() {}");
    e.feed_keys("<Tab>");
    assert_eq!(text(&e), "fn name() {}\n");
    assert!(!e.snippet_active());
}

#[test]
fn moving_the_cursor_unselects_but_keeps_the_stops() {
    let mut e = accepted("", "fn", "fn ${1:name}(${2:a})");
    e.feed_keys("<Left>");
    assert!(selected(&e, 0).is_empty());
    e.feed_keys("X");
    assert_eq!(text(&e), "fn namXe(a)\n");
    e.feed_keys("<Tab>");
    assert_eq!(selected(&e, 0), vec![(9, 10)]);
}

#[test]
fn escape_ends_the_session_and_undo_takes_the_snippet_back() {
    let mut e = accepted("", "fn", "fn ${1:name}() {}");
    e.feed_keys("<Esc>");
    assert!(!e.snippet_active());
    assert_eq!(text(&e), "fn name() {}\n");
    e.feed_keys("u");
    assert_eq!(text(&e), "");
}

#[test]
fn enter_in_a_placeholder_replaces_it_with_a_line_break() {
    let mut e = accepted("", "x", "[${1:a}]");
    e.feed_keys("<CR>");
    // Enter between brackets opens the pair, as it does without a snippet
    assert_eq!(text(&e), "[\n    \n]\n");
}

#[test]
fn a_dot_repeat_types_the_snippet_with_its_default_text() {
    let mut e = Editor::from_text("\n\n");
    e.feed_keys("A");
    e.feed_keys("ab");
    e.set_completion(0, 0, vec![snippet_item("ab", "ab(${1:x}, ${2:y})")]);
    e.feed_keys("<Tab>");
    e.feed_keys("1<Tab>2<Esc>");
    assert_eq!(text(&e).lines().next().unwrap(), "ab(1, 2)");
    e.feed_keys("j.");
    assert_eq!(text(&e).lines().nth(1).unwrap(), "ab(x, y)");
}

#[test]
fn plain_items_still_work() {
    let mut e = Editor::from_text("");
    e.feed_keys("Afo");
    e.set_completion(0, 0, vec![plain_item("foo")]);
    e.feed_keys("<Tab>");
    assert_eq!(text(&e), "foo\n");
    assert!(!e.snippet_active());
}

#[test]
fn a_snippet_without_stops_leaves_the_cursor_at_its_end() {
    let mut e = accepted("", "p", "println!()");
    assert!(!e.snippet_active());
    assert_eq!(e.cursor(), 10);
    e.feed_keys("x");
    assert_eq!(text(&e), "println!()x\n");
}

#[test]
fn the_final_stop_can_sit_inside_the_text() {
    let mut e = accepted("", "p", "foo($0)");
    assert!(!e.snippet_active());
    assert_eq!(e.cursor(), 4);
    e.feed_keys("1");
    assert_eq!(text(&e), "foo(1)\n");
}

#[test]
fn text_typed_before_a_later_stop_pushes_it_along() {
    let mut e = accepted("", "x", "$1$2$0");
    e.feed_keys("ab<Tab>cd");
    assert_eq!(text(&e), "abcd\n");
}

#[test]
fn a_second_snippet_replaces_the_session() {
    let mut e = accepted("", "a", "a(${1:x})");
    e.feed_keys("<Esc>A");
    e.feed_keys("b");
    let line = 0;
    e.set_completion(0, line, vec![snippet_item("b", "b[${1:y}]")]);
    e.feed_keys("<Tab>");
    assert!(e.snippet_active());
    e.feed_keys("Z<Tab>");
    assert_eq!(text(&e), "a(x)b[Z]\n");
}

#[test]
fn leaving_insert_mode_by_command_ends_the_session() {
    let mut e = accepted("", "fn", "fn ${1:name}(${2:a})");
    e.feed_keys("<C-o>");
    // a command from Insert mode is typed in Normal mode for one key; the text stays as it is
    e.feed_keys("<Esc>");
    assert!(!e.snippet_active());
}

#[test]
fn undo_after_walking_the_stops_restores_everything() {
    let mut e = accepted("", "fn", "fn ${1:name}(${2:args}) {}");
    e.feed_keys("foo<Tab>x<Esc>");
    assert_eq!(text(&e), "fn foo(x) {}\n");
    e.feed_keys("u");
    assert_eq!(text(&e), "");
}

#[test]
fn an_item_can_replace_text_before_the_word() {
    // `x.if` becomes a whole if statement: the server's edit starts at column 0
    let mut e = Editor::from_text("");
    e.feed_keys("Ax.if");
    let mut item = snippet_item("if", "if x {\n\t$0\n}");
    item.start = Some(0);
    e.set_completion(0, 0, vec![item]);
    e.feed_keys("<Tab>");
    assert_eq!(text(&e), "if x {\n\t\n}\n");
}

#[test]
fn a_start_inside_the_typed_text_replaces_from_there() {
    let mut e = Editor::from_text("");
    e.feed_keys("Aabcd");
    let mut item = plain_item("cdX");
    item.filter = "abcd".into();
    item.start = Some(2);
    e.set_completion(0, 0, vec![item]);
    e.feed_keys("<Tab>");
    assert_eq!(text(&e), "abcdX\n");
}

#[test]
fn a_start_on_another_line_is_ignored_by_the_host_but_never_breaks_the_core() {
    // a column past the cursor is not used
    let mut e = Editor::from_text("");
    e.feed_keys("Aab");
    let mut item = plain_item("abc");
    item.start = Some(50);
    e.set_completion(0, 0, vec![item]);
    e.feed_keys("<Tab>");
    assert_eq!(text(&e), "abc\n");
}

// ----- edits that come with a completion item -----

fn edit_at(from: (usize, usize), to: (usize, usize), text: &str) -> oxidy_core::EditAt {
    oxidy_core::EditAt {
        start: oxidy_core::Pos { line: from.0, col: from.1 },
        end: oxidy_core::Pos { line: to.0, col: to.1 },
        text: text.into(),
    }
}

#[test]
fn a_postfix_completion_swallows_the_receiver_it_deletes() {
    // what rust-analyzer sends for `v.is_empty().if`: the word is replaced by the whole `if`,
    // and a second edit deletes `v.is_empty().` in front of it
    let mut e = Editor::from_text("    v.is_empty().if");
    e.feed_keys("A");
    let mut item = snippet_item("if", "if v.is_empty() {\n    $0\n}");
    item.extra = vec![edit_at((0, 4), (0, 17), "")];
    e.set_completion(0, 0, vec![item]);
    e.feed_keys("<Tab>");
    assert_eq!(text(&e), "    if v.is_empty() {\n        \n    }");
    assert_eq!(e.cursor(), "    if v.is_empty() {\n        ".chars().count());
}

#[test]
fn an_import_far_away_moves_the_cursor_with_it() {
    let mut e = Editor::from_text("fn f() {\n    \n}");
    e.feed_keys("jA");
    e.feed_keys("Hash");
    let mut item = plain_item("HashMap");
    item.extra = vec![edit_at((0, 0), (0, 0), "use std::collections::HashMap;\n")];
    e.set_completion(0, 1, vec![item]);
    e.feed_keys("<Tab>");
    assert_eq!(text(&e), "use std::collections::HashMap;\nfn f() {\n    HashMap\n}");
    assert_eq!(e.cursor(), "use std::collections::HashMap;\nfn f() {\n    HashMap".chars().count());
    // the typing and the import are one step
    e.feed_keys("<Esc>u");
    assert_eq!(text(&e), "fn f() {\n    \n}");
}

#[test]
fn an_edit_after_the_cursor_is_applied_too() {
    let mut e = Editor::from_text("");
    e.feed_keys("Aab");
    let mut item = plain_item("abc");
    item.extra = vec![edit_at((0, 2), (0, 2), ";")];
    e.set_completion(0, 0, vec![item]);
    e.feed_keys("<Tab>");
    assert_eq!(text(&e), "abc;\n");
    assert_eq!(e.cursor(), 3);
}

#[test]
fn an_edit_that_overlaps_the_word_is_left_out() {
    let mut e = Editor::from_text("");
    e.feed_keys("Aab");
    let mut item = plain_item("abc");
    item.extra = vec![edit_at((0, 1), (0, 2), "Z")];
    e.set_completion(0, 0, vec![item]);
    e.feed_keys("<Tab>");
    assert_eq!(text(&e), "abc\n");
}

#[test]
fn an_edit_past_the_end_of_the_file_does_not_panic() {
    let mut e = Editor::from_text("ab");
    e.feed_keys("A");
    let mut item = plain_item("abc");
    item.extra = vec![edit_at((9, 40), (12, 3), "x"), edit_at((0, 0), (5, 9), "")];
    e.set_completion(0, 0, vec![item]);
    e.feed_keys("<Tab>");
    // positions past the end land at the end of the file
    assert_eq!(text(&e), "abcx");
}

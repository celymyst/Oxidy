use oxidy_core::{EditAt, Editor, Effect, MenuItem, Mode, Pos};

fn item(label: &str) -> MenuItem {
    MenuItem { label: label.into(), detail: String::new(), kind: 'f', insert: label.into(), filter: label.into(), snippet: false, start: None, extra: Vec::new() }
}

fn asks(e: &mut Editor) -> bool {
    e.take_effects().iter().any(|f| matches!(f, Effect::Ex(l) if l == "complete"))
}

fn editor(text: &str) -> Editor {
    let mut e = Editor::from_text(text);
    e.set_assist(true);
    e
}

#[test]
fn two_word_characters_ask_for_completions() {
    let mut e = editor("");
    e.feed_keys("if");
    assert!(!asks(&mut e), "one character is too early");
    e.feed_keys("o");
    assert!(asks(&mut e));
    // a request in flight is not repeated
    e.feed_keys("ob");
    assert!(!asks(&mut e));
}

#[test]
fn nothing_is_asked_without_a_server() {
    let mut e = Editor::from_text("");
    e.feed_keys("ifoo.bar");
    assert!(!asks(&mut e));
}

#[test]
fn dot_and_double_colon_trigger() {
    let mut e = editor("");
    e.feed_keys("iself.");
    assert!(asks(&mut e));
    let mut e = editor("");
    e.feed_keys("iA:");
    assert!(!asks(&mut e));
    e.feed_keys(":");
    assert!(asks(&mut e));
}

#[test]
fn the_menu_filters_and_tab_accepts() {
    let mut e = editor("");
    e.feed_keys("ifo");
    let _ = e.take_effects();
    e.set_completion(0, 0, vec![item("bar"), item("format"), item("foo"), item("f_o")]);
    let m = e.menu().expect("menu");
    let shown: Vec<&str> = m.shown.iter().map(|i| m.items[*i].label.as_str()).collect();
    // prefix matches first, then letters in order
    assert_eq!(shown, vec!["format", "foo", "f_o"]);
    e.feed_keys("<C-n><C-n>");
    assert_eq!(e.menu().unwrap().sel, Some(1));
    e.feed_keys("<Tab>");
    assert!(e.menu().is_none());
    assert_eq!(e.text().to_string(), "foo");
    assert_eq!(e.mode(), Mode::Insert);
}

#[test]
fn typing_narrows_the_menu_and_closes_it_when_nothing_matches() {
    let mut e = editor("");
    e.feed_keys("ifo");
    let _ = e.take_effects();
    e.set_completion(0, 0, vec![item("format"), item("foo"), item("fob")]);
    assert_eq!(e.menu().unwrap().shown.len(), 3);
    e.feed_keys("r");
    assert_eq!(e.menu().unwrap().shown.len(), 1);
    e.feed_keys("z");
    assert!(e.menu().is_none());
}

#[test]
fn enter_without_a_choice_is_a_newline() {
    let mut e = editor("");
    e.feed_keys("ifo");
    let _ = e.take_effects();
    e.set_completion(0, 0, vec![item("foo"), item("format")]);
    e.feed_keys("<CR>");
    assert!(e.menu().is_none());
    assert_eq!(e.text().to_string(), "fo\n");
}

#[test]
fn enter_with_a_choice_accepts_it() {
    let mut e = editor("");
    e.feed_keys("ifo");
    let _ = e.take_effects();
    e.set_completion(0, 0, vec![item("foo"), item("format")]);
    e.feed_keys("<C-n><C-n><CR>");
    assert_eq!(e.text().to_string(), "format");
}

#[test]
fn esc_closes_the_menu_first() {
    let mut e = editor("");
    e.feed_keys("ifo");
    let _ = e.take_effects();
    e.set_completion(0, 0, vec![item("foo"), item("format")]);
    e.feed_key(oxidy_core::KeyEvent::new(oxidy_core::Key::Esc));
    assert!(e.menu().is_none());
    assert_eq!(e.mode(), Mode::Insert);
    e.feed_key(oxidy_core::KeyEvent::new(oxidy_core::Key::Esc));
    assert_eq!(e.mode(), Mode::Normal);
}

#[test]
fn a_late_answer_for_another_line_is_dropped() {
    let mut e = editor("");
    e.feed_keys("ifo");
    let _ = e.take_effects();
    e.feed_keys("<CR>x");
    e.set_completion(0, 0, vec![item("foo"), item("format")]);
    assert!(e.menu().is_none());
}

#[test]
fn dot_repeats_the_accepted_word() {
    let mut e = editor("");
    e.feed_keys("ifo");
    let _ = e.take_effects();
    e.set_completion(0, 0, vec![item("format")]);
    e.feed_keys("<C-n><Tab>");
    e.feed_keys("<Esc>.");
    // the repeat types the whole word, not the Tab, before the last letter
    assert_eq!(e.text().to_string(), "formaformatt");
}

#[test]
fn k_and_gd_go_to_the_host() {
    let mut e = Editor::from_text("foo");
    e.feed_keys("K");
    assert!(e.take_effects().iter().any(|f| matches!(f, Effect::Ex(l) if l == "hover")));
    e.feed_keys("gd");
    assert!(e.take_effects().iter().any(|f| matches!(f, Effect::Ex(l) if l == "definition")));
}

#[test]
fn the_popup_goes_away_with_the_next_key() {
    let mut e = Editor::from_text("abc");
    e.show_popup("fn main()\n\nEntry point");
    assert_eq!(e.popup().unwrap().len(), 3);
    e.feed_keys("l");
    assert!(e.popup().is_none());
    assert_eq!(e.cursor_pos(), Pos { line: 0, col: 1 });
    // Esc only closes it
    e.show_popup("x");
    e.feed_key(oxidy_core::KeyEvent::new(oxidy_core::Key::Esc));
    assert!(e.popup().is_none());
}

fn at(l: usize, c: usize) -> Pos {
    Pos { line: l, col: c }
}

#[test]
fn edits_apply_from_the_end_and_undo_together() {
    let mut e = Editor::from_text("let a = 1;\nlet b = 2;");
    let n = e.apply_edits(
        0,
        vec![
            EditAt { start: at(0, 4), end: at(0, 5), text: "alpha".into() },
            EditAt { start: at(1, 4), end: at(1, 5), text: "beta".into() },
            EditAt { start: at(0, 10), end: at(0, 10), text: " // one".into() },
        ],
    );
    assert_eq!(n, 3);
    assert_eq!(e.text().to_string(), "let alpha = 1; // one\nlet beta = 2;");
    e.feed_keys("u");
    assert_eq!(e.text().to_string(), "let a = 1;\nlet b = 2;");
}

#[test]
fn edits_keep_the_cursor_on_its_line() {
    let mut e = Editor::from_text("a\nb\nc");
    e.feed_keys("jj");
    e.apply_edits(0, vec![EditAt { start: at(0, 0), end: at(0, 1), text: "one\ntwo".into() }]);
    // a line was added above; the cursor stays on line 2 of the old text, now line 2 by position
    assert_eq!(e.cursor_pos().col, 0);
    assert!(e.cursor_pos().line <= 3);
}

#[test]
fn a_read_only_buffer_takes_no_edits() {
    let mut e = Editor::from_text("abc");
    e.docs[0].readonly = true;
    assert_eq!(e.apply_edits(0, vec![EditAt { start: at(0, 0), end: at(0, 1), text: "x".into() }]), 0);
    assert_eq!(e.text().to_string(), "abc");
}

#[test]
fn an_edit_that_ends_after_the_final_newline_does_not_add_a_line() {
    // a file "a\nb\n" is two lines in the buffer; the server sees three, the last one empty
    let mut e = Editor::from_text("a\nb\n");
    e.apply_edits(0, vec![EditAt { start: at(0, 0), end: at(2, 0), text: "A\nB\n".into() }]);
    assert_eq!(e.text().to_string(), "A\nB");
    assert!(e.doc().to_file_string().ends_with("B\n") && !e.doc().to_file_string().ends_with("\n\n"));
}

#[test]
fn an_insert_after_the_final_newline_goes_on_a_new_line() {
    let mut e = Editor::from_text("a\nb\n");
    e.apply_edits(0, vec![EditAt { start: at(2, 0), end: at(2, 0), text: "c\n".into() }]);
    assert_eq!(e.doc().to_file_string(), "a\nb\nc\n");
}

#[test]
fn an_empty_edit_after_the_final_newline_changes_nothing() {
    let mut e = Editor::from_text("a\nb\n");
    e.apply_edits(0, vec![EditAt { start: at(2, 0), end: at(2, 0), text: String::new() }]);
    assert_eq!(e.doc().to_file_string(), "a\nb\n");
}

#[test]
fn a_blank_line_can_be_added_at_the_end() {
    let mut e = Editor::from_text("a\n");
    e.apply_edits(0, vec![EditAt { start: at(1, 0), end: at(1, 0), text: "\n".into() }]);
    assert_eq!(e.doc().to_file_string(), "a\n\n");
}

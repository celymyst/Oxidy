use oxidy_core::*;

fn ed(s: &str) -> Editor {
    let idx = s.find('|').map(|b| s[..b].chars().count()).unwrap_or(0);
    let text = s.replacen('|', "", 1);
    let mut e = Editor::from_text(&text);
    e.set_viewport(20, 80);
    e.set_cursor(idx);
    e
}

fn show(e: &Editor) -> String {
    let t = e.text().to_string();
    let idx = e.cursor();
    let mut out = String::new();
    for (i, c) in t.chars().enumerate() {
        if i == idx {
            out.push('|');
        }
        out.push(c);
    }
    if idx >= t.chars().count() {
        out.push('|');
    }
    out
}

fn run(initial: &str, keys: &str) -> String {
    let mut e = ed(initial);
    e.feed_keys(keys);
    show(&e)
}

macro_rules! cases {
    ($($name:ident: $init:expr, $keys:expr => $want:expr;)*) => {
        $(#[test] fn $name() { assert_eq!(run($init, $keys), $want, "keys: {}", $keys); })*
    };
}


cases! {
    // marks follow edits
    mark_moves_with_lines_added_above: "|b\nc\nd", "jmaggOnew<Esc>'ax" => "new\nb\n|\nd";
    mark_moves_with_text_deleted_before: "|abcd", "$ma0x0`a" => "bc|d";
    mark_moves_back_on_undo: "|abcd", "$ma0xu0`a" => "abc|d";
    mark_after_redo: "|abcd", "$ma0xu<C-r>0`a" => "bc|d";
    mark_stays_when_text_after_it_changes: "|abcd", "lmallx0`a" => "a|bc";
    mark_in_deleted_text_goes_to_its_start: "ab|cdef", "lmalld2h0`a" => "abc|f";
    ex_range_follows_a_moved_mark: "|a\nb\nc", "jmaggOx<Esc>:'ad<CR>" => "x\na\n|c";
    marks_belong_to_their_buffer: "|abc", "lma:enew<CR>ix<Esc>:b1<CR>`ax" => "a|c";

    // tag objects
    tag_inner: "<div><b>he|llo</b> x</div>", "dit" => "<div><b>|</b> x</div>";
    tag_around: "<div><b>he|llo</b> x</div>", "dat" => "<div>| x</div>";
    tag_inner_count: "<div><b>he|llo</b> x</div>", "d2it" => "<div>|</div>";
    tag_around_count: "<div><b>he|llo</b> x</div>", "d2at" => "|";
    tag_change: "<p class=\"a\">te|xt</p>", "citnew<Esc>" => "<p class=\"a\">ne|w</p>";
    tag_visual: "<p>te|xt</p>", "vitd" => "<p>|</p>";
    tag_cursor_on_open_tag: "<a>|<b>x</b></a>", "dit" => "<a><b>|</b></a>";
    tag_cursor_on_close_tag: "<a><b>x</b|></a>", "dit" => "<a><b>|</b></a>";
    tag_self_closing_is_not_an_element: "<p>a<br/>|b</p>", "dit" => "<p>|</p>";
    tag_void_element_is_not_an_element: "<p>a<br>|b</p>", "dit" => "<p>|</p>";
    tag_comment_is_skipped: "<!-- <x> --><p>|a</p>", "dit" => "<!-- <x> --><p>|</p>";
    tag_attribute_with_gt: "<a title=\"x>y\">te|xt</a>", "dit" => "<a title=\"x>y\">|</a>";
    tag_same_name_nested_inner: "<div><div>a|</div>b</div>", "dit" => "<div><div>|</div>b</div>";
    tag_same_name_nested_around: "<div><div>a|</div>b</div>", "dat" => "<div>|b</div>";
    tag_none_does_nothing: "pla|in", "dit" => "pla|in";
    tag_multiline: "<ul>\n  <li>o|ne</li>\n</ul>", "dit" => "<ul>\n  <li>|</li>\n</ul>";
    tag_unclosed_open_is_ignored: "<p><i>a|b</p>", "dit" => "<p>|</p>";
    tag_case_insensitive: "<B>a|b</b>", "dit" => "<B>|</b>";

    // sentence objects
    sentence_inner: "Hello world. Se|cond one. Third.", "dis" => "Hello world. | Third.";
    sentence_around: "Hello world. Se|cond one. Third.", "das" => "Hello world. |Third.";
    sentence_around_last_takes_the_space_before: "Hello world. Thi|rd.", "das" => "Hello world|.";
    sentence_around_count: "A one. B |two. C three. D four.", "d2as" => "A one. |D four.";
    sentence_change: "Hi there. Se|cond.", "cisX<Esc>" => "Hi there. |X";
    sentence_question_and_bang: "Why? Be|cause! Yes.", "das" => "Why? |Yes.";
    sentence_spans_lines: "One two\nthree. Fo|ur five.", "dis" => "One two\nthree.| ";
    sentence_on_white_space: "A.| B.", "dis" => "A.|B.";
    sentence_closing_quote: "He said \"go.\" Th|en left.", "das" => "He said \"go.|\"";
    sentence_stops_at_the_paragraph: "One.\n\nTw|o. Three.", "das" => "One.\n\n|Three.";
    sentence_first_in_text: "Fi|rst. Second.", "das" => "|Second.";
    sentence_visual: "A. B|b. C.", "visd" => "A. | C.";

    // an operator followed by a search
    op_search_forward: "|one two three four", "d/three<CR>" => "|three four";
    op_search_count: "|one two three four", "2d/o<CR>" => "|our";
    op_search_backward: "one two th|ree", "d?two<CR>" => "one |ree";
    op_search_change: "|foo bar baz", "c/baz<CR>X<Esc>" => "|Xbaz";
    op_search_yank: "|foo bar baz", "y/bar<CR>P" => "foo| foo bar baz";
    op_search_dot_repeats: "|a x b x c x d", "d/x<CR>." => "|x c x d";
    op_search_not_found: "|abc", "d/zzz<CR>" => "|abc";
    op_search_escape_cancels: "|abc", "d/b<Esc>x" => "|bc";
    op_search_over_lines_is_linewise_at_column_zero: "|a\nb\nc", "d/c<CR>" => "|c";
    op_search_sets_the_pattern_for_n: "|a x b x c x d", "d/x<CR>nx" => "x b | c x d";
    op_search_reuses_the_last_pattern: "|a x b x c", "/x<CR>0d/<CR>" => "|x b x c";
}

#[test]
fn op_search_reports_a_missing_pattern() {
    let mut e = ed("abc");
    e.feed_keys("d/zzz<CR>");
    assert!(e.message().is_some_and(|m| m.error && m.text.starts_with("E486")));
    assert_eq!(e.text().to_string(), "abc");
    assert!(!e.doc().is_modified(), "a failed search must not leave an undo step");
}

#[test]
fn op_search_is_one_undo_step() {
    let mut e = ed("one two three");
    e.feed_keys("d/three<CR>u");
    assert_eq!(e.text().to_string(), "one two three");
}

#[test]
fn op_search_in_a_macro() {
    let mut e = ed("a x b x c x d");
    e.feed_keys("qad/x<CR>q@a");
    assert_eq!(e.text().to_string(), "x c x d");
}

// ----- clipboard -----

use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Default)]
struct Fake {
    text: Rc<RefCell<Option<String>>>,
}

impl Clipboard for Fake {
    fn get(&self) -> Option<String> {
        self.text.borrow().clone()
    }
    fn set(&self, text: &str) {
        *self.text.borrow_mut() = Some(text.to_string());
    }
}

fn with_clip(init: &str) -> (Editor, Fake) {
    let mut e = ed(init);
    let f = Fake::default();
    e.set_clipboard(Box::new(f.clone()));
    (e, f)
}

#[test]
fn plus_register_yank_reaches_the_clipboard() {
    let (mut e, f) = with_clip("|hello world");
    e.feed_keys("\"+yw");
    assert_eq!(f.get().as_deref(), Some("hello "));
}

#[test]
fn star_register_is_the_same_clipboard() {
    let (mut e, f) = with_clip("|hello world");
    e.feed_keys("\"*yw");
    assert_eq!(f.get().as_deref(), Some("hello "));
    e.feed_keys("$\"+p");
    assert_eq!(e.text().to_string(), "hello worldhello ");
}

#[test]
fn linewise_yank_ends_with_a_newline_on_the_clipboard() {
    let (mut e, f) = with_clip("|one\ntwo");
    e.feed_keys("\"+yy");
    assert_eq!(f.get().as_deref(), Some("one\n"));
}

#[test]
fn plus_register_delete_reaches_the_clipboard() {
    let (mut e, f) = with_clip("|one\ntwo");
    e.feed_keys("\"+dd");
    assert_eq!(f.get().as_deref(), Some("one\n"));
    assert_eq!(e.text().to_string(), "two");
}

#[test]
fn plus_register_change_reaches_the_clipboard() {
    let (mut e, f) = with_clip("|abc def");
    e.feed_keys("\"+cwX<Esc>");
    assert_eq!(f.get().as_deref(), Some("abc"));
}

#[test]
fn plain_yank_leaves_the_clipboard_alone() {
    let (mut e, f) = with_clip("|hello world");
    f.set("outside");
    e.feed_keys("yw");
    assert_eq!(f.get().as_deref(), Some("outside"));
}

#[test]
fn text_from_outside_pastes_as_characters() {
    let (mut e, f) = with_clip("|ab");
    f.set("XY");
    e.feed_keys("\"+p");
    assert_eq!(e.text().to_string(), "aXYb");
}

#[test]
fn text_from_outside_ending_in_a_newline_pastes_as_lines() {
    let (mut e, f) = with_clip("|ab\ncd");
    f.set("new\n");
    e.feed_keys("\"+p");
    assert_eq!(e.text().to_string(), "ab\nnew\ncd");
}

#[test]
fn windows_line_endings_on_the_clipboard_become_newlines() {
    let (mut e, f) = with_clip("|ab");
    f.set("x\r\ny\r\n");
    e.feed_keys("\"+p");
    assert_eq!(e.text().to_string(), "ab\nx\ny");
}

#[test]
fn a_block_yank_still_pastes_as_a_block() {
    let (mut e, _f) = with_clip("|ab\ncd\nef");
    e.feed_keys("<C-v>j\"+y$\"+p");
    assert_eq!(e.text().to_string(), "aba\ncdc\nef");
}

#[test]
fn clipboard_option_makes_unnamed_use_the_clipboard() {
    let (mut e, f) = with_clip("|one two");
    e.feed_keys(":set clipboard=unnamedplus<CR>yw");
    assert_eq!(f.get().as_deref(), Some("one "));
    f.set("OUT");
    e.feed_keys("$p");
    assert_eq!(e.text().to_string(), "one twoOUT");
}

#[test]
fn clipboard_option_still_fills_the_numbered_registers() {
    let (mut e, f) = with_clip("|one\ntwo");
    e.feed_keys(":set clipboard=unnamed<CR>dd");
    assert_eq!(f.get().as_deref(), Some("one\n"));
    f.set("OUT");
    e.feed_keys("\"1P");
    assert_eq!(e.text().to_string(), "one\ntwo");
}

#[test]
fn clipboard_option_can_be_turned_off() {
    let (mut e, f) = with_clip("|one two");
    e.feed_keys(":set clipboard=unnamed<CR>:set clipboard=<CR>");
    f.set("OUT");
    e.feed_keys("yw$p");
    assert_eq!(f.get().as_deref(), Some("OUT"));
    assert_eq!(e.text().to_string(), "one twoone ");
}

#[test]
fn visual_p_with_the_option_on_replaces_with_the_clipboard() {
    let (mut e, f) = with_clip("|one two");
    e.feed_keys(":set clipboard=unnamed<CR>");
    f.set("XX");
    e.feed_keys("viwp");
    assert_eq!(e.text().to_string(), "XX two");
    assert_eq!(f.get().as_deref(), Some("one"), "p puts what it replaced on the clipboard");
}

#[test]
fn visual_capital_p_leaves_the_clipboard_alone() {
    let (mut e, f) = with_clip("|one two");
    e.feed_keys(":set clipboard=unnamed<CR>");
    f.set("XX");
    e.feed_keys("viwP");
    assert_eq!(e.text().to_string(), "XX two");
    assert_eq!(f.get().as_deref(), Some("XX"));
}

#[test]
fn an_unreadable_clipboard_falls_back_to_the_register() {
    struct Dead;
    impl Clipboard for Dead {
        fn get(&self) -> Option<String> {
            None
        }
        fn set(&self, _: &str) {}
    }
    let mut e = ed("|ab");
    e.set_clipboard(Box::new(Dead));
    e.feed_keys("\"+yl\"+p");
    assert_eq!(e.text().to_string(), "aab");
}

#[test]
fn plus_register_without_a_clipboard_is_an_ordinary_register() {
    let mut e = ed("|ab");
    e.feed_keys("\"+yl\"+p");
    assert_eq!(e.text().to_string(), "aab");
}

#[test]
fn insert_ctrl_r_plus_inserts_the_clipboard() {
    let (mut e, f) = with_clip("|ab");
    f.set("zz");
    e.feed_keys("i<C-r>+<Esc>");
    assert_eq!(e.text().to_string(), "zzab");
}

#[test]
fn pasting_in_insert_mode_does_not_autoindent() {
    let mut e = ed("    |");
    e.feed_keys("A");
    e.paste_text("if x {\n    y\n}\n");
    e.feed_keys("<Esc>");
    assert_eq!(e.text().to_string(), "    if x {\n    y\n}\n");
}

#[test]
fn pasting_in_insert_mode_is_one_undo_step() {
    let mut e = ed("|ab");
    e.feed_keys("A");
    e.paste_text("1\n2\n3");
    e.feed_keys("<Esc>u");
    assert_eq!(e.text().to_string(), "ab");
}

#[test]
fn pasting_in_normal_mode_puts_the_text_after_the_cursor() {
    let mut e = ed("|ab");
    e.paste_text("XY");
    assert_eq!(e.text().to_string(), "aXYb");
    e.feed_keys("u");
    assert_eq!(e.text().to_string(), "ab");
}

#[test]
fn pasting_lines_in_normal_mode_puts_them_below() {
    let mut e = ed("|a\nb");
    e.paste_text("x\ny\n");
    assert_eq!(e.text().to_string(), "a\nx\ny\nb");
}

#[test]
fn pasting_on_the_command_line_takes_the_first_line() {
    let mut e = ed("|ab");
    e.feed_keys(":");
    e.paste_text("set nu\nignored");
    assert_eq!(e.cmdline, "set nu");
}

#[test]
fn pasting_with_several_cursors_goes_to_each() {
    let mut e = ed("|foo foo foo");
    e.feed_keys("<C-n><C-n>");
    assert_eq!(e.cursor_count(), 3);
    e.feed_keys("i");
    e.paste_text("-");
    e.feed_keys("<Esc>");
    assert_eq!(e.text().to_string(), "-foo -foo -foo");
}

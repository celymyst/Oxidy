//! Settings that come from the config: options per language, key maps, leader entries, and
//! formatting before a write.

use oxidy_core::*;
use std::path::PathBuf;

fn dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("oxidy-cfgcore-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn editor_on(d: &PathBuf, files: &[(&str, &str)]) -> Editor {
    for (n, t) in files {
        std::fs::write(d.join(n), t).unwrap();
    }
    let mut e = Editor::new();
    e.set_project_root(d.clone());
    e.set_area(24, 100);
    e.open(d.join(files[0].0)).unwrap();
    e
}

fn scratch(text: &str) -> Editor {
    let mut e = Editor::new();
    e.set_area(24, 100);
    e.feed_keys(&format!("i{text}<Esc>"));
    e
}

fn text(e: &Editor) -> String {
    e.text().to_string()
}

fn langs(entries: &[(&str, LocalOpts)]) -> LangOpts {
    entries.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

// ----- options per language -----

#[test]
fn a_language_changes_how_tab_indents() {
    let d = dir("lang");
    let mut e = editor_on(&d, &[("Makefile", "all:\n"), ("a.rs", "fn x() {}\n")]);
    e.set_lang_opts(langs(&[(
        "makefile",
        LocalOpts { expand_tab: Some(false), tab_width: Some(8), shift_width: Some(8), ..Default::default() },
    )]));
    e.feed_keys("A<Tab><Esc>");
    assert_eq!(text(&e), "all:\t", "a real tab in a Makefile");

    e.open(d.join("a.rs")).unwrap();
    e.feed_keys("A<Tab><Esc>");
    assert!(text(&e).starts_with("fn x() {}  ") || text(&e).starts_with("fn x() {}    "), "{:?}", text(&e));
    assert!(!text(&e).contains('\t'), "spaces in a Rust file");
}

#[test]
fn the_tab_width_of_a_language_reaches_the_screen_math() {
    let d = dir("width");
    let mut e = editor_on(&d, &[("a.go", "x\n"), ("b.rs", "x\n")]);
    e.set_lang_opts(langs(&[("go", LocalOpts { tab_width: Some(8), ..Default::default() })]));
    assert_eq!(e.tab_width(), 8);
    let rs = e.buffers().iter().position(|b| b.name == "a.go").unwrap();
    assert_eq!(e.tab_width_of(rs), 8);
    e.open(d.join("b.rs")).unwrap();
    assert_eq!(e.tab_width(), 4, "another language keeps the global width");
}

#[test]
fn set_on_a_buffer_wins_over_the_language() {
    let d = dir("setwins");
    let mut e = editor_on(&d, &[("a.py", "x\n")]);
    e.set_lang_opts(langs(&[("py", LocalOpts { tab_width: Some(8), expand_tab: Some(false), ..Default::default() })]));
    assert_eq!((e.tab_width(), e.expand_tab()), (8, false));
    e.feed_keys(":set ts=3 et<CR>");
    assert_eq!((e.tab_width(), e.expand_tab()), (3, true));
    e.feed_keys("A<Tab><Esc>");
    assert_eq!(text(&e), "x  ", "tab goes to the next stop of width 3, with spaces");
}

#[test]
fn forgetting_local_options_lets_the_new_global_value_through() {
    let d = dir("forget");
    let mut e = editor_on(&d, &[("a.py", "x\n")]);
    e.feed_keys(":set ts=3<CR>");
    e.opts.tab_width = 6;
    assert_eq!(e.tab_width(), 3);
    e.forget_local(|l| l.tab_width = None);
    assert_eq!(e.tab_width(), 6);
}

// ----- key maps -----

fn with_maps(e: &mut Editor, maps: &[(MapMode, &str, &str)]) {
    let mut b = Bindings::default();
    for (m, l, r) in maps {
        b.add_map(*m, l, r).unwrap();
    }
    e.set_bindings(&b);
}

#[test]
fn jk_leaves_insert_mode_and_leaves_no_trace() {
    let mut e = scratch("");
    with_maps(&mut e, &[(MapMode::Insert, "jk", "<Esc>")]);
    e.feed_keys("ahello<Esc>");
    e.feed_keys("Aworld jk");
    assert_eq!(text(&e), "helloworld ");
    assert_eq!(e.mode, Mode::Normal);
}

#[test]
fn a_prefix_that_turns_out_to_be_text_stays_text() {
    let mut e = scratch("");
    with_maps(&mut e, &[(MapMode::Insert, "jk", "<Esc>")]);
    e.feed_keys("ijaj<Esc>");
    assert_eq!(text(&e), "jaj");
}

#[test]
fn a_mapped_escape_can_be_repeated_with_dot() {
    let mut e = scratch("");
    with_maps(&mut e, &[(MapMode::Insert, "jk", "<Esc>")]);
    e.feed_keys("Aabcjk");
    assert_eq!(text(&e), "abc");
    e.feed_keys(".");
    assert_eq!(text(&e), "abcabc", "dot repeats the typed text without the map keys");
}

#[test]
fn normal_maps_run_their_keys_and_wait_for_a_second_key() {
    let mut e = scratch("one two\n");
    with_maps(&mut e, &[(MapMode::Normal, "gz", "Ax<Esc>"), (MapMode::Normal, "Q", "dd")]);
    e.feed_keys("gg");
    e.feed_keys("g");
    assert_eq!(text(&e), "one two\n", "the g is held, nothing ran");
    e.feed_keys("z");
    assert_eq!(text(&e), "one twox\n");
    e.feed_keys("Q");
    assert_eq!(text(&e), "");
}

#[test]
fn a_held_key_that_is_not_a_map_goes_on_as_typed() {
    let mut e = scratch("one\ntwo\nthree\n");
    with_maps(&mut e, &[(MapMode::Normal, "gz", "Ax<Esc>")]);
    e.feed_keys("gg");
    e.feed_keys("gj");
    assert_eq!(e.cursor_pos().line, 1, "gj is vim's own: g went through and j followed");
    e.feed_keys("gUU");
    assert_eq!(text(&e), "one\nTWO\nthree\n");
}

#[test]
fn maps_do_not_trigger_each_other() {
    let mut e = scratch("a b\n");
    with_maps(&mut e, &[(MapMode::Normal, "x", "l"), (MapMode::Normal, "l", "x")]);
    e.feed_keys("gg0");
    e.feed_keys("x");
    assert_eq!(e.cursor_pos().col, 1, "x ran l, and that l was not turned into x");
    assert_eq!(text(&e), "a b\n");
}

#[test]
fn a_map_in_a_macro_runs_once_per_replay() {
    let mut e = scratch("a\n");
    with_maps(&mut e, &[(MapMode::Normal, "Z", "Ax<Esc>")]);
    e.feed_keys("gg");
    e.feed_keys("qqZq");
    assert_eq!(text(&e), "ax\n");
    e.feed_keys("@q");
    assert_eq!(text(&e), "axx\n", "recording kept the typed key, not the keys the map ran");
}

#[test]
fn visual_maps_apply_in_visual_mode_only() {
    let mut e = scratch("hello\n");
    with_maps(&mut e, &[(MapMode::Visual, "Q", "d")]);
    e.feed_keys("ggQ");
    assert_eq!(text(&e), "hello\n", "Q in Normal mode is vim's own");
    e.feed_keys("vlQ");
    assert_eq!(text(&e), "llo\n");
}

#[test]
fn replacing_the_bindings_drops_the_old_maps() {
    let mut e = scratch("");
    with_maps(&mut e, &[(MapMode::Insert, "jk", "<Esc>")]);
    e.set_bindings(&Bindings::default());
    e.feed_keys("ijk");
    assert_eq!(text(&e), "jk");
    assert_eq!(e.mode, Mode::Insert);
}

// ----- leader -----

#[test]
fn a_leader_entry_runs_its_command_and_shows_in_the_menu() {
    let mut e = scratch("x\n");
    let mut b = Bindings::default();
    b.add_group(&['x'], "extra").unwrap();
    b.add_leader(&['x', 'q'], "quit it", ":q!").unwrap();
    b.add_leader(&['x', 'k'], "append", "Ak<Esc>").unwrap();
    e.set_bindings(&b);
    e.feed_keys("<Esc>gg");
    e.feed_keys(" x");
    let wk = e.which_key().unwrap();
    assert_eq!(wk.title, "SPC x");
    assert_eq!(wk.subtitle, "extra");
    assert!(wk.items.iter().any(|i| i.key == "q" && i.desc == "quit it"));
    e.feed_keys("k");
    assert_eq!(text(&e), "xk\n");
    assert!(e.which_key().is_none());
}

#[test]
fn the_standard_entries_stay_unless_replaced() {
    let mut e = scratch("x\n");
    let mut b = Bindings::default();
    b.add_leader(&['f', 's'], "save quietly", ":w").unwrap();
    e.set_bindings(&b);
    e.feed_keys("<Esc> f");
    let wk = e.which_key().unwrap();
    assert!(wk.items.iter().any(|i| i.key == "s" && i.desc == "save quietly"));
    assert!(wk.items.iter().any(|i| i.key == "n" && i.desc == "new file"), "the rest of the group is untouched");
}

// ----- formatting before a write -----

#[test]
fn a_write_waits_for_the_host_when_the_language_formats_on_save() {
    let d = dir("fmt");
    let mut e = editor_on(&d, &[("a.rs", "fn x(){}\n")]);
    e.set_lang_opts(langs(&[("rs", LocalOpts { format_on_save: Some(true), ..Default::default() })]));
    e.set_assist(true);
    e.take_effects();
    e.feed_keys("Ax<Esc>:w<CR>");
    assert!(e.format_waiting());
    assert!(e.take_effects().iter().any(|f| matches!(f, Effect::Ex(l) if l == "formatsave")));
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), "fn x(){}\n", "nothing written yet");

    // the host formats, then says it is done
    e.feed_keys("Ay<Esc>");
    e.finish_format_save();
    assert!(!e.format_waiting());
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), "fn x(){}xy\n");
    assert!(e.take_effects().iter().any(|f| matches!(f, Effect::Saved(_))));
}

#[test]
fn the_write_goes_to_the_buffer_that_asked_even_if_the_window_moved_on() {
    let d = dir("fmtmove");
    let mut e = editor_on(&d, &[("a.rs", "one\n"), ("b.rs", "two\n")]);
    e.set_lang_opts(langs(&[("rs", LocalOpts { format_on_save: Some(true), ..Default::default() })]));
    e.set_assist(true);
    e.feed_keys("Ax<Esc>:w<CR>");
    e.open(d.join("b.rs")).unwrap();
    e.finish_format_save();
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), "onex\n");
    assert_eq!(std::fs::read_to_string(d.join("b.rs")).unwrap(), "two\n");
}

#[test]
fn without_a_server_or_the_setting_the_write_is_immediate() {
    let d = dir("fmtnone");
    let mut e = editor_on(&d, &[("a.rs", "x\n")]);
    e.set_lang_opts(langs(&[("rs", LocalOpts { format_on_save: Some(true), ..Default::default() })]));
    e.feed_keys("Ay<Esc>:w<CR>");
    assert!(!e.format_waiting(), "no server serves the file");
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), "xy\n");

    e.set_lang_opts(LangOpts::new());
    e.set_assist(true);
    e.feed_keys("Az<Esc>:w<CR>");
    assert!(!e.format_waiting(), "the language does not ask for it");
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), "xyz\n");
}

#[test]
fn finishing_a_format_that_nobody_waits_for_does_nothing() {
    let mut e = scratch("x\n");
    e.finish_format_save();
    assert!(!e.format_waiting());
}

#[test]
fn a_buffer_closed_while_the_host_formats_is_not_replaced_by_another_one() {
    let d = dir("fmtclosed");
    let mut e = editor_on(&d, &[("a.rs", "one\n"), ("b.rs", "two\n")]);
    e.set_lang_opts(langs(&[("rs", LocalOpts { format_on_save: Some(true), ..Default::default() })]));
    e.set_assist(true);
    e.feed_keys("Ax<Esc>:w<CR>");
    assert_eq!(e.format_waiting_doc(), Some(0));
    // the waiting buffer is closed, so b.rs takes its place in the list; b.rs has unsaved text
    e.feed_keys(":bd!<CR>");
    e.open(d.join("b.rs")).unwrap();
    e.feed_keys("Ay<Esc>");
    e.finish_format_save();
    assert_eq!(std::fs::read_to_string(d.join("b.rs")).unwrap(), "two\n", "the other buffer was not saved");
    assert_eq!(std::fs::read_to_string(d.join("a.rs")).unwrap(), "one\n");
}

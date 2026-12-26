use oxidy_core::*;
use std::path::PathBuf;

struct Project {
    root: PathBuf,
}

impl Project {
    fn new(name: &str) -> Project {
        let root = std::env::temp_dir().join(format!("oxidy-ide-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n").unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn a() {}\npub fn b() {}\n").unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();
        Project { root }
    }

    fn editor(&self) -> Editor {
        let mut e = Editor::new();
        e.set_project_root(self.root.clone());
        e.set_area(30, 100);
        e
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn text(e: &Editor) -> String {
    e.text().to_string()
}

// ----- output buffers -----

#[test]
fn output_opens_below_and_enter_jumps_above() {
    let p = Project::new("jump");
    let mut e = p.editor();
    e.open(p.root.join("src/lib.rs")).unwrap();
    e.show_output("*compile*", OutKind::Locations, Some("compile"), "   Compiling x\nerror: oops\n  --> src/main.rs:2:9\n");
    assert_eq!(e.geometry().panes.len(), 2);
    assert_eq!(e.doc().name(), "*compile*");
    // the output window is the lower one
    let panes = &e.geometry().panes;
    let active = panes.iter().find(|p| p.active).unwrap();
    let other = panes.iter().find(|p| !p.active).unwrap();
    assert!(active.rect.y > other.rect.y);

    e.feed_keys("jj<CR>");
    assert_eq!(e.doc().name(), "main.rs");
    let pos = e.cursor_pos();
    assert_eq!((pos.line, pos.col), (1, 8));
    // the output stays in the other window
    assert_eq!(e.geometry().panes.len(), 2);
}

#[test]
fn enter_on_a_line_without_location_reports_it() {
    let p = Project::new("noloc");
    let mut e = p.editor();
    e.open(p.root.join("src/lib.rs")).unwrap();
    e.show_output("*compile*", OutKind::Locations, None, "   Compiling x\n");
    e.feed_keys("<CR>");
    assert!(e.echo().error);
    assert_eq!(e.doc().name(), "*compile*");
}

#[test]
fn output_buffers_are_read_only() {
    let p = Project::new("ro");
    let mut e = p.editor();
    e.open(p.root.join("src/lib.rs")).unwrap();
    e.show_output("*grep*", OutKind::Locations, None, "a\nb\nc\n");
    e.feed_keys("dd");
    assert_eq!(text(&e), "a\nb\nc");
    assert!(e.echo().error);
    e.feed_keys("ix<Esc>");
    assert_eq!(text(&e), "a\nb\nc");
    assert_eq!(e.mode(), Mode::Normal);
    e.feed_keys(":w<CR>");
    assert!(e.echo().error);
}

#[test]
fn append_follows_the_end_only_when_the_cursor_is_there() {
    let p = Project::new("append");
    let mut e = p.editor();
    e.open(p.root.join("src/lib.rs")).unwrap();
    e.show_output("*compile*", OutKind::Locations, None, "one\n");
    e.append_output("*compile*", "two\nthree\n");
    assert_eq!(text(&e), "one\ntwo\nthree");
    assert_eq!(e.cursor_pos().line, 2);
    e.feed_keys("gg");
    e.append_output("*compile*", "four\n");
    assert_eq!(text(&e), "one\ntwo\nthree\nfour");
    assert_eq!(e.cursor_pos().line, 0);
}

#[test]
fn r_asks_to_run_the_command_again() {
    let p = Project::new("rerun");
    let mut e = p.editor();
    e.open(p.root.join("src/lib.rs")).unwrap();
    e.show_output("*compile*", OutKind::Locations, Some("compile"), "x\n");
    let _ = e.take_effects();
    e.feed_keys("r");
    let fx = e.take_effects();
    assert!(fx.iter().any(|f| matches!(f, Effect::Ex(l) if l == "compile")), "{fx:?}");
}

#[test]
fn q_closes_the_output_window() {
    let p = Project::new("q");
    let mut e = p.editor();
    e.open(p.root.join("src/lib.rs")).unwrap();
    e.show_output("*compile*", OutKind::Plain, None, "x\n");
    assert_eq!(e.geometry().panes.len(), 2);
    e.feed_keys("q");
    assert_eq!(e.geometry().panes.len(), 1);
    assert_eq!(e.doc().name(), "lib.rs");
}

#[test]
fn git_status_enter_opens_the_file() {
    let p = Project::new("gst");
    let mut e = p.editor();
    e.open(p.root.join("src/lib.rs")).unwrap();
    e.show_output("*git status*", OutKind::GitStatus, Some("gstatus"), "## main\n M src/main.rs\n?? notes.txt\n");
    e.feed_keys("j<CR>");
    assert_eq!(e.doc().name(), "main.rs");
}

#[test]
fn branch_enter_asks_the_host_to_switch() {
    let p = Project::new("br");
    let mut e = p.editor();
    e.open(p.root.join("src/lib.rs")).unwrap();
    e.show_output("*git branch*", OutKind::Branches, None, "* main\n  feature/x\n");
    let _ = e.take_effects();
    e.feed_keys("j<CR>");
    let fx = e.take_effects();
    assert!(fx.iter().any(|f| matches!(f, Effect::Ex(l) if l == "gbranch feature/x")), "{fx:?}");
}

// ----- undo tree -----

#[test]
fn undo_tree_lists_states_and_enter_goes_to_one() {
    let p = Project::new("undo");
    let mut e = p.editor();
    e.open(p.root.join("src/lib.rs")).unwrap();
    e.feed_keys("ggAone<Esc>");
    e.feed_keys("Atwo<Esc>");
    e.feed_keys("u");
    e.feed_keys("Athree<Esc>");
    // history: 0 -> 1(one) -> 2(two); back to 1, then 3(three)
    e.show_undo_tree();
    let tree = text(&e);
    assert_eq!(tree.lines().count(), 4, "{tree}");
    assert!(tree.contains("●"), "{tree}");
    // jump to state 2, the branch that was left
    let line = tree.lines().position(|l| l.trim_start_matches(|c| c == ' ' || c == '●' || c == '○').trim_start().starts_with("2 ")).expect(&tree);
    e.feed_keys("gg");
    e.feed_keys(&format!("{}j<CR>", line));
    assert!(e.echo().text.contains("undo state 2"), "{:?}", e.echo());
    e.feed_keys("q");
    assert!(text(&e).starts_with("pub fn a() {}onetwo"), "{}", text(&e));
}

// ----- directory buffer -----

#[test]
fn oil_lists_directories_first() {
    let p = Project::new("oil-list");
    let mut e = p.editor();
    e.feed_keys(":oil<CR>");
    assert_eq!(text(&e), "src/\nCargo.toml");
}

#[test]
fn oil_rename_create_and_delete() {
    let p = Project::new("oil-edit");
    let mut e = p.editor();
    e.feed_keys(":oil src<CR>");
    assert_eq!(text(&e), "lib.rs\nmain.rs");
    // rename lib.rs
    e.feed_keys("ggcwcore<Esc>:w<CR>");
    assert!(p.root.join("src/core.rs").exists() || p.root.join("src/core").exists(), "{}", e.echo().text);
    assert!(!p.root.join("src/lib.rs").exists());
    assert!(e.echo().text.contains("1 renamed"), "{}", e.echo().text);
    // create a file and a directory
    e.feed_keys("Gonotes.md<CR>sub/<Esc>:w<CR>");
    assert!(p.root.join("src/notes.md").is_file());
    assert!(p.root.join("src/sub").is_dir());
    // delete needs !
    let before = text(&e);
    let line = before.lines().position(|l| l == "notes.md").unwrap();
    e.feed_keys(&format!("gg{}jdd:w<CR>", line));
    assert!(e.echo().error, "{}", e.echo().text);
    assert!(p.root.join("src/notes.md").exists());
    e.feed_keys(":w!<CR>");
    assert!(!p.root.join("src/notes.md").exists());
}

#[test]
fn oil_enter_opens_files_and_dash_goes_up() {
    let p = Project::new("oil-nav");
    let mut e = p.editor();
    e.feed_keys(":oil<CR>");
    e.feed_keys("<CR>");
    assert_eq!(text(&e), "lib.rs\nmain.rs");
    e.feed_keys("-");
    assert_eq!(text(&e), "src/\nCargo.toml");
    // the cursor sits on the folder we came from
    assert_eq!(e.cursor_pos().line, 0);
    e.feed_keys("j<CR>");
    assert_eq!(e.doc().name(), "Cargo.toml");
}

// ----- diagnostics -----

fn diag(line: usize, col: usize, sev: Severity, msg: &str) -> Diagnostic {
    Diagnostic { line, col, severity: sev, message: msg.to_string() }
}

#[test]
fn diagnostics_count_and_walk() {
    let p = Project::new("diag");
    let mut e = p.editor();
    let main = p.root.join("src/main.rs");
    e.open(&main).unwrap();
    let path = e.doc().path.clone().unwrap();
    e.set_diagnostics(path.clone(), vec![
        diag(2, 4, Severity::Warning, "unused thing"),
        diag(1, 8, Severity::Error, "mismatched types\nexpected u8"),
    ]);
    assert_eq!(e.diagnostic_counts(), (1, 1));
    assert_eq!(e.line_severity(0, 1), Some(Severity::Error));
    assert_eq!(e.line_severity(0, 0), None);

    e.feed_keys("gg");
    e.feed_keys("]d");
    assert_eq!((e.cursor_pos().line, e.cursor_pos().col), (1, 8));
    assert!(e.echo().text.starts_with("error: mismatched types"), "{}", e.echo().text);
    e.feed_keys("]d");
    assert_eq!(e.cursor_pos().line, 2);
    // wraps
    e.feed_keys("]d");
    assert_eq!(e.cursor_pos().line, 1);
    e.feed_keys("[d");
    assert_eq!(e.cursor_pos().line, 2);
}

#[test]
fn echo_shows_the_problem_under_the_cursor() {
    let p = Project::new("diag-echo");
    let mut e = p.editor();
    e.open(p.root.join("src/main.rs")).unwrap();
    let path = e.doc().path.clone().unwrap();
    e.set_diagnostics(path, vec![diag(1, 4, Severity::Warning, "unused variable")]);
    e.feed_keys("gg");
    assert_eq!(e.echo().text, "");
    e.feed_keys("j");
    assert_eq!(e.echo().text, "warning: unused variable");
    assert!(!e.echo().error);
}

#[test]
fn diag_list_jumps_to_the_place() {
    let p = Project::new("diag-list");
    let mut e = p.editor();
    e.open(p.root.join("src/main.rs")).unwrap();
    let path = e.doc().path.clone().unwrap();
    e.set_diagnostics(path, vec![diag(2, 4, Severity::Warning, "later"), diag(1, 8, Severity::Error, "first")]);
    e.feed_keys(":diag<CR>");
    assert_eq!(text(&e), "src/main.rs:2:9: error: first\nsrc/main.rs:3:5: warning: later");
    e.feed_keys("j<CR>");
    assert_eq!(e.doc().name(), "main.rs");
    assert_eq!(e.cursor_pos().line, 2);
}

#[test]
fn clearing_diagnostics_clears_the_counts() {
    let p = Project::new("diag-clear");
    let mut e = p.editor();
    e.open(p.root.join("src/main.rs")).unwrap();
    let path = e.doc().path.clone().unwrap();
    e.set_diagnostics(path.clone(), vec![diag(0, 0, Severity::Error, "x")]);
    assert_eq!(e.diagnostic_counts(), (1, 0));
    e.set_diagnostics(path, vec![]);
    assert_eq!(e.diagnostic_counts(), (0, 0));
}

#[test]
fn a_second_view_reuses_the_panel_window() {
    let p = Project::new("panel");
    let mut e = p.editor();
    e.open(p.root.join("src/lib.rs")).unwrap();
    e.show_output("*compile*", OutKind::Locations, None, "x\n");
    assert_eq!(e.geometry().panes.len(), 2);
    // back to the code window, then another view
    e.feed_keys("<C-w>k");
    assert_eq!(e.doc().name(), "lib.rs");
    e.show_output("*git status*", OutKind::GitStatus, None, "## main\n");
    assert_eq!(e.geometry().panes.len(), 2);
    assert_eq!(e.doc().name(), "*git status*");
    // q closes the panel and leaves the code window alone
    e.feed_keys("q");
    assert_eq!(e.geometry().panes.len(), 1);
    assert_eq!(e.doc().name(), "lib.rs");
}

#[test]
fn oil_never_renames_over_a_file_that_appeared_after_the_listing() {
    let p = Project::new("oil-clobber");
    let mut e = p.editor();
    e.feed_keys(":oil src<CR>");
    std::fs::write(p.root.join("src/late.txt"), "do not lose me\n").unwrap();
    e.feed_keys(":%s/lib.rs/late.txt/<CR>:w<CR>");
    assert_eq!(std::fs::read_to_string(p.root.join("src/late.txt")).unwrap(), "do not lose me\n");
    assert!(p.root.join("src/lib.rs").exists());
    let m = e.message().unwrap();
    assert!(m.error && m.text.contains("exists already"), "{:?}", m.text);
}

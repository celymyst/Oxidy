//! Work must survive what happens around the editor: files changed by other programs,
//! a discarded buffer, a killed session.

use oxidy_core::fileio::Disk;
use oxidy_core::*;
use std::fs;
use std::path::PathBuf;

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!("oxidy-safety-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("state")).unwrap();
        Sandbox { root }
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let p = self.root.join(name);
        fs::write(&p, text).unwrap();
        p
    }

    fn editor(&self) -> Editor {
        let mut e = Editor::new();
        e.set_project_root(self.root.clone());
        e.set_area(30, 100);
        e
    }

    fn journaled(&self) -> Editor {
        let mut e = self.editor();
        e.enable_journal(&self.root.join("state")).unwrap();
        e
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn message(e: &Editor) -> String {
    e.message().map(|m| m.text.clone()).unwrap_or_default()
}

fn text(e: &Editor) -> String {
    e.text().to_string()
}

#[test]
fn a_buffer_without_edits_follows_its_file() {
    let s = Sandbox::new("follow");
    let f = s.file("a.txt", "one\ntwo\n");
    let mut e = s.editor();
    e.open(&f).unwrap();
    fs::write(&f, "one\ntwo\nthree\n").unwrap();
    let changes = e.check_disk_now();
    assert_eq!(changes.reloaded.len(), 1);
    assert_eq!(text(&e), "one\ntwo\nthree");
    assert!(!e.doc().is_modified());
    assert!(message(&e).contains("reloaded"));
    // and the reload can be undone
    e.feed_keys("u");
    assert_eq!(text(&e), "one\ntwo");
}

#[test]
fn a_buffer_with_edits_is_not_reloaded_and_its_write_is_refused() {
    let s = Sandbox::new("conflict");
    let f = s.file("a.txt", "one\n");
    let mut e = s.editor();
    e.open(&f).unwrap();
    e.feed_keys("Amine<Esc>");
    fs::write(&f, "theirs\n").unwrap();

    let changes = e.check_disk_now();
    assert!(changes.reloaded.is_empty());
    assert!(e.message().unwrap().error);
    assert!(message(&e).contains("changed on disk"));
    assert_eq!(text(&e), "onemine");

    e.feed_keys(":w<CR>");
    assert!(e.message().unwrap().error, "{}", message(&e));
    assert!(message(&e).contains("changed on disk"));
    assert_eq!(fs::read_to_string(&f).unwrap(), "theirs\n");
    assert!(e.doc().is_modified());

    e.feed_keys(":w!<CR>");
    assert_eq!(fs::read_to_string(&f).unwrap(), "onemine\n");
    assert!(!e.doc().is_modified());
}

#[test]
fn the_conflict_is_reported_once_not_every_second() {
    let s = Sandbox::new("once");
    let f = s.file("a.txt", "one\n");
    let mut e = s.editor();
    e.open(&f).unwrap();
    e.feed_keys("Ax<Esc>");
    fs::write(&f, "theirs\n").unwrap();
    assert!(e.check_disk_now().notified);
    assert!(!e.check_disk_now().notified);
}

#[test]
fn a_deleted_file_keeps_its_buffer_and_can_be_written_again() {
    let s = Sandbox::new("deleted");
    let f = s.file("a.txt", "keep me\n");
    let mut e = s.editor();
    e.open(&f).unwrap();
    fs::remove_file(&f).unwrap();
    assert!(e.check_disk_now().notified);
    assert!(message(&e).contains("deleted"));
    assert_eq!(text(&e), "keep me");
    assert_eq!(e.doc().disk, Disk::Missing);
    e.feed_keys(":w<CR>");
    assert_eq!(fs::read_to_string(&f).unwrap(), "keep me\n");
}

#[test]
fn e_bang_can_be_undone() {
    let s = Sandbox::new("ebang");
    let f = s.file("a.txt", "disk\n");
    let mut e = s.editor();
    e.open(&f).unwrap();
    e.feed_keys("Ahello<Esc>");
    assert_eq!(text(&e), "diskhello");
    e.feed_keys(":e!<CR>");
    assert_eq!(text(&e), "disk");
    assert!(!e.doc().is_modified());
    assert!(message(&e).contains("u undoes"));
    e.feed_keys("u");
    assert_eq!(text(&e), "diskhello");
    assert!(e.doc().is_modified());
}

#[test]
fn w_bang_does_not_overwrite_a_file_that_is_not_the_buffers_without_asking() {
    let s = Sandbox::new("saveas");
    let f = s.file("a.txt", "a\n");
    s.file("b.txt", "precious\n");
    let mut e = s.editor();
    e.open(&f).unwrap();
    e.feed_keys(&format!(":w {}<CR>", s.root.join("b.txt").display()));
    assert!(e.message().unwrap().error, "{}", message(&e));
    assert!(message(&e).contains("exists"));
    assert_eq!(fs::read_to_string(s.root.join("b.txt")).unwrap(), "precious\n");
}

#[test]
fn a_binary_file_opens_read_only_and_refuses_to_be_written() {
    let s = Sandbox::new("binary");
    let f = s.root.join("b.bin");
    fs::write(&f, b"\x00\x01\x02binary\xff").unwrap();
    let mut e = s.editor();
    e.open(&f).unwrap();
    e.feed_keys("ix");
    assert!(e.message().unwrap().error, "typing into a binary file is refused");
    assert!(message(&e).contains("read-only"));
    e.feed_keys("<Esc>");
    e.feed_keys(":w<CR>");
    assert!(message(&e).contains("binary"), "{}", message(&e));
    e.feed_keys(":w!<CR>");
    assert!(message(&e).contains("binary"));
    assert_eq!(fs::read(&f).unwrap(), b"\x00\x01\x02binary\xff");
}

#[test]
fn a_non_utf8_file_is_edited_and_written_back_in_its_own_encoding() {
    let s = Sandbox::new("latin1");
    let f = s.root.join("l.txt");
    fs::write(&f, b"caf\xe9\n").unwrap();
    let mut e = s.editor();
    e.open(&f).unwrap();
    e.feed_keys("Ax<Esc>:w<CR>");
    assert_eq!(fs::read(&f).unwrap(), b"caf\xe9x\n");
    // a character latin1 cannot hold stops the write instead of changing it
    e.feed_keys("A→<Esc>:w<CR>");
    assert!(e.message().unwrap().error);
    assert_eq!(fs::read(&f).unwrap(), b"caf\xe9x\n");
    // converting is a choice the user makes
    e.feed_keys(":set fenc=utf-8<CR>:w<CR>");
    assert_eq!(fs::read_to_string(&f).unwrap(), "café→x\n".replace("→x", "x→"));
}

#[test]
fn changing_the_line_break_marks_the_buffer_modified_and_converts_on_write() {
    let s = Sandbox::new("ff");
    let f = s.file("a.txt", "a\nb\n");
    let mut e = s.editor();
    e.open(&f).unwrap();
    assert!(!e.doc().is_modified());
    e.feed_keys(":set ff=dos<CR>");
    assert!(e.doc().is_modified());
    e.feed_keys(":w<CR>");
    assert_eq!(fs::read(&f).unwrap(), b"a\r\nb\r\n");
}

// ----- the journal -----

#[test]
fn unsaved_work_is_copied_and_can_be_recovered_after_a_kill() {
    let s = Sandbox::new("journal");
    let f = s.file("a.txt", "one\n");
    let state = s.root.join("state");
    {
        let mut e = s.journaled();
        e.open(&f).unwrap();
        e.feed_keys("Ainsert more<Esc>");
        e.journal_flush();
        // killed: no journal_close, and the lock goes when the session's lock file is dropped
        std::mem::forget(e); // keeps the lock held; the kill test in the host crate covers the real process death
    }
    // a second editor in the same process cannot tell a live lock from a dead one, so
    // check the copies on disk directly
    let snaps: Vec<_> = walk(&state).into_iter().filter(|p| p.extension().is_some_and(|x| x == "snap")).collect();
    assert_eq!(snaps.len(), 1, "{snaps:?}");
    let bytes = fs::read(&snaps[0]).unwrap();
    assert!(String::from_utf8_lossy(&bytes).ends_with("oneinsert more\n"));
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}

#[test]
fn a_clean_exit_leaves_nothing_but_work_thrown_away_on_purpose_is_kept_a_week() {
    let s = Sandbox::new("bin");
    let f = s.file("a.txt", "one\n");
    let state = s.root.join("state");
    let mut e = s.journaled();
    e.open(&f).unwrap();
    e.feed_keys("Aoops I did not mean to quit<Esc>");
    e.journal_close(); // what :q! leads to
    drop(e);

    let mut e2 = s.journaled();
    assert_eq!(e2.recoverable(), 1);
    e2.feed_keys(":recover<CR>");
    assert_eq!(e2.doc().name(), "*recover*");
    assert!(text(&e2).contains("discarded"));
    assert!(text(&e2).contains("a.txt"));
    // the cursor starts on the first entry, so Enter opens it
    e2.feed_keys("<CR>");
    assert_eq!(e2.doc().name(), "a.txt", "{}", message(&e2));
    assert_eq!(text(&e2), "oneoops I did not mean to quit");
    assert!(e2.doc().is_modified());
    e2.feed_keys(":w<CR>");
    assert_eq!(fs::read_to_string(&f).unwrap(), "oneoops I did not mean to quit\n");
    assert_eq!(e2.recoverable(), 0, "an opened copy is removed once the new session has its own");
    let _ = state;
}

#[test]
fn a_buffer_closed_with_bang_goes_to_the_bin() {
    let s = Sandbox::new("bd");
    let f = s.file("a.txt", "x\n");
    let g = s.file("b.txt", "y\n");
    let mut e = s.journaled();
    e.open(&f).unwrap();
    e.open(&g).unwrap();
    e.feed_keys("Ahalf done<Esc>");
    e.feed_keys(":bd!<CR>");
    assert_eq!(e.recoverable(), 1);
}

#[test]
fn recovering_over_a_file_that_changed_since_asks_before_writing() {
    let s = Sandbox::new("moved");
    let f = s.file("a.txt", "base\n");
    let mut e = s.journaled();
    e.open(&f).unwrap();
    e.feed_keys("Amy work<Esc>");
    e.journal_close();
    drop(e);
    fs::write(&f, "someone changed the file\n").unwrap();

    let mut e2 = s.journaled();
    e2.feed_keys(":recover<CR>");
    assert!(text(&e2).contains("file changed since"));
    e2.feed_keys(":recover 1<CR>");
    assert!(message(&e2).contains("changed on disk"), "{}", message(&e2));
    e2.feed_keys(":w<CR>");
    assert!(e2.message().unwrap().error);
    assert_eq!(fs::read_to_string(&f).unwrap(), "someone changed the file\n");
    e2.feed_keys(":w!<CR>");
    assert_eq!(fs::read_to_string(&f).unwrap(), "basemy work\n");
}

#[test]
fn recover_clean_removes_everything() {
    let s = Sandbox::new("clean");
    let f = s.file("a.txt", "x\n");
    let mut e = s.journaled();
    e.open(&f).unwrap();
    e.feed_keys("Ax<Esc>");
    e.journal_close();
    drop(e);
    let mut e2 = s.journaled();
    assert_eq!(e2.recoverable(), 1);
    e2.feed_keys(":recover clean<CR>");
    assert_eq!(e2.recoverable(), 0);
}

#[test]
fn copies_keep_being_written_after_the_recovery_directory_was_removed() {
    let s = Sandbox::new("journal-removed");
    let f = s.file("a.txt", "one\n");
    let mut e = s.journaled();
    e.open(&f).unwrap();
    e.feed_keys("ix<Esc>");
    e.journal_flush();
    // someone cleans the state directory while the editor runs
    fs::remove_dir_all(s.root.join("state")).unwrap();
    e.feed_keys("iy<Esc>");
    e.journal_flush();
    assert!(message(&e).is_empty() || !message(&e).contains("E514"), "{}", message(&e));
    drop(e);
    let e2 = s.journaled();
    assert_eq!(e2.recoverable(), 1, "the copy is written again in a new directory");
}

#[test]
fn a_journal_that_cannot_write_says_so_once() {
    let s = Sandbox::new("journal-broken");
    let f = s.file("a.txt", "one\n");
    let mut e = s.journaled();
    e.open(&f).unwrap();
    // the state directory is replaced by a file, so nothing can be created in it
    fs::remove_dir_all(s.root.join("state")).unwrap();
    fs::write(s.root.join("state"), "in the way").unwrap();
    e.feed_keys("ix<Esc>");
    e.journal_flush();
    let first = message(&e);
    assert!(first.contains("E514"), "{first}");
    e.feed_keys("<Esc>:echo<CR>");
    e.feed_keys("iy<Esc>");
    e.journal_flush();
    assert!(!message(&e).contains("E514"), "reported again: {}", message(&e));
}

#[test]
fn a_write_from_another_buffer_is_noticed_on_the_next_look_not_a_second_later() {
    let s = Sandbox::new("sibling");
    let f = s.file("a.txt", "old\n");
    let mut e = s.editor();
    e.open(&f).unwrap();
    let _ = e.check_disk();
    // an empty buffer that is written over the same file
    e.feed_keys(":enew<CR>ihello<Esc>");
    e.feed_keys(&format!(":w! {}<CR>", f.display()));
    assert_eq!(fs::read_to_string(&f).unwrap(), "hello\n");
    // the first buffer shows the old text until the editor looks at the disk, and the
    // look is not held back by the check made a moment ago
    let first = e.check_disk();
    assert_eq!(first.reloaded.len(), 1, "the other buffer on this file is reloaded");
    let other = e.docs.iter().find(|d| d.path.is_some() && !d.is_modified() && d.text.to_string() == "hello");
    assert!(other.is_some());
}

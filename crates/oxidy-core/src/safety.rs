//! What keeps work from being lost: noticing that a file changed under the editor,
//! the recovery journal, and `:recover`.

use crate::doc::{DocKind, Document, OutKind};
use crate::editor::Editor;
use crate::fileio::{self, Disk};
use crate::recovery::{self, Found, FoundKind, Journal};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What `check_disk` found.
#[derive(Default)]
pub struct DiskChanges {
    /// Buffers whose text was replaced with the file's new contents.
    pub reloaded: Vec<PathBuf>,
    /// A message was shown, so the screen needs a redraw.
    pub notified: bool,
}

const DISK_CHECK_EVERY: Duration = Duration::from_millis(1000);

fn ago(secs: u64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let d = now.saturating_sub(secs);
    match d {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86399 => format!("{} h ago", d / 3600),
        _ => format!("{} d ago", d / 86400),
    }
}

fn size(n: usize) -> String {
    if n < 1024 { format!("{n}B") } else { format!("{:.1}K", n as f64 / 1024.0) }
}

/// How the file on disk compares with what the buffer was read from.
fn relation(f: &Found) -> &'static str {
    let Some(path) = &f.path else { return "" };
    let now = fileio::read_with_stamp(path).ok().flatten().map(|(_, s)| s);
    match (f.disk, now) {
        (Disk::Present(was), Some(now)) if was.hash == now.hash && was.len == now.len => "file unchanged since",
        (Disk::Present(_), Some(_)) => "file changed since",
        (Disk::Present(_), None) => "file is gone",
        (Disk::Missing, None) => "new file",
        (Disk::Missing, Some(_)) => "file exists now",
        (Disk::None, _) => "",
    }
}

impl Editor {
    // ----- the journal -----

    /// Starts the recovery journal in `dir`. Backups for in-place writes go next to it.
    pub fn enable_journal(&mut self, dir: &Path) -> std::io::Result<()> {
        self.journal = Some(Journal::open(dir)?);
        fileio::set_backup_dir(dir.join("backup"));
        fileio::set_trash_dir(dir.join("trash"));
        Ok(())
    }

    /// Copies buffers with unsaved changes when it is time to. Cheap enough for every frame.
    pub fn journal_tick(&mut self) {
        if let Some(j) = &mut self.journal {
            if let Some(msg) = j.tick(&self.docs, false) {
                self.error(msg);
            }
        }
    }

    /// Copies every buffer with unsaved changes now. For a signal or a crash.
    pub fn journal_flush(&mut self) {
        if let Some(j) = &mut self.journal {
            if let Some(msg) = j.tick(&self.docs, true) {
                self.error(msg);
            }
        }
    }

    /// Ends the session on purpose. Buffers that still have unsaved changes were thrown
    /// away by the user (`:q!`), so they go to the bin of discarded work.
    pub fn journal_close(&mut self) {
        if let Some(mut j) = self.journal.take() {
            for d in &self.docs {
                j.discard(d);
            }
            j.finish();
        }
    }

    /// A buffer is about to be closed with `!`.
    pub(crate) fn journal_discard(&mut self, doc: usize) {
        if let (Some(j), Some(d)) = (&mut self.journal, self.docs.get(doc)) {
            j.discard(d);
        }
    }

    /// How many copies of earlier work there are.
    pub fn recoverable(&self) -> usize {
        self.journal.as_ref().map(|j| j.scan().len()).unwrap_or(0)
    }

    /// Tells the user that earlier work can be recovered, if there is any.
    pub fn announce_recoverable(&mut self) {
        let n = self.recoverable();
        if n > 0 {
            let s = if n == 1 { "" } else { "s" };
            self.set_message(format!("{n} unsaved buffer{s} from an earlier session: :recover lists {}", if n == 1 { "it" } else { "them" }));
        }
    }

    /// Puts the editor in a known state after the code that handled a key panicked.
    /// Edits in progress are closed so undo stays consistent, and the pending
    /// command, mode and extra cursors are dropped. The text is left as it is.
    pub fn reset_after_panic(&mut self) {
        self.yank_log = None;
        self.group_depth = 0;
        self.describing = None;
        for d in &mut self.docs {
            d.hold = false;
            d.commit_tx(0);
        }
        self.mode = crate::editor::Mode::Normal;
        self.insert = None;
        self.insert_once = None;
        self.menu = None;
        self.snip = None;
        self.popup = None;
        self.leader = None;
        self.ctrl_w = false;
        self.bracket = None;
        self.in_multi = false;
        self.extra_stamp = None;
        for w in &mut self.wins {
            w.extra.clear();
        }
        self.parser.reset();
        self.playing = 0;
        self.macro_rec = None;
        self.replaying = false;
        self.cmdline.clear();
        self.cmdline_cursor = 0;
        self.fix_windows();
    }

    // ----- files that change behind the editor -----

    /// Looks at the files of the open buffers about once a second. A buffer without edits
    /// of its own follows its file; a buffer with edits is only marked, and the next write
    /// is refused until the user decides.
    pub fn check_disk(&mut self) -> DiskChanges {
        let now = Instant::now();
        if self.disk_check.is_some_and(|t| now.duration_since(t) < DISK_CHECK_EVERY) {
            return DiskChanges::default();
        }
        self.disk_check = Some(now);
        self.check_disk_now()
    }

    /// `check_disk` without the wait between looks.
    pub fn check_disk_now(&mut self) -> DiskChanges {
        let mut out = DiskChanges::default();
        for i in 0..self.docs.len() {
            let d = &self.docs[i];
            if !matches!(d.kind, DocKind::File) || d.conflict {
                continue;
            }
            let Some(path) = d.path.clone() else { continue };
            let stat = fileio::quick_stat(&path);
            match (d.disk, stat) {
                (Disk::None, _) | (Disk::Missing, None) => {}
                (Disk::Present(s), Some((len, mtime))) if len == s.len && mtime == s.mtime => {}
                (Disk::Present(_), None) => {
                    let d = &mut self.docs[i];
                    d.disk = Disk::Missing;
                    let msg = format!("\"{}\" was deleted on disk; :w writes it again", d.name());
                    self.set_message(msg);
                    out.notified = true;
                }
                _ => {
                    let Ok(Some((bytes, stamp))) = fileio::read_with_stamp(&path) else { continue };
                    let d = &mut self.docs[i];
                    if let Disk::Present(was) = d.disk {
                        if was.hash == stamp.hash && was.len == stamp.len {
                            // touched, not changed
                            d.disk = Disk::Present(stamp);
                            continue;
                        }
                    }
                    if !d.is_modified() {
                        if d.reload_from(&bytes, stamp) {
                            d.drain_changes();
                            out.reloaded.push(path);
                        }
                        let msg = format!("\"{}\" changed on disk and was reloaded (u undoes it)", self.docs[i].name());
                        self.set_message(msg);
                    } else {
                        d.conflict = true;
                        let msg = format!("W12: \"{}\" changed on disk and has unsaved changes here (:w! overwrites, :e! reloads)", d.name());
                        self.error(msg);
                    }
                    out.notified = true;
                }
            }
        }
        if out.notified {
            self.fix_windows();
        }
        out
    }

    // ----- :recover -----

    pub(crate) fn ex_recover(&mut self, args: &str) {
        let Some(journal) = &self.journal else {
            self.error("E474: recovery needs a state directory, and there is none");
            return;
        };
        let found = journal.scan();
        let args = args.trim();
        if args == "clean" {
            for f in &found {
                recovery::remove(f);
            }
            self.set_message(format!("removed {} recovery cop{}", found.len(), if found.len() == 1 { "y" } else { "ies" }));
            return;
        }
        if args.is_empty() {
            if found.is_empty() {
                self.set_message("nothing to recover");
                return;
            }
            let mut text = String::from("Unsaved work from earlier sessions. Enter or :recover N opens an entry, :recover clean removes them all.\n\n");
            for (i, f) in found.iter().enumerate() {
                let kind = match f.kind {
                    FoundKind::Crashed => "crashed  ",
                    FoundKind::Discarded => "discarded",
                };
                let what = f.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| f.label.clone().unwrap_or_else(|| f.name.clone()));
                text.push_str(&format!("{:>3}  {kind}  {:<12} {:>7}  {what}  {}\n", i + 1, ago(f.time), size(f.len), relation(f)));
            }
            self.show_output("*recover*", OutKind::Recover, None, &text);
            // the first entry, so Enter opens it without moving first
            self.set_cursor_line(2);
            return;
        }
        let Ok(n) = args.parse::<usize>() else {
            self.error("E474: use :recover, :recover N or :recover clean");
            return;
        };
        let Some(f) = n.checked_sub(1).and_then(|i| found.get(i)) else {
            self.error(format!("E474: there is no entry {n}"));
            return;
        };
        self.recover_entry(f);
    }

    fn recover_entry(&mut self, f: &Found) {
        let body = match recovery::read_body(f) {
            Ok(b) => b,
            Err(e) => {
                self.error(format!("E484: can't read the copy: {e}"));
                return;
            }
        };
        let existing = f.path.as_ref().and_then(|p| self.docs.iter().position(|d| matches!(d.kind, DocKind::File) && d.path.as_ref() == Some(p)));
        let at = match existing {
            Some(i) => {
                if self.docs[i].is_modified() {
                    let name = self.docs[i].name();
                    self.error(format!("E37: \"{name}\" is open with unsaved changes; save it or :e! it first"));
                    return;
                }
                self.docs[i].replace_with(&body);
                self.docs[i].mark_modified();
                i
            }
            None => {
                let mut d = Document::from_bytes(&body);
                d.path = f.path.clone();
                if f.path.is_none() {
                    d.label = Some(f.label.clone().unwrap_or_else(|| "recovered".to_string()));
                }
                d.mark_modified();
                self.docs.push(d);
                self.docs.len() - 1
            }
        };
        // the file counts as it was when the work started, so a write is refused if it moved on since
        if f.disk != Disk::None {
            self.docs[at].disk = f.disk;
        }
        if let Some(i) = self.wins.iter().position(|w| w.doc == at) {
            self.focus_window(i);
        } else {
            self.switch_buffer(at);
        }
        self.fix_windows();
        // the new copy goes in before the old one goes out
        self.journal_flush();
        recovery::remove(f);
        let name = self.docs[at].name();
        let note = match relation(f) {
            "file changed since" => format!(" The file changed on disk in the meantime, so :w asks first (:w! overwrites)."),
            _ => String::new(),
        };
        self.set_message(format!("recovered \"{name}\"; :w saves it.{note}"));
    }
}

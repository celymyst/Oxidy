//! A journal of unsaved buffers.
//!
//! While the editor runs, every buffer with unsaved changes is copied to a file in a
//! per-session directory a second after the last keystroke, and at least every ten seconds
//! during continuous typing. A crash, a kill or a closed terminal then costs a few seconds
//! of typing at most. The next start finds the copies of sessions that are gone and
//! lists them under `:recover`.
//!
//! A session holds an exclusive lock on `lock` in its directory for as long as it lives.
//! The operating system drops the lock when the process ends in any way, so a directory
//! whose lock can be taken belongs to a dead session. No process ids are compared.
//!
//! Work that was thrown away on purpose (`:q!`, `:bd!`) goes to `discarded/` and stays for a
//! week, so a slip of the finger does not cost anything either.

use crate::doc::Document;
use crate::fileio::{self, Disk, DiskStamp};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const IDLE: Duration = Duration::from_millis(1000);
const MAX_AGE: Duration = Duration::from_secs(10);
const KEEP_DISCARDED: Duration = Duration::from_secs(7 * 24 * 3600);

struct State {
    seen_version: u64,
    changed_at: Instant,
    written_version: Option<u64>,
    /// When the last snapshot was written, or when the buffer first needed one.
    last_write: Instant,
}

pub struct Journal {
    root: PathBuf,
    session: PathBuf,
    #[allow(dead_code)]
    lock: Option<File>,
    state: HashMap<u64, State>,
    pub idle: Duration,
    pub max_age: Duration,
    /// True while copies cannot be written, so the failure is reported once, not every second.
    failing: bool,
}

/// Where a recoverable copy came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoundKind {
    /// The session that wrote it ended without closing down.
    Crashed,
    /// The buffer was closed with `!`.
    Discarded,
}

pub struct Found {
    pub kind: FoundKind,
    pub file: PathBuf,
    pub name: String,
    pub path: Option<PathBuf>,
    pub label: Option<String>,
    /// Unix seconds.
    pub time: u64,
    pub len: usize,
    /// What the file on disk was when the buffer was read.
    pub disk: Disk,
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn disk_json(d: Disk) -> Value {
    match d {
        Disk::None => json!({"k": "none"}),
        Disk::Missing => json!({"k": "missing"}),
        Disk::Present(s) => json!({"k": "present", "len": s.len, "hash": format!("{:016x}", s.hash)}),
    }
}

fn disk_from(v: &Value) -> Disk {
    match v.get("k").and_then(Value::as_str) {
        Some("missing") => Disk::Missing,
        Some("present") => {
            let len = v.get("len").and_then(Value::as_u64).unwrap_or(0);
            let hash = v.get("hash").and_then(Value::as_str).and_then(|h| u64::from_str_radix(h, 16).ok()).unwrap_or(0);
            Disk::Present(DiskStamp { len, hash, mtime: None })
        }
        _ => Disk::None,
    }
}

#[cfg(unix)]
fn try_lock(f: &File) -> bool {
    use std::os::unix::io::AsRawFd;
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

/// Without locks a session cannot be told apart from a living one, so none is reported dead.
#[cfg(not(unix))]
fn try_lock(_: &File) -> bool {
    false
}

impl Journal {
    /// Starts a session in `root`. Old copies in `discarded/` past their week are removed.
    pub fn open(root: &Path) -> io::Result<Journal> {
        fs::create_dir_all(root)?;
        // A name that is taken belongs to another session, a dead one or one in this process,
        // and sharing its directory would hide its copies from the scan.
        let base = format!("s-{}-{}", std::process::id(), unix_now());
        let mut n = 0u32;
        let session = loop {
            let name = if n == 0 { base.clone() } else { format!("{base}-{n}") };
            let dir = root.join(name);
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
                Err(e) => return Err(e),
            }
        };
        let lock = OpenOptions::new().create(true).write(true).truncate(false).open(session.join("lock"))?;
        if !try_lock(&lock) && cfg!(unix) {
            return Err(io::Error::other("could not lock the recovery directory"));
        }
        let j = Journal { root: root.to_path_buf(), session, lock: Some(lock), state: HashMap::new(), idle: IDLE, max_age: MAX_AGE, failing: false };
        j.prune_discarded();
        Ok(j)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn snap(&self, id: u64) -> PathBuf {
        self.session.join(format!("doc-{id}.snap"))
    }

    fn prune_discarded(&self) {
        let Ok(rd) = fs::read_dir(self.root.join("discarded")) else { return };
        for e in rd.flatten() {
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > KEEP_DISCARDED);
            if old {
                let _ = fs::remove_file(e.path());
            }
        }
    }

    /// Makes the session directory and its lock again, for when something removed or moved it.
    fn recreate_session(&mut self) -> io::Result<()> {
        fs::create_dir_all(&self.session)?;
        let lock = OpenOptions::new().create(true).write(true).truncate(false).open(self.session.join("lock"))?;
        let _ = try_lock(&lock);
        self.lock = Some(lock);
        Ok(())
    }

    fn write_copy(&mut self, d: &Document) -> io::Result<()> {
        let path = self.snap(d.id);
        match write_snapshot(&path, d) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.recreate_session()?;
                write_snapshot(&path, d)
            }
            other => other,
        }
    }

    /// Copies the buffers that need it. `force` skips the waiting. Returns a message the first
    /// time copies cannot be written, since the user would otherwise think their work is covered.
    pub fn tick(&mut self, docs: &[Document], force: bool) -> Option<String> {
        let now = Instant::now();
        let mut live = HashSet::new();
        let mut failure: Option<String> = None;
        let mut wrote = false;
        for d in docs.iter().filter(|d| d.needs_journal()) {
            live.insert(d.id);
            let st = self.state.entry(d.id).or_insert(State { seen_version: d.version, changed_at: now, written_version: None, last_write: now });
            if st.seen_version != d.version {
                st.seen_version = d.version;
                st.changed_at = now;
            }
            if st.written_version == Some(d.version) {
                continue;
            }
            let due = force || now.duration_since(st.changed_at) >= self.idle || now.duration_since(st.last_write) >= self.max_age;
            if !due {
                continue;
            }
            match self.write_copy(d) {
                Ok(()) => {
                    wrote = true;
                    let st = self.state.get_mut(&d.id).unwrap();
                    st.written_version = Some(d.version);
                    st.last_write = now;
                }
                Err(e) => failure = Some(e.to_string()),
            }
        }
        // buffers that were saved, undone to the saved text, or closed
        let gone: Vec<u64> = self.state.keys().copied().filter(|id| !live.contains(id)).collect();
        for id in gone {
            self.state.remove(&id);
            let _ = fs::remove_file(self.snap(id));
        }
        match failure {
            Some(why) if !self.failing => {
                self.failing = true;
                Some(format!("E514: can't write recovery copies ({why}); unsaved work is not protected"))
            }
            Some(_) => None,
            None => {
                if wrote {
                    self.failing = false;
                }
                None
            }
        }
    }

    /// Keeps a buffer's text in the bin of discarded work and stops journaling it.
    pub fn discard(&mut self, d: &Document) {
        if d.needs_journal() {
            let dir = self.root.join("discarded");
            if fs::create_dir_all(&dir).is_ok() {
                let name = format!("{}-{}-{}.snap", unix_now(), std::process::id(), d.id);
                let _ = write_snapshot(&dir.join(name), d);
            }
        }
        self.state.remove(&d.id);
        let _ = fs::remove_file(self.snap(d.id));
    }

    /// Ends the session. Copies that are still here stay, to be found as a crashed session.
    pub fn finish(self) {
        let leftovers = fs::read_dir(&self.session).map(|rd| rd.flatten().any(|e| e.file_name() != "lock")).unwrap_or(false);
        if !leftovers {
            let _ = fs::remove_file(self.session.join("lock"));
            let _ = fs::remove_dir(&self.session);
        }
    }

    /// Copies from sessions that ended without closing down, and from `discarded/`.
    /// Directories of dead sessions that have nothing in them are removed.
    pub fn scan(&self) -> Vec<Found> {
        let mut out = Vec::new();
        let Ok(rd) = fs::read_dir(&self.root) else { return out };
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && p != &self.session).collect();
        dirs.sort();
        for dir in dirs {
            if dir.file_name().is_some_and(|n| n == "discarded") {
                continue;
            }
            let Ok(lock) = File::open(dir.join("lock")) else { continue };
            // opened read-only above, which is enough for flock
            if !try_lock(&lock) {
                continue;
            }
            let mut found = snapshots(&dir, FoundKind::Crashed);
            if found.is_empty() {
                let any = fs::read_dir(&dir).map(|rd| rd.flatten().any(|e| e.file_name() != "lock")).unwrap_or(true);
                if !any {
                    let _ = fs::remove_file(dir.join("lock"));
                    let _ = fs::remove_dir(&dir);
                }
            }
            out.append(&mut found);
        }
        out.extend(snapshots(&self.root.join("discarded"), FoundKind::Discarded));
        out.sort_by(|a, b| b.time.cmp(&a.time));
        out
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        // A process that is going away leaves its directory in place; the lock goes with it.
    }
}

fn write_snapshot(path: &Path, d: &Document) -> io::Result<()> {
    let (bytes, enc) = match d.to_file_bytes() {
        Ok(b) => (b, d.enc),
        // text the encoding cannot hold is kept as UTF-8 rather than lost
        Err(_) => (d.to_file_string().into_bytes(), fileio::Encoding::Utf8),
    };
    let abs = d.path.as_ref().map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()));
    let header = json!({
        "v": 1,
        "name": d.name(),
        "path": abs.as_ref().map(|p| p.to_string_lossy().to_string()),
        "label": d.label,
        "disk": disk_json(d.disk),
        "enc": enc.name(),
        "time": unix_now(),
        "len": bytes.len(),
        "hash": format!("{:016x}", fileio::hash(&bytes)),
    });
    let mut out = serde_json::to_vec(&header).map_err(io::Error::other)?;
    out.push(b'\n');
    out.extend_from_slice(&bytes);
    fileio::write_file(path, &out, true)
}

fn snapshots(dir: &Path, kind: FoundKind) -> Vec<Found> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let file = e.path();
        if file.extension().is_none_or(|x| x != "snap") {
            continue;
        }
        if let Some(found) = read_header(&file, kind) {
            out.push(found);
        }
    }
    out
}

fn split_snapshot(bytes: &[u8]) -> Option<(Value, &[u8])> {
    let nl = bytes.iter().position(|b| *b == b'\n')?;
    let header: Value = serde_json::from_slice(&bytes[..nl]).ok()?;
    let body = &bytes[nl + 1..];
    let len = header.get("len")?.as_u64()? as usize;
    let hash = u64::from_str_radix(header.get("hash")?.as_str()?, 16).ok()?;
    (body.len() == len && fileio::hash(body) == hash).then_some((header, body))
}

fn read_header(file: &Path, kind: FoundKind) -> Option<Found> {
    let bytes = fs::read(file).ok()?;
    let (h, body) = split_snapshot(&bytes)?;
    Some(Found {
        kind,
        file: file.to_path_buf(),
        name: h.get("name").and_then(Value::as_str).unwrap_or("?").to_string(),
        path: h.get("path").and_then(Value::as_str).map(PathBuf::from),
        label: h.get("label").and_then(Value::as_str).map(str::to_string),
        time: h.get("time").and_then(Value::as_u64).unwrap_or(0),
        len: body.len(),
        disk: disk_from(h.get("disk").unwrap_or(&Value::Null)),
    })
}

/// The saved text of a copy, as the bytes the file would have had.
pub fn read_body(found: &Found) -> io::Result<Vec<u8>> {
    let bytes = fs::read(&found.file)?;
    split_snapshot(&bytes).map(|(_, b)| b.to_vec()).ok_or_else(|| io::Error::other("the recovery copy is damaged"))
}

/// Removes a copy, and the directory of its session when that is empty.
pub fn remove(found: &Found) {
    let _ = fs::remove_file(&found.file);
    if found.kind == FoundKind::Crashed {
        if let Some(dir) = found.file.parent() {
            let any = fs::read_dir(dir).map(|rd| rd.flatten().any(|e| e.file_name() != "lock")).unwrap_or(true);
            if !any {
                let _ = fs::remove_file(dir.join("lock"));
                let _ = fs::remove_dir(dir);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxidy-recovery-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn edited(text: &str) -> Document {
        let mut d = Document::new();
        d.begin_tx(0);
        d.insert(0, text);
        d.commit_tx(0);
        d
    }

    fn quick(root: &Path) -> Journal {
        let mut j = Journal::open(root).unwrap();
        j.idle = Duration::ZERO;
        j.max_age = Duration::ZERO;
        j
    }

    #[test]
    fn a_modified_buffer_is_copied_and_a_saved_one_is_not() {
        let root = dir("copy");
        let mut j = quick(&root);
        let mut d = edited("unsaved work");
        j.tick(std::slice::from_ref(&d), false);
        assert!(j.snap(d.id).exists());

        // saving makes the copy go away
        let f = root.join("f.txt");
        d.save_as(&f, false).unwrap();
        j.tick(std::slice::from_ref(&d), false);
        assert!(!j.snap(d.id).exists());
    }

    #[test]
    fn a_copy_waits_for_a_pause_in_typing_but_not_longer_than_the_maximum() {
        let root = dir("timing");
        let mut j = Journal::open(&root).unwrap();
        j.idle = Duration::from_millis(150);
        j.max_age = Duration::from_millis(500);
        let mut d = edited("a");
        j.tick(std::slice::from_ref(&d), false);
        assert!(!j.snap(d.id).exists(), "just changed: not yet");

        std::thread::sleep(Duration::from_millis(200));
        j.tick(std::slice::from_ref(&d), false);
        assert!(j.snap(d.id).exists(), "after a pause");

        // typing without a pause still gets copied once the maximum is reached
        let start = Instant::now();
        let mut last_version = 0;
        while start.elapsed() < Duration::from_millis(900) {
            d.begin_tx(0);
            d.insert(0, "x");
            d.commit_tx(0);
            std::thread::sleep(Duration::from_millis(40));
            j.tick(std::slice::from_ref(&d), false);
            let text = read_body(&snapshots(&j.session, FoundKind::Crashed).pop().unwrap()).unwrap();
            last_version = text.len();
        }
        assert!(last_version > 3, "a copy was made while typing went on: {last_version}");
    }

    #[test]
    fn a_closed_buffer_leaves_no_copy() {
        let root = dir("closed");
        let mut j = quick(&root);
        let d = edited("x");
        j.tick(std::slice::from_ref(&d), false);
        assert!(j.snap(d.id).exists());
        j.tick(&[], false);
        assert!(!j.snap(d.id).exists());
    }

    #[test]
    fn discarded_work_is_kept_in_the_bin_and_found_again() {
        let root = dir("bin");
        let mut j = quick(&root);
        let d = edited("thrown away by mistake");
        j.tick(std::slice::from_ref(&d), false);
        j.discard(&d);
        assert!(!j.snap(d.id).exists());
        let found = j.scan();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, FoundKind::Discarded);
        assert_eq!(read_body(&found[0]).unwrap(), b"thrown away by mistake\n");
    }

    #[test]
    fn a_clean_finish_leaves_nothing_behind() {
        let root = dir("finish");
        let j = quick(&root);
        let session = j.session.clone();
        j.finish();
        assert!(!session.exists());
    }

    #[test]
    fn a_damaged_copy_is_ignored_not_trusted() {
        let root = dir("damaged");
        let mut j = quick(&root);
        let d = edited("good text");
        j.tick(std::slice::from_ref(&d), false);
        let snap = j.snap(d.id);
        let mut bytes = fs::read(&snap).unwrap();
        bytes.truncate(bytes.len() - 3);
        fs::write(&snap, &bytes).unwrap();
        assert!(snapshots(&j.session, FoundKind::Crashed).is_empty());
    }

    /// A child process takes a session, makes a copy and is killed with SIGKILL.
    /// The parent finds the copy and sees the session as dead; a live session is left alone.
    #[cfg(unix)]
    #[test]
    fn a_killed_session_is_found_and_a_live_one_is_not() {
        if let Ok(root) = std::env::var("OXIDY_RECOVERY_CHILD") {
            let mut j = quick(Path::new(&root));
            let d = edited("typed just before the kill");
            j.tick(&[d], true);
            println!("READY");
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        let root = dir("killed");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "recovery::tests::a_killed_session_is_found_and_a_live_one_is_not", "--nocapture", "--test-threads=1"])
            .env("OXIDY_RECOVERY_CHILD", &root)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        loop {
            line.clear();
            assert!(std::io::BufRead::read_line(&mut out, &mut line).unwrap() > 0, "child ended early");
            if line.contains("READY") {
                break;
            }
        }
        let mine = Journal::open(&root).unwrap();
        assert!(mine.scan().is_empty(), "the child is alive, its copies are not up for recovery");

        child.kill().unwrap();
        child.wait().unwrap();
        let found = mine.scan();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, FoundKind::Crashed);
        assert_eq!(read_body(&found[0]).unwrap(), b"typed just before the kill\n");

        remove(&found[0]);
        assert!(mine.scan().is_empty());
        let sessions = fs::read_dir(&root).unwrap().flatten().filter(|e| e.path() != mine.session).count();
        assert_eq!(sessions, 0, "the dead session's directory is cleaned up");
    }
}

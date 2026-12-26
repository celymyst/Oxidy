//! Reading and writing files without changing bytes the user did not touch.
//!
//! Reading turns bytes into text and remembers how to turn that text back into the same
//! bytes. A file that cannot be represented that way is marked protected, and nothing
//! writes it. Writing goes to a temporary file in the same directory, is synced, and
//! replaces the original with one rename, so a crash leaves either the old file or the
//! new one.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

/// How the bytes of a file map to text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    /// UTF-8 with a byte order mark in front.
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// One byte per character. Used for files that are not valid UTF-8, because every
    /// byte sequence is valid Latin-1 and writes back unchanged.
    Latin1,
}

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "utf-8",
            Encoding::Utf8Bom => "utf-8 bom",
            Encoding::Utf16Le => "utf-16le",
            Encoding::Utf16Be => "utf-16be",
            Encoding::Latin1 => "latin1",
        }
    }

    pub fn parse(s: &str) -> Option<Encoding> {
        match s.to_ascii_lowercase().as_str() {
            "utf-8" | "utf8" => Some(Encoding::Utf8),
            "utf-8-bom" | "utf8-bom" | "utf-8bom" | "utf8bom" => Some(Encoding::Utf8Bom),
            "utf-16le" | "utf16le" | "utf-16" | "utf16" | "ucs-2le" => Some(Encoding::Utf16Le),
            "utf-16be" | "utf16be" | "ucs-2" | "ucs-2be" => Some(Encoding::Utf16Be),
            "latin1" | "latin-1" | "iso-8859-1" | "iso8859-1" => Some(Encoding::Latin1),
            _ => None,
        }
    }
}

/// Text read from a file.
pub struct Decoded {
    pub text: String,
    pub enc: Encoding,
    /// Set when writing this text back would not give the same bytes. The reason is for the user.
    pub protect: Option<String>,
}

pub fn decode(bytes: &[u8]) -> Decoded {
    let utf8 = |s: &str, enc| checked(s.to_string(), enc);
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(rest) {
            return utf8(s, Encoding::Utf8Bom);
        }
    } else if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        let le = bytes[0] == 0xFF;
        if let Some(s) = decode_utf16(&bytes[2..], le) {
            return checked(s, if le { Encoding::Utf16Le } else { Encoding::Utf16Be });
        }
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        return utf8(s, Encoding::Utf8);
    }
    checked(bytes.iter().map(|&b| b as char).collect(), Encoding::Latin1)
}

fn decode_utf16(bytes: &[u8], le: bool) -> Option<String> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units = bytes.chunks_exact(2).map(|p| if le { u16::from_le_bytes([p[0], p[1]]) } else { u16::from_be_bytes([p[0], p[1]]) });
    char::decode_utf16(units).collect::<Result<String, _>>().ok()
}

fn checked(text: String, enc: Encoding) -> Decoded {
    let protect = text.contains('\0').then(|| "binary file (it has NUL bytes)".to_string());
    Decoded { text, enc, protect }
}

/// The bytes that `text` is written as. Fails when `enc` cannot hold a character.
pub fn encode(text: &str, enc: Encoding) -> Result<Vec<u8>, String> {
    match enc {
        Encoding::Utf8 => Ok(text.as_bytes().to_vec()),
        Encoding::Utf8Bom => {
            let mut v = vec![0xEF, 0xBB, 0xBF];
            v.extend_from_slice(text.as_bytes());
            Ok(v)
        }
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let le = enc == Encoding::Utf16Le;
            let mut v = if le { vec![0xFF, 0xFE] } else { vec![0xFE, 0xFF] };
            for u in text.encode_utf16() {
                v.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
            }
            Ok(v)
        }
        Encoding::Latin1 => {
            let mut v = Vec::with_capacity(text.len());
            for c in text.chars() {
                match u8::try_from(c as u32) {
                    Ok(b) => v.push(b),
                    Err(_) => {
                        return Err(format!("E513: U+{:04X} does not fit in latin1 (:set fenc=utf-8 changes the encoding)", c as u32));
                    }
                }
            }
            Ok(v)
        }
    }
}

/// FNV-1a. Not a security hash; it tells whether a file's bytes changed.
pub fn hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// What is known about a file on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskStamp {
    pub len: u64,
    pub hash: u64,
    pub mtime: Option<SystemTime>,
}

/// The state of a document's file the last time we read or wrote it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disk {
    /// The buffer has no file.
    None,
    /// The file did not exist then.
    Missing,
    Present(DiskStamp),
}

impl DiskStamp {
    pub fn of(bytes: &[u8], mtime: Option<SystemTime>) -> Self {
        DiskStamp { len: bytes.len() as u64, hash: hash(bytes), mtime }
    }
}

/// Reads `path` and returns its bytes with their stamp. `None` when the file does not exist.
pub fn read_with_stamp(path: &Path) -> io::Result<Option<(Vec<u8>, DiskStamp)>> {
    match fs::read(path) {
        Ok(bytes) => {
            let mtime = fs::metadata(path).and_then(|m| m.modified()).ok();
            let stamp = DiskStamp::of(&bytes, mtime);
            Ok(Some((bytes, stamp)))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Length and modification time, without reading the file.
pub fn quick_stat(path: &Path) -> Option<(u64, Option<SystemTime>)> {
    let m = fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()))
}

// ----- writing -----

static BACKUP_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Where a copy of the old contents goes before a file is rewritten in place. That only
/// happens when a rename would break something: hard links, a directory that cannot be
/// written, or an owner that cannot be kept.
pub fn set_backup_dir(dir: PathBuf) {
    let _ = BACKUP_DIR.set(dir);
}

static TRASH_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Where files go that the editor deletes on request. Without one, they are deleted.
pub fn set_trash_dir(dir: PathBuf) {
    let _ = TRASH_DIR.set(dir);
}

/// Deletes a file, or moves it to the trash directory when there is one. Returns where it went.
pub fn remove_file_safely(path: &Path) -> io::Result<Option<PathBuf>> {
    let Some(trash) = TRASH_DIR.get() else {
        fs::remove_file(path)?;
        return Ok(None);
    };
    fs::create_dir_all(trash)?;
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut to = trash.join(format!("{secs}-{name}"));
    let mut n = 1;
    while to.exists() {
        to = trash.join(format!("{secs}-{n}-{name}"));
        n += 1;
    }
    if fs::rename(path, &to).is_err() {
        // another file system: copy first, delete once the copy is complete
        fs::copy(path, &to)?;
        File::open(&to)?.sync_all()?;
        fs::remove_file(path)?;
    }
    Ok(Some(to))
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    AfterWrite,
    BeforeRename,
    AfterRename,
}

#[cfg(test)]
thread_local! {
    /// A stage to fail at, and whether to abort the process instead of returning an error.
    pub(crate) static FAIL_AT: std::cell::Cell<Option<(Stage, bool)>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn failpoint(stage: Stage) -> io::Result<()> {
    if let Some((at, abort)) = FAIL_AT.with(|f| f.get()) {
        if at == stage {
            if abort {
                std::process::abort();
            }
            return Err(io::Error::other("injected failure"));
        }
    }
    Ok(())
}

macro_rules! fail_at {
    ($stage:ident) => {{
        #[cfg(test)]
        failpoint(Stage::$stage)?;
    }};
}

/// Follows symbolic links, so the link keeps pointing at the file that gets replaced.
fn resolve(path: &Path) -> PathBuf {
    if let Ok(p) = fs::canonicalize(path) {
        return p;
    }
    // a new file, or a link whose target does not exist yet
    if let Ok(m) = fs::symlink_metadata(path) {
        if m.file_type().is_symlink() {
            if let Ok(link) = fs::read_link(path) {
                let base = path.parent().unwrap_or(Path::new("."));
                return resolve(&base.join(link));
            }
        }
    }
    match (path.parent().filter(|p| !p.as_os_str().is_empty()), path.file_name()) {
        (Some(dir), Some(name)) => fs::canonicalize(dir).map(|d| d.join(name)).unwrap_or_else(|_| path.to_path_buf()),
        (None, Some(name)) => std::env::current_dir().map(|d| d.join(name)).unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}

/// Writes `bytes` to `path`. The old file stays whole until the new one is complete.
///
/// Without `force`, a file that the current user cannot write is left alone, as `:w` does
/// in vim. A rename would otherwise get around the permission.
pub fn write_file(path: &Path, bytes: &[u8], force: bool) -> io::Result<()> {
    let target = resolve(path);
    let dir = match target.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(d) => d.to_path_buf(),
        None => PathBuf::from("."),
    };
    let meta = match fs::metadata(&target) {
        Ok(m) => Some(m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let Some(meta) = meta else {
        if !dir.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("directory does not exist: {}", dir.display())));
        }
        return atomic(&target, &dir, bytes, None).or_else(|e| fallback_new(&target, bytes, e));
    };
    if !meta.is_file() {
        // a device or a pipe: there is nothing to replace
        return OpenOptions::new().write(true).open(&target)?.write_all(bytes);
    }
    if !force && OpenOptions::new().write(true).open(&target).is_err() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "E45: 'readonly' file (add ! to override)"));
    }
    if links(&meta) > 1 {
        // a rename would split the file from its other names
        return in_place(&target, bytes);
    }
    match atomic(&target, &dir, bytes, Some(&meta)) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied || e.kind() == io::ErrorKind::Unsupported => in_place(&target, bytes),
        r => r,
    }
}

fn fallback_new(_target: &Path, _bytes: &[u8], e: io::Error) -> io::Result<()> {
    Err(e)
}

#[cfg(unix)]
fn links(m: &fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::nlink(m)
}

#[cfg(not(unix))]
fn links(_: &fs::Metadata) -> u64 {
    1
}

fn temp_name(target: &Path) -> String {
    let name = target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let name: String = name.chars().take(100).collect();
    format!(".{}.oxidy-{}.tmp", name, std::process::id())
}

fn atomic(target: &Path, dir: &Path, bytes: &[u8], meta: Option<&fs::Metadata>) -> io::Result<()> {
    let tmp = dir.join(temp_name(target));
    let create = || OpenOptions::new().write(true).create_new(true).open(&tmp);
    let mut f = match create() {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            fs::remove_file(&tmp)?;
            create()?
        }
        Err(e) => return Err(e),
    };
    let result = (|| -> io::Result<()> {
        if let Some(m) = meta {
            keep_owner_and_mode(&f, m)?;
        }
        f.write_all(bytes)?;
        fail_at!(AfterWrite);
        f.sync_all()?;
        fail_at!(BeforeRename);
        fs::rename(&tmp, target)?;
        fail_at!(AfterRename);
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    sync_dir(dir);
    Ok(())
}

#[cfg(unix)]
fn keep_owner_and_mode(f: &File, m: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::AsRawFd;
    // The group and owner come first: changing them clears setuid and setgid bits.
    // When they cannot be kept, a rename would change who owns the file, so the caller
    // writes in place instead.
    let r = unsafe { libc::fchown(f.as_raw_fd(), m.uid(), m.gid()) };
    if r != 0 {
        let e = io::Error::last_os_error();
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        if m.uid() != uid || m.gid() != gid {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, e));
        }
    }
    f.set_permissions(m.permissions())
}

#[cfg(not(unix))]
fn keep_owner_and_mode(f: &File, m: &fs::Metadata) -> io::Result<()> {
    f.set_permissions(m.permissions())
}

#[cfg(unix)]
fn sync_dir(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_dir(_: &Path) {}

/// Rewrites the file where it is. A copy of the old contents is kept first, and put back
/// if the write fails.
fn in_place(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let old = fs::read(target)?;
    let backup = BACKUP_DIR.get().and_then(|dir| {
        fs::create_dir_all(dir).ok()?;
        let name = format!("{:016x}-{}.orig", hash(target.to_string_lossy().as_bytes()), target.file_name()?.to_string_lossy());
        let p = dir.join(name);
        fs::write(&p, &old).ok()?;
        Some(p)
    });
    let write = || -> io::Result<()> {
        let mut f = OpenOptions::new().write(true).open(target)?;
        f.set_len(0)?;
        f.write_all(bytes)?;
        f.sync_all()
    };
    match write() {
        Ok(()) => {
            if let Some(b) = backup {
                let _ = fs::remove_file(b);
            }
            Ok(())
        }
        Err(e) => {
            let restored = (|| -> io::Result<()> {
                let mut f = OpenOptions::new().write(true).open(target)?;
                f.set_len(0)?;
                f.write_all(&old)?;
                f.sync_all()
            })();
            match (restored, backup) {
                (Ok(()), Some(b)) => {
                    let _ = fs::remove_file(b);
                    Err(e)
                }
                (Ok(()), None) => Err(e),
                (Err(_), Some(b)) => Err(io::Error::other(format!("{e}; the old contents are in {}", b.display()))),
                (Err(_), None) => Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxidy-fileio-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::canonicalize(&d).unwrap()
    }

    fn leftovers(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        v.sort();
        v
    }

    // ----- decoding -----

    #[test]
    fn utf8_is_read_as_it_is() {
        let d = decode("héllo\n".as_bytes());
        assert_eq!((d.text.as_str(), d.enc, d.protect.is_none()), ("héllo\n", Encoding::Utf8, true));
    }

    #[test]
    fn a_byte_order_mark_is_kept_out_of_the_text_and_written_back() {
        let bytes = [&[0xEF, 0xBB, 0xBF][..], b"abc"].concat();
        let d = decode(&bytes);
        assert_eq!((d.text.as_str(), d.enc), ("abc", Encoding::Utf8Bom));
        assert_eq!(encode(&d.text, d.enc).unwrap(), bytes);
    }

    #[test]
    fn a_file_that_is_not_utf8_is_read_as_latin1_and_written_back_unchanged() {
        let bytes = vec![b'c', b'a', b'f', 0xE9, b'\n', 0x80, 0xFF, 0x9F];
        let d = decode(&bytes);
        assert_eq!(d.enc, Encoding::Latin1);
        assert!(d.protect.is_none());
        assert_eq!(encode(&d.text, d.enc).unwrap(), bytes);
    }

    #[test]
    fn latin1_refuses_a_character_it_cannot_hold() {
        let e = encode("a→b", Encoding::Latin1).unwrap_err();
        assert!(e.contains("U+2192"), "{e}");
    }

    #[test]
    fn utf16_with_a_mark_round_trips_in_both_orders() {
        for le in [true, false] {
            let mut bytes = if le { vec![0xFF, 0xFE] } else { vec![0xFE, 0xFF] };
            for u in "héy 𝄞\n".encode_utf16() {
                bytes.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
            }
            let d = decode(&bytes);
            assert_eq!(d.text, "héy 𝄞\n");
            assert_eq!(encode(&d.text, d.enc).unwrap(), bytes);
        }
    }

    #[test]
    fn broken_utf16_is_protected_instead_of_guessed() {
        // odd length: cannot be UTF-16, and as Latin-1 it is full of NULs
        let d = decode(&[0xFF, 0xFE, 0x61, 0x00, 0x62]);
        assert!(d.protect.is_some());
        // a lone surrogate
        let d = decode(&[0xFF, 0xFE, 0x00, 0xD8, 0x61, 0x00]);
        assert!(d.protect.is_some());
    }

    #[test]
    fn nul_bytes_mark_a_file_as_binary() {
        let d = decode(b"ab\0cd");
        assert!(d.protect.unwrap().contains("binary"));
    }

    // ----- writing -----

    #[test]
    fn a_write_replaces_the_file_and_leaves_no_temp_file() {
        let d = dir("plain");
        let f = d.join("a.txt");
        fs::write(&f, "old").unwrap();
        write_file(&f, b"new contents", false).unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"new contents");
        assert_eq!(leftovers(&d), ["a.txt"]);
    }

    #[test]
    fn a_new_file_is_created_and_a_missing_directory_is_an_error() {
        let d = dir("new");
        write_file(&d.join("n.txt"), b"x", false).unwrap();
        assert_eq!(fs::read(d.join("n.txt")).unwrap(), b"x");
        let e = write_file(&d.join("nope/n.txt"), b"x", false).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert_eq!(leftovers(&d), ["n.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_mode_of_the_file_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("mode");
        let f = d.join("run.sh");
        fs::write(&f, "old").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o751)).unwrap();
        write_file(&f, b"new", false).unwrap();
        assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o7777, 0o751);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_stays_a_symlink() {
        let d = dir("symlink");
        fs::write(d.join("real.txt"), "old").unwrap();
        std::os::unix::fs::symlink("real.txt", d.join("link.txt")).unwrap();
        write_file(&d.join("link.txt"), b"new", false).unwrap();
        assert!(fs::symlink_metadata(d.join("link.txt")).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(d.join("real.txt")).unwrap(), b"new");
        assert_eq!(leftovers(&d), ["link.txt", "real.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_that_does_not_exist_creates_that_file() {
        let d = dir("dangling");
        std::os::unix::fs::symlink("later.txt", d.join("link.txt")).unwrap();
        write_file(&d.join("link.txt"), b"hi", false).unwrap();
        assert!(fs::symlink_metadata(d.join("link.txt")).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(d.join("later.txt")).unwrap(), b"hi");
    }

    #[cfg(unix)]
    #[test]
    fn a_hard_linked_file_keeps_its_other_names() {
        let d = dir("hard");
        fs::write(d.join("a.txt"), "old").unwrap();
        fs::hard_link(d.join("a.txt"), d.join("b.txt")).unwrap();
        write_file(&d.join("a.txt"), b"new", false).unwrap();
        assert_eq!(fs::read(d.join("b.txt")).unwrap(), b"new");
        assert_eq!(leftovers(&d), ["a.txt", "b.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_file_is_refused_unless_forced() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return; // root can write anything
        }
        let d = dir("ro");
        let f = d.join("ro.txt");
        fs::write(&f, "keep").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o444)).unwrap();
        let e = write_file(&f, b"new", false).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&f).unwrap(), b"keep");
        write_file(&f, b"new", true).unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"new");
        assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o444);
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_that_cannot_be_written_falls_back_to_writing_in_place() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let d = dir("rodir");
        let f = d.join("a.txt");
        fs::write(&f, "old").unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o555)).unwrap();
        let r = write_file(&f, b"new", false);
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        r.unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"new");
        assert_eq!(leftovers(&d), ["a.txt"]);
    }

    #[test]
    fn an_error_before_the_rename_leaves_the_old_file_and_no_temp_file() {
        let d = dir("fail");
        let f = d.join("a.txt");
        fs::write(&f, "old contents").unwrap();
        for stage in [Stage::AfterWrite, Stage::BeforeRename] {
            FAIL_AT.with(|c| c.set(Some((stage, false))));
            let r = write_file(&f, b"new contents that are longer", false);
            FAIL_AT.with(|c| c.set(None));
            assert!(r.is_err(), "{stage:?}");
            assert_eq!(fs::read(&f).unwrap(), b"old contents", "{stage:?}");
            assert_eq!(leftovers(&d), ["a.txt"], "{stage:?}");
        }
    }

    /// A child process that aborts at a stage; the parent checks what is on disk.
    #[test]
    fn a_crash_during_a_write_leaves_the_old_or_the_new_file_never_a_mix() {
        if let Ok(spec) = std::env::var("OXIDY_FILEIO_CHILD") {
            let (path, stage) = spec.split_once('|').unwrap();
            let stage = match stage {
                "after_write" => Stage::AfterWrite,
                "before_rename" => Stage::BeforeRename,
                _ => Stage::AfterRename,
            };
            FAIL_AT.with(|c| c.set(Some((stage, true))));
            let big = vec![b'N'; 1 << 20];
            let _ = write_file(Path::new(path), &big, false);
            std::process::exit(0); // not reached when the failpoint aborts
        }
        let d = dir("crash");
        for (stage, expect_new) in [("after_write", false), ("before_rename", false), ("after_rename", true)] {
            let f = d.join("a.txt");
            fs::write(&f, vec![b'O'; 1 << 20]).unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "fileio::tests::a_crash_during_a_write_leaves_the_old_or_the_new_file_never_a_mix", "--nocapture"])
                .env("OXIDY_FILEIO_CHILD", format!("{}|{}", f.display(), stage))
                .status()
                .unwrap();
            assert!(!status.success(), "the child should have aborted at {stage}");
            let now = fs::read(&f).unwrap();
            let all = |b: u8| now.len() == 1 << 20 && now.iter().all(|x| *x == b);
            assert!(if expect_new { all(b'N') } else { all(b'O') }, "{stage}: file is neither whole old nor whole new");
            // the only thing a crash leaves behind is the temp file
            for name in leftovers(&d) {
                assert!(name == "a.txt" || name.ends_with(".tmp"), "{stage}: unexpected {name}");
            }
            for e in fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p != f {
                    fs::remove_file(p).unwrap();
                }
            }
        }
    }

    #[test]
    fn hashes_differ_for_different_bytes() {
        assert_ne!(hash(b"a"), hash(b"b"));
        assert_eq!(hash(b"same"), hash(b"same"));
    }
}

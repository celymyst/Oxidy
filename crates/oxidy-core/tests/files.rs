//! A file that is opened and written back must keep every byte, and a write must never
//! replace a file that changed under the editor without being told.

use oxidy_core::fileio::{self, Disk, DiskStamp};
use oxidy_core::{Document, SaveError};
use std::fs;
use std::path::{Path, PathBuf};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("oxidy-files-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Opens `bytes` as a file, writes it back, and returns what is on disk afterwards.
fn round_trip(d: &Path, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let f = d.join("t.txt");
    fs::write(&f, bytes).unwrap();
    let mut doc = Document::open(&f).unwrap();
    match doc.save() {
        Ok(()) => Ok(fs::read(&f).unwrap()),
        Err(e) => {
            assert_eq!(fs::read(&f).unwrap(), bytes, "a refused write must not touch the file");
            Err(e.to_string())
        }
    }
}

fn awkward() -> Vec<Vec<u8>> {
    let utf16 = |le: bool, s: &str| {
        let mut v = if le { vec![0xFF, 0xFE] } else { vec![0xFE, 0xFF] };
        for u in s.encode_utf16() {
            v.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
        }
        v
    };
    vec![
        b"".to_vec(),
        b"\n".to_vec(),
        b"\r\n".to_vec(),
        b"\n\n\n".to_vec(),
        b"a".to_vec(),
        b"a\n".to_vec(),
        b"a\r\n".to_vec(),
        b"a\r\nb\r\n".to_vec(),
        b"a\r\nb".to_vec(),
        b"a\r\nb\n".to_vec(),
        b"a\nb\r\n".to_vec(),
        b"a\r\nb\nc\r\n".to_vec(),
        b"\r".to_vec(),
        b"a\rb".to_vec(),
        b"a\r\r\nb".to_vec(),
        b"a\r\nb\r".to_vec(),
        b"\n\r\n".to_vec(),
        b"  trailing space  \n\t\ttabs\n".to_vec(),
        "naïve café 日本語 🎉\n".as_bytes().to_vec(),
        [&[0xEF, 0xBB, 0xBF][..], b"bom\n"].concat(),
        b"caf\xe9 au lait\n\x80\xff".to_vec(),
        utf16(true, "héllo\r\nwörld\r\n"),
        utf16(false, "héllo\nwörld"),
        vec![b'x'; 100_000],
        [vec![b'y'; 50_000], b"\n".to_vec(), vec![b'z'; 50_000]].concat(),
        "\u{feff}inside\n".as_bytes().to_vec(),
        b"\x1b[31mred\x1b[0m\n".to_vec(),
    ]
}

#[test]
fn awkward_files_come_back_byte_for_byte() {
    let d = dir("awkward");
    for bytes in awkward() {
        let shown = String::from_utf8_lossy(&bytes[..bytes.len().min(30)]).to_string();
        assert_eq!(round_trip(&d, &bytes).as_ref(), Ok(&bytes), "{shown:?}");
    }
}

#[test]
fn an_edit_that_is_undone_leaves_the_bytes_alone() {
    let d = dir("undo");
    for bytes in awkward() {
        let f = d.join("t.txt");
        fs::write(&f, &bytes).unwrap();
        let mut doc = Document::open(&f).unwrap();
        if doc.protect.is_some() {
            continue;
        }
        doc.begin_tx(0);
        doc.insert(0, "x");
        doc.commit_tx(0);
        doc.undo();
        assert!(!doc.is_modified());
        doc.save().unwrap();
        assert_eq!(fs::read(&f).unwrap(), bytes);
    }
}

/// A small generator with fixed seeds, so a failure can be replayed.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[test]
fn random_bytes_never_change_on_the_way_through() {
    const PIECES: &[&[u8]] = &[
        b"a", b"b", b" ", b"\t", b"\n", b"\n", b"\r", b"\r\n", b"\r\n", b"\0", b"\xe9", b"\xc3\xa9", b"\xff", b"\x80",
        b"\xef\xbb\xbf", b"\xff\xfe", b"\xfe\xff", "日".as_bytes(), "🎉".as_bytes(), b"\x1b",
    ];
    let mut rng = Lcg(42);
    let mut protected = 0;
    for case in 0..200_000 {
        let n = (rng.next() % 24) as usize;
        let mut bytes = Vec::new();
        for _ in 0..n {
            bytes.extend_from_slice(PIECES[(rng.next() as usize) % PIECES.len()]);
        }
        let doc = Document::from_bytes(&bytes);
        if doc.protect.is_some() {
            protected += 1;
            continue;
        }
        assert_eq!(doc.to_file_bytes().unwrap(), bytes, "case {case}: {bytes:?}");
    }
    assert!(protected > 0, "the generator should have made some binary files");
}

#[test]
fn random_bytes_through_real_files() {
    let d = dir("random-files");
    let mut rng = Lcg(7);
    for case in 0..1500 {
        let n = (rng.next() % 200) as usize;
        let bytes: Vec<u8> = (0..n).map(|_| (rng.next() % 256) as u8).collect();
        match round_trip(&d, &bytes) {
            Ok(back) => assert_eq!(back, bytes, "case {case}"),
            Err(_) => assert!(Document::from_bytes(&bytes).protect.is_some(), "case {case}: refused without a reason"),
        }
    }
}

#[test]
fn a_binary_file_is_read_only_and_cannot_be_saved() {
    let d = dir("binary");
    let f = d.join("b.bin");
    let bytes = b"\x7fELF\x02\x01\0\0\0".to_vec();
    fs::write(&f, &bytes).unwrap();
    let mut doc = Document::open(&f).unwrap();
    assert!(doc.readonly);
    assert!(matches!(doc.save(), Err(SaveError::Protected(_))));
    assert!(matches!(doc.save_force(), Err(SaveError::Protected(_))));
    assert!(matches!(doc.save_as(d.join("copy.bin"), true), Err(SaveError::Protected(_))));
    assert_eq!(fs::read(&f).unwrap(), bytes);
    assert!(!d.join("copy.bin").exists());
}

#[test]
fn a_file_that_changed_on_disk_is_not_overwritten() {
    let d = dir("changed");
    let f = d.join("a.txt");
    fs::write(&f, "one\n").unwrap();
    let mut doc = Document::open(&f).unwrap();
    doc.begin_tx(0);
    doc.insert(0, "mine ");
    doc.commit_tx(0);

    fs::write(&f, "someone else wrote this\n").unwrap();
    assert!(matches!(doc.save(), Err(SaveError::Changed)));
    assert_eq!(fs::read_to_string(&f).unwrap(), "someone else wrote this\n");
    assert!(doc.is_modified(), "a refused save keeps the buffer modified");

    doc.save_force().unwrap();
    assert_eq!(fs::read_to_string(&f).unwrap(), "mine one\n");
    assert!(!doc.is_modified());
    // after a write the buffer knows the new file, so the next plain write is fine
    doc.begin_tx(0);
    doc.insert(0, "again ");
    doc.commit_tx(0);
    doc.save().unwrap();
}

#[test]
fn touching_a_file_without_changing_it_is_not_a_conflict() {
    let d = dir("touch");
    let f = d.join("a.txt");
    fs::write(&f, "same\n").unwrap();
    let mut doc = Document::open(&f).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&f, "same\n").unwrap();
    doc.save().unwrap();
}

#[test]
fn a_file_that_appeared_after_the_buffer_was_made_is_not_overwritten() {
    let d = dir("appeared");
    let f = d.join("new.txt");
    let mut doc = Document::open(&f).unwrap();
    assert_eq!(doc.disk, Disk::Missing);
    fs::write(&f, "already here\n").unwrap();
    doc.begin_tx(0);
    doc.insert(0, "x");
    doc.commit_tx(0);
    assert!(matches!(doc.save(), Err(SaveError::Changed)));
    assert_eq!(fs::read_to_string(&f).unwrap(), "already here\n");
}

#[test]
fn a_file_deleted_behind_the_buffer_can_be_written_again() {
    let d = dir("deleted");
    let f = d.join("a.txt");
    fs::write(&f, "text\n").unwrap();
    let mut doc = Document::open(&f).unwrap();
    fs::remove_file(&f).unwrap();
    doc.save().unwrap();
    assert_eq!(fs::read_to_string(&f).unwrap(), "text\n");
}

#[test]
fn writing_to_another_name_does_not_replace_an_existing_file() {
    let d = dir("saveas");
    fs::write(d.join("a.txt"), "a\n").unwrap();
    fs::write(d.join("b.txt"), "precious\n").unwrap();
    let mut doc = Document::open(d.join("a.txt")).unwrap();
    assert!(matches!(doc.save_as(d.join("b.txt"), false), Err(SaveError::Exists)));
    assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "precious\n");
    doc.save_as(d.join("c.txt"), false).unwrap();
    assert_eq!(fs::read_to_string(d.join("c.txt")).unwrap(), "a\n");
    doc.save_as(d.join("b.txt"), true).unwrap();
    assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "a\n");
}

#[test]
fn a_character_the_encoding_cannot_hold_stops_the_write() {
    let d = dir("latin1");
    let f = d.join("l.txt");
    let bytes = b"caf\xe9\n".to_vec();
    fs::write(&f, &bytes).unwrap();
    let mut doc = Document::open(&f).unwrap();
    assert_eq!(doc.enc, fileio::Encoding::Latin1);
    doc.begin_tx(0);
    doc.insert(0, "→");
    doc.commit_tx(0);
    assert!(matches!(doc.save(), Err(SaveError::Encoding(_))));
    assert_eq!(fs::read(&f).unwrap(), bytes);
    // choosing UTF-8 on purpose converts the file
    doc.enc = fileio::Encoding::Utf8;
    doc.save().unwrap();
    assert_eq!(fs::read_to_string(&f).unwrap(), "→café\n");
}

#[test]
fn a_reload_is_one_undo_step() {
    let d = dir("reload");
    let f = d.join("a.txt");
    fs::write(&f, "one\ntwo\nthree\n").unwrap();
    let mut doc = Document::open(&f).unwrap();
    doc.begin_tx(0);
    doc.insert(0, "my edit ");
    doc.commit_tx(0);
    assert!(doc.is_modified());

    let (bytes, stamp) = fileio::read_with_stamp(&f).unwrap().unwrap();
    assert!(doc.reload_from(&bytes, stamp));
    assert_eq!(doc.to_file_string(), "one\ntwo\nthree\n");
    assert!(!doc.is_modified());

    doc.undo();
    assert_eq!(doc.to_file_string(), "my edit one\ntwo\nthree\n");
    assert!(doc.is_modified(), "undoing the reload brings the edit and the modified state back");
}

#[test]
fn a_reload_of_a_changed_file_picks_up_encoding_and_line_breaks() {
    let d = dir("reload2");
    let f = d.join("a.txt");
    fs::write(&f, "a\nb\n").unwrap();
    let mut doc = Document::open(&f).unwrap();
    assert!(!doc.crlf);
    let new = b"x\r\ny\r\n";
    doc.reload_from(new, DiskStamp::of(new, None));
    assert!(doc.crlf);
    assert_eq!(doc.to_file_bytes().unwrap(), new);
}

#[test]
fn an_empty_file_stays_empty_and_a_single_blank_line_stays_a_line() {
    let d = dir("empty");
    assert_eq!(round_trip(&d, b"").unwrap(), b"");
    assert_eq!(round_trip(&d, b"\n").unwrap(), b"\n");
    // a new buffer that is typed into gets a final newline, like in vim
    let mut doc = Document::new();
    doc.begin_tx(0);
    doc.insert(0, "hi");
    doc.commit_tx(0);
    assert_eq!(doc.to_file_bytes().unwrap(), b"hi\n");
}

#[test]
fn mixed_line_endings_keep_their_carriage_returns_as_text() {
    let doc = Document::from_bytes(b"a\r\nb\nc\r\n");
    assert!(!doc.crlf);
    assert_eq!(doc.text.line_string(0), "a\r");
    assert_eq!(doc.text.line_string(1), "b");
    // all-CRLF is normalised in the buffer and restored on write
    let doc = Document::from_bytes(b"a\r\nb\r\n");
    assert!(doc.crlf);
    assert_eq!(doc.text.line_string(0), "a");
}

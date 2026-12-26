//! Random key sequences against the whole editor, looking for panics and for work that could be lost.
//!
//! `OXIDY_FUZZ_ITERS` sets how many sequences run (default 40). `OXIDY_FUZZ_SEED` picks the start. `OXIDY_FUZZ_ONLY=N` replays iteration N.
//! A failure prints the seed and the steps, so it can be replayed and cut down.

use oxidy_core::recovery::{read_body, Journal};
use oxidy_core::*;
use std::fs;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

/// A clipboard in memory.
#[derive(Default)]
struct Clip(std::cell::RefCell<Option<String>>);

impl Clipboard for Clip {
    fn get(&self) -> Option<String> {
        self.0.borrow().clone()
    }
    fn set(&self, text: &str) {
        *self.0.borrow_mut() = Some(text.to_string());
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545F4914F6CDD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

#[derive(Clone, Debug)]
enum Step {
    Keys(String),
    /// Another program writes the file.
    External(PathBuf, Vec<u8>),
    /// What the app does between keys: look at the disk, copy unsaved buffers.
    Tick,
    Flush,
    Paste(String),
    /// A completion menu with one snippet, accepted at once when Insert mode allows it.
    Snippet(String),
    /// The host finishes formatting for a write that waits for it.
    Finish,
}

const NORMAL: &[&str] = &[
    "h", "j", "k", "l", "w", "b", "e", "W", "B", "E", "0", "^", "$", "gg", "G", "{", "}", "(", ")", "%", "fa", "te", "Fe", "To", ";", ",", "*", "#",
    "n", "N", "x", "X", "dd", "dw", "d$", "d0", "dap", "di(", "da\"", "dit", "dat", "cw", "cc", "ciw", "ci\"", "c$", "yy", "yw", "yiw", "p", "P", "u",
    "<C-r>", ".", "~", "J", "gJ", "r", "s", "S", "C", "D", "Y", "o", "O", "a", "A", "i", "I", "v", "V", "<C-v>", ">>", "<<", "==", "gu", "gU", "g~",
    "guu", "gUU", "gv", "o", "zz", "zt", "zb", "<C-d>", "<C-u>", "<C-f>", "<C-b>", "<C-e>", "<C-y>", "<C-o>", "<C-i>", "<C-a>", "<C-x>", "qa", "q",
    "@a", "@@", "ma", "'a", "`a", "mb", "'b", "``", "''", "\"ayy", "\"ap", "\"_dd", "\"Ayw", "\"0p", "gi", "gf", "ga", "g;", "g,", "<C-n>", "<C-n><C-n>",
    "<C-w>v", "<C-w>s", "<C-w>w", "<C-w>c", "<C-w>o", "<C-w>h", "<C-w>l", "<C-w>j", "<C-w>k", "ZZ", "&", "g&", "gp", "gP", "]p", "[p", "iw", "aw",
    "ip", "ap", "i(", "a(", "i{", "a{", "i[", "a[", "i<", "a<", "it", "at", "is", "as", "i\"", "a\"", "i'", "a'", "i`", "a`", "1", "2", "3", "5", "9",
    "10", "99", "<Esc>", "<Esc><Esc>", "<CR>", "<BS>", "<Tab>", "<Del>", "<Left>", "<Right>", "<Up>", "<Down>", "<Home>", "<End>", "<PageUp>",
    "<PageDown>", "<C-w>", "<C-u>", "<C-h>", "<C-v>", "<C-g>", "<C-l>", "<C-c>", "<C-z>", "<C-k>", "<C-j>", "<C-m>", "<C-t>", "<C-p>",
    " ", "é", "日", "😀", "\t", "ab", "cd", "foo", "(", ")", "{", "}", "[", "]", "\"", "'", "<", ">", "/", "?", ":", ";", "!", "@", "#", "$", "%", "^",
    "&", "*", "-", "_", "+", "=", "|", "\\", "~", "`",
    "<S-Tab>", "<Tab>", "<S-Tab><S-Tab>", "<A-n>", "<C-Down>", "<C-Up>", "<A-n>cwX<Esc>", "<C-n>yiw", "<C-n>yiwp", "d/a<CR>", "d?e<CR>", "c/o<CR>x<Esc>", "y/a<CR>", ".", "2d/e<CR>",
    "jk", "gx", "Q", " xd", "jjk", "gj", "Qjk", "ijk", "ajk<Esc>", "vx", "vjx", "Vx", "<C-v>jx",
    "\"+yy", "\"+yiw", "\"+p", "\"*P", "\"+dd", "yis", "dis", "das", "cis", "cit", "vit", "vat", "d2it", "d2as", "'a", "`a", "ma",
];

/// Snippet sources for the completion menu.
const SNIPPETS: &[&str] = &[
    "fn ${1:name}(${2:args}) {\n\t$0\n}",
    "${1:x} = $1;",
    "$1 and ${1:y}",
    "${1|a,b,c|} ${2:z}$0",
    "${1:foo ${2:bar}} $2",
    "$TM_FILENAME ${UNKNOWN:fallback} $1",
    "${1",
    "$",
    "${3:c}${2:b}${1:a}",
    "\n\n$1\n",
    "日本語${1:é}😀$1",
    "",
];

/// Text that arrives as one paste.
const PASTES: &[&str] = &["x", "one\ntwo\n", "a\r\nb\r\n", "  indented\n    more", "日本語 😀", "\n", "", "{\n\tfoo\n}", "\u{0}\u{7f}"];

const SEARCH: &[&str] = &[
    "/a<CR>", "/\\w\\+<CR>", "?e<CR>", "/[<CR>", "/\\(<CR>", "/\\v(a|b)+<CR>", "/^<CR>", "/$<CR>", "/\\n<CR>", "/.*<CR>", "/\\%V<CR>", "/\\zs<CR>",
    "/é<CR>", "/日<CR>", "/\\cFOO<CR>", "/a\\{2,}<CR>", "/<CR>", "/*<CR>", "/\\<CR>", "/\\{<CR>",
];

const EX: &[&str] = &[
    ":cursors \\w\\+<CR>", ":cursors a<CR>", ":cursors<CR>", ":set clipboard=unnamed<CR>", ":set clipboard=<CR>", ":s/a/b/g<CR>", ":%s/\\s\\+$//e<CR>", ":%s/\\(.\\)/\\1\\1/g<CR>", ":%s/$/!/<CR>", ":%s/^/> /<CR>", ":s/./\\r/g<CR>", ":%s/\\n//<CR>", ":%s/e/&&/g<CR>",
    ":s/\\v(\\w+) (\\w+)/\\2 \\1/<CR>", ":s//x/<CR>", ":%s/a*/-/g<CR>", ":%s/[/x/<CR>", ":g/e/d<CR>", ":g/a/normal Ax<CR>", ":v/a/d<CR>", ":g/^/m0<CR>",
    ":g/./t.<CR>", ":%normal Ax<CR>", ":%normal dd<CR>", ":1,3d<CR>", ":2,5>><CR>", ":1,$<<CR>", ":m0<CR>", ":m$<CR>", ":t.<CR>", ":t0<CR>", ":%j<CR>",
    ":1,2j!<CR>", ":sort<CR>", ":sort!<CR>", ":sort u<CR>", ":%d<CR>", ":%y<CR>", ":put<CR>", ":0put<CR>", ":$put<CR>", ":3<CR>", ":$<CR>", ":999<CR>",
    ":-1<CR>", ":+1<CR>", ":'a<CR>", ":'<,'>d<CR>", ":'<,'>s/a/b/<CR>", ":undo<CR>", ":redo<CR>", ":earlier 3<CR>", ":later 2<CR>", ":undo 0<CR>",
    ":undolist<CR>", ":noh<CR>", ":marks<CR>", ":reg<CR>", ":jumps<CR>", ":changes<CR>", ":set tw=3<CR>", ":set sw=0<CR>", ":set ts=1<CR>",
    ":set nonumber<CR>", ":set rnu<CR>", ":set nowrap<CR>", ":set wrap<CR>", ":set list<CR>", ":set ic<CR>", ":set noic<CR>", ":set ff=dos<CR>",
    ":set ff=unix<CR>", ":set fenc=latin1<CR>", ":set fenc=utf-8<CR>", ":set fenc=utf-16le<CR>", ":set bomb<CR>", ":set nobomb<CR>", ":set bogus<CR>",
    ":bn<CR>", ":bp<CR>", ":b1<CR>", ":b2<CR>", ":b9<CR>", ":ls<CR>", ":sp<CR>", ":vs<CR>", ":only<CR>", ":close<CR>", ":enew<CR>", ":bd<CR>", ":bd!<CR>",
    ":e!<CR>", ":w<CR>", ":w!<CR>", ":wa<CR>", ":wa!<CR>", ":update<CR>", ":x<CR>", ":q<CR>", ":q!<CR>", ":qa<CR>", ":qa!<CR>", ":wq<CR>", ":recover<CR>",
    ":recover 1<CR>", ":recover 7<CR>", ":recover clean<CR>", ":oil<CR>", ":tree<CR>", ":diag<CR>", ":dnext<CR>", ":cn<CR>", ":cp<CR>", ":nosuchcmd<CR>",
    ":<CR>", ":<Esc>", ":<BS><BS><BS>", ":s<CR>", ":g<CR>", ":%s<CR>", ":,<CR>", ":'<CR>", ":%normal<CR>", ":normal<CR>", ":1,2,3d<CR>", ":5,1d<CR>",
    ":0d<CR>", ":%s/x/y/z<CR>", ":%s/(/x/<CR>",
];

/// Commands that name files get an absolute path, so nothing is written outside the sandbox.
fn file_commands(root: &Path) -> Vec<String> {
    let mut v = Vec::new();
    for f in ["a.txt", "b.rs", "crlf.txt", "empty.txt", "latin1.txt", "new.txt", "sub/deep.txt", "mixed.txt"] {
        let p = root.join(f).display().to_string();
        v.push(format!(":e {p}<CR>"));
        v.push(format!(":w {p}<CR>"));
        v.push(format!(":w! {p}<CR>"));
        v.push(format!(":sp {p}<CR>"));
        v.push(format!(":saveas {p}<CR>"));
        v.push(format!(":r {p}<CR>"));
    }
    v
}

fn make_files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("a.txt", "hello world\nfoo bar (baz) \"quoted\"\n\n  indented line\nlast line without much\n".into()),
        ("b.rs", "fn main() {\n    let x = vec![1, 2, 3];\n    println!(\"{}\", x[0]);\n}\n".into()),
        ("crlf.txt", "one\r\ntwo\r\nthree\r\n".into()),
        ("empty.txt", Vec::new()),
        ("latin1.txt", b"caf\xe9 cr\xe8me\nna\xefve\n".to_vec()),
        ("mixed.txt", b"unix\nwindows\r\nlone\rcr\nno final newline".to_vec()),
        ("uni.txt", "héllo wörld 日本語 😀 \u{200d}e\u{301}\n\ttab\ttab\n".into()),
        ("no_newline.txt", b"just one line".to_vec()),
        ("blank.txt", b"\n".to_vec()),
        ("bin.dat", vec![0, 1, 2, 255, 254, 0, 10, 13, 0]),
        ("sub/deep.txt", "deep\n".into()),
    ];
    let mut out = Vec::new();
    for (name, bytes) in files {
        let p = root.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, &bytes).unwrap();
        out.push((p, bytes));
    }
    out
}

fn gen_steps(rng: &mut Rng, root: &Path, files: &[(PathBuf, Vec<u8>)], with_external: bool) -> Vec<Step> {
    let named = file_commands(root);
    let len = 40 + rng.below(160);
    let mut steps = Vec::with_capacity(len);
    // start with some files open
    for (p, _) in files.iter().take(1 + rng.below(4)) {
        steps.push(Step::Keys(format!(":e {}<CR>", p.display())));
    }
    for _ in 0..len {
        let r = rng.below(100);
        let step = match r {
            0..=54 => {
                let mut s = String::new();
                for _ in 0..1 + rng.below(4) {
                    s.push_str(rng.pick(NORMAL));
                }
                Step::Keys(s)
            }
            55..=64 => Step::Keys(rng.pick(SEARCH).to_string()),
            65..=82 => Step::Keys(rng.pick(EX).to_string()),
            83..=88 => Step::Keys(rng.pick(&named).clone()),
            89..=90 => Step::Tick,
            91 => Step::Paste(rng.pick(PASTES).to_string()),
            92 => Step::Snippet(rng.pick(SNIPPETS).to_string()),
            93..=94 => Step::Flush,
            95 => Step::Finish,
            _ if with_external => {
                let (p, _) = rng.pick(files);
                let body: Vec<u8> = match rng.below(4) {
                    0 => b"changed by someone else\n".to_vec(),
                    1 => Vec::new(),
                    2 => b"x\r\ny\r\n".to_vec(),
                    _ => vec![0, 159, 146, 150],
                };
                Step::External(p.clone(), body)
            }
            _ => Step::Keys("<Esc>".into()),
        };
        steps.push(step);
    }
    // sometimes end in the middle of something
    if rng.below(3) == 0 {
        steps.push(Step::Keys(rng.pick(NORMAL).to_string()));
    }
    steps
}

fn run(e: &mut Editor, step: &Step) {
    match step {
        Step::Keys(k) => e.feed_keys(k),
        Step::External(p, b) => {
            let _ = fs::write(p, b);
        }
        Step::Tick => {
            let _ = e.check_disk_now();
            e.journal_tick();
        }
        Step::Flush => e.journal_flush(),
        Step::Finish => e.finish_format_save(),
        Step::Paste(t) => e.paste_text(t),
        Step::Snippet(src) => {
            if e.mode() == Mode::Normal {
                e.feed_keys("i");
            }
            let doc = e.docs.iter().position(|d| std::ptr::eq(d, e.doc()));
            if let Some(doc) = doc {
                let line = e.cursor_pos().line;
                // edits that come with the item, from the snippet's length: none, a range that may
                // run off the end, an insert at the top, or a deletion across two lines
                let n = src.len();
                let at = |line: usize, col: usize| Pos { line, col };
                let extra = match n % 4 {
                    0 => Vec::new(),
                    1 => vec![EditAt { start: at(n % 6, n % 9), end: at(n % 6 + n % 3, (n * 3) % 11), text: "x\n".into() }],
                    2 => vec![EditAt { start: at(0, 0), end: at(0, 0), text: "import\n".into() }],
                    _ => vec![EditAt { start: at(0, 0), end: at(1, 5), text: String::new() }],
                };
                let item = MenuItem { label: "s".into(), detail: String::new(), kind: 's', insert: src.clone(), filter: "s".into(), snippet: true, start: None, extra };
                e.set_completion(doc, line, vec![item]);
                e.feed_keys("<Tab>");
            }
        }
    }
}

fn describe(steps: &[Step], upto: usize) -> String {
    steps
        .iter()
        .take(upto + 1)
        .map(|s| match s {
            Step::Keys(k) => format!("keys {k:?}"),
            Step::External(p, b) => format!("external {} {:?}", p.file_name().unwrap().to_string_lossy(), String::from_utf8_lossy(b)),
            Step::Tick => "tick".into(),
            Step::Flush => "flush".into(),
            Step::Finish => "finish format".into(),
            Step::Paste(t) => format!("paste {t:?}"),
            Step::Snippet(t) => format!("snippet {t:?}"),
        })
        .collect::<Vec<_>>()
        .join("\n  ")
}

struct Unsaved {
    path: Option<PathBuf>,
    bytes: Vec<u8>,
}

/// An unmodified buffer is exactly what is on disk, when this editor is the only writer.
fn saved_means_saved(e: &mut Editor) -> Option<String> {
    // the app looks at the disk every frame, and right after its own writes
    e.check_disk();
    for d in &e.docs {
        if !matches!(d.kind, DocKind::File) || d.protect.is_some() || d.is_modified() || d.conflict {
            continue;
        }
        let Some(p) = &d.path else { continue };
        let Ok(disk) = fs::read(p) else { continue };
        if let Ok(mine) = d.to_file_bytes() {
            if mine != disk {
                return Some(format!(
                    "{} is shown as saved, but differs from the disk: buffer {:?}, disk {:?}",
                    p.display(),
                    String::from_utf8_lossy(&mine),
                    String::from_utf8_lossy(&disk)
                ));
            }
        }
    }
    None
}

/// Copies what the journal must hold if the process died right now.
fn unsaved_now(e: &mut Editor) -> Vec<Unsaved> {
    e.journal_flush();
    e.docs
        .iter()
        .filter(|d| d.needs_journal())
        .filter_map(|d| d.to_file_bytes().ok().map(|bytes| Unsaved { path: d.path.as_ref().map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone())), bytes }))
        .collect()
}

/// After the session ended without a clean exit, every unsaved buffer must come back byte for byte.
fn recoverable(expected: &[Unsaved], state: &Path) -> Option<String> {
    if expected.is_empty() {
        return None;
    }
    let j = match Journal::open(state) {
        Ok(j) => j,
        Err(e) => return Some(format!("could not open the journal: {e}")),
    };
    let found: Vec<(Option<PathBuf>, Vec<u8>)> = j.scan().iter().filter_map(|f| read_body(f).ok().map(|b| (f.path.clone(), b))).collect();
    for u in expected {
        if !found.iter().any(|(p, b)| *p == u.path && *b == u.bytes) {
            return Some(format!(
                "unsaved buffer {:?} ({:?}) has no matching copy; the journal holds {} entr{}",
                u.path,
                String::from_utf8_lossy(&u.bytes),
                found.len(),
                if found.len() == 1 { "y" } else { "ies" }
            ));
        }
    }
    None
}

/// Runs one sequence in a fresh sandbox. None when every rule held.
fn run_sequence(base: &Path, steps: &[Step], with_external: bool) -> Option<String> {
    // the same directory every time, so the absolute paths inside the steps stay valid
    let root = base.join("sb");
    // outside the project: Oil and `:e!` can rename anything inside it
    let state = base.join("state");
    let _ = fs::remove_dir_all(&state);
    let _ = fs::remove_dir_all(&root);
    let files = make_files(&root);
    let _ = &files;

    let mut e = Editor::new();
    e.set_clipboard(Box::new(Clip::default()));
    e.set_project_root(root.clone());
    e.set_area(24, 80);
    e.enable_journal(&state).unwrap();
    // what a config adds: maps, a leader entry, per-language settings, and a server that formats
    let mut b = Bindings::default();
    b.add_map(MapMode::Insert, "jk", "<Esc>").unwrap();
    b.add_map(MapMode::Normal, "gx", "ddp").unwrap();
    b.add_map(MapMode::Normal, "Q", "@a").unwrap();
    b.add_map(MapMode::Visual, "x", "d").unwrap();
    b.add_group(&['x'], "extra").unwrap();
    b.add_leader(&['x', 'd'], "delete line", ":d").unwrap();
    e.set_bindings(&b);
    let mut langs = LangOpts::new();
    langs.insert("rs".into(), LocalOpts { tab_width: Some(3), shift_width: Some(3), expand_tab: Some(false), format_on_save: Some(true), ..Default::default() });
    langs.insert("txt".into(), LocalOpts { tab_width: Some(8), expand_tab: Some(true), ..Default::default() });
    e.set_lang_opts(langs);
    e.set_assist(true);

    let mut at = 0usize;
    let ran = catch_unwind(AssertUnwindSafe(|| {
        for (n, s) in steps.iter().enumerate() {
            at = n;
            run(&mut e, s);
        }
    }));
    let verdict = match ran {
        Err(p) => {
            let msg = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            Some(format!("PANIC: {msg}\n  {}", describe(&steps, at)))
        }
        Ok(()) => {
            let checked = catch_unwind(AssertUnwindSafe(|| {
                if !with_external {
                    if let Some(why) = saved_means_saved(&mut e) {
                        return Some(why);
                    }
                }
                let expected = unsaved_now(&mut e);
                // the process "dies" here: the session's lock is released, its copies stay
                drop(std::mem::replace(&mut e, Editor::new()));
                recoverable(&expected, &state)
            }));
            match checked {
                Ok(None) => None,
                Ok(Some(why)) => Some(format!("BROKEN: {why}\n  {}", describe(&steps, steps.len().saturating_sub(1)))),
                Err(_) => Some(format!("PANIC while checking\n  {}", describe(&steps, steps.len().saturating_sub(1)))),
            }
        }
    };
    drop(e);
    let _ = fs::remove_dir_all(&root);
    verdict
}

/// Drops steps one at a time while the same kind of failure remains.
fn minimize(base: &Path, steps: Vec<Step>, with_external: bool) -> Vec<Step> {
    let kind = |r: &Option<String>| r.as_ref().map(|s| s.split(':').next().unwrap_or("").to_string());
    let want = kind(&run_sequence(base, &steps, with_external));
    let mut cur = steps;
    let mut k = 0;
    while k < cur.len() {
        let mut trial = cur.clone();
        trial.remove(k);
        if want.is_some() && kind(&run_sequence(base, &trial, with_external)) == want {
            cur = trial;
        } else {
            k += 1;
        }
    }
    cur
}

#[test]
fn random_input_never_panics_and_never_loses_work() {
    let iters: usize = std::env::var("OXIDY_FUZZ_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(40);
    let seed0: u64 = std::env::var("OXIDY_FUZZ_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(0x9E3779B97F4A7C15);
    // replays one iteration of an earlier run
    let only: Option<usize> = std::env::var("OXIDY_FUZZ_ONLY").ok().and_then(|v| v.parse().ok());
    let shrink = std::env::var("OXIDY_FUZZ_MIN").is_ok();
    let base = std::env::temp_dir().join(format!("oxidy-fuzz-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    // files named with a relative path land here, not in the repository
    std::env::set_current_dir(&base).unwrap();

    let old_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));

    let mut failures: Vec<String> = Vec::new();
    for i in 0..iters {
        if only.is_some_and(|o| o != i) {
            continue;
        }
        let seed = seed0.wrapping_add(i as u64).wrapping_mul(0xD6E8FEB86659FD93) | 1;
        let mut rng = Rng(seed);
        let with_external = i % 3 == 0;
        let root = base.join("sb");
        let _ = fs::remove_dir_all(&root);
        let files = make_files(&root);
        let mut steps = gen_steps(&mut rng, &root, &files, with_external);

        if let Some(why) = run_sequence(&base, &steps, with_external) {
            if shrink {
                steps = minimize(&base, steps, with_external);
            }
            let why = if shrink { run_sequence(&base, &steps, with_external).unwrap_or(why) } else { why };
            failures.push(format!("seed {seed} (iteration {i}): {why}"));
            if failures.len() >= 5 {
                break;
            }
        }
    }
    std::panic::set_hook(old_hook);
    let _ = fs::remove_dir_all(&base);
    assert!(failures.is_empty(), "{} failure(s):\n{}", failures.len(), failures.join("\n\n"));
}

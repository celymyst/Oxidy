//! Ex commands that run other programs: `compile`, `grep`, and the git
//! views. Output goes to buffers in the core, which handles jumping to a
//! location and reading it back.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::Instant;

use oxidy_core::OutKind;

use crate::core::editor::Editor;

/// Output past this many lines is dropped, so a runaway command cannot fill memory.
const MAX_LINES: usize = 20_000;
/// Lines taken from a running command per frame.
const LINES_PER_POLL: usize = 4_000;

enum Msg {
    Line(String),
    Eof,
}

struct Job {
    label: &'static str,
    /// What the message line calls it: `compile`, `grep`.
    name: &'static str,
    child: Child,
    rx: Receiver<Msg>,
    open_streams: usize,
    started: Instant,
    lines: usize,
    dropped: bool,
}

impl Job {
    fn stop(&mut self) {
        // the shell starts the real program, so the whole group gets the signal
        let _ = Command::new("kill")
            .args(["-TERM", "--", &format!("-{}", self.child.id())])
            .stderr(Stdio::null())
            .status();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            self.stop();
        }
    }
}

#[derive(Default)]
pub struct Ide {
    job: Option<Job>,
    last_compile: Option<String>,
    last_grep: Option<String>,
}

fn pump<R: Read + Send + 'static>(stream: R, tx: std::sync::mpsc::Sender<Msg>) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf).trim_end_matches(['\n', '\r']).to_string();
                    if tx.send(Msg::Line(line)).is_err() {
                        return;
                    }
                }
            }
        }
        let _ = tx.send(Msg::Eof);
    });
}

fn spawn(program: &str, args: &[String], cwd: &Path) -> std::io::Result<(Child, Receiver<Msg>)> {
    use std::os::unix::process::CommandExt;
    let mut child = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let (tx, rx) = channel();
    pump(child.stdout.take().expect("piped stdout"), tx.clone());
    pump(child.stderr.take().expect("piped stderr"), tx);
    Ok((child, rx))
}

/// The command `:compile` runs when it has no argument and nothing ran before.
pub fn default_compile(root: &Path) -> Option<&'static str> {
    let has = |f: &str| root.join(f).exists();
    if has("Cargo.toml") {
        Some("cargo build")
    } else if has("package.json") {
        Some("npm run build")
    } else if has("go.mod") {
        Some("go build ./...")
    } else if has("Makefile") || has("makefile") {
        Some("make")
    } else if has("CMakeLists.txt") {
        Some("cmake --build build")
    } else {
        None
    }
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git").arg("-C").arg(root).args(args).output().map_err(|e| format!("git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("git failed");
        Err(first.trim().to_string())
    }
}

impl Ide {
    /// Runs the command if it is one of ours. Returns false for other names.
    /// `rest` is everything after the command name, as typed.
    pub fn handle(&mut self, name: &str, rest: &str, editor: &mut Editor) -> bool {
        let root: PathBuf = editor.core.tree.root.clone();
        let rest = rest.trim();
        match name {
            "compile" | "make" => self.compile(rest, &root, editor),
            "grep" | "rg" => self.grep(rest, &root, editor),
            "gstatus" => self.git_status(&root, editor),
            "gdiff" => self.git_diff(&root, editor),
            "gbranch" => self.git_branch(rest, &root, editor),
            _ => return false,
        }
        true
    }

    fn start(&mut self, editor: &mut Editor, name: &'static str, label: &'static str, program: &str, args: Vec<String>, root: &Path, header: String, rerun: &str, focus: bool) {
        // a new job replaces a running one
        self.job = None;
        let (child, rx) = match spawn(program, &args, root) {
            Ok(x) => x,
            Err(e) => {
                editor.core.report_error(format!("{name}: could not start {program}: {e}"));
                return;
            }
        };
        let before = editor.core.window(editor.core.active_window()).doc;
        editor.core.show_output(label, OutKind::Locations, Some(rerun), &header);
        if !focus {
            // the window that held the code moved when the output opened below it
            let n = editor.core.geometry().panes.len();
            if let Some(w) = (0..n).find(|w| editor.core.window(*w).doc == before) {
                editor.core.focus_window(w);
            }
        }
        editor.core.set_message(format!("{name}: running"));
        self.job = Some(Job { label, name, child, rx, open_streams: 2, started: Instant::now(), lines: 0, dropped: false });
    }

    fn compile(&mut self, rest: &str, root: &Path, editor: &mut Editor) {
        let cmd = if !rest.is_empty() {
            rest.to_string()
        } else if let Some(c) = &self.last_compile {
            c.clone()
        } else if let Some(c) = default_compile(root) {
            c.to_string()
        } else {
            editor.core.report_error("compile: no command given and no build file found. Try :compile make");
            return;
        };
        self.last_compile = Some(cmd.clone());
        let header = format!("$ {cmd}\n");
        self.start(editor, "compile", "*compile*", "sh", vec!["-c".into(), cmd], root, header, "compile", false);
    }

    fn grep(&mut self, rest: &str, root: &Path, editor: &mut Editor) {
        let pattern = if !rest.is_empty() { rest.to_string() } else if let Some(p) = &self.last_grep { p.clone() } else {
            editor.core.report_error("grep: give a pattern, like :grep TODO");
            return;
        };
        self.last_grep = Some(pattern.clone());
        let has_rg = Command::new("rg").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
        let (program, args) = if has_rg {
            ("rg", vec!["--vimgrep".to_string(), "--smart-case".into(), "--no-heading".into(), "-e".into(), pattern.clone()])
        } else {
            (
                "grep",
                vec![
                    "-rnI".to_string(),
                    "--exclude-dir=.git".into(),
                    "--exclude-dir=target".into(),
                    "--exclude-dir=node_modules".into(),
                    "-e".into(),
                    pattern.clone(),
                    ".".into(),
                ],
            )
        };
        let header = format!("$ {program} {pattern}\n");
        self.start(editor, "grep", "*grep*", program, args, root, header, "grep", true);
    }

    fn git_status(&mut self, root: &Path, editor: &mut Editor) {
        match git(root, &["status", "--short", "--branch"]) {
            Ok(out) => editor.core.show_output("*git status*", OutKind::GitStatus, Some("gstatus"), &out),
            Err(e) => editor.core.report_error(format!("gstatus: {e}")),
        }
    }

    fn git_diff(&mut self, root: &Path, editor: &mut Editor) {
        let file = editor.core.doc().path.clone().and_then(|p| {
            let abs = p.canonicalize().unwrap_or(p);
            abs.strip_prefix(root.canonicalize().unwrap_or_else(|_| root.to_path_buf())).ok().map(|r| r.to_string_lossy().to_string())
        });
        let mut args = vec!["diff", "--no-color"];
        if let Some(f) = &file {
            args.push("--");
            args.push(f);
        }
        match git(root, &args) {
            Ok(out) if out.trim().is_empty() => editor.core.set_message("gdiff: no changes"),
            Ok(out) => editor.core.show_output("*git diff*", OutKind::Plain, Some("gdiff"), &out),
            Err(e) => editor.core.report_error(format!("gdiff: {e}")),
        }
    }

    fn git_branch(&mut self, name: &str, root: &Path, editor: &mut Editor) {
        if name.is_empty() {
            match git(root, &["branch", "--no-color"]) {
                Ok(out) => editor.core.show_output("*git branch*", OutKind::Branches, Some("gbranch"), &out),
                Err(e) => editor.core.report_error(format!("gbranch: {e}")),
            }
            return;
        }
        match git(root, &["switch", name]) {
            Ok(_) => {
                let n = editor.core.reload_clean_buffers();
                editor.core.tree.refresh();
                editor.refresh_branch();
                editor.core.set_message(format!("on {name}, {n} buffer(s) reloaded"));
                // an open branch list shows the old marker
                if editor.core.output_text("*git branch*").is_some() {
                    if let Ok(out) = git(root, &["branch", "--no-color"]) {
                        let before = editor.core.active_window();
                        editor.core.show_output("*git branch*", OutKind::Branches, Some("gbranch"), &out);
                        editor.core.focus_window(before);
                    }
                }
            }
            Err(e) => editor.core.report_error(format!("gbranch: {e}")),
        }
    }

    /// Moves a running command's output into its buffer. Call once per frame.
    /// True when output arrived or the command ended, so the screen needs a redraw.
    pub fn poll(&mut self, editor: &mut Editor) -> bool {
        let Some(job) = self.job.as_mut() else { return false };
        let mut text = String::new();
        let mut taken = 0;
        while taken < LINES_PER_POLL {
            match job.rx.try_recv() {
                Ok(Msg::Line(l)) => {
                    taken += 1;
                    job.lines += 1;
                    if job.lines <= MAX_LINES {
                        text.push_str(&l);
                        text.push('\n');
                    } else if !job.dropped {
                        job.dropped = true;
                        text.push_str("[output cut off here]\n");
                    }
                }
                Ok(Msg::Eof) => job.open_streams -= 1,
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        let got_output = !text.is_empty();
        if got_output {
            editor.core.append_output(job.label, &text);
        }
        if job.open_streams > 0 {
            return got_output;
        }
        let mut job = self.job.take().expect("job present");
        let code = job.child.wait().ok().and_then(|s| s.code());
        let secs = job.started.elapsed().as_secs_f32();
        let summary = match (job.name, code) {
            ("grep", Some(0)) | ("grep", Some(1)) => format!("grep: {} match(es)", job.lines),
            (name, Some(0)) => format!("{name}: finished ({secs:.1}s)"),
            (name, Some(c)) => format!("{name}: exit {c} ({secs:.1}s)"),
            (name, None) => format!("{name}: stopped ({secs:.1}s)"),
        };
        editor.core.append_output(job.label, &format!("[{}]", summary.splitn(2, ": ").nth(1).unwrap_or(&summary)));
        if job.name == "grep" {
            editor.core.cursor_to_first_location(job.label);
        }
        let failed = !matches!((job.name, code), (_, Some(0)) | ("grep", Some(1)));
        if failed {
            editor.core.report_error(summary);
        } else {
            editor.core.set_message(summary);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn editor_in(root: &Path) -> Editor {
        let (tx, _rx) = channel();
        let mut e = Editor::new(tx);
        e.core.set_project_root(root.to_path_buf());
        e.core.set_area(30, 100);
        e
    }

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("oxidy-host-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn wait(ide: &mut Ide, e: &mut Editor) {
        for _ in 0..500 {
            ide.poll(e);
            if ide.job.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("job did not finish");
    }

    #[test]
    fn compile_collects_output_and_reports_failure() {
        let dir = temp("compile");
        let mut e = editor_in(&dir);
        let mut ide = Ide::default();
        assert!(ide.handle("compile", "echo out; echo 'warning: x' 1>&2; echo '  --> a.rs:3:4'; exit 3", &mut e));
        wait(&mut ide, &mut e);
        let text = e.core.output_text("*compile*").unwrap();
        assert!(text.starts_with("$ echo out;"), "{text}");
        assert!(text.contains("\nout\n"), "{text}");
        assert!(text.contains("warning: x"), "{text}");
        assert!(text.contains("  --> a.rs:3:4"), "{text}");
        assert!(text.trim_end().ends_with("[exit 3 (0.0s)]") || text.contains("[exit 3"), "{text}");
        assert!(e.core.echo().error, "{:?}", e.core.echo());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn compile_success_is_a_plain_message() {
        let dir = temp("compile-ok");
        let mut e = editor_in(&dir);
        let mut ide = Ide::default();
        ide.handle("compile", "true", &mut e);
        wait(&mut ide, &mut e);
        assert!(!e.core.echo().error);
        assert!(e.core.echo().text.starts_with("compile: finished"), "{}", e.core.echo().text);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn compile_keeps_focus_in_the_code_window() {
        let dir = temp("compile-focus");
        std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
        let mut e = editor_in(&dir);
        e.core.open(dir.join("a.txt")).unwrap();
        let mut ide = Ide::default();
        ide.handle("compile", "true", &mut e);
        assert_eq!(e.core.doc().name(), "a.txt");
        assert_eq!(e.core.geometry().panes.len(), 2);
        wait(&mut ide, &mut e);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_compile_stops_the_old_one() {
        let dir = temp("compile-replace");
        let mut e = editor_in(&dir);
        let mut ide = Ide::default();
        ide.handle("compile", "sleep 30", &mut e);
        ide.handle("compile", "echo second", &mut e);
        wait(&mut ide, &mut e);
        assert!(e.core.output_text("*compile*").unwrap().contains("second"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn grep_lists_matches_and_enter_jumps() {
        let dir = temp("grep");
        std::fs::write(dir.join("a.txt"), "one\nneedle here\nthree\n").unwrap();
        let mut e = editor_in(&dir);
        let mut ide = Ide::default();
        ide.handle("grep", "needle", &mut e);
        wait(&mut ide, &mut e);
        let text = e.core.output_text("*grep*").unwrap();
        assert!(text.contains("a.txt:2:"), "{text}");
        assert_eq!(e.core.echo().text, "grep: 1 match(es)");
        // the cursor waits on the first hit
        e.core.feed_keys("<CR>");
        assert_eq!(e.core.doc().name(), "a.txt", "{:?} / {}", e.core.echo(), e.core.output_text("*grep*").unwrap());
        assert_eq!(e.core.cursor_pos().line, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn grep_with_no_hits_is_not_an_error() {
        let dir = temp("grep-none");
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        let mut e = editor_in(&dir);
        let mut ide = Ide::default();
        ide.handle("grep", "zzzz", &mut e);
        wait(&mut ide, &mut e);
        assert!(!e.core.echo().error, "{:?}", e.core.echo());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn default_compile_follows_the_build_file() {
        let dir = temp("default");
        assert_eq!(default_compile(&dir), None);
        std::fs::write(dir.join("Makefile"), "").unwrap();
        assert_eq!(default_compile(&dir), Some("make"));
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        assert_eq!(default_compile(&dir), Some("cargo build"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn compile_without_anything_to_run_says_so() {
        let dir = temp("nothing");
        let mut e = editor_in(&dir);
        let mut ide = Ide::default();
        ide.handle("compile", "", &mut e);
        assert!(e.core.echo().error);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn sh(dir: &Path, cmd: &str) {
        let ok = Command::new("sh").arg("-c").arg(cmd).current_dir(dir).status().unwrap().success();
        assert!(ok, "{cmd}");
    }

    fn repo(name: &str) -> PathBuf {
        let dir = temp(name);
        sh(&dir, "git init -q -b main . && git config user.email a@b.c && git config user.name t");
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        sh(&dir, "git add . && git commit -q -m first");
        dir
    }

    #[test]
    fn git_views() {
        let dir = repo("git");
        std::fs::write(dir.join("a.txt"), "one\nTWO\n").unwrap();
        std::fs::write(dir.join("new.txt"), "x\n").unwrap();
        let mut e = editor_in(&dir);
        let mut ide = Ide::default();

        ide.handle("gstatus", "", &mut e);
        let status = e.core.output_text("*git status*").unwrap();
        assert!(status.contains("## main"), "{status}");
        assert!(status.contains(" M a.txt"), "{status}");
        assert!(status.contains("?? new.txt"), "{status}");
        e.core.feed_keys("jj<CR>");
        assert_eq!(e.core.doc().name(), "new.txt");

        e.core.open(dir.join("a.txt")).unwrap();
        ide.handle("gdiff", "", &mut e);
        let diff = e.core.output_text("*git diff*").unwrap();
        assert!(diff.contains("-two") && diff.contains("+TWO"), "{diff}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn gdiff_without_changes_says_so() {
        let dir = repo("git-clean");
        let mut e = editor_in(&dir);
        e.core.open(dir.join("a.txt")).unwrap();
        let mut ide = Ide::default();
        ide.handle("gdiff", "", &mut e);
        assert_eq!(e.core.echo().text, "gdiff: no changes");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn switching_branches_reloads_clean_buffers() {
        let dir = repo("git-branch");
        sh(&dir, "git switch -q -c other && echo changed > a.txt && git commit -qam second && git switch -q main");
        let mut e = editor_in(&dir);
        e.core.open(dir.join("a.txt")).unwrap();
        assert_eq!(e.core.text().to_string(), "one\ntwo");
        let mut ide = Ide::default();

        ide.handle("gbranch", "", &mut e);
        let list = e.core.output_text("*git branch*").unwrap();
        assert!(list.contains("* main") && list.contains("other"), "{list}");
        // Enter on a branch asks for the switch
        e.core.feed_keys("j<CR>");
        let effects = e.core.take_effects();
        assert!(effects.iter().any(|f| matches!(f, oxidy_core::Effect::Ex(l) if l == "gbranch other")), "{effects:?}");

        ide.handle("gbranch", "other", &mut e);
        assert!(e.core.echo().text.starts_with("on other"), "{}", e.core.echo().text);
        assert_eq!(e.branch, "other");
        // the file buffer was reloaded
        let a = e.core.buffers().iter().position(|b| b.name == "a.txt").unwrap();
        e.core.switch_buffer(a);
        assert_eq!(e.core.text().to_string(), "changed");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_switch_is_an_error() {
        let dir = repo("git-bad");
        let mut e = editor_in(&dir);
        let mut ide = Ide::default();
        ide.handle("gbranch", "nope", &mut e);
        assert!(e.core.echo().error);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn outside_a_repository_git_commands_fail_quietly() {
        let dir = temp("no-git");
        let mut e = editor_in(&dir);
        let mut ide = Ide::default();
        ide.handle("gstatus", "", &mut e);
        assert!(e.core.echo().error);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unknown_names_are_not_ours() {
        let dir = temp("unknown");
        let mut e = editor_in(&dir);
        let mut ide = Ide::default();
        assert!(!ide.handle("frobnicate", "", &mut e));
        let _ = std::fs::remove_dir_all(dir);
    }
}

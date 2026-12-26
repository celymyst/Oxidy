//! The system clipboard, reached through the command line tools the platform has.
//!
//! `pbcopy` and `pbpaste` on macOS; `wl-copy` and `wl-paste` under Wayland; `xclip` or `xsel`
//! under X11. Every call has a time limit. A tool that does not answer in time is killed and the
//! clipboard is switched off for the rest of the session, so a stuck helper cannot freeze the
//! editor again and again.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_millis(700);

pub struct SystemClipboard {
    copy: Vec<String>,
    paste: Vec<String>,
    broken: AtomicBool,
}

fn have(tool: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    std::env::split_paths(&path).any(|d| {
        let p = d.join(tool);
        p.is_file() && is_executable(&p)
    })
}

#[cfg(unix)]
fn is_executable(p: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(_: &std::path::Path) -> bool {
    true
}

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_string).collect()
}

fn argv(cmd: &[&str]) -> Vec<String> {
    cmd.iter().map(|s| s.to_string()).collect()
}

impl SystemClipboard {
    /// The tools this machine has, or `None` when it has none. `OXIDY_CLIPBOARD_COPY` and
    /// `OXIDY_CLIPBOARD_PASTE` replace the choice with commands of your own, split at spaces.
    pub fn detect() -> Option<Self> {
        let (copy, paste) = (std::env::var("OXIDY_CLIPBOARD_COPY"), std::env::var("OXIDY_CLIPBOARD_PASTE"));
        if let (Ok(c), Ok(p)) = (copy, paste) {
            return Some(Self::with(words(&c), words(&p)));
        }
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        let x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
        if cfg!(target_os = "macos") {
            if have("pbcopy") && have("pbpaste") {
                return Some(Self::with(argv(&["pbcopy"]), argv(&["pbpaste"])));
            }
        } else if wayland && have("wl-copy") && have("wl-paste") {
            return Some(Self::with(argv(&["wl-copy"]), argv(&["wl-paste", "--no-newline"])));
        } else if x11 && have("xclip") {
            return Some(Self::with(argv(&["xclip", "-selection", "clipboard", "-in"]), argv(&["xclip", "-selection", "clipboard", "-out"])));
        } else if x11 && have("xsel") {
            return Some(Self::with(argv(&["xsel", "--clipboard", "--input"]), argv(&["xsel", "--clipboard", "--output"])));
        }
        None
    }

    pub fn with(copy: Vec<String>, paste: Vec<String>) -> Self {
        Self { copy, paste, broken: AtomicBool::new(false) }
    }

    pub fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }

    /// Runs `cmd`, feeding it `input` and collecting what it prints. `None` on a failed start, a
    /// failing exit status or a timeout; a timeout also kills the tool.
    fn run(&self, cmd: &[String], input: Option<&[u8]>) -> Option<Vec<u8>> {
        if self.is_broken() {
            return None;
        }
        let (prog, args) = cmd.split_first()?;
        let mut child = Command::new(prog)
            .args(args)
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(if input.is_some() { Stdio::null() } else { Stdio::piped() })
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let writer = input.and_then(|bytes| {
            let mut stdin = child.stdin.take()?;
            let bytes = bytes.to_vec();
            // a thread, so that a tool which stops reading cannot block this one
            Some(std::thread::spawn(move || {
                let _ = stdin.write_all(&bytes);
            }))
        });
        let reader = child.stdout.take().map(|mut out| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = out.read_to_end(&mut buf);
                buf
            })
        });
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if start.elapsed() < LIMIT => std::thread::sleep(Duration::from_millis(2)),
                _ => break None,
            }
        };
        let Some(status) = status else {
            let _ = child.kill();
            let _ = child.wait();
            self.broken.store(true, Ordering::Relaxed);
            return None;
        };
        if let Some(w) = writer {
            let _ = w.join();
        }
        let out = reader.and_then(|r| r.join().ok()).unwrap_or_default();
        status.success().then_some(out)
    }
}

impl oxidy_core::Clipboard for SystemClipboard {
    fn get(&self) -> Option<String> {
        let out = self.run(&self.paste, None)?;
        Some(String::from_utf8_lossy(&out).into_owned())
    }

    fn set(&self, text: &str) {
        let _ = self.run(&self.copy, Some(text.as_bytes()));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use oxidy_core::Clipboard;

    fn script(dir: &std::path::Path, name: &str, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_string_lossy().into_owned()
    }

    fn fake(tag: &str) -> (SystemClipboard, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("oxidy-clip-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("store");
        let copy = script(&dir, "copy", &format!("cat > '{}'", store.display()));
        let paste = script(&dir, "paste", &format!("cat '{}'", store.display()));
        (SystemClipboard::with(vec![copy], vec![paste]), dir)
    }

    #[test]
    fn text_goes_through_unchanged() {
        let (c, dir) = fake("roundtrip");
        let text = "line one\r\n  tabs\tand ünïcode ✓\n\nlast";
        c.set(text);
        assert_eq!(c.get().as_deref(), Some(text));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_large_text_does_not_block_on_the_pipe() {
        let (c, dir) = fake("large");
        let text = "x".repeat(2_000_000);
        c.set(&text);
        assert_eq!(c.get().map(|s| s.len()), Some(2_000_000));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_tool_that_hangs_is_killed_and_switches_the_clipboard_off() {
        let dir = std::env::temp_dir().join(format!("oxidy-clip-{}-hang", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paste = script(&dir, "paste", "sleep 30");
        let c = SystemClipboard::with(vec!["true".into()], vec![paste]);
        let t = Instant::now();
        assert_eq!(c.get(), None);
        assert!(t.elapsed() < Duration::from_millis(2500), "took {:?}", t.elapsed());
        assert!(c.is_broken());
        let t = Instant::now();
        assert_eq!(c.get(), None);
        assert!(t.elapsed() < Duration::from_millis(50), "a broken clipboard must answer at once");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failing_tool_gives_nothing_and_stays_usable() {
        let c = SystemClipboard::with(vec!["false".into()], vec!["false".into()]);
        assert_eq!(c.get(), None);
        c.set("x");
        assert!(!c.is_broken(), "an empty clipboard is not a broken one");
    }

    #[test]
    fn a_missing_tool_gives_nothing() {
        let c = SystemClipboard::with(vec!["/no/such/tool".into()], vec!["/no/such/tool".into()]);
        assert_eq!(c.get(), None);
        c.set("x");
    }

    #[test]
    fn a_tool_that_ignores_its_input_does_not_hang_the_writer() {
        let dir = std::env::temp_dir().join(format!("oxidy-clip-{}-deaf", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let copy = script(&dir, "copy", "exit 0");
        let c = SystemClipboard::with(vec![copy], vec!["true".into()]);
        let t = Instant::now();
        c.set(&"y".repeat(1_000_000));
        assert!(t.elapsed() < Duration::from_millis(1500));
        let _ = std::fs::remove_dir_all(dir);
    }
}

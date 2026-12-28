//! Scripts that run while the editor does: the commands and hooks a config defines, and the `ed`
//! handle they work through.
//!
//! ```text
//! command "sort-lines" "Sort the lines of the buffer" => |ed, args| {
//!     let lines = ed.lines(1, ed.line_count());
//!     lines.sort();
//!     for i in 0..lines.len() { ed.set_line(i + 1, lines[i]); }
//! };
//!
//! hook save => |ed, path| { ed.message("saved " + path); };
//! ```
//!
//! The config runs once per load, on the script thread (`worker.rs`). What it defines stays
//! there, and the editor asks for a call by name.
//!
//! A call never touches the editor. It gets a copy of the current buffer (`ScriptSnapshot`), works
//! on that, and writes down what it did as a list of `ScriptOp`. The editor does the list when
//! the call is over, as one undo step, through the same code the keys use. So a script that
//! loops, waits for a program or takes its time costs the editor nothing, and the keys typed
//! meanwhile are handled as usual. If the text changed while the script ran, its changes to the
//! text are dropped and the echo line says so. A call ends after `TIME_LIMIT` or `MAX_OPS` steps
//! or when it is cancelled, and what it did up to then is kept.

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxidy_core::{CmdInfo, CmdSource, Editor as Core, Pos, ScriptOp, ScriptSnapshot};
use rhai::{Array, Dynamic, Engine, EvalAltResult, FnPtr, Map, Position, AST};

type Res<T> = Result<T, Box<EvalAltResult>>;

/// How long one command or hook may run, not counting the time it waits for programs.
#[cfg(not(test))]
pub const TIME_LIMIT: Duration = Duration::from_secs(10);
/// The tests do not wait ten seconds for a loop to be stopped.
#[cfg(test)]
pub const TIME_LIMIT: Duration = Duration::from_millis(1500);
/// How many steps one command or hook may take.
pub const MAX_OPS: u64 = 200_000_000;
/// How many changes one call may make to the editor. The editor does each of them again when
/// the call is over, so the number keeps that short.
pub const MAX_CHANGES: usize = 10_000;
/// How long a shell command started by a script may run.
const SHELL_LIMIT: Duration = Duration::from_secs(30);
/// How long one command or hook may wait for programs in all. The wait does not count against
/// `TIME_LIMIT`, so without this a loop around `ed.shell` would never be stopped.
#[cfg(not(test))]
const SHELL_BUDGET: Duration = Duration::from_secs(60);
#[cfg(test)]
const SHELL_BUDGET: Duration = Duration::from_secs(3);
/// How much of a shell command's output a script gets.
const SHELL_OUTPUT: usize = 1 << 20;
/// How many lines `ed.lines` hands back at once.
const MAX_LINES: i64 = 200_000;
/// How many characters `ed.keys` types at once.
const MAX_KEYS: usize = 100_000;

// ----- what the config defines -----

/// A command from `command "name" "description" => |ed, args| { ... };`
#[derive(Clone)]
pub struct ScriptCommand {
    pub name: String,
    pub doc: String,
    pub func: FnPtr,
}

/// When a hook runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookKind {
    /// A file was read into a new buffer; the argument is its path.
    Open,
    /// A buffer was written; the argument is its path.
    Save,
    /// The mode changed; the argument is the new mode's name.
    Mode,
    /// The config was loaded for the first time; the argument is empty.
    Start,
}

impl HookKind {
    pub const ALL: [(&'static str, HookKind); 4] =
        [("open", HookKind::Open), ("save", HookKind::Save), ("mode", HookKind::Mode), ("start", HookKind::Start)];

    pub fn parse(word: &str) -> Option<HookKind> {
        Self::ALL.iter().find(|(n, _)| *n == word).map(|(_, k)| *k)
    }

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|(_, k)| *k == self).map(|(n, _)| *n).unwrap_or("?")
    }
}

/// A hook from `hook save => |ed, path| { ... };`
#[derive(Clone)]
pub struct ScriptHook {
    pub kind: HookKind,
    pub func: FnPtr,
}

/// Everything the running config defined. It stays on the script thread, because the functions
/// belong to the engine that made them.
#[derive(Clone, Default)]
pub struct Scripts {
    pub commands: Vec<ScriptCommand>,
    pub hooks: Vec<ScriptHook>,
}

impl Scripts {
    pub fn command(&self, name: &str) -> Option<&ScriptCommand> {
        self.commands.iter().find(|c| c.name == name)
    }

    pub fn hooks_of(&self, kind: HookKind) -> impl Iterator<Item = &ScriptHook> {
        self.hooks.iter().filter(move |h| h.kind == kind)
    }

    /// What the rest of the program may know about them.
    pub fn info(&self) -> ScriptsInfo {
        ScriptsInfo {
            commands: self.commands.iter().map(|c| (c.name.clone(), c.doc.clone())).collect(),
            hooks: self.hooks.iter().map(|h| h.kind).collect(),
        }
    }
}

/// The names of the commands and the kinds of hooks the running config has. The editor keeps
/// this; the functions themselves are on the script thread.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptsInfo {
    /// Name and description of each command.
    pub commands: Vec<(String, String)>,
    pub hooks: Vec<HookKind>,
}

impl ScriptsInfo {
    pub fn has_command(&self, name: &str) -> bool {
        self.commands.iter().any(|(n, _)| n == name)
    }

    pub fn has_hook(&self, kind: HookKind) -> bool {
        self.hooks.contains(&kind)
    }

    pub fn hook_count(&self, kind: HookKind) -> usize {
        self.hooks.iter().filter(|k| **k == kind).count()
    }
}

/// The commands the host program handles, for `:commands` and completion. The core cannot run
/// them; it passes them on.
pub const HOST_COMMANDS: &[(&[&str], &str, &str)] = &[
    (&["compile", "make"], "[command]", "Run a build or any command and list what it prints; with no command, run the last one again"),
    (&["grep", "rg"], "{pattern}", "Search the project and list the matches; Enter on a line opens it"),
    (&["gstatus"], "", "Show the files git sees as changed"),
    (&["gdiff"], "", "Show the git diff of this file, or of the project when the buffer is not a file"),
    (&["gbranch"], "[name]", "Switch to the branch called name, or list the branches"),
    (&["hover"], "", "Show what the language server says about the word under the cursor"),
    (&["definition"], "", "Go to the definition of the word under the cursor"),
    (&["complete"], "", "Open the completion menu"),
    (&["format"], "", "Format the buffer with the language server"),
    (&["formatsave"], "", "Format the buffer, then write it"),
    (&["rename"], "[new name]", "Rename the symbol under the cursor in the project"),
    (&["action"], "", "List the code actions at the cursor"),
    (&["actionrun"], "{number}", "Apply one of the listed code actions"),
    (&["lsp"], "[stop|restart]", "Say how many files the language servers serve, or stop or restart them"),
    (&["config"], "", "Open the config file"),
    (&["script-stop"], "", "Stop the script that is running and drop the ones waiting"),
];

/// The command info the core lists for the host's commands and for a script's.
pub fn command_infos(scripts: &ScriptsInfo) -> Vec<CmdInfo> {
    let mut v = Vec::new();
    for (names, args, doc) in HOST_COMMANDS {
        let mut c = CmdInfo::new(names[0], args, doc, CmdSource::Host);
        c.aliases = names[1..].iter().map(|s| s.to_string()).collect();
        v.push(c);
    }
    for (name, doc) in &scripts.commands {
        v.push(CmdInfo::new(name, "", doc, CmdSource::Script));
    }
    v
}

/// Why `name` cannot be the name of a script command, if it cannot.
pub fn check_command_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    match chars.next() {
        None => return Err("a command needs a name".to_string()),
        Some(c) if !c.is_ascii_alphabetic() => return Err(format!("`{name}` has to start with a letter")),
        _ => {}
    }
    if let Some(bad) = chars.find(|c| !(c.is_ascii_alphanumeric() || *c == '-' || *c == '_')) {
        return Err(format!("`{name}` has `{bad}` in it; a command name has letters, digits, - and _"));
    }
    let core = oxidy_core::registry::EX_COMMANDS.iter().any(|e| e.names.contains(&name));
    let named = oxidy_core::leader::NAMED.iter().any(|n| n.name == name || n.line == name);
    let host = HOST_COMMANDS.iter().any(|(names, ..)| names.contains(&name));
    if core || named || host {
        return Err(format!("`{name}` is a built-in command; pick another name"));
    }
    Ok(())
}

/// True when running the Ex line on the script's copy of the buffer gives the same text as the
/// real editor will have. Commands that open windows, write files or switch buffers are not: the
/// copy has one buffer and no file, so they are only passed on.
fn changes_only_text(line: &str) -> bool {
    let rest = line.trim().trim_start_matches(|c: char| c.is_ascii_digit() || " .,;$%+-'".contains(c));
    let name: String = if rest.starts_with(|c: char| c == '&' || c == '~' || c == '<' || c == '>') {
        rest.chars().take(1).collect()
    } else {
        rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect()
    };
    matches!(
        name.as_str(),
        "s" | "su" | "substitute" | "&" | "~" | "d" | "de" | "delete" | "y" | "ya" | "yank" | "j" | "join" | "norm" | "normal" | "g" | "global"
            | "v" | "vglobal" | "m" | "move" | "t" | "co" | "copy" | "<" | ">" | "sort" | "sor" | "retab" | "ret" | "pu" | "put" | "u" | "undo"
            | "red" | "redo" | "set" | "se" | "noh" | "nohlsearch" | "le" | "left" | "ri" | "right" | "ce" | "center"
    )
}

// ----- the handle scripts work through -----

struct Shared {
    /// The copy of the buffer the running call works on.
    mirror: RefCell<Option<Core>>,
    /// What the buffer was when the call started.
    snap: RefCell<Option<ScriptSnapshot>>,
    /// The id of the buffer the call started in. When a view is shown, the copy moves to another.
    home: Cell<u64>,
    /// What the call did that the editor has to do too.
    log: RefCell<Vec<ScriptOp>>,
    /// When the running call has to stop.
    deadline: Cell<Option<Instant>>,
    /// Values scripts keep between calls.
    vars: RefCell<Map>,
    /// How much time the running call may still spend waiting for programs.
    shell_left: Cell<Duration>,
    /// Counts up each time the editor asks for the running call to stop.
    cancel: Arc<AtomicU64>,
    /// What `cancel` read when the call was asked for.
    cancel_at: Cell<u64>,
    /// True while a command or hook runs; the config can not be cancelled.
    cancellable: Cell<bool>,
}

impl Shared {
    fn cancelled(&self) -> bool {
        self.cancellable.get() && self.cancel.load(Ordering::Relaxed) != self.cancel_at.get()
    }
}

/// What a script calls `ed`.
#[derive(Clone)]
pub struct Ed(Rc<Shared>);

fn fail(msg: impl Into<String>) -> Box<EvalAltResult> {
    EvalAltResult::ErrorRuntime(Dynamic::from(msg.into()), Position::NONE).into()
}

fn line_no(n: i64) -> Res<usize> {
    if n < 1 {
        return Err(fail(format!("lines count from 1, not {n}")));
    }
    Ok(n as usize - 1)
}

fn pos(row: i64, col: i64) -> Res<Pos> {
    if col < 1 {
        return Err(fail(format!("columns count from 1, not {col}")));
    }
    Ok(Pos::new(line_no(row)?, col as usize - 1))
}

impl Ed {
    fn core<R>(&self, f: impl FnOnce(&mut Core) -> Res<R>) -> Res<R> {
        let mut slot = self.0.mirror.try_borrow_mut().map_err(|_| fail("the editor is busy"))?;
        match slot.as_mut() {
            Some(c) => f(c),
            None => Err(fail("`ed` only works while a command or a hook runs")),
        }
    }

    fn text_of<R>(&self, f: impl FnOnce(&Core) -> R) -> Res<R> {
        self.core(|c| Ok(f(c)))
    }

    /// What the buffer the call started in said about itself, when the call is still in it.
    fn about<R>(&self, from_snap: impl FnOnce(&ScriptSnapshot) -> R, from_copy: impl FnOnce(&Core) -> R) -> Res<R> {
        let home = self.0.home.get();
        let snap = self.0.snap.borrow();
        let Some(snap) = snap.as_ref() else { return Err(fail("`ed` only works while a command or a hook runs")) };
        self.core(|c| Ok(if c.doc().id == home { from_snap(snap) } else { from_copy(c) }))
    }

    /// Writes down what the call did, so the editor can do it too.
    fn log(&self, op: ScriptOp) -> Res<()> {
        let mut log = self.0.log.borrow_mut();
        if log.len() >= MAX_CHANGES {
            return Err(fail(format!(
                "a script may make {MAX_CHANGES} changes per run; build the text first and write it with one replace()"
            )));
        }
        log.push(op);
        Ok(())
    }
}

/// Registers the `Editor` type and its methods, the limits, and the clock that stops a script.
/// Called once on the engine that runs the config.
fn register_api(engine: &mut Engine, shared: &Rc<Shared>) {
    engine.set_max_operations(MAX_OPS);
    engine.set_max_call_levels(48);
    engine.set_max_expr_depths(96, 48);
    engine.set_max_string_size(64 << 20);
    engine.set_max_array_size(2_000_000);
    engine.set_max_map_size(200_000);
    let clock = shared.clone();
    engine.on_progress(move |ops| {
        // looking at the clock on every step would cost more than the steps
        if ops & 0x3ff == 0 {
            if clock.cancelled() {
                return Some(Dynamic::from("cancel"));
            }
            if let Some(d) = clock.deadline.get() {
                if Instant::now() >= d {
                    return Some(Dynamic::from("time"));
                }
            }
        }
        None
    });

    engine.register_type_with_name::<Ed>("Editor");

    // reading
    engine.register_fn("path", |ed: &mut Ed| ed.about(|s| s.path.clone(), |c| c.doc().path.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()));
    engine.register_fn("name", |ed: &mut Ed| ed.about(|s| s.name.clone(), |c| c.doc().name()));
    engine.register_fn("kind", |ed: &mut Ed| ed.about(|s| s.kind.clone(), |c| c.buffer_kind().to_string()));
    engine.register_fn("label", |ed: &mut Ed| ed.about(|s| s.label.clone(), |c| c.buffer_label()));
    engine.register_fn("root", |ed: &mut Ed| {
        let snap = ed.0.snap.borrow();
        snap.as_ref().map(|s| s.root.clone()).ok_or_else(|| fail("`ed` only works while a command or a hook runs"))
    });
    engine.register_fn("line_count", |ed: &mut Ed| ed.text_of(|c| c.text().line_count() as i64));
    engine.register_fn("line", |ed: &mut Ed, n: i64| {
        let i = line_no(n)?;
        ed.core(|c| c.line_text(i).ok_or_else(|| fail(format!("line {n} is past the end, the buffer has {} lines", c.text().line_count()))))
    });
    engine.register_fn("lines", |ed: &mut Ed, first: i64, last: i64| {
        let (a, b) = (line_no(first)?, line_no(last)?);
        if a > b {
            return Err(fail(format!("lines {first} to {last} is backwards")));
        }
        if last - first >= MAX_LINES {
            return Err(fail(format!("that is more than {MAX_LINES} lines at once")));
        }
        ed.core(|c| {
            let n = c.text().line_count();
            if b >= n {
                return Err(fail(format!("line {last} is past the end, the buffer has {n} lines")));
            }
            Ok((a..=b).map(|i| Dynamic::from(c.line_text(i).unwrap_or_default())).collect::<Array>())
        })
    });
    engine.register_fn("text", |ed: &mut Ed| ed.text_of(|c| c.text().to_string()));
    engine.register_fn("row", |ed: &mut Ed| ed.text_of(|c| c.cursor_pos().line as i64 + 1));
    engine.register_fn("col", |ed: &mut Ed| ed.text_of(|c| c.cursor_pos().col as i64 + 1));
    engine.register_fn("mode", |ed: &mut Ed| {
        // a visual selection is the editor's, not the copy's: until the call changes something, say what it was
        let started_visual = ed.0.snap.borrow().as_ref().is_some_and(|s| s.mode.starts_with("visual"));
        let untouched = ed.0.log.borrow().is_empty();
        if started_visual && untouched {
            return Ok(ed.0.snap.borrow().as_ref().map(|s| s.mode.clone()).unwrap_or_default());
        }
        ed.text_of(|c| c.mode_name().to_string())
    });
    engine.register_fn("selection", |ed: &mut Ed| {
        if ed.0.log.borrow().is_empty() {
            return Ok(ed.0.snap.borrow().as_ref().map(|s| s.selection.clone()).unwrap_or_default());
        }
        ed.text_of(|c| c.selected_text())
    });
    engine.register_fn("word", |ed: &mut Ed| ed.text_of(|c| c.word_at_cursor()));
    engine.register_fn("modified", |ed: &mut Ed| -> Res<bool> {
        let started = ed.0.snap.borrow().as_ref().map(|s| s.modified).unwrap_or(false);
        let changed = ed.text_of(|c| c.doc().version > 0)?;
        Ok(started || changed)
    });

    // writing: each change is made on the copy, so later reads see it, and written down for the editor
    engine.register_fn("insert", |ed: &mut Ed, text: &str| {
        ed.core(|c| c.insert_text(text).map_err(fail))?;
        ed.log(ScriptOp::Insert(text.to_string()))
    });
    engine.register_fn("set_line", |ed: &mut Ed, n: i64, text: &str| {
        let i = line_no(n)?;
        ed.core(|c| c.set_line(i, text).map_err(fail))?;
        ed.log(ScriptOp::SetLine(i, text.to_string()))
    });
    engine.register_fn("insert_line", |ed: &mut Ed, n: i64, text: &str| {
        let i = line_no(n)?;
        ed.core(|c| c.insert_lines(i, &[text.to_string()]).map_err(fail))?;
        ed.log(ScriptOp::InsertLine(i, text.to_string()))
    });
    engine.register_fn("delete_lines", |ed: &mut Ed, first: i64, last: i64| {
        let (a, b) = (line_no(first)?, line_no(last)?);
        ed.core(|c| c.delete_lines(a, b).map_err(fail))?;
        ed.log(ScriptOp::DeleteLines(a, b))
    });
    engine.register_fn("replace", |ed: &mut Ed, r1: i64, c1: i64, r2: i64, c2: i64, text: &str| {
        let (from, to) = (pos(r1, c1)?, pos(r2, c2)?);
        ed.core(|c| c.replace_range(from, to, text).map_err(fail))?;
        ed.log(ScriptOp::Replace(from, to, text.to_string()))
    });
    engine.register_fn("move_to", |ed: &mut Ed, row: i64, col: i64| {
        let p = pos(row, col)?;
        ed.core(|c| c.move_to(p).map_err(fail))?;
        ed.log(ScriptOp::MoveTo(p))
    });
    engine.register_fn("keys", |ed: &mut Ed, keys: &str| {
        if keys.chars().count() > MAX_KEYS {
            return Err(fail(format!("that is more than {MAX_KEYS} characters of keys")));
        }
        ed.core(|c| {
            c.feed_keys(keys);
            Ok(())
        })?;
        ed.log(ScriptOp::Keys(keys.to_string()))
    });
    engine.register_fn("ex", |ed: &mut Ed, line: &str| {
        if changes_only_text(line) {
            ed.core(|c| {
                c.ex(line);
                Ok(())
            })?;
        }
        ed.log(ScriptOp::Ex(line.to_string()))
    });
    engine.register_fn("message", |ed: &mut Ed, text: &str| ed.log(ScriptOp::Message(text.to_string())));
    engine.register_fn("error", |ed: &mut Ed, text: &str| ed.log(ScriptOp::Error(text.to_string())));
    engine.register_fn("open", |ed: &mut Ed, path: &str| ed.log(ScriptOp::Open(path.to_string())));

    // views
    engine.register_fn("view", |ed: &mut Ed, label: &str, text: &str| {
        ed.core(|c| c.show_text_view(label, text).map_err(fail))?;
        ed.log(ScriptOp::View(label.to_string(), text.to_string()))
    });
    engine.register_fn("view_key", |ed: &mut Ed, label: &str, key: &str, line: &str| {
        ed.core(|c| c.bind_view_key(label, key, line).map_err(fail))?;
        ed.log(ScriptOp::ViewKey(label.to_string(), key.to_string(), line.to_string()))
    });

    // values that stay between calls
    engine.register_fn("get_var", |ed: &mut Ed, name: &str| ed.0.vars.borrow().get(name).cloned().unwrap_or(Dynamic::UNIT));
    engine.register_fn("set_var", |ed: &mut Ed, name: &str, value: Dynamic| {
        ed.0.vars.borrow_mut().insert(name.into(), value);
    });

    // programs
    engine.register_fn("shell", |ed: &mut Ed, cmd: &str| -> Res<Map> {
        let left = ed.0.shell_left.get();
        if left.is_zero() {
            return Err(fail(format!("a script may spend {} seconds on programs per run, and that is used up", SHELL_BUDGET.as_secs())));
        }
        let dir = PathBuf::from(ed.0.snap.borrow().as_ref().map(|s| s.root.clone()).unwrap_or_default());
        let shared = ed.0.clone();
        let (map, took) = run_shell(cmd, &dir, left.min(SHELL_LIMIT), &|| shared.cancelled())?;
        ed.0.shell_left.set(left.saturating_sub(took));
        // waiting for a program is not the script running long
        if let Some(d) = ed.0.deadline.get() {
            ed.0.deadline.set(Some(d + took));
        }
        Ok(map)
    });
}

/// Runs `cmd` in `dir` and gives `#{ ok, code, out, err }`, and how long it took.
fn run_shell(cmd: &str, dir: &PathBuf, limit: Duration, cancelled: &dyn Fn() -> bool) -> Res<(Map, Duration)> {
    let started = Instant::now();
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| fail(format!("could not start `{cmd}`: {e}")))?;
    fn drain(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            let mut buf = [0u8; 8192];
            while let Ok(n) = r.read(&mut buf) {
                if n == 0 {
                    break;
                }
                // keep reading past the limit so the program does not block on a full pipe
                if kept.len() < SHELL_OUTPUT {
                    let room = SHELL_OUTPUT - kept.len();
                    kept.extend_from_slice(&buf[..n.min(room)]);
                }
            }
            kept
        })
    }
    let out = child.stdout.take().map(drain);
    let err = child.stderr.take().map(drain);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if cancelled() => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(fail(format!("`{cmd}` was stopped")));
            }
            Ok(None) if started.elapsed() >= limit => {
                let _ = child.kill();
                let _ = child.wait();
                let why = if limit < SHELL_LIMIT {
                    format!("a script may spend {} seconds on programs per run, and that ran out while `{cmd}` was running", SHELL_BUDGET.as_secs())
                } else {
                    format!("`{cmd}` ran longer than {} seconds and was stopped", SHELL_LIMIT.as_secs())
                };
                return Err(fail(why));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(3)),
            Err(e) => return Err(fail(format!("could not wait for `{cmd}`: {e}"))),
        }
    };
    let text = |h: Option<std::thread::JoinHandle<Vec<u8>>>| {
        h.and_then(|h| h.join().ok()).map(|b| String::from_utf8_lossy(&b).to_string()).unwrap_or_default()
    };
    let mut m = Map::new();
    m.insert("ok".into(), Dynamic::from(status.success()));
    m.insert("code".into(), Dynamic::from(status.code().unwrap_or(-1) as i64));
    m.insert("out".into(), Dynamic::from(text(out)));
    m.insert("err".into(), Dynamic::from(text(err)));
    Ok((m, started.elapsed()))
}

// ----- calling scripts -----

/// What a call did: the changes the editor has to make, and the errors, in order. A hook can have
/// several functions, so there can be several errors.
pub struct Outcome {
    pub ops: Vec<ScriptOp>,
    pub errors: Vec<String>,
}

/// The state shared by the engine's functions and the code that calls scripts. It lives on the
/// script thread.
pub struct ScriptHost {
    shared: Rc<Shared>,
}

impl ScriptHost {
    pub fn new(cancel: Arc<AtomicU64>) -> Self {
        ScriptHost {
            shared: Rc::new(Shared {
                mirror: RefCell::new(None),
                snap: RefCell::new(None),
                home: Cell::new(0),
                log: RefCell::new(Vec::new()),
                deadline: Cell::new(None),
                vars: RefCell::new(Map::new()),
                shell_left: Cell::new(SHELL_BUDGET),
                cancel_at: Cell::new(cancel.load(Ordering::Relaxed)),
                cancellable: Cell::new(false),
                cancel,
            }),
        }
    }

    /// Gives `engine` the `Editor` type, its methods and the limits.
    pub fn prepare(&self, engine: &mut Engine) {
        register_api(engine, &self.shared);
    }

    /// Stops what runs on this engine after `d`, for the config itself.
    pub fn limit(&self, d: Option<Duration>) {
        self.shared.deadline.set(d.map(|d| Instant::now() + d));
        self.shared.cancellable.set(false);
    }

    /// Calls each of `funcs` with a handle to a copy of the buffer in `snap` and `arg`, one
    /// after the other on the same copy. What they did to it comes back as a list; an error from
    /// a script, a crash or a limit comes back as text, and the functions after it still run.
    /// `epoch` is what the cancel counter read when the call was asked for, so a stop that came
    /// before the call began still counts.
    pub fn run(&self, engine: &Engine, ast: &AST, funcs: &[FnPtr], snap: &ScriptSnapshot, arg: &str, epoch: u64) -> Outcome {
        let sh = &self.shared;
        sh.cancel_at.set(epoch);
        if sh.cancel.load(Ordering::Relaxed) != epoch {
            return Outcome { ops: Vec::new(), errors: vec!["it was stopped before it began".to_string()] };
        }
        let mirror = Core::from_script_snapshot(snap);
        sh.home.set(mirror.doc().id);
        *sh.mirror.borrow_mut() = Some(mirror);
        *sh.snap.borrow_mut() = Some(snap.clone());
        sh.log.borrow_mut().clear();
        sh.deadline.set(Some(Instant::now() + TIME_LIMIT));
        sh.shell_left.set(SHELL_BUDGET);
        sh.cancellable.set(true);

        let mut errors = Vec::new();
        for func in funcs {
            let ed = Ed(sh.clone());
            let arity = arity(ast, func);
            let outcome = catch_unwind(AssertUnwindSafe(|| match arity {
                0 => func.call::<Dynamic>(engine, ast, ()),
                1 => func.call::<Dynamic>(engine, ast, (ed,)),
                _ => func.call::<Dynamic>(engine, ast, (ed, arg.to_string())),
            }));
            match outcome {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => errors.push(describe(&e)),
                Err(p) => errors.push(format!("the script crashed: {}", panic_text(&p))),
            }
        }
        sh.deadline.set(None);
        sh.cancellable.set(false);
        *sh.mirror.borrow_mut() = None;
        *sh.snap.borrow_mut() = None;
        Outcome { ops: std::mem::take(&mut *sh.log.borrow_mut()), errors }
    }
}

/// How many arguments the script function takes, not counting what a closure captured.
fn arity(ast: &AST, func: &FnPtr) -> usize {
    ast.iter_functions()
        .find(|f| f.name == func.fn_name())
        .map(|f| f.params.len().saturating_sub(func.curry().len()))
        .unwrap_or(2)
}

fn panic_text(p: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "no reason given".to_string()
    }
}

/// The text of a script error: the line it happened on, then what went wrong.
fn describe(e: &EvalAltResult) -> String {
    match e {
        EvalAltResult::ErrorTooManyOperations(pos) => with_line(*pos, format!("it took more than {MAX_OPS} steps and was stopped")),
        EvalAltResult::ErrorTerminated(why, pos) => {
            if why.clone().into_string().is_ok_and(|w| w == "cancel") {
                with_line(*pos, "it was stopped".to_string())
            } else {
                with_line(*pos, format!("it ran longer than {} seconds and was stopped", TIME_LIMIT.as_secs()))
            }
        }
        EvalAltResult::ErrorInFunctionCall(_, _, inner, _) => describe(inner),
        other => crate::plugins::plugin_manager::tidy(&other.to_string()),
    }
}

fn with_line(pos: Position, msg: String) -> String {
    match pos.line() {
        Some(l) => format!("line {l}: {msg}"),
        None => msg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::plugin_manager::PluginManager;
    use crate::plugins::worker::Target;

    fn manager(script: &str) -> PluginManager {
        let dir = std::env::temp_dir().join(format!("oxidy-script-{}-{}", std::process::id(), rand_name()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.rhai"), script).unwrap();
        let mut m = PluginManager::with_path(dir.join("config.rhai"));
        m.load_config();
        assert!(m.settle(Duration::from_secs(10)), "the config did not load");
        m
    }

    fn rand_name() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        N.fetch_add(1, Ordering::Relaxed)
    }

    /// Waits for the script thread's answer to a call, up to `limit`.
    fn finish(m: &mut PluginManager, limit: Duration) -> crate::plugins::worker::Done {
        let end = Instant::now() + limit;
        loop {
            if let Some(d) = m.take_done() {
                return d;
            }
            assert!(Instant::now() < end, "no answer from the script thread in {limit:?}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Runs a command the way the editor does: on a copy, then the changes on `core`.
    fn run(m: &mut PluginManager, name: &str, args: &str, core: &mut Core) -> Result<(), String> {
        assert!(m.scripts.has_command(name), "no command {name}: {:?}", m.last_error);
        call(m, Target::Command(name.to_string()), args, core)
    }

    fn call(m: &mut PluginManager, target: Target, args: &str, core: &mut Core) -> Result<(), String> {
        let snap = core.script_snapshot();
        m.call("test".to_string(), target, args.to_string(), snap, 0).unwrap();
        let done = finish(m, Duration::from_secs(30));
        let applied = core.apply_script_ops(&done.snap, &done.ops);
        match (done.errors.first(), applied) {
            (Some(e), _) => Err(e.clone()),
            (None, r) => r,
        }
    }

    fn text(c: &Core) -> String {
        c.text().to_string()
    }

    #[test]
    fn a_command_reads_and_changes_the_text() {
        let mut m = manager(
            r#"
            command "shout" "Make the line loud" => |ed, args| {
                let l = ed.line(ed.row());
                ed.set_line(ed.row(), l.to_upper() + args);
            };
        "#,
        );
        assert!(m.last_error.is_none(), "{:?}", m.last_error);
        let mut c = Core::from_text("one\ntwo\nthree");
        run(&mut m, "shout", "!", &mut c).unwrap();
        assert_eq!(text(&c), "ONE!\ntwo\nthree");
    }

    #[test]
    fn one_command_is_one_undo_step() {
        let mut m = manager(
            r#"
            command "many" "Several edits" => |ed| {
                ed.set_line(1, "a");
                ed.insert_line(2, "b");
                ed.replace(1, 1, 1, 2, "z");
                ed.delete_lines(3, 3);
            };
        "#,
        );
        let mut c = Core::from_text("x\ny\nz");
        run(&mut m, "many", "", &mut c).unwrap();
        assert_eq!(text(&c), "z\nb\nz");
        c.feed_keys("u");
        assert_eq!(text(&c), "x\ny\nz", "one u undoes the whole command");
        c.feed_keys("<C-r>");
        assert_eq!(text(&c), "z\nb\nz");
    }

    #[test]
    fn a_command_can_type_keys_and_run_ex_lines() {
        let mut m = manager(
            r#"
            command "twice" "Double each line" => |ed| {
                ed.keys("yyp");
                ed.ex("s/o/0/");
                ed.move_to(1, 1);
            };
        "#,
        );
        let mut c = Core::from_text("foo\nbar");
        run(&mut m, "twice", "", &mut c).unwrap();
        assert_eq!(text(&c), "foo\nf0o\nbar");
        c.feed_keys("u");
        assert_eq!(text(&c), "foo\nbar");
    }

    #[test]
    fn an_endless_loop_is_stopped_and_the_editor_is_fine_afterwards() {
        let mut m = manager(r#"command "spin" "Loop forever" => |ed| { ed.set_line(1, "changed"); let i = 0; loop { i += 1; } };"#);
        let mut c = Core::from_text("start");
        let began = Instant::now();
        let err = run(&mut m, "spin", "", &mut c).unwrap_err();
        assert!(began.elapsed() < Duration::from_secs(8), "took {:?}", began.elapsed());
        assert!(err.contains("was stopped"), "{err}");
        // what it did before the stop stays, as one undo step
        assert_eq!(text(&c), "changed");
        c.feed_keys("u");
        assert_eq!(text(&c), "start");
        // and the next command runs
        c.feed_keys("ix<Esc>");
        assert_eq!(text(&c), "xstart");
    }

    #[test]
    fn waiting_for_programs_has_a_budget() {
        let mut m = manager(r#"command "slow" "Sleep" => |ed| { loop { ed.shell("sleep 0.01"); } };"#);
        let mut c = Core::from_text("x");
        let began = Instant::now();
        let r = run(&mut m, "slow", "", &mut c);
        // waiting for programs does not count against the script, but only up to a budget
        assert!(began.elapsed() < Duration::from_secs(20), "{:?}", began.elapsed());
        let e = r.unwrap_err();
        assert!(e.contains("seconds on programs per run"), "{e}");
    }

    #[test]
    fn an_error_names_the_line_and_keeps_the_edits_before_it() {
        let mut m = manager("command \"bad\" \"Fails\" => |ed| {\n    ed.set_line(1, \"before\");\n    ed.line(99);\n};");
        let mut c = Core::from_text("x\ny");
        let err = run(&mut m, "bad", "", &mut c).unwrap_err();
        assert!(err.starts_with("line 3:"), "{err}");
        assert!(err.contains("past the end"), "{err}");
        assert_eq!(text(&c), "before\ny");
        c.feed_keys("u");
        assert_eq!(text(&c), "x\ny");
    }

    #[test]
    fn positions_count_from_one_and_zero_is_an_error() {
        let mut m = manager(r#"command "zero" "Bad line" => |ed| { ed.line(0); };"#);
        let mut c = Core::from_text("x");
        let err = run(&mut m, "zero", "", &mut c).unwrap_err();
        assert!(err.contains("count from 1"), "{err}");
    }

    #[test]
    fn values_stay_between_calls() {
        let mut m2 = manager(r#"command "count" "Count" => |ed| { let n = ed.get_var("n"); if n == () { n = 0; } ed.set_var("n", n + 1); ed.insert(n.to_string()); };"#);
        let mut c = Core::from_text("");
        run(&mut m2, "count", "", &mut c).unwrap();
        run(&mut m2, "count", "", &mut c).unwrap();
        assert_eq!(text(&c), "01");
    }

    #[test]
    fn a_syntax_error_in_the_config_at_startup_is_reported() {
        let mut m = manager("command \"a\" \"b\" => |ed| { ed.insert(\"x\" };");
        let e = m.last_error.clone().expect("a config that does not compile has to say so");
        assert!(e.contains("line 1"), "{e}");
    }

    #[test]
    fn a_read_only_view_refuses_script_edits_without_breaking() {
        let mut m = manager(r#"command "poke" "Edit" => |ed| { ed.insert("x"); };"#);
        let mut c = Core::from_text("text");
        c.ex("scratch");
        c.doc_mut().readonly = true;
        let err = run(&mut m, "poke", "", &mut c).unwrap_err();
        assert!(err.contains("read-only"), "{err}");
    }

    #[test]
    fn views_made_by_a_script_have_keys_of_their_own() {
        let mut m = manager(
            r#"
            command "todo" "Show the list" => |ed| {
                ed.view("*todo*", "buy milk\nwrite config\n");
                ed.view_key("*todo*", "x", "set number");
            };
        "#,
        );
        let mut c = Core::from_text("file");
        run(&mut m, "todo", "", &mut c).unwrap();
        assert_eq!(c.doc().label.as_deref(), Some("*todo*"));
        assert_eq!(c.text().line_string(0), "buy milk");
        c.feed_keys("x");
        assert!(c.opts.number, "the view key ran its Ex line");
    }

    #[test]
    fn shell_gives_the_output_and_the_exit_status() {
        let mut m = manager(
            r#"
            command "sh" "Run a program" => |ed, args| {
                let r = ed.shell(args);
                ed.insert(r.out + "|" + r.code + "|" + r.ok);
            };
        "#,
        );
        let mut c = Core::from_text("");
        run(&mut m, "sh", "printf hi; exit 3", &mut c).unwrap();
        assert_eq!(text(&c), "hi|3|false");
    }

    #[test]
    fn a_command_with_no_parameters_or_one_still_runs() {
        let mut m = manager(
            r#"
            command "none" "No parameters" => || { };
            command "one" "One parameter" => |ed| { ed.insert("1"); };
            command "two" "Two parameters" => |ed, args| { ed.insert(args); };
        "#,
        );
        let mut c = Core::from_text("");
        run(&mut m, "none", "a", &mut c).unwrap();
        run(&mut m, "one", "a", &mut c).unwrap();
        run(&mut m, "two", "b", &mut c).unwrap();
        assert_eq!(text(&c), "1b");
    }

    #[test]
    fn names_are_checked_when_the_config_runs() {
        for (name, why) in [("w", "built-in"), ("buffer-next", "built-in"), ("gstatus", "built-in"), ("1abc", "start with a letter"), ("a b", "has ` ` in it")] {
            let mut m = manager(&format!("command \"{name}\" \"Nope\" => |ed| {{ }};"));
            let e = m.last_error.clone().unwrap_or_default();
            assert!(e.contains(why), "{name}: {e}");
            assert!(m.scripts.commands.is_empty());
        }
        let mut m = manager("command \"a\" \"One\" => |ed| { };\ncommand \"a\" \"Two\" => |ed| { };");
        assert!(m.last_error.clone().unwrap_or_default().contains("twice"), "{:?}", m.last_error);
    }

    #[test]
    fn a_failed_reload_keeps_the_commands_that_ran_before() {
        let mut m = manager(r#"command "keep" "Stays" => |ed| { ed.insert("k"); };"#);
        std::fs::write(&m.config_path, r#"command "other" "Broken" => |ed| { ed.insert("o"); }; oxidy.nothing.here = ;"#).unwrap();
        assert!(!m.reload_now());
        assert!(m.scripts.has_command("keep"));
        assert!(!m.scripts.has_command("other"));
        let mut c = Core::from_text("");
        run(&mut m, "keep", "", &mut c).unwrap();
        assert_eq!(text(&c), "k");
        // a good reload replaces them
        std::fs::write(&m.config_path, r#"command "other" "Fine" => |ed| { ed.insert("o"); };"#).unwrap();
        assert!(m.reload_now());
        assert!(!m.scripts.has_command("keep"));
        run(&mut m, "other", "", &mut c).unwrap();
        assert_eq!(text(&c), "ko");
    }

    #[test]
    fn hooks_are_collected_by_kind() {
        let mut m = manager(
            r#"
            hook open => |ed, path| { };
            hook save => |ed, path| { };
            hook save => |ed| { };
            hook mode => |ed, mode| { };
            hook start => |ed| { };
        "#,
        );
        assert!(m.last_error.is_none(), "{:?}", m.last_error);
        assert_eq!(m.scripts.hook_count(HookKind::Save), 2);
        assert!(m.scripts.has_hook(HookKind::Open) && m.scripts.has_hook(HookKind::Mode) && m.scripts.has_hook(HookKind::Start));
        let bad = manager("hook saved => |ed| { };");
        assert!(bad.last_error.clone().unwrap().contains("did you mean `save`"), "{:?}", bad.last_error);
    }

    #[test]
    fn a_hook_gets_its_argument() {
        let mut m = manager(r#"hook save => |ed, path| { ed.insert(path); };"#);
        let mut c = Core::from_text("");
        call(&mut m, Target::Hooks(HookKind::Save), "/tmp/a.rs", &mut c).unwrap();
        assert_eq!(text(&c), "/tmp/a.rs");
    }

    #[test]
    fn script_commands_show_up_in_the_command_list_and_are_sent_to_the_host() {
        let mut m = manager(r#"command "my-cmd" "Does a thing" => |ed| { };"#);
        let mut c = Core::from_text("x");
        c.set_host_commands(command_infos(&m.scripts));
        let list = c.commands_text();
        assert!(list.contains("my-cmd") && list.contains("Does a thing"), "{list}");
        assert!(list.contains("gstatus"));
        c.feed_keys(":my-cmd a b<CR>");
        assert_eq!(c.take_effects(), vec![oxidy_core::Effect::Ex("my-cmd a b".to_string())]);
    }

    #[test]
    fn the_config_cannot_hang_the_editor_either() {
        let dir = std::env::temp_dir().join(format!("oxidy-script-hang-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.rhai"), "let i = 0; loop { i += 1; }").unwrap();
        let mut m = PluginManager::with_path(dir.join("config.rhai"));
        let began = Instant::now();
        m.load_config();
        // startup does not wait for the config, however long it takes
        assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
        assert!(m.settle(Duration::from_secs(30)));
        assert!(m.last_error.is_some());
    }

    /// Asks for a call without waiting for it.
    fn start(m: &mut PluginManager, name: &str, core: &Core) {
        m.call("test".to_string(), Target::Command(name.to_string()), String::new(), core.script_snapshot(), 0).unwrap();
    }

    #[test]
    fn a_slow_command_does_not_hold_up_the_caller() {
        let mut m = manager(r#"command "slow" "Wait" => |ed| { ed.shell("sleep 1"); ed.insert("done"); };"#);
        let mut c = Core::from_text("");
        let began = Instant::now();
        start(&mut m, "slow", &c);
        assert!(began.elapsed() < Duration::from_millis(100), "asking took {:?}", began.elapsed());
        assert!(m.call_in_flight());
        // the editor keeps working meanwhile
        c.feed_keys("ihello<Esc>");
        assert!(m.take_done().is_none(), "the command is still waiting for its program");
        let done = finish(&mut m, Duration::from_secs(10));
        assert!(done.errors.is_empty(), "{:?}", done.errors);
        // the text changed meanwhile, so the script's text changes are not applied over it
        let r = c.apply_script_ops(&done.snap, &done.ops);
        assert!(r.unwrap_err().contains("changed while the script ran"));
        assert_eq!(text(&c), "hello");
    }

    #[test]
    fn an_endless_loop_leaves_the_caller_free_and_stop_ends_it() {
        let mut m = manager(r#"command "spin" "Loop" => |ed| { let i = 0; loop { i += 1; } };"#);
        let c = Core::from_text("x");
        start(&mut m, "spin", &c);
        std::thread::sleep(Duration::from_millis(200));
        assert!(m.take_done().is_none());
        let began = Instant::now();
        m.stop_calls();
        let done = finish(&mut m, Duration::from_secs(5));
        assert!(began.elapsed() < Duration::from_secs(2), "stopping took {:?}", began.elapsed());
        assert!(done.errors[0].contains("stopped"), "{:?}", done.errors);
        assert!(!m.call_in_flight());
    }

    #[test]
    fn stop_ends_a_program_the_script_waits_for() {
        let mut m = manager(r#"command "wait" "Wait" => |ed| { ed.shell("sleep 20"); };"#);
        let c = Core::from_text("x");
        start(&mut m, "wait", &c);
        std::thread::sleep(Duration::from_millis(200));
        let began = Instant::now();
        m.stop_calls();
        let done = finish(&mut m, Duration::from_secs(5));
        assert!(began.elapsed() < Duration::from_secs(2), "stopping took {:?}", began.elapsed());
        assert!(done.errors[0].contains("was stopped"), "{:?}", done.errors);
    }

    #[test]
    fn a_stop_that_comes_before_the_call_begins_still_counts() {
        let mut m = manager(r#"command "quick" "Quick" => |ed| { ed.insert("x"); };"#);
        let c = Core::from_text("");
        start(&mut m, "quick", &c);
        m.stop_calls();
        let done = finish(&mut m, Duration::from_secs(5));
        // either it was stopped before it began, or it was quick enough to be over first
        assert!(done.errors.is_empty() || done.errors[0].contains("stopped"), "{:?}", done.errors);
    }

    #[test]
    fn a_call_after_a_stop_runs_normally() {
        let mut m = manager(r#"command "quick" "Quick" => |ed| { ed.insert("x"); };"#);
        m.stop_calls();
        let mut c = Core::from_text("");
        run(&mut m, "quick", "", &mut c).unwrap();
        assert_eq!(text(&c), "x");
    }

    #[test]
    fn reads_after_writes_see_the_writes() {
        let mut m = manager(
            r#"
            command "chain" "Read what was written" => |ed| {
                ed.insert_line(1, "first");
                ed.set_line(2, ed.line(1) + "!");
                ed.insert_line(3, "lines: " + ed.line_count());
            };
        "#,
        );
        let mut c = Core::from_text("old");
        run(&mut m, "chain", "", &mut c).unwrap();
        assert_eq!(text(&c), "first\nfirst!\nlines: 2");
    }

    #[test]
    fn a_command_that_is_gone_says_so() {
        let mut m = manager(r#"command "here" "Here" => |ed| { };"#);
        let c = Core::from_text("");
        m.call("ghost".to_string(), Target::Command("ghost".to_string()), String::new(), c.script_snapshot(), 0).unwrap();
        let done = finish(&mut m, Duration::from_secs(5));
        assert!(done.errors[0].contains("no command `ghost`"), "{:?}", done.errors);
    }

    #[test]
    fn the_config_loads_while_a_script_runs_later_calls_wait_their_turn() {
        let mut m = manager(r#"command "slow" "Wait" => |ed| { ed.shell("sleep 0.5"); };"#);
        let c = Core::from_text("");
        start(&mut m, "slow", &c);
        std::fs::write(&m.config_path, r#"command "slow" "Wait" => |ed| { }; set tab_size = 7;"#).unwrap();
        let began = Instant::now();
        m.reload_config();
        assert!(began.elapsed() < Duration::from_millis(100), "asking for a reload took {:?}", began.elapsed());
        assert!(m.settle(Duration::from_secs(10)));
        assert_eq!(m.config.opt.tab_size, Some(7));
        let done = finish(&mut m, Duration::from_secs(5));
        assert!(done.errors.is_empty(), "{:?}", done.errors);
    }
}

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
//! The config runs once per load. What it defines is kept, and the editor calls it later. A
//! call gets the editor for its own duration only: the host takes the core editor out of its
//! place, puts it in a slot the `ed` handle reads, and puts it back afterwards, so a script can
//! never hold on to it. Everything a script does to the text is one undo step and goes through
//! the same code the keys use, so the recovery journal sees it. A call ends after
//! `TIME_LIMIT` or `MAX_OPS` steps, whichever comes first, and what it did up to then stays.

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use oxidy_core::{CmdInfo, CmdSource, Editor as Core, Pos};
use rhai::{Array, Dynamic, Engine, EvalAltResult, FnPtr, Map, Position, AST};

type Res<T> = Result<T, Box<EvalAltResult>>;

/// How long one command or hook may run.
pub const TIME_LIMIT: Duration = Duration::from_millis(1500);
/// How many steps one command or hook may take.
pub const MAX_OPS: u64 = 10_000_000;
/// How long a shell command started by a script may run.
const SHELL_LIMIT: Duration = Duration::from_secs(5);
/// How long one command or hook may wait for programs in all. The wait does not count against
/// `TIME_LIMIT`, so without this a loop around `ed.shell` would never be stopped.
const SHELL_BUDGET: Duration = Duration::from_secs(8);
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
}

/// A hook from `hook save => |ed, path| { ... };`
#[derive(Clone)]
pub struct ScriptHook {
    pub kind: HookKind,
    pub func: FnPtr,
}

/// Everything the running config defined.
#[derive(Clone, Default)]
pub struct Scripts {
    pub commands: Vec<ScriptCommand>,
    pub hooks: Vec<ScriptHook>,
}

impl Scripts {
    pub fn command(&self, name: &str) -> Option<&ScriptCommand> {
        self.commands.iter().find(|c| c.name == name)
    }

    pub fn has_hook(&self, kind: HookKind) -> bool {
        self.hooks.iter().any(|h| h.kind == kind)
    }

    pub fn hooks_of(&self, kind: HookKind) -> impl Iterator<Item = &ScriptHook> {
        self.hooks.iter().filter(move |h| h.kind == kind)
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
];

/// The command info the core lists for the host's commands and for a script's.
pub fn command_infos(scripts: &Scripts) -> Vec<CmdInfo> {
    let mut v = Vec::new();
    for (names, args, doc) in HOST_COMMANDS {
        let mut c = CmdInfo::new(names[0], args, doc, CmdSource::Host);
        c.aliases = names[1..].iter().map(|s| s.to_string()).collect();
        v.push(c);
    }
    for s in &scripts.commands {
        v.push(CmdInfo::new(&s.name, "", &s.doc, CmdSource::Script));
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

// ----- the handle scripts work through -----

struct Shared {
    /// The editor, while a script runs.
    slot: RefCell<Option<Core>>,
    /// When the running script has to stop.
    deadline: Cell<Option<Instant>>,
    /// Values scripts keep between calls.
    vars: RefCell<Map>,
    running: Cell<bool>,
    /// How much time the running script may still spend waiting for programs.
    shell_left: Cell<Duration>,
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
        let mut slot = self.0.slot.try_borrow_mut().map_err(|_| fail("the editor is busy"))?;
        match slot.as_mut() {
            Some(c) => f(c),
            None => Err(fail("`ed` only works while a command or a hook runs")),
        }
    }

    fn text_of<R>(&self, f: impl FnOnce(&Core) -> R) -> Res<R> {
        self.core(|c| Ok(f(c)))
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
    engine.register_fn("path", |ed: &mut Ed| ed.text_of(|c| c.doc().path.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()));
    engine.register_fn("name", |ed: &mut Ed| ed.text_of(|c| c.doc().name()));
    engine.register_fn("kind", |ed: &mut Ed| ed.text_of(|c| c.buffer_kind().to_string()));
    engine.register_fn("label", |ed: &mut Ed| ed.text_of(|c| c.buffer_label()));
    engine.register_fn("root", |ed: &mut Ed| ed.text_of(|c| c.tree.root.to_string_lossy().to_string()));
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
    engine.register_fn("mode", |ed: &mut Ed| ed.text_of(|c| c.mode_name().to_string()));
    engine.register_fn("selection", |ed: &mut Ed| ed.text_of(|c| c.selected_text()));
    engine.register_fn("word", |ed: &mut Ed| ed.text_of(|c| c.word_at_cursor()));
    engine.register_fn("modified", |ed: &mut Ed| ed.text_of(|c| c.doc().is_modified()));

    // writing
    engine.register_fn("insert", |ed: &mut Ed, text: &str| ed.core(|c| c.insert_text(text).map_err(fail)));
    engine.register_fn("set_line", |ed: &mut Ed, n: i64, text: &str| {
        let i = line_no(n)?;
        ed.core(|c| c.set_line(i, text).map_err(fail))
    });
    engine.register_fn("insert_line", |ed: &mut Ed, n: i64, text: &str| {
        let i = line_no(n)?;
        ed.core(|c| c.insert_lines(i, &[text.to_string()]).map_err(fail))
    });
    engine.register_fn("delete_lines", |ed: &mut Ed, first: i64, last: i64| {
        let (a, b) = (line_no(first)?, line_no(last)?);
        ed.core(|c| c.delete_lines(a, b).map_err(fail))
    });
    engine.register_fn("replace", |ed: &mut Ed, r1: i64, c1: i64, r2: i64, c2: i64, text: &str| {
        let (from, to) = (pos(r1, c1)?, pos(r2, c2)?);
        ed.core(|c| c.replace_range(from, to, text).map_err(fail))
    });
    engine.register_fn("move_to", |ed: &mut Ed, row: i64, col: i64| {
        let p = pos(row, col)?;
        ed.core(|c| c.move_to(p).map_err(fail))
    });
    engine.register_fn("keys", |ed: &mut Ed, keys: &str| {
        if keys.chars().count() > MAX_KEYS {
            return Err(fail(format!("that is more than {MAX_KEYS} characters of keys")));
        }
        ed.core(|c| {
            c.feed_keys(keys);
            Ok(())
        })
    });
    engine.register_fn("ex", |ed: &mut Ed, line: &str| {
        ed.core(|c| {
            c.ex(line);
            Ok(())
        })
    });
    engine.register_fn("message", |ed: &mut Ed, text: &str| {
        ed.core(|c| {
            c.set_message(text);
            Ok(())
        })
    });
    engine.register_fn("error", |ed: &mut Ed, text: &str| {
        ed.core(|c| {
            c.report_error(text);
            Ok(())
        })
    });
    engine.register_fn("open", |ed: &mut Ed, path: &str| {
        ed.core(|c| {
            c.host_open(path);
            Ok(())
        })
    });

    // views
    engine.register_fn("view", |ed: &mut Ed, label: &str, text: &str| ed.core(|c| c.show_text_view(label, text).map_err(fail)));
    engine.register_fn("view_key", |ed: &mut Ed, label: &str, key: &str, line: &str| {
        ed.core(|c| c.bind_view_key(label, key, line).map_err(fail))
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
        let dir = ed.text_of(|c| c.tree.root.clone())?;
        let (map, took) = run_shell(cmd, &dir, left.min(SHELL_LIMIT))?;
        ed.0.shell_left.set(left.saturating_sub(took));
        // waiting for a program is not the script running long
        if let Some(d) = ed.0.deadline.get() {
            ed.0.deadline.set(Some(d + took));
        }
        Ok(map)
    });
}

/// Runs `cmd` in `dir` and gives `#{ ok, code, out, err }`, and how long it took.
fn run_shell(cmd: &str, dir: &PathBuf, limit: Duration) -> Res<(Map, Duration)> {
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

/// The state shared by the engine's functions and the code that calls scripts.
pub struct ScriptHost {
    shared: Rc<Shared>,
}

impl ScriptHost {
    pub fn new() -> Self {
        ScriptHost {
            shared: Rc::new(Shared { slot: RefCell::new(None), deadline: Cell::new(None), vars: RefCell::new(Map::new()), running: Cell::new(false), shell_left: Cell::new(SHELL_BUDGET) }),
        }
    }

    /// Gives `engine` the `Editor` type, its methods and the limits.
    pub fn prepare(&self, engine: &mut Engine) {
        register_api(engine, &self.shared);
    }

    /// Stops what runs on this engine after `d`, for the config itself.
    pub fn limit(&self, d: Option<Duration>) {
        self.shared.deadline.set(d.map(|d| Instant::now() + d));
    }

    /// Calls `func` with the editor and `arg`. The text changes it makes are one undo step. An
    /// error from the script, a crash or a limit comes back as text for the echo line, and the
    /// editor is put back in order either way.
    pub fn call(&self, engine: &Engine, ast: &AST, func: &FnPtr, core: &mut Core, arg: &str) -> Result<Dynamic, String> {
        if self.shared.running.replace(true) {
            return Err("a script is already running".to_string());
        }
        let real = std::mem::replace(core, Core::new());
        *self.shared.slot.borrow_mut() = Some(real);
        self.shared.deadline.set(Some(Instant::now() + TIME_LIMIT));
        self.shared.shell_left.set(SHELL_BUDGET);
        if let Some(c) = self.shared.slot.borrow_mut().as_mut() {
            c.begin_group();
        }
        let ed = Ed(self.shared.clone());
        let arity = arity(ast, func);
        let outcome = catch_unwind(AssertUnwindSafe(|| match arity {
            0 => func.call::<Dynamic>(engine, ast, ()),
            1 => func.call::<Dynamic>(engine, ast, (ed,)),
            _ => func.call::<Dynamic>(engine, ast, (ed, arg.to_string())),
        }));
        let mut real = self.shared.slot.borrow_mut().take().expect("the editor stays in the slot while a script runs");
        self.shared.deadline.set(None);
        self.shared.running.set(false);
        real.end_all_groups();
        if outcome.is_err() {
            real.reset_after_panic();
        }
        *core = real;
        match outcome {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(describe(&e)),
            Err(p) => Err(format!("the script crashed: {}", panic_text(&p))),
        }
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
        EvalAltResult::ErrorTerminated(_, pos) => {
            with_line(*pos, format!("it ran longer than {} seconds and was stopped", TIME_LIMIT.as_secs_f32()))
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

    fn manager(script: &str) -> PluginManager {
        let dir = std::env::temp_dir().join(format!("oxidy-script-{}-{}", std::process::id(), rand_name()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.rhai"), script).unwrap();
        let mut m = PluginManager::with_path(dir.join("config.rhai"));
        m.load_config();
        m
    }

    fn rand_name() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        N.fetch_add(1, Ordering::Relaxed)
    }

    fn run(m: &PluginManager, name: &str, args: &str, core: &mut Core) -> Result<(), String> {
        let c = m.scripts.command(name).unwrap_or_else(|| panic!("no command {name}: {:?}", m.last_error)).clone();
        m.call_script(&c.func, core, args).map(|_| ())
    }

    fn text(c: &Core) -> String {
        c.text().to_string()
    }

    #[test]
    fn a_command_reads_and_changes_the_text() {
        let m = manager(
            r#"
            command "shout" "Make the line loud" => |ed, args| {
                let l = ed.line(ed.row());
                ed.set_line(ed.row(), l.to_upper() + args);
            };
        "#,
        );
        assert!(m.last_error.is_none(), "{:?}", m.last_error);
        let mut c = Core::from_text("one\ntwo\nthree");
        run(&m, "shout", "!", &mut c).unwrap();
        assert_eq!(text(&c), "ONE!\ntwo\nthree");
    }

    #[test]
    fn one_command_is_one_undo_step() {
        let m = manager(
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
        run(&m, "many", "", &mut c).unwrap();
        assert_eq!(text(&c), "z\nb\nz");
        c.feed_keys("u");
        assert_eq!(text(&c), "x\ny\nz", "one u undoes the whole command");
        c.feed_keys("<C-r>");
        assert_eq!(text(&c), "z\nb\nz");
    }

    #[test]
    fn a_command_can_type_keys_and_run_ex_lines() {
        let m = manager(
            r#"
            command "twice" "Double each line" => |ed| {
                ed.keys("yyp");
                ed.ex("s/o/0/");
                ed.move_to(1, 1);
            };
        "#,
        );
        let mut c = Core::from_text("foo\nbar");
        run(&m, "twice", "", &mut c).unwrap();
        assert_eq!(text(&c), "foo\nf0o\nbar");
        c.feed_keys("u");
        assert_eq!(text(&c), "foo\nbar");
    }

    #[test]
    fn an_endless_loop_is_stopped_and_the_editor_is_fine_afterwards() {
        let m = manager(r#"command "spin" "Loop forever" => |ed| { ed.set_line(1, "changed"); let i = 0; loop { i += 1; } };"#);
        let mut c = Core::from_text("start");
        let began = Instant::now();
        let err = run(&m, "spin", "", &mut c).unwrap_err();
        assert!(began.elapsed() < Duration::from_secs(5), "took {:?}", began.elapsed());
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
        let m = manager(r#"command "slow" "Sleep" => |ed| { loop { ed.shell("sleep 0.01"); } };"#);
        let mut c = Core::from_text("x");
        let began = Instant::now();
        let r = run(&m, "slow", "", &mut c);
        // waiting for programs does not count against the script, but only up to a budget
        assert!(began.elapsed() < Duration::from_secs(20), "{:?}", began.elapsed());
        let e = r.unwrap_err();
        assert!(e.contains("seconds on programs per run"), "{e}");
    }

    #[test]
    fn an_error_names_the_line_and_keeps_the_edits_before_it() {
        let m = manager("command \"bad\" \"Fails\" => |ed| {\n    ed.set_line(1, \"before\");\n    ed.line(99);\n};");
        let mut c = Core::from_text("x\ny");
        let err = run(&m, "bad", "", &mut c).unwrap_err();
        assert!(err.starts_with("line 3:"), "{err}");
        assert!(err.contains("past the end"), "{err}");
        assert_eq!(text(&c), "before\ny");
        c.feed_keys("u");
        assert_eq!(text(&c), "x\ny");
    }

    #[test]
    fn positions_count_from_one_and_zero_is_an_error() {
        let m = manager(r#"command "zero" "Bad line" => |ed| { ed.line(0); };"#);
        let mut c = Core::from_text("x");
        let err = run(&m, "zero", "", &mut c).unwrap_err();
        assert!(err.contains("count from 1"), "{err}");
    }

    #[test]
    fn values_stay_between_calls() {
        let m2 = manager(r#"command "count" "Count" => |ed| { let n = ed.get_var("n"); if n == () { n = 0; } ed.set_var("n", n + 1); ed.insert(n.to_string()); };"#);
        let mut c = Core::from_text("");
        run(&m2, "count", "", &mut c).unwrap();
        run(&m2, "count", "", &mut c).unwrap();
        assert_eq!(text(&c), "01");
    }

    #[test]
    fn a_syntax_error_in_the_config_at_startup_is_reported() {
        let m = manager("command \"a\" \"b\" => |ed| { ed.insert(\"x\" };");
        let e = m.last_error.clone().expect("a config that does not compile has to say so");
        assert!(e.contains("line 1"), "{e}");
    }

    #[test]
    fn a_read_only_view_refuses_script_edits_without_breaking() {
        let m = manager(r#"command "poke" "Edit" => |ed| { ed.insert("x"); };"#);
        let mut c = Core::from_text("text");
        c.ex("scratch");
        c.doc_mut().readonly = true;
        let err = run(&m, "poke", "", &mut c).unwrap_err();
        assert!(err.contains("read-only"), "{err}");
    }

    #[test]
    fn views_made_by_a_script_have_keys_of_their_own() {
        let m = manager(
            r#"
            command "todo" "Show the list" => |ed| {
                ed.view("*todo*", "buy milk\nwrite config\n");
                ed.view_key("*todo*", "x", "set number");
            };
        "#,
        );
        let mut c = Core::from_text("file");
        run(&m, "todo", "", &mut c).unwrap();
        assert_eq!(c.doc().label.as_deref(), Some("*todo*"));
        assert_eq!(c.text().line_string(0), "buy milk");
        c.feed_keys("x");
        assert!(c.opts.number, "the view key ran its Ex line");
    }

    #[test]
    fn shell_gives_the_output_and_the_exit_status() {
        let m = manager(
            r#"
            command "sh" "Run a program" => |ed, args| {
                let r = ed.shell(args);
                ed.insert(r.out + "|" + r.code + "|" + r.ok);
            };
        "#,
        );
        let mut c = Core::from_text("");
        run(&m, "sh", "printf hi; exit 3", &mut c).unwrap();
        assert_eq!(text(&c), "hi|3|false");
    }

    #[test]
    fn a_command_with_no_parameters_or_one_still_runs() {
        let m = manager(
            r#"
            command "none" "No parameters" => || { };
            command "one" "One parameter" => |ed| { ed.insert("1"); };
            command "two" "Two parameters" => |ed, args| { ed.insert(args); };
        "#,
        );
        let mut c = Core::from_text("");
        run(&m, "none", "a", &mut c).unwrap();
        run(&m, "one", "a", &mut c).unwrap();
        run(&m, "two", "b", &mut c).unwrap();
        assert_eq!(text(&c), "1b");
    }

    #[test]
    fn names_are_checked_when_the_config_runs() {
        for (name, why) in [("w", "built-in"), ("buffer-next", "built-in"), ("gstatus", "built-in"), ("1abc", "start with a letter"), ("a b", "has ` ` in it")] {
            let m = manager(&format!("command \"{name}\" \"Nope\" => |ed| {{ }};"));
            let e = m.last_error.clone().unwrap_or_default();
            assert!(e.contains(why), "{name}: {e}");
            assert!(m.scripts.commands.is_empty());
        }
        let m = manager("command \"a\" \"One\" => |ed| { };\ncommand \"a\" \"Two\" => |ed| { };");
        assert!(m.last_error.clone().unwrap_or_default().contains("twice"), "{:?}", m.last_error);
    }

    #[test]
    fn a_failed_reload_keeps_the_commands_that_ran_before() {
        let mut m = manager(r#"command "keep" "Stays" => |ed| { ed.insert("k"); };"#);
        std::fs::write(&m.config_path, r#"command "other" "Broken" => |ed| { ed.insert("o"); }; oxidy.nothing.here = ;"#).unwrap();
        assert!(!m.reload_config());
        assert!(m.scripts.command("keep").is_some());
        assert!(m.scripts.command("other").is_none());
        let mut c = Core::from_text("");
        run(&m, "keep", "", &mut c).unwrap();
        assert_eq!(text(&c), "k");
        // a good reload replaces them
        std::fs::write(&m.config_path, r#"command "other" "Fine" => |ed| { ed.insert("o"); };"#).unwrap();
        assert!(m.reload_config());
        assert!(m.scripts.command("keep").is_none());
        run(&m, "other", "", &mut c).unwrap();
        assert_eq!(text(&c), "ko");
    }

    #[test]
    fn hooks_are_collected_by_kind() {
        let m = manager(
            r#"
            hook open => |ed, path| { };
            hook save => |ed, path| { };
            hook save => |ed| { };
            hook mode => |ed, mode| { };
            hook start => |ed| { };
        "#,
        );
        assert!(m.last_error.is_none(), "{:?}", m.last_error);
        assert_eq!(m.scripts.hooks_of(HookKind::Save).count(), 2);
        assert!(m.scripts.has_hook(HookKind::Open) && m.scripts.has_hook(HookKind::Mode) && m.scripts.has_hook(HookKind::Start));
        let bad = manager("hook saved => |ed| { };");
        assert!(bad.last_error.clone().unwrap().contains("did you mean `save`"), "{:?}", bad.last_error);
    }

    #[test]
    fn a_hook_gets_its_argument() {
        let m = manager(r#"hook save => |ed, path| { ed.insert(path); };"#);
        let hook = m.scripts.hooks_of(HookKind::Save).next().unwrap().clone();
        let mut c = Core::from_text("");
        m.call_script(&hook.func, &mut c, "/tmp/a.rs").unwrap();
        assert_eq!(text(&c), "/tmp/a.rs");
    }

    #[test]
    fn script_commands_show_up_in_the_command_list_and_are_sent_to_the_host() {
        let m = manager(r#"command "my-cmd" "Does a thing" => |ed| { };"#);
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
        assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
        assert!(m.last_error.is_some());
    }
}

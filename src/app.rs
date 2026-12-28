use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxidy_core::{CmdlineKind, KeyEvent, Mode};
use crossterm::style::Color;

use crate::core::types::{Cursor, Direction, EditorEvent, Size};
use crate::core::editor::Editor;
use crate::core::commands::registry::{self as command, CommandManager};
use crate::plugins::plugin_manager::PluginManager;
use crate::plugins::script::{self, HookKind};
use crate::plugins::worker::{Done, Target};
use crate::assist::Assist;
use crate::ide::Ide;
use crate::ui::mode::mode_info;
use crate::render::Renderer;
use crate::input::InputHandler;
use crate::keymap::event::{InputEvent, Key, Modifiers};
use crate::plugins::config::Config;
use crate::log;
use crate::KeyRepeatState;

/// Walks up from `start` to the first directory that looks like a project
/// root. Returns `start` itself, and false, when none does.
pub fn find_project_root(start: &std::path::Path) -> (std::path::PathBuf, bool) {
    let mut dir = Some(start);
    while let Some(d) = dir {
        if [".git", "Cargo.toml", "package.json", "go.mod", "pyproject.toml"].iter().any(|m| d.join(m).exists()) {
            return (d.to_path_buf(), true);
        }
        dir = d.parent();
    }
    (start.to_path_buf(), false)
}

pub struct App {
    pub size: Size,
    pub editor: Editor,
    pub commands: CommandManager,
    pub plugins: PluginManager,
    /// Language servers.
    pub assist: Assist,
    pub renderer: Box<dyn Renderer>,
    pub input: Box<dyn InputHandler>,
    pub config: Config,
    pub key_repeat: KeyRepeatState,
    /// Running commands and the git views.
    pub ide: Ide,

    pub event_receiver: Receiver<EditorEvent>,

    /// `tab_size` last copied from the config into the editor, so a `:set`
    /// by the user survives until the config file changes.
    /// The options last applied to the editor, to notice what a new config changes.
    applied: crate::plugins::options::Options,
    /// The `PluginManager::generation` that `config` was copied from.
    config_generation: u64,
    /// The language servers the running ones were started from.
    applied_lsps: std::collections::HashMap<String, crate::plugins::lsp::LspConfig>,

    /// SIGTERM, SIGHUP and SIGINT set these; the main loop looks at them.
    signals: Vec<(i32, Arc<AtomicBool>)>,
    /// What the process exits with, and what to say on the way out.
    pub exit_code: i32,
    pub farewell: Option<String>,
    /// When recent panics were caught.
    panics: Vec<Instant>,
    /// Set when the editor must end after the current step.
    stop: bool,
    /// Since when reading input has been failing, as it does when the terminal is gone.
    input_failing_since: Option<Instant>,
    /// When closing the window was refused because of unsaved buffers.
    close_asked: Option<Instant>,
    /// Events that scripts have hooks for, waiting to run, with the argument each hook gets.
    hook_queue: Vec<(HookKind, String)>,
    /// The mode after the last key, to see when it changes.
    last_mode: &'static str,
    /// Set once the first config has been applied and the `start` hooks queued.
    started: bool,
    /// Commands and hooks waiting for the script thread, which runs one at a time.
    script_queue: VecDeque<QueuedCall>,
    /// The call the script thread is busy with, from when it was sent.
    script_running: Option<RunningCall>,
    /// How many calls led to the ones asked for now; keys typed reset it.
    chain_depth: u32,
}

/// A command or hook that has not been sent to the script thread yet.
struct QueuedCall {
    what: String,
    target: Target,
    arg: String,
    depth: u32,
}

struct RunningCall {
    what: String,
    since: Instant,
    /// True once the echo line said it is still running.
    announced: bool,
}

/// How many commands and hooks may wait for the script thread.
const MAX_QUEUED: usize = 32;
/// How many calls in a row may each have been caused by the one before.
const MAX_CHAIN: u32 = 16;
/// How long a script runs before the echo line says so.
const ANNOUNCE_AFTER: Duration = Duration::from_millis(300);

/// How many rounds of commands and hooks run after one key before the editor assumes scripts
/// keep triggering each other.
const MAX_ROUNDS: usize = 24;

fn hook_name(kind: HookKind) -> &'static str {
    HookKind::ALL.iter().find(|(_, k)| *k == kind).map(|(n, _)| *n).unwrap_or("?")
}

/// Turns a key from the terminal or window into the engine's key type.
/// Keys the engine has no use for are dropped here.
pub fn to_core_key(key: Key, mods: Modifiers) -> Option<KeyEvent> {
    // Cmd combinations belong to the system, not to vim
    if key == Key::Unknown || mods.super_key {
        return None;
    }

    let mut mods = mods;
    if let Key::Char(_) = key {
        // the char already reflects shift
        mods.shift = false;
    }

    Some(KeyEvent { key, mods })
}

/// The most work spent on queued keys before the screen is drawn.
const BATCH: Duration = Duration::from_millis(8);

impl App {
    pub fn new(size: Size, renderer: Box<dyn Renderer>, input: Box<dyn InputHandler>) -> Self {
        let commands = CommandManager::new();
        let mut plugins = PluginManager::new();
        let config = Config::default();

        let key_repeat = KeyRepeatState {
            last_movement: None
        };

        let (event_sender, event_receiver) = channel();

        let mut editor = Editor::new(event_sender);

        // the project root decides what the tree shows and what relative paths mean
        let (root, found) = find_project_root(&std::env::current_dir().unwrap_or_else(|_| ".".into()));
        let _ = std::env::set_current_dir(&root);
        editor.core.set_project_root(root);
        editor.core.tree.visible = found;
        editor.refresh_branch();

        if let Some(clip) = crate::clipboard::SystemClipboard::detect() {
            editor.core.set_clipboard(Box::new(clip));
        }

        plugins.load_config();
        plugins.start_watcher().unwrap();

        // unsaved buffers are copied to the state directory while the editor runs
        let journal_note = match crate::guard::state_dir() {
            Some(dir) => editor.core.enable_journal(&dir.join("recovery")).err().map(|e| format!("recovery is off: {e}")),
            None => Some("recovery is off: there is no state directory".to_string()),
        };
        if let Some(note) = journal_note {
            editor.core.report_error(note);
        }

        let mut signals = Vec::new();
        for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGHUP, signal_hook::consts::SIGINT] {
            let flag = Arc::new(AtomicBool::new(false));
            if signal_hook::flag::register(sig, flag.clone()).is_ok() {
                signals.push((sig, flag));
            }
        }

        Self {
            size,
            editor,
            commands,
            plugins,
            assist: Assist::new(),
            renderer,
            input,
            config,
            key_repeat,
            ide: Ide::default(),

            event_receiver,
            applied: Default::default(),
            config_generation: u64::MAX,
            applied_lsps: std::collections::HashMap::new(),
            signals,
            exit_code: 0,
            farewell: None,
            panics: Vec::new(),
            stop: false,
            input_failing_since: None,
            close_asked: None,
            hook_queue: Vec::new(),
            last_mode: "normal",
            started: false,
            script_queue: VecDeque::new(),
            script_running: None,
            chain_depth: 0,
        }
    }

    /// Makes `dir` the project: the tree shows it and relative paths start there.
    pub fn set_root(&mut self, dir: std::path::PathBuf) {
        let _ = std::env::set_current_dir(&dir);
        self.editor.core.set_project_root(dir);
        self.editor.core.tree.visible = true;
        self.editor.refresh_branch();
    }

    pub fn run(&mut self) {
        self.register_commands();
        loop {
            if !self.step_guarded() { break }
        }
    }

    /// `step`, with a panic turned into a message instead of the end of the program.
    pub fn step_guarded(&mut self) -> bool {
        let ran = self.guarded(|app| app.step());
        ran.unwrap_or(true) && !self.stop
    }

    /// Runs `f`. If it panics, the unsaved buffers are copied first, the editor goes back to
    /// a known state, and the user sees what happened. Three panics within a few seconds
    /// mean the same thing keeps failing, so the editor ends with everything saved to recovery.
    pub fn guarded<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> Option<R> {
        crate::guard::GUARDED.store(true, Ordering::SeqCst);
        let result = catch_unwind(AssertUnwindSafe(|| f(self)));
        crate::guard::GUARDED.store(false, Ordering::SeqCst);
        match result {
            Ok(v) => Some(v),
            Err(_) => {
                self.after_panic();
                None
            }
        }
    }

    fn after_panic(&mut self) {
        let what = crate::guard::take_last_panic().unwrap_or_else(|| "unknown panic".to_string());
        // The text is what matters, and a copy of it must not wait for anything else to work.
        let _ = catch_unwind(AssertUnwindSafe(|| self.editor.core.journal_flush()));
        let _ = catch_unwind(AssertUnwindSafe(|| self.editor.core.reset_after_panic()));
        // repaint everything, in case the frame was half written
        let size = self.size.clone();
        let _ = catch_unwind(AssertUnwindSafe(|| self.renderer.resize(size)));

        let now = Instant::now();
        self.panics.retain(|t| now.duration_since(*t) < Duration::from_secs(5));
        self.panics.push(now);
        if self.panics.len() >= 3 {
            self.stop = true;
            self.exit_code = 70;
            let log = crate::guard::crash_log().map(|p| format!(" Details are in {}.", p.display())).unwrap_or_default();
            self.farewell = Some(format!("Oxidy stopped after repeated internal errors: {what}.{log} Unsaved buffers were copied; start Oxidy and use :recover."));
        } else {
            self.editor.core.report_error(format!("internal error: {what} (unsaved buffers are copied for :recover)"));
        }
    }

    /// Looks for SIGTERM, SIGHUP or SIGINT. True when one arrived and the editor has stopped.
    pub fn poll_signal(&mut self) -> bool {
        let Some(sig) = self.pending_signal() else { return false };
        let name = match sig {
            signal_hook::consts::SIGHUP => "the terminal was closed",
            signal_hook::consts::SIGINT => "interrupted",
            _ => "told to stop",
        };
        self.emergency_stop(128 + sig, name);
        true
    }

    /// The signal that arrived since the last look, if any.
    fn pending_signal(&self) -> Option<i32> {
        self.signals.iter().find(|(_, f)| f.load(Ordering::Relaxed)).map(|(s, _)| *s)
    }

    /// Ends the editor without asking anyone: the terminal is gone or the process was told to stop.
    /// Unsaved buffers are copied and stay for `:recover`.
    fn emergency_stop(&mut self, code: i32, why: &str) {
        self.editor.core.journal_flush();
        self.assist.shutdown();
        self.exit_code = code;
        self.farewell = Some(format!("Oxidy ended: {why}. Unsaved buffers were copied; start Oxidy and use :recover."));
        self.stop = true;
    }

    /// The window's close button. False when there are unsaved buffers and the user has not
    /// asked twice: the first request only says what would be lost. The copies for `:recover`
    /// are up to date in both cases.
    pub fn request_close(&mut self) -> bool {
        let unsaved: Vec<String> = self.editor.core.docs.iter().filter(|d| d.needs_journal()).map(|d| d.name()).collect();
        if unsaved.is_empty() {
            self.editor.core.journal_close();
            self.assist.shutdown();
            return true;
        }
        let now = Instant::now();
        if self.close_asked.is_some_and(|t| now.duration_since(t) < Duration::from_secs(5)) {
            self.editor.core.journal_flush();
            self.assist.shutdown();
            return true;
        }
        self.close_asked = Some(now);
        self.editor.core.journal_flush();
        self.editor.core.report_error(format!("{} unsaved. Close again to quit, :recover keeps them", unsaved.join(", ")));
        false
    }

    /// Takes in what servers and running commands have produced since the last frame.
    /// The window calls this on a timer and redraws only when it returns true.
    pub fn poll_async(&mut self) -> bool {
        let c = self.poll_plugin_events();
        let a = self.assist.sync(&mut self.editor, &self.config);
        let b = self.ide.poll(&mut self.editor);
        let d = self.safety_tick();
        a || b || c || d
    }

    /// Copies unsaved buffers when it is time, and looks for files that changed on disk.
    fn safety_tick(&mut self) -> bool {
        self.editor.core.journal_tick();
        let changes = self.editor.core.check_disk();
        for path in &changes.reloaded {
            self.editor.syntax.forget(&path.to_string_lossy());
        }
        changes.notified || !changes.reloaded.is_empty()
    }

    /// One pass of the main loop. Returns false when the editor should exit.
    ///
    /// Keys that are already waiting are all handled before the screen is drawn, up to
    /// `BATCH` of work, so a held key or a long paste costs one frame per batch and not one
    /// per key. Host requests and editor events run after every key, so a key that opens a
    /// file or quits is finished before the next one is read.
    pub fn step(&mut self) -> bool {
        crate::guard::beat();
        if self.poll_signal() {
            return false;
        }
        let started = Instant::now();
        let mut handled = self.handle_input_event(true);
        if self.input_failing_since.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
            self.emergency_stop(129, "the terminal stopped answering");
            return false;
        }

        self.poll_plugin_events();
        loop {
            self.run_host_requests();
            if !self.drain_editor_events() {
                return false;
            }
            // a write that the drain just saw can have a hook
            self.run_host_requests();
            if !handled || started.elapsed() >= BATCH {
                break;
            }
            self.sync_viewport();
            handled = self.handle_input_event(false);
        }
        self.poll_async();
        if !self.drain_editor_events() {
            return false;
        }

        self.sync_viewport();

        self.renderer.begin_frame();
        self.renderer.draw_buffer(&self.editor, &self.config);
        self.renderer.end_frame();

        true
    }

    /// Handles what the engine reported. False when the editor should exit.
    fn drain_editor_events(&mut self) -> bool {
        while let Ok(event) = self.event_receiver.try_recv() {
            match event {
                EditorEvent::QuitRequested => {
                    // buffers still unsaved at this point were discarded on purpose (:q!)
                    self.editor.core.journal_close();
                    self.assist.shutdown();
                    return false;
                }
                EditorEvent::SaveRequested(id) => {
                    self.assist.saved(&self.editor, id.0 as usize);
                    if self.plugins.scripts.has_hook(HookKind::Save) {
                        if let Some(path) = self.editor.core.buffer_path(id.0 as usize) {
                            self.hook_queue.push((HookKind::Save, path));
                        }
                    }
                }
                EditorEvent::None => {}
            }
        }
        true
    }

    pub fn handle_input(&mut self, input: InputEvent) {
        match input {
            InputEvent::Key { key, modifiers } if modifiers.super_key && !modifiers.ctrl && !modifiers.alt => {
                self.system_shortcut(key);
            }
            InputEvent::Key { key, modifiers } => {
                if let Some(event) = to_core_key(key, modifiers) {
                    self.editor.feed_key(event);
                }
            }
            InputEvent::Paste(text) => self.editor.core.paste_text(&text),
            InputEvent::Scroll(direction) => {
                let lines = match direction {
                    Direction::Down => 3,
                    Direction::Up => -3,
                    _ => 0,
                };
                let natural = self.config.opt.natural_scroll.unwrap_or(false);
                self.editor.scroll_lines(if natural { -lines } else { lines });
            }
            InputEvent::Resize { cols, rows } => {
                self.size = Size { cols, rows };
                self.renderer.resize(self.size.clone());
            }
            InputEvent::Mouse(_) => {}
        }
    }

    /// Cmd+V pastes, Cmd+C and Cmd+X copy and cut the selection. Other Cmd keys belong to the system.
    fn system_shortcut(&mut self, key: Key) {
        let core = &mut self.editor.core;
        match key {
            Key::Char('v') => {
                if let Some(text) = core.clipboard_text() {
                    core.paste_text(&text);
                }
            }
            Key::Char('c') if matches!(core.mode, oxidy_core::Mode::Visual(_)) => core.feed_keys("\"+y"),
            Key::Char('x') if matches!(core.mode, oxidy_core::Mode::Visual(_)) => core.feed_keys("\"+d"),
            _ => {}
        }
    }

    /// Reads one event and handles it. With `wait` the read may take up to one tick.
    /// True when an event was handled.
    fn handle_input_event(&mut self, wait: bool) -> bool {
        let polled = if wait { self.input.poll() } else { self.input.poll_ready() };
        let input = match polled {
            Ok(Some(ev)) => {
                self.input_failing_since = None;
                ev
            }
            Ok(None) => {
                self.input_failing_since = None;
                return false;
            }
            Err(_) => {
                self.input_failing_since.get_or_insert_with(Instant::now);
                return false;
            }
        };

        self.chain_depth = 0;
        self.handle_input(input);
        true
    }

    /// Runs what the engine handed back: files to open, Ex commands it does not know, and the
    /// hooks that events asked for. A command or hook can cause more of the same, so this goes
    /// round until nothing is left, up to `MAX_ROUNDS`.
    fn run_host_requests(&mut self) {
        for _ in 0..MAX_ROUNDS {
            self.collect_hook_events();
            if self.editor.pending_open.is_empty() && self.editor.pending_ex.is_empty() && self.hook_queue.is_empty() {
                return;
            }
            for path in std::mem::take(&mut self.editor.pending_open) {
                self.open_file(path);
            }
            for line in std::mem::take(&mut self.editor.pending_ex) {
                self.run_ex_request(&line);
            }
            for (kind, arg) in std::mem::take(&mut self.hook_queue) {
                self.queue_call(format!("hook {}", hook_name(kind)), Target::Hooks(kind), arg);
            }
        }
        self.editor.pending_open.clear();
        self.editor.pending_ex.clear();
        self.hook_queue.clear();
        self.editor.core.report_error(format!("scripts kept triggering each other for {MAX_ROUNDS} rounds; the rest was dropped"));
    }

    /// Turns what happened since the last look into hook events: files opened, a mode change.
    fn collect_hook_events(&mut self) {
        let opened = std::mem::take(&mut self.editor.pending_opened);
        if self.plugins.scripts.has_hook(HookKind::Open) {
            self.hook_queue.extend(opened.into_iter().map(|p| (HookKind::Open, p)));
        }
        let mode = self.editor.core.mode_name();
        if mode != self.last_mode {
            self.last_mode = mode;
            if self.plugins.scripts.has_hook(HookKind::Mode) {
                self.hook_queue.push((HookKind::Mode, mode.to_string()));
            }
        }
    }

    /// One Ex line the core passed on.
    fn run_ex_request(&mut self, line: &str) {
        let mut words = line.split_whitespace().map(|s| s.to_string());
        let Some(name) = words.next() else { return };
        let args: Vec<String> = words.collect();

        let rest = line.trim_start()[name.len()..].to_string();
        if self.plugins.scripts.has_command(&name) {
            self.queue_call(name.clone(), Target::Command(name), rest.trim().to_string());
            return;
        }
        if name == "script-stop" {
            self.stop_scripts();
            return;
        }
        if name == "config" {
            // the config file, made folder and all if it is not there yet
            let path = self.plugins.config_path.clone();
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            self.open_file(path.to_string_lossy().to_string());
            return;
        }
        if self.ide.handle(&name, &rest, &mut self.editor) {
            return;
        }
        if self.assist.handle(&name, &rest, &mut self.editor) {
            return;
        }

        if self.commands.contains(&name) {
            let _ = self.commands.execute(&name, args, &mut self.editor);
        } else {
            self.editor.core.report_error(format!("E492: Not an editor command: {}", line));
        }
    }

    /// Asks for a command or the hooks of an event to run. They run on the script thread, one at
    /// a time, so a slow one only holds up the ones behind it, never the editor.
    fn queue_call(&mut self, what: String, target: Target, arg: String) {
        let depth = self.chain_depth;
        if depth > MAX_CHAIN {
            self.script_queue.clear();
            self.editor.core.report_error("scripts kept calling each other; the rest was dropped");
            return;
        }
        // only the latest mode matters to a hook that has not started yet
        if target == Target::Hooks(HookKind::Mode) {
            if let Some(q) = self.script_queue.iter_mut().find(|q| q.target == target) {
                q.arg = arg;
                return;
            }
        }
        if self.script_queue.len() >= MAX_QUEUED {
            self.editor.core.report_error(format!("{what}: too many scripts are waiting; this one was dropped"));
            return;
        }
        self.script_queue.push_back(QueuedCall { what, target, arg, depth });
        self.pump_scripts();
    }

    /// Sends the next waiting call to the script thread when it is idle. The call works on the
    /// buffer as it is now.
    fn pump_scripts(&mut self) {
        while !self.plugins.call_in_flight() {
            let Some(q) = self.script_queue.pop_front() else { return };
            let snap = self.editor.core.script_snapshot();
            let what = q.what.clone();
            match self.plugins.call(q.what, q.target, q.arg, snap, q.depth) {
                Ok(()) => self.script_running = Some(RunningCall { what, since: Instant::now(), announced: false }),
                Err(e) => self.editor.core.report_error(format!("{what}: {e}")),
            }
        }
    }

    /// `:script-stop`: ends the call that runs and drops the ones that wait.
    fn stop_scripts(&mut self) {
        let waiting = self.script_queue.len();
        self.script_queue.clear();
        if self.plugins.call_in_flight() {
            self.plugins.stop_calls();
            self.editor.core.set_message("stopping the script");
        } else if waiting > 0 {
            self.editor.core.set_message(format!("dropped {waiting} waiting script{}", if waiting == 1 { "" } else { "s" }));
        } else {
            self.editor.core.set_message("no script is running");
        }
    }

    /// Does what finished calls changed, as one undo step each, and starts the next waiting
    /// call. True when something was done.
    fn poll_scripts(&mut self) -> bool {
        let mut any = false;
        while let Some(done) = self.plugins.take_done() {
            any = true;
            self.replay(done);
        }
        if let Some(r) = self.script_running.as_mut() {
            if !r.announced && r.since.elapsed() >= ANNOUNCE_AFTER {
                r.announced = true;
                let text = format!("{} is still running; :script-stop ends it", r.what);
                self.editor.core.set_message(text);
                any = true;
            }
        }
        self.pump_scripts();
        any
    }

    fn replay(&mut self, done: Done) {
        let Done { what, snap, ops, errors, depth } = done;
        let announced = self.script_running.take().is_some_and(|r| r.announced);
        let applied = catch_unwind(AssertUnwindSafe(|| self.editor.core.apply_script_ops(&snap, &ops)));
        let result = match applied {
            Ok(r) => r,
            Err(_) => {
                let _ = catch_unwind(AssertUnwindSafe(|| self.editor.core.reset_after_panic()));
                Err("its changes could not be applied".to_string())
            }
        };
        self.editor.sync();
        // what the changes cause (a mode change, a file opened) is one step further from a key
        self.chain_depth = depth + 1;

        let mut problems = errors;
        if let Err(e) = result {
            problems.push(e);
        }
        if let Some(first) = problems.first() {
            let more = problems.len() - 1;
            let tail = if more == 0 { String::new() } else { format!(" (and {more} more)") };
            self.editor.core.report_error(format!("{what}: {first}{tail}"));
        } else if announced && !ops.iter().any(|o| matches!(o, oxidy_core::ScriptOp::Message(_) | oxidy_core::ScriptOp::Error(_))) {
            self.editor.core.set_message(format!("{what} finished"));
        }
    }

    /// Tells the engine how many cells the screen has.
    fn sync_viewport(&mut self) {
        let (rows, cols) = self.renderer.area();
        if self.editor.core.geometry().rows != rows || self.editor.core.geometry().cols != cols {
            self.editor.core.set_area(rows, cols);
        }
    }

    /// Picks up a reloaded config file. True when the config changed.
    fn poll_plugin_events(&mut self) -> bool {
        let reloaded = self.plugins.poll_reload();
        if let Some(error) = self.plugins.last_error.take() {
            self.editor.core.report_error(format!("config: {error}"));
        }
        let ran = self.poll_scripts();
        if self.plugins.generation == self.config_generation {
            return ran;
        }
        self.config_generation = self.plugins.generation;
        self.config = self.plugins.config.clone();
        self.apply_config();
        self.editor.core.set_host_commands(script::command_infos(&self.plugins.scripts));
        if !self.started {
            self.started = true;
            if self.plugins.scripts.has_hook(HookKind::Start) {
                self.hook_queue.push((HookKind::Start, String::new()));
            }
        }
        if reloaded {
            self.editor.core.set_message("config reloaded");
        }
        // mistakes that did not stop the load: the first one, and how many more there are
        if let Some(first) = self.plugins.warnings.first() {
            let more = self.plugins.warnings.len() - 1;
            let tail = if more == 0 { String::new() } else { format!(" (and {more} more)") };
            self.editor.core.report_error(format!("config: {first}{tail}"));
        }
        true
    }

    /// Hands the options that the editor itself owns to it. Each one is set only when the
    /// config says something different from last time, so a `:set` stays until the config
    /// is changed on that option.
    fn apply_config(&mut self) {
        // a `:set` on one buffer stays until the config changes that option; then the new value
        // reaches the buffer too
        let (new, old) = (&self.config.opt, &self.applied);
        let (tab, tabs, ai, si) = (
            new.tab_size != old.tab_size,
            new.expand_tab != old.expand_tab,
            new.autoindent != old.autoindent,
            new.smart_indent != old.smart_indent,
        );
        self.config.opt.apply(&mut self.applied, &mut self.editor.core.opts);
        if tab || tabs || ai || si {
            self.editor.core.forget_local(|l| {
                if tab {
                    l.tab_width = None;
                    l.shift_width = None;
                }
                if tabs {
                    l.expand_tab = None;
                }
                if ai {
                    l.autoindent = None;
                }
                if si {
                    l.smart_indent = None;
                }
            });
        }
        self.editor.core.set_lang_opts(self.config.langs.clone());
        self.editor.core.set_bindings(&self.config.bindings);
        // the gutter and the tab stops may have changed width
        self.editor.core.refresh_layout();
        // running servers were started from the old commands
        if self.config.lsps != self.applied_lsps {
            self.applied_lsps = self.config.lsps.clone();
            self.assist.handle("lsp", "restart", &mut self.editor);
        }
    }

    pub fn open_file(&mut self, path: String) {
        self.config = self.plugins.config.clone();
        // language servers and diagnostics identify files by absolute path
        let path = std::fs::canonicalize(&path).map(|p| p.to_string_lossy().to_string()).unwrap_or(path);

        if let Err(error) = self.editor.open_path(&path) {
            log!("Could not open {}: {}", path, error);
            self.editor.core.report_error(format!("Could not open {}: {}", path, error));
            return;
        }
    }

    /// Commands the core does not have: the host's own, run from `:name args`.
    pub fn register_commands(&mut self) {}
}

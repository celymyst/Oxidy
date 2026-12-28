//! The thread that runs the config and the scripts.
//!
//! Rhai's engine and the functions a config defines can not leave the thread that made them, so
//! that thread owns them for good. The editor sends it requests (load the config, run a command
//! or the hooks of an event) and gets plain data back: a new `Config`, or the changes a script
//! made. Nothing a script does can hold up the editor; the worst it can do is make the next
//! script wait.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use oxidy_core::{ScriptOp, ScriptSnapshot};
use rhai::{
    module_resolvers::FileModuleResolver,
    serde::{from_dynamic, to_dynamic},
    Dynamic, Engine, FnPtr, Scope, AST,
};

use crate::plugins::config::{Config, Legacy};
use crate::plugins::dsl::{self, Collected};
use crate::plugins::options::Options;
use crate::plugins::plugin_manager::tidy;
use crate::plugins::script::{HookKind, ScriptHost, Scripts, ScriptsInfo, TIME_LIMIT};
use crate::plugins::theme::Theme;

/// What to run.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// The command with this name.
    Command(String),
    /// All hooks of this kind, in the order the config has them.
    Hooks(HookKind),
}

/// One command or hook to run on a copy of the buffer.
pub struct Call {
    /// What to call it when it fails, as the user reads it.
    pub what: String,
    pub target: Target,
    pub arg: String,
    pub snap: ScriptSnapshot,
    /// How many calls led to this one: a hook that a script's change woke has the depth of that
    /// script plus one.
    pub depth: u32,
    /// What the cancel counter read when the call was asked for.
    pub epoch: u64,
}

pub enum Request {
    /// Read the config file and run it. At startup a file that does not compile or fails still
    /// gives an answer, with the defaults and the reason; later it gives `Failed` and the running
    /// config stays.
    Load { startup: bool },
    Call(Call),
}

/// What a call did.
pub struct Done {
    pub what: String,
    /// The buffer the call started from, to compare with what the editor has when it is over.
    pub snap: ScriptSnapshot,
    pub ops: Vec<ScriptOp>,
    pub errors: Vec<String>,
    pub depth: u32,
}

pub enum Reply {
    Loaded { startup: bool, config: Box<Config>, warnings: Vec<String>, scripts: ScriptsInfo, error: Option<String> },
    /// The file did not compile or failed while running; the old config stays.
    Failed(String),
    /// The file could not be read, as when a save is half way; a later event brings the new one.
    Unchanged,
    Done(Box<Done>),
}

/// Runs on its own thread until the editor drops its end of the channel.
pub fn run(path: PathBuf, requests: Receiver<Request>, replies: Sender<Reply>, cancel: Arc<AtomicU64>) {
    let mut worker = Worker::new(path, cancel);
    while let Ok(request) = requests.recv() {
        let reply = match request {
            Request::Load { startup } => catch_unwind(AssertUnwindSafe(|| worker.load(startup)))
                .unwrap_or_else(|_| Reply::Failed("the script thread crashed while reading the config".to_string())),
            Request::Call(call) => {
                let (what, snap, depth) = (call.what.clone(), call.snap.clone(), call.depth);
                let done = catch_unwind(AssertUnwindSafe(|| worker.call(call))).unwrap_or_else(|_| Done {
                    what,
                    snap,
                    ops: Vec::new(),
                    errors: vec!["the script thread crashed".to_string()],
                    depth,
                });
                Reply::Done(Box::new(done))
            }
        };
        if replies.send(reply).is_err() {
            return;
        }
    }
}

struct Worker {
    engine: Engine,
    /// The commands and hooks belong to this.
    ast: AST,
    path: PathBuf,
    scripts: Scripts,
    host: ScriptHost,
    /// What the statements (`set`, `lang`, `theme` and so on) collect while a script runs.
    collected: Arc<Mutex<Collected>>,
}

impl Worker {
    fn new(path: PathBuf, cancel: Arc<AtomicU64>) -> Self {
        let mut engine = Engine::new();
        engine.set_module_resolver(resolver(&path));
        let collected = Arc::new(Mutex::new(Collected::default()));
        dsl::register(&mut engine, collected.clone());
        let host = ScriptHost::new(cancel);
        host.prepare(&mut engine);
        let ast = engine.compile("").expect("the empty script compiles");
        Worker { engine, ast, path, scripts: Scripts::default(), host, collected }
    }

    fn load(&mut self, startup: bool) -> Reply {
        let source = match std::fs::read_to_string(&self.path) {
            Ok(s) => s,
            Err(_) if startup => String::new(),
            // saved by rename, or removed: a later event brings the new file
            Err(_) => return Reply::Unchanged,
        };
        let mut error = None;
        let ast = match self.engine.compile(&source) {
            Ok(ast) => ast,
            Err(e) => {
                let msg = tidy(&e.to_string());
                if !startup {
                    return Reply::Failed(msg);
                }
                error = Some(msg);
                self.engine.compile("").expect("the empty script compiles")
            }
        };
        match self.evaluate(&ast) {
            Ok((config, warnings, scripts)) => {
                self.ast = ast;
                self.scripts = scripts;
                Reply::Loaded { startup, config: Box::new(config), warnings, scripts: self.scripts.info(), error }
            }
            Err(e) if startup => {
                self.scripts = Scripts::default();
                Reply::Loaded {
                    startup,
                    config: Box::new(Config::default()),
                    warnings: Vec::new(),
                    scripts: ScriptsInfo::default(),
                    error: Some(e),
                }
            }
            Err(e) => Reply::Failed(e),
        }
    }

    fn call(&mut self, call: Call) -> Done {
        let funcs: Vec<FnPtr> = match &call.target {
            Target::Command(name) => self.scripts.command(name).map(|c| vec![c.func.clone()]).unwrap_or_default(),
            Target::Hooks(kind) => self.scripts.hooks_of(*kind).map(|h| h.func.clone()).collect(),
        };
        let outcome = if funcs.is_empty() {
            let errors = match &call.target {
                Target::Command(name) => vec![format!("there is no command `{name}` in the running config")],
                Target::Hooks(_) => Vec::new(),
            };
            crate::plugins::script::Outcome { ops: Vec::new(), errors }
        } else {
            self.host.run(&self.engine, &self.ast, &funcs, &call.snap, &call.arg, call.epoch)
        };
        Done { what: call.what, snap: call.snap, ops: outcome.ops, errors: outcome.errors, depth: call.depth }
    }

    fn evaluate(&mut self, ast: &AST) -> Result<(Config, Vec<String>, Scripts), String> {
        let base = Config::default();
        // imported files are read again, not taken from the last run
        self.engine.set_module_resolver(resolver(&self.path));
        *self.collected.lock().unwrap() = Collected::default();

        let mut scope = Scope::new();
        let mut oxidy = to_dynamic(Legacy::default()).map_err(|e| e.to_string())?.cast::<rhai::Map>();
        // sections the old form had and that do nothing now: present, so a script that touches them still runs
        for gone in ["keymap", "statusbar"] {
            oxidy.insert(gone.into(), Dynamic::from_map(rhai::Map::new()));
        }
        scope.set_value("oxidy", Dynamic::from_map(oxidy));

        // a config that loops forever fails to load instead of freezing the editor
        self.host.limit(Some(TIME_LIMIT));
        let ran = self.engine.eval_ast_with_scope::<()>(&mut scope, ast);
        self.host.limit(None);
        let mut state = std::mem::take(&mut *self.collected.lock().unwrap());
        ran.map_err(|e| tidy(&e.to_string()))?;
        let value = scope.get_value::<Dynamic>("oxidy").unwrap_or(Dynamic::UNIT);
        let legacy = read_legacy(&value, &mut state.warnings)?;

        // the older form is the base; the statements win where both say something
        let scripts = Scripts { commands: std::mem::take(&mut state.commands), hooks: std::mem::take(&mut state.hooks) };
        let mut warnings = std::mem::take(&mut state.warnings);
        let mut themes = legacy.themes.clone();
        for (name, t) in &state.themes {
            themes.insert(name.clone(), t.clone());
        }
        let mut lsps = legacy.lsps.clone();
        for (name, l) in &state.lsps {
            lsps.insert(name.clone(), l.clone());
        }
        let theme = state.colorscheme.as_ref().map(|(n, _)| n.clone()).or(legacy.theme.clone());

        if let Some(name) = &theme {
            let known = |n: &str| Theme::named(n).is_some() || themes.contains_key(n);
            if !known(name) {
                let mut names: Vec<String> = vec!["dark".into(), "light".into()];
                names.extend(themes.keys().cloned());
                let near = dsl::nearest(name, names.iter().map(|n| n.as_str()))
                    .map(|n| format!(", did you mean `{n}`?"))
                    .unwrap_or_default();
                let list = names.join(", ");
                match &state.colorscheme {
                    Some((_, pos)) => {
                        let line = pos.line().map(|l| format!("line {l}: ")).unwrap_or_default();
                        return Err(format!("{line}there is no theme `{name}`{near} (known: {list})"));
                    }
                    None => warnings.push(format!("oxidy.theme: there is no theme `{name}`{near}, so the dark theme is used")),
                }
            }
        }

        let conf = Config {
            opt: state.opt.merge(&legacy.opt),
            theme,
            themes,
            lsps,
            langs: state.langs,
            bindings: state.bindings,
        };
        Ok((conf.merge(&base), warnings, scripts))
    }
}

/// Reads the `oxidy` object back after the script ran. A key it does not know, or a setting of
/// the wrong kind, is named; the first is a warning, the second stops the load.
fn read_legacy(value: &Dynamic, warnings: &mut Vec<String>) -> Result<Legacy, String> {
    let Some(map) = value.read_lock::<rhai::Map>().map(|m| m.clone()) else {
        return Err("`oxidy` was replaced by something that is not an object".to_string());
    };
    let known = |d: Dynamic| -> Vec<String> {
        d.try_cast::<rhai::Map>().map(|m| m.keys().map(|k| k.to_string()).collect()).unwrap_or_default()
    };
    let top = ["opt", "theme", "themes", "lsps"];
    for (key, v) in &map {
        let key = key.as_str();
        if top.contains(&key) {
            continue;
        }
        let untouched = v.read_lock::<rhai::Map>().is_some_and(|m| m.is_empty());
        let why = match key {
            "keymap" if untouched => continue,
            "statusbar" if untouched => continue,
            "keymap" => "does nothing now; use `map`, `leader` and `group`".to_string(),
            "statusbar" => "does nothing; the status line is not configurable".to_string(),
            _ => format!("is not a setting{}", near(key, &top)),
        };
        warnings.push(format!("oxidy.{key} {why}"));
    }

    if let Some(opt) = map.get("opt").and_then(|o| o.read_lock::<rhai::Map>().map(|m| m.clone())) {
        let names = known(to_dynamic(Options::default()).map_err(|e| e.to_string())?);
        for (key, v) in &opt {
            let key = key.as_str();
            if !names.iter().any(|n| n == key) {
                let pool: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
                warnings.push(format!("oxidy.opt.{key} is not an editor setting{}", near(key, &pool)));
                continue;
            }
            let mut one = rhai::Map::new();
            one.insert(key.into(), v.clone());
            if let Err(e) = from_dynamic::<Options>(&Dynamic::from_map(one)) {
                return Err(format!("oxidy.opt.{key} has the wrong kind of value: {}", tidy(&e.to_string())));
            }
        }
    }

    if let Some(themes) = map.get("themes").and_then(|o| o.read_lock::<rhai::Map>().map(|m| m.clone())) {
        let names = known(to_dynamic(Theme::default()).map_err(|e| e.to_string())?);
        for (theme, colors) in &themes {
            let Some(colors) = colors.read_lock::<rhai::Map>().map(|m| m.clone()) else { continue };
            for (key, v) in &colors {
                let key = key.as_str();
                if !names.iter().any(|n| n == key) {
                    let pool: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
                    warnings.push(format!("oxidy.themes.{theme}.{key} is not a color in a theme{}", near(key, &pool)));
                } else if !v.clone().into_string().is_ok_and(|c| crate::plugins::theme::is_color(&c)) {
                    warnings.push(format!("oxidy.themes.{theme}.{key} is not a color; write it as \"#rrggbb\""));
                }
            }
        }
    }

    from_dynamic(value).map_err(|e| format!("the oxidy settings are not valid: {}", tidy(&e.to_string())))
}

fn near(name: &str, pool: &[&str]) -> String {
    match dsl::nearest(name, pool.iter().copied()) {
        Some(n) => format!(", did you mean `{n}`?"),
        None => String::new(),
    }
}

/// A module resolver with an empty cache, looking next to the config file.
fn resolver(config_path: &std::path::Path) -> FileModuleResolver {
    let mut resolver = FileModuleResolver::new();
    if let Some(dir) = config_path.parent() {
        resolver.set_base_path(dir);
    }
    resolver
}

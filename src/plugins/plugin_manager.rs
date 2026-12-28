use std::{
    path::PathBuf,
    sync::{
        mpsc::{self, Receiver},
        Arc, Mutex,
    },
    thread,
};
use std::io::Result;

use notify::{Event, EventKind, RecursiveMode, Watcher};
use rhai::{
    module_resolvers::FileModuleResolver,
    serde::{from_dynamic, to_dynamic},
    Dynamic, Engine, Scope,
};

use std::time::{Duration, Instant};

use crate::plugins::config::{Config, Legacy};
use crate::plugins::dsl::{self, Collected};
use crate::plugins::options::Options;
use crate::plugins::script::{ScriptHost, Scripts};
use crate::plugins::theme::Theme;

/// How long the file has to stay quiet before it is read again. Editors write a file in
/// several steps, and a read in the middle sees half of it.
const RELOAD_PAUSE: Duration = Duration::from_millis(150);

pub struct PluginManager {
    pub engine: Engine,
    pub config: Config,
    pub config_path: PathBuf,
    pub ast: rhai::AST,

    pub rx: Option<Receiver<Event>>,
    /// Goes up each time `config` is replaced.
    pub generation: u64,
    /// Why the last load failed. The app takes it to show it once.
    pub last_error: Option<String>,
    /// Why the script did not compile when the manager was made. `load_config` reports it,
    /// because evaluating the empty script that stands in for it would clear `last_error`.
    startup_error: Option<String>,
    /// Things in the script that are probably mistakes but do not stop it from loading. They
    /// belong to the config that is running now.
    pub warnings: Vec<String>,
    /// The commands and hooks of the running config. They belong to `ast`.
    pub scripts: Scripts,
    host: ScriptHost,
    /// What the statements (`set`, `lang`, `theme` and so on) collect while a script runs.
    collected: Arc<Mutex<Collected>>,
    /// When the config file last changed, while a reload waits for it to settle.
    pending: Option<Instant>,
}

/// A module resolver with an empty cache, looking next to the config file.
fn resolver(config_path: &std::path::Path) -> FileModuleResolver {
    let mut resolver = FileModuleResolver::new();
    if let Some(dir) = config_path.parent() {
        resolver.set_base_path(dir);
    }
    resolver
}

/// Rhai writes a position at the end of a message, `(line 4, position 9)`. The echo line reads
/// better with `line 4:` in front.
pub fn tidy(message: &str) -> String {
    let message = dsl::plain_message(message);
    let message = message.trim();
    let message = message.strip_prefix("Runtime error: ").unwrap_or(message);
    if let Some(open) = message.rfind(" (line ") {
        let tail = &message[open + 7..];
        if let Some(end) = tail.find(|c| c == ',' || c == ')') {
            if let Ok(line) = tail[..end].parse::<usize>() {
                return format!("line {line}: {}", message[..open].trim());
            }
        }
    }
    message.to_string()
}

impl PluginManager {
    pub fn new() -> Self {
        let mut config_path = dirs::home_dir().expect("Could not find home directory.");
        config_path.push(".config/oxidy/config.rhai");
        Self::with_path(config_path)
    }

    /// A manager for the config script at `config_path`. Scripts it imports are looked up
    /// next to it.
    pub fn with_path(config_path: PathBuf) -> Self {
        let mut engine = Engine::new();
        engine.set_module_resolver(resolver(&config_path));
        let collected = Arc::new(Mutex::new(Collected::default()));
        dsl::register(&mut engine, collected.clone());
        let host = ScriptHost::new();
        host.prepare(&mut engine);

        let source = std::fs::read_to_string(&config_path).unwrap_or_default();
        let mut last_error = None;
        let ast = match engine.compile(&source) {
            Ok(ast) => ast,
            Err(e) => {
                last_error = Some(tidy(&e.to_string()));
                engine.compile("").unwrap()
            }
        };

        Self {
            engine,
            ast,
            config: Config::default(),
            config_path,
            rx: None,
            generation: 0,
            last_error: last_error.clone(),
            startup_error: last_error,
            warnings: Vec::new(),
            scripts: Scripts::default(),
            host,
            collected,
            pending: None,
        }
    }

    /// Runs a command or hook of the running config on `core`, as one undo step. An error comes
    /// back as text for the echo line; the editor is in order afterwards either way.
    pub fn call_script(&self, func: &rhai::FnPtr, core: &mut oxidy_core::Editor, arg: &str) -> std::result::Result<Dynamic, String> {
        self.host.call(&self.engine, &self.ast, func, core, arg)
    }

    /// Spawns a background thread that watches the config folder, imports included.
    pub fn start_watcher(&mut self) -> Result<()> {
        let (tx, rx) = mpsc::channel::<Event>();
        let mut config_path = self.config_path.clone();

        config_path.pop();

        if !config_path.try_exists().unwrap_or(false) {
            return Ok(());
        }

        // Spawn the watcher thread
        thread::spawn(move || {
            // clone the sender so the closure can capture it
            let tx_watch = tx.clone();

            // define how notify should deliver events
            let mut watcher = notify::recommended_watcher(move |res| match res {
                Ok(event) => {
                    let _ = tx_watch.send(event);
                }
                Err(e) => eprintln!("watch error: {:?}", e),
            })
            .expect("Failed to create watcher");

            watcher.watch(&config_path, RecursiveMode::Recursive).expect("Failed to watch config file.");

            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
            }
        });

        self.rx = Some(rx);
        Ok(())
    }

    /// Takes in file events and reads the config again once the file has been quiet for a
    /// moment. True when the config was replaced.
    pub fn poll_reload(&mut self) -> bool {
        if let Some(rx) = &self.rx {
            while let Ok(event) = rx.try_recv() {
                // swap files and backups in the same folder are not the config
                let ours = event.paths.iter().any(|p| p.extension().is_some_and(|e| e == "rhai"));
                if ours && !matches!(event.kind, EventKind::Access(_)) {
                    self.pending = Some(Instant::now());
                }
            }
        }
        match self.pending {
            Some(at) if at.elapsed() >= RELOAD_PAUSE => {
                self.pending = None;
                self.reload_config()
            }
            _ => false,
        }
    }

    /// Reads and evaluates the script again. The running config stays as it was when the
    /// script does not compile or fails; the reason goes to `last_error`.
    /// True when the config was replaced.
    pub fn reload_config(&mut self) -> bool {
        let source = match std::fs::read_to_string(&self.config_path) {
            Ok(s) => s,
            // saved by rename, or removed: a later event brings the new file
            Err(_) => return false,
        };
        let ast = match self.engine.compile(&source) {
            Ok(ast) => ast,
            Err(e) => {
                self.last_error = Some(tidy(&e.to_string()));
                return false;
            }
        };
        self.install(ast)
    }

    /// Evaluates the script that was read when the manager was made.
    pub fn load_config(&mut self) {
        let ast = self.ast.clone();
        self.install(ast);
        if let Some(e) = self.startup_error.take() {
            self.last_error = Some(e);
        }
    }

    fn install(&mut self, ast: rhai::AST) -> bool {
        match self.evaluate(&ast) {
            Ok((conf, warnings, scripts)) => {
                self.ast = ast;
                self.config = conf;
                self.scripts = scripts;
                self.warnings = warnings;
                self.generation += 1;
                self.last_error = None;
                true
            }
            Err(e) => {
                self.last_error = Some(e);
                false
            }
        }
    }

    fn evaluate(&mut self, ast: &rhai::AST) -> std::result::Result<(Config, Vec<String>, Scripts), String> {
        let base = Config::default();
        // imported files are read again, not taken from the last run
        self.engine.set_module_resolver(resolver(&self.config_path));
        *self.collected.lock().unwrap() = Collected::default();

        let mut scope = Scope::new();
        let mut oxidy = to_dynamic(Legacy::default()).map_err(|e| e.to_string())?.cast::<rhai::Map>();
        // sections the old form had and that do nothing now: present, so a script that touches them still runs
        for gone in ["keymap", "statusbar"] {
            oxidy.insert(gone.into(), Dynamic::from_map(rhai::Map::new()));
        }
        scope.set_value("oxidy", Dynamic::from_map(oxidy));

        // a config that loops forever fails to load instead of freezing the editor
        self.host.limit(Some(Duration::from_secs(3)));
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
fn read_legacy(value: &Dynamic, warnings: &mut Vec<String>) -> std::result::Result<Legacy, String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("oxidy-cfg-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn manager(name: &str, script: &str) -> PluginManager {
        let dir = folder(name);
        std::fs::write(dir.join("config.rhai"), script).unwrap();
        let mut m = PluginManager::with_path(dir.join("config.rhai"));
        m.load_config();
        m
    }

    fn write(m: &PluginManager, script: &str) {
        std::fs::write(&m.config_path, script).unwrap();
    }

    #[test]
    fn a_script_sets_options() {
        let m = manager("sets", "oxidy.opt.tab_size = 4;\noxidy.opt.number = false;");
        assert_eq!(m.config.opt.tab_size, Some(4));
        assert_eq!(m.config.opt.number, Some(false));
        assert_eq!(m.config.opt.relative_numbers, None, "unset stays unset");
        assert!(m.last_error.is_none());
        assert_eq!(m.generation, 1);
    }

    #[test]
    fn a_script_sets_the_editing_options() {
        let m = manager(
            "editing",
            "oxidy.opt.scroll_off = 8;\noxidy.opt.ignore_case = false;\noxidy.opt.expand_tab = false;\noxidy.opt.wrap_scan = false;",
        );
        assert_eq!(m.config.opt.scroll_off, Some(8));
        assert_eq!(m.config.opt.ignore_case, Some(false));
        assert_eq!(m.config.opt.expand_tab, Some(false));
        assert_eq!(m.config.opt.wrap_scan, Some(false));
        assert_eq!(m.config.opt.smart_case, None);
        assert!(m.last_error.is_none(), "{:?}", m.last_error);
    }

    #[test]
    fn reload_replaces_the_config() {
        let mut m = manager("replace", "oxidy.opt.tab_size = 4;");
        write(&m, "oxidy.opt.tab_size = 8;");
        assert!(m.reload_config());
        assert_eq!(m.config.opt.tab_size, Some(8));
        assert_eq!(m.generation, 2);
    }

    #[test]
    fn a_deleted_line_stops_applying() {
        let mut m = manager("revert", "oxidy.opt.tab_size = 8;\noxidy.opt.relative_numbers = false;");
        write(&m, "");
        assert!(m.reload_config());
        assert_eq!(m.config.opt.tab_size, Some(2), "back to the default");
        assert_eq!(m.config.opt.relative_numbers, None);
    }

    #[test]
    fn a_script_that_does_not_compile_keeps_the_running_config() {
        let mut m = manager("syntax", "oxidy.opt.tab_size = 4;");
        write(&m, "oxidy.opt.tab_size = ;");
        assert!(!m.reload_config());
        assert_eq!(m.config.opt.tab_size, Some(4));
        assert_eq!(m.generation, 1);
        assert!(m.last_error.is_some());
    }

    #[test]
    fn a_script_that_fails_while_running_keeps_the_running_config() {
        let mut m = manager("runtime", "oxidy.opt.tab_size = 4;");
        write(&m, "oxidy.opt.tab_size = 8;\nlet x = missing_name + 1;");
        assert!(!m.reload_config());
        assert_eq!(m.config.opt.tab_size, Some(4), "no half of the new script");
        assert!(m.last_error.as_deref().unwrap_or("").contains("missing_name"));
    }

    #[test]
    fn a_wrong_kind_of_value_is_reported() {
        let mut m = manager("kind", "");
        write(&m, "oxidy.opt.tab_size = \"wide\";");
        assert!(!m.reload_config());
        assert!(m.last_error.is_some());
        assert_eq!(m.config.opt.tab_size, Some(2));
    }

    #[test]
    fn a_good_script_clears_the_error() {
        let mut m = manager("recover", "");
        write(&m, "oxidy.opt.tab_size = ;");
        m.reload_config();
        assert!(m.last_error.is_some());
        write(&m, "oxidy.opt.tab_size = 3;");
        assert!(m.reload_config());
        assert!(m.last_error.is_none());
    }

    #[test]
    fn a_missing_file_leaves_the_config_alone() {
        let mut m = manager("missing", "oxidy.opt.tab_size = 4;");
        std::fs::remove_file(&m.config_path).unwrap();
        assert!(!m.reload_config());
        assert_eq!(m.config.opt.tab_size, Some(4));
        assert!(m.last_error.is_none());
    }

    const NEW_STYLE: &str = r##"
set tab_size = 4;
set colorscheme = "dusk";
lang "make" { set expand_tab = false; set tab_size = 8; }
theme "dusk" from "dark" { set bg = "#201008"; set accent = "#e3b062"; }
lsp "zig" "zls --stdio";
map i "jk" => "<Esc>";
group "g" "git";
leader "g d" "git diff" => ":gdiff";
"##;

    #[test]
    fn the_statements_fill_the_whole_config() {
        let m = manager("statements", NEW_STYLE);
        assert!(m.last_error.is_none(), "{:?}", m.last_error);
        let c = &m.config;
        assert_eq!(c.opt.tab_size, Some(4));
        assert_eq!(c.theme.as_deref(), Some("dusk"));
        assert_eq!(c.current_theme().Background.as_deref(), Some("#201008"));
        assert_eq!(c.langs["makefile"].tab_width, Some(8));
        assert_eq!(c.lsps["zig"].args, vec!["--stdio".to_string()]);
        assert_eq!(c.bindings.maps.len(), 1);
        assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    }

    #[test]
    fn both_styles_work_in_one_file_and_the_statements_win() {
        let m = manager(
            "both",
            "oxidy.opt.tab_size = 8;\noxidy.opt.scroll_off = 5;\nset tab_size = 3;\noxidy.lsps[\"zig\"] = #{ extensions: [\"zig\"], command: \"old\" };\nlsp \"zig\" \"new\";",
        );
        assert!(m.last_error.is_none(), "{:?}", m.last_error);
        assert_eq!(m.config.opt.tab_size, Some(3));
        assert_eq!(m.config.opt.scroll_off, Some(5), "an option only the old style sets still applies");
        assert_eq!(m.config.lsps["zig"].command, "new");
    }

    #[test]
    fn an_lsp_entry_in_the_old_style_needs_no_args() {
        let m = manager("noargs", "oxidy.lsps[\"zig\"] = #{ extensions: [\"zig\"], command: \"zls\" };");
        assert!(m.last_error.is_none(), "{:?}", m.last_error);
        assert!(m.config.lsps["zig"].args.is_empty());
    }

    #[test]
    fn a_mistake_in_a_statement_names_the_line_and_keeps_the_running_config() {
        let mut m = manager("typo", "set tab_size = 4;");
        write(&m, "set tab_size = 6;\n\nset scrol_off = 4;");
        assert!(!m.reload_config());
        let e = m.last_error.clone().unwrap();
        assert!(e.starts_with("line 3: "), "{e}");
        assert!(e.contains("did you mean `scroll_off`?"), "{e}");
        assert!(!e.contains("Runtime error"), "{e}");
        assert_eq!(m.config.opt.tab_size, Some(4));
    }

    #[test]
    fn an_unknown_colorscheme_is_an_error_where_it_was_asked_for() {
        let mut m = manager("scheme", "");
        write(&m, "theme \"dusk\" from \"dark\" { }\nset colorscheme = \"dsk\";");
        assert!(!m.reload_config());
        let e = m.last_error.clone().unwrap();
        assert!(e.starts_with("line 2: ") && e.contains("no theme `dsk`") && e.contains("did you mean `dusk`?"), "{e}");
    }

    #[test]
    fn a_colorscheme_can_come_before_its_theme_in_the_file() {
        let m = manager("order", "set colorscheme = \"dusk\";\ntheme \"dusk\" from \"light\" { set bg = \"#101010\"; }");
        assert!(m.last_error.is_none(), "{:?}", m.last_error);
        assert_eq!(m.config.current_theme().Foreground.as_deref(), Some("#22262e"), "the light base");
    }

    #[test]
    fn the_old_form_warns_about_names_it_does_not_know_instead_of_stopping() {
        let m = manager(
            "legacy-warn",
            "oxidy.opt.tab_sze = 4;\noxidy.opt.number = true;\noxidy.theme = \"nope\";\noxidy.themes.warm = #{ Backgroud: \"#000000\", Foreground: \"red\" };\noxidy.keymap.x = \"y\";\noxidy.statusbar = 1;\noxidy.opts = 1;",
        );
        assert!(m.last_error.is_none(), "{:?}", m.last_error);
        let all = m.warnings.join("\n");
        assert!(all.contains("oxidy.opt.tab_sze is not an editor setting, did you mean `tab_size`?"), "{all}");
        assert!(all.contains("oxidy.theme: there is no theme `nope`"), "{all}");
        assert!(all.contains("oxidy.themes.warm.Backgroud is not a color in a theme, did you mean `Background`?"), "{all}");
        assert!(all.contains("oxidy.themes.warm.Foreground is not a color"), "{all}");
        assert!(all.contains("oxidy.keymap does nothing now"), "{all}");
        assert!(all.contains("oxidy.statusbar does nothing"), "{all}");
        assert!(all.contains("oxidy.opts is not a setting, did you mean `opt`?"), "{all}");
        assert_eq!(m.config.opt.number, Some(true), "the valid line still applies");
    }

    #[test]
    fn the_old_form_names_the_option_with_the_wrong_kind_of_value() {
        let mut m = manager("legacy-kind", "");
        write(&m, "oxidy.opt.tab_size = \"wide\";");
        assert!(!m.reload_config());
        let e = m.last_error.clone().unwrap();
        assert!(e.contains("oxidy.opt.tab_size has the wrong kind of value"), "{e}");
    }

    #[test]
    fn warnings_belong_to_the_running_config() {
        let mut m = manager("warn-clear", "oxidy.opt.tab_sze = 4;");
        assert_eq!(m.warnings.len(), 1);
        write(&m, "set tab_size = 4;");
        assert!(m.reload_config());
        assert!(m.warnings.is_empty());
    }

    #[test]
    fn an_edited_import_is_read_again_on_reload() {
        let mut m = manager("import", "import \"sizes\" as s;\nset tab_size = s::TAB;");
        let sizes = m.config_path.parent().unwrap().join("sizes.rhai");
        std::fs::write(&sizes, "export const TAB = 3;").unwrap();
        assert!(m.reload_config(), "{:?}", m.last_error);
        assert_eq!(m.config.opt.tab_size, Some(3));
        std::fs::write(&sizes, "export const TAB = 6;").unwrap();
        assert!(m.reload_config());
        assert_eq!(m.config.opt.tab_size, Some(6), "the module cache is not kept");
    }

    #[test]
    fn a_failing_import_is_reported_with_its_line() {
        let mut m = manager("import-bad", "");
        write(&m, "set tab_size = 4;\nimport \"missing\" as x;");
        assert!(!m.reload_config());
        let e = m.last_error.clone().unwrap();
        assert!(e.contains("line 2") && e.contains("missing"), "{e}");
    }

    #[test]
    fn a_syntax_error_reads_with_the_line_first() {
        let mut m = manager("syntax-line", "");
        write(&m, "set tab_size = 4;\nset = 5;");
        assert!(!m.reload_config());
        let e = m.last_error.clone().unwrap();
        assert!(e.starts_with("line 2: "), "{e}");
    }

    #[test]
    fn tidy_moves_the_position_to_the_front() {
        assert_eq!(tidy("Runtime error: `x` is bad (line 4, position 9)"), "line 4: `x` is bad");
        assert_eq!(tidy("Syntax error: unexpected (line 2)"), "line 2: Syntax error: unexpected");
        assert_eq!(tidy("plain message"), "plain message");
    }

    fn wait_for_reload(m: &mut PluginManager, from: u64) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            m.poll_reload();
            if m.generation != from {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn the_watcher_reloads_once_the_file_settles() {
        let mut m = manager("watch", "oxidy.opt.tab_size = 4;");
        m.start_watcher().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let before = m.generation;
        // written in two steps, as an editor may
        write(&m, "oxidy.opt.tab_size = ");
        write(&m, "oxidy.opt.tab_size = 6;");
        assert!(wait_for_reload(&mut m, before), "no reload in five seconds");
        assert_eq!(m.config.opt.tab_size, Some(6));
        assert!(m.last_error.is_none(), "the half-written file was not read");
        assert_eq!(m.generation, before + 1, "one reload for the burst of events");
    }

    #[test]
    fn other_files_in_the_folder_do_not_reload() {
        let mut m = manager("others", "oxidy.opt.tab_size = 4;");
        m.start_watcher().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let dir = m.config_path.parent().unwrap().to_path_buf();
        std::fs::write(dir.join(".config.rhai.swp"), "x").unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        let before = m.generation;
        let end = Instant::now() + Duration::from_millis(700);
        while Instant::now() < end {
            m.poll_reload();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(m.generation, before, "unexpected reload");
    }
}

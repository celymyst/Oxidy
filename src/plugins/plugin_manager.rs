use std::{
    fs::{write, File}, io::{self, Read, Result}, path::PathBuf, sync::mpsc::{self, Receiver}, thread
};
use std::sync::{Arc, Mutex};
use crossterm::style::Color;
use notify::{Event, EventKind, RecursiveMode, Watcher};
use rhai::{module_resolvers::FileModuleResolver, serde::{from_dynamic, to_dynamic}, Dynamic, Engine, FnPtr, NativeCallContext, Scope};

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::core::buffer::Buffer;
use crate::plugins::config::Config;
use crate::plugins::theme::Theme;

/// How long the file has to stay quiet before it is read again. Editors write a file in
/// several steps, and a read in the middle sees half of it.
const RELOAD_PAUSE: Duration = Duration::from_millis(150);

pub struct PluginManager {
    pub engine: Engine,
    pub config: Config,
    pub config_path: PathBuf,
    pub ast: rhai::AST,
    pub syntax: Arc<Mutex<HashMap<String, HashMap<String, String>>>>,
    pub current_lang: Arc<Mutex<Option<String>>>,

    pub rx: Option<Receiver<Event>>,
    /// Goes up each time `config` is replaced.
    pub generation: u64,
    /// Why the last load failed. The app takes it to show it once.
    pub last_error: Option<String>,
    /// When the config file last changed, while a reload waits for it to settle.
    pending: Option<Instant>,
    // pub themes: Arc<Mutex<HashMap<String, HashMap<String, Color>>>>,
    // pub current_theme: Arc<Mutex<Option<String>>>,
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

        let mut resolver = FileModuleResolver::new();
        if let Some(dir) = config_path.parent() {
            resolver.set_base_path(dir);
        }
        engine.set_module_resolver(resolver);

        let source = std::fs::read_to_string(&config_path).unwrap_or_default();
        let mut last_error = None;
        let ast = match engine.compile(&source) {
            Ok(ast) => ast,
            Err(e) => {
                last_error = Some(e.to_string());
                engine.compile("").unwrap()
            }
        };

        Self {
            engine,
            ast,
            config: Config::default(),
            config_path,
            syntax: Arc::new(Mutex::new(HashMap::new())),
            current_lang: Arc::new(Mutex::new(None)),
            rx: None,
            generation: 0,
            last_error,
            pending: None,
        }
    }

    /// Spawns a background thread that watches the config file
    pub fn start_watcher(&mut self) -> Result<()> {
        let (tx, rx) = mpsc::channel::<Event>();
        let mut config_path = self.config_path.clone();
        
        config_path.pop();

        if !config_path.try_exists().unwrap_or(false) {
            return Ok(())
        }

        // Spawn the watcher thread
        thread::spawn(move || {
            // clone the sender so the closure can capture it
            let tx_watch = tx.clone();

            // define how notify should deliver events
            let mut watcher = notify::recommended_watcher(move |res| {
                match res {
                    Ok(event) => {
                        let _ = tx_watch.send(event);
                    }
                    Err(e) => eprintln!("watch error: {:?}", e),
                }
            })
            .expect("Failed to create watcher");

            watcher
                .watch(&config_path, RecursiveMode::NonRecursive)
                .expect("Failed to watch config file.");
 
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
                self.last_error = Some(e.to_string());
                return false;
            }
        };
        self.install(ast)
    }

    /// Evaluates the script that was read when the manager was made.
    pub fn load_config(&mut self) {
        let ast = self.ast.clone();
        self.install(ast);
    }

    fn install(&mut self, ast: rhai::AST) -> bool {
        // every load starts from the defaults, so a line that was deleted stops applying
        let previous_syntax = std::mem::take(&mut *self.syntax.lock().unwrap());
        match self.evaluate(&ast) {
            Ok(conf) => {
                self.ast = ast;
                self.config = conf;
                self.generation += 1;
                self.last_error = None;
                true
            }
            Err(e) => {
                *self.syntax.lock().unwrap() = previous_syntax;
                self.last_error = Some(e);
                false
            }
        }
    }

    fn evaluate(&mut self, ast: &rhai::AST) -> std::result::Result<Config, String> {
        let base = Config::default();
        let mut scope = Scope::new();
        scope.set_value("oxidy", to_dynamic(base.clone()).map_err(|e| e.to_string())?);

        self.syntax();

        self.engine.eval_ast_with_scope::<()>(&mut scope, ast).map_err(|e| e.to_string())?;
        let value = self.engine.eval_with_scope::<Dynamic>(&mut scope, "oxidy").map_err(|e| e.to_string())?;
        let conf: Config = from_dynamic(&value).map_err(|e| format!("the oxidy settings are not valid: {e}"))?;
        Ok(conf.merge(&base))
    }

    pub fn get_current_theme_colors(&self) -> Option<HashMap<String, Color>> {
        let themes = self.config.themes.clone();
        let current_theme = self.config.theme.clone().unwrap();
        if let Some(colors) = themes.get(&current_theme) {
            let merged = colors.merge(&Theme::default());
            return Some(merged.to_map())
        }

        None
    }

    fn syntax(&mut self) {
        {
            let syntax_map = self.syntax.clone();         // Arc<Mutex<HashMap<String, HashMap<String, String>>>>
            let current_lang = self.current_lang.clone(); // Arc<Mutex<Option<String>>>
            self.engine.register_fn("set_syntax", move |key: String, value: String| {
                // read lang, then drop the lock
                let lang = {
                    let guard = current_lang.lock().unwrap();
                    guard.clone() // Option<String>
                }.expect("set_syntax called outside of a syntax(...) block");

                // write into syntax[lang][key] = value, creating the maps if needed
                let mut all = syntax_map.lock().unwrap();
                all.entry(lang).or_default().insert(key, value);
            });
        }

        {
            let current_lang = self.current_lang.clone(); 

            self.engine.register_fn("syntax", move |ctx: NativeCallContext, name: &str, callback: FnPtr| {
                {
                    let mut slot = current_lang.lock().unwrap();
                    *slot = Some(name.to_string());
                }
                let _: () = callback.call_within_context(
                    &ctx, 
                    ()
                ).unwrap();
            });
        }
    }

    pub fn save_buffer(&self, buffer: &Buffer) -> io::Result<()> {
        let content = buffer.lines.join("\n");
        write(buffer.path.clone(), content)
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

//! What the rest of the editor sees of the config and the scripts. The engine and the functions
//! live on the script thread (`worker.rs`); this holds plain data and a channel to it, so asking
//! for a call, or for the config to be read again, never waits.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc,
    },
    thread,
};
use std::io::Result;

use notify::{Event, EventKind, RecursiveMode, Watcher};
use oxidy_core::ScriptSnapshot;

use std::time::{Duration, Instant};

use crate::plugins::config::Config;
use crate::plugins::dsl;
use crate::plugins::script::{HookKind, ScriptsInfo};
use crate::plugins::worker::{self, Call, Done, Reply, Request, Target};

/// How long the file has to stay quiet before it is read again. Editors write a file in
/// several steps, and a read in the middle sees half of it.
const RELOAD_PAUSE: Duration = Duration::from_millis(150);

/// How long startup waits for the config. A config that takes longer is applied when it is ready.
const STARTUP_WAIT: Duration = Duration::from_millis(250);

pub struct PluginManager {
    pub config: Config,
    pub config_path: PathBuf,

    pub rx: Option<Receiver<Event>>,
    /// Goes up each time `config` is replaced.
    pub generation: u64,
    /// Why the last load failed. The app takes it to show it once.
    pub last_error: Option<String>,
    /// Things in the script that are probably mistakes but do not stop it from loading. They
    /// belong to the config that is running now.
    pub warnings: Vec<String>,
    /// The names of the commands and the kinds of hooks of the running config.
    pub scripts: ScriptsInfo,
    requests: Sender<Request>,
    replies: Receiver<Reply>,
    /// Calls that are over, oldest first.
    done: VecDeque<Done>,
    /// Loads asked for and not answered yet.
    loading: usize,
    /// Calls asked for and not answered yet.
    calling: usize,
    /// When the config file last changed, while a reload waits for it to settle.
    pending: Option<Instant>,
    /// Goes up to tell the running call to stop.
    cancel: Arc<AtomicU64>,
    /// False once the script thread is gone.
    alive: bool,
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
    /// next to it. The script thread starts now; the config is read when `load_config` asks.
    pub fn with_path(config_path: PathBuf) -> Self {
        let (requests, request_rx) = mpsc::channel();
        let (reply_tx, replies) = mpsc::channel();
        let cancel = Arc::new(AtomicU64::new(0));
        let (path, flag) = (config_path.clone(), cancel.clone());
        // scripts may recurse as deep as the engine allows, which asks for more than the default stack
        let started = thread::Builder::new()
            .name("oxidy-scripts".to_string())
            .stack_size(32 << 20)
            .spawn(move || worker::run(path, request_rx, reply_tx, flag));
        Self {
            config: Config::default(),
            config_path,
            rx: None,
            generation: 0,
            last_error: started.as_ref().err().map(|e| format!("could not start the script thread: {e}")),
            warnings: Vec::new(),
            scripts: ScriptsInfo::default(),
            requests,
            replies,
            done: VecDeque::new(),
            loading: 0,
            calling: 0,
            pending: None,
            cancel,
            alive: started.is_ok(),
        }
    }

    /// Asks for the first load of the config and waits a moment for it. When it takes longer,
    /// `poll_reload` brings it in later and the editor starts with the defaults meanwhile.
    pub fn load_config(&mut self) {
        self.send_load(true);
        self.settle(STARTUP_WAIT);
    }

    /// Asks the script thread to read and run the config file again. The running config stays
    /// when the file does not compile or fails; the reason goes to `last_error`.
    pub fn reload_config(&mut self) {
        self.send_load(false);
    }

    fn send_load(&mut self, startup: bool) {
        if self.requests.send(Request::Load { startup }).is_ok() {
            self.loading += 1;
        } else {
            self.lost();
        }
    }

    fn lost(&mut self) {
        self.alive = false;
        self.loading = 0;
        self.calling = 0;
        self.last_error = Some("the script thread stopped, so scripts and config reloads are off until Oxidy restarts".to_string());
    }

    /// True while a command or hook is running or waiting its turn on the script thread.
    pub fn call_in_flight(&self) -> bool {
        self.calling > 0
    }

    /// Asks for a command or the hooks of an event to run on a copy of `snap`'s buffer. The answer
    /// comes through `take_done`.
    pub fn call(&mut self, what: String, target: Target, arg: String, snap: ScriptSnapshot, depth: u32) -> std::result::Result<(), String> {
        if !self.alive {
            return Err("the script thread is gone".to_string());
        }
        let call = Call { what, target, arg, snap, depth, epoch: self.cancel.load(Ordering::SeqCst) };
        if self.requests.send(Request::Call(call)).is_err() {
            self.lost();
            return Err("the script thread is gone".to_string());
        }
        self.calling += 1;
        Ok(())
    }

    /// Tells the running call to stop. What it did up to then is still handed back.
    pub fn stop_calls(&self) {
        self.cancel.fetch_add(1, Ordering::SeqCst);
    }

    /// The oldest call that is over, if any.
    pub fn take_done(&mut self) -> Option<Done> {
        self.drain();
        self.done.pop_front()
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

    /// Takes in file events, asks for a reload once the file has been quiet for a moment, and
    /// takes in what the script thread has answered. True when a reload replaced the config.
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
        if let Some(at) = self.pending {
            // one read at a time; a change that came meanwhile is read when this one is over
            if at.elapsed() >= RELOAD_PAUSE && self.loading == 0 && self.alive {
                self.pending = None;
                self.reload_config();
            }
        }
        self.drain()
    }

    /// Takes in what the script thread has answered. True when a reload replaced the config.
    fn drain(&mut self) -> bool {
        let mut replaced = false;
        while let Ok(reply) = self.replies.try_recv() {
            replaced |= self.take(reply);
        }
        replaced
    }

    /// Waits until the loads that were asked for are answered, or `limit` has passed. Calls that
    /// finish meanwhile wait in `take_done`. True when nothing is left to wait for.
    pub fn settle(&mut self, limit: Duration) -> bool {
        let end = Instant::now() + limit;
        self.drain();
        while self.loading > 0 && self.alive {
            let left = end.saturating_duration_since(Instant::now());
            match self.replies.recv_timeout(left) {
                Ok(reply) => {
                    self.take(reply);
                }
                Err(RecvTimeoutError::Timeout) => return false,
                Err(RecvTimeoutError::Disconnected) => {
                    self.lost();
                    return false;
                }
            }
        }
        self.loading == 0
    }

    fn take(&mut self, reply: Reply) -> bool {
        match reply {
            Reply::Loaded { startup, config, warnings, scripts, error } => {
                self.loading = self.loading.saturating_sub(1);
                self.config = *config;
                self.warnings = warnings;
                self.scripts = scripts;
                self.generation += 1;
                self.last_error = error;
                !startup
            }
            Reply::Failed(e) => {
                self.loading = self.loading.saturating_sub(1);
                self.last_error = Some(e);
                false
            }
            Reply::Unchanged => {
                self.loading = self.loading.saturating_sub(1);
                false
            }
            Reply::Done(d) => {
                self.calling = self.calling.saturating_sub(1);
                self.done.push_back(*d);
                false
            }
        }
    }

    /// Whether any hook of this kind exists, without a trip to the script thread.
    pub fn has_hook(&self, kind: HookKind) -> bool {
        self.scripts.has_hook(kind)
    }
}

#[cfg(test)]
impl PluginManager {
    /// Asks for a reload and waits for the answer. True when it replaced the config.
    pub fn reload_now(&mut self) -> bool {
        let before = self.generation;
        self.reload_config();
        assert!(self.settle(Duration::from_secs(10)), "the reload was not answered");
        self.generation != before
    }
}

impl Drop for PluginManager {
    fn drop(&mut self) {
        // a script that is still running ends, and with the channel closed the thread follows
        self.stop_calls();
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
        assert!(m.settle(Duration::from_secs(10)), "the config did not load");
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
        assert!(m.reload_now());
        assert_eq!(m.config.opt.tab_size, Some(8));
        assert_eq!(m.generation, 2);
    }

    #[test]
    fn a_deleted_line_stops_applying() {
        let mut m = manager("revert", "oxidy.opt.tab_size = 8;\noxidy.opt.relative_numbers = false;");
        write(&m, "");
        assert!(m.reload_now());
        assert_eq!(m.config.opt.tab_size, Some(2), "back to the default");
        assert_eq!(m.config.opt.relative_numbers, None);
    }

    #[test]
    fn a_script_that_does_not_compile_keeps_the_running_config() {
        let mut m = manager("syntax", "oxidy.opt.tab_size = 4;");
        write(&m, "oxidy.opt.tab_size = ;");
        assert!(!m.reload_now());
        assert_eq!(m.config.opt.tab_size, Some(4));
        assert_eq!(m.generation, 1);
        assert!(m.last_error.is_some());
    }

    #[test]
    fn a_script_that_fails_while_running_keeps_the_running_config() {
        let mut m = manager("runtime", "oxidy.opt.tab_size = 4;");
        write(&m, "oxidy.opt.tab_size = 8;\nlet x = missing_name + 1;");
        assert!(!m.reload_now());
        assert_eq!(m.config.opt.tab_size, Some(4), "no half of the new script");
        assert!(m.last_error.as_deref().unwrap_or("").contains("missing_name"));
    }

    #[test]
    fn a_wrong_kind_of_value_is_reported() {
        let mut m = manager("kind", "");
        write(&m, "oxidy.opt.tab_size = \"wide\";");
        assert!(!m.reload_now());
        assert!(m.last_error.is_some());
        assert_eq!(m.config.opt.tab_size, Some(2));
    }

    #[test]
    fn a_good_script_clears_the_error() {
        let mut m = manager("recover", "");
        write(&m, "oxidy.opt.tab_size = ;");
        m.reload_now();
        assert!(m.last_error.is_some());
        write(&m, "oxidy.opt.tab_size = 3;");
        assert!(m.reload_now());
        assert!(m.last_error.is_none());
    }

    #[test]
    fn a_missing_file_leaves_the_config_alone() {
        let mut m = manager("missing", "oxidy.opt.tab_size = 4;");
        std::fs::remove_file(&m.config_path).unwrap();
        assert!(!m.reload_now());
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
        assert!(!m.reload_now());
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
        assert!(!m.reload_now());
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
        assert!(!m.reload_now());
        let e = m.last_error.clone().unwrap();
        assert!(e.contains("oxidy.opt.tab_size has the wrong kind of value"), "{e}");
    }

    #[test]
    fn warnings_belong_to_the_running_config() {
        let mut m = manager("warn-clear", "oxidy.opt.tab_sze = 4;");
        assert_eq!(m.warnings.len(), 1);
        write(&m, "set tab_size = 4;");
        assert!(m.reload_now());
        assert!(m.warnings.is_empty());
    }

    #[test]
    fn an_edited_import_is_read_again_on_reload() {
        let mut m = manager("import", "import \"sizes\" as s;\nset tab_size = s::TAB;");
        let sizes = m.config_path.parent().unwrap().join("sizes.rhai");
        std::fs::write(&sizes, "export const TAB = 3;").unwrap();
        assert!(m.reload_now(), "{:?}", m.last_error);
        assert_eq!(m.config.opt.tab_size, Some(3));
        std::fs::write(&sizes, "export const TAB = 6;").unwrap();
        assert!(m.reload_now());
        assert_eq!(m.config.opt.tab_size, Some(6), "the module cache is not kept");
    }

    #[test]
    fn a_failing_import_is_reported_with_its_line() {
        let mut m = manager("import-bad", "");
        write(&m, "set tab_size = 4;\nimport \"missing\" as x;");
        assert!(!m.reload_now());
        let e = m.last_error.clone().unwrap();
        assert!(e.contains("line 2") && e.contains("missing"), "{e}");
    }

    #[test]
    fn a_syntax_error_reads_with_the_line_first() {
        let mut m = manager("syntax-line", "");
        write(&m, "set tab_size = 4;\nset = 5;");
        assert!(!m.reload_now());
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

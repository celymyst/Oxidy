use std::sync::mpsc::{Receiver, channel};

use oxidy_core::{CmdlineKind, KeyEvent, Mode};
use crossterm::style::Color;

use crate::core::types::{Cursor, Direction, EditorEvent, Size};
use crate::core::editor::Editor;
use crate::core::commands::registry::{self as command, CommandManager};
use crate::plugins::plugin_manager::PluginManager;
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
    applied_tab_size: Option<usize>,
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

        plugins.load_config();
        plugins.start_watcher().unwrap();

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
            applied_tab_size: None,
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
            if !self.step() { break }
        }
    }

    /// Takes in what servers and running commands have produced since the last frame.
    /// The window calls this on a timer and redraws only when it returns true.
    pub fn poll_async(&mut self) -> bool {
        let a = self.assist.sync(&mut self.editor, &self.config);
        let b = self.ide.poll(&mut self.editor);
        a || b
    }

    /// One pass of the main loop. Returns false when the editor should exit.
    pub fn step(&mut self) -> bool {
        self.handle_input_event();

        self.poll_plugin_events();
        self.run_host_requests();
        self.poll_async();

        while let Ok(event) = self.event_receiver.try_recv() {
            match event {
                EditorEvent::QuitRequested => {
                    self.assist.shutdown();
                    return false;
                }
                EditorEvent::SaveRequested(id) => self.assist.saved(&self.editor, id.0 as usize),
                EditorEvent::None => {}
            }
        }

        self.sync_viewport();

        self.renderer.begin_frame();
        self.renderer.draw_buffer(&self.editor, &self.config);
        self.renderer.end_frame();

        true
    }

    pub fn handle_input(&mut self, input: InputEvent) {
        match input {
            InputEvent::Key { key, modifiers } => {
                if let Some(event) = to_core_key(key, modifiers) {
                    self.editor.feed_key(event);
                }
            }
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

    fn handle_input_event(&mut self) {
        let input = match self.input.poll() {
            Ok(Some(ev)) => ev,
            _ => return,
        };

        self.handle_input(input);
    }

    /// Runs what the engine handed back: files to open and Ex commands it
    /// does not know.
    fn run_host_requests(&mut self) {
        for path in std::mem::take(&mut self.editor.pending_open) {
            self.open_file(path);
        }

        for line in std::mem::take(&mut self.editor.pending_ex) {
            let mut words = line.split_whitespace().map(|s| s.to_string());
            let Some(name) = words.next() else { continue };
            let args: Vec<String> = words.collect();

            let rest = line.trim_start()[name.len()..].to_string();
            if self.ide.handle(&name, &rest, &mut self.editor) {
                continue;
            }
            if self.assist.handle(&name, &rest, &mut self.editor) {
                continue;
            }

            if self.commands.contains(&name) {
                let _ = self.commands.execute(&name, args, &mut self.editor);
            } else {
                self.editor.core.report_error(format!("E492: Not an editor command: {}", line));
            }
        }
    }

    /// Tells the engine how many cells the screen has.
    fn sync_viewport(&mut self) {
        let (rows, cols) = self.renderer.area();
        if self.editor.core.geometry().rows != rows || self.editor.core.geometry().cols != cols {
            self.editor.core.set_area(rows, cols);
        }
    }

    fn poll_plugin_events(&mut self) {
        self.plugins.poll_reload();
        self.config = self.plugins.config.clone();

        if self.config.opt.tab_size != self.applied_tab_size {
            self.applied_tab_size = self.config.opt.tab_size;
            if let Some(size) = self.applied_tab_size {
                self.editor.core.opts.tab_width = size.max(1);
                self.editor.core.opts.shift_width = size.max(1);
            }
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

use std::sync::mpsc::{Receiver, channel};

use oxidy_core::{CmdlineKind, KeyEvent, Mode};
use crossterm::style::Color;

use crate::core::types::{Cursor, Direction, EditorEvent, Size};
use crate::core::editor::Editor;
use crate::core::commands::registry::{self as command, CommandManager};
use crate::plugins::plugin_manager::PluginManager;
use crate::services::lsp_service::{LspService, LspServiceEvent};
use crate::ui::mode::mode_info;
use crate::ui::ui_manager::UiManager;
use crate::ui::status_bar::StatusBar;
use crate::ui::command_line::Command;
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
    pub lsp: Option<LspService>,
    pub ui: UiManager,
    pub renderer: Box<dyn Renderer>,
    pub input: Box<dyn InputHandler>,
    pub config: Config,
    pub key_repeat: KeyRepeatState,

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
        let lsp = None; //LspService::new();
        let mut ui = UiManager::new();
        let status_bar = StatusBar::new();
        ui.add(status_bar);
        let command = Command::new();
        ui.add(command);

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
            lsp,
            ui,
            renderer,
            input,
            config,
            key_repeat,

            event_receiver,
            applied_tab_size: None,
        }
    }

    pub fn run(&mut self) {
        self.register_commands();
        loop {
            if !self.step() { break }
        }
    }

    /// One pass of the main loop. Returns false when the editor should exit.
    pub fn step(&mut self) -> bool {
        self.handle_input_event();

        self.poll_plugin_events();
        self.poll_lsp_events();
        self.run_host_requests();

        let mut delta_requested = false;
        while let Ok(event) = self.event_receiver.try_recv() {
            match event {
                EditorEvent::QuitRequested => {
                    return false;
                }
                EditorEvent::RequestDeltaSemantics => delta_requested = true,
                // the engine already wrote the file
                EditorEvent::SaveRequested(_) => {}
                EditorEvent::StartLsp(_) | EditorEvent::None => {}
            }
        }

        if delta_requested {
            if let Some(lsp) = self.lsp.as_mut() {
                let buffer = self.editor.snapshot();
                lsp.did_change(&buffer.path, buffer.version, &buffer.text());
                std::thread::sleep(std::time::Duration::from_millis(10));
                lsp.request_semantic_tokens(&buffer);
            }
        }

        self.sync_viewport();
        self.sync_ui();

        self.renderer.begin_frame();
        self.renderer.draw_buffer(&self.editor, &self.ui, &self.config);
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

    /// Copies what the status bar and the command line show out of the engine.
    fn sync_ui(&mut self) {
        let core = &self.editor.core;
        let info = mode_info(core);
        let pos = core.cursor_pos();

        let hint = if let Some(register) = core.recording() {
            format!("recording @{}", register)
        } else {
            core.pending_keys().to_string()
        };

        if let Some(status) = self.ui.get_mut::<StatusBar>() {
            status.file = core.doc().name();
            status.modified = core.doc().is_modified();
            status.mode_label = info.label.to_string();
            status.mode_color = Color::Rgb { r: info.rgb.0, g: info.rgb.1, b: info.rgb.2 };
            status.hint = hint;
            status.pos = Cursor { row: pos.line, col: pos.col };
        }

        if let Some(command) = self.ui.get_mut::<Command>() {
            match core.mode() {
                Mode::Cmdline(kind) => {
                    command.shown = true;
                    command.prompt = match kind {
                        CmdlineKind::Ex => ':',
                        CmdlineKind::SearchFwd => '/',
                        CmdlineKind::SearchBack => '?',
                    };
                    command.command = core.cmdline.clone();
                    command.cursor = core.cmdline_cursor;
                    command.message = None;
                }
                _ => {
                    command.shown = false;
                    command.command.clear();
                    command.cursor = 0;
                    command.message = core.message().map(|m| (m.text.clone(), m.error));
                }
            }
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

    fn poll_lsp_events(&mut self) {
        if let Some(lsp) = self.lsp.as_mut() {
            match lsp.poll() {
                LspServiceEvent::Initialized => {
                    let buffer = self.editor.snapshot();
                    lsp.open_file(&buffer.path, &buffer.text());
                }
                LspServiceEvent::OpenedFile | LspServiceEvent::ReceivedDelta => {
                    let buffer = self.editor.snapshot();
                    lsp.request_semantic_tokens(&buffer);
                }
                LspServiceEvent::ReceivedSemantics { semantics: _ } => {
                    let theme = self.config.current_theme();
                    let buffer = self.editor.snapshot();
                    let tokens = lsp.set_tokens(&buffer, theme);
                    self.editor.update_tokens(tokens);
                }
                _ => {}
            }
        }
    }

    pub fn open_file(&mut self, path: String) {
        self.config = self.plugins.config.clone();

        if let Err(error) = self.editor.open_path(&path) {
            log!("Could not open {}: {}", path, error);
            self.editor.core.report_error(format!("Could not open {}: {}", path, error));
            return;
        }

        // autostart lsp if configured
        let file_type_index = path.to_string().rfind(".");
        if let Some(file_type_index) = file_type_index {
            let file_type = &path[file_type_index + 1..];
            log!("File type: {}", file_type);

            if let Some(lsp_config) = self.config.lsps.get(file_type) {
                log!("Starting lsp.");
                self.lsp = LspService::new(lsp_config.command.clone(), lsp_config.args.clone());
            }

            if let Some(lsp) = self.lsp.as_mut() {
                let parent = std::path::Path::new(&path)
                    .parent()
                    .map(|p| p.to_path_buf())
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| std::path::PathBuf::from("."));
                let root = std::fs::canonicalize(&parent).unwrap_or(parent);
                lsp.initialize(&root.to_string_lossy());
            }
        }
    }

    /// Commands the core does not have: the host's own, run from `:name args`.
    pub fn register_commands(&mut self) {
        self.commands.register(
            command::Command {
                name: "lsp".into(),
                description: "Interface the LSP.".into(),
                execute: (|_editor, args| {
                    if let Some(subcommand) = args.first() {
                        match subcommand.as_str() {
                            "start" => {}
                            "end" => {}
                            _ => {}
                        }
                    }

                    Ok(())
                })
            }
        )
    }
}

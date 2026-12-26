#![allow(warnings)]

use std::io;
use std::env;
use std::io::Write;
use std::panic;
use std::sync::Arc;

pub mod app;
pub mod assist;
pub mod clipboard;
pub mod core;
pub mod diagnostics;
pub mod guard;
pub mod ide;
pub mod input;
pub mod keymap;
pub mod lsp;
pub mod plugins;
pub mod render;
pub mod syntax;
pub mod ui;

use crossterm::cursor;
use crossterm::terminal;
use crossterm::terminal::EndSynchronizedUpdate;
use crossterm::ExecutableCommand;
use app::App;

use wgpu::CompositeAlphaMode;
use wgpu_glyph::{GlyphBrushBuilder, Section, Text, ab_glyph};
use winit::keyboard::{PhysicalKey, KeyCode};
use winit::event::ElementState;
use winit::event::Ime;
use winit::keyboard::Key::Character;

use crate::input::{InputHandler, CrosstermInput, WgpuInput};
use crate::render::Renderer;
use crate::render::gui::renderer::WgpuRenderer;
use crate::render::tui::CrossTermRenderer;
use crate::core::types::{Size, Direction};
use crate::core::commands::EditorAction;
use crate::keymap::event::Key;

use crate::core::editor::Editor;
use crate::plugins::config::Config;

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {{
        $crate::diagnostics::LOGGER
            .get_or_init(|| $crate::diagnostics::Logger::new())
            .log(format!($($arg)*));
    }};
}

use std::time::{Instant, Duration};
use std::collections::HashMap;

struct KeyRepeatState {
    last_movement: Option<HashMap<Key, Instant>>,
}

/// Opens every file from the command line. The first one stays on screen.
fn open_all(app: &mut App, file_paths: &[String], dir: Option<&str>) {
    if let Some(dir) = dir {
        app.set_root(std::path::PathBuf::from(dir));
    }
    if let Some(first) = file_paths.first() {
        app.open_file(first.clone());
        for other in &file_paths[1..] {
            if let Err(e) = app.editor.open_path(other) {
                app.editor.core.report_error(format!("Could not open {}: {}", other, e));
            }
        }
        if file_paths.len() > 1 {
            app.editor.core.switch_buffer(0);
        }
    }
    app.editor.core.announce_recoverable();
}

/// Ends the process after a signal or repeated internal errors. Unsaved buffers are already copied.
fn gui_exit(app: &mut App) -> ! {
    if let Some(text) = app.farewell.take() {
        guard::say(&text);
    }
    std::process::exit(app.exit_code);
}

fn gui_main(file_paths: Vec<String>, dir: Option<String>) -> io::Result<()> {
    env_logger::init();

    let event_loop = winit::event_loop::EventLoop::new().unwrap();

    let window = Arc::new(
        winit::window::WindowBuilder::new()
            .with_title("Oxidy")
            .with_resizable(true)
            .with_transparent(true)
            .with_blur(true)
            .build(&event_loop)
            .unwrap(),
    );
    window.set_ime_allowed(true);

    let mut wgpu_renderer = WgpuRenderer::new(&window);

    window.request_redraw();

    let size = Size { cols: (wgpu_renderer.size.width as f32 / 28f32) as u16, rows: (wgpu_renderer.size.height as f32 / 28f32) as u16 };

    let input = Box::new(WgpuInput::new());
    
    let mut app = App::new(size, Box::new(wgpu_renderer), input);
    app.register_commands();

    open_all(&mut app, &file_paths, dir.as_deref());

    let mut held = winit::keyboard::ModifiersState::empty();

    event_loop
        .run(move |event, elwt| {
            match event {
                winit::event::Event::WindowEvent {
                    event: winit::event::WindowEvent::CloseRequested,
                    ..
                } => {
                    if app.request_close() {
                        elwt.exit();
                    } else {
                        window.request_redraw();
                    }
                }
                winit::event::Event::WindowEvent {
                    event: winit::event::WindowEvent::Resized(new_size),
                    ..
                } => {
                    app.renderer.resize(
                        Size {
                            cols: new_size.width as u16,
                            rows: new_size.height as u16
                        }
                    );

                    if let Some(wgpu_renderer) = app.renderer.as_any_mut().downcast_mut::<WgpuRenderer>() {
                        wgpu_renderer.surface.configure(
                            &wgpu_renderer.device,
                            &wgpu::SurfaceConfiguration {
                                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                                format: wgpu_renderer.render_format,
                                width: wgpu_renderer.size.width,
                                height: wgpu_renderer.size.height,
                                present_mode: wgpu::PresentMode::AutoVsync,
                                alpha_mode: CompositeAlphaMode::Auto,
                                view_formats: vec![wgpu_renderer.render_format],
                                desired_maximum_frame_latency: 2,
                            },
                        );
                    }
                    
                }
                // Servers and running commands answer without any key press, so look every 50 ms.
                winit::event::Event::AboutToWait => {
                    if app.poll_signal() {
                        gui_exit(&mut app);
                    }
                    if app.guarded(|a| a.poll_async()).unwrap_or(true) {
                        window.request_redraw();
                    }
                    elwt.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(
                        Instant::now() + Duration::from_millis(50),
                    ));
                }
                winit::event::Event::WindowEvent {
                    event: winit::event::WindowEvent::RedrawRequested,
                    ..
                } => {
                    if !app.step_guarded() {
                        if app.exit_code != 0 {
                            gui_exit(&mut app);
                        }
                        elwt.exit();
                    }
                }
                winit::event::Event::WindowEvent {
                    event: winit::event::WindowEvent::ModifiersChanged(new_modifiers),
                    ..
                } => {
                    held = new_modifiers.state();
                }
                winit::event::Event::WindowEvent {
                    event: winit::event::WindowEvent::KeyboardInput { event: input_data, .. },
                    ..
                } => {
                    let (key, from_control_char) = match map_winit_key(&input_data.logical_key) {
                        Some(k) => k,
                        None => return, // unmapped key
                    };

                    let now = Instant::now();

                    const REPEAT_RATE: Duration  = Duration::from_millis(40);

                    // Only keys the OS repeats are throttled, so fast typing keeps every key.
                    let allow_move = if input_data.repeat {
                        let last_movement = app.key_repeat.last_movement.get_or_insert_with(HashMap::new);
                        match last_movement.get(&key) {
                            Some(last) => now.duration_since(*last) >= REPEAT_RATE,
                            None => true,
                        }
                    } else {
                        true
                    };

                    match input_data.state {
                        ElementState::Pressed => {
                            // On macOS, Option and a key types a different character, and
                            // that character reaches us already composed. Treating it as
                            // Alt+key would make `{` on a Norwegian layout a shortcut.
                            let composed_by_alt = match key {
                                Key::Char(c) => !c.is_ascii_alphanumeric(),
                                _ => false,
                            };

                            let modifiers = crate::keymap::event::Modifiers {
                                shift: held.shift_key(),
                                ctrl: held.control_key() || from_control_char,
                                alt: held.alt_key() && !composed_by_alt,
                                super_key: held.super_key(),
                            };

                            let input = crate::keymap::event::InputEvent::Key {
                                key,
                                modifiers
                            };

                            if allow_move {
                                app.handle_input(input);

                                let last_movement = app.key_repeat.last_movement.get_or_insert_with(HashMap::new);
                                last_movement.insert(key, now);
                                window.request_redraw();
                            }
                        }

                        ElementState::Released => {
                            let last_movement = app.key_repeat.last_movement.get_or_insert_with(HashMap::new);
                            last_movement.remove(&key);
                        }
                    }
                }
                winit::event::Event::WindowEvent {
                    event: winit::event::WindowEvent::MouseWheel { delta, .. },
                    ..
                } => {
                    let lines = match delta {
                        winit::event::MouseScrollDelta::LineDelta(_, y) => -y,
                        winit::event::MouseScrollDelta::PixelDelta(p) => -(p.y as f32) / 28.0,
                    };
                    let whole = lines.round() as i32;
                    if whole != 0 {
                        let direction = if whole > 0 { Direction::Down } else { Direction::Up };
                        for _ in 0..whole.abs() {
                            app.handle_input(crate::keymap::event::InputEvent::Scroll(direction.clone()));
                        }
                        window.request_redraw();
                    }
                }
                _ => {}
            }
        })
        .unwrap();

    Ok(())
}

/// Maps a window key to ours. The flag is true when the platform reported
/// Ctrl+letter as a bare control character, as Windows does.
fn map_winit_key(key: &winit::keyboard::Key) -> Option<(Key, bool)> {
    use winit::keyboard::{Key as WKey, NamedKey};

    match key {
        WKey::Named(named) => {
            let mapped = match named {
                NamedKey::ArrowUp => Key::Up,
                NamedKey::ArrowDown => Key::Down,
                NamedKey::ArrowLeft => Key::Left,
                NamedKey::ArrowRight => Key::Right,

                NamedKey::Backspace => Key::Backspace,
                NamedKey::Enter => Key::Enter,
                NamedKey::Escape => Key::Esc,
                NamedKey::Tab => Key::Tab,
                NamedKey::Space => Key::Char(' '),

                NamedKey::Home => Key::Home,
                NamedKey::End => Key::End,
                NamedKey::PageUp => Key::PageUp,
                NamedKey::PageDown => Key::PageDown,
                NamedKey::Delete => Key::Delete,
                NamedKey::Insert => Key::Insert,

                NamedKey::F1 => Key::F(1),
                NamedKey::F2 => Key::F(2),
                NamedKey::F3 => Key::F(3),
                NamedKey::F4 => Key::F(4),
                NamedKey::F5 => Key::F(5),
                NamedKey::F6 => Key::F(6),
                NamedKey::F7 => Key::F(7),
                NamedKey::F8 => Key::F(8),
                NamedKey::F9 => Key::F(9),
                NamedKey::F10 => Key::F(10),
                NamedKey::F11 => Key::F(11),
                NamedKey::F12 => Key::F(12),

                _ => return None,
            };
            Some((mapped, false))
        }

        WKey::Character(s) => {
            // Defensive: ignore multi-char weirdness
            let c = s.chars().next()?;

            // Ctrl+A is U+0001 up to Ctrl+Z at U+001A
            if (1..=26).contains(&(c as u32)) {
                return Some((Key::Char((b'a' + (c as u8) - 1) as char), true));
            }
            if (c as u32) < 0x20 {
                return None;
            }

            Some((Key::Char(c), false))
        }

        _ => None,
    }
}


fn tui_main(file_paths: Vec<String>, dir: Option<String>) -> io::Result<()> {
    let term_size = terminal::size().expect("Size could not be determined.");
    let size = Size { cols: term_size.0, rows: term_size.1 };
        
    let input = Box::new(CrosstermInput::new());

    let renderer = Box::new(CrossTermRenderer::new(size.clone()));
    TUI_ACTIVE.store(true, std::sync::atomic::Ordering::SeqCst);
    guard::start_terminal_watchdog(input::crossterm_input::terminal_gone);

    let mut app = App::new(size, renderer, input);

    open_all(&mut app, &file_paths, dir.as_deref());
    app.run();

    let code = app.exit_code;
    let farewell = app.farewell.take();
    // dropping the app gives the terminal back before anything is printed
    drop(app);
    TUI_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
    if let Some(text) = farewell {
        guard::say(&text);
    }
    if code != 0 {
        std::process::exit(code);
    }

    Ok(())
}

struct CliArgs {
    gui: bool,
    files: Vec<String>,
    /// A directory given on the command line: it becomes the project.
    dir: Option<String>,
}

fn parse_args() -> CliArgs {
    let mut gui = false;
    let mut files = Vec::new();

    let mut args = std::env::args().skip(1); // skip program name

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-g" | "--gui" => gui = true,
            _ if arg.starts_with('-') => {
                eprintln!("Unknown option: {}", arg);
            }
            _ => files.push(arg),
        }
    }

    // the app changes into the project root, so paths have to be absolute by then
    let files: Vec<String> = files
        .into_iter()
        .map(|f| {
            let p = std::path::Path::new(&f);
            if p.is_absolute() { f } else { std::env::current_dir().map(|d| d.join(p).to_string_lossy().to_string()).unwrap_or(f) }
        })
        .collect();

    let (dirs, files): (Vec<String>, Vec<String>) = files.into_iter().partition(|f| std::path::Path::new(f).is_dir());
    let dir = dirs.into_iter().next().map(|d| {
        std::fs::canonicalize(&d).map(|p| p.to_string_lossy().to_string()).unwrap_or(d)
    });

    CliArgs { gui, files, dir }
}

/// Set once the terminal is in raw mode on the alternate screen.
static TUI_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Puts the terminal back as it was. Every step is tried, none is allowed to fail the others.
fn restore_terminal() {
    if !TUI_ACTIVE.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let mut out = std::io::stdout();
    let _ = out.execute(EndSynchronizedUpdate);
    let _ = out.execute(crossterm::event::DisableBracketedPaste);
    let _ = out.execute(crossterm::event::DisableMouseCapture);
    let _ = terminal::disable_raw_mode();
    let _ = out.execute(cursor::Show);
    let _ = out.execute(terminal::LeaveAlternateScreen);
    let _ = out.flush();
}

// Oxidy comment
fn main() -> io::Result<()> {
    let cli = parse_args();

    guard::install_hook(restore_terminal);

    if cli.gui { gui_main(cli.files, cli.dir)?; }
    else { tui_main(cli.files, cli.dir)?; }

    Ok(())
}

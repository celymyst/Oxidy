use std::{io, time::Duration};

use crossterm::event::{poll, read, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};

use crate::core::types::Direction;
use crate::input::InputHandler;
use crate::keymap::event::{InputEvent, Key, Modifiers};

pub struct CrosstermInput;

impl InputHandler for CrosstermInput {
    fn poll(&mut self) -> io::Result<Option<InputEvent>> {
        if poll(Duration::from_millis(16))? {
            match read()? {
                Event::Key(e) => {
                    // Windows also reports key releases
                    if e.kind == KeyEventKind::Release {
                        return Ok(None);
                    }
                    Ok(Some(self.translate_key_event(e)))
                }
                Event::Resize(cols, rows) => Ok(Some(InputEvent::Resize { cols, rows })),
                Event::Mouse(e) => {
                    match e.kind {
                        MouseEventKind::ScrollDown => {
                            Ok(Some(InputEvent::Scroll(Direction::Down)))
                        }
                        MouseEventKind::ScrollUp => {
                            Ok(Some(InputEvent::Scroll(Direction::Up)))
                        }
                        _ => { Ok(None) }
                    }
                }
                _ => Ok(None),
            }
        } else {
            Ok(None)
        }
    }
}

impl CrosstermInput {
    pub fn new() -> Self {
        Self
    }

    fn translate_key_event(&mut self, event: KeyEvent) -> InputEvent {
        let mut shift = event.modifiers.contains(KeyModifiers::SHIFT);

        let key = match event.code {
            KeyCode::Char(c) => Key::Char(c),
            KeyCode::Enter => Key::Enter,
            KeyCode::Backspace => Key::Backspace,
            KeyCode::Tab => Key::Tab,
            KeyCode::BackTab => {
                shift = true;
                Key::Tab
            }
            KeyCode::Esc => Key::Esc,
            KeyCode::Left => Key::Left,
            KeyCode::Right => Key::Right,
            KeyCode::Up => Key::Up,
            KeyCode::Down => Key::Down,
            KeyCode::Home => Key::Home,
            KeyCode::End => Key::End,
            KeyCode::PageUp => Key::PageUp,
            KeyCode::PageDown => Key::PageDown,
            KeyCode::Delete => Key::Delete,
            KeyCode::Insert => Key::Insert,
            KeyCode::F(n) => Key::F(n),
            _ => Key::Unknown,
        };

        InputEvent::Key {
            key,
            modifiers: Modifiers {
                ctrl: event.modifiers.contains(KeyModifiers::CONTROL),
                alt: event.modifiers.contains(KeyModifiers::ALT),
                shift,
                super_key: event.modifiers.contains(KeyModifiers::SUPER),
            },
        }
    }
}

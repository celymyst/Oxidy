use crate::core::types::Direction;

pub use oxidy_core::{Key, Modifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseType {
    Down(MouseButton, u16, u16),
    Up(MouseButton, u16, u16),
    Drag(MouseButton, u16, u16),
    Move(u16, u16),
}

#[derive(Debug, Clone)]
pub enum InputEvent {
    Key { key: Key, modifiers: Modifiers },
    Mouse(MouseType),
    Scroll(Direction),
    Resize { cols: u16, rows: u16 },
    /// Text pasted through the terminal or the window.
    Paste(String),
}

pub mod crossterm_input;
pub mod wgpu_input;

use std::io;

pub use crossterm_input::CrosstermInput;
pub use wgpu_input::WgpuInput;

use crate::keymap::event::InputEvent;

pub trait InputHandler {
    fn poll(&mut self) -> io::Result<Option<InputEvent>>;
}

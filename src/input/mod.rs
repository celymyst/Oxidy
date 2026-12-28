pub mod crossterm_input;
pub mod wgpu_input;

use std::io;

pub use crossterm_input::CrosstermInput;
pub use wgpu_input::WgpuInput;

use crate::keymap::event::InputEvent;

pub trait InputHandler {
    /// The next event, waiting a little for one to arrive.
    fn poll(&mut self) -> io::Result<Option<InputEvent>>;

    /// The next event if one is already there. Never waits.
    fn poll_ready(&mut self) -> io::Result<Option<InputEvent>> {
        Ok(None)
    }
}

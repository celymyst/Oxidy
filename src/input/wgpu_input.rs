use std::io;

use crate::input::InputHandler;
use crate::keymap::event::InputEvent;

pub struct WgpuInput;

impl InputHandler for WgpuInput {
    fn poll(&mut self) -> io::Result<Option<InputEvent>> {
        Ok(None)
    }
}

impl WgpuInput {
    pub fn new() -> Self {
        Self
    }
}

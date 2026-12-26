pub mod cell;
pub mod chrome;
pub mod line;
pub mod shell;
pub mod tui;
pub mod gui;

pub use cell::{RenderCell, Grid, RenderLine, RenderBuffer, Rect};

use crate::core::editor::Editor;
use crate::core::types::Size;
use crate::plugins::config::Config;

pub trait Renderer {
    fn begin_frame(&mut self);
    fn draw_buffer(&mut self, editor: &Editor, config: &Config);
    fn end_frame(&mut self);
    fn resize(&mut self, new_size: Size);

    /// Rows and columns of character cells the screen has.
    fn area(&self) -> (usize, usize);

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
}

pub mod cell;
pub mod line;
pub mod tui;
pub mod gui;

pub use cell::{RenderCell, Grid, RenderLine, RenderBuffer, Rect};

use crate::core::editor::Editor;
use crate::core::types::Size;
use crate::plugins::config::Config;
use crate::ui::ui_manager::UiManager;

pub trait Renderer {
    fn begin_frame(&mut self);
    fn draw_buffer(&mut self, editor: &Editor, ui: &UiManager, config: &Config);
    fn end_frame(&mut self);
    fn resize(&mut self, new_size: Size);

    /// Rows and columns the text area has, after the bars around it.
    /// `line_count` is there because the gutter grows with the number of lines.
    fn text_viewport(&self, line_count: usize, top_offset: usize, bottom_offset: usize) -> (usize, usize);

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
}

/// Distinct from `gui::layer::Layer` (the GPU-specific draw trait) —
/// this one produces a backend-agnostic `Grid<RenderCell>`.
pub trait PresentationLayer {
    fn render(editor: &Editor, ui: &UiManager, config: &Config, rect: Rect) -> Grid<RenderCell>;
}

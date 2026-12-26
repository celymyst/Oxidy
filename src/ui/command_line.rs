use std::any::Any;

use crossterm::style::{Color, ContentStyle, Stylize};

use crate::{render::{RenderCell, Grid}, ui::ui_element::UiElement};
use crate::render::line::layout_line;

/// The line at the bottom of the screen: the `:` and `/` prompt while one is
/// open, otherwise the last message from the editor.
pub struct Command {
    pub command: String,
    pub prompt: char,
    pub shown: bool,
    /// Cursor position in chars, counted from the start of `command`.
    pub cursor: usize,
    pub message: Option<(String, bool)>,
}

impl Command {
    pub fn new() -> Self {
        Self {
            command: "".to_string(),
            prompt: ':',
            shown: false,
            cursor: 0,
            message: None,
        }
    }

    pub fn update_command(&mut self, new_command: String) {
        self.command = new_command;
    }

    /// Screen column of the text cursor while the prompt is open.
    pub fn cursor_column(&self) -> usize {
        use unicode_width::UnicodeWidthChar;
        2 + self.command.chars().take(self.cursor)
            .map(|c| c.width().unwrap_or(0))
            .sum::<usize>()
    }
}

impl UiElement for Command {
    fn as_any(&self) -> &dyn Any { self }
    fn as_any_mut(&mut self) -> &mut dyn Any { self }

    fn render(&self, frame: &mut Grid<RenderCell>) {
        let reset_color = Color::Rgb { r: 22, g: 22, b: 23 };
        let fg = Color::Rgb { r: 201, g: 199, b: 205 };
        let error = Color::Rgb { r: 224, g: 108, b: 117 };
        let amber = Color::Rgb { r: 0xE3, g: 0xB0, b: 0x62 };

        let Some(last) = frame.cells.len().checked_sub(1) else { return };
        let width = frame.cells[last].len();

        let (text, style) = if self.shown {
            (format!("{}{}", self.prompt, self.command), ContentStyle::new().on(reset_color).with(fg))
        } else if let Some((message, is_error)) = &self.message {
            let color = if *is_error { error } else { fg };
            (message.clone(), ContentStyle::new().on(reset_color).with(color))
        } else {
            return
        };

        let mut render_line = vec![RenderCell::space_col(reset_color); width];

        if self.shown {
            let prompt_style = ContentStyle::new().on(reset_color).with(amber);
            render_line[1] = RenderCell { ch: self.prompt, style: prompt_style, transparent: false };
            for (i, cell) in layout_line(&self.command, 1).iter().enumerate() {
                if 2 + i >= width { break; }
                render_line[2 + i] = RenderCell { ch: cell.ch, style, transparent: false };
            }
        } else {
            for (i, cell) in layout_line(&text, 1).iter().enumerate() {
                if 1 + i >= width { break; }
                render_line[1 + i] = RenderCell { ch: cell.ch, style, transparent: false };
            }
        }

        frame.cells[last] = render_line;
    }
}

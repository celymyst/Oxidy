use crossterm::style::{Color, ContentStyle, Stylize};

use crate::core::editor::Editor;
use crate::plugins::config::Config;
use crate::render::{Grid, PresentationLayer, Rect, RenderCell};
use crate::ui::ui_manager::UiManager;

pub struct GutterLayer;

impl PresentationLayer for GutterLayer {
    fn render(editor: &Editor, ui: &UiManager, config: &Config, rect: Rect) -> Grid<RenderCell> {
        let mut grid = Grid::new(
            rect.rows as usize,
            rect.cols as usize,
            RenderCell::blank()
        );

        let gutter_width = rect.cols as usize;
        let total_lines = editor.line_count();

        let scroll = editor.core.w().top;
        let cursor_line = editor.core.cursor_pos().line;

        let use_relative = config.opt.relative_numbers.unwrap_or(false);

        for screen_row in 0..rect.rows as usize {
            let buffer_row = screen_row + scroll;

            if buffer_row >= total_lines {
                for col in 0..gutter_width {
                    grid.cells[screen_row][col] = RenderCell::space(config);
                }
                grid.cells[screen_row][gutter_width - 2] = RenderCell::tilde(config);
                continue;
            }

            let line_number: usize = if use_relative {
                let dist = cursor_line.abs_diff(buffer_row);
                if dist == 0 {
                    buffer_row + 1
                } else {
                    dist
                }
            } else {
                buffer_row + 1
            };

            let text = format!("{:>width$} ", line_number, width = gutter_width - 1);

            for (i, ch) in text.chars().take(gutter_width).enumerate() {
                let mut fg = Color::DarkGrey;

                if buffer_row == cursor_line {
                    fg = config.current_theme().foreground();
                }

                grid.cells[screen_row][i] = RenderCell {
                    ch: ch,
                    style: ContentStyle::new()
                        .on(config.current_theme().background())
                        .with(fg),
                    transparent: false
                };
            }
        }


        grid
    }
}

use crossterm::style::{Color, ContentStyle, Stylize};

use crate::core::editor::Editor;
use crate::core::buffer::BufferView;
use crate::plugins::config::Config;
use crate::render::{Grid, PresentationLayer, Rect, RenderCell};
use crate::ui::ui_manager::UiManager;

pub struct GutterLayer;

impl PresentationLayer for GutterLayer {
    fn render(editor: &Editor, view: &BufferView, ui: &UiManager, config: &Config, rect: Rect) -> Grid<RenderCell> {
        let mut grid = Grid::new(
            rect.rows as usize,
            rect.cols as usize,
            RenderCell::blank()
        );

        let active_view = match editor.active_view() {
            Some(v) => v,
            None => {
                for row in 0..rect.rows as usize {
                    grid.cells[row][0] = RenderCell::space(config);
                    grid.cells[row][1] = RenderCell::space(config);
                    grid.cells[row][2] = RenderCell::space(config);
                    grid.cells[row][3] = RenderCell::tilde(config);
                    grid.cells[row][4] = RenderCell::space(config);
                }
                return grid;
            }
        };

        let gutter_width = rect.cols as usize;
        let buffer = editor.buffer(&view.buffer).unwrap();
        let total_lines = buffer.lines.len();

        let scroll = view.scroll.vertical;
        let cursor_line = view.cursor.row;

        let use_relative = config.opt.relative_numbers.unwrap();

        for screen_row in 0..rect.rows as usize {
            let buffer_row = screen_row + scroll;

            if buffer_row >= total_lines {
                for col in 0..gutter_width {
                    grid.cells[screen_row][col] = RenderCell::space(config);
                }
                grid.cells[screen_row][gutter_width - 2] = RenderCell::tilde(config);
                continue;
            }

            let line_number: i32 = if use_relative {
                let dist = (cursor_line as i32 - buffer_row as i32).abs();
                if dist == 0 {
                    (buffer_row + 1) as i32
                } else {
                    dist
                }
            } else {
                (buffer_row + 1) as i32
            };

            let text = format!("{:>width$} ", line_number, width = gutter_width - 1);

            for (i, ch) in text.chars().enumerate() {
                let mut fg = Color::DarkGrey;

                if buffer_row == cursor_line && view.id == active_view.id {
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

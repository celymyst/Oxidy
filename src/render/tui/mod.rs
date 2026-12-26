mod gutter_layer;
pub use gutter_layer::GutterLayer;

use std::io::{self, stdout, Stdout, Write};

use crossterm::cursor::SetCursorStyle;
use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::style::{Color, ContentStyle, ResetColor, SetStyle, StyledContent, Stylize};
use crossterm::{cursor::{self, MoveTo}, terminal, QueueableCommand};
use crossterm::{queue, ExecutableCommand};

use unicode_width::UnicodeWidthChar;

use oxidy_core::Mode;

use crate::plugins::config::Config;
use crate::render::{Renderer, PresentationLayer};
use crate::render::line::{layout_line, WIDE_TAIL};
use crate::core::types::{Size, Token};
use crate::render::{RenderBuffer, RenderCell, RenderLine, Grid, Rect};
use crate::ui::command_line::Command;
use crate::ui::ui_manager::UiManager;
use crate::core::editor::Editor;

use crate::log;

/// Columns the line numbers take, including the gap before the text.
pub const GUTTER_WIDTH: u16 = 6;

pub struct TextLayer;

impl TextLayer {
    fn render_lines(grid: &mut Grid<RenderCell>, editor: &Editor, config: &Config, rect: &Rect) {
        let theme = config.current_theme();
        let (bg, fg) = (theme.background(), theme.foreground());
        let (selection_bg, match_bg, current_bg) = (theme.selection(), theme.search_match(), theme.search_current());

        let core = &editor.core;
        let window = core.w();
        let tab = core.opts.tab_width;
        let cursor = core.cursor_pos();
        let width = rect.cols as usize;
        let line_count = editor.line_count();

        for screen_row in 0..rect.rows as usize {
            let row = window.top + screen_row;
            if row >= line_count {
                continue;
            }

            let text = editor.line(row);
            let char_count = text.chars().count();
            let cells = layout_line(&text, tab);

            let mut colors = vec![fg; char_count];
            for token in editor.highlighter.highlight(&text, row) {
                for k in 0..token.text.chars().count() {
                    if let Some(slot) = colors.get_mut(token.offset + k) {
                        *slot = token.style.unwrap_or(fg);
                    }
                }
            }

            let selection = core.visual_span(row);
            let matches = core.search_matches(row);
            let current = matches
                .iter()
                .position(|&(s, e)| row == cursor.line && cursor.col >= s && cursor.col < e);

            let style_at = |idx: usize| -> ContentStyle {
                let mut text_color = colors.get(idx).copied().unwrap_or(fg);
                let mut back = bg;
                if let Some(m) = matches.iter().position(|&(s, e)| idx >= s && idx < e) {
                    if Some(m) == current {
                        back = current_bg;
                        text_color = bg;
                    } else {
                        back = match_bg;
                    }
                }
                if let Some((s, e)) = selection {
                    if idx >= s && idx < e {
                        back = selection_bg;
                    }
                }
                ContentStyle::new().on(back).with(text_color)
            };

            let line = &mut grid.cells[screen_row];
            for (i, cell) in cells.iter().enumerate() {
                if i < window.left {
                    continue;
                }
                let screen_col = i - window.left;
                if screen_col >= width {
                    break;
                }
                line[screen_col] = RenderCell { ch: cell.ch, style: style_at(cell.idx), transparent: false };
            }

            // a selection that includes the line break shows one extra cell
            if let Some((_, e)) = selection {
                if e > char_count {
                    let at = cells.len();
                    if at >= window.left && at - window.left < width {
                        line[at - window.left] = RenderCell {
                            ch: ' ',
                            style: ContentStyle::new().on(selection_bg).with(fg),
                            transparent: false,
                        };
                    }
                }
            }
        }
    }
}


impl PresentationLayer for TextLayer {
    fn render(editor: &Editor, ui: &UiManager, config: &Config, rect: Rect) -> Grid<RenderCell> {
        let mut grid = Grid::new(
            rect.rows as usize,
            rect.cols as usize,
            RenderCell::space(config)
        );

        Self::render_lines(&mut grid, editor, config, &rect);

        grid
    }
}

pub struct UiLayer;

impl PresentationLayer for UiLayer {
    fn render(editor: &Editor, ui: &UiManager, config: &Config, rect: Rect) -> Grid<RenderCell> {
        let mut grid = Grid::new(
            rect.rows as usize,
            rect.cols as usize,
            RenderCell::blank()
        );

        ui.render(&mut grid);

        grid
    }
}

pub struct Composite;

impl Composite {
    pub fn merge(
        gutter: &Grid<RenderCell>,
        text: &Grid<RenderCell>,
    ) -> Grid<RenderCell> {

        let mut out = gutter.clone();

        for row in 0..out.rows() {
            out.cells[row].extend_from_slice(&text.cells[row]);
        }

        out
    }

    pub fn overlay(
        base: &Grid<RenderCell>,
        overlay: &Grid<RenderCell>
    ) -> Grid<RenderCell> {
        let mut out = base.clone();

        for row in 0..overlay.cells.len() {
            for col in 0..overlay.cells[row].len() {
                let cell = overlay.cells[row][col].clone();
                if !cell.transparent {
                    out.cells[row][col] = cell;
                }
            }
        }

        out
    }
}


pub struct CrossTermRenderer {
    pub size: Size,
    pub previous_frame: Grid<RenderCell>,
    pub output: Stdout,
    /// One frame is built here and written in a single call, so a terminal
    /// without synchronized updates never shows half a frame.
    frame_buf: Vec<u8>,
    /// Cursor column, row and style code of the frame on screen.
    last_cursor: Option<(u16, u16, u8)>,
    /// Set when the frame being built matches the one on screen.
    frame_unchanged: bool,
    cursor_unchanged: bool,
}

impl CrossTermRenderer {
    pub fn new(size: Size) -> Self {
        let mut output = stdout();
        output.execute(terminal::EnterAlternateScreen).expect("Could not enter Alternate Screen.");
        terminal::enable_raw_mode().expect("Could not enable raw mode.");
        output.execute(EnableMouseCapture).expect("Could not enable mouse capture.");

        Self {
            size: size.clone(),
            previous_frame: Grid::new(
                size.rows as usize,
                size.cols as usize,
                RenderCell::blank()
            ),
            output: output,
            frame_buf: Vec::with_capacity(32 * 1024),
            last_cursor: None,
            frame_unchanged: false,
            cursor_unchanged: false,
        }
    }

    fn draw_frame(&mut self, frame: Grid<RenderCell>, config: &Config) {
        self.frame_unchanged = frame == self.previous_frame;
        if self.frame_unchanged {
            return;
        }

        let mut out = std::mem::take(&mut self.frame_buf);

        queue!(out, MoveTo(0, 0)).unwrap();

        for row in 0..frame.rows() {
            let new_line = &frame.cells[row];

            if let Some(old_line) = self.previous_frame.get(row) {
                if old_line != new_line {
                    self.draw_render_line(&mut out, new_line, config);
                }
            } else {
                self.draw_render_line(&mut out, new_line, config);
            }

            if row + 1 < frame.rows() {
                write!(out, "\r\n").unwrap();
            }
        }

        self.frame_buf = out;
        self.previous_frame = frame;
    }

    fn draw_render_line(
        &self,
        output: &mut impl Write,
        line: &[RenderCell],
        config: &Config
    ) {

        let mut current_style: Option<ContentStyle> = None;
        let mut printed_cols = 0;

        for cell in line {
            // the right half of a wide character is already covered by the left half
            if cell.ch == WIDE_TAIL { continue; }

            // apply style if needed
            if current_style.as_ref() != Some(&cell.style) {
                queue!(output, SetStyle(cell.style)).ok();
                current_style = Some(cell.style);
            }

            // print the character
            write!(output, "{}", cell.ch).ok();

            printed_cols += cell.ch.width().unwrap_or(1);
        }

        // now pad remaining columns
        let total_cols = self.size.cols as usize;

        if printed_cols < total_cols {
            let style = RenderCell::default_style(config);
            queue!(output, SetStyle(style)).ok();

            let missing = total_cols - printed_cols;
            write!(output, "{}", " ".repeat(missing)).ok();
        }

        let _ = queue!(output, ResetColor);
    }
}

impl Renderer for CrossTermRenderer {
    fn begin_frame(&mut self) {
        self.frame_buf.clear();
        self.frame_unchanged = false;
        self.cursor_unchanged = false;
        queue!(self.frame_buf, terminal::BeginSynchronizedUpdate, cursor::Hide).expect("Could not begin frame.");
    }

    fn draw_buffer(&mut self, editor: &Editor, ui: &UiManager, config: &Config) {
        let gutter_width = GUTTER_WIDTH;
        let ui_offset = ui.top_offset();
        let (rows, text_cols) = self.text_viewport(editor.line_count(), ui_offset, ui.bottom_offset());

        let mut final_frame = Grid::new(
            self.size.rows as usize,
            self.size.cols as usize,
            RenderCell::space(config)
        );

        let gutter = GutterLayer::render(editor, ui, config, Rect {
            x: 0, y: 0,
            cols: gutter_width,
            rows: rows as u16
        });

        let text = TextLayer::render(editor, ui, config, Rect {
            x: gutter_width, y: 0,
            cols: text_cols as u16,
            rows: rows as u16
        });

        let view_frame = Composite::merge(&gutter, &text);
        final_frame.blit(&view_frame, 0, ui_offset);

        let ui_layer = UiLayer::render(editor, ui, config, Rect {
            x: 0, y: 0,
            cols: self.size.cols,
            rows: self.size.rows
        });

        final_frame = Composite::overlay(&final_frame, &ui_layer);

        self.draw_frame(final_frame, config);

        let core = &editor.core;
        let (col, row) = match (core.mode(), ui.get::<Command>()) {
            (Mode::Cmdline(_), Some(command)) => (command.cursor_column(), (self.size.rows as usize).saturating_sub(1)),
            _ => {
                let pos = core.cursor_pos();
                let window = core.w();
                let display = core.text().display_col(pos.line, pos.col, core.opts.tab_width);
                (
                    gutter_width as usize + display.saturating_sub(window.left),
                    ui_offset + pos.line.saturating_sub(window.top),
                )
            }
        };

        let style = core.cursor_style();
        let col = (col.min((self.size.cols as usize).saturating_sub(1))) as u16;
        let row = (row.min((self.size.rows as usize).saturating_sub(1))) as u16;
        let style_code = match style {
            oxidy_core::CursorStyle::Block => 0u8,
            oxidy_core::CursorStyle::Bar => 1,
            oxidy_core::CursorStyle::Underline => 2,
        };

        self.cursor_unchanged = self.last_cursor == Some((col, row, style_code));
        self.last_cursor = Some((col, row, style_code));

        let _ = queue!(self.frame_buf, match style {
            oxidy_core::CursorStyle::Block => cursor::SetCursorStyle::BlinkingBlock,
            oxidy_core::CursorStyle::Bar => cursor::SetCursorStyle::BlinkingBar,
            oxidy_core::CursorStyle::Underline => cursor::SetCursorStyle::BlinkingUnderScore,
        });
        queue!(self.frame_buf, cursor::MoveTo(col, row)).expect("Could not move cursor.");
    }

    fn end_frame(&mut self) {
        // nothing moved since the last frame, so the terminal already shows it
        if self.frame_unchanged && self.cursor_unchanged {
            self.frame_buf.clear();
            return;
        }

        queue!(self.frame_buf, cursor::Show, terminal::EndSynchronizedUpdate).expect("Could not end frame.");

        let mut out = self.output.lock();
        out.write_all(&self.frame_buf).expect("Could not write frame.");
        out.flush().expect("Could not flush output.");
        drop(out);
        self.frame_buf.clear();
    }

    fn resize(&mut self, new_size: Size) {
        self.size = new_size;
        // forget the last frame so the next draw repaints every row
        self.previous_frame = Grid { cells: Vec::new() };
        self.last_cursor = None;
    }

    fn text_viewport(&self, _line_count: usize, top_offset: usize, bottom_offset: usize) -> (usize, usize) {
        let rows = (self.size.rows as usize).saturating_sub(top_offset + bottom_offset).max(1);
        let cols = (self.size.cols as usize).saturating_sub(GUTTER_WIDTH as usize).max(1);
        (rows, cols)
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        return self
    }
}

impl Drop for CrossTermRenderer {
    fn drop(&mut self) {
        terminal::disable_raw_mode().expect("Could not disable raw mode.");
        self.output.execute(terminal::LeaveAlternateScreen).expect("Could not leave alternate screen.");
        self.output.execute(cursor::Show).expect("Could not show cursor.");
        self.output.execute(DisableMouseCapture).expect("Could not disable mouse capture.");
    }
}

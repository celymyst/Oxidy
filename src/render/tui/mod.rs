use std::io::{stdout, Stdout, Write};

use crossterm::style::{ContentStyle, ResetColor, SetStyle};
use crossterm::{cursor::{self, MoveTo}, terminal, QueueableCommand};
use crossterm::event::{DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture};
use crossterm::{queue, ExecutableCommand};

use unicode_width::UnicodeWidthChar;

use crate::plugins::config::Config;
use crate::render::Renderer;
use crate::render::line::WIDE_TAIL;
use crate::render::shell;
use crate::core::types::Size;
use crate::render::{RenderCell, Grid};
use crate::core::editor::Editor;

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
    cursor_visible: bool,
}

impl CrossTermRenderer {
    pub fn new(size: Size) -> Self {
        let mut output = stdout();
        output.execute(terminal::EnterAlternateScreen).expect("Could not enter Alternate Screen.");
        terminal::enable_raw_mode().expect("Could not enable raw mode.");
        output.execute(EnableMouseCapture).expect("Could not enable mouse capture.");
        // pasted text arrives as one event instead of keys that autoindent would stagger
        let _ = output.execute(EnableBracketedPaste);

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
            cursor_visible: true,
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

    fn draw_buffer(&mut self, editor: &Editor, config: &Config) {
        let frame = shell::paint(editor, config, self.size.rows as usize, self.size.cols as usize, false);
        self.draw_frame(frame.grid, config);

        // (column, row, style code); style 255 means the cursor is hidden
        let place = match &frame.cursor {
            Some(c) => {
                let code = match c.style {
                    oxidy_core::CursorStyle::Block => 0u8,
                    oxidy_core::CursorStyle::Bar => 1,
                    oxidy_core::CursorStyle::Underline => 2,
                };
                let col = c.col.min(self.size.cols.saturating_sub(1));
                let row = c.row.min(self.size.rows.saturating_sub(1));
                (col, row, code)
            }
            None => (0, 0, 255),
        };

        self.cursor_unchanged = self.last_cursor == Some(place);
        self.last_cursor = Some(place);
        self.cursor_visible = place.2 != 255;

        if let Some(c) = &frame.cursor {
            let _ = queue!(self.frame_buf, match c.style {
                oxidy_core::CursorStyle::Block => cursor::SetCursorStyle::BlinkingBlock,
                oxidy_core::CursorStyle::Bar => cursor::SetCursorStyle::BlinkingBar,
                oxidy_core::CursorStyle::Underline => cursor::SetCursorStyle::BlinkingUnderScore,
            });
            queue!(self.frame_buf, cursor::MoveTo(place.0, place.1)).expect("Could not move cursor.");
        }
    }

    fn end_frame(&mut self) {
        // nothing moved since the last frame, so the terminal already shows it
        if self.frame_unchanged && self.cursor_unchanged {
            self.frame_buf.clear();
            return;
        }

        if self.cursor_visible {
            queue!(self.frame_buf, cursor::Show).expect("Could not show cursor.");
        }
        queue!(self.frame_buf, terminal::EndSynchronizedUpdate).expect("Could not end frame.");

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

    fn area(&self) -> (usize, usize) {
        (self.size.rows as usize, self.size.cols as usize)
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        return self
    }
}

impl Drop for CrossTermRenderer {
    fn drop(&mut self) {
        // a failure here must not panic: Drop also runs while a panic unwinds, and one step failing
        // (a closed terminal, say) is no reason to skip the others
        let _ = self.output.execute(DisableBracketedPaste);
        let _ = self.output.execute(DisableMouseCapture);
        let _ = terminal::disable_raw_mode();
        let _ = self.output.execute(cursor::Show);
        let _ = self.output.execute(terminal::LeaveAlternateScreen);
    }
}

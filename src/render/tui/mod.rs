use std::io::{stdout, Stdout, Write};

use crossterm::style::{Attribute, ContentStyle, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor, SetUnderlineColor};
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
        diff_frame(&mut out, &self.previous_frame, &frame, self.size.cols as usize, RenderCell::default_style(config));
        self.frame_buf = out;
        self.previous_frame = frame;
    }
}

/// Writes what turns the screen showing `previous` into `frame`. Rows without a counterpart in
/// `previous` (the first frame, or after a resize) are written whole, and a row that is short
/// of `total_cols` is filled up with `pad`.
fn diff_frame(out: &mut Vec<u8>, previous: &Grid<RenderCell>, frame: &Grid<RenderCell>, total_cols: usize, pad: ContentStyle) {
    // what the terminal is set to right now: a finished frame leaves it reset
    let mut style = ContentStyle::new();
    // where the terminal's cursor is, when that is known
    let mut at: Option<(usize, usize)> = None;

    for row in 0..frame.rows() {
        let new_line = &frame.cells[row];
        match previous.get(row).filter(|old| old.len() == new_line.len()) {
            None => {
                write_span(out, row, 0, new_line.len(), new_line, &mut style, &mut at, total_cols);
                let printed: usize = new_line.iter().filter(|c| c.ch != WIDE_TAIL).map(|c| c.ch.width().unwrap_or(1)).sum();
                if printed < total_cols {
                    switch_style(out, &style, &pad);
                    style = pad;
                    out.extend(std::iter::repeat(b' ').take(total_cols - printed));
                    at = None;
                }
            }
            Some(old) => {
                for (start, end) in changed_spans(old, new_line) {
                    write_span(out, row, start, end, new_line, &mut style, &mut at, total_cols);
                }
            }
        }
    }

    if style != ContentStyle::new() {
        let _ = queue!(out, ResetColor);
    }
}

/// A wide character is a head cell and a tail cell. Scrolling sideways or a popup drawn over
/// text can leave one half alone; it becomes a blank, because the terminal has no cell to
/// match a half and the columns after it would shift.
fn fix_wide_halves(grid: &mut Grid<RenderCell>) {
    let is_head = |c: &RenderCell| c.ch != WIDE_TAIL && c.ch.width() == Some(2);
    for row in grid.cells.iter_mut() {
        let n = row.len();
        for i in 0..n {
            if is_head(&row[i]) {
                if i + 1 >= n || row[i + 1].ch != WIDE_TAIL {
                    row[i].ch = ' ';
                }
            } else if row[i].ch == WIDE_TAIL && !(i > 0 && is_head(&row[i - 1])) {
                row[i].ch = ' ';
            }
        }
    }
}

/// Cells between two changed ones that are rewritten as well, because moving the cursor over
/// them costs about as many bytes as printing them.
const GAP: usize = 6;

/// The ranges `[start, end)` of a row that differ from what is on screen. A wide character is
/// never split: its right half always comes with its left half.
fn changed_spans(old: &[RenderCell], new: &[RenderCell]) -> Vec<(usize, usize)> {
    let n = new.len();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < n {
        if old[i] == new[i] {
            i += 1;
            continue;
        }
        let mut start = i;
        let mut end = i + 1;
        loop {
            let mut k = end;
            while k < n && old[k] == new[k] {
                k += 1;
            }
            if k < n && k - end <= GAP {
                end = k + 1;
            } else {
                break;
            }
        }
        if start > 0 && new[start].ch == WIDE_TAIL {
            start -= 1;
        }
        if end < n && new[end].ch == WIDE_TAIL {
            end += 1;
        }
        spans.push((start, end));
        i = end;
    }
    spans
}

/// Writes `cells[start..end]` of `row`, moving the cursor there first when it is not already.
fn write_span(
    out: &mut Vec<u8>,
    row: usize,
    start: usize,
    end: usize,
    cells: &[RenderCell],
    style: &mut ContentStyle,
    at: &mut Option<(usize, usize)>,
    total_cols: usize,
) {
    if *at != Some((start, row)) {
        let _ = queue!(out, MoveTo(start as u16, row as u16));
    }
    for cell in &cells[start..end] {
        // the right half of a wide character is already covered by the left half
        if cell.ch == WIDE_TAIL {
            continue;
        }
        if cell.style != *style {
            switch_style(out, style, &cell.style);
            *style = cell.style;
        }
        let mut buf = [0u8; 4];
        out.extend_from_slice(cell.ch.encode_utf8(&mut buf).as_bytes());
    }
    // after the last column the cursor waits to wrap, so its place is not known
    *at = if end >= total_cols { None } else { Some((end, row)) };
}

/// Turns the terminal from `from` into `to`, sending only what differs. A color or an
/// attribute that has to go is cleared with a reset first.
fn switch_style(out: &mut Vec<u8>, from: &ContentStyle, to: &ContentStyle) {
    let drops_color = (from.background_color.is_some() && to.background_color.is_none())
        || (from.foreground_color.is_some() && to.foreground_color.is_none())
        || (from.underline_color.is_some() && to.underline_color.is_none());
    let drops_attr = Attribute::iterator().any(|a| from.attributes.has(a) && !to.attributes.has(a));
    let mut from = *from;
    if drops_color || drops_attr {
        let _ = queue!(out, ResetColor);
        from = ContentStyle::new();
    }
    if to.background_color != from.background_color {
        if let Some(c) = to.background_color {
            let _ = queue!(out, SetBackgroundColor(c));
        }
    }
    if to.foreground_color != from.foreground_color {
        if let Some(c) = to.foreground_color {
            let _ = queue!(out, SetForegroundColor(c));
        }
    }
    if to.underline_color != from.underline_color {
        if let Some(c) = to.underline_color {
            let _ = queue!(out, SetUnderlineColor(c));
        }
    }
    for a in Attribute::iterator() {
        if to.attributes.has(a) && !from.attributes.has(a) {
            let _ = queue!(out, SetAttribute(a));
        }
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
        let mut grid = frame.grid;
        fix_wide_halves(&mut grid);
        self.draw_frame(grid, config);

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

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::style::Color;

    /// A small terminal: cursor moves, colors, bold, and wide characters that blank their other
    /// half when one half is overwritten.
    struct Screen {
        cols: usize,
        cells: Vec<Vec<(char, ContentStyle)>>,
        x: usize,
        y: usize,
        style: ContentStyle,
    }

    impl Screen {
        fn showing(grid: &Grid<RenderCell>) -> Self {
            let cells = grid.cells.iter().map(|r| r.iter().map(|c| (c.ch, c.style)).collect()).collect();
            Screen { cols: grid.cols(), cells, x: 0, y: 0, style: ContentStyle::new() }
        }

        fn blank(rows: usize, cols: usize) -> Self {
            Screen { cols, cells: vec![vec![(' ', ContentStyle::new()); cols]; rows], x: 0, y: 0, style: ContentStyle::new() }
        }

        fn put(&mut self, c: char) {
            let w = c.width().unwrap_or(1);
            if self.x >= self.cols {
                return;
            }
            let (x, y) = (self.x, self.y);
            // overwriting the right half of a wide character blanks its left half, and the other way round
            if self.cells[y][x].0 == WIDE_TAIL && x > 0 {
                self.cells[y][x - 1].0 = ' ';
            }
            if x + 1 < self.cols && self.cells[y][x + 1].0 == WIDE_TAIL && self.cells[y][x].0 != WIDE_TAIL {
                self.cells[y][x + 1].0 = ' ';
            }
            self.cells[y][x] = (c, self.style);
            if w == 2 && x + 1 < self.cols {
                if x + 2 < self.cols && self.cells[y][x + 2].0 == WIDE_TAIL {
                    self.cells[y][x + 2].0 = ' ';
                }
                self.cells[y][x + 1] = (WIDE_TAIL, self.style);
            }
            self.x = (x + w).min(self.cols);
        }

        fn sgr(&mut self, params: &[u32]) {
            let mut i = 0;
            if params.is_empty() {
                self.style = ContentStyle::new();
            }
            while i < params.len() {
                match params[i] {
                    0 => self.style = ContentStyle::new(),
                    1 => self.style.attributes.set(Attribute::Bold),
                    38 | 48 if params.get(i + 1) == Some(&2) => {
                        let c = Color::Rgb { r: params[i + 2] as u8, g: params[i + 3] as u8, b: params[i + 4] as u8 };
                        if params[i] == 38 { self.style.foreground_color = Some(c) } else { self.style.background_color = Some(c) }
                        i += 4;
                    }
                    other => panic!("unexpected SGR {other}"),
                }
                i += 1;
            }
        }

        fn apply(&mut self, bytes: &[u8]) {
            let text = std::str::from_utf8(bytes).unwrap();
            let mut chars = text.chars().peekable();
            while let Some(c) = chars.next() {
                if c != '\x1b' {
                    self.put(c);
                    continue;
                }
                assert_eq!(chars.next(), Some('['));
                let mut body = String::new();
                let fin = loop {
                    let n = chars.next().unwrap();
                    if n.is_ascii_alphabetic() {
                        break n;
                    }
                    body.push(n);
                };
                let params: Vec<u32> = body.split(';').filter(|p| !p.is_empty()).map(|p| p.parse().unwrap()).collect();
                match fin {
                    'H' => {
                        self.y = params[0] as usize - 1;
                        self.x = params[1] as usize - 1;
                    }
                    'm' => self.sgr(&params),
                    other => panic!("unexpected CSI {other}"),
                }
            }
        }
    }

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    fn style(i: usize) -> ContentStyle {
        let mut s = ContentStyle::new();
        match i {
            0 => {}
            1 => s.foreground_color = Some(Color::Rgb { r: 200, g: 10, b: 10 }),
            2 => {
                s.foreground_color = Some(Color::Rgb { r: 200, g: 10, b: 10 });
                s.background_color = Some(Color::Rgb { r: 1, g: 2, b: 3 });
            }
            3 => {
                s.background_color = Some(Color::Rgb { r: 1, g: 2, b: 3 });
                s.attributes.set(Attribute::Bold);
            }
            _ => {
                s.foreground_color = Some(Color::Rgb { r: 9, g: 9, b: 9 });
                s.attributes.set(Attribute::Bold);
            }
        }
        s
    }

    fn cell(ch: char, st: usize) -> RenderCell {
        RenderCell { ch, style: style(st), transparent: false }
    }

    /// A row of `cols` cells with narrow and wide characters, wide ones followed by their tail.
    fn random_row(rng: &mut Rng, cols: usize) -> Vec<RenderCell> {
        let mut row = Vec::with_capacity(cols);
        let mut st = rng.below(5);
        while row.len() < cols {
            if rng.below(6) == 0 {
                st = rng.below(5);
            }
            let left = cols - row.len();
            if left >= 2 && rng.below(5) == 0 {
                row.push(cell(if rng.below(2) == 0 { '漢' } else { '字' }, st));
                row.push(cell(WIDE_TAIL, st));
            } else {
                row.push(cell(['a', 'b', ' ', '-'][rng.below(4)], st));
            }
        }
        row
    }

    /// A row like `old` with a few cells replaced, so most cells stay the same.
    fn mutate(rng: &mut Rng, old: &[RenderCell]) -> Vec<RenderCell> {
        let fresh = random_row(rng, old.len());
        let mut row = old.to_vec();
        let mut i = 0;
        while i < row.len() {
            if rng.below(5) == 0 {
                // copy a short run from the fresh row; keep wide characters whole
                let run = 1 + rng.below(4);
                let mut j = i;
                while j < (i + run).min(row.len()) {
                    row[j] = fresh[j].clone();
                    j += 1;
                }
                // a wide character cut by the run is fixed by taking its other half too
                while j < row.len() && fresh[j].ch == WIDE_TAIL && row[j] != fresh[j] {
                    row[j] = fresh[j].clone();
                    j += 1;
                }
                i = j;
            }
            i += 1;
        }
        // cut halves that do not pair up are not valid frames: repair them to spaces
        for k in 0..row.len() {
            let head_before = k > 0 && row[k - 1].ch.width() == Some(2) && row[k - 1].ch != WIDE_TAIL;
            if row[k].ch == WIDE_TAIL && !head_before {
                row[k] = cell(' ', 0);
            }
            if row[k].ch.width() == Some(2) && (k + 1 >= row.len() || row[k + 1].ch != WIDE_TAIL) {
                row[k] = cell(' ', 0);
            }
        }
        row
    }

    fn check(screen: &Screen, frame: &Grid<RenderCell>, what: &str) {
        for (y, row) in frame.cells.iter().enumerate() {
            for (x, c) in row.iter().enumerate() {
                let (ch, st) = screen.cells[y][x];
                assert_eq!(ch, c.ch, "{what}: char at row {y} col {x}");
                // the right half of a wide character shows the style of its left half
                if c.ch != WIDE_TAIL {
                    assert_eq!(st, c.style, "{what}: style at row {y} col {x}");
                }
            }
        }
    }

    #[test]
    fn diffs_leave_the_terminal_showing_the_frame() {
        let (rows, cols) = (6, 24);
        let mut rng = Rng(0x9E3779B97F4A7C15);
        for round in 0..400 {
            let mut previous = Grid { cells: (0..rows).map(|_| random_row(&mut rng, cols)).collect() };
            let mut screen = Screen::showing(&previous);
            for frame_no in 0..6 {
                let frame = Grid {
                    cells: previous
                        .cells
                        .iter()
                        .map(|r| if rng.below(4) == 0 { random_row(&mut rng, cols) } else if rng.below(3) == 0 { r.clone() } else { mutate(&mut rng, r) })
                        .collect(),
                };
                let mut out = Vec::new();
                diff_frame(&mut out, &previous, &frame, cols, ContentStyle::new());
                screen.apply(&out);
                check(&screen, &frame, &format!("round {round} frame {frame_no}"));
                // the frame leaves the terminal reset, so the next one can rely on it
                assert_eq!(screen.style, ContentStyle::new(), "round {round} frame {frame_no}: style left on");
                previous = frame;
            }
        }
    }

    #[test]
    fn the_first_frame_and_a_frame_after_a_resize_are_written_whole() {
        let mut rng = Rng(12345);
        let frame = Grid { cells: (0..4).map(|_| random_row(&mut rng, 20)).collect() };
        let mut screen = Screen::blank(4, 20);
        let mut out = Vec::new();
        diff_frame(&mut out, &Grid { cells: Vec::new() }, &frame, 20, ContentStyle::new());
        screen.apply(&out);
        check(&screen, &frame, "first frame");
    }

    #[test]
    fn a_cursor_move_on_a_row_costs_a_few_cells_not_the_row() {
        let old = vec![cell('a', 1); 100];
        let mut new = old.clone();
        new[40] = cell('b', 1);
        let previous = Grid { cells: vec![old] };
        let frame = Grid { cells: vec![new] };
        let mut out = Vec::new();
        diff_frame(&mut out, &previous, &frame, 100, ContentStyle::new());
        assert!(out.len() < 40, "wrote {} bytes for one changed cell", out.len());
    }

    #[test]
    fn a_lone_half_of_a_wide_character_becomes_a_blank() {
        let st = style(0);
        let row = |chars: &[char]| chars.iter().map(|&ch| RenderCell { ch, style: st, transparent: false }).collect::<Vec<_>>();
        let mut grid = Grid { cells: vec![
            row(&[WIDE_TAIL, 'a', '漢', WIDE_TAIL, 'b']),     // a tail cut off at the left
            row(&['a', 'b', '漢']),                            // a head with no room for its tail
            row(&['漢', 'x', WIDE_TAIL, 'y']),                 // a tail whose head is another cell
            row(&['漢', WIDE_TAIL, '字', WIDE_TAIL]),          // whole characters stay
        ] };
        fix_wide_halves(&mut grid);
        let shown: Vec<String> = grid.cells.iter().map(|r| r.iter().map(|c| if c.ch == WIDE_TAIL { '_' } else { c.ch }).collect()).collect();
        assert_eq!(shown, vec![" a漢_b", "ab ", " x y", "漢_字_"]);
    }

    #[test]
    fn nearby_changes_share_one_move() {
        let spans = changed_spans(&vec![cell('a', 0); 30], &{
            let mut v = vec![cell('a', 0); 30];
            v[3] = cell('b', 0);
            v[8] = cell('b', 0);
            v[25] = cell('b', 0);
            v
        });
        assert_eq!(spans, vec![(3, 9), (25, 26)]);
    }
}

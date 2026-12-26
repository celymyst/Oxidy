//! Paints the whole editor into a grid of character cells: buffer tabs, the
//! file tree, every window with its status row, the echo line, and the
//! which-key and completion overlays. The terminal frontend writes this grid
//! out as it is. Positions come from `oxidy_core::Editor::geometry`.

use crossterm::style::{Color, ContentStyle, Stylize};
use unicode_width::UnicodeWidthChar;

use oxidy_core::{CandKind, CursorStyle, DocKind, EchoKind, Mode, OutKind, PaneStatus, Rect as CoreRect, Severity};

use crate::core::editor::Editor;
use crate::plugins::config::Config;
use crate::render::chrome::Chrome;
use crate::render::line::{layout_line, WIDE_TAIL};
use crate::render::{Grid, RenderCell};
use crate::syntax::Palette;
use crate::ui::mode::{hint_long, hint_short, mode_info};

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb { r, g, b }
}

pub struct CursorPlace {
    pub col: u16,
    pub row: u16,
    pub style: CursorStyle,
    /// The mode color, for frontends that draw their own cursor.
    pub rgb: (u8, u8, u8),
}

/// A strip of cells with a base color. In the window frontend, runs inside it
/// that have another background become rounded chips.
#[derive(Clone, Debug)]
pub struct Bar {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub bg: Color,
}

/// A floating box, in cells.
#[derive(Clone, Debug)]
pub struct Panel {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub bg: Color,
}

/// A vertical divider, in cells.
#[derive(Clone, Debug)]
pub struct Rule {
    pub x: usize,
    pub y: usize,
    pub len: usize,
}

pub struct Frame {
    pub grid: Grid<RenderCell>,
    /// None hides the cursor.
    pub cursor: Option<CursorPlace>,
    /// Only filled for the window frontend.
    pub bars: Vec<Bar>,
    pub panels: Vec<Panel>,
    pub rules: Vec<Rule>,
    /// The other cursors that the window frontend draws itself, as (col, row). They have the
    /// shape of `cursor`. Block cursors are cells in the grid instead and are not listed here.
    pub extras: Vec<(u16, u16)>,
    /// The color of dividers and the border of floating boxes.
    pub rule: Color,
}

fn st(fg: Color, bg: Color) -> ContentStyle {
    ContentStyle::new().on(bg).with(fg)
}

fn bold(fg: Color, bg: Color) -> ContentStyle {
    ContentStyle::new().on(bg).with(fg).bold()
}

fn width_of(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// `s` cut to `max` cells, with an ellipsis in front when it does not fit.
fn tail_fit(s: &str, max: usize) -> String {
    if width_of(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: Vec<char> = Vec::new();
    let mut w = 1;
    for c in s.chars().rev() {
        let cw = c.width().unwrap_or(0);
        if w + cw > max {
            break;
        }
        w += cw;
        out.push(c);
    }
    out.push('…');
    out.reverse();
    out.into_iter().collect()
}

/// `s` cut to `max` cells, with an ellipsis at the end when it does not fit.
fn head_fit(s: &str, max: usize) -> String {
    if width_of(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut w = 1;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw > max {
            break;
        }
        w += cw;
        out.push(c);
    }
    out.push('…');
    out
}

struct Canvas {
    grid: Grid<RenderCell>,
    rows: usize,
    cols: usize,
    /// Window frontend: dividers and box borders are shapes, not glyphs.
    gui: bool,
    bars: Vec<Bar>,
    panels: Vec<Panel>,
    rules: Vec<Rule>,
    extras: Vec<(u16, u16)>,
    ch: Chrome,
}

impl Canvas {
    fn new(rows: usize, cols: usize, base: ContentStyle, gui: bool, ch: Chrome) -> Canvas {
        let blank = RenderCell { ch: ' ', style: base, transparent: false };
        Canvas { grid: Grid::new(rows, cols, blank), rows, cols, gui, bars: Vec::new(), panels: Vec::new(), rules: Vec::new(), extras: Vec::new(), ch }
    }

    fn bar(&mut self, x: usize, y: usize, w: usize, bg: Color) {
        if self.gui {
            self.bars.push(Bar { x, y, w, bg });
        }
    }

    fn panel(&mut self, x: usize, y: usize, w: usize, h: usize, bg: Color) {
        if self.gui {
            self.panels.push(Panel { x, y, w, h, bg });
        }
    }

    fn vrule(&mut self, x: usize, y: usize, len: usize, bg: Color) {
        if self.gui {
            self.rules.push(Rule { x, y, len });
        } else {
            for row in y..y + len {
                self.put(x, row, "│", st(self.ch.rule, bg), self.cols);
            }
        }
    }

    fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, style: ContentStyle) {
        for row in y..(y + h).min(self.rows) {
            for col in x..(x + w).min(self.cols) {
                self.grid.cells[row][col] = RenderCell { ch: ' ', style, transparent: false };
            }
        }
    }

    /// Writes `s` at (x, y), stopping at `limit` (exclusive). Returns the column after the text.
    fn put(&mut self, x: usize, y: usize, s: &str, style: ContentStyle, limit: usize) -> usize {
        if y >= self.rows {
            return x;
        }
        let limit = limit.min(self.cols);
        let mut col = x;
        for ch in s.chars() {
            let w = ch.width().unwrap_or(0);
            if w == 0 {
                continue;
            }
            if col + w > limit {
                break;
            }
            self.grid.cells[y][col] = RenderCell { ch, style, transparent: false };
            if w == 2 {
                self.grid.cells[y][col + 1] = RenderCell { ch: WIDE_TAIL, style, transparent: false };
            }
            col += w;
        }
        col
    }

    fn set_bg(&mut self, x: usize, y: usize, bg: Color) {
        if y < self.rows && x < self.cols {
            let c = &mut self.grid.cells[y][x];
            c.style = c.style.on(bg);
        }
    }
}

/// Segments of a bar: text and style, laid out left to right.
type Segs = Vec<(String, ContentStyle)>;

fn segs_width(s: &Segs) -> usize {
    s.iter().map(|(t, _)| width_of(t)).sum()
}

pub fn paint(editor: &Editor, config: &Config, rows: usize, cols: usize, gui: bool) -> Frame {
    let core = &editor.core;
    let theme = config.current_theme();
    let (bg, fg) = (theme.background(), theme.foreground());
    let chrome = Chrome::of(&theme);
    let mut cv = Canvas::new(rows, cols, st(fg, bg), gui, chrome);
    let geo = core.geometry().clone();
    let mut cursor: Option<CursorPlace> = None;

    paint_tabline(&mut cv, editor, cols);

    if let Some(t) = geo.tree {
        paint_tree(&mut cv, editor, &t, bg);
    }
    if let Some(x) = geo.tree_sep {
        cv.vrule(x, 1, rows.saturating_sub(2), bg);
    }
    for s in &geo.seps {
        cv.vrule(s.x, s.y, s.len, bg);
    }

    for pane in &geo.panes {
        let place = paint_pane(&mut cv, editor, config, pane.win, pane.rect, pane.active);
        if pane.active && !core.tree.focused {
            cursor = place;
        }
    }

    paint_echo(&mut cv, editor, geo.echo_y);

    // overlays sit above the active window's status row
    if let Some(p) = geo.panes.iter().find(|p| p.active) {
        let status_y = p.rect.y + p.rect.h.saturating_sub(1);
        if let Some(wk) = core.which_key() {
            paint_which_key(&mut cv, &wk, p.rect.x, p.rect.w, status_y, matches!(core.mode(), Mode::Normal) && core.pending_op().is_some());
        }
        if let Some(c) = core.completions() {
            paint_completions(&mut cv, &c, p.rect.x + 4, status_y);
        }
    }

    if let Some(c) = &cursor {
        let (cx, cy) = (c.col as usize, c.row as usize);
        if let Some(m) = core.menu() {
            let typed = core.cursor().saturating_sub(m.anchor);
            paint_menu(&mut cv, m, cx.saturating_sub(typed), cy, geo.echo_y);
        } else if let Some(lines) = core.popup() {
            paint_hover(&mut cv, lines, cx, cy, geo.echo_y);
        }
    }

    if let Mode::Cmdline(_) = core.mode() {
        let col = 1 + width_of(&core.cmdline.chars().take(core.cmdline_cursor).collect::<String>());
        cursor = Some(CursorPlace {
            col: col.min(cols.saturating_sub(1)) as u16,
            row: geo.echo_y as u16,
            style: core.cursor_style(),
            rgb: mode_info(core).rgb,
        });
    } else if core.tree.focused {
        cursor = None;
    }

    Frame { grid: cv.grid, cursor, bars: cv.bars, panels: cv.panels, rules: cv.rules, extras: cv.extras, rule: chrome.rule }
}

// ----- buffer tabs -----

fn paint_tabline(cv: &mut Canvas, editor: &Editor, cols: usize) {
    let ch = cv.ch;
    let core = &editor.core;
    cv.fill(0, 0, cols, 1, st(ch.text_dim, ch.bar));
    cv.bar(0, 0, cols, ch.bar);
    let brand = " OXIDY ";
    let mut x = cv.put(0, 0, brand, bold(ch.ink, ch.blue), cols);

    let right = if std::env::var("COLORTERM").map(|v| v == "truecolor" || v == "24bit").unwrap_or(false) { " truecolor " } else { "" };
    let right_w = width_of(right);
    let limit = cols.saturating_sub(right_w);

    let bufs = core.buffers();
    let labels: Vec<(String, bool, bool)> = bufs
        .iter()
        .map(|b| (format!(" {} {}", b.index + 1, b.name), b.modified, b.active))
        .collect();
    let width_of_tab = |l: &(String, bool, bool)| width_of(&l.0) + if l.1 { 4 } else { 1 };

    // drop tabs from the left until the active one fits
    let active = labels.iter().position(|l| l.2).unwrap_or(0);
    let mut first = 0;
    let avail = limit.saturating_sub(x);
    loop {
        let used: usize = labels[first..=active].iter().map(width_of_tab).sum::<usize>() + if first > 0 { 2 } else { 0 };
        if used <= avail || first >= active {
            break;
        }
        first += 1;
    }
    if first > 0 {
        x = cv.put(x, 0, " «", st(ch.text_dim, ch.bar), limit);
    }
    for l in &labels[first..] {
        let (style, mod_style) = if l.2 { (st(ch.text_on, ch.bar_on), st(ch.amber, ch.bar_on)) } else { (st(ch.text_dim, ch.bar), st(ch.amber, ch.bar)) };
        if x + width_of_tab(l) > limit {
            if x + 2 <= limit {
                cv.put(x, 0, " »", st(ch.text_dim, ch.bar), limit);
            }
            break;
        }
        x = cv.put(x, 0, &l.0, style, limit);
        if l.1 {
            x = cv.put(x, 0, " ", style, limit);
            x = cv.put(x, 0, "[+]", mod_style, limit);
        }
        x = cv.put(x, 0, " ", style, limit);
    }
    cv.put(cols.saturating_sub(right_w), 0, right, st(ch.text_faint, ch.bar), cols);
}

// ----- file tree -----

fn paint_tree(cv: &mut Canvas, editor: &Editor, rect: &CoreRect, bg: Color) {
    let ch = cv.ch;
    let core = &editor.core;
    let tree = &core.tree;
    let rows = tree.rows();
    let visible = rect.h.saturating_sub(1);
    let current = core.doc().path.as_ref().map(|p| if p.is_absolute() { p.clone() } else { tree.root.join(p) });
    let modified: Vec<std::path::PathBuf> = core
        .buffers()
        .iter()
        .filter(|b| b.modified)
        .filter_map(|b| b.path.clone())
        .map(|p| if p.is_absolute() { p } else { tree.root.join(p) })
        .collect();

    for i in 0..visible {
        let y = rect.y + i;
        let idx = tree.scroll + i;
        let Some(row) = rows.get(idx) else { continue };
        let selected = tree.focused && idx == tree.sel;
        let on = current.as_ref() == Some(&row.path);
        let row_bg = if selected { ch.rule } else if on { ch.bar_on } else { bg };
        cv.fill(rect.x, y, rect.w, 1, st(ch.text_bar, row_bg));
        cv.bar(rect.x, y, rect.w, bg);
        let guide = format!(" {}", "│ ".repeat(row.depth));
        let icon = if row.is_dir { if row.expanded { "▾ " } else { "▸ " } } else { "" };
        let name = if row.is_dir { format!("{}/", row.name) } else { row.name.clone() };
        let limit = rect.x + rect.w;
        let mut x = cv.put(rect.x, y, &guide, st(ch.tree_guide, row_bg), limit);
        x = cv.put(x, y, icon, st(ch.tree_guide, row_bg), limit);
        let name_style = if on || selected { st(ch.text_on, row_bg) } else if row.is_dir { st(ch.tree_dir, row_bg) } else { st(ch.text_bar, row_bg) };
        x = cv.put(x, y, &name, name_style, limit);
        if modified.contains(&row.path) {
            cv.put(x, y, " [+]", st(ch.amber, row_bg), limit);
        }
    }

    // footer: project name left, branch right
    let y = rect.y + rect.h.saturating_sub(1);
    cv.fill(rect.x, y, rect.w, 1, st(ch.text_dim, ch.bar));
    cv.bar(rect.x, y, rect.w, ch.bar);
    let project = tree.root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "/".to_string());
    let left = format!(" {}/", project);
    cv.put(rect.x, y, &left, st(ch.text_dim, ch.bar), rect.x + rect.w);
    if !editor.branch.is_empty() {
        let right = format!("{} ", editor.branch);
        let rw = width_of(&right);
        if rw + width_of(&left) + 1 <= rect.w {
            cv.put(rect.x + rect.w - rw, y, &right, st(ch.text_dim, ch.bar), rect.x + rect.w);
        }
    }
}

// ----- windows -----

/// Draws one window and its status row. Returns where the cursor goes when
/// this is the active window.
fn paint_pane(
    cv: &mut Canvas,
    editor: &Editor,
    config: &Config,
    win: usize,
    rect: CoreRect,
    active: bool,
) -> Option<CursorPlace> {
    let ch = cv.ch;
    let core = &editor.core;
    let theme = config.current_theme();
    let palette = Palette::new(&theme);
    let (bg, fg) = (theme.background(), theme.foreground());
    let (selection_bg, match_bg, current_bg) = (theme.selection(), theme.search_match(), theme.search_current());

    let window = core.window(win);
    let doc = core.window_doc(win);
    let text = &doc.text;
    let gutter = core.gutter_width(win);
    let text_x = rect.x + gutter;
    let text_w = rect.w.saturating_sub(gutter);
    let body_h = rect.h.saturating_sub(1);
    let tab = core.tab_width_of(window.doc);
    let line_count = text.line_count();
    let cursor = core.window_cursor(win);
    let visual = active && matches!(core.mode(), Mode::Visual(_));
    let relative = core.opts.relative_number && active;
    let mut place = None;

    for screen_row in 0..body_h {
        let y = rect.y + screen_row;
        let row = window.top + screen_row;
        if row >= line_count {
            cv.put(rect.x, y, "~", st(ch.tilde, bg), rect.x + rect.w);
            continue;
        }

        let on_cursor_line = row == cursor.line;
        let row_bg = if active && on_cursor_line && !visual { ch.cursor_line } else { bg };
        cv.fill(rect.x, y, rect.w, 1, st(fg, row_bg));

        if gutter > 0 {
            let number = if relative && !on_cursor_line { row.abs_diff(cursor.line) } else { row + 1 };
            let label = if relative && on_cursor_line {
                format!("{:<w$} ", number, w = gutter - 1)
            } else {
                format!("{:>w$} ", number, w = gutter - 1)
            };
            let nr_color = match core.line_severity(core.window(win).doc, row) {
                Some(Severity::Error) => ch.red,
                Some(Severity::Warning) => ch.amber,
                Some(_) => ch.tree_dir,
                None if on_cursor_line => ch.line_nr_on,
                None => ch.line_nr,
            };
            let style = if on_cursor_line { bold(nr_color, row_bg) } else { st(nr_color, row_bg) };
            cv.put(rect.x, y, &label, style, text_x);
        }

        let line = text.line_string(row);
        let char_count = line.chars().count();
        let cells = layout_line(&line, tab);

        let mut colors = vec![fg; char_count];
        if let Some(c) = view_colors(core.window_doc(win), &line, fg, &ch) {
            colors = c;
        } else if let (DocKind::File, Some(path)) = (&doc.kind, &doc.path) {
            colors = editor.syntax.colors(&path.to_string_lossy(), row, &|r| text.line_string(r), &palette);
        }

        let (selection, matches, current) = if active {
            let m = core.search_matches(row);
            let cur = m.iter().position(|&(s, e)| on_cursor_line && cursor.col >= s && cursor.col < e);
            (core.visual_span(row), m, cur)
        } else {
            (None, Vec::new(), None)
        };
        // the placeholder of a snippet that Tab has arrived at
        let placeholders = if active { core.snippet_spans(row) } else { Vec::new() };

        for (i, cell) in cells.iter().enumerate() {
            if i < window.left {
                continue;
            }
            let sc = i - window.left;
            if sc >= text_w {
                break;
            }
            let mut text_color = colors.get(cell.idx).copied().unwrap_or(fg);
            let mut back = row_bg;
            if let Some(m) = matches.iter().position(|&(s, e)| cell.idx >= s && cell.idx < e) {
                if Some(m) == current {
                    back = current_bg;
                    text_color = bg;
                } else {
                    back = match_bg;
                }
            }
            if let Some((s, e)) = selection {
                if cell.idx >= s && cell.idx < e {
                    back = selection_bg;
                }
            }
            if placeholders.iter().any(|&(s, e)| cell.idx >= s && cell.idx < e) {
                back = selection_bg;
            }
            cv.grid.cells[y][text_x + sc] = RenderCell { ch: cell.ch, style: st(text_color, back), transparent: false };
        }

        // a selection that includes the line break shows one extra cell
        if let Some((_, e)) = selection {
            if e > char_count && cells.len() >= window.left && cells.len() - window.left < text_w {
                cv.set_bg(text_x + cells.len() - window.left, y, selection_bg);
            }
        }

        // The other cursors: a block is a cell in the mode color, which both frontends show.
        // A bar or underline in the window is a shape, drawn like the primary one.
        if active {
            let (r, g, b) = mode_info(core).rgb;
            let shaped = cv.gui && core.cursor_style() != CursorStyle::Block;
            for &x in core.window_extras(win) {
                let pos = text.pos_of(x);
                if pos.line != row {
                    continue;
                }
                let sc = text.display_col(row, pos.col, tab).saturating_sub(window.left);
                if sc < text_w {
                    if shaped {
                        cv.extras.push(((text_x + sc) as u16, y as u16));
                    } else {
                        cv.grid.cells[y][text_x + sc].style = st(bg, Color::Rgb { r, g, b });
                    }
                }
            }
        }

        if row == cursor.line {
            let display = text.display_col(cursor.line, cursor.col, tab);
            let sc = display.saturating_sub(window.left);
            if sc < text_w {
                if active {
                    place = Some(CursorPlace {
                        col: (text_x + sc) as u16,
                        row: y as u16,
                        style: core.cursor_style(),
                        rgb: mode_info(core).rgb,
                    });
                } else {
                    cv.set_bg(text_x + sc, y, ch.rule);
                }
            }
        }
    }

    let status = core.pane_status(win);
    paint_status(cv, editor, &status, rect, active);
    place
}

fn paint_status(cv: &mut Canvas, editor: &Editor, status: &PaneStatus, rect: CoreRect, active: bool) {
    let ch = cv.ch;
    let y = rect.y + rect.h.saturating_sub(1);
    let end = rect.x + rect.w;
    cv.fill(rect.x, y, rect.w, 1, st(if active { ch.text_bar } else { ch.text_dim }, ch.bar));
    cv.bar(rect.x, y, rect.w, ch.bar);
    let modified = if status.modified { " [+]" } else { "" };

    if !active {
        let left = format!(" {}{}", status.name, modified);
        let right = format!("{}:{} ", status.line, status.col);
        let rw = width_of(&right);
        let fitted = tail_fit(&left, rect.w.saturating_sub(rw + 1));
        cv.put(rect.x, y, &fitted, st(ch.text_dim, ch.bar), end);
        cv.put(end - rw.min(rect.w), y, &right, st(ch.text_dim, ch.bar), end);
        return;
    }

    let core = &editor.core;
    let info = mode_info(core);
    let mode_color = Color::Rgb { r: info.rgb.0, g: info.rgb.1, b: info.rgb.2 };
    let (label, color) = if core.tree.focused { ("TREE", ch.tree_dir) } else { (info.label, mode_color) };

    let mode_chip = (format!(" {} ", label), bold(ch.ink, color));
    let path_chip = (format!(" {}{} ", status.name, modified), st(ch.text_on, ch.bar_on));
    let branch = (if editor.branch.is_empty() { String::new() } else { format!(" {} ", editor.branch) }, st(ch.text_dim, ch.bar));

    let (errors, warns) = core.diagnostic_counts();
    let activity = (if core.activity().is_empty() { String::new() } else { format!(" {} ", core.activity()) }, st(ch.text_dim, ch.bar));
    let warn_chip = (if errors > 0 { format!("E:{errors} ") } else { String::new() }, st(ch.red, ch.bar));
    let warnings = (if warns > 0 { format!("W:{warns} ") } else { String::new() }, st(ch.amber, ch.bar));
    let lang = (format!(" {} ", status.language), st(ch.text_bar, ch.bar));
    let enc = (
        format!(" {}{} ", status.encoding, if status.eol == "CRLF" { " crlf" } else { "" }),
        st(ch.text_dim, ch.bar),
    );
    let pos = (format!(" {}:{} ", status.line, status.col), st(ch.text_on, ch.bar_on));
    let pct = (format!(" {}% ", status.percent), bold(ch.ink, color));

    // drop pieces, least important first, until the line fits
    let mut left: Segs = vec![mode_chip, path_chip, branch];
    let mut right: Segs = vec![activity, warn_chip, warnings, lang, enc, pos, pct];
    let drop_order_right = [4usize, 3, 0, 1, 2, 6];
    let mut drops = drop_order_right.iter();
    loop {
        let total = segs_width(&left) + segs_width(&right);
        if total <= rect.w {
            break;
        }
        if left[2].0.is_empty() || left.len() < 3 {
            match drops.next() {
                Some(&i) => right[i].0.clear(),
                None => break,
            }
        } else {
            left[2].0.clear();
        }
    }
    let total = segs_width(&left) + segs_width(&right);
    if total > rect.w {
        // the path is what gives way
        let over = total - rect.w;
        let name_room = width_of(&left[1].0).saturating_sub(over + 2);
        let cut = tail_fit(&format!("{}{}", status.name, modified), name_room.max(1));
        left[1].0 = format!(" {} ", cut);
    }

    let mut x = rect.x;
    for (t, s) in &left {
        x = cv.put(x, y, t, *s, end);
    }
    let rw = segs_width(&right);
    let mut rx = end.saturating_sub(rw).max(x);
    for (t, s) in &right {
        rx = cv.put(rx, y, t, *s, end);
    }
}

// ----- echo line -----

/// Colors for a line of a buffer that is a view (compiler output, a diff, a
/// directory). None for ordinary files.
fn view_colors(doc: &oxidy_core::Document, line: &str, fg: Color, ch: &Chrome) -> Option<Vec<Color>> {
    let n = line.chars().count();
    let all = |c: Color| Some(vec![c; n]);
    let label = doc.label.as_deref().unwrap_or("");
    match &doc.kind {
        DocKind::File | DocKind::UndoTree { .. } => None,
        DocKind::Oil { .. } => all(if line.trim_end().ends_with('/') { ch.tree_dir } else { fg }),
        DocKind::Output(OutKind::GitStatus) => {
            let c = match line.get(..2) {
                Some("##") => ch.text_dim,
                Some("??") => rgb(0x9C, 0xCB, 0x8A),
                Some(x) if x.contains('D') => ch.red,
                Some(x) if x.contains('A') => rgb(0x9C, 0xCB, 0x8A),
                Some(_) => ch.amber,
                None => fg,
            };
            all(c)
        }
        DocKind::Output(OutKind::Branches) => all(if line.starts_with('*') { ch.blue } else { fg }),
        DocKind::Output(OutKind::Plain) if label == "*git diff*" => {
            let c = if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") || line.starts_with("index ") {
                ch.text_dim
            } else if line.starts_with("@@") {
                ch.blue
            } else if line.starts_with('+') {
                rgb(0x9C, 0xCB, 0x8A)
            } else if line.starts_with('-') {
                ch.red
            } else {
                fg
            };
            all(c)
        }
        DocKind::Output(_) => {
            let t = line.trim_start();
            let c = if line.starts_with("$ ") || line.starts_with('[') {
                ch.text_dim
            } else if t.starts_with("error") {
                ch.red
            } else if t.starts_with("warning") {
                ch.amber
            } else {
                fg
            };
            let mut colors = vec![c; n];
            // the `path:line:col` part of a location is a link
            if c == fg || t.starts_with("-->") {
                if let Some((path, row, col)) = oxidy_core::parse_location(line) {
                    let start = line.find(path.as_str()).unwrap_or(0);
                    let mut len = path.chars().count() + 1 + row.to_string().len();
                    let rest = &line[line.find(path.as_str()).unwrap_or(0) + path.len()..];
                    if rest.starts_with(&format!(":{row}:{col}")) {
                        len += 1 + col.to_string().len();
                    }
                    let first = line[..start].chars().count();
                    for slot in colors.iter_mut().skip(first).take(len) {
                        *slot = ch.tree_dir;
                    }
                }
            }
            Some(colors)
        }
    }
}

fn paint_echo(cv: &mut Canvas, editor: &Editor, y: usize) {
    let ch = cv.ch;
    let core = &editor.core;
    let cols = cv.cols;
    let theme_bg = cv.grid.cells[y][0].style.background_color.unwrap_or(Color::Reset);
    cv.fill(0, y, cols, 1, st(ch.echo_text, theme_bg));

    let hint = if core.mode() == Mode::Normal && core.pending_op().is_none() && core.which_key().is_some() {
        "ESC close · BS back".to_string()
    } else if cv.gui {
        hint_long(core)
    } else {
        hint_short(core)
    };
    let hint_w = width_of(&hint) + 1;

    let mut left_end = 0;
    if let Mode::Cmdline(kind) = core.mode() {
        let prompt = match kind {
            oxidy_core::CmdlineKind::Ex => ":",
            oxidy_core::CmdlineKind::SearchFwd => "/",
            oxidy_core::CmdlineKind::SearchBack => "?",
        };
        let x = cv.put(0, y, prompt, st(ch.amber, theme_bg), cols);
        left_end = cv.put(x, y, &core.cmdline, st(ch.text_on, theme_bg), cols);
    } else {
        let echo = core.echo();
        let style = match (echo.kind, echo.error) {
            (_, true) => bold(ch.red, theme_bg),
            (EchoKind::Message, false) => st(ch.echo_text, theme_bg),
            (EchoKind::Pending, _) => bold(ch.orange, theme_bg),
            (EchoKind::Mode, _) => {
                let info = mode_info(core);
                bold(Color::Rgb { r: info.rgb.0, g: info.rgb.1, b: info.rgb.2 }, theme_bg)
            }
            (EchoKind::Empty, _) => st(ch.echo_text, theme_bg),
        };
        let room = cols.saturating_sub(if echo.kind == EchoKind::Message { 0 } else { hint_w });
        left_end = cv.put(0, y, &head_fit(&echo.text, room), style, cols);
    }
    if left_end + hint_w < cols {
        cv.put(cols - hint_w, y, &hint, st(ch.text_faint, theme_bg), cols);
    }
}

// ----- overlays -----

fn paint_which_key(cv: &mut Canvas, wk: &oxidy_core::WhichKey, pane_x: usize, pane_w: usize, status_y: usize, pending: bool) {
    let ch = cv.ch;
    let per_row = 3;
    let item_w = 20;
    let inner = per_row * item_w;
    let box_w = inner + 4;
    let rows = (wk.items.len() + per_row - 1) / per_row;
    let box_h = rows + 2;
    if status_y < box_h || pane_w < 24 {
        return;
    }
    let box_w = box_w.min(pane_w);
    let cols_fit = ((box_w.saturating_sub(4)) / item_w).max(1);
    let rows = (wk.items.len() + cols_fit - 1) / cols_fit;
    let box_h = rows + 2;
    let top = status_y.saturating_sub(box_h);
    let left = (pane_x + pane_w).saturating_sub(box_w + 2).max(pane_x);
    let right = (left + box_w).min(cv.cols);
    let panel = st(ch.text_bar, ch.popup_bg);
    cv.fill(left, top, right - left, box_h, panel);

    let line_style = st(ch.text_faint, ch.popup_bg);
    let title_style = if pending { bold(ch.ink, ch.pink) } else { bold(ch.ink, ch.blue) };
    let head = format!(" {} ", wk.title);
    let foot = " ESC close · BS back ";
    let foot_w = width_of(foot);

    if cv.gui {
        // the window frontend draws the rounded border itself
        cv.panel(left, top, right - left, box_h, ch.popup_bg);
        cv.put(left + 2, top, &head, title_style, right);
        cv.put(right.saturating_sub(foot_w + 1).max(left + 2), top + box_h - 1, foot, st(ch.text_dim, ch.popup_bg), right);
    } else {
        // top border: ┌─ title ───┐
        let mut x = cv.put(left, top, "┌─", line_style, right);
        x = cv.put(x, top, &head, title_style, right);
        let fill = right.saturating_sub(x + 1);
        x = cv.put(x, top, &"─".repeat(fill), line_style, right);
        cv.put(x, top, "┐", line_style, right);
    }

    for r in 0..rows {
        let y = top + 1 + r;
        if !cv.gui {
            cv.put(left, y, "│ ", line_style, right);
        }
        let mut x = left + 2;
        for c in 0..cols_fit {
            let Some(item) = wk.items.get(r * cols_fit + c) else { break };
            let kx = cv.put(x, y, &format!("{:<4}", item.key), bold(ch.text_on, ch.popup_bg), right);
            let dstyle = if item.group { st(ch.group, ch.popup_bg) } else { st(ch.text_bar, ch.popup_bg) };
            cv.put(kx, y, &head_fit(&format!("{:<16}", item.desc), 16), dstyle, right);
            x += item_w;
        }
        if !cv.gui {
            cv.put(right - 2, y, " │", line_style, right);
        }
    }

    if !cv.gui {
        let by = top + box_h - 1;
        let bx = cv.put(left, by, "└", line_style, right);
        let fill = (right - bx).saturating_sub(foot_w + 2);
        let bx = cv.put(bx, by, &"─".repeat(fill), line_style, right);
        let bx = cv.put(bx, by, foot, st(ch.text_dim, ch.popup_bg), right);
        cv.put(bx, by, "─┘", line_style, right);
    }
}

fn paint_completions(cv: &mut Canvas, c: &oxidy_core::Completions, left: usize, status_y: usize) {
    let ch = cv.ch;
    const MAX_ROWS: usize = 8;
    let n = c.items.len().min(MAX_ROWS);
    if n == 0 || status_y < n {
        return;
    }
    // show a window of the list that holds the selection
    let sel = c.selected.unwrap_or(0);
    let first = if sel >= n { sel + 1 - n } else { 0 };
    let shown = &c.items[first..first + n];

    let name_w = shown.iter().map(|i| width_of(&i.label)).max().unwrap_or(0).min(34);
    let key_w = shown.iter().map(|i| width_of(&i.keys)).max().unwrap_or(0).min(12);
    let kind_of = |i: &oxidy_core::Cand| if i.kind == CandKind::Command { "" } else { i.kind.label() };
    let kind_w = shown.iter().map(|i| kind_of(i).len()).max().unwrap_or(0);
    let doc_w = shown.iter().map(|i| width_of(&i.doc)).max().unwrap_or(0).min(40);
    let mut total = 1 + name_w + 2 + key_w + if key_w > 0 { 2 } else { 0 } + kind_w + if kind_w > 0 { 2 } else { 0 };
    if doc_w > 0 {
        total += 2 + doc_w;
    }
    total += 1;
    let total = total.min(cv.cols.saturating_sub(left));
    let top = status_y - n;
    cv.panel(left, top, total, n, ch.menu_bg);
    for (i, item) in shown.iter().enumerate() {
        let y = top + i;
        let on = c.selected == Some(first + i);
        let bg = if on { ch.menu_on } else { ch.menu_bg };
        let fgc = if on { ch.text_on } else { ch.text_bar };
        cv.fill(left, y, total, 1, st(fgc, bg));
        let limit = left + total;
        let name_style = match item.kind {
            CandKind::Dir => st(ch.tree_dir, bg),
            _ => st(fgc, bg),
        };
        let mut x = cv.put(left + 1, y, &format!("{:<w$}", head_fit(&item.label, name_w), w = name_w), name_style, limit);
        x += 2;
        if key_w > 0 {
            x = cv.put(x, y, &format!("{:<w$}", item.keys, w = key_w), st(ch.group, bg), limit) + 2;
        }
        if kind_w > 0 {
            x = cv.put(x, y, &format!("{:<w$}", kind_of(item), w = kind_w), st(ch.text_dim, bg), limit) + 2;
        }
        if doc_w > 0 {
            cv.put(x, y, &head_fit(&item.doc, doc_w), st(ch.text_dim, bg), limit);
        }
    }
}

// ----- language server popups -----

fn kind_color(kind: char, ch: &Chrome) -> Color {
    match kind {
        'f' => ch.tree_dir,
        't' => ch.amber,
        'k' => ch.group,
        'c' => ch.orange,
        'v' | 'p' => ch.text_bar,
        _ => ch.text_dim,
    }
}

/// Where a box of `h` rows goes: under the cursor row if it fits above the echo row, else above.
fn popup_top(cursor_y: usize, h: usize, limit_y: usize) -> Option<usize> {
    if cursor_y + 1 + h <= limit_y {
        Some(cursor_y + 1)
    } else if cursor_y >= h + 1 {
        Some(cursor_y - h)
    } else {
        None
    }
}

/// The completion list next to the word being typed.
fn paint_menu(cv: &mut Canvas, m: &oxidy_core::Menu, left: usize, cursor_y: usize, limit_y: usize) {
    let ch = cv.ch;
    let n = m.shown.len().min(oxidy_core::MENU_ROWS);
    if n == 0 {
        return;
    }
    let rows: Vec<&oxidy_core::MenuItem> = m.shown.iter().skip(m.top).take(n).map(|i| &m.items[*i]).collect();
    // at most 60 columns and three fifths of the screen; the detail gives way first
    let cap = 60.min(cv.cols * 3 / 5).max(12);
    let label_w = rows.iter().map(|i| width_of(&i.label)).max().unwrap_or(0).min(cap.saturating_sub(5).min(30));
    let room = cap.saturating_sub(5 + label_w + 2);
    let detail_w = rows.iter().map(|i| width_of(&i.detail)).max().unwrap_or(0).min(room);
    let mut w = 4 + label_w + if detail_w > 0 { 2 + detail_w } else { 0 } + 1;
    w = w.min(cv.cols.saturating_sub(2));
    let left = left.min(cv.cols.saturating_sub(w));
    let Some(top) = popup_top(cursor_y, n, limit_y) else { return };

    cv.panel(left, top, w, n, ch.menu_bg);
    for (k, item) in rows.iter().enumerate() {
        let y = top + k;
        let on = m.sel == Some(m.top + k);
        let bg = if on { ch.menu_on } else { ch.menu_bg };
        let fgc = if on { ch.text_on } else { ch.text_bar };
        cv.fill(left, y, w, 1, st(fgc, bg));
        let limit = left + w;
        cv.put(left + 1, y, &item.kind.to_string(), st(kind_color(item.kind, &ch), bg), limit);
        let x = cv.put(left + 3, y, &head_fit(&item.label, label_w), st(fgc, bg), limit);
        if detail_w > 0 {
            let at = (left + 3 + label_w + 2).max(x + 1);
            cv.put(at, y, &head_fit(&item.detail, detail_w), st(ch.text_dim, bg), limit);
        }
    }
}

/// Words are broken at spaces to fit `width` columns.
fn wrap(line: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in line.split(' ') {
        let w = width_of(word);
        if !cur.is_empty() && width_of(&cur) + 1 + w > width {
            out.push(std::mem::take(&mut cur));
        }
        if w > width {
            // a word longer than the box is cut
            out.push(head_fit(word, width));
            continue;
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    out.push(cur);
    out
}

/// The text of a hover answer in a box next to the cursor.
fn paint_hover(cv: &mut Canvas, lines: &[String], cursor_x: usize, cursor_y: usize, limit_y: usize) {
    let ch = cv.ch;
    let max_w = 72.min(cv.cols.saturating_sub(4));
    let mut rows: Vec<String> = Vec::new();
    for l in lines {
        if l.trim().is_empty() {
            rows.push(String::new());
        } else {
            rows.extend(wrap(l, max_w));
        }
    }
    const MAX_ROWS: usize = 16;
    if rows.len() > MAX_ROWS {
        rows.truncate(MAX_ROWS);
        rows[MAX_ROWS - 1] = "...".to_string();
    }
    let w = rows.iter().map(|r| width_of(r)).max().unwrap_or(0) + 2;
    let left = cursor_x.min(cv.cols.saturating_sub(w));
    let Some(top) = popup_top(cursor_y, rows.len(), limit_y) else { return };
    cv.panel(left, top, w, rows.len(), ch.popup_bg);
    for (k, r) in rows.iter().enumerate() {
        cv.fill(left, top + k, w, 1, st(ch.text_bar, ch.popup_bg));
        cv.put(left + 1, top + k, r, st(ch.text_bar, ch.popup_bg), left + w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn painted(text: &str, keys: &str) -> (Editor, Frame) {
        let (tx, _rx) = channel();
        let mut ed = Editor::new(tx);
        ed.core = oxidy_core::Editor::from_text(text);
        ed.core.set_area(20, 80);
        ed.core.feed_keys(keys);
        let frame = paint(&ed, &Config::default(), 20, 80, false);
        (ed, frame)
    }

    /// Cells in the text rows that carry the mode color as their background, as (row, col, char).
    /// The tab line on top and the status and echo lines at the bottom use that color too.
    fn cursor_cells(ed: &Editor, frame: &Frame) -> Vec<(usize, usize, char)> {
        let (r, g, b) = mode_info(&ed.core).rgb;
        let want = Color::Rgb { r, g, b };
        let mut out = Vec::new();
        for (y, row) in frame.grid.cells.iter().enumerate().take(17).skip(1) {
            for (x, c) in row.iter().enumerate() {
                if c.style.background_color == Some(want) {
                    out.push((y, x, c.ch));
                }
            }
        }
        out
    }

    #[test]
    fn extra_cursors_are_drawn_as_cells() {
        let (ed, frame) = painted("foo bar foo\nfoo\n", "<C-n><C-n>");
        assert_eq!(ed.core.cursor_count(), 3);
        let cells = cursor_cells(&ed, &frame);
        // two extras on an f each; the primary one is the frontend's own cursor
        assert_eq!(cells.iter().filter(|c| c.2 == 'f').count(), 2, "{cells:?}");
    }

    #[test]
    fn one_cursor_draws_no_extra_cells() {
        let (ed, frame) = painted("foo bar foo\n", "");
        assert!(cursor_cells(&ed, &frame).is_empty());
    }

    #[test]
    fn an_extra_cursor_at_the_end_of_a_line_is_drawn_on_the_empty_cell() {
        let (ed, frame) = painted("a\nb\n", "<C-Down>A");
        let cells = cursor_cells(&ed, &frame);
        assert_eq!(cells.len(), 1, "{cells:?}");
        assert_eq!(cells[0].2, ' ');
    }

    #[test]
    fn the_window_draws_bar_cursors_itself() {
        let (tx, _rx) = channel();
        let mut ed = Editor::new(tx);
        ed.core = oxidy_core::Editor::from_text("a\nb\nc\n");
        ed.core.set_area(20, 80);
        ed.core.feed_keys("<C-Down><C-Down>A");
        let window = paint(&ed, &Config::default(), 20, 80, true);
        assert_eq!(window.extras.len(), 2);
        assert!(cursor_cells(&ed, &window).is_empty(), "no cells for a bar cursor");
        // the terminal has no shapes: it gets cells
        let terminal = paint(&ed, &Config::default(), 20, 80, false);
        assert!(terminal.extras.is_empty());
        assert_eq!(cursor_cells(&ed, &terminal).len(), 2);
    }

    fn themed(bg: &str, fg: &str) -> Config {
        let mut c = Config::default();
        let t = crate::plugins::theme::Theme { Background: Some(bg.into()), Foreground: Some(fg.into()), ..Default::default() };
        c.themes.insert("t".into(), t);
        c.theme = Some("t".into());
        c
    }

    fn editor() -> Editor {
        let (tx, _rx) = channel();
        let mut ed = Editor::new(tx);
        ed.core = oxidy_core::Editor::from_text("fn main() {}\n");
        ed.core.set_area(20, 80);
        ed
    }

    #[test]
    fn bars_and_dividers_follow_the_theme() {
        let ed = editor();
        let default = paint(&ed, &Config::default(), 20, 80, false);
        let light_config = themed("#fafafa", "#202530");
        let light = paint(&ed, &light_config, 20, 80, false);
        let want = Chrome::of(&light_config.current_theme());
        assert_eq!(light.grid.cells[0][79].style.background_color, Some(want.bar), "the tab line");
        assert_ne!(light.grid.cells[0][79].style.background_color, default.grid.cells[0][79].style.background_color);
        assert_eq!(light.rule, want.rule);
        assert_ne!(light.rule, default.rule);
    }

    #[test]
    fn the_default_theme_paints_the_bars_of_the_boards() {
        let ed = editor();
        let frame = paint(&ed, &Config::default(), 20, 80, false);
        assert_eq!(frame.grid.cells[0][79].style.background_color, Some(Color::Rgb { r: 0x0F, g: 0x13, b: 0x18 }));
        assert_eq!(frame.rule, Color::Rgb { r: 0x2C, g: 0x36, b: 0x44 });
    }

    #[test]
    fn a_broken_theme_color_does_not_stop_the_frame() {
        let ed = editor();
        for bad in ["#fff", "red", "", "#é", "#zzzzzz"] {
            let _ = paint(&ed, &themed(bad, bad), 20, 80, false);
            let _ = paint(&ed, &themed(bad, bad), 20, 80, true);
        }
    }
}

use std::any::Any;

use crossterm::style::{Color, StyledContent, Stylize};

use crate::{render::{RenderCell, Grid}, ui::ui_element::UiElement};
use crate::core::types::Cursor;

pub struct StatusBar {
    pub name: String,
    pub file: String,
    pub modified: bool,
    pub mode_label: String,
    pub mode_color: Color,
    /// Keys typed so far for a command, or the macro being recorded.
    pub hint: String,
    pub pos: Cursor,
    pub bg: Color,
    pub fg: Color,
    pub left_symbol: String,
    pub right_symbol: String
}

impl UiElement for StatusBar {
    fn as_any(&self) -> &dyn Any { self }
    fn as_any_mut(&mut self) -> &mut dyn Any { self }

    fn render(&self, frame: &mut Grid<RenderCell>) {
        let dark = Color::Rgb { r: 11, g: 14, b: 18 };

        let mut left = vec![];
        left.extend(self.chip(&self.name, self.bg, self.fg));
        left.push(self.spacer(1));
        left.extend(self.chip(&self.mode_label, self.mode_color, dark));
        left.push(self.spacer(1));
        let file = if self.modified { format!("{} [+]", self.file) } else { self.file.clone() };
        left.extend(self.chip(&file, self.bg, self.fg));

        let mut right = vec![];
        if !self.hint.is_empty() {
            right.extend(self.chip(&self.hint, self.bg, self.fg));
            right.push(self.spacer(1));
        }
        right.extend(self.chip(&format!("{}:{}", self.pos.row + 1, self.pos.col + 1), self.bg, self.fg));

        let width = |items: &[StyledContent<String>]| -> usize {
            items.iter().map(|i| i.content().chars().count()).sum()
        };

        let mut render_line = frame.cells[0].clone();
        let total = render_line.len();
        let gap = total.saturating_sub(width(&left) + width(&right) + 2);

        let mut items = vec![];
        items.extend(left);
        items.push(self.spacer(gap));
        items.extend(right);

        let mut col = 1;
        for item in items {
            for char in item.content().chars() {
                if col >= render_line.len() { break; }

                render_line[col] = RenderCell { ch: char, style: item.style().clone(), transparent: false };

                col += 1;
            }
        }

        frame.cells[0] = render_line;
    }
}

impl StatusBar {
    pub fn new() -> Self {
        Self {
            name: "Oxidy".to_string(),
            file: "".to_string(),
            modified: false,
            mode_label: "NORMAL".to_string(),
            mode_color: Color::Rgb { r: 0x6A, g: 0x9F, b: 0xE8 },
            hint: String::new(),
            pos: Cursor { col: 0, row: 0 },
            bg: Color::Rgb { r: 68, g: 68, b: 72 },
            fg: Color::Rgb { r: 201, g: 199, b: 205 },
            left_symbol: "".to_string(),
            right_symbol: "".to_string()
        }
    }

    fn chip(&self, title: &str, bg: Color, fg: Color) -> Vec<StyledContent<String>> {
        let reset_color = Color::Rgb { r: 22, g: 22, b: 23 };

        vec![
            self.left_symbol.clone().on(reset_color.clone()).with(bg.clone()),
            format!(" {} ", title).on(bg.clone()).with(fg.clone()),
            self.right_symbol.clone().on(reset_color.clone()).with(bg.clone()),
        ]
    }

    fn spacer(&self, amount: usize) -> StyledContent<String> {
        let reset_color = Color::Rgb { r: 22, g: 22, b: 23 };
        format!("{}", " ".repeat(amount)).on(reset_color.clone())
    }
}

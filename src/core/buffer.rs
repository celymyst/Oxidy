use crate::core::types::ScrollOffset;

/// A copy of the open document's lines, handed to the LSP client and plugins.
/// The live text lives in `oxidy_core::Editor`.
#[derive(Debug, Clone)]
pub struct Buffer {
    pub lines: Vec<String>,
    pub path: String,
    pub version: u32,
}

impl Buffer {
    pub fn new(lines: Vec<String>, path: String) -> Self {
        Self {
            lines,
            path,
            version: 1
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn line_at_scroll(&self, scroll: &ScrollOffset, row: usize) -> Option<&str> {
        let absolute = row + scroll.vertical;
        self.lines.get(absolute).map(|s| s.as_str())
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn line(&self, row: usize) -> Option<&str> {
        self.lines.get(row).map(|s| s.as_str())
    }
}

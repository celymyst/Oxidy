use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Options {
    /// Line numbers in the gutter. Unset leaves the editor's own default.
    pub number: Option<bool>,
    /// Distance from the cursor line instead of the line number. Unset leaves the default.
    pub relative_numbers: Option<bool>,
    pub natural_scroll: Option<bool>,
    /// Yank, delete and paste through the system clipboard when no register is named.
    pub clipboard: Option<bool>,
    pub tab_size: Option<usize>
}

impl Options {
    pub fn merge(&self, base: &Options) -> Options {
        Options {
            number: self.number.or(base.number),
            relative_numbers: self.relative_numbers.or(base.relative_numbers),
            natural_scroll: self.natural_scroll.or(base.natural_scroll),
            clipboard: self.clipboard.or(base.clipboard),
            tab_size: self.tab_size.or(base.tab_size),
        }
    }
}

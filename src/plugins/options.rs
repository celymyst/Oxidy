use serde::{Deserialize, Serialize};

/// What `oxidy.opt` in the config file can set. An option left out keeps the editor's own default.
#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq)]
pub struct Options {
    /// Line numbers in the gutter.
    pub number: Option<bool>,
    /// Distance from the cursor line instead of the line number.
    pub relative_numbers: Option<bool>,
    pub natural_scroll: Option<bool>,
    /// Yank, delete and paste through the system clipboard when no register is named.
    pub clipboard: Option<bool>,
    /// Columns per tab and per indent step.
    pub tab_size: Option<usize>,
    /// Insert spaces for Tab.
    pub expand_tab: Option<bool>,
    /// A new line starts with the indent of the one above.
    pub autoindent: Option<bool>,
    /// Indent after an opening bracket.
    pub smart_indent: Option<bool>,
    /// Searches ignore case, unless `smart_case` sees a capital.
    pub ignore_case: Option<bool>,
    pub smart_case: Option<bool>,
    /// Searches continue from the other end of the file.
    pub wrap_scan: Option<bool>,
    /// Lines kept visible above and below the cursor.
    pub scroll_off: Option<usize>,
}

impl Options {
    pub fn merge(&self, base: &Options) -> Options {
        Options {
            number: self.number.or(base.number),
            relative_numbers: self.relative_numbers.or(base.relative_numbers),
            natural_scroll: self.natural_scroll.or(base.natural_scroll),
            clipboard: self.clipboard.or(base.clipboard),
            tab_size: self.tab_size.or(base.tab_size),
            expand_tab: self.expand_tab.or(base.expand_tab),
            autoindent: self.autoindent.or(base.autoindent),
            smart_indent: self.smart_indent.or(base.smart_indent),
            ignore_case: self.ignore_case.or(base.ignore_case),
            smart_case: self.smart_case.or(base.smart_case),
            wrap_scan: self.wrap_scan.or(base.wrap_scan),
            scroll_off: self.scroll_off.or(base.scroll_off),
        }
    }

    /// Hands the options that the editor itself owns to it. Each one is set only when it differs
    /// from what `applied` remembers, so a `:set` stays until the config changes that option.
    /// An option taken out of the config goes back to the editor's default. True when something
    /// was set.
    pub fn apply(&self, applied: &mut Options, core: &mut oxidy_core::Options) -> bool {
        let d = oxidy_core::Options::default();
        let mut any = false;
        macro_rules! sync {
            ($field:ident, |$v:ident| $set:expr) => {
                if self.$field != applied.$field {
                    applied.$field = self.$field;
                    let $v = self.$field;
                    $set;
                    any = true;
                }
            };
        }
        sync!(tab_size, |v| {
            if let Some(n) = v {
                core.tab_width = n.max(1);
                core.shift_width = n.max(1);
            }
        });
        sync!(number, |v| core.number = v.unwrap_or(d.number));
        sync!(relative_numbers, |v| core.relative_number = v.unwrap_or(d.relative_number));
        sync!(clipboard, |v| core.clipboard = v.unwrap_or(d.clipboard));
        sync!(expand_tab, |v| core.expand_tab = v.unwrap_or(d.expand_tab));
        sync!(autoindent, |v| core.autoindent = v.unwrap_or(d.autoindent));
        sync!(smart_indent, |v| core.smart_indent = v.unwrap_or(d.smart_indent));
        sync!(ignore_case, |v| core.ignorecase = v.unwrap_or(d.ignorecase));
        sync!(smart_case, |v| core.smartcase = v.unwrap_or(d.smartcase));
        sync!(wrap_scan, |v| core.wrapscan = v.unwrap_or(d.wrapscan));
        sync!(scroll_off, |v| core.scrolloff = v.unwrap_or(d.scrolloff));
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core() -> oxidy_core::Options {
        oxidy_core::Options::default()
    }

    #[test]
    fn options_are_handed_to_the_editor() {
        let o = Options { scroll_off: Some(9), ignore_case: Some(false), expand_tab: Some(false), tab_size: Some(3), ..Default::default() };
        let (mut applied, mut c) = (Options::default(), core());
        assert!(o.apply(&mut applied, &mut c));
        assert_eq!((c.scrolloff, c.ignorecase, c.expand_tab, c.tab_width, c.shift_width), (9, false, false, 3, 3));
    }

    #[test]
    fn a_set_command_stays_until_the_config_changes_that_option() {
        let o = Options { scroll_off: Some(9), wrap_scan: Some(false), ..Default::default() };
        let (mut applied, mut c) = (Options::default(), core());
        o.apply(&mut applied, &mut c);
        c.scrolloff = 2; // `:set so=2`
        assert!(!o.apply(&mut applied, &mut c), "nothing changed in the config");
        assert_eq!(c.scrolloff, 2);
        let changed = Options { wrap_scan: Some(true), ..o.clone() };
        assert!(changed.apply(&mut applied, &mut c));
        assert!(c.wrapscan);
        assert_eq!(c.scrolloff, 2, "the option that did not change keeps the :set value");
    }

    #[test]
    fn an_option_taken_out_of_the_config_goes_back_to_the_default() {
        let (mut applied, mut c) = (Options::default(), core());
        Options { autoindent: Some(false), smart_case: Some(false), ..Default::default() }.apply(&mut applied, &mut c);
        assert!(!c.autoindent && !c.smartcase);
        Options::default().apply(&mut applied, &mut c);
        let d = core();
        assert_eq!((c.autoindent, c.smartcase), (d.autoindent, d.smartcase));
    }

    #[test]
    fn a_tab_size_of_zero_is_one() {
        let (mut applied, mut c) = (Options::default(), core());
        Options { tab_size: Some(0), ..Default::default() }.apply(&mut applied, &mut c);
        assert_eq!((c.tab_width, c.shift_width), (1, 1));
    }

    #[test]
    fn merge_prefers_the_user() {
        let user = Options { scroll_off: Some(1), ..Default::default() };
        let base = Options { scroll_off: Some(8), smart_indent: Some(false), ..Default::default() };
        let m = user.merge(&base);
        assert_eq!((m.scroll_off, m.smart_indent), (Some(1), Some(false)));
    }
}

use std::collections::HashMap;

use oxidy_core::{Bindings, LangOpts};
use serde::{Deserialize, Serialize};

use crate::plugins::lsp::LspConfig;
use crate::plugins::options::Options;
use crate::plugins::theme::Theme;

/// What the editor runs with after the config script has been evaluated.
#[derive(Clone, Debug)]
pub struct Config {
    pub opt: Options,
    /// The name of the colorscheme in use: `dark`, `light`, or a theme from `themes`.
    pub theme: Option<String>,
    pub themes: HashMap<String, Theme>,
    pub lsps: HashMap<String, LspConfig>,
    /// Settings that apply to the files of one language.
    pub langs: LangOpts,
    /// Key maps and leader entries.
    pub bindings: Bindings,
}

/// The `oxidy` object that scripts in the older style fill in. It is handed to the script
/// before it runs and read back afterwards.
#[derive(Clone, Default, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Legacy {
    pub opt: Options,
    pub theme: Option<String>,
    pub themes: HashMap<String, Theme>,
    pub lsps: HashMap<String, LspConfig>,
}

impl Config {
    /// This config on top of `base`: what the script says wins, the rest is the base.
    pub fn merge(&self, base: &Config) -> Self {
        Self {
            opt: self.opt.merge(&base.opt),
            theme: self.theme.clone().or_else(|| base.theme.clone()),
            themes: self.themes.clone(),
            lsps: self.lsps.clone(),
            langs: self.langs.clone(),
            bindings: self.bindings.clone(),
        }
    }

    /// The colors to draw with. `dark` and `light` are built in; a name that matches nothing
    /// gives the dark theme.
    pub fn current_theme(&self) -> Theme {
        let name = self.theme.as_deref().unwrap_or("");
        match self.themes.get(name) {
            Some(t) => t.clone(),
            None => Theme::named(name).unwrap_or_default(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            opt: Options { natural_scroll: Some(false), tab_size: Some(2), ..Default::default() },
            theme: Some("dark".to_string()),
            themes: HashMap::new(),
            lsps: HashMap::new(),
            langs: LangOpts::default(),
            bindings: Bindings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_themes_are_found_by_name() {
        let mut c = Config::default();
        assert_eq!(c.current_theme().Background, Theme::default().Background);
        c.theme = Some("light".into());
        assert_eq!(c.current_theme().Background.as_deref(), Some("#fafafa"));
        c.theme = Some("nothing".into());
        assert_eq!(c.current_theme().Background, Theme::default().Background);
    }

    #[test]
    fn a_theme_from_the_script_beats_a_built_in_of_the_same_name() {
        let mut c = Config::default();
        c.themes.insert("light".into(), Theme { Background: Some("#ffffff".into()), ..Default::default() });
        c.theme = Some("light".into());
        assert_eq!(c.current_theme().Background.as_deref(), Some("#ffffff"));
    }
}

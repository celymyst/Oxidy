use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crossterm::style::Color;

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Theme {
    pub Background: Option<String>,
    pub Foreground: Option<String>,
    
    pub Comment: Option<String>,

    pub Namespace: Option<String>,
    pub Type: Option<String>,
    pub Class: Option<String>,
    pub Struct: Option<String>,
    pub Enum: Option<String>,
    pub Interface: Option<String>,
    pub TypeParameter: Option<String>,

    pub Variable: Option<String>,
    pub Parameter: Option<String>,
    pub Property: Option<String>,
    pub EnumMember: Option<String>,

    pub Function: Option<String>,
    pub Method: Option<String>,
    pub Macro: Option<String>,
    pub Event: Option<String>,

    pub Keyword: Option<String>,
    pub Modifier: Option<String>,
    pub Operator: Option<String>,

    pub String: Option<String>,
    pub Number: Option<String>,
    pub Regexp: Option<String>,

    pub Selection: Option<String>,
    pub SearchMatch: Option<String>,
    pub SearchCurrent: Option<String>,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            Background:      Some("#0b0e12".to_string()),
            Foreground:      Some("#d2d9e3".to_string()),
            Comment:         Some("#7a8798".to_string()),

            Namespace:       Some("#a9b3c0".to_string()),
            Type:            Some("#5fc8d8".to_string()),
            Class:           Some("#5fc8d8".to_string()),
            Struct:          Some("#5fc8d8".to_string()),
            Enum:            Some("#5fc8d8".to_string()),
            Interface:       Some("#5fc8d8".to_string()),
            TypeParameter:   Some("#5fc8d8".to_string()),

            Variable:        Some("#d2d9e3".to_string()),
            Parameter:       Some("#d2d9e3".to_string()),
            Property:        Some("#d2d9e3".to_string()),
            EnumMember:      Some("#d2d9e3".to_string()),

            Function:        Some("#8ab0f2".to_string()),
            Method:          Some("#8ab0f2".to_string()),
            Macro:           Some("#62c2a8".to_string()),
            Event:           Some("#62c2a8".to_string()),

            Keyword:         Some("#a48cf0".to_string()),
            Modifier:        Some("#a48cf0".to_string()),
            Operator:        Some("#8592a3".to_string()),

            String:          Some("#9ccb8a".to_string()),
            Number:          Some("#e6a26a".to_string()),
            Regexp:          Some("#e6a26a".to_string()),

            Selection:       Some("#2e2850".to_string()),
            SearchMatch:     Some("#2b2416".to_string()),
            SearchCurrent:   Some("#e3b062".to_string()),
        }
    }
}

/// `#rrggbb` or `rrggbb`. Anything else is not a color: a short string, a name, characters
/// that are not hex digits.
fn parse_hex(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.trim().trim_start_matches('#');
    // eight digits is accepted for a color with alpha written after it; the alpha is ignored
    if (h.len() != 6 && h.len() != 8) || !h.is_ascii() {
        return None;
    }
    Some((u8::from_str_radix(&h[0..2], 16).ok()?, u8::from_str_radix(&h[2..4], 16).ok()?, u8::from_str_radix(&h[4..6], 16).ok()?))
}

impl Theme {
    pub fn to_map(&self) -> HashMap<String, Color> {
        let mut map = HashMap::new();

        macro_rules! add {
            ($field:ident) => {
                {
                    let key = {
                        let s = stringify!($field);
                        let mut chars = s.chars();
                        match chars.next() {
                            Some(first) => first.to_ascii_lowercase().to_string() + chars.as_str(),
                            None => String::new(),
                        }
                    };
                    
                    if let Some((r, g, b)) = self.$field.as_deref().and_then(parse_hex) {
                        map.insert(key, Color::Rgb { r, g, b });
                    }
                }
            };
        }

        add!(Background);
        add!(Foreground);
        add!(Comment);

        add!(Namespace);
        add!(Type);
        add!(Class);
        add!(Struct);
        add!(Enum);
        add!(Interface);
        add!(TypeParameter);

        add!(Variable);
        add!(Parameter);
        add!(Property);
        add!(EnumMember);

        add!(Function);
        add!(Method);
        add!(Macro);
        add!(Event);

        add!(Keyword);
        add!(Modifier);
        add!(Operator);

        add!(String);
        add!(Number);
        add!(Regexp);

        map
    }

    pub fn merge(&self, base: &Theme) -> Theme {
        Theme {
            Background: self.Background.clone().or(base.Background.clone()),
            Foreground: self.Foreground.clone().or(base.Foreground.clone()),
            Comment:    self.Comment.clone().or(base.Comment.clone()),

            Namespace: self.Namespace.clone().or(base.Namespace.clone()),
            Type: self.Type.clone().or(base.Type.clone()),
            Class: self.Class.clone().or(base.Class.clone()),
            Struct: self.Struct.clone().or(base.Struct.clone()),
            Enum: self.Enum.clone().or(base.Enum.clone()),
            Interface: self.Interface.clone().or(base.Interface.clone()),
            TypeParameter: self.TypeParameter.clone().or(base.TypeParameter.clone()),

            Variable: self.Variable.clone().or(base.Variable.clone()),
            Parameter: self.Parameter.clone().or(base.Parameter.clone()),
            Property: self.Property.clone().or(base.Property.clone()),
            EnumMember: self.EnumMember.clone().or(base.EnumMember.clone()),

            Function: self.Function.clone().or(base.Function.clone()),
            Method: self.Method.clone().or(base.Method.clone()),
            Macro: self.Macro.clone().or(base.Macro.clone()),
            Event: self.Event.clone().or(base.Event.clone()),

            Keyword: self.Keyword.clone().or(base.Keyword.clone()),
            Modifier: self.Modifier.clone().or(base.Modifier.clone()),
            Operator: self.Operator.clone().or(base.Operator.clone()),

            String: self.String.clone().or(base.String.clone()),
            Number: self.Number.clone().or(base.Number.clone()),
            Regexp: self.Regexp.clone().or(base.Regexp.clone()),

            Selection: self.Selection.clone().or(base.Selection.clone()),
            SearchMatch: self.SearchMatch.clone().or(base.SearchMatch.clone()),
            SearchCurrent: self.SearchCurrent.clone().or(base.SearchCurrent.clone()),
        }
    }

    pub fn background(&self) -> Color {
        Self::color_of(&self.Background, (0x0b, 0x0e, 0x12))
    }

    pub fn foreground(&self) -> Color {
        Self::color_of(&self.Foreground, (0xd2, 0xd9, 0xe3))
    }

    fn color_of(hex: &Option<String>, fallback: (u8, u8, u8)) -> Color {
        let (r, g, b) = hex.as_deref().and_then(parse_hex).unwrap_or(fallback);
        Color::Rgb { r, g, b }
    }

    /// Color of keywords, which the chrome also uses for groups.
    pub fn keyword(&self) -> Color {
        Self::color_of(&self.Keyword, (0xa4, 0x8c, 0xf0))
    }

    /// Color of functions, which the chrome also uses for directories.
    pub fn function(&self) -> Color {
        Self::color_of(&self.Function, (0x8a, 0xb0, 0xf2))
    }

    /// Color of numbers, which the chrome also uses as its second accent.
    pub fn number(&self) -> Color {
        Self::color_of(&self.Number, (0xe6, 0xa2, 0x6a))
    }

    /// Background of the visual selection.
    pub fn selection(&self) -> Color {
        Self::color_of(&self.Selection, (0x2e, 0x28, 0x50))
    }

    /// Background of search matches other than the one under the cursor.
    pub fn search_match(&self) -> Color {
        Self::color_of(&self.SearchMatch, (0x2b, 0x24, 0x16))
    }

    /// Background of the search match the cursor is on.
    pub fn search_current(&self) -> Color {
        Self::color_of(&self.SearchCurrent, (0xe3, 0xb0, 0x62))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_that_are_not_colors_fall_back_instead_of_panicking() {
        for bad in ["", "#", "#fff", "red", "#12345", "#1234567", "#gggggg", "#é1234", "ééé", "#a1b2c3d4", "  "] {
            let t = Theme { Background: Some(bad.into()), Foreground: Some(bad.into()), Selection: Some(bad.into()), ..Theme::default() };
            let _ = t.background();
            let _ = t.foreground();
            let _ = t.selection();
            let _ = t.to_map();
        }
    }

    #[test]
    fn a_theme_without_a_background_still_has_one() {
        let t = Theme { Background: None, Foreground: None, ..Theme::default() };
        assert_eq!(t.background(), Color::Rgb { r: 0x0b, g: 0x0e, b: 0x12 });
        assert_eq!(t.foreground(), Color::Rgb { r: 0xd2, g: 0xd9, b: 0xe3 });
        assert!(!t.to_map().contains_key("background"));
    }

    #[test]
    fn hex_with_and_without_the_hash_and_in_either_case() {
        assert_eq!(parse_hex("#A1b2C3"), Some((0xa1, 0xb2, 0xc3)));
        assert_eq!(parse_hex("a1b2c3"), Some((0xa1, 0xb2, 0xc3)));
        assert_eq!(parse_hex(" #a1b2c3 "), Some((0xa1, 0xb2, 0xc3)));
    }
}

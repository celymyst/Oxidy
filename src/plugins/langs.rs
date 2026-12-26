//! Language names the config understands, and the files each one stands for. A pattern is a
//! lowercase file extension (`rs`) or a lowercase file name (`makefile`).

pub struct Lang {
    pub name: &'static str,
    pub patterns: &'static [&'static str],
}

pub static LANGS: &[Lang] = &[
    Lang { name: "rust", patterns: &["rs"] },
    Lang { name: "python", patterns: &["py", "pyi"] },
    Lang { name: "typescript", patterns: &["ts", "tsx", "mts", "cts"] },
    Lang { name: "javascript", patterns: &["js", "jsx", "mjs", "cjs"] },
    Lang { name: "go", patterns: &["go"] },
    Lang { name: "c", patterns: &["c", "h"] },
    Lang { name: "cpp", patterns: &["cpp", "cc", "cxx", "hpp", "hh"] },
    Lang { name: "swift", patterns: &["swift"] },
    Lang { name: "java", patterns: &["java"] },
    Lang { name: "kotlin", patterns: &["kt", "kts"] },
    Lang { name: "zig", patterns: &["zig"] },
    Lang { name: "lua", patterns: &["lua"] },
    Lang { name: "ruby", patterns: &["rb"] },
    Lang { name: "php", patterns: &["php"] },
    Lang { name: "sh", patterns: &["sh", "bash", "zsh"] },
    Lang { name: "make", patterns: &["makefile", "gnumakefile", "mk"] },
    Lang { name: "json", patterns: &["json", "jsonc"] },
    Lang { name: "toml", patterns: &["toml"] },
    Lang { name: "yaml", patterns: &["yaml", "yml"] },
    Lang { name: "markdown", patterns: &["md", "markdown"] },
    Lang { name: "html", patterns: &["html", "htm"] },
    Lang { name: "css", patterns: &["css"] },
    Lang { name: "sql", patterns: &["sql"] },
    Lang { name: "xml", patterns: &["xml"] },
];

/// What a language name stands for. A name that is not in the table is taken as a file
/// extension, so `lang "nim"` works for files ending in `.nim`. The flag says whether the name
/// was recognized, either as a language or as an extension that one of them uses.
pub fn resolve(name: &str) -> (Vec<String>, bool) {
    let n = name.trim().trim_start_matches('.').to_lowercase();
    if let Some(l) = LANGS.iter().find(|l| l.name == n) {
        return (l.patterns.iter().map(|p| p.to_string()).collect(), true);
    }
    let known = LANGS.iter().any(|l| l.patterns.contains(&n.as_str()));
    (vec![n], known)
}

/// The language whose name is closest to `name`, for "did you mean".
pub fn closest(name: &str) -> Option<&'static str> {
    crate::plugins::dsl::nearest(name, LANGS.iter().map(|l| l.name))
}

pub fn names() -> String {
    LANGS.iter().map(|l| l.name).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_name_stands_for_its_files() {
        assert_eq!(resolve("rust"), (vec!["rs".to_string()], true));
        let (make, known) = resolve("Make");
        assert!(known && make.contains(&"makefile".to_string()));
    }

    #[test]
    fn an_extension_a_language_uses_is_accepted_as_it_is() {
        assert_eq!(resolve("tsx"), (vec!["tsx".to_string()], true));
        assert_eq!(resolve(".rs"), (vec!["rs".to_string()], true));
    }

    #[test]
    fn an_unknown_name_is_an_extension_and_is_flagged() {
        assert_eq!(resolve("nim"), (vec!["nim".to_string()], false));
    }

    #[test]
    fn a_typo_finds_the_language() {
        assert_eq!(closest("ruts"), Some("rust"));
        assert_eq!(closest("pyhton"), Some("python"));
        assert_eq!(closest("zzzzzz"), None);
    }
}

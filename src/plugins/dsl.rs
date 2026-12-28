//! The statements a config file can use on top of plain Rhai:
//!
//! ```text
//! set tab_size = 4;
//! lang "make" { set expand_tab = false; }
//! theme "dusk" from "dark" { set bg = "#201008"; }
//! lsp "zig" "zls";
//! map i "jk" => "<Esc>";
//! map oil "x" => ":set nonumber";
//! group "g" "git";
//! leader "g d" "git diff" => ":gdiff";
//! command "shout" "Make the line loud" => |ed, args| { ed.set_line(ed.row(), ed.line(ed.row()).to_upper()); };
//! hook save => |ed, path| { ed.message("saved " + path); };
//! ```
//!
//! Each statement checks its names and values when it runs, so a mistake is reported with the
//! line it is on. The statements only collect: `Collected` is turned into a `Config` after the
//! script has run to the end.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use oxidy_core::{Bindings, LangOpts, LocalOpts, MapMode, VIEW_KINDS};
use rhai::{Dynamic, Engine, EvalAltResult, EvalContext, Expression, FnPtr, Position};

use crate::plugins::langs;
use crate::plugins::lsp::LspConfig;
use crate::plugins::options::Options;
use crate::plugins::script::{self, HookKind, ScriptCommand, ScriptHook};
use crate::plugins::theme::{self, Theme};

type Res<T> = Result<T, Box<EvalAltResult>>;

fn fail<T>(msg: String, pos: Position) -> Res<T> {
    Err(Box::new(EvalAltResult::ErrorRuntime(Dynamic::from(msg), pos)))
}

fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur.push((prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The name in `options` that is closest to `name`, when it is close enough to be a typo.
pub fn nearest<'a>(name: &str, options: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let name = name.to_lowercase();
    let limit = if name.chars().count() <= 3 { 1 } else { 2 };
    options.map(|o| (distance(&name, o), o)).filter(|(d, _)| *d <= limit).min_by_key(|(d, _)| *d).map(|(_, o)| o)
}

fn hint(name: &str, options: &[&str]) -> String {
    match nearest(name, options.iter().copied()) {
        Some(n) => format!(", did you mean `{n}`?"),
        None => String::new(),
    }
}

// ----- the settings `set` knows -----

enum Ty {
    Bool,
    Int(i64, i64),
    Choice(&'static [&'static str]),
    Text,
}

struct Setting {
    name: &'static str,
    ty: Ty,
    global: bool,
    lang: bool,
}

const fn both(name: &'static str, ty: Ty) -> Setting {
    Setting { name, ty, global: true, lang: true }
}

const fn global(name: &'static str, ty: Ty) -> Setting {
    Setting { name, ty, global: true, lang: false }
}

static SETTINGS: &[Setting] = &[
    both("tab_size", Ty::Int(1, 64)),
    both("expand_tab", Ty::Bool),
    both("autoindent", Ty::Bool),
    both("smart_indent", Ty::Bool),
    Setting { name: "format_on_save", ty: Ty::Bool, global: false, lang: true },
    global("scroll_off", Ty::Int(0, 999)),
    global("numbers", Ty::Choice(&["off", "absolute", "relative"])),
    global("ignore_case", Ty::Bool),
    global("smart_case", Ty::Bool),
    global("wrap_scan", Ty::Bool),
    global("natural_scroll", Ty::Bool),
    global("clipboard", Ty::Bool),
    global("colorscheme", Ty::Text),
];

enum Val {
    Bool(bool),
    Int(usize),
    Text(String),
}

fn describe(ty: &Ty) -> String {
    match ty {
        Ty::Bool => "true or false".to_string(),
        Ty::Int(a, b) => format!("a whole number from {a} to {b}"),
        Ty::Choice(c) => format!("one of {}", c.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ")),
        Ty::Text => "text".to_string(),
    }
}

fn typed(s: &Setting, d: &Dynamic, pos: Position) -> Res<Val> {
    let bad = |d: &Dynamic| {
        let shown = if d.is_string() { format!("\"{d}\"") } else { d.to_string() };
        fail(format!("`{}` takes {}, not {shown}", s.name, describe(&s.ty)), pos)
    };
    match &s.ty {
        Ty::Bool => d.as_bool().map(Val::Bool).or_else(|_| bad(d)),
        Ty::Int(lo, hi) => match d.as_int() {
            Ok(n) if (*lo..=*hi).contains(&n) => Ok(Val::Int(n as usize)),
            _ => bad(d),
        },
        Ty::Choice(c) => match d.clone().into_string() {
            Ok(t) if c.contains(&t.as_str()) => Ok(Val::Text(t)),
            _ => bad(d),
        },
        Ty::Text => d.clone().into_string().map(Val::Text).or_else(|_| bad(d)),
    }
}

fn apply_global(o: &mut Options, name: &str, v: Val) {
    match (name, v) {
        ("tab_size", Val::Int(n)) => o.tab_size = Some(n),
        ("expand_tab", Val::Bool(b)) => o.expand_tab = Some(b),
        ("autoindent", Val::Bool(b)) => o.autoindent = Some(b),
        ("smart_indent", Val::Bool(b)) => o.smart_indent = Some(b),
        ("scroll_off", Val::Int(n)) => o.scroll_off = Some(n),
        ("ignore_case", Val::Bool(b)) => o.ignore_case = Some(b),
        ("smart_case", Val::Bool(b)) => o.smart_case = Some(b),
        ("wrap_scan", Val::Bool(b)) => o.wrap_scan = Some(b),
        ("natural_scroll", Val::Bool(b)) => o.natural_scroll = Some(b),
        ("clipboard", Val::Bool(b)) => o.clipboard = Some(b),
        ("numbers", Val::Text(t)) => {
            o.number = Some(t != "off");
            o.relative_numbers = Some(t == "relative");
        }
        _ => {}
    }
}

fn apply_lang(l: &mut LocalOpts, name: &str, v: Val) {
    match (name, v) {
        ("tab_size", Val::Int(n)) => {
            l.tab_width = Some(n);
            l.shift_width = Some(n);
        }
        ("expand_tab", Val::Bool(b)) => l.expand_tab = Some(b),
        ("autoindent", Val::Bool(b)) => l.autoindent = Some(b),
        ("smart_indent", Val::Bool(b)) => l.smart_indent = Some(b),
        ("format_on_save", Val::Bool(b)) => l.format_on_save = Some(b),
        _ => {}
    }
}

// ----- what the statements collect -----

enum Scope {
    Lang(Vec<String>, LocalOpts),
    Theme(String, Theme),
}

#[derive(Default)]
pub struct Collected {
    scope: Option<Scope>,
    pub opt: Options,
    /// The theme `set colorscheme` picked, with where it was asked for.
    pub colorscheme: Option<(String, Position)>,
    pub langs: LangOpts,
    /// Themes in the order they were written.
    pub themes: Vec<(String, Theme)>,
    pub lsps: HashMap<String, LspConfig>,
    pub bindings: Bindings,
    pub warnings: Vec<String>,
    /// Commands and hooks, in the order they were written. They run later, not while the config does.
    pub commands: Vec<ScriptCommand>,
    pub hooks: Vec<ScriptHook>,
}

impl Collected {
    /// A theme by name: one written in the file, or one of the built-in ones.
    pub fn theme(&self, name: &str) -> Option<Theme> {
        if let Some((_, t)) = self.themes.iter().rev().find(|(n, _)| n == name) {
            return Some(t.clone());
        }
        match name {
            "dark" => Some(Theme::default()),
            "light" => Some(Theme::light()),
            _ => None,
        }
    }

    pub fn theme_names(&self) -> Vec<String> {
        let mut v = vec!["dark".to_string(), "light".to_string()];
        for (n, _) in &self.themes {
            if !v.contains(n) {
                v.push(n.clone());
            }
        }
        v
    }
}

/// The words that begin a statement.
const LEADING: &[&str] = &["set", "lang", "theme", "lsp", "map", "group", "leader", "command", "hook"];

/// What the statement `word` is called inside the parser.
const INTERNAL: &str = "__oxidy_";

/// Rhai starts a custom statement wherever its first word appears, so `oxidy.theme`, `#{ map: 1 }`
/// and `let group = 2;` would all be taken for statements. The parser is told a statement word
/// only where a statement can start (the beginning of the script, or after `;`, `{` or `}`) by
/// renaming it there; everywhere else it stays an ordinary name.
fn plain_words(engine: &mut Engine) {
    use rhai::Token;
    // line and column of the last token, and whether a statement may start after it
    let last = Mutex::new((0usize, 0usize, true));
    #[allow(deprecated)]
    engine.on_parse_token(move |token, pos, _| {
        let at = (pos.line().unwrap_or(0), pos.position().unwrap_or(0));
        let mut last = last.lock().unwrap();
        // a token that is not after the last one starts another script
        let may_start = at <= (last.0, last.1) || last.2;
        *last = (at.0, at.1, matches!(token, Token::SemiColon | Token::LeftBrace | Token::RightBrace));
        match token {
            Token::Identifier(word) if may_start && LEADING.contains(&word.as_str()) => {
                Token::Identifier(Box::new(format!("{INTERNAL}{word}").as_str().into()))
            }
            other => other,
        }
    });
}

/// Parser messages name the statement by its internal word; the person wrote the plain one.
pub fn plain_message(message: &str) -> String {
    message.replace(INTERNAL, "")
}

/// Registers the statements on `engine`. They all write to `state`.
pub fn register(engine: &mut Engine, state: Arc<Mutex<Collected>>) {
    plain_words(engine);
    register_set(engine, state.clone());
    register_lang(engine, state.clone());
    register_theme(engine, state.clone());
    register_lsp(engine, state.clone());
    register_maps(engine, state.clone());
    register_scripts(engine, state);
}

fn text(c: &mut EvalContext, e: &Expression, what: &str) -> Res<String> {
    let d = c.eval_expression_tree(e)?;
    match d.into_string() {
        Ok(s) => Ok(s),
        Err(_) => fail(format!("{what} has to be text"), e.position()),
    }
}

fn register_set(engine: &mut Engine, state: Arc<Mutex<Collected>>) {
    engine
        .register_custom_syntax(["__oxidy_set", "$ident$", "=", "$expr$"], false, move |c, inp| {
            let name = inp[0].get_string_value().unwrap_or_default().to_string();
            let value = c.eval_expression_tree(&inp[1])?;
            let (npos, vpos) = (inp[0].position(), inp[1].position());
            let mut s = state.lock().unwrap();
            // the statement's meaning depends on the block it is in
            match s.scope.take() {
                Some(Scope::Theme(tn, mut t)) => {
                    let r = set_color(&mut t, &name, &value, npos, vpos);
                    s.scope = Some(Scope::Theme(tn, t));
                    r?;
                }
                Some(Scope::Lang(p, mut l)) => {
                    let r = set_setting(&name, &value, npos, vpos, true).map(|v| apply_lang(&mut l, &name, v));
                    s.scope = Some(Scope::Lang(p, l));
                    r?;
                }
                None => {
                    let v = set_setting(&name, &value, npos, vpos, false)?;
                    if name == "colorscheme" {
                        if let Val::Text(t) = v {
                            s.colorscheme = Some((t, vpos));
                        }
                    } else {
                        apply_global(&mut s.opt, &name, v);
                    }
                }
            }
            Ok(Dynamic::UNIT)
        })
        .unwrap();
}

fn set_setting(name: &str, value: &Dynamic, npos: Position, vpos: Position, in_lang: bool) -> Res<Val> {
    let Some(s) = SETTINGS.iter().find(|s| s.name == name) else {
        let pool: Vec<&str> = SETTINGS.iter().filter(|s| if in_lang { s.lang } else { s.global }).map(|s| s.name).collect();
        let place = if in_lang { "a language" } else { "an editor" };
        return fail(format!("`{name}` is not {place} setting{}", hint(name, &pool)), npos);
    };
    if in_lang && !s.lang {
        return fail(format!("`{name}` applies to the whole editor; set it outside the lang block"), npos);
    }
    if !in_lang && !s.global {
        return fail(format!("`{name}` is a per-language setting; put it inside a lang block"), npos);
    }
    typed(s, value, vpos)
}

fn set_color(t: &mut Theme, name: &str, value: &Dynamic, npos: Position, vpos: Position) -> Res<()> {
    if !theme::KEYS.contains(&name) {
        return fail(format!("`{name}` is not a color in a theme{}", hint(name, theme::KEYS)), npos);
    }
    let Ok(color) = value.clone().into_string() else {
        return fail(format!("`{name}` takes a color like \"#a1b2c3\""), vpos);
    };
    if !theme::is_color(&color) {
        return fail(format!("`{color}` is not a color; write it as \"#rrggbb\""), vpos);
    }
    t.set(name, &color);
    Ok(())
}

fn register_lang(engine: &mut Engine, state: Arc<Mutex<Collected>>) {
    engine
        .register_custom_syntax(["__oxidy_lang", "$expr$", "$block$"], false, move |c, inp| {
            let name = text(c, &inp[0], "a language name")?;
            let (patterns, known) = langs::resolve(&name);
            {
                let mut s = state.lock().unwrap();
                if s.scope.is_some() {
                    return fail("a lang block cannot sit inside another block".to_string(), inp[0].position());
                }
                if !known {
                    let near = langs::closest(&name).map(|n| format!("did you mean `{n}`? ")).unwrap_or_default();
                    s.warnings.push(format!(
                        "line {}: `{name}` is not a language Oxidy knows, {near}so it is taken as the file extension .{}",
                        inp[0].position().line().unwrap_or(0),
                        patterns[0]
                    ));
                }
                s.scope = Some(Scope::Lang(patterns, LocalOpts::default()));
            }
            let r = c.eval_expression_tree(&inp[1]);
            let mut s = state.lock().unwrap();
            if let Some(Scope::Lang(patterns, opts)) = s.scope.take() {
                if r.is_ok() {
                    for p in patterns {
                        let merged = opts.or(s.langs.get(&p).copied().unwrap_or_default());
                        s.langs.insert(p, merged);
                    }
                }
            }
            r.map(|_| Dynamic::UNIT)
        })
        .unwrap();
}

fn register_theme(engine: &mut Engine, state: Arc<Mutex<Collected>>) {
    engine
        .register_custom_syntax(["__oxidy_theme", "$expr$", "from", "$expr$", "$block$"], false, move |c, inp| {
            let name = text(c, &inp[0], "a theme name")?;
            let base = text(c, &inp[1], "a theme name")?;
            {
                let mut s = state.lock().unwrap();
                if s.scope.is_some() {
                    return fail("a theme block cannot sit inside another block".to_string(), inp[0].position());
                }
                let Some(start) = s.theme(&base) else {
                    let names = s.theme_names();
                    let near = hint(&base, &names.iter().map(|n| n.as_str()).collect::<Vec<_>>());
                    return fail(format!("there is no theme `{base}` to start from{near} (known: {})", names.join(", ")), inp[1].position());
                };
                s.scope = Some(Scope::Theme(name.clone(), start));
            }
            let r = c.eval_expression_tree(&inp[2]);
            let mut s = state.lock().unwrap();
            if let Some(Scope::Theme(n, t)) = s.scope.take() {
                if r.is_ok() {
                    s.themes.retain(|(x, _)| *x != n);
                    s.themes.push((n, t));
                }
            }
            r.map(|_| Dynamic::UNIT)
        })
        .unwrap();
}

fn register_lsp(engine: &mut Engine, state: Arc<Mutex<Collected>>) {
    engine
        .register_custom_syntax(["__oxidy_lsp", "$expr$", "$expr$"], false, move |c, inp| {
            let name = text(c, &inp[0], "a language name")?;
            let line = text(c, &inp[1], "the command")?;
            let (patterns, known) = langs::resolve(&name);
            let mut s = state.lock().unwrap();
            if s.scope.is_some() {
                return fail("lsp cannot be used inside a block".to_string(), inp[0].position());
            }
            if !known {
                let near = langs::closest(&name).map(|n| format!("did you mean `{n}`? ")).unwrap_or_default();
                s.warnings.push(format!(
                    "line {}: `{name}` is not a language Oxidy knows, {near}so the server takes files ending in .{}",
                    inp[0].position().line().unwrap_or(0),
                    patterns[0]
                ));
            }
            let mut words = line.split_whitespace().map(|w| w.to_string());
            let command = words.next().unwrap_or_default();
            // an empty command switches the built-in server for that language off
            s.lsps.insert(name.to_lowercase(), LspConfig { extensions: patterns, command, args: words.collect() });
            Ok(Dynamic::UNIT)
        })
        .unwrap();
}

/// `"g d"` or `"SPC f"`: single characters separated by spaces.
fn leader_keys(s: &str) -> Result<Vec<char>, String> {
    let mut keys = Vec::new();
    for tok in s.split_whitespace() {
        let mut chars = tok.chars();
        match (tok, chars.next(), chars.next()) {
            ("SPC", ..) => keys.push(' '),
            (_, Some(c), None) if !c.is_control() => keys.push(c),
            _ => return Err(format!("`{tok}` is not one key; write keys one character each, separated by spaces, or SPC")),
        }
    }
    if keys.is_empty() {
        return Err("there are no keys".to_string());
    }
    Ok(keys)
}

fn register_maps(engine: &mut Engine, state: Arc<Mutex<Collected>>) {
    {
        let state = state.clone();
        engine
            .register_custom_syntax(["__oxidy_map", "$ident$", "$expr$", "=>", "$expr$"], false, move |c, inp| {
                let mode = inp[0].get_string_value().unwrap_or_default().to_string();
                let (lhs, rhs) = (text(c, &inp[1], "the keys")?, text(c, &inp[2], "the target")?);
                let mut s = state.lock().unwrap();
                if let Some(m) = MapMode::parse(&mode) {
                    s.bindings.add_map(m, &lhs, &rhs).or_else(|e| fail(e, inp[1].position()))?;
                } else if VIEW_KINDS.contains(&mode.as_str()) {
                    s.bindings.add_view_map(&mode, &lhs, &rhs).or_else(|e| fail(e, inp[1].position()))?;
                } else {
                    let kinds = VIEW_KINDS.join(", ");
                    return fail(
                        format!("`{mode}` is not a mode; use n (normal), i (insert) or v (visual), or a kind of view: {kinds}"),
                        inp[0].position(),
                    );
                }
                Ok(Dynamic::UNIT)
            })
            .unwrap();
    }
    {
        let state = state.clone();
        engine
            .register_custom_syntax(["__oxidy_group", "$expr$", "$expr$"], false, move |c, inp| {
                let (keys, desc) = (text(c, &inp[0], "the keys")?, text(c, &inp[1], "the name")?);
                let keys = leader_keys(&keys).or_else(|e| fail(e, inp[0].position()))?;
                let mut s = state.lock().unwrap();
                s.bindings.add_group(&keys, &desc).or_else(|e| fail(e, inp[0].position()))?;
                Ok(Dynamic::UNIT)
            })
            .unwrap();
    }
    engine
        .register_custom_syntax(["__oxidy_leader", "$expr$", "$expr$", "=>", "$expr$"], false, move |c, inp| {
            let (keys, desc, target) =
                (text(c, &inp[0], "the keys")?, text(c, &inp[1], "the description")?, text(c, &inp[2], "the target")?);
            let keys = leader_keys(&keys).or_else(|e| fail(e, inp[0].position()))?;
            let mut s = state.lock().unwrap();
            s.bindings.add_leader(&keys, &desc, &target).or_else(|e| fail(e, inp[0].position()))?;
            Ok(Dynamic::UNIT)
        })
        .unwrap();
}

/// The function a `command` or `hook` statement ends with.
fn function(c: &mut EvalContext, e: &Expression) -> Res<FnPtr> {
    match c.eval_expression_tree(e)?.try_cast::<FnPtr>() {
        Some(f) => Ok(f),
        None => fail("expected a function like |ed, args| { ... }".to_string(), e.position()),
    }
}

fn register_scripts(engine: &mut Engine, state: Arc<Mutex<Collected>>) {
    {
        let state = state.clone();
        engine
            .register_custom_syntax(["__oxidy_command", "$expr$", "$expr$", "=>", "$func$"], false, move |c, inp| {
                let (name, doc) = (text(c, &inp[0], "the name")?, text(c, &inp[1], "the description")?);
                script::check_command_name(&name).or_else(|e| fail(e, inp[0].position()))?;
                let func = function(c, &inp[2])?;
                let mut s = state.lock().unwrap();
                if s.commands.iter().any(|x| x.name == name) {
                    return fail(format!("the command `{name}` is defined twice"), inp[0].position());
                }
                s.commands.push(ScriptCommand { name, doc, func });
                Ok(Dynamic::UNIT)
            })
            .unwrap();
    }
    engine
        .register_custom_syntax(["__oxidy_hook", "$ident$", "=>", "$func$"], false, move |c, inp| {
            let word = inp[0].get_string_value().unwrap_or_default().to_string();
            let Some(kind) = HookKind::parse(&word) else {
                let names = HookKind::ALL.iter().map(|(n, _)| *n);
                let near = nearest(&word, names.clone()).map(|n| format!(", did you mean `{n}`?")).unwrap_or_default();
                let list = names.collect::<Vec<_>>().join(", ");
                return fail(format!("`{word}` is not a hook{near} (the hooks are {list})"), inp[0].position());
            };
            let func = function(c, &inp[1])?;
            state.lock().unwrap().hooks.push(ScriptHook { kind, func });
            Ok(Dynamic::UNIT)
        })
        .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> Result<Collected, String> {
        let state = Arc::new(Mutex::new(Collected::default()));
        let mut engine = Engine::new();
        register(&mut engine, state.clone());
        engine.run(src).map_err(|e| e.to_string())?;
        let mut guard = state.lock().unwrap();
        Ok(std::mem::take(&mut *guard))
    }

    fn err(src: &str) -> String {
        run(src).err().expect("the script should fail")
    }

    #[test]
    fn set_fills_the_global_options() {
        let c = run("set tab_size = 4; set expand_tab = false; set numbers = \"relative\"; set scroll_off = 7;").unwrap();
        assert_eq!((c.opt.tab_size, c.opt.expand_tab, c.opt.scroll_off), (Some(4), Some(false), Some(7)));
        assert_eq!((c.opt.number, c.opt.relative_numbers), (Some(true), Some(true)));
    }

    #[test]
    fn numbers_has_three_states() {
        let off = run("set numbers = \"off\";").unwrap();
        assert_eq!((off.opt.number, off.opt.relative_numbers), (Some(false), Some(false)));
        let abs = run("set numbers = \"absolute\";").unwrap();
        assert_eq!((abs.opt.number, abs.opt.relative_numbers), (Some(true), Some(false)));
    }

    #[test]
    fn a_config_is_still_a_script() {
        let c = run("let small = true; set tab_size = if small { 2 } else { 8 }; for i in 0..3 { if i == 2 { set scroll_off = i; } }").unwrap();
        assert_eq!((c.opt.tab_size, c.opt.scroll_off), (Some(2), Some(2)));
    }

    #[test]
    fn a_typo_names_the_line_and_the_right_word() {
        let e = err("set tab_size = 4;\nset scrol_off = 9;");
        assert!(e.contains("`scrol_off` is not an editor setting, did you mean `scroll_off`?"), "{e}");
        assert!(e.contains("line 2"), "{e}");
    }

    #[test]
    fn a_wrong_value_says_what_the_setting_takes() {
        let e = err("set tab_size = \"four\";");
        assert!(e.contains("`tab_size` takes a whole number from 1 to 64, not \"four\""), "{e}");
        assert!(err("set tab_size = 0;").contains("from 1 to 64"));
        assert!(err("set expand_tab = 1;").contains("true or false"));
        assert!(err("set numbers = \"hybrid\";").contains("one of \"off\", \"absolute\", \"relative\""));
        assert!(err("set colorscheme = 4;").contains("takes text"));
    }

    #[test]
    fn a_setting_is_checked_against_the_block_it_is_in() {
        assert!(err("set format_on_save = true;").contains("per-language setting"));
        assert!(err("lang \"rust\" { set scroll_off = 3; }").contains("applies to the whole editor"));
        assert!(err("lang \"rust\" { set tab_sze = 3; }").contains("did you mean `tab_size`?"));
        assert!(err("theme \"x\" from \"dark\" { set tab_size = 3; }").contains("not a color in a theme"));
    }

    #[test]
    fn lang_blocks_collect_per_pattern_and_merge() {
        let c = run("lang \"make\" { set expand_tab = false; set tab_size = 8; }\nlang \"make\" { set tab_size = 4; }\nlang \"rust\" { set format_on_save = true; }").unwrap();
        let mk = c.langs.get("makefile").unwrap();
        assert_eq!((mk.expand_tab, mk.tab_width, mk.shift_width), (Some(false), Some(4), Some(4)), "the later block wins per field");
        assert!(c.langs.contains_key("gnumakefile") && c.langs.contains_key("mk"));
        assert_eq!(c.langs.get("rs").unwrap().format_on_save, Some(true));
    }

    #[test]
    fn an_unknown_language_is_an_extension_with_a_warning() {
        let c = run("lang \"ruts\" { set tab_size = 2; }").unwrap();
        assert!(c.langs.contains_key("ruts"));
        assert!(c.warnings[0].contains("did you mean `rust`?"), "{:?}", c.warnings);
        assert!(run("lang \"tsx\" { set tab_size = 2; }").unwrap().warnings.is_empty());
    }

    #[test]
    fn blocks_do_not_nest() {
        assert!(err("lang \"rust\" { lang \"go\" { set tab_size = 2; } }").contains("cannot sit inside"));
        assert!(err("lang \"rust\" { theme \"x\" from \"dark\" { } }").contains("cannot sit inside"));
    }

    #[test]
    fn a_theme_starts_from_another_and_changes_some_colors() {
        let c = run("theme \"dusk\" from \"dark\" { set bg = \"#201008\"; set accent = \"#e3b062\"; }\ntheme \"dusk2\" from \"dusk\" { set fg = \"#ffffff\"; }").unwrap();
        let t = c.theme("dusk2").unwrap();
        assert_eq!(t.Background.as_deref(), Some("#201008"), "inherited from dusk");
        assert_eq!(t.Foreground.as_deref(), Some("#ffffff"));
        assert_eq!(t.Keyword, Theme::default().Keyword, "the rest is the dark theme");
        assert_eq!(c.theme("light").unwrap().Background.as_deref(), Some("#fafafa"));
    }

    #[test]
    fn theme_mistakes_are_reported_where_they_are() {
        assert!(err("theme \"x\" from \"drak\" { }").contains("did you mean `dark`?"));
        assert!(err("theme \"x\" from \"dark\" { set bgg = \"#000000\"; }").contains("did you mean `bg`?"));
        assert!(err("theme \"x\" from \"dark\" { set bg = \"red\"; }").contains("is not a color; write it as \"#rrggbb\""));
        assert!(err("theme \"x\" from \"dark\" { set bg = 5; }").contains("takes a color"));
    }

    #[test]
    fn colorscheme_remembers_where_it_was_asked() {
        let c = run("\nset colorscheme = \"dusk\";").unwrap();
        let (n, pos) = c.colorscheme.unwrap();
        assert_eq!((n.as_str(), pos.line()), ("dusk", Some(2)));
    }

    #[test]
    fn lsp_splits_the_command_and_knows_the_languages_files() {
        let c = run("lsp \"rust\" \"my-ra --log x\";\nlsp \"zig\" \"zls\";\nlsp \"python\" \"\";").unwrap();
        let r = &c.lsps["rust"];
        assert_eq!((r.command.as_str(), r.args.clone(), r.extensions.clone()), ("my-ra", vec!["--log".to_string(), "x".to_string()], vec!["rs".to_string()]));
        assert_eq!(c.lsps["zig"].extensions, vec!["zig".to_string()]);
        assert!(c.lsps["python"].command.is_empty(), "an empty command turns the built-in server off");
        assert!(c.lsps["python"].extensions.contains(&"pyi".to_string()));
    }

    #[test]
    fn maps_and_leader_entries_are_checked_as_they_are_written() {
        let c = run("map i \"jk\" => \"<Esc>\";\nmap n \"Q\" => \":q<CR>\";\ngroup \"x\" \"extra\";\nleader \"x d\" \"diff\" => \":gdiff\";\nleader \"f s\" \"save\" => \":w\";").unwrap();
        assert_eq!(c.bindings.maps.len(), 2);
        assert!(c.bindings.tree.walk(&['x']).unwrap().iter().any(|n| n.key == 'd'));
        assert!(err("map x \"jk\" => \"<Esc>\";").contains("is not a mode"));
        assert!(err("map i \"jk\" => \"<Esc>\";\nmap i \"jk\" => \"x\";").contains("already mapped"));
        assert!(err("leader \"zz d\" \"x\" => \":w\";").contains("is not one key"));
        assert!(err("leader \"y d\" \"x\" => \":w\";").contains("no group `y`"));
        assert!(err("leader \"f\" \"x\" => \":w\";").contains("is a group"));
        assert!(err("group \"\" \"x\";").contains("there are no keys"));
    }

    #[test]
    fn a_map_can_name_a_kind_of_view() {
        let c = run("map oil \"x\" => \":set number\";\nmap git_status \"<C-r>\" => \"gstatus\";\nmap undotree \"x\" => \"undotree\";").unwrap();
        assert_eq!(c.bindings.view_maps.len(), 3);
        assert_eq!(c.bindings.view_maps[0].line, "set number");
        assert!(err("map oil \"xy\" => \"q\";").contains("is not one key"));
        assert!(err("map oil \"x\" => \"q\";\nmap oil \"x\" => \"w\";").contains("already mapped in oil views"));
        let m = err("map tree \"x\" => \"q\";");
        assert!(m.contains("is not a mode") && m.contains("oil"), "{m}");
    }

    #[test]
    fn the_keywords_are_still_usable_as_names() {
        let c = run("let theme = 3;\nlet m = #{ map: 1, lang: 2, set: 5 };\nset tab_size = m.map + m.lang + theme + m.set;").unwrap();
        assert_eq!(c.opt.tab_size, Some(11));
        let state = Arc::new(Mutex::new(Collected::default()));
        let mut engine = Engine::new();
        register(&mut engine, state);
        let ast = engine.compile("oxidy.theme = \"warm\"; oxidy.lsp = 1; oxidy.group.leader = 2;").unwrap();
        let mut oxidy = rhai::Map::new();
        oxidy.insert("theme".into(), Dynamic::UNIT);
        oxidy.insert("lsp".into(), Dynamic::UNIT);
        oxidy.insert("group".into(), Dynamic::from_map(rhai::Map::new()));
        let mut scope = rhai::Scope::new();
        scope.set_value("oxidy", Dynamic::from_map(oxidy));
        engine.run_ast_with_scope(&mut scope, &ast).unwrap();
        let after = scope.get_value::<rhai::Map>("oxidy").unwrap();
        assert_eq!(after["theme"].clone().into_string().unwrap(), "warm");
    }

    #[test]
    fn a_second_script_on_the_same_engine_still_starts_with_a_statement() {
        let state = Arc::new(Mutex::new(Collected::default()));
        let mut engine = Engine::new();
        register(&mut engine, state.clone());
        for _ in 0..3 {
            engine.compile("set tab_size = 2;").unwrap();
            engine.run("lang \"rust\" { set tab_size = 3; }").unwrap();
        }
        assert_eq!(state.lock().unwrap().langs["rs"].tab_width, Some(3));
    }

    #[test]
    fn spc_stands_for_the_space_key() {
        assert_eq!(leader_keys("SPC f").unwrap(), vec![' ', 'f']);
        assert!(leader_keys("SPACE").is_err());
    }

    #[test]
    fn nearest_needs_a_close_word() {
        assert_eq!(nearest("scrol_off", ["scroll_off", "tab_size"].into_iter()), Some("scroll_off"));
        assert_eq!(nearest("banana", ["scroll_off", "tab_size"].into_iter()), None);
        assert_eq!(nearest("bgg", ["bg", "fg"].into_iter()), Some("bg"));
    }
}

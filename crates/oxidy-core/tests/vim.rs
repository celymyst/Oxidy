use oxidy_core::*;

fn ed(s: &str) -> Editor {
    let idx = s.find('|').map(|b| s[..b].chars().count()).unwrap_or(0);
    let text = s.replacen('|', "", 1);
    let mut e = Editor::from_text(&text);
    e.set_viewport(20, 80);
    e.set_cursor(idx);
    e
}

fn show(e: &Editor) -> String {
    let t = e.text().to_string();
    let idx = e.cursor();
    let mut out = String::new();
    for (i, c) in t.chars().enumerate() {
        if i == idx {
            out.push('|');
        }
        out.push(c);
    }
    if idx >= t.chars().count() {
        out.push('|');
    }
    out
}

fn run(initial: &str, keys: &str) -> String {
    let mut e = ed(initial);
    e.feed_keys(keys);
    show(&e)
}

macro_rules! cases {
    ($($name:ident: $init:expr, $keys:expr => $want:expr;)*) => {
        $(#[test] fn $name() { assert_eq!(run($init, $keys), $want, "keys: {}", $keys); })*
    };
}

cases! {
    mv_w: "|foo bar baz", "w" => "foo |bar baz";
    mv_ww: "|foo bar baz", "ww" => "foo bar |baz";
    mv_w_punct: "|foo.bar", "w" => "foo|.bar";
    mv_W: "|foo.bar baz", "W" => "foo.bar |baz";
    mv_w_nextline: "|foo\nbar", "w" => "foo\n|bar";
    mv_w_emptyline: "|foo\n\nbar", "w" => "foo\n|\nbar";
    mv_e: "|foo bar", "e" => "fo|o bar";
    mv_ee: "|foo bar", "ee" => "foo ba|r";
    mv_b: "foo |bar", "b" => "|foo bar";
    mv_b_prevline: "foo\n|bar", "b" => "|foo\nbar";
    mv_ge: "foo ba|r", "ge" => "fo|o bar";
    mv_dollar: "|foo bar", "$" => "foo ba|r";
    mv_zero: "foo b|ar", "0" => "|foo bar";
    mv_caret: "   fo|o", "^" => "   |foo";
    mv_g_underscore: "|foo  ", "g_" => "fo|o  ";
    mv_gg: "a\nb\n|c", "gg" => "|a\nb\nc";
    mv_G: "|a\nb\nc", "G" => "a\nb\n|c";
    mv_3G: "|a\nb\nc\nd", "3G" => "a\nb\n|c\nd";
    mv_f: "|a,b,c", "f," => "a|,b,c";
    mv_2f: "|a,b,c", "2f," => "a,b|,c";
    mv_semicolon: "|a,b,c", "f,;" => "a,b|,c";
    mv_comma: "a,b|,c", "F,," => "a,b|,c";
    mv_t: "|a,b,c", "t," => "|a,b,c";
    mv_t_repeat: "|a,b,c", "t,;" => "a,|b,c";
    mv_F: "a,b,|c", "F," => "a,b|,c";
    mv_percent: "|(a [b] c)", "%" => "(a [b] c|)";
    mv_percent_back: "(a [b] c|)", "%" => "|(a [b] c)";
    mv_para: "a\nb\n\n|c", "{" => "a\nb\n|\nc";
    mv_para_fwd: "|a\nb\n\nc", "}" => "a\nb\n|\nc";
    mv_curswant: "abcd|ef\nab\nabcdef", "jj" => "abcdef\nab\nabcd|ef";
    mv_curswant_end: "|ab\nabcdef", "$j" => "ab\nabcde|f";
    mv_count_l: "|abcdef", "3l" => "abc|def";
    mv_l_stops: "|abc", "10l" => "ab|c";
    mv_underscore: "  |a\n  b", "+" => "  a\n  |b";

    op_dw: "|foo bar", "dw" => "|bar";
    op_dw_last_word: "foo |bar\nbaz", "dw" => "foo| \nbaz";
    op_d2w: "|a b c d", "d2w" => "|c d";
    op_2dw: "|a b c d", "2dw" => "|c d";
    op_2d2w: "|a b c d e f", "2d2w" => "|e f";
    op_de: "|foo bar", "de" => "| bar";
    op_db: "foo |bar", "db" => "|bar";
    op_dD: "foo |bar", "D" => "foo| ";
    op_d_dollar: "foo |bar", "d$" => "foo| ";
    op_d0: "foo |bar", "d0" => "|bar";
    op_dd: "a\n|b\nc", "dd" => "a\n|c";
    op_dd_last: "a\n|b", "dd" => "|a";
    op_dd_only: "|a", "dd" => "|";
    op_2dd: "|a\nb\nc", "2dd" => "|c";
    op_dj: "|a\nb\nc", "dj" => "|c";
    op_dk: "a\n|b\nc", "dk" => "|c";
    op_dG: "a\n|b\nc", "dG" => "|a";
    op_dgg: "a\n|b\nc", "dgg" => "|c";
    op_x: "|abc", "x" => "|bc";
    op_3x: "|abc", "3x" => "|";
    op_x_last: "ab|c", "x" => "a|b";
    op_X: "ab|c", "X" => "a|c";
    op_df: "|a,b,c", "df," => "|b,c";
    op_dt: "|a,b,c", "dt," => "|,b,c";
    op_dpercent: "|(a b) c", "d%" => "| c";
    op_d_brace: "a\nb\n\nc", "d}" => "|\nc";
    op_cw: "|foo bar", "cwxy<Esc>" => "x|y bar";
    op_cw_lastchar: "fo|o bar", "cwX<Esc>" => "fo|X bar";
    op_cw_blank: "foo| bar", "cwX<Esc>" => "foo|Xbar";
    op_c2w: "|a b c", "c2wX<Esc>" => "|X c";
    op_cc: "  |foo\nbar", "ccx<Esc>" => "  |x\nbar";
    op_C: "a|bc", "CX<Esc>" => "a|X";
    op_s: "|abc", "sX<Esc>" => "|Xbc";
    op_S: "a\n|b\nc", "SX<Esc>" => "a\n|X\nc";
    op_s_emptyline: "a\n|\nb", "sX<Esc>" => "a\n|X\nb";
    op_yy_p: "|a\nb", "yyp" => "a\n|a\nb";
    op_yy_P: "a\n|b", "yyP" => "a\n|b\nb";
    op_yw_p: "|foo bar", "ywP" => "foo| foo bar";
    op_yl_p: "|abc", "ylp" => "a|abc";
    op_p_count: "|a", "yl3p" => "aaa|a";
    op_ddp: "|a\nb", "ddp" => "b\n|a";
    op_xp: "|ab", "xp" => "b|a";
    op_p_multiline_char: "|ab\ncd", "vjy$p" => "ab|ab\nc\ncd";
    op_tilde: "|abc", "3~" => "AB|C";
    op_r: "|abc", "rx" => "|xbc";
    op_2r: "|abc", "2rx" => "x|xc";
    op_r_fail: "|abc", "5rx" => "|abc";
    op_J: "a\n  b", "J" => "a| b";
    op_gJ: "a\n  b", "gJ" => "a|  b";
    op_3J: "|a\nb\nc\nd", "3J" => "a b| c\nd";
    op_J_paren: "f(a\n)", "J" => "f(a|)";
    op_indent: "|a\nb", ">>" => "    |a\nb";
    op_indent_count: "|a\nb\nc", "2>>" => "    |a\n    b\nc";
    op_dedent: "    |a", "<<" => "|a";
    op_indent_empty_line: "|\na", ">j" => "|\n    a";
    op_gU: "|foo bar", "gUiw" => "|FOO bar";
    op_gu: "|FOO BAR", "guu" => "|foo bar";
    op_gtilde: "|aBc", "g~~" => "|AbC";
    op_ctrl_a: "x |5 y", "<C-a>" => "x |6 y";
    op_ctrl_a_count: "|1", "10<C-a>" => "1|1";
    op_ctrl_x_neg: "|0", "<C-x>" => "-|1";
    op_ctrl_a_hex: "|0xff", "<C-a>" => "0x10|0";
    op_ctrl_a_zeros: "|007", "<C-a>" => "00|8";

    to_iw: "foo |bar baz", "ciwX<Esc>" => "foo |X baz";
    to_diw: "foo |bar baz", "diw" => "foo | baz";
    to_daw: "foo |bar baz", "daw" => "foo |baz";
    to_daw_last: "foo ba|r", "daw" => "fo|o";
    to_di_paren: "f(a, |b)", "di(" => "f(|)";
    to_da_paren: "x (|a) y", "da(" => "x | y";
    to_dib: "f(a, |b)", "dib" => "f(|)";
    to_di_paren_nested: "f(a, g(|b), c)", "di(" => "f(a, g(|), c)";
    to_di_paren_nested2: "f(a, g(|b), c)", "d2i(" => "f(|)";
    to_di_bracket: "[|a, b]", "di[" => "[|]";
    to_ci_quote: "say \"hel|lo\" now", "ci\"X<Esc>" => "say \"|X\" now";
    to_da_quote: "say \"hel|lo\" now", "da\"" => "say |now";
    to_ci_quote_before: "|say \"hello\"", "ci\"X<Esc>" => "say \"|X\"";
    to_di_brace_multi: "fn f() {\n    |a;\n    b;\n}", "di{" => "fn f() {\n|}";
    to_ci_brace_multi: "fn f() {\n    |a;\n}", "ci{x<Esc>" => "fn f() {\n    |x\n}";
    to_dap: "a\nb\n\n|c\nd\n\ne", "dap" => "a\nb\n\n|e";
    to_dip: "a\n|b\n\nc", "dip" => "|\nc";
    to_yip_p: "|a\nb\n\nc", "yipGp" => "a\nb\n\nc\n|a\nb";
    to_viwd: "foo |bar baz", "viwd" => "foo | baz";
    to_vawd: "foo |bar baz", "vawd" => "foo |baz";
    to_vi_paren: "f(|a, b)", "vi(d" => "f(|)";
    to_dit_missing: "|abc", "di(" => "|abc";

    ins_i: "|a", "ifoo<Esc>" => "fo|oa";
    ins_a: "|a", "afoo<Esc>" => "afo|o";
    ins_I: "  |a", "Ix<Esc>" => "  |xa";
    ins_A: "|a", "Ax<Esc>" => "a|x";
    ins_o: "|a", "ob<Esc>" => "a\n|b";
    ins_O: "|a", "Ob<Esc>" => "|b\na";
    ins_o_indent: "  |a", "ob<Esc>" => "  a\n  |b";
    ins_o_brace: "if x {|", "ob<Esc>" => "if x {\n    |b";
    ins_3i: "|a", "3ix<Esc>" => "xx|xa";
    ins_3o: "|a", "3ox<Esc>" => "a\nx\nx\n|x";
    ins_gI: "  |a", "gIx<Esc>" => "|x  a";
    ins_enter_between_braces: "{|}", "i<CR>x<Esc>" => "{\n    |x\n}";
    ins_enter_indent: "  a|", "a<CR>x<Esc>" => "  a\n  |x";
    ins_bs: "|", "iab<BS>c<Esc>" => "a|c";
    ins_bs_join: "a\n|b", "i<BS><Esc>" => "|ab";
    ins_ctrl_w: "|", "ifoo bar<C-w>x<Esc>" => "foo |x";
    ins_ctrl_u: "|", "ifoo<C-u>x<Esc>" => "|x";
    ins_tab: "|", "i<Tab>x<Esc>" => "    |x";
    ins_electric: "{\n    |", "a}<Esc>" => "{\n|}";
    ins_ctrl_r: "|abc", "yl$a<C-r>\"<Esc>" => "abc|a";
    ins_arrow: "|ab", "ix<Right><Right>y<Esc>" => "xab|y";
    ins_replace_mode: "|abcd", "Rxy<Esc>" => "x|ycd";
    ins_replace_bs: "|abcd", "Rxy<BS><Esc>" => "|xbcd";
    ins_replace_past_end: "|ab", "Rxyz<Esc>" => "xy|z";

    dot_dw: "|a b c d", "dw." => "|c d";
    dot_count: "|a b c d e", "dw2." => "|d e";
    dot_A: "|a\nb\nc", "A!<Esc>j." => "a!\nb|!\nc";
    dot_cw: "|a b c", "cwX<Esc>w." => "X |X c";
    dot_x: "|abcd", "x.." => "|d";
    dot_o: "|a\nb", "ox<Esc>j." => "a\nx\nb\n|x";
    dot_dd: "|a\nb\nc", "dd." => "|c";
    dot_visual: "|abcdef", "vld." => "|ef";
    dot_visual_line: "|a\nb\nc\nd", "Vjd." => "|";
    dot_indent: "|a\nb", ">>j." => "    a\n    |b";
    dot_p: "|a", "ylp." => "aa|a";
    dot_yank_not_repeated: "|a b", "xyw." => "|b";
    dot_ciw: "|foo bar", "ciwX<Esc>w." => "X |X";

    undo_x: "|abc", "xu" => "|abc";
    undo_xx: "|abc", "xxu" => "|bc";
    undo_xxuu: "|abc", "xxuu" => "|abc";
    undo_count: "|abcd", "xxx2u" => "|bcd";
    redo_x: "|abc", "xu<C-r>" => "|bc";
    undo_insert: "|a", "ifoo<Esc>u" => "|a";
    undo_cw: "|foo bar", "cwxy<Esc>u" => "|foo bar";
    undo_dd: "a\n|b\nc", "ddu" => "a\n|b\nc";
    undo_dot: "|a b c", "dw.u" => "|b c";
    undo_o: "|a", "ob<Esc>u" => "|a";
    undo_tree_g_minus: "|abc", "xu$xg-" => "|bc";
    undo_tree_g_minus2: "|abc", "xu$xg-g-" => "|abc";
    undo_tree_g_plus: "|abc", "xu$xg-g-g+" => "|bc";

    vis_vjd: "ab|c\ndef", "vjd" => "a|b";
    vis_Vjd: "|a\nb\nc", "Vjd" => "|c";
    vis_V_y_p: "|a\nb", "Vyjp" => "a\nb\n|a";
    vis_v_dollar_d: "|ab\ncd", "v$d" => "|cd";
    vis_o: "|abcd", "vlloh" => "|abcd";
    vis_o_d: "a|bcd", "vlohd" => "|d";
    vis_esc: "|abc", "vl<Esc>x" => "a|c";
    vis_indent: "|a\nb\nc", "Vj>" => "    |a\n    b\nc";
    vis_indent_count: "|a", "V2>" => "        |a";
    vis_u: "|ABC", "vlu" => "|abC";
    vis_U: "|abc", "vlU" => "|ABc";
    vis_tilde: "|aBc", "vl~" => "|Abc";
    vis_r: "|abc", "vlrx" => "|xxc";
    vis_c: "|abc", "vlcX<Esc>" => "|Xc";
    vis_J: "|a\nb\nc", "VjjJ" => "a b| c";
    vis_p: "|foo bar", "yiwwviwp" => "foo fo|o";
    vis_p_keeps_register_P: "|a b", "ylwvP" => "a |a";
    vis_p_swap: "|a b", "yiwwviwp0viwp" => "|b a";
    vis_V_p: "|a\nb\nc", "yyjVp" => "a\n|a\nc";
    vis_gv: "|abc", "vl<Esc>gvd" => "|c";
    vis_X: "|a\nb\nc", "vX" => "|b\nc";
    vis_vap: "|a\nb\n\nc", "vapd" => "|c";
    vis_v_switch: "|a\nb", "vVd" => "|b";
    vis_ctrl_v_block_d: "a|bc\ndef\nghi", "<C-v>jld" => "|a\nd\nghi";
    vis_block_I: "|ab\ncd\nef", "<C-v>jjIX<Esc>" => "|Xab\nXcd\nXef";
    vis_block_A: "|ab\ncd\nef", "<C-v>jjAX<Esc>" => "a|Xb\ncXd\neXf";
    vis_block_A_dollar: "|a\nbcd\ne", "<C-v>jj$A;<Esc>" => "a|;\nbcd;\ne;";
    vis_block_c: "|abc\ndef", "<C-v>jlcX<Esc>" => "|Xc\nXf";
    vis_block_y_p: "|ab\ncd", "<C-v>jyP" => "|aab\nccd";
    vis_block_r: "|abc\ndef", "<C-v>jlrx" => "|xxc\nxxf";
    vis_block_short_lines: "a|bc\nd\nefg", "<C-v>jjld" => "|a\nd\ne";

    srch_slash: "|a foo b foo", "/foo<CR>" => "a |foo b foo";
    srch_n: "|a foo b foo", "/foo<CR>n" => "a foo b |foo";
    srch_N: "|a foo b foo", "/foo<CR>nN" => "a |foo b foo";
    srch_wrap: "|a foo b foo", "/foo<CR>nn" => "a |foo b foo";
    srch_back: "a foo b foo|", "?foo<CR>" => "a foo b |foo";
    srch_star: "|foo bar foo", "*" => "foo bar |foo";
    srch_star_whole: "|foo foobar foo", "*" => "foo foobar |foo";
    srch_hash: "foo bar |foo", "#" => "|foo bar foo";
    srch_gstar: "|foo foobar foo", "g*" => "foo |foobar foo";
    srch_smartcase: "|a Foo foo", "/foo<CR>" => "a |Foo foo";
    srch_smartcase_upper: "|a foo Foo", "/Foo<CR>" => "a foo |Foo";
    srch_regex: "|a1 b22", "/\\d\\+<CR>" => "a|1 b22";
    srch_word_boundary: "|foobar foo", "/\\<foo\\><CR>" => "foobar |foo";
    srch_in_visual: "|a foo b", "v/foo<CR>d" => "|oo b";
    srch_not_found: "|abc", "/zzz<CR>" => "|abc";
    srch_esc: "|abc", "/b<Esc>" => "|abc";
    srch_multiline_file: "|a\nfoo\nb", "/foo<CR>" => "a\n|foo\nb";

    ex_s: "|foo foo", ":s/foo/bar/<CR>" => "|bar foo";
    ex_s_g: "|foo foo", ":s/foo/bar/g<CR>" => "|bar bar";
    ex_s_pct: "|a\na\nb", ":%s/a/x/<CR>" => "x\n|x\nb";
    ex_s_range: "|a\na\na", ":2,3s/a/x/<CR>" => "a\nx\n|x";
    ex_s_groups: "|ab", ":s/\\(a\\)\\(b\\)/\\2\\1/<CR>" => "|ba";
    ex_s_amp: "|ab", ":s/a/[&]/<CR>" => "|[a]b";
    ex_s_alt_delim: "|a/b", ":s#/#-#<CR>" => "|a-b";
    ex_s_newline: "|a,b", ":s/,/\\r/<CR>" => "|a\nb";
    ex_s_empty_pattern_uses_last: "|foo bar", "/bar<CR>0:s//X/<CR>" => "|foo X";
    ex_s_visual: "|a\na\na", "Vj:s/a/b/<CR>" => "b\n|b\na";
    ex_s_undo: "|a\na", ":%s/a/b/<CR>u" => "|a\na";
    ex_goto: "|a\nb\nc", ":3<CR>" => "a\nb\n|c";
    ex_d: "|a\nb\nc", ":2d<CR>" => "a\n|c";
    ex_d_range: "|a\nb\nc", ":1,2d<CR>" => "|c";
    ex_g_d: "|a\nx\nb\nx", ":g/x/d<CR>" => "a\n|b";
    ex_v_d: "|a\nx\nb\nx", ":v/x/d<CR>" => "x\n|x";
    ex_g_s: "|ax\nb\ncx", ":g/x/s/x/y/<CR>" => "ay\nb\n|cy";
    ex_normal: "|a\nb", ":%normal Ax<CR>" => "ax\nb|x";
    ex_shift: "|a\nb", ":%><CR>" => "    a\n    |b";
    ex_join: "|a\nb\nc", ":1,3j<CR>" => "|a b c";
    ex_noh: "|foo", "/foo<CR>:noh<CR>" => "|foo";
    ex_bad_pattern: "|abc", ":s/(/x/<CR>" => "|abc";
    ex_range_dot_plus: "|a\nb\nc", ":.,.+1d<CR>" => "|c";
    ex_range_mark: "|a\nb\nc", "jmajmbgg:'a,'bd<CR>" => "|a";

    reg_named: "|a\nb", "\"ayyj\"ap" => "a\nb\n|a";
    reg_append: "|a\nb", "\"ayyj\"Ayy\"ap" => "a\nb\n|a\nb";
    reg_numbered: "|a\nb\nc", "dddd\"1p" => "c\n|b";
    reg_numbered2: "|a\nb\nc", "dddd\"2p" => "c\n|a";
    reg_yank_zero: "|a\nb", "yyj\"0p" => "a\nb\n|a";
    reg_zero_survives_delete: "|a\nb", "yyjdd\"0p" => "a\n|a";
    reg_small_delete: "|ab cd", "x\"-p" => "b|a cd";
    reg_black_hole: "|ab", "yl\"_xp" => "b|a";
    reg_dot: "|a", "ifoo<Esc>\".p" => "foofo|oa";
    reg_slash: "|foo bar", "/bar<CR>0\"/P" => "ba|rfoo bar";

    mark_basic: "|a\nb\nc", "majjd'a" => "|";
    mark_backtick: "a|bc\ndef", "majj0`a" => "a|bc\ndef";
    mark_jump_back: "|a\nb\nc", "G''" => "|a\nb\nc";

    macro_basic: "|abc\nabc\nabc", "qaxjq@a" => "bc\nbc\n|abc";
    macro_count: "|abc\nabc\nabc", "qaxjq2@a" => "bc\nbc\n|bc";
    macro_repeat_last: "|abc\nabc\nabc", "qaxjq@a@@" => "bc\nbc\n|bc";
    macro_stops_on_failure: "|a\na\na", "qaxjq100@a" => "\n\n|";
    macro_recursive: "|1\n1\n1", "qaqqa<C-a>j@aq@a" => "2\n2\n|2";

    cmdline_edit: "|a", ":s/a/b/c<BS><CR>" => "|b";
    cmdline_esc: "|a", ":s/a/b/<Esc>" => "|a";
    cmdline_backspace_cancel: "|a", ":<BS>x" => "|";
}

#[test]
fn modes_and_messages() {
    let mut e = ed("|abc");
    assert_eq!(e.mode(), Mode::Normal);
    e.feed_keys("i");
    assert_eq!(e.mode(), Mode::Insert);
    e.feed_keys("<Esc>v");
    assert_eq!(e.mode(), Mode::Visual(VKind::Char));
    e.feed_keys("<Esc>:");
    assert_eq!(e.mode(), Mode::Cmdline(CmdlineKind::Ex));
    e.feed_keys("<Esc>");
    assert_eq!(e.mode(), Mode::Normal);
}

#[test]
fn quit_needs_bang_when_modified() {
    let mut e = ed("|abc");
    e.feed_keys("x:q<CR>");
    assert!(e.take_effects().is_empty());
    assert!(e.message().is_some_and(|m| m.error));
    e.feed_keys(":q!<CR>");
    assert_eq!(e.take_effects(), vec![Effect::Quit { force: true }]);
}

#[test]
fn quit_clean() {
    let mut e = ed("|abc");
    e.feed_keys(":q<CR>");
    assert_eq!(e.take_effects(), vec![Effect::Quit { force: false }]);
}

#[test]
fn unknown_ex_goes_to_host() {
    let mut e = ed("|abc");
    e.feed_keys(":lsp start<CR>");
    assert_eq!(e.take_effects(), vec![Effect::Ex("lsp start".into())]);
}

#[test]
fn visual_spans() {
    let mut e = ed("a|bcd\nefgh\nij");
    e.feed_keys("vj");
    assert_eq!(e.visual_span(0), Some((1, 5)));
    assert_eq!(e.visual_span(1), Some((0, 2)));
    assert_eq!(e.visual_span(2), None);
    e.feed_keys("<Esc>V");
    assert_eq!(e.visual_span(0), None);
    assert_eq!(e.visual_span(1), Some((0, 5)));
}

#[test]
fn search_highlight_matches() {
    let mut e = ed("|foo bar foo");
    e.feed_keys("/foo<CR>");
    assert_eq!(e.search_matches(0), vec![(0, 3), (8, 11)]);
    e.feed_keys(":noh<CR>");
    assert!(e.search_matches(0).is_empty());
}

#[test]
fn scrolloff_and_viewport() {
    let text: String = (0..100).map(|i| format!("line {i}\n")).collect();
    let mut e = Editor::from_text(text.trim_end());
    e.set_viewport(10, 80);
    e.feed_keys("G");
    assert_eq!(e.w().top, 90);
    e.feed_keys("gg");
    assert_eq!(e.w().top, 0);
    e.feed_keys("8j");
    assert_eq!(e.w().top, 3);
    e.feed_keys("<C-d>");
    assert_eq!(e.cursor_pos().line, 13);
    e.feed_keys("zz");
    assert_eq!(e.w().top, 8);
}

#[test]
fn hscroll() {
    let mut e = Editor::from_text(&"x".repeat(200));
    e.set_viewport(10, 40);
    e.feed_keys("$");
    assert_eq!(e.w().left, 160);
}

#[test]
fn undo_tree_nodes() {
    let mut e = ed("|abc");
    e.feed_keys("xu$x");
    let tree = e.doc().undo_tree();
    assert_eq!(tree.nodes.len(), 3);
    assert_eq!(tree.nodes[0].children, vec![1, 2]);
}

#[test]
fn modified_flag_follows_undo() {
    let mut e = ed("|abc");
    assert!(!e.doc().is_modified());
    e.feed_keys("x");
    assert!(e.doc().is_modified());
    e.feed_keys("u");
    assert!(!e.doc().is_modified());
}

#[test]
fn document_roundtrip() {
    let dir = std::env::temp_dir().join(format!("oxidy-core-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("a.txt");
    std::fs::write(&p, "one\r\ntwo\r\n").unwrap();
    let mut d = Document::open(&p).unwrap();
    assert_eq!(d.text.line_count(), 2);
    assert!(d.crlf && d.final_newline);
    d.insert(0, "x");
    d.save().unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"xone\r\ntwo\r\n");
    std::fs::write(&p, "no newline").unwrap();
    let d = Document::open(&p).unwrap();
    assert!(!d.final_newline);
    assert_eq!(d.to_file_string(), "no newline");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn write_command_saves() {
    let dir = std::env::temp_dir().join(format!("oxidy-core-test-w-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("b.txt");
    std::fs::write(&p, "hello\n").unwrap();
    let mut e = Editor::new();
    e.open(&p).unwrap();
    e.feed_keys("xx:w<CR>");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "llo\n");
    assert!(!e.doc().is_modified());
    // reading the file into a buffer is reported too, for the `open` hooks
    assert_eq!(e.take_effects(), vec![Effect::Opened(0), Effect::Saved(0)]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn opening_a_file_that_is_already_loaded_is_not_an_opening() {
    let dir = std::env::temp_dir().join(format!("oxidy-core-test-opened-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&a, "a\n").unwrap();
    std::fs::write(&b, "b\n").unwrap();
    let mut e = Editor::new();
    e.open(&a).unwrap();
    e.open(&b).unwrap();
    assert_eq!(e.take_effects(), vec![Effect::Opened(0), Effect::Opened(1)]);
    e.open(&a).unwrap();
    assert!(e.take_effects().is_empty(), "the buffer for a.txt was already there");
    e.feed_keys(":scratch<CR>");
    assert!(e.take_effects().is_empty(), "a scratch buffer has no file");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn changes_are_logged_for_the_host() {
    let mut e = ed("|abc\ndef");
    e.feed_keys("x");
    let ch = e.doc_mut().drain_changes();
    assert_eq!(ch.len(), 1);
    assert_eq!(ch[0].start, Pos::new(0, 0));
    assert_eq!(ch[0].removed, "a");
    assert_eq!(ch[0].inserted, "");
}

#[test]
fn parse_keys_notation() {
    let k = parse_keys("a<C-r><Esc><lt>");
    assert_eq!(k.len(), 4);
    assert!(k[1].is_ctrl('r'));
    assert_eq!(k[2].key, Key::Esc);
    assert_eq!(k[3].key, Key::Char('<'));
    assert_eq!(parse_keys("<nonsense>").len(), 10);
}


#[test]
fn undo_after_append_returns_to_the_insert_position() {
    let mut e = ed("    // foo bar foo");
    e.feed_keys("A bar<Esc>u");
    assert_eq!(e.cursor_pos().col, 17);
}

#[test]
fn undo_after_insert_at_cursor_keeps_the_column() {
    let mut e = ed("hello world");
    e.feed_keys("wixyz<Esc>u");
    assert_eq!(e.cursor_pos().col, 6);
}

#[test]
fn undo_after_open_line_returns_to_the_old_line() {
    let mut e = ed("one\ntwo");
    e.feed_keys("onew<Esc>u");
    assert_eq!(e.cursor_pos().line, 0);
}

#[test]
fn open_or_new_makes_an_empty_document_for_a_missing_file() {
    let dir = std::env::temp_dir().join(format!("oxidy-core-new-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("missing.txt");
    let mut e = ed("");
    e.open_or_new(path.to_str().unwrap()).unwrap();
    assert_eq!(e.text().to_string(), "");
    assert_eq!(e.doc().path.as_deref(), Some(path.as_path()));
    assert!(e.message().map(|m| m.text.contains("[New]")).unwrap_or(false));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn scroll_lines_moves_the_view_and_keeps_the_cursor_inside() {
    let body: String = (0..100).map(|i| format!("line {i}\n")).collect();
    let mut e = ed(&body);
    e.set_viewport(10, 40);
    e.scroll_lines(20);
    let top = e.w().top;
    assert!(top >= 15, "top was {top}");
    let c = e.cursor_pos().line;
    assert!(c >= top && c < top + 10, "cursor {c} outside {top}..{}", top + 10);
    e.scroll_lines(-1000);
    assert_eq!(e.w().top, 0);
}

#[test]
fn edit_refuses_to_leave_a_modified_buffer() {
    let mut e = ed("abc");
    e.feed_keys("x:e other.txt<Enter>");
    assert!(e.take_effects().is_empty());
    assert!(e.message().map(|m| m.error && m.text.starts_with("E37")).unwrap_or(false));
}

#[test]
fn edit_bang_opens_even_when_modified() {
    let mut e = ed("abc");
    e.feed_keys("x:e! other.txt<Enter>");
    assert_eq!(e.take_effects(), vec![Effect::Open("other.txt".to_string())]);
}

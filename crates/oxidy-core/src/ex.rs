//! Ex command line: ranges, `:s`, `:w`, `:q`, `:g`, `:normal` and friends.

use crate::cmd::*;
use crate::editor::*;
use crate::register::{Reg, RegKind};
use crate::search::{self, translate};
use crate::textobj::Region;
use regex::{Captures, RegexBuilder};

/// Split at the first unescaped delimiter. `\<delim>` becomes the bare delimiter.
fn split_delim(s: &str, delim: char) -> (String, &str) {
    let mut head = String::new();
    let mut it = s.char_indices();
    while let Some((i, c)) = it.next() {
        if c == '\\' {
            if let Some((_, n)) = it.next() {
                if n == delim {
                    head.push(n);
                } else {
                    head.push('\\');
                    head.push(n);
                }
            }
        } else if c == delim {
            return (head, &s[i + c.len_utf8()..]);
        } else {
            head.push(c);
        }
    }
    (head, "")
}

fn expand(rep: &str, caps: &Captures) -> String {
    let mut out = String::new();
    let mut it = rep.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '&' => out.push_str(caps.get(0).map(|m| m.as_str()).unwrap_or("")),
            '\\' => match it.next() {
                Some(d @ '0'..='9') => {
                    let i = d as usize - '0' as usize;
                    out.push_str(caps.get(i).map(|m| m.as_str()).unwrap_or(""));
                }
                Some('n') | Some('r') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => out.push('\\'),
            },
            _ => out.push(c),
        }
    }
    out
}

impl Editor {
    fn parse_addr<'a>(&self, s: &'a str) -> Result<Option<(usize, &'a str)>, String> {
        let s = s.trim_start();
        let t = self.text();
        let last = t.line_count() - 1;
        let cur = t.line_of(self.cursor());
        let mut rest = s;
        let mut base = match s.chars().next() {
            Some('.') => {
                rest = &s[1..];
                cur as isize
            }
            Some('$') => {
                rest = &s[1..];
                last as isize
            }
            Some('\'') => {
                let m = s.chars().nth(1).ok_or("E20: Mark not set")?;
                let idx = self.get_mark(m).ok_or("E20: Mark not set")?;
                rest = &s[1 + m.len_utf8()..];
                self.text().line_of(idx) as isize
            }
            Some(c) if c.is_ascii_digit() => {
                let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
                rest = &s[end..];
                s[..end].parse::<isize>().map_err(|_| "E16: Invalid range")? - 1
            }
            Some('+') | Some('-') => cur as isize,
            _ => return Ok(None),
        };
        loop {
            let r = rest.trim_start();
            let sign = match r.chars().next() {
                Some('+') => 1,
                Some('-') => -1,
                _ => break,
            };
            let digits_end = r[1..].find(|c: char| !c.is_ascii_digit()).map(|i| i + 1).unwrap_or(r.len());
            let n: isize = if digits_end == 1 { 1 } else { r[1..digits_end].parse().map_err(|_| "E16: Invalid range")? };
            base += sign * n;
            rest = &r[digits_end..];
        }
        Ok(Some((base.clamp(0, last as isize) as usize, rest)))
    }

    pub(crate) fn run_ex(&mut self, input: &str) {
        let line = input.trim().trim_start_matches(':').trim_start();
        if line.is_empty() {
            return;
        }
        self.last_ex = line.to_string();
        // `buffer-next` and the other long names stand for an Ex line
        let head_end = line.find(char::is_whitespace).unwrap_or(line.len());
        if let Some(n) = crate::leader::named(&line[..head_end]).filter(|n| n.line != &line[..head_end]) {
            let tail = line[head_end..].trim_start();
            let expanded = if tail.is_empty() { n.line.to_string() } else { format!("{} {}", n.line, tail) };
            return self.run_ex(&expanded);
        }
        // a command from a script goes to the host whole, whatever its name looks like
        let head = &line[..head_end];
        if self.script_names.contains(head) {
            self.effects.push_back(Effect::Ex(line.to_string()));
            return;
        }
        if self.run_registry_command(head, line[head_end..].trim_start()) {
            return;
        }
        let last_line = self.text().line_count() - 1;
        let cur_line = self.text().line_of(self.cursor());
        let mut rest = line;
        let mut range: Option<(usize, usize)> = None;
        if let Some(r) = rest.strip_prefix('%') {
            range = Some((0, last_line));
            rest = r;
        } else {
            match self.parse_addr(rest) {
                Err(e) => return self.error(e),
                Ok(Some((a, r))) => {
                    rest = r;
                    if let Some(r2) = rest.strip_prefix(',') {
                        match self.parse_addr(r2) {
                            Err(e) => return self.error(e),
                            Ok(Some((b, r3))) => {
                                range = Some((a, b));
                                rest = r3;
                            }
                            Ok(None) => {
                                range = Some((a, cur_line));
                                rest = r2;
                            }
                        }
                    } else {
                        range = Some((a, a));
                    }
                }
                Ok(None) => {}
            }
        }
        if let Some((a, b)) = range {
            if a > b {
                range = Some((b, a));
            }
        }
        let rest = rest.trim_start();
        let name_end = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
        let (name, args) = rest.split_at(name_end);
        let (bang, args) = match args.strip_prefix('!') {
            Some(a) => (true, a),
            None => (false, args),
        };
        let args = args.trim_start();
        let (first, last) = range.unwrap_or((cur_line, cur_line));
        match name {
            "" => {
                if args.starts_with('>') || args.starts_with('<') {
                    let indent = args.starts_with('>');
                    let n = args.chars().take_while(|c| *c == args.chars().next().unwrap()).count();
                    self.begin_ex_lines(first, last);
                    for l in first..=last.min(self.text().line_count() - 1) {
                        self.shift_line(l, indent, n);
                    }
                    let idx = self.text().first_non_blank(last.min(self.text().line_count() - 1));
                    self.set_cur(idx);
                } else if range.is_some() {
                    let idx = self.text().first_non_blank(last);
                    self.set_mark('\'', self.cursor());
                    self.set_cur(idx);
                    self.update_want();
                }
            }
            "w" | "write" | "up" | "update" => self.ex_write(args, false, bang),
            "wq" | "x" | "xit" | "exit" => self.ex_write(args, true, bang),
            "q" | "quit" => self.ex_quit(bang),
            "clo" | "close" => self.close_window(),
            "on" | "only" => self.only_window(),
            "sp" | "split" | "new" => {
                self.split_window(crate::layout::SplitDir::Stack);
                if !args.is_empty() {
                    self.effects.push_back(Effect::Open(args.to_string()));
                } else if name == "new" {
                    self.new_buffer();
                }
            }
            "vs" | "vsp" | "vsplit" | "vne" | "vnew" => {
                self.split_window(crate::layout::SplitDir::Side);
                if !args.is_empty() {
                    self.effects.push_back(Effect::Open(args.to_string()));
                } else if name.starts_with("vne") {
                    self.new_buffer();
                }
            }
            "winc" | "wincmd" => {
                if let Some(c) = args.chars().next() {
                    self.wincmd(c);
                }
            }
            "bn" | "bnext" => self.next_buffer(false),
            "bp" | "bprevious" | "bN" | "bNext" => self.next_buffer(true),
            "bd" | "bdelete" | "bw" | "bwipeout" => {
                let target = if args.is_empty() { Ok(self.w().doc) } else { self.find_buffer(args) };
                match target {
                    Ok(i) => self.delete_buffer(i, bang),
                    Err(e) => self.error(e),
                }
            }
            "b" | "buffer" => {
                if args.is_empty() {
                    self.start_cmdline(crate::editor::CmdlineKind::Ex, "buffer ");
                } else {
                    match self.find_buffer(args) {
                        Ok(i) => self.switch_buffer(i),
                        Err(e) => self.error(e),
                    }
                }
            }
            "ls" | "buffers" | "files" => {
                let text = self.buffer_list_text();
                self.set_message(text);
            }
            "ene" | "enew" => self.new_buffer(),
            "scratch" => self.scratch_buffer(),
            "undotree" | "UndotreeToggle" => self.show_undo_tree(),
            "oil" | "Oil" | "dir" => {
                let dir = if args.is_empty() {
                    match self.doc().kind.clone() {
                        crate::doc::DocKind::Oil { dir, .. } => dir,
                        _ => self.doc().path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf()).filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| self.tree.root.clone()),
                    }
                } else if std::path::Path::new(args).is_absolute() {
                    std::path::PathBuf::from(args)
                } else {
                    self.tree.root.join(args)
                };
                self.open_oil(&dir);
            }
            "cn" | "cnext" => self.next_location(false),
            "cp" | "cprev" | "cprevious" | "cN" => self.next_location(true),
            "recover" | "rec" => self.ex_recover(args),
            "cursors" | "cur" => self.ex_cursors(args),
            // exists only in debug builds, so the panic guard can be tested end to end
            #[cfg(debug_assertions)]
            "debugpanic" => panic!("debugpanic was asked for"),
            "diag" | "diagnostics" => self.show_diagnostics(),
            "dnext" | "dn" => self.goto_diagnostic(false),
            "dprev" | "dp" | "dprevious" => self.goto_diagnostic(true),
            "tree" | "NvimTreeToggle" => self.toggle_tree(),
            "fin" | "find" => self.ex_find(args),
            "qa" | "qall" | "quita" | "quitall" => {
                if !bang && self.docs.iter().any(|d| d.is_modified()) {
                    self.error("E37: No write since last change (add ! to override)");
                } else {
                    self.effects.push_back(Effect::Quit { force: true });
                }
            }
            "wa" | "wall" | "wqa" | "wqall" | "xa" | "xall" => {
                let mut ok = true;
                for i in 0..self.docs.len() {
                    if self.docs[i].path.is_some() && self.docs[i].is_modified() {
                        let saved = if bang { self.docs[i].save_force() } else { self.docs[i].save() };
                        match saved {
                            Ok(()) => {
                                // another buffer on this file is out of date now: look at once
                                self.disk_check = None;
                                self.effects.push_back(Effect::Saved(i));
                            }
                            Err(e) => {
                                ok = false;
                                let name = self.docs[i].name();
                                self.error(format!("{name}: {e}"));
                            }
                        }
                    }
                }
                if ok && name != "wa" && name != "wall" {
                    self.effects.push_back(Effect::Quit { force: true });
                }
            }
            "e" | "edit" if !bang && self.doc().is_modified() => {
                self.error("E37: No write since last change (add ! to override)");
            }
            "e" | "edit" => {
                if args.is_empty() {
                    self.reload_buffer();
                } else {
                    self.effects.push_back(Effect::Open(args.to_string()));
                }
            }
            "noh" | "nohl" | "nohlsearch" => self.search.highlight = false,
            "s" | "su" | "substitute" => self.ex_substitute(first, last, args),
            "d" | "de" | "delete" => {
                let reg = args.chars().next().filter(|c| !c.is_ascii_digit());
                self.begin_ex_lines(first, last);
                self.apply_op(Op::Delete, Region::Lines { first, last }, reg, 1);
            }
            "y" | "ya" | "yank" => {
                let reg = args.chars().next();
                self.apply_op(Op::Yank, Region::Lines { first, last }, reg, 1);
            }
            "j" | "join" => {
                self.set_cursor_pos(crate::text::Pos::new(first, 0));
                let last = if first == last { first + 1 } else { last };
                for _ in first..last {
                    let le = self.text().line_end(first);
                    let ns = self.text().line_start(first + 1);
                    if first + 1 >= self.text().line_count() {
                        break;
                    }
                    let next = self.text().line_string(first + 1);
                    let trimmed = next.trim_start();
                    let skip = next.chars().count() - trimmed.chars().count();
                    let cur = self.text().line_string(first);
                    let sep = if !trimmed.is_empty() && !cur.is_empty() && !cur.ends_with(' ') { " " } else { "" };
                    self.edit(le, ns + skip, sep);
                }
            }
            "u" | "undo" => {
                if let Some(c) = self.doc_mut().undo() {
                    self.set_cur(c);
                }
            }
            "red" | "redo" => {
                if let Some(c) = self.doc_mut().redo() {
                    self.set_cur(c);
                }
            }
            "set" | "se" => self.ex_set(args),
            "g" | "global" | "v" | "vglobal" => {
                let invert = bang || name.starts_with('v');
                let (a, b) = range.unwrap_or((0, last_line));
                self.ex_global(a, b, args, invert);
            }
            "norm" | "normal" => {
                let keys = args.to_string();
                for l in first..=last {
                    if l >= self.text().line_count() {
                        break;
                    }
                    self.set_cursor_pos(crate::text::Pos::new(l, 0));
                    self.feed_keys(&keys);
                    if self.mode != Mode::Normal {
                        self.feed_key(crate::key::KeyEvent::new(crate::key::Key::Esc));
                    }
                }
            }
            _ => self.effects.push_back(Effect::Ex(line.to_string())),
        }
    }

    fn begin_ex_lines(&mut self, first: usize, _last: usize) {
        let idx = self.text().line_start(first);
        self.set_cur(idx);
    }

    fn ex_write(&mut self, args: &str, quit: bool, bang: bool) {
        let di = self.w().doc;
        if matches!(self.docs[di].kind, crate::doc::DocKind::Oil { .. }) {
            self.apply_oil(bang);
            return;
        }
        // a language server serves this file and the language asks for formatting before a write:
        // the host formats, then calls `finish_format_save`
        if args.is_empty()
            && self.assist
            && self.fmt_wait.is_none()
            && self.format_on_save_of(di)
            && matches!(self.docs[di].kind, crate::doc::DocKind::File)
            && self.docs[di].path.is_some()
            && !self.docs[di].readonly
        {
            self.fmt_wait = Some((di, quit, bang, self.docs[di].path.clone()));
            self.effects.push_back(Effect::Ex("formatsave".to_string()));
            self.set_message("formatting before the write...");
            return;
        }
        self.write_doc(di, args, quit, bang);
    }

    /// True while a write waits for the host to format the buffer.
    pub fn format_waiting(&self) -> bool {
        self.fmt_wait.is_some()
    }

    /// The buffer whose write waits for the host to format it.
    pub fn format_waiting_doc(&self) -> Option<usize> {
        self.fmt_wait.as_ref().map(|w| w.0)
    }

    /// The host is done formatting, or gave up: the write that waited goes ahead. It writes the
    /// buffer it was asked for, even if the window shows another one by now. When that buffer is
    /// gone, nothing is written.
    pub fn finish_format_save(&mut self) {
        let Some((di, quit, bang, path)) = self.fmt_wait.take() else { return };
        // buffers can be closed while the host formats; a different buffer in that place is not written
        if di < self.docs.len() && self.docs[di].path == path {
            self.write_doc(di, "", quit, bang);
        }
    }

    fn write_doc(&mut self, di: usize, args: &str, quit: bool, bang: bool) {
        if !matches!(self.docs[di].kind, crate::doc::DocKind::File) && self.docs[di].path.is_none() && args.is_empty() {
            self.error("E382: Cannot write, buffer is not a file");
            return;
        }
        let result = match (args.is_empty(), bang) {
            (true, false) => self.docs[di].save(),
            (true, true) => self.docs[di].save_force(),
            (false, _) => self.docs[di].save_as(args, bang),
        };
        match result {
            Ok(()) => {
                let d = &self.docs[di];
                let lines = d.text.line_count();
                let bytes = d.to_file_bytes().map(|b| b.len()).unwrap_or(0);
                let msg = format!("\"{}\" {}L, {}B written", d.name(), lines, bytes);
                self.set_message(msg);
                // another buffer on this file is out of date now: the next frame looks at the
                // disk instead of waiting out the rest of the second
                self.disk_check = None;
                self.effects.push_back(Effect::Saved(di));
                if quit {
                    self.effects.push_back(Effect::Quit { force: bang });
                }
            }
            Err(e) => self.error(e.to_string()),
        }
    }

    /// `:set fenc=...`: how the buffer is written from now on. The file changes on the next write.
    fn set_file_encoding(&mut self, name: &str) {
        let Some(enc) = crate::fileio::Encoding::parse(name) else {
            self.error(format!("E474: Invalid argument: fileencoding={name}"));
            return;
        };
        let d = self.doc_mut();
        if d.protect.is_some() {
            self.error("E45: this buffer is read-only because the file cannot be written back unchanged");
            return;
        }
        if d.enc != enc {
            d.enc = enc;
            d.mark_modified();
        }
        self.set_message(format!("fileencoding={}", enc.name()));
    }

    /// `:set ff=unix|dos`: the line break the file is written with from now on.
    fn set_file_format(&mut self, name: &str) {
        let dos = match name {
            "dos" => true,
            "unix" => false,
            _ => {
                self.error(format!("E474: Invalid argument: fileformat={name}"));
                return;
            }
        };
        let d = self.doc_mut();
        if d.crlf == dos {
            return;
        }
        if dos && (0..d.text.line_count()).any(|l| d.text.line_string(l).ends_with('\r')) {
            self.error("E474: some lines already end with ^M; remove them first (:%s/\\r$//)");
            return;
        }
        d.crlf = dos;
        d.mark_modified();
        self.set_message(format!("fileformat={name}"));
    }

    fn ex_quit(&mut self, bang: bool) {
        let doc = self.w().doc;
        let shown_elsewhere = self.wins.iter().enumerate().any(|(i, w)| i != self.active && w.doc == doc);
        if !bang && self.doc().is_modified() && !shown_elsewhere {
            self.error("E37: No write since last change (add ! to override)");
        } else if self.wins.len() > 1 {
            self.close_window();
        } else {
            self.effects.push_back(Effect::Quit { force: bang });
        }
    }

    fn ex_set(&mut self, args: &str) {
        for opt in args.split_whitespace() {
            let (name, val) = match opt.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (opt, None),
            };
            let num = val.and_then(|v| v.parse::<usize>().ok());
            let (toggle, name) = match name.strip_suffix('!') {
                Some(n) => (true, n),
                None => (false, name),
            };
            let (neg, name) = match name.strip_prefix("no") {
                Some(n) => (true, n),
                _ => (false, name),
            };
            let flip = |cur: bool| if toggle { !cur } else { !neg };
            match (name, val) {
                ("fileencoding" | "fenc", Some(v)) => {
                    self.set_file_encoding(v);
                    continue;
                }
                ("fileformat" | "ff", Some(v)) => {
                    self.set_file_format(v);
                    continue;
                }
                ("clipboard" | "cb", Some(v)) => {
                    self.opts.clipboard = v.split(',').any(|w| matches!(w, "unnamed" | "unnamedplus"));
                    continue;
                }
                ("bomb", None) => {
                    let d = self.doc();
                    let now = d.enc == crate::fileio::Encoding::Utf8Bom;
                    let want = flip(now);
                    if want != now {
                        match d.enc {
                            crate::fileio::Encoding::Utf8 | crate::fileio::Encoding::Utf8Bom => {
                                self.set_file_encoding(if want { "utf-8-bom" } else { "utf-8" });
                            }
                            _ => self.error("E474: 'bomb' only applies to UTF-8; the other encodings write their own mark"),
                        }
                    }
                    continue;
                }
                _ => {}
            }
            // these four also stick to the buffer, so a language's setting does not win over them
            let di = self.w().doc;
            let (eff_et, eff_ai) = (self.expand_tab(), self.autoindent());
            let o = &mut self.opts;
            let l = &mut self.docs[di].local;
            match (name, num) {
                ("tabstop" | "ts", Some(n)) => {
                    o.tab_width = n.max(1);
                    l.tab_width = Some(n.max(1));
                }
                ("shiftwidth" | "sw", Some(n)) => {
                    o.shift_width = n.max(1);
                    l.shift_width = Some(n.max(1));
                }
                ("scrolloff" | "so", Some(n)) => o.scrolloff = n,
                ("expandtab" | "et", None) => {
                    let v = flip(eff_et);
                    o.expand_tab = v;
                    l.expand_tab = Some(v);
                }
                ("ignorecase" | "ic", None) => o.ignorecase = flip(o.ignorecase),
                ("smartcase" | "scs", None) => o.smartcase = flip(o.smartcase),
                ("autoindent" | "ai", None) => {
                    let v = flip(eff_ai);
                    o.autoindent = v;
                    l.autoindent = Some(v);
                }
                ("wrapscan" | "ws", None) => o.wrapscan = flip(o.wrapscan),
                ("number" | "nu", None) => o.number = flip(o.number),
                ("relativenumber" | "rnu", None) => o.relative_number = flip(o.relative_number),
                ("hlsearch" | "hls", None) => {
                    let on = flip(self.search.highlight);
                    self.search.highlight = on;
                }
                _ => {
                    self.effects.push_back(Effect::Ex(format!("set {opt}")));
                }
            }
            if matches!(name, "number" | "nu" | "relativenumber" | "rnu") {
                self.relayout();
            }
        }
    }

    fn ex_substitute(&mut self, first: usize, last: usize, args: &str) {
        let Some(delim) = args.chars().next() else {
            return self.error("E35: No previous regular expression");
        };
        if delim.is_alphanumeric() || delim == ' ' || delim == '\\' || delim == '"' || delim == '|' {
            return self.error("E146: Regular expressions can't be delimited by letters");
        }
        let body = &args[delim.len_utf8()..];
        let (pat, rest) = split_delim(body, delim);
        let (rep, flags) = split_delim(rest, delim);
        let pat = if pat.is_empty() { self.search.pattern.clone() } else { pat };
        if pat.is_empty() {
            return self.error("E35: No previous regular expression");
        }
        let global = flags.contains('g');
        let mut ci = self.opts.ignorecase && !(self.opts.smartcase && pat.chars().any(|c| c.is_uppercase()));
        if flags.contains('i') {
            ci = true;
        }
        if flags.contains('I') {
            ci = false;
        }
        let re = match RegexBuilder::new(&translate(&pat)).case_insensitive(ci).build() {
            Ok(r) => r,
            Err(e) => return self.error(format!("E486: Invalid pattern: {e}")),
        };
        let ic = self.opts.ignorecase;
        let scs = self.opts.smartcase;
        let _ = self.search.set(&pat, true, ic, scs);
        let (mut total, mut changed_lines) = (0usize, 0usize);
        let mut last_changed = None;
        for line in (first..=last.min(self.text().line_count() - 1)).rev() {
            let t = self.text();
            let s = t.line_string(line);
            let (ls, len) = (t.line_start(line), t.line_len(line));
            let mut out = String::new();
            let mut at = 0;
            let mut n = 0;
            for caps in re.captures_iter(&s) {
                let m = caps.get(0).unwrap();
                out.push_str(&s[at..m.start()]);
                out.push_str(&expand(&rep, &caps));
                at = m.end();
                n += 1;
                if !global {
                    break;
                }
            }
            if n > 0 {
                out.push_str(&s[at..]);
                total += n;
                changed_lines += 1;
                if last_changed.is_none() {
                    last_changed = Some(line);
                }
                if flags.contains('n') {
                    continue;
                }
                self.edit(ls, ls + len, &out);
            }
        }
        match last_changed {
            Some(l) => {
                if !flags.contains('n') {
                    let idx = self.text().first_non_blank(l);
                    self.set_cur(idx);
                }
                let plural = |n: usize, w: &str| if n == 1 { format!("{n} {w}") } else { format!("{n} {w}s") };
                self.set_message(format!("{} on {}", plural(total, "substitution"), plural(changed_lines, "line")));
            }
            None => self.error(format!("E486: Pattern not found: {pat}")),
        }
    }

    fn ex_global(&mut self, first: usize, last: usize, args: &str, invert: bool) {
        let Some(delim) = args.chars().next() else { return };
        let (pat, cmd) = split_delim(&args[delim.len_utf8()..], delim);
        let cmd = if cmd.trim().is_empty() { "p".to_string() } else { cmd.to_string() };
        let ic = self.opts.ignorecase;
        let scs = self.opts.smartcase;
        let re = match search::build(&pat, ic, scs) {
            Ok(r) => r,
            Err(e) => return self.error(e),
        };
        let mut lines: Vec<usize> = (first..=last.min(self.text().line_count() - 1))
            .filter(|l| re.is_match(&self.text().line_string(*l)) != invert)
            .collect();
        if lines.is_empty() {
            return self.error(format!("E486: Pattern not found: {pat}"));
        }
        let _ = self.search.set(&pat, true, ic, scs);
        for i in 0..lines.len() {
            let line = lines[i];
            if line >= self.text().line_count() {
                break;
            }
            let before = self.text().line_count() as isize;
            self.set_cursor_pos(crate::text::Pos::new(line, 0));
            if cmd.trim() != "p" {
                self.run_ex(&cmd);
            }
            let delta = self.text().line_count() as isize - before;
            if delta != 0 {
                for l in lines.iter_mut().skip(i + 1) {
                    if *l > line {
                        *l = (*l as isize + delta).max(0) as usize;
                    }
                }
            }
        }
    }
}

#[allow(dead_code)]
fn _unused(_: Reg, _: RegKind) {}

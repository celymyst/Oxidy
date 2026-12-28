//! What the editor can be asked to do, by name: every command with a description, the keys with
//! a description, and the views that list them (`:commands`, `:help`, `:keys`,
//! `:describe-command`, `:describe-key`).

use crate::doc::OutKind;
use crate::editor::{CmdlineKind, Editor};
use crate::key::{parse_keys, Key, KeyEvent};
use crate::leader::{self, Kind};

/// Where a command is implemented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmdSource {
    /// The editing core.
    Core,
    /// The host program around the core: git, grep, language servers.
    Host,
    /// A script from the config.
    Script,
}

impl CmdSource {
    pub fn label(self) -> &'static str {
        match self {
            CmdSource::Core => "built in",
            CmdSource::Host => "built in, needs the host program",
            CmdSource::Script => "from your config",
        }
    }
}

/// One command as the lists show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmdInfo {
    pub name: String,
    pub aliases: Vec<String>,
    /// How the arguments read, like `[file]`. Empty when it takes none.
    pub args: String,
    pub doc: String,
    /// The keys that reach it, like `SPC f s`.
    pub keys: String,
    pub source: CmdSource,
}

impl CmdInfo {
    pub fn new(name: &str, args: &str, doc: &str, source: CmdSource) -> Self {
        CmdInfo { name: name.to_string(), aliases: Vec::new(), args: args.to_string(), doc: doc.to_string(), keys: String::new(), source }
    }
}

/// An Ex command the core runs, with every name it answers to. The first name is the one
/// shown.
pub struct ExDoc {
    pub names: &'static [&'static str],
    pub args: &'static str,
    pub doc: &'static str,
}

const fn ex(names: &'static [&'static str], args: &'static str, doc: &'static str) -> ExDoc {
    ExDoc { names, args, doc }
}

/// Every Ex command the core handles itself. A test compares this list with the names in
/// `ex.rs`, so a command cannot be added there without being described here.
pub static EX_COMMANDS: &[ExDoc] = &[
    ex(&["w", "write", "up", "update"], "[file]", "Write the buffer to its file, or to the file named. Add ! to write past a warning"),
    ex(&["wq", "x", "xit", "exit"], "[file]", "Write the buffer and close the window"),
    ex(&["q", "quit"], "", "Close the window; the last one leaves the editor. Add ! to drop unsaved changes"),
    ex(&["qa", "qall", "quita", "quitall"], "", "Leave the editor. Add ! to drop unsaved changes"),
    ex(&["wa", "wall", "wqa", "wqall", "xa", "xall"], "", "Write every modified buffer; the wq and x forms then leave the editor"),
    ex(&["clo", "close"], "", "Close the current window"),
    ex(&["on", "only"], "", "Close every window except this one"),
    ex(&["sp", "split", "new"], "[file]", "Split the window with one above the other; new also starts an empty buffer"),
    ex(&["vs", "vsp", "vsplit", "vne", "vnew"], "[file]", "Split the window side by side; vnew also starts an empty buffer"),
    ex(&["winc", "wincmd"], "{key}", "Run a window command: s v c o w W h j k l ="),
    ex(&["bn", "bnext"], "", "Go to the next buffer"),
    ex(&["bp", "bprevious", "bN", "bNext"], "", "Go to the previous buffer"),
    ex(&["bd", "bdelete", "bw", "bwipeout"], "[buffer]", "Close a buffer, the current one by default. Add ! to drop unsaved changes"),
    ex(&["b", "buffer"], "{name or number}", "Switch to a buffer"),
    ex(&["ls", "buffers", "files"], "", "List the open buffers"),
    ex(&["ene", "enew"], "", "Start an empty buffer"),
    ex(&["scratch"], "", "Open the *scratch* buffer, which is not tied to a file"),
    ex(&["e", "edit"], "[file]", "Open a file; with no name, read the current one again from disk. Add ! to drop unsaved changes"),
    ex(&["fin", "find"], "{name}", "Find a file in the project by part of its name and open it"),
    ex(&["oil", "Oil", "dir"], "[directory]", "Show a directory as text you can edit; write it with :w to rename, delete or create files"),
    ex(&["tree", "NvimTreeToggle"], "", "Show, focus or hide the file tree"),
    ex(&["undotree", "UndotreeToggle"], "", "Show the undo tree of this buffer; Enter goes to the state on a line"),
    ex(&["recover", "rec"], "[number]", "List the buffers saved by the recovery journal, or restore one"),
    ex(&["cn", "cnext"], "", "Go to the next location in the output list"),
    ex(&["cp", "cprev", "cprevious", "cN"], "", "Go to the previous location in the output list"),
    ex(&["diag", "diagnostics"], "", "List the diagnostics of this buffer"),
    ex(&["dnext", "dn"], "", "Jump to the next diagnostic"),
    ex(&["dprev", "dp", "dprevious"], "", "Jump to the previous diagnostic"),
    ex(&["cursors", "cur"], "[all|word|clear]", "Work with several cursors"),
    ex(&["noh", "nohl", "nohlsearch"], "", "Stop highlighting the last search"),
    ex(&["s", "su", "substitute"], "/pattern/text/[flags]", "Replace matches of a pattern in the lines of the range"),
    ex(&["g", "global", "v", "vglobal"], "/pattern/command", "Run a command on every line that matches; v (or g!) on those that do not"),
    ex(&["norm", "normal"], "{keys}", "Type keys as in Normal mode on each line of the range"),
    ex(&["d", "de", "delete"], "[register]", "Delete the lines of the range"),
    ex(&["y", "ya", "yank"], "[register]", "Copy the lines of the range"),
    ex(&["j", "join"], "", "Join the lines of the range"),
    ex(&["u", "undo"], "", "Undo the last change"),
    ex(&["red", "redo"], "", "Redo the change that was undone"),
    ex(&["set", "se"], "{option}", "Set an option for this buffer, like :set tabstop=2"),
    ex(&["commands"], "", "List every command with its description; Enter on a line runs it"),
    ex(&["describe-command"], "{name}", "Show what a command does, its arguments and the keys that reach it"),
    ex(&["describe-key"], "[n|v|i]", "Press a key, or a few, and see what it does. Esc stops"),
    ex(&["keys"], "", "List the keys with a description"),
    ex(&["help"], "[topic]", "Open the help view, or describe a command or key by name"),
    ex(&["debugpanic"], "", "Debug builds only: fail on purpose, to test the crash protection"),
];

/// A key or a short key sequence, and what it does. `mode` is `n` (Normal), `v` (Visual) or
/// `i` (Insert); a Visual-mode lookup also finds the Normal-mode keys that Visual mode shares.
pub struct KeyDoc {
    pub mode: &'static str,
    pub keys: &'static str,
    pub doc: &'static str,
}

const fn k(mode: &'static str, keys: &'static str, doc: &'static str) -> KeyDoc {
    KeyDoc { mode, keys, doc }
}

pub static KEY_DOCS: &[KeyDoc] = &[
    // moving
    k("n", "h", "Move left"),
    k("n", "j", "Move down"),
    k("n", "k", "Move up"),
    k("n", "l", "Move right"),
    k("n", "0", "Go to the start of the line"),
    k("n", "^", "Go to the first character that is not a blank"),
    k("n", "$", "Go to the end of the line"),
    k("n", "|", "Go to a column; 40| goes to column 40"),
    k("n", "w", "Go to the start of the next word"),
    k("n", "W", "Go to the start of the next WORD, which has no blanks inside"),
    k("n", "b", "Go to the start of the previous word"),
    k("n", "B", "Go to the start of the previous WORD"),
    k("n", "e", "Go to the end of the word"),
    k("n", "E", "Go to the end of the WORD"),
    k("n", "ge", "Go to the end of the previous word"),
    k("n", "gE", "Go to the end of the previous WORD"),
    k("n", "g_", "Go to the last character that is not a blank"),
    k("n", "gg", "Go to the first line, or to the line given as a count"),
    k("n", "G", "Go to the last line, or to the line given as a count"),
    k("n", "gj", "Move down one line"),
    k("n", "gk", "Move up one line"),
    k("n", "{", "Go to the start of the paragraph"),
    k("n", "}", "Go to the end of the paragraph"),
    k("n", "%", "Go to the matching bracket"),
    k("n", "H", "Go to the top line of the window"),
    k("n", "M", "Go to the middle line of the window"),
    k("n", "L", "Go to the bottom line of the window"),
    k("n", "f", "Go to the next occurrence of a character on the line; f then the character"),
    k("n", "F", "Go to the previous occurrence of a character on the line"),
    k("n", "t", "Go just before the next occurrence of a character on the line"),
    k("n", "T", "Go just after the previous occurrence of a character on the line"),
    k("n", ";", "Repeat the last f, F, t or T"),
    k("n", ",", "Repeat the last f, F, t or T the other way"),
    k("n", "+", "Go to the first non-blank character of the next line"),
    k("n", "-", "Go to the first non-blank character of the previous line"),
    k("n", "_", "Go to the first non-blank character of this line, or a line below with a count"),
    k("n", "'", "Go to the line of a mark; ' then the mark"),
    k("n", "`", "Go to the exact place of a mark; ` then the mark"),
    k("n", "<C-d>", "Scroll half a screen down"),
    k("n", "<C-u>", "Scroll half a screen up"),
    k("n", "<C-f>", "Scroll a screen down"),
    k("n", "<C-b>", "Scroll a screen up"),
    k("n", "<C-e>", "Scroll one line down without moving the cursor"),
    k("n", "<C-y>", "Scroll one line up without moving the cursor"),
    k("n", "zz", "Put the cursor line in the middle of the window"),
    k("n", "zt", "Put the cursor line at the top of the window"),
    k("n", "zb", "Put the cursor line at the bottom of the window"),
    // searching
    k("n", "/", "Search forward; type the pattern, then Enter"),
    k("n", "?", "Search backward"),
    k("n", "n", "Go to the next match of the last search"),
    k("n", "N", "Go to the previous match of the last search"),
    k("n", "*", "Search forward for the word under the cursor, as a whole word"),
    k("n", "#", "Search backward for the word under the cursor, as a whole word"),
    k("n", "g*", "Search forward for the word under the cursor, also inside longer words"),
    k("n", "g#", "Search backward for the word under the cursor, also inside longer words"),
    // operators
    k("n", "d", "Delete; follow with a motion or text object, like dw or di("),
    k("n", "dd", "Delete the line"),
    k("n", "c", "Delete and start Insert mode; follow with a motion or text object"),
    k("n", "cc", "Change the whole line"),
    k("n", "y", "Copy; follow with a motion or text object"),
    k("n", "yy", "Copy the line"),
    k("n", ">", "Indent; follow with a motion"),
    k("n", ">>", "Indent the line"),
    k("n", "<", "Remove one indent; follow with a motion"),
    k("n", "<<", "Remove one indent from the line"),
    k("n", "gu", "Make lowercase; follow with a motion"),
    k("n", "guu", "Make the line lowercase"),
    k("n", "gU", "Make uppercase; follow with a motion"),
    k("n", "gUU", "Make the line uppercase"),
    k("n", "g~", "Switch case; follow with a motion"),
    k("n", "g~~", "Switch case on the line"),
    k("n", "x", "Delete the character under the cursor"),
    k("n", "X", "Delete the character before the cursor"),
    k("n", "D", "Delete to the end of the line"),
    k("n", "C", "Change to the end of the line"),
    k("n", "s", "Delete the character under the cursor and start Insert mode"),
    k("n", "S", "Change the whole line"),
    k("n", "Y", "Copy the line"),
    k("n", "r", "Replace the character under the cursor with the next one typed"),
    k("n", "~", "Switch the case of the character under the cursor"),
    k("n", "J", "Join the line below onto this one, with a space"),
    k("n", "gJ", "Join the line below onto this one, with no space"),
    k("n", "p", "Paste after the cursor"),
    k("n", "P", "Paste before the cursor"),
    k("n", "gp", "Paste after the cursor and leave the cursor after the pasted text"),
    k("n", "gP", "Paste before the cursor and leave the cursor after the pasted text"),
    k("n", "u", "Undo"),
    k("n", "<C-r>", "Redo"),
    k("n", "g-", "Go back in time through the undo history"),
    k("n", "g+", "Go forward in time through the undo history"),
    k("n", ".", "Repeat the last change"),
    k("n", "<C-a>", "Add one, or the count, to the number at or after the cursor"),
    k("n", "<C-x>", "Subtract one, or the count, from the number at or after the cursor"),
    k("n", "\"", "Choose a register for the next delete, copy or paste; \" then the register"),
    // inserting
    k("n", "i", "Insert before the cursor"),
    k("n", "a", "Insert after the cursor"),
    k("n", "I", "Insert at the start of the line, after the indent"),
    k("n", "A", "Insert at the end of the line"),
    k("n", "gI", "Insert at the first column"),
    k("n", "o", "Open a new line below and insert there"),
    k("n", "O", "Open a new line above and insert there"),
    k("n", "gi", "Insert where Insert mode stopped last time"),
    k("n", "R", "Replace characters as you type"),
    // visual
    k("n", "v", "Start selecting characters"),
    k("n", "V", "Start selecting whole lines"),
    k("n", "<C-v>", "Start selecting a block of columns"),
    k("n", "gv", "Select the last selection again"),
    k("v", "o", "Move to the other end of the selection"),
    k("v", "O", "Move to the other corner of a block selection"),
    k("v", "I", "In a block selection, insert before the block on every line"),
    k("v", "A", "In a block selection, append after the block on every line"),
    k("v", "u", "Make the selection lowercase"),
    k("v", "U", "Make the selection uppercase"),
    k("v", "~", "Switch the case of the selection"),
    k("v", "<Esc>", "Leave Visual mode"),
    // macros and marks
    k("n", "q", "Record a macro into a register; q then the register, and q again to stop"),
    k("n", "@", "Play a macro; @ then the register, @@ plays the last one again"),
    k("n", "m", "Set a mark; m then a letter"),
    // other
    k("n", ":", "Start an Ex command"),
    k("n", "K", "Show what the language server says about the word under the cursor"),
    k("n", "gd", "Go to the definition, with a language server"),
    k("n", "ZZ", "Write the buffer and close the window"),
    k("n", "ZQ", "Close the window and drop unsaved changes"),
    k("n", "<C-w>", "Window commands: <C-w>s split, v vsplit, w next window, h j k l move, c close, o only"),
    k("n", "]b", "Go to the next buffer"),
    k("n", "[b", "Go to the previous buffer"),
    k("n", "]q", "Go to the next location in the output list"),
    k("n", "[q", "Go to the previous location in the output list"),
    k("n", "]d", "Jump to the next diagnostic"),
    k("n", "[d", "Jump to the previous diagnostic"),
    k("n", "<A-x>", "Start an Ex command, as M-x does in Emacs; command names complete as you type"),
    // text objects, after an operator or in Visual mode
    k("n", "iw", "Text object: the word, without the blanks around it"),
    k("n", "aw", "Text object: the word and the blanks after it"),
    k("n", "ip", "Text object: the paragraph"),
    k("n", "i(", "Text object: inside round brackets; also ib"),
    k("n", "i{", "Text object: inside curly brackets; also iB"),
    k("n", "i[", "Text object: inside square brackets"),
    k("n", "i<", "Text object: inside angle brackets"),
    k("n", "i\"", "Text object: inside double quotes; ' and ` work too"),
    k("n", "it", "Text object: inside an HTML or XML tag"),
    k("n", "is", "Text object: the sentence"),
    // insert mode
    k("i", "<Esc>", "Leave Insert mode"),
    k("i", "<C-c>", "Leave Insert mode"),
    k("i", "<C-[>", "Leave Insert mode"),
    k("i", "<C-w>", "Delete the word before the cursor"),
    k("i", "<C-u>", "Delete everything before the cursor on this line"),
    k("i", "<C-h>", "Delete the character before the cursor"),
    k("i", "<C-j>", "Start a new line"),
    k("i", "<C-r>", "Insert the text of a register; <C-r> then the register"),
    k("i", "<C-o>", "Run one Normal-mode command, then return to Insert mode"),
    k("i", "<C-t>", "Indent the line"),
    k("i", "<C-d>", "Remove one indent from the line"),
];

/// What the keys of the file tree do while it has the focus.
pub static TREE_KEYS: &[(&str, &str)] = &[
    ("j", "Move down"),
    ("<Down>", "Move down"),
    ("k", "Move up"),
    ("<Up>", "Move up"),
    ("gg", "Go to the first entry"),
    ("<Home>", "Go to the first entry"),
    ("G", "Go to the last entry"),
    ("<End>", "Go to the last entry"),
    ("<C-d>", "Move ten entries down"),
    ("<C-u>", "Move ten entries up"),
    ("h", "Close the folder, or go to the folder above a file"),
    ("<Left>", "Close the folder, or go to the folder above a file"),
    ("l", "Open the folder, or open the file"),
    ("<Right>", "Open the folder, or open the file"),
    ("<CR>", "Open the file, or open or close the folder"),
    ("o", "Open the file, or open or close the folder"),
    ("r", "Read the folders again"),
    ("q", "Leave the tree"),
    ("<Esc>", "Leave the tree"),
    ("<Tab>", "Leave the tree"),
];

/// What the keys of the built-in views do.
fn view_key_docs(kind: &crate::doc::DocKind) -> &'static [(&'static str, &'static str)] {
    use crate::doc::DocKind;
    match kind {
        DocKind::File => &[],
        DocKind::Output(OutKind::Plain) => &[("r", "Run the command that made this view again"), ("q", "Close the view")],
        DocKind::Output(OutKind::Commands) => &[
            ("<CR>", "Run the command on this line, or start it on the command line when it needs arguments"),
            ("q", "Close the view"),
        ],
        DocKind::Output(OutKind::Locations) => &[("<CR>", "Go to the location on this line"), ("r", "Run the command again"), ("q", "Close the view")],
        DocKind::Output(OutKind::GitStatus) => &[("<CR>", "Open the file on this line"), ("r", "Run the command again"), ("q", "Close the view")],
        DocKind::Output(OutKind::Branches) => &[("<CR>", "Switch to the branch on this line"), ("r", "Run the command again"), ("q", "Close the view")],
        DocKind::Output(OutKind::Actions) => &[("<CR>", "Apply the code action on this line"), ("q", "Close the view")],
        DocKind::Output(OutKind::Recover) => &[("<CR>", "Restore the buffer on this line"), ("q", "Close the view")],
        DocKind::UndoTree { .. } => &[("<CR>", "Go to the state on this line"), ("q", "Close the view")],
        DocKind::Oil { .. } => &[("<CR>", "Open the file or directory on this line"), ("-", "Go to the parent directory")],
    }
}

/// How a key shows in a message.
pub fn show_key(ev: &KeyEvent) -> String {
    let base = match ev.key {
        Key::Char(' ') => "SPC".to_string(),
        Key::Char(c) => c.to_string(),
        Key::Enter => "RET".to_string(),
        Key::Esc => "ESC".to_string(),
        Key::Tab => "TAB".to_string(),
        Key::Backspace => "BS".to_string(),
        Key::Left => "<left>".to_string(),
        Key::Right => "<right>".to_string(),
        Key::Up => "<up>".to_string(),
        Key::Down => "<down>".to_string(),
        Key::Home => "<home>".to_string(),
        Key::End => "<end>".to_string(),
        Key::PageUp => "<pgup>".to_string(),
        Key::PageDown => "<pgdn>".to_string(),
        Key::Delete => "<del>".to_string(),
        Key::Insert => "<ins>".to_string(),
        Key::F(n) => format!("<f{n}>"),
        Key::Unknown => "?".to_string(),
    };
    let mut out = String::new();
    if ev.mods.ctrl {
        out.push_str("C-");
    }
    if ev.mods.alt {
        out.push_str("M-");
    }
    out.push_str(&base);
    out
}

fn show_keys(keys: &[KeyEvent]) -> String {
    keys.iter().map(show_key).collect::<Vec<_>>().join(" ")
}

/// The word `text` starts with: the command name on a line of the command list.
fn first_word(line: &str) -> &str {
    line.split_whitespace().next().unwrap_or("").trim_end_matches(',')
}

enum Lookup {
    /// A description, and whether longer keys that start the same way exist.
    Found(String, bool),
    More,
    Nothing,
}

/// Adds `c` to `list`, or merges it into the entry that already has that name or alias: the keys
/// are kept, and with `replace` the source, arguments and description come from `c`.
fn merge_command(list: &mut Vec<CmdInfo>, c: CmdInfo, replace: bool) {
    match list.iter_mut().find(|e| e.name == c.name || e.aliases.contains(&c.name)) {
        Some(e) => {
            if e.keys.is_empty() {
                e.keys = c.keys;
            }
            if replace {
                e.source = c.source;
                e.args = c.args;
                if !c.doc.is_empty() {
                    e.doc = c.doc;
                }
            }
        }
        None => list.push(c),
    }
}

impl Editor {
    /// Every command, as the lists and the completion show them: the core's Ex commands, the
    /// named commands, then what the host and the config added.
    pub fn all_commands(&self) -> Vec<CmdInfo> {
        let mut v: Vec<CmdInfo> = Vec::new();
        for e in EX_COMMANDS {
            if e.names[0] == "debugpanic" {
                continue;
            }
            let mut c = CmdInfo::new(e.names[0], e.args, e.doc, CmdSource::Core);
            c.aliases = e.names[1..].iter().map(|s| s.to_string()).collect();
            v.push(c);
        }
        for n in leader::NAMED {
            let mut c = CmdInfo::new(n.name, "", n.doc, CmdSource::Core);
            c.keys = n.keys.to_string();
            merge_command(&mut v, c, false);
        }
        for c in &self.host_cmds {
            merge_command(&mut v, c.clone(), true);
        }
        v
    }

    /// Tells the editor which commands the host and the config add, with their descriptions.
    /// Commands from a script are sent to the host whole, whatever their name looks like.
    pub fn set_host_commands(&mut self, cmds: Vec<CmdInfo>) {
        self.script_names = cmds
            .iter()
            .filter(|c| c.source == CmdSource::Script)
            .flat_map(|c| std::iter::once(c.name.clone()).chain(c.aliases.iter().cloned()))
            .collect();
        self.host_cmds = cmds;
    }

    /// The command called `name` or answering to it as an alias.
    pub fn find_command(&self, name: &str) -> Option<CmdInfo> {
        self.all_commands().into_iter().find(|c| c.name == name || c.aliases.iter().any(|a| a == name))
    }

    /// The text of the `:commands` view.
    pub fn commands_text(&self) -> String {
        let mut out = String::from("Commands. Enter runs the one on the line, or starts it on the command line when it takes arguments.\n");
        for (title, source, named) in [
            ("Ex commands", CmdSource::Core, false),
            ("Named commands, typed after : or reached with keys", CmdSource::Core, true),
            ("Commands that need the host program", CmdSource::Host, false),
            ("Commands from your config", CmdSource::Script, false),
        ] {
            let rows: Vec<CmdInfo> = self
                .all_commands()
                .into_iter()
                .filter(|c| c.source == source && (source != CmdSource::Core || c.keys.is_empty() != named))
                .collect();
            if rows.is_empty() {
                continue;
            }
            out.push_str(&format!("\n{title}\n"));
            for c in rows {
                let mut names = c.name.clone();
                for a in &c.aliases {
                    names.push_str(", ");
                    names.push_str(a);
                }
                let args = if c.args.is_empty() { String::new() } else { format!(" {}", c.args) };
                let keys = if c.keys.is_empty() { String::new() } else { format!("  [{}]", c.keys) };
                out.push_str(&format!("  {names}{args}\n      {}{keys}\n", c.doc));
            }
        }
        out
    }

    fn describe_command_text(&self, c: &CmdInfo) -> String {
        let mut out = format!("{}", c.name);
        if !c.aliases.is_empty() {
            out.push_str(&format!("  (also: {})", c.aliases.join(", ")));
        }
        out.push_str(&format!("\n\n{}\n", c.doc));
        if !c.args.is_empty() {
            out.push_str(&format!("\nArguments: {}\n", c.args));
        }
        if !c.keys.is_empty() {
            out.push_str(&format!("\nKeys: {}\n", c.keys));
        }
        out.push_str(&format!("\nWhere: {}\n", c.source.label()));
        out
    }

    /// The text of the `:keys` view.
    pub fn keys_text(&self) -> String {
        let mut out = String::from("Keys. Press SPC for the leader menu, which lists its own keys as you go.\n");
        for (title, mode) in [("Normal mode", "n"), ("Visual mode", "v"), ("Insert mode", "i")] {
            out.push_str(&format!("\n{title}\n"));
            for d in KEY_DOCS.iter().filter(|d| d.mode == mode) {
                out.push_str(&format!("  {:<8} {}\n", d.keys, d.doc));
            }
        }
        if !self.maps.is_empty() {
            out.push_str("\nYour maps\n");
            for m in &self.maps {
                out.push_str(&format!("  {} {}  runs  {}\n", m.mode.name(), show_keys(&m.lhs), show_keys(&m.rhs)));
            }
        }
        out
    }

    fn help_text(&self) -> String {
        let cfg = "~/.config/oxidy/config.rhai";
        format!(
            "Help\n\n\
             Finding things\n  \
             :commands              every command with a description\n  \
             :keys                  the keys with a description\n  \
             :describe-command {{name}}  what a command does\n  \
             :describe-key          press a key and see what it does\n  \
             SPC                    the leader menu, which lists its keys as you go\n  \
             M-x                    the command line, with names that complete as you type\n\n\
             Your config\n  \
             {cfg}\n  \
             :config opens it. Scripts in it can add commands, hooks and views.\n\n\
             In this view\n  \
             q closes it.\n"
        )
    }

    /// Runs the help commands. True when `head` was one of them.
    pub(crate) fn run_registry_command(&mut self, head: &str, args: &str) -> bool {
        match head {
            "commands" => {
                let text = self.commands_text();
                self.show_output("*commands*", OutKind::Commands, None, &text);
            }
            "keys" => {
                let text = self.keys_text();
                self.show_output("*keys*", OutKind::Plain, None, &text);
            }
            "help" => {
                if args.is_empty() {
                    let text = self.help_text();
                    self.show_output("*help*", OutKind::Plain, None, &text);
                } else if self.find_command(args).is_some() {
                    self.run_registry_command("describe-command", args);
                } else {
                    self.error(format!("there is no help for `{args}`; try :commands, :keys or :describe-key"));
                }
            }
            "describe-command" => {
                if args.is_empty() {
                    self.error("describe-command needs a command name, like :describe-command buffer-next");
                } else {
                    match self.find_command(args) {
                        Some(c) => {
                            let text = self.describe_command_text(&c);
                            self.show_output("*help*", OutKind::Plain, None, &text);
                        }
                        None => self.error(format!("there is no command called `{args}`")),
                    }
                }
            }
            "describe-key" => {
                let mode = match args {
                    "" | "n" => "n",
                    "v" => "v",
                    "i" => "i",
                    _ => {
                        self.error("describe-key takes n, v or i for the mode");
                        return true;
                    }
                };
                self.describe_mode = mode;
                self.describing = Some(Vec::new());
                self.set_message("describe-key: press the keys to describe, Esc to stop");
            }
            _ => return false,
        }
        true
    }

    /// Takes the next key while `:describe-key` waits.
    pub(crate) fn describe_step(&mut self, ev: KeyEvent) {
        let mut typed = self.describing.take().unwrap_or_default();
        if ev.key == Key::Esc && typed.is_empty() {
            self.set_message("describe-key: stopped");
            return;
        }
        if ev.key == Key::Esc {
            self.set_message("describe-key: stopped");
            return;
        }
        // a count is not part of the command
        if typed.iter().all(|t| matches!(t.key, Key::Char('1'..='9' | '0')) && !t.mods.ctrl) && matches!(ev.key, Key::Char('1'..='9')) && !ev.mods.ctrl {
            typed.push(ev);
            self.describing = Some(typed.clone());
            self.set_message(format!("{}-", show_keys(&typed)));
            return;
        }
        typed.push(ev);
        let digits = typed.iter().take_while(|t| matches!(t.key, Key::Char('0'..='9')) && !t.mods.ctrl).count();
        let command: Vec<KeyEvent> = typed[digits..].to_vec();
        if command.is_empty() {
            self.describing = Some(typed.clone());
            self.set_message(format!("{}-", show_keys(&typed)));
            return;
        }
        match self.describe_lookup(&command) {
            Lookup::Found(text, more) => {
                if more {
                    self.describing = Some(typed.clone());
                    self.set_message(format!("{}: {text} (more keys are possible, Esc stops)", show_keys(&command)));
                } else {
                    self.set_message(format!("{}: {text}", show_keys(&command)));
                }
            }
            Lookup::More => {
                self.describing = Some(typed.clone());
                self.set_message(format!("{}-", show_keys(&command)));
            }
            Lookup::Nothing => self.set_message(format!("{} has no description", show_keys(&command))),
        }
    }

    fn describe_lookup(&self, typed: &[KeyEvent]) -> Lookup {
        let starts = |full: &[KeyEvent]| full.len() > typed.len() && full[..typed.len()] == *typed;
        let mut found: Option<String> = None;
        let mut more = false;

        // the file tree has its own keys while it has the focus
        if self.tree.focused {
            for (keys, doc) in TREE_KEYS {
                let parsed = parse_keys(keys);
                if parsed == typed {
                    found = Some(format!("{doc} (in the file tree)"));
                } else if starts(&parsed) {
                    more = true;
                }
            }
            return match found {
                Some(text) => Lookup::Found(text, more),
                None if more => Lookup::More,
                None => Lookup::Nothing,
            };
        }

        // keys that belong to this buffer
        for (key, line) in &self.doc().keymap {
            if typed == [*key] {
                found = Some(format!("runs :{line} in this view"));
            }
        }
        if found.is_none() && typed.len() == 1 {
            let kind = self.buffer_kind();
            for m in self.view_maps.iter().filter(|m| m.kind == kind) {
                if typed == [m.key] {
                    found = Some(format!("your map for {kind} views, runs :{}", m.line));
                }
            }
        }
        if found.is_none() && typed.len() == 1 {
            let mods_ok = true;
            for (keys, doc) in view_key_docs(&self.doc().kind) {
                if mods_ok && parse_keys(keys) == typed {
                    found = Some(format!("{doc} (in this view)"));
                }
            }
        }

        // maps from the config
        if found.is_none() {
            let mode = match self.describe_mode {
                "v" => crate::bindings::MapMode::Visual,
                "i" => crate::bindings::MapMode::Insert,
                _ => crate::bindings::MapMode::Normal,
            };
            for m in self.maps.iter().filter(|m| m.mode == mode) {
                if m.lhs == typed {
                    found = Some(format!("your map, types {}", show_keys(&m.rhs)));
                } else if starts(&m.lhs) {
                    more = true;
                }
            }
        }

        // the leader menu
        if found.is_none() && self.describe_mode == "n" && typed[0].key == Key::Char(' ') && !typed[0].mods.ctrl {
            let mut path: Vec<char> = Vec::new();
            let mut ok = true;
            for ev in &typed[1..] {
                match ev.key {
                    Key::Char(c) if !ev.mods.ctrl => path.push(c),
                    _ => ok = false,
                }
            }
            if ok {
                match path.split_last() {
                    None => {
                        return Lookup::Found("the leader key, press a key after it to see the menu".to_string(), true);
                    }
                    Some((last, parent)) => {
                        let node = self.leader_tree.walk(parent).and_then(|level| level.iter().find(|n| n.key == *last));
                        match node {
                            Some(n) => match &n.kind {
                                Kind::Group(_) => return Lookup::Found(format!("the {} group of the leader menu", n.desc.trim_start_matches('+')), true),
                                Kind::Run(line) => return Lookup::Found(format!("{} (runs :{line})", n.desc), false),
                                Kind::Prefill(t) => return Lookup::Found(format!("{} (starts :{t})", n.desc), false),
                                Kind::Keys(keys) => return Lookup::Found(format!("{} (types {keys})", n.desc), false),
                            },
                            None => return Lookup::Nothing,
                        }
                    }
                }
            }
        }

        // the built-in keys
        if found.is_none() {
            let modes: &[&str] = match self.describe_mode {
                "v" => &["v", "n"],
                "i" => &["i"],
                _ => &["n"],
            };
            for d in KEY_DOCS.iter().filter(|d| modes.contains(&d.mode)) {
                let keys = parse_keys(d.keys);
                if keys == typed {
                    found = Some(d.doc.to_string());
                } else if starts(&keys) {
                    more = true;
                }
            }
        }

        match found {
            Some(text) => Lookup::Found(text, more),
            None if more => Lookup::More,
            None => Lookup::Nothing,
        }
    }

    /// Enter on a line of the `:commands` view.
    pub(crate) fn commands_enter(&mut self, line: &str) {
        let name = first_word(line).to_string();
        if name.is_empty() {
            return;
        }
        match self.find_command(&name) {
            Some(c) => {
                self.close_view();
                if c.args.is_empty() {
                    self.exec_ex(&c.name);
                } else {
                    self.start_cmdline(CmdlineKind::Ex, &format!("{} ", c.name));
                }
            }
            None => {}
        }
    }
}

/// The commands whose name starts with `query`, or whose alias does, then the named commands
/// that contain it. Each command shows once, under the name that matched. Used by completion on
/// the command line.
pub(crate) fn complete_commands(all: &[CmdInfo], query: &str) -> Vec<(String, CmdInfo)> {
    let mut hits: Vec<(u8, String, CmdInfo)> = Vec::new();
    for c in all {
        let named = !c.keys.is_empty() || c.name.contains('-') || c.source == CmdSource::Script;
        if c.name.starts_with(query) {
            hits.push((0, c.name.clone(), c.clone()));
        } else if let Some(a) = c.aliases.iter().find(|a| a.starts_with(query)) {
            hits.push((1, a.clone(), c.clone()));
        } else if named && c.name.contains(query) {
            hits.push((2, c.name.clone(), c.clone()));
        }
    }
    hits.sort_by_key(|(r, _, _)| *r);
    hits.into_iter().map(|(_, text, c)| (text, c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The command names in the match arms of `run_ex`.
    fn names_in_ex_rs() -> Vec<String> {
        let src = include_str!("ex.rs");
        let mut names = Vec::new();
        for line in src.lines() {
            let t = line.trim_start();
            // an arm looks like `"w" | "write" => ...`; the ones that matter start at 12 spaces
            if !line.starts_with("            \"") {
                continue;
            }
            let head = t.split("=>").next().unwrap_or("");
            if !t.contains("=>") {
                continue;
            }
            let head = head.split(" if ").next().unwrap_or("");
            for part in head.split('|') {
                let p = part.trim();
                if p.len() >= 2 && p.starts_with('"') && p.ends_with('"') {
                    names.push(p[1..p.len() - 1].to_string());
                }
            }
        }
        names
    }

    #[test]
    fn every_ex_command_in_the_dispatcher_is_described() {
        let described: Vec<&str> = EX_COMMANDS.iter().flat_map(|e| e.names.iter().copied()).collect();
        let mut seen = 0;
        for n in names_in_ex_rs() {
            // `dos` and `unix` are values of `:set fileformat`, not commands
            if n.is_empty() || n == "dos" || n == "unix" {
                continue;
            }
            seen += 1;
            assert!(described.contains(&n.as_str()), "`:{n}` is handled in ex.rs but missing from EX_COMMANDS");
        }
        assert!(seen > 40, "the scan found only {seen} names; the arm layout in ex.rs changed");
    }

    #[test]
    fn every_described_command_has_a_home() {
        // the help commands live in this file, the rest in `ex.rs`
        let in_ex = names_in_ex_rs();
        for e in EX_COMMANDS {
            for n in e.names {
                let help = matches!(*n, "commands" | "describe-command" | "describe-key" | "keys" | "help");
                assert!(help || in_ex.iter().any(|x| x == n), "`:{n}` is described but ex.rs does not run it");
            }
        }
    }

    #[test]
    fn names_are_unique_across_the_tables() {
        let mut seen = std::collections::HashSet::new();
        for e in EX_COMMANDS {
            for n in e.names {
                assert!(seen.insert(n.to_string()), "duplicate {n}");
            }
        }
        // named commands that share a name with an Ex command are merged into it
        let e = Editor::from_text("x");
        let mut all = std::collections::HashSet::new();
        for c in e.all_commands() {
            assert!(all.insert(c.name.clone()), "{} is listed twice", c.name);
            for a in &c.aliases {
                assert!(all.insert(a.clone()), "{a} is listed twice");
            }
        }
        let quit = e.find_command("quit").unwrap();
        assert_eq!(quit.name, "q");
        assert_eq!(quit.keys, "SPC q q");
    }

    #[test]
    fn a_host_command_replaces_the_entry_with_the_same_name_and_keeps_its_keys() {
        let mut e = Editor::from_text("x");
        e.set_host_commands(vec![CmdInfo::new("compile", "[command]", "Run the build", CmdSource::Host)]);
        let c = e.find_command("compile").unwrap();
        assert_eq!(c.source, CmdSource::Host);
        assert_eq!(c.args, "[command]");
        assert_eq!(c.keys, "SPC c c");
        assert_eq!(e.all_commands().iter().filter(|c| c.name == "compile").count(), 1);
    }

    #[test]
    fn every_key_doc_parses_to_keys_and_is_unique_per_mode() {
        let mut seen = std::collections::HashSet::new();
        for d in KEY_DOCS {
            assert!(!parse_keys(d.keys).is_empty(), "{:?} has no keys", d.keys);
            assert!(seen.insert((d.mode, d.keys)), "duplicate {} {}", d.mode, d.keys);
            assert!(!d.doc.contains('\u{2014}'), "em dash in {:?}", d.keys);
        }
    }

    #[test]
    fn the_command_list_shows_every_source() {
        let mut e = Editor::from_text("x");
        e.set_host_commands(vec![
            CmdInfo::new("gstatus", "", "Show changed files", CmdSource::Host),
            CmdInfo::new("shout", "[text]", "Say it loud", CmdSource::Script),
        ]);
        let text = e.commands_text();
        for want in ["Ex commands", "w, write, up, update [file]", "buffer-next", "gstatus", "Commands from your config", "shout [text]", "Say it loud"] {
            assert!(text.contains(want), "missing {want:?} in\n{text}");
        }
        assert!(!text.contains("debugpanic"));
    }

    #[test]
    fn describe_command_finds_names_and_aliases() {
        let mut e = Editor::from_text("x");
        e.feed_keys(":describe-command write<CR>");
        let help = e.output_text("*help*").unwrap();
        assert!(help.starts_with("w  (also: write, up, update)"), "{help}");
        assert!(help.contains("Arguments: [file]"));
        e.feed_keys(":describe-command nope<CR>");
        assert!(e.msg.as_ref().unwrap().error);
    }

    #[test]
    fn describe_key_waits_for_the_key_and_reports_it() {
        let mut e = Editor::from_text("x");
        e.feed_keys(":describe-key<CR>");
        assert!(e.describing.is_some());
        e.feed_keys("x");
        assert_eq!(e.msg.as_ref().unwrap().text, "x: Delete the character under the cursor");
        assert!(e.describing.is_none());
        // the key was described, not run
        assert_eq!(e.text().line_string(0), "x");
    }

    #[test]
    fn describe_key_follows_a_sequence() {
        let mut e = Editor::from_text("x");
        e.feed_keys(":describe-key<CR>g");
        assert!(e.describing.is_some());
        assert!(e.msg.as_ref().unwrap().text.starts_with("g-"));
        e.feed_keys("U");
        // gU has more keys after it, gUU
        assert!(e.msg.as_ref().unwrap().text.starts_with("g U: Make uppercase"), "{}", e.msg.as_ref().unwrap().text);
        e.feed_keys("U");
        assert_eq!(e.msg.as_ref().unwrap().text, "g U U: Make the line uppercase");
        assert!(e.describing.is_none());
    }

    #[test]
    fn describe_key_ignores_a_count_and_stops_on_escape() {
        let mut e = Editor::from_text("x");
        e.feed_keys(":describe-key<CR>3j");
        assert_eq!(e.msg.as_ref().unwrap().text, "j: Move down");
        e.feed_keys(":describe-key<CR><Esc>");
        assert!(e.describing.is_none());
    }

    #[test]
    fn describe_key_reads_the_leader_menu_and_user_maps() {
        let mut e = Editor::from_text("x");
        e.feed_keys(":describe-key<CR> fs");
        assert_eq!(e.msg.as_ref().unwrap().text, "SPC f s: save (runs :w)");
        let mut b = crate::bindings::Bindings::default();
        b.add_map(crate::bindings::MapMode::Normal, "Q", "dd").unwrap();
        e.set_bindings(&b);
        e.feed_keys(":describe-key<CR>Q");
        assert_eq!(e.msg.as_ref().unwrap().text, "Q: your map, types d d");
    }

    #[test]
    fn describe_key_in_a_view_reads_the_view_keys() {
        let mut e = Editor::from_text("x");
        e.show_text_view("*todo*", "a").unwrap();
        e.bind_view_key("*todo*", "x", "set number").unwrap();
        e.feed_keys(":describe-key<CR>x");
        assert_eq!(e.msg.as_ref().unwrap().text, "x: runs :set number in this view");
    }

    #[test]
    fn describe_key_in_the_built_in_views_reads_their_keys() {
        let mut e = Editor::from_text("x");
        e.feed_keys(":undotree<CR>:describe-key<CR><CR>");
        assert_eq!(e.msg.as_ref().unwrap().text, "RET: Go to the state on this line (in this view)");
        e.feed_keys(":describe-key<CR>q");
        assert_eq!(e.msg.as_ref().unwrap().text, "q: Close the view (in this view)");
        let dir = std::env::temp_dir().join("oxidy-describe-oil");
        std::fs::create_dir_all(&dir).unwrap();
        e.open_oil(&dir);
        e.feed_keys(":describe-key<CR>-");
        assert_eq!(e.msg.as_ref().unwrap().text, "-: Go to the parent directory (in this view)");
        e.show_output("*grep*", OutKind::Locations, Some("grep x"), "a.rs:1:1: x");
        e.feed_keys(":describe-key<CR><CR>");
        assert_eq!(e.msg.as_ref().unwrap().text, "RET: Go to the location on this line (in this view)");
    }

    #[test]
    fn a_map_for_a_kind_of_view_runs_in_that_kind_and_is_described() {
        let mut e = Editor::from_text("x");
        let mut b = crate::bindings::Bindings::default();
        b.add_view_map("locations", "x", ":set nonumber").unwrap();
        b.add_view_map("undotree", "x", "set norelativenumber").unwrap();
        e.set_bindings(&b);
        // a file ignores both
        e.feed_keys("x");
        assert_eq!(e.text().line_string(0), "");
        let mut e = Editor::from_text("x");
        e.set_bindings(&b);
        e.show_output("*grep*", OutKind::Locations, Some("grep x"), "a.rs:1:1: x");
        e.feed_keys(":describe-key<CR>x");
        assert_eq!(e.msg.as_ref().unwrap().text, "x: your map for locations views, runs :set nonumber");
        assert!(e.opts.number, "described, not run");
        e.feed_keys("x");
        assert!(!e.opts.number, "the key ran the line in this view");
        // another kind of view does not get it
        e.feed_keys(":undotree<CR>");
        assert!(e.opts.relative_number);
        e.feed_keys("x");
        assert!(!e.opts.relative_number);
    }

    #[test]
    fn describe_key_in_the_file_tree_reads_the_tree_keys() {
        let mut e = Editor::from_text("x");
        e.tree.visible = true;
        e.tree.focused = true;
        e.feed_keys(":describe-key<CR>l");
        assert_eq!(e.msg.as_ref().unwrap().text, "l: Open the folder, or open the file (in the file tree)");
        assert!(e.tree.focused, "the key was described, not run");
        e.feed_keys(":describe-key<CR>g");
        assert!(e.msg.as_ref().unwrap().text.starts_with("g-"), "{}", e.msg.as_ref().unwrap().text);
        e.feed_keys("g");
        assert!(e.msg.as_ref().unwrap().text.starts_with("g g: Go to the first entry"));
    }

    #[test]
    fn the_commands_view_runs_the_command_on_a_line() {
        let mut e = Editor::from_text("one");
        e.feed_keys(":commands<CR>");
        assert_eq!(e.doc().label.as_deref(), Some("*commands*"));
        let line = (0..e.text().line_count()).find(|l| e.text().line_string(*l).starts_with("  noh,")).unwrap();
        e.set_cursor_pos(crate::text::Pos::new(line, 3));
        e.feed_keys("<CR>");
        // the view closed, so the file is the current buffer again
        assert_eq!(e.doc().label, None);
        // a command with arguments starts the command line instead
        e.feed_keys(":commands<CR>");
        let line = (0..e.text().line_count()).find(|l| e.text().line_string(*l).starts_with("  e, edit")).unwrap();
        e.set_cursor_pos(crate::text::Pos::new(line, 3));
        e.feed_keys("<CR>");
        assert_eq!(e.cmdline, "e ");
    }

    #[test]
    fn script_names_reach_the_host_whole_even_with_dashes_and_digits() {
        let mut e = Editor::from_text("x");
        e.set_host_commands(vec![CmdInfo::new("w-twice2", "", "", CmdSource::Script)]);
        e.feed_keys(":w-twice2 a b<CR>");
        let fx = e.take_effects();
        assert_eq!(fx, vec![crate::editor::Effect::Ex("w-twice2 a b".to_string())]);
    }

    #[test]
    fn completion_lists_prefix_matches_first_and_carries_the_description() {
        let e = Editor::from_text("x");
        let hits = complete_commands(&e.all_commands(), "buf");
        assert!(hits.iter().any(|(t, c)| t == "buffer-next" && c.name == "buffer-next"));
        assert!(hits[0].0.starts_with("buf"));
        // an alias that matches is what gets typed, and the command shows once
        let hits = complete_commands(&e.all_commands(), "wr");
        assert_eq!(hits[0].0, "write");
        assert_eq!(hits[0].1.name, "w");
        assert_eq!(hits.iter().filter(|(_, c)| c.name == "w").count(), 1);
    }
}

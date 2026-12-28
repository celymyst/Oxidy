# Oxidy

A modal code editor in Rust with two frontends that share one core: a terminal UI (crossterm) and a window (winit and wgpu). The editing engine, `crates/oxidy-core`, has no I/O, so both frontends behave the same way.

```
cargo run --release -- src/main.rs        # terminal
cargo run --release -- -g src/main.rs     # window
```

With no file, Oxidy opens an empty buffer. The project root is the nearest parent folder that has `.git`, `Cargo.toml`, `package.json`, `go.mod` or `pyproject.toml`; the file tree shows it.

## Editing

Vim keys: motions, operators, text objects, counts, registers, marks, macros, dot repeat, Visual (character, line, block), search, `:s` and the usual Ex commands. The undo history is a tree (`:undotree`). 

- `d/pattern`, `c?pattern`, `y/pattern` and the like take the text up to the match. A count picks the n-th match, and `.` repeats with the same pattern.
- Text objects `it` and `at` (HTML and XML elements; comments, `<br>`, `<br/>` and doctypes are skipped, `2it` goes one element out) and `is` and `as` (sentences within a paragraph).
- Marks `a` to `z` belong to the buffer and move with the text, also through undo and redo. A mark inside deleted text moves to where the deletion was; Vim would remove it.
- The registers `+` and `*` are the system clipboard (`pbcopy`/`pbpaste`, `wl-copy`/`wl-paste`, `xclip` or `xsel`). `:set clipboard=unnamed` or `oxidy.opt.clipboard = true;` in the config makes plain `y`, `d` and `p` use it too. `"+y` of a block or lines pastes back as a block or lines. A tool that does not answer within 0.7 s is killed and the clipboard is off for that session; the unnamed register keeps working.
- Pasting from the terminal arrives as one paste: no autoindent, one undo step. Cmd+V pastes in the window, and Cmd+C and Cmd+X copy and cut a Visual selection.

Press `Space` for the leader menu. It lists what each key does as you type.

### Several cursors

| Keys | What it does |
| --- | --- |
| `Ctrl-n` | Adds a cursor at the next whole-word match of the word under the cursor |
| `Alt-n` | Adds a cursor at every whole-word match of the word under the cursor |
| `:cursors pattern` | A cursor at the start of every match of the pattern (without a pattern, same as `Alt-n`) |
| `Ctrl-Down`, `Ctrl-Up` (or `Alt-`) | Adds a cursor on the next or previous line |
| `Esc` in Normal mode | Back to one cursor |

A Normal-mode command runs once per cursor and is one undo step. In Insert mode, typing shows up at every cursor. `y` takes a piece from each cursor; the register holds them joined by newlines, and `p` with the same number of cursors puts each piece back at its own cursor (with another number of cursors, every cursor gets the whole text). `@a` runs the macro once per cursor.

The extra cursors move with the text when something else edits it: undo and redo, Ex commands such as `:s`, a language server's edits. They are dropped when the whole text is replaced, in Visual mode, and by commands that make no sense at several places (`:e`, window commands, jumps).

## Language servers

Servers start when a matching file opens. Oxidy looks for `rust-analyzer`, `pyright-langserver`, `typescript-language-server`, `gopls`, `clangd` and `sourcekit-lsp` on `PATH`.

| Keys | Command | |
| --- | --- | --- |
| `K` | `:hover` | Documentation under the cursor |
| `gd` | `:definition` | Jump to the definition |
| `Space c r` | `:rename name` | Rename a symbol |
| `Space c f` | `:format` | Format the buffer |
| `Space c a` | `:action` | Code actions; Enter on a line applies it |
| `Space c d` | `:diag` | List diagnostics; `]d` and `[d` step through them |
| `Ctrl-Space`, `Ctrl-n` in Insert mode | `:complete` | Completion menu (it also opens as you type); `Ctrl-n` and `Ctrl-p` pick, `Tab` accepts |

`:lsp` shows how many files a server has, `:lsp restart` starts the servers again, and `:lsp stop` stops them. To see what a server is sent and says, set `OXIDY_LSP_LOG=/tmp/lsp.log` before starting.

Colors come from a built-in lexer first and from the server's semantic tokens once they arrive.

### Snippets, imports and commands

A completion that is a snippet inserts its text and selects the first placeholder. `Tab` and `Shift-Tab` move between placeholders, typing replaces the selected one, and repeated placeholders (`$1` twice) are edited together, one extra cursor each. `${1|a,b|}` opens a menu of the choices. Snippet variables such as `TM_FILENAME` and `TM_SELECTED_TEXT` are filled in; unknown ones stay as written. The session ends when you leave Insert mode or switch buffers, and one `u` takes the whole expansion back.

A completion can carry edits elsewhere. rust-analyzer's postfix completions (`v.is_empty().if`) delete the receiver and write the whole `if`, and its auto-imports add a `use` line at the top. Both are applied with the completion, as one undo step. An edit that overlaps the word being completed is dropped.

A code action that only names a server command, such as typescript-language-server's "Infer function return type", runs through `workspace/executeCommand`, and the edit the server asks for is applied. `:action` lists only the commands the server says it supports. What the servers are busy with (indexing, for instance) shows in the status line.

## Project tools

`:grep pattern`, `:compile` (runs the command in the output buffer, Enter on a file:line jumps there), `:gstatus`, `:gdiff`, `:gbranch`, `:oil` (a directory as a buffer), `:undotree`, `:find`.

## Config

`~/.config/oxidy/config.rhai` is a [Rhai](https://rhai.rs) script. `:config` opens it. Saving the file applies it right away, in both frontends. A script with an error leaves the running settings alone, and the message in the echo line names the line.

```rhai
set tab_size     = 4;
set expand_tab   = true;
set scroll_off   = 4;
set numbers      = "relative";
set ignore_case  = true;
set smart_case   = true;
set colorscheme  = "dusk";

lang "make" {
    set expand_tab = false;
    set tab_size   = 8;
}
lang "rust" { set format_on_save = true; }

theme "dusk" from "dark" {
    set bg      = "#201008";
    set fg      = "#f0e0d0";
    set accent  = "#e3b062";
    set keyword = "#a48cf0";
}

lsp "zig"  "zls";
lsp "rust" "rust-analyzer";

map i "jk" => "<Esc>";

group  "g"   "git";
leader "g d" "git diff" => ":gdiff";
leader "f s" "save"     => ":w";
```

It is still a script, so `let`, `if`, `for` and `import` work around the statements.

**Settings.** `set name = value;` at the top level takes `tab_size` (1 to 64), `expand_tab`, `autoindent`, `smart_indent`, `scroll_off`, `numbers` (`"off"`, `"absolute"` or `"relative"`), `ignore_case`, `smart_case`, `wrap_scan`, `natural_scroll`, `clipboard` and `colorscheme`. A name or value that does not fit is an error with the line, and a close name is offered: `line 2: `scrol_off` is not an editor setting, did you mean `scroll_off`?`. Every load starts from the defaults, so deleting a line puts that setting back. `:set` changes stay until the config changes that option.

**Languages.** A `lang` block holds settings for the files of one language: `tab_size`, `expand_tab`, `autoindent`, `smart_indent` and `format_on_save`. The name is one of rust, python, typescript, javascript, go, c, cpp, swift, java, kotlin, zig, lua, ruby, php, sh, make, json, toml, yaml, markdown, html, css, sql and xml, or a file extension (`lang "nim"` covers `.nim`; a name that is neither gets a warning). Per-language settings beat the global ones, and a `:set` on the buffer beats both. `format_on_save` asks the language server to format the buffer before `:w`, `:wq`, `:x`, `:update` and the leader save. A server that does not answer within three seconds, or fails, does not stop the write, and the message says the file was not formatted. `:wa`, `:wqa` and `:xa` write without formatting. Formatting is one undo step.

**Themes.** `theme "name" from "base" { ... }` starts from `dark`, `light` or a theme written earlier in the file, and changes the colors it lists. The keys are `bg`, `fg`, `accent` (the current search match, also used for accents in the bars), `comment`, `keyword`, `function`, `type`, `string`, `number`, `selection`, `search_match` and the rest of the syntax kinds (`namespace`, `class`, `struct`, `enum`, `interface`, `type_parameter`, `variable`, `parameter`, `property`, `enum_member`, `method`, `macro`, `event`, `modifier`, `operator`, `regexp`). Colors are `"#rrggbb"`. The tab line, status line, dividers and panels take their colors from `bg` and `fg`, each at the same distance between the two as in the default theme, so a light or warm theme gets bars that fit it. `set colorscheme` takes `dark`, `light` or a theme from the file; any other name is an error.

**Language servers.** `lsp "name" "command arguments"` runs that server for the files of a language. The name works as in `lang`. An empty command (`lsp "python" "";`) turns the built-in server for that language off. Changing the entries restarts the running servers.

**Key maps.** `map mode "keys" => "target";` with the mode `n` (normal), `i` (insert) or `v` (visual), or a kind of view (see "Keys in views" below). Both sides are in vim notation (`<Esc>`, `<C-w>`, `<CR>`). Maps do not trigger other maps. A map cannot start the same way as another map in the same mode, because without a timeout there is no way to tell them apart, and the script says which two clash. In insert mode a map with several keys has to be plain characters; the first characters are typed and then taken back when the rest arrives, so `jk` leaves no trace. Normal and visual mode hold the first key until the next one shows whether it is a map, and pass the keys on when it is not.

**Leader entries.** `leader "g d" "description" => target;` adds an entry to the which-key menu under `SPC`, with the keys as single characters separated by spaces (`SPC` for the space bar). The parent has to be a group: the standard ones are f, b, w, p, g, s, c, t and q, and `group "x" "name";` makes a new one (or renames an existing one). The target is `":cmd"` to run an Ex command, `":cmd "` with a trailing space to open the command line with that text, or keys in vim notation to feed as typed. An entry on a key that holds a group is an error.

**Words that begin a statement.** `set`, `lang`, `theme`, `lsp`, `map`, `group`, `leader`, `command` and `hook` are statements where a statement can start (the beginning of the file, or after `;`, `{` or `}`). Anywhere else they are ordinary names, so `let theme = 3;` and `#{ map: 1 }` still work.

**The older form.** Scripts that fill in the `oxidy` object keep working, in the same file as the statements; where both say something, the statements win.

```rhai
oxidy.opt.tab_size = 4;
oxidy.theme = "warm";
oxidy.themes.warm = #{ Background: "#201008", Foreground: "#f0e0d0" };
oxidy.lsps["zig"] = #{ extensions: ["zig"], command: "zls" };
```

The option names are the same as for `set`, with `number` and `relative_numbers` in place of `numbers`. A name it does not know, a theme that does not exist, or a color that is not `#rrggbb` is a warning in the echo line (the first one, and how many more), and the rest of the script still loads. A value of the wrong kind stops the load and names the setting. `oxidy.keymap` and `oxidy.statusbar` did nothing before and still do nothing; they are warnings now.

Imported files (`import "sizes" as s;`) are read again on every reload, and editing one reloads the config. The watcher covers the config folder and its subfolders.

## Commands, hooks and the help system

The config can define commands and hooks. They run Rhai code with access to the editor through an `ed` handle.

```rhai
command "shout" "Upper-case the current line" => |ed| {
    let n = ed.row();
    ed.set_line(n, ed.line(n).to_upper());
};

command "todo" "Add a TODO line under the cursor" => |ed, args| {
    ed.insert_line(ed.row() + 1, "TODO " + args);
};

hook save => |ed, path| {
    if path.ends_with(".rs") { ed.shell("rustfmt --check " + path); }
};
```

`command "name" "description" => |ed, args| { ... };` adds `:name`. The function takes `|ed, args|`, `|ed|` or `||`, and `args` is the text after the name. The description shows in `:commands`, in the command line completion and in `:describe-command`. A name is letters, digits, `-` and `_`, starts with a letter, and may not be a built-in command; two commands with one name in the same config are an error with the line. Commands run from the command line, from `M-x`, from a leader entry or a map (`leader "x s" "shout" => ":shout";`), and from Enter in the `:commands` view.

`hook kind => |ed, arg| { ... };` runs on an event. `open` gets the path of a file buffer that was just opened (not a switch to one that was already loaded), `save` the path of a buffer that was just saved, `mode` the name of the mode that was entered (`normal`, `insert`, `visual`, `command` and so on, so typing `:` is a mode change too), and `start` runs once after the first config is applied. A hook that fails reports `hook save: line 4: ...` and does not stop the others.

**What a script can do.** Lines and columns count from 1, and a range end is exclusive.

- Read: `path()`, `name()`, `kind()` (`file`, or the kind of view, see below), `label()`, `root()`, `line_count()`, `line(n)`, `lines(first, last)`, `text()`, `row()`, `col()`, `mode()`, `selection()`, `word()`, `modified()`.
- Change the text: `insert(text)` (types the text the way `a` would in normal mode, and at the cursor in insert mode), `set_line(n, text)`, `insert_line(n, text)`, `delete_lines(first, last)`, `replace(row1, col1, row2, col2, text)`.
- Move and act: `move_to(row, col)`, `keys("dd")` (vim notation, as typed), `ex("set number")`, `open(path)`, `message(text)`, `error(text)`.
- Views: `view("*notes*", text)` shows text in a read-only buffer, and `view_key("*notes*", "x", "ex line")` binds a key in that buffer.
- Memory: `set_var(name, value)` and `get_var(name)` keep values between calls (`var` is reserved in Rhai, so the functions have other names).
- Programs: `shell(cmd)` returns `#{ ok, code, out, err }`.

One command or hook is one undo step, however many edits it makes. Edits go through the same path as typing, so the recovery copies, marks, other cursors and read-only buffers behave as usual: an edit on a read-only buffer is an error that names the command and line, and the edits before it stay.

**How scripts run.** The config and the scripts run on a thread of their own, so nothing a script does stops the editor from taking keys or drawing. A command or hook works on a copy of the buffer as it was when it started, and what it did is applied when it finishes, as one undo step. Reads inside the script see its own earlier changes. If the text changed meanwhile, because you kept typing, the script's changes to the text are dropped and the echo line says so; messages, views and `open` still go through. If only the cursor moved, `insert`, `keys` and `ex` act from where the cursor was when the script started. One script runs at a time and the others wait, up to 32; a `mode` hook that is still waiting gets the newest mode instead of adding another. A script that has run for 0.3 seconds is announced in the echo line, and `:script-stop` ends it and drops the waiting ones. What it had done up to then is kept.

Inside a script, `keys` and `ex` run on the copy. `ex` does that only for lines that change the text of one buffer (`s`, `&`, `d`, `y`, `j`, `normal`, `g`, `v`, `m`, `t`, `>`, `<`, `sort`, `retab`, `put`, `u`, `set` and a few more). Other lines, such as `w`, `vsplit` or `e`, are passed on and run when the script is over, so a read right after one does not see its effect. `shell` runs in the project root and is not replayed.

**Limits.** A script that runs 200 million operations or longer than 10 seconds is stopped with a message that names it, and the editor carries on. Programs started with `shell` get 30 seconds each and 60 seconds per run in total, with the output cut at 1 MB; the time spent waiting for them does not count against the 10 seconds. One run may make 10 000 changes to the editor; build the text first and write it with one `replace`. A panic inside a script is caught like any other. The config itself has 10 seconds to finish, and the editor starts with the defaults if that takes longer than a quarter of a second.

**Finding things.**

- `:commands` lists every command with its keys and description (built-in, host and from your config). Enter on a line runs it, or starts it on the command line when it takes arguments.
- `:keys` lists the keys, and `:help` is a short guide.
- `:describe-key` waits for a key or a sequence and says what it does without running it (`g U U: Make the line uppercase`). It knows the vim keys, the leader menu, your maps, the keys of the view you are in and the keys of the file tree.
- `:describe-command name` shows one command.
- `M-x` (Alt-x in normal mode) opens the command line, which completes names from the same list.
- `SPC h` opens a help group: `h` help, `c` commands, `k` keys, `d` describe a key, `f` describe a command.

## Keys in views

The directory listing (`:oil`), the undo tree, the grep and diagnostics lists, the git views, `:recover`, `:commands` and views made by scripts are buffers. Normal-mode maps, the leader menu, vim motions and scripts work in them like anywhere else, and `ed.kind()` tells a script which one it is in.

Each kind also has a few keys of its own: Enter goes to the line's file, state or branch, `r` runs the command again, `q` closes, and `-` in Oil goes to the parent. `:describe-key` lists them. To add or change a key for every view of one kind, name the kind as the mode:

```rhai
map oil "x" => ":set norelativenumber";
map git_status "<C-r>" => ":gstatus";
```

The kinds are `oil`, `undotree`, `locations` (grep, compile, diagnostics and definition lists), `git_status`, `branches`, `actions`, `recover`, `commands` and `plain` (views made by a script). The key is a single key, the target is an Ex line, and the config's key goes before the built-in one for that view. Script-made views can also get their own keys with `view_key`.

The file tree on the left is the exception. It is a panel that draws itself, not a buffer, so scripts cannot read it and maps do not apply in it. `:describe-key` knows its keys while it has the focus.

## Files and crashes

What the editor guarantees, and how each part is checked.

- **A save is whole or it did not happen.** The text goes to a temporary file next to the target, is synced, and replaces the target in one rename. Killing the process at any point leaves the old file or the new file, never half of one. Symlinks are followed. Hard links, directories you cannot create files in, and files whose owner cannot be kept are written in place after a backup copy, and restored if the write fails. Read-only files are refused until you use `:w!`.
- **Opening a file and saving it unchanged gives the same bytes.** Invalid UTF-8 opens as Latin-1 byte for byte, UTF-16 and a UTF-8 BOM are kept, a file with mixed line endings keeps them, an empty file stays empty, and a missing final newline stays missing. Files with NUL bytes or broken UTF-16 open read-only. `:set fenc=`, `:set ff=` and `:set bomb` change the format on purpose; text that the target encoding cannot hold refuses to save.
- **Other programs are noticed.** A buffer without edits follows its file (and `u` undoes the reload). A buffer with edits is never overwritten silently: `:w` refuses when the file changed since it was read, and `:w!` forces. `:w other.txt` refuses to replace an existing file without `!`. When one buffer writes a file that another buffer has open, the other one is reloaded on the next frame.
- **Unsaved work is copied while you edit.** One second after you stop typing, and at least every ten seconds while you keep typing, each modified buffer is copied to `recovery/` in the state directory (`~/.local/state/oxidy` on Linux, `~/Library/Application Support/oxidy` on macOS; `OXIDY_STATE_DIR` overrides it). A copy is removed when the buffer is saved, undone to its saved text, or closed. `:q!` and `:bd!` move the text to a bin for seven days instead of dropping it.
- **`:recover`** lists copies from sessions that ended without a clean exit, and from the bin. Enter or `:recover N` opens one as a modified buffer; `:w` saves it, and asks first if the file changed since. `:recover clean` removes all copies. Oxidy says on start when there is something to recover.
- **Crashes.** A panic while handling a key is caught: the buffers are copied, the editor goes back to normal mode, and the message says so. Three panics within five seconds end the editor with exit code 70 and the copies in place. Panics are logged with a backtrace in `crash.log` in the state directory. A panic in a background thread is logged and does not stop the editor. SIGTERM, SIGHUP and SIGINT copy the buffers, restore the terminal and exit with 128 plus the signal number. A terminal that stops answering for two seconds ends the editor the same way. Closing the window with unsaved buffers is refused once; a second close within five seconds quits and leaves the copies.
- **Oil** refuses to rename over an existing file, and deleted files go to a trash folder in the state directory.
- Control characters show as `^M`, `^[`, `<85>`, so a stray carriage return is visible.

Tested: byte-exact round trips of 27 awkward files and 200000 random texts, a child process aborted at three points inside a save, `kill -9`, SIGTERM and SIGHUP against the real binary in a pty followed by a restart and `:recover`, deliberate panics in the real binary, closing the window with unsaved work under Xvfb, and a fuzz test that sends random keys, ex commands, outside file changes and crashes to the editor and checks for panics, for buffers shown as saved that differ from disk, and for unsaved buffers without a matching copy (`OXIDY_FUZZ_ITERS=3000 cargo test -p oxidy-core --test fuzz`).

Not covered: extended attributes and ACLs are not copied when a save replaces a file by rename; a crash in the middle of a save can leave a `.name.oxidy-PID.tmp` file next to the target; a power cut can still lose the last second of typing (the copy is written after one second of idle time); recovery locks use `flock` and exist only on Unix; two editors on the same file are caught when one saves, not when the second opens it.

## Known gaps

- The window and the terminal were only run on Linux (the window under a software GL driver in Xvfb). The macOS paths, including the `pbcopy` and `pbpaste` clipboard commands and the state directory under `~/Library/Application Support`, have not been run on a Mac.
- The file tree is a panel and not a buffer, so scripts cannot read or change it. A script reads the buffer as it was when it started, not what you type while it runs. Hooks exist for open, save, mode changes and start only. The config has no per-project file. Key maps have no timeout, so two maps that start the same way are refused. The older `oxidy.*` form cannot set per-language options, maps or leader entries.
- Snippet variable transforms (`${1/re/text/}`) are not applied; the placeholder is a plain mirror. `.` repeats a snippet as its default text. Placeholders are not tracked in Visual mode.
- Tested against rust-analyzer, pyright, typescript-language-server and a scripted fake server. gopls, clangd and sourcekit-lsp are untested.

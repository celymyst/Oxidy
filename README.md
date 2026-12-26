# Oxidy

A modal code editor in Rust with two frontends that share one core: a terminal UI (crossterm) and a window (winit and wgpu). The editing engine, `crates/oxidy-core`, has no I/O, so both frontends behave the same way.

```
cargo run --release -- src/main.rs        # terminal
cargo run --release -- -g src/main.rs     # window
```

With no file, Oxidy opens an empty buffer. The project root is the nearest parent folder that has `.git`, `Cargo.toml`, `package.json`, `go.mod` or `pyproject.toml`; the file tree shows it.

## Editing

Vim keys: motions, operators, text objects, counts, registers, marks, macros, dot repeat, Visual (character, line, block), search, `:s` and the usual Ex commands. The undo history is a tree (`:undotree`). Not done: `d/pattern`, tag and sentence objects, the `+` and `*` clipboard registers, marks that follow edits.

Press `Space` for the leader menu. It lists what each key does as you type.

### Several cursors

| Keys | What it does |
| --- | --- |
| `Ctrl-n` | Adds a cursor at the next whole-word match of the word under the cursor |
| `Ctrl-Down`, `Ctrl-Up` (or `Alt-`) | Adds a cursor on the next or previous line |
| `Esc` in Normal mode | Back to one cursor |

A Normal-mode command runs once per cursor and is one undo step. In Insert mode, typing shows up at every cursor. Yank uses the main cursor only. Visual mode, undo, Ex commands and macros drop the extra cursors.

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

## Project tools

`:grep pattern`, `:compile` (runs the command in the output buffer, Enter on a file:line jumps there), `:gstatus`, `:gdiff`, `:gbranch`, `:oil` (a directory as a buffer), `:undotree`, `:find`.

## Config

`~/.config/oxidy/config.rhai` is a [Rhai](https://rhai.rs) script that fills in an `oxidy` object. Saving the file applies it right away, in both frontends. A script with an error leaves the running settings alone and the message appears in the echo line.

```rhai
oxidy.opt.tab_size = 4;
oxidy.opt.number = true;
oxidy.opt.relative_numbers = false;
oxidy.opt.natural_scroll = true;

oxidy.theme = "warm";
oxidy.themes.warm = #{ Background: "#201008", Foreground: "#f0e0d0" };

oxidy.lsps["zig"] = #{ extensions: ["zig"], command: "zls", args: [] };
```

Every load starts from the defaults, so deleting a line puts that setting back. An option that the script leaves out keeps the editor's own default; `:set` changes stay until the script changes that option. Changing `oxidy.lsps` restarts the running servers. The theme sets the editor background, text and syntax colors; the tab line, status line and panels keep a fixed palette.

## Known gaps

- No bold font in the window.
- Completion does not insert snippets, and code actions that only run a command are skipped.
- Language server progress is not shown.
- Closing a buffer does not tell the server; the file stays open there until Oxidy exits.

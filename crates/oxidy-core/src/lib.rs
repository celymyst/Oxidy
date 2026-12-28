//! Headless editing core for Oxidy: text, undo tree, modal input and
//! operators. Nothing in here knows about terminals, windows or GPUs.

pub mod doc;
pub mod fileio;
pub mod recovery;
mod safety;
pub mod key;
pub mod text;
pub mod undo;

pub use register::Clipboard;
pub use doc::{DocKind, Document, OutKind, SaveError, TextChange};
pub use fileio::Encoding;
pub use safety::DiskChanges;
pub use ide::{parse_location, Diagnostic, Diagnostics, Severity};
pub use key::{Key, KeyEvent, Modifiers, parse_keys};
pub use text::{Pos, Text};
pub mod cmd;
pub mod motion;
pub mod register;
pub mod search;
pub mod textobj;
pub mod editor;
mod ex;
mod ops;
pub mod complete;
mod ide;
pub mod assist;
pub mod snippet;
mod snipsession;
mod multi;
mod hostapi;
pub mod registry;
pub mod layout;
pub mod bindings;
mod local;
pub mod leader;
pub mod shell;
pub mod tree;
pub mod vim;

pub use assist::{EditAt, Menu, MenuItem, MENU_ROWS};
pub use cmd::{Op, VKind};
pub use complete::{Cand, CandKind, Completions};
pub use layout::{Dir, Pane, Rect, Sep, SplitDir};
pub use bindings::{Bindings, KeyMap, LangOpts, LocalOpts, MapMode, ViewMap, VIEW_KINDS};
pub use leader::{WhichKey, WkItem};
pub use registry::{CmdInfo, CmdSource};
pub use hostapi::{ScriptOp, ScriptSnapshot};
pub use shell::{BufInfo, Echo, EchoKind, Geometry, PaneStatus};
pub use tree::{FileTree, TreeRow};
pub use editor::{CmdlineKind, CursorStyle, Editor, Effect, Message, Mode, Options, Window};

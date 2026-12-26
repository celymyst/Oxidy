//! Headless editing core for Oxidy: text, undo tree, modal input and
//! operators. Nothing in here knows about terminals, windows or GPUs.

pub mod doc;
pub mod key;
pub mod text;
pub mod undo;

pub use doc::{Document, TextChange};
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
pub mod vim;

pub use cmd::{Op, VKind};
pub use editor::{CmdlineKind, CursorStyle, Editor, Effect, Message, Mode, Options, Window};
